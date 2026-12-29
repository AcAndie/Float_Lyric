use crate::align::{
    calibrate_timing_across_providers, canonical_provider_family,
    compute_cross_provider_consensus, AlignmentResult,
};
use crate::bridge_http::{
    AiModelsRequest, AiModelsResponse, AiTracklistRequest, AiTracklistResponse,
};
use crate::config::{cache_dir, fnv1a_hex, overrides_dir, AiConfig};
use crate::lrc::{detect_lyric_format, LyricFormat};
use crate::providers::amll::AmllProvider;
use crate::providers::lrclib::{self, LrclibItem};
use crate::providers::metadata::{
    count_meaningful_lyric_lines, ProviderId, ResolvedTrack, ScriptLang, TrackContext,
};
use crate::providers::resolver;
use crate::providers::{
    is_version_mismatch, kugou, netease, qqmusic, track_cache_key, track_offset_key,
    ProviderConfig, VersionKind,
};
use serde::{Deserialize, Serialize};
use std::fs;
use std::sync::OnceLock;
use std::time::Duration;
use tokio::task::JoinSet;

pub use crate::providers::track_signature;

const NEGATIVE_CACHE_TTL_SECS: i64 = 30 * 60; // 30 minutes (short so transient failures recover quickly)
const REFERENCE_FALLBACK_CACHE_TTL_SECS: i64 = 3 * 24 * 3600; // 3 days
const PLAIN_CACHE_TTL_SECS: i64 = 7 * 24 * 3600; // 7 days
const SYNCED_CACHE_TTL_SECS: i64 = 90 * 24 * 3600; // 90 days
const PROGRESSIVE_GRACE_MS: u64 = 900;
const TIER2_OVERALL_DEADLINE_MS: u64 = 4800;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MatchedLyrics {
    pub raw_lrc: String,
    pub duration: f64,
    /// "override" | "cache:<provider>" | "amll_ttml" | "lrclib_exact" | "lrclib_cleaned"
    /// | "netease_yrc" | "netease" | "qqmusic" | "kugou_krc" | "kugou" | "lrclib_plain"
    pub provider: String,
    #[serde(default)]
    pub is_plain: bool,
    #[serde(default)]
    pub format: LyricFormat,
    /// Optional separate secondary LRC track (e.g. NetEase `tlyric` / `romalrc` or QQ `trans`)
    #[serde(default)]
    pub secondary_lrc: Option<String>,
    /// True when the playing track is a Remix / Speed Up / Slowed / Live version and we fell back
    /// to the original studio track's lyrics as reference (eligible for Auto Tempo-Warp / Tap-Sync).
    #[serde(default)]
    pub is_reference_fallback: bool,
    /// Actual duration reported by the lyrics source itself (distinct from the playing media duration).
    #[serde(default)]
    pub matched_duration: Option<f64>,
    /// Actual song title & artist returned by the matched lyrics source (displayed in Popup for transparency)
    #[serde(default)]
    pub matched_title: String,
    #[serde(default)]
    pub matched_artist: String,
    /// Unified confidence score across providers (0..1150+)
    #[serde(default)]
    pub match_score: f64,
    #[serde(default)]
    pub title_sim: f64,
    #[serde(default)]
    pub artist_sim: f64,
    /// Number of distinct peer providers whose lyric body agrees with this candidate
    #[serde(default)]
    pub consensus_count: usize,
    /// Canonical identity resolved before/during lookup
    #[serde(default)]
    pub resolved_title: String,
    #[serde(default)]
    pub resolved_artist: String,
    #[serde(default)]
    pub resolved_source: String,
    #[serde(default)]
    pub resolved_providers: Vec<String>,
    #[serde(default)]
    pub resolved_keywords: Vec<String>,
    #[serde(default)]
    pub resolved_iso_lang: String,
    #[serde(default)]
    pub ai_reason: String,
    #[serde(default)]
    pub ai_ocr_text: String,
}

#[derive(Debug, Clone, Default)]
pub struct MatchOutcome {
    pub matched: Option<MatchedLyrics>,
    /// Top diverse multi-provider candidates (index 0 == `matched`) kept for YT CC verification & 1-click switching
    pub candidates: Vec<MatchedLyrics>,
    /// Cross-provider timing calibration hint when YT CC isn't available (e.g. Spotify / SMTC)
    pub auto_sync_hint: Option<AlignmentResult>,
    /// Optional studio duration hint from iTunes/Deezer catalog (for Speed Up / Slowed estimation)
    pub studio_duration_hint: Option<f64>,
    pub resolved_title: String,
    pub resolved_artist: String,
    pub resolved_source: String,
    pub resolved_providers: Vec<String>,
    pub resolved_keywords: Vec<String>,
    pub resolved_iso_lang: String,
    pub ai_reason: String,
    pub ai_ocr_text: String,
    pub is_non_music: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DiskCacheEntry {
    #[serde(default)]
    cached_at_unix: i64,
    #[serde(default)]
    not_found: bool,
    #[serde(default)]
    ai_tried: bool,
    matched: Option<MatchedLyrics>,
    #[serde(default)]
    candidates: Vec<MatchedLyrics>,
}

enum CacheLookup {
    Hit(Box<MatchedLyrics>, Vec<MatchedLyrics>),
    NegativeHit,
    Miss,
}

use crate::config::now_unix_secs;

// ================================================================
// Persistent Disk Cache (Duration + Provider-aware TTL) & Manual Overrides
// ================================================================

fn load_override_by_key_in(dir: &std::path::Path, key: &str, duration: f64) -> Option<MatchedLyrics> {
    let path = dir.join(format!("{}.lrc", fnv1a_hex(key)));
    let raw = fs::read_to_string(path).ok()?;
    let trimmed = raw.trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        return None;
    }
    let fmt = detect_lyric_format(trimmed);
    let safe_dur = if duration.is_finite() && duration > 5.0 {
        duration.min(86_400.0)
    } else {
        180.0
    };
    Some(MatchedLyrics {
        raw_lrc: trimmed.to_string(),
        duration: safe_dur,
        provider: "override".to_string(),
        is_plain: fmt == LyricFormat::Plain,
        format: fmt,
        match_score: 2000.0,
        title_sim: 1.0,
        artist_sim: 1.0,
        resolved_source: "Tệp .lrc cục bộ".to_string(),
        ..Default::default()
    })
}

fn is_video_scoped_override_id(video_id: &str) -> bool {
    let vid = video_id.trim();
    !vid.is_empty() && !vid.starts_with("tts:")
}

fn load_manual_override_for_in(
    dir: &std::path::Path,
    video_id: &str,
    sig: &str,
    duration: f64,
) -> Option<MatchedLyrics> {
    if is_video_scoped_override_id(video_id) {
        let vid_key = format!("vid:{}", video_id.trim());
        // Strict video_id isolation: YouTube/YTM videos NEVER inherit another platform's (Spotify) override!
        return load_override_by_key_in(dir, &vid_key, duration);
    }
    let scoped = track_offset_key(sig, duration);
    if scoped != sig {
        if let Some(ov) = load_override_by_key_in(dir, &scoped, duration) {
            return Some(ov);
        }
    }
    load_override_by_key_in(dir, sig, duration)
}

fn has_manual_override_for_in(
    dir: &std::path::Path,
    video_id: &str,
    sig: &str,
    duration: f64,
) -> bool {
    if is_video_scoped_override_id(video_id) {
        let vid_key = format!("vid:{}", video_id.trim());
        return dir.join(format!("{}.lrc", fnv1a_hex(&vid_key))).is_file();
    }
    if sig.is_empty() {
        return false;
    }
    let scoped = track_offset_key(sig, duration);
    dir.join(format!("{}.lrc", fnv1a_hex(&scoped))).is_file()
        || dir.join(format!("{}.lrc", fnv1a_hex(sig))).is_file()
}

fn save_manual_override_for_in(
    dir: &std::path::Path,
    video_id: &str,
    sig: &str,
    duration: f64,
    raw_lrc: &str,
) -> Result<(), String> {
    let key = if is_video_scoped_override_id(video_id) {
        format!("vid:{}", video_id.trim())
    } else {
        track_offset_key(sig, duration)
    };
    let path = dir.join(format!("{}.lrc", fnv1a_hex(&key)));
    let tmp = dir.join(format!("{}.lrc.tmp", fnv1a_hex(&key)));
    let clean = raw_lrc.trim_start_matches('\u{feff}');
    fs::write(&tmp, clean).map_err(|e| format!("write override tmp failed: {e}"))?;
    if fs::rename(&tmp, &path).is_err() {
        let copy_res = fs::copy(&tmp, &path);
        let _ = fs::remove_file(&tmp);
        copy_res.map_err(|e| format!("persist override failed: {e}"))?;
    }
    Ok(())
}

fn clear_manual_override_for_in(
    dir: &std::path::Path,
    video_id: &str,
    sig: &str,
    duration: f64,
) {
    if is_video_scoped_override_id(video_id) {
        // Only remove this specific video's override; NEVER wipe Spotify's `sig|dur` override!
        let vid_key = format!("vid:{}", video_id.trim());
        let _ = fs::remove_file(dir.join(format!("{}.lrc", fnv1a_hex(&vid_key))));
        return;
    }
    let scoped = track_offset_key(sig, duration);
    let _ = fs::remove_file(dir.join(format!("{}.lrc", fnv1a_hex(&scoped))));
    let _ = fs::remove_file(dir.join(format!("{}.lrc", fnv1a_hex(sig))));
}

pub fn load_manual_override_for(video_id: &str, sig: &str, duration: f64) -> Option<MatchedLyrics> {
    load_manual_override_for_in(&overrides_dir(), video_id, sig, duration)
}

pub fn has_manual_override_for(video_id: &str, sig: &str, duration: f64) -> bool {
    has_manual_override_for_in(&overrides_dir(), video_id, sig, duration)
}

pub fn has_manual_override(sig: &str, duration: f64) -> bool {
    has_manual_override_for_in(&overrides_dir(), "", sig, duration)
}

pub fn save_manual_override_for(video_id: &str, sig: &str, duration: f64, raw_lrc: &str) {
    if let Err(e) = save_manual_override_for_in(&overrides_dir(), video_id, sig, duration, raw_lrc)
    {
        crate::logger::log_warn(&format!("Failed to save manual override: {e}"));
    }
}

pub fn clear_manual_override_for(video_id: &str, sig: &str, duration: f64) {
    clear_manual_override_for_in(&overrides_dir(), video_id, sig, duration);
}

pub fn clear_cached_entry(sig: &str, duration: f64, pcfg: ProviderConfig) {
    let scoped = track_cache_key(sig, duration, pcfg);
    let _ = fs::remove_file(cache_dir().join(format!("{}.json", fnv1a_hex(&scoped))));
    let _ = fs::remove_file(cache_dir().join(format!("{}.json", fnv1a_hex(sig))));
}

/// Builds the scoped cache signature for a `TrackContext` (used identically by lookup & refetch clear).
fn scoped_cache_sig_for_ctx(ctx: &TrackContext, base_sig: &str) -> String {
    let mut cache_sig = if let Some((ref ov_t, ref ov_a)) = ctx.manual_override {
        format!("{base_sig}|ov:{}", track_signature(ov_t, ov_a))
    } else if let Some(ref ma) = ctx.music_attribution {
        format!("{base_sig}|cid:{}", track_signature(&ma.track, &ma.artist))
    } else {
        base_sig.to_string()
    };
    // Scope long YouTube compilations & vague/artistless YouTube uploads by video_id
    // with an aligned 2-minute (120s) bucket matching `ai_song` cache keys!
    let clean_vid = ctx.video_id.trim();
    if !clean_vid.is_empty()
        && !clean_vid.starts_with("tts:")
        && !clean_vid.starts_with("ytm:")
        && (ctx.duration >= 600.0 || ctx.artist.trim().is_empty())
    {
        if ctx.duration >= 600.0 && !clean_vid.starts_with("yttrk:") {
            let min_bucket = (ctx.current_position.max(0.0) / 120.0).floor() as u32;
            cache_sig.push_str(&format!("|vid:{clean_vid}|b{min_bucket}"));
        } else {
            cache_sig.push_str(&format!("|vid:{clean_vid}"));
        }
    }
    cache_sig
}

/// Clears all disk cache variants for a track context: active scoped signature (including `|vid:...`),
/// base signature, manual query override (`ov:`), and YouTube Content ID (`cid:`), so Refetch never
/// falls back onto a stale variant key.
pub fn clear_cached_entry_for_ctx(ctx: &TrackContext, duration: f64, pcfg: ProviderConfig) {
    let base_sig = track_signature(&ctx.title, &ctx.artist);
    let scoped = scoped_cache_sig_for_ctx(ctx, &base_sig);
    if !scoped.is_empty() {
        clear_cached_entry(&scoped, duration, pcfg);
    }
    if !base_sig.is_empty() && scoped != base_sig {
        clear_cached_entry(&base_sig, duration, pcfg);
    }
    if let Some((ref ov_t, ref ov_a)) = ctx.manual_override {
        let ov_sig = format!("{base_sig}|ov:{}", track_signature(ov_t, ov_a));
        clear_cached_entry(&ov_sig, duration, pcfg);
    }
    if let Some(ref ma) = ctx.music_attribution {
        let cid_sig = format!("{base_sig}|cid:{}", track_signature(&ma.track, &ma.artist));
        clear_cached_entry(&cid_sig, duration, pcfg);
    }
}

fn evaluate_cache_entry(entry: DiskCacheEntry, now_secs: i64, ai_ready: bool) -> CacheLookup {
    let age = (now_secs - entry.cached_at_unix).max(0);
    if entry.not_found {
        // If user newly enabled AI after an earlier non-AI negative cache hit, re-try with AI!
        if ai_ready && !entry.ai_tried {
            return CacheLookup::Miss;
        }
        return if age < NEGATIVE_CACHE_TTL_SECS {
            CacheLookup::NegativeHit
        } else {
            CacheLookup::Miss
        };
    }

    let Some(mut item) = entry.matched else {
        return CacheLookup::Miss;
    };

    let ttl = if item.is_plain {
        PLAIN_CACHE_TTL_SECS
    } else if item.is_reference_fallback {
        REFERENCE_FALLBACK_CACHE_TTL_SECS
    } else {
        SYNCED_CACHE_TTL_SECS
    };
    if entry.cached_at_unix > 0 && age >= ttl {
        return CacheLookup::Miss;
    }

    if !item.provider.starts_with("cache") {
        item.provider = format!("cache:{}", item.provider);
    }
    let cands = if entry.candidates.is_empty() {
        vec![item.clone()]
    } else {
        entry.candidates
    };
    CacheLookup::Hit(Box::new(item), cands)
}

fn write_cache_file_atomic(path: &std::path::Path, json: &str) {
    crate::config::write_file_atomic(path, json.as_bytes());
}

fn load_cached(cache_key: &str, ai_ready: bool) -> CacheLookup {
    let path = cache_dir().join(format!("{}.json", fnv1a_hex(cache_key)));
    let Ok(raw) = fs::read_to_string(&path) else {
        return CacheLookup::Miss;
    };
    let now = now_unix_secs();

    if let Ok(entry) = serde_json::from_str::<DiskCacheEntry>(&raw) {
        if entry.not_found || entry.matched.is_some() {
            return evaluate_cache_entry(entry, now, ai_ready);
        }
    }

    CacheLookup::Miss
}

fn save_cached(cache_key: &str, matched: &MatchedLyrics, candidates: &[MatchedLyrics]) {
    let path = cache_dir().join(format!("{}.json", fnv1a_hex(cache_key)));
    let entry = DiskCacheEntry {
        cached_at_unix: now_unix_secs(),
        not_found: false,
        ai_tried: false,
        matched: Some(matched.clone()),
        candidates: candidates.iter().take(5).cloned().collect(),
    };
    if let Ok(json) = serde_json::to_string(&entry) {
        write_cache_file_atomic(&path, &json);
    }
}

fn save_negative_cache(cache_key: &str, ai_tried: bool) {
    let path = cache_dir().join(format!("{}.json", fnv1a_hex(cache_key)));
    let entry = DiskCacheEntry {
        cached_at_unix: now_unix_secs(),
        not_found: true,
        ai_tried,
        matched: None,
        candidates: Vec::new(),
    };
    if let Ok(json) = serde_json::to_string(&entry) {
        write_cache_file_atomic(&path, &json);
    }
}

const PERIODIC_PRUNE_INTERVAL: Duration = Duration::from_secs(6 * 3600);

pub struct LyricsFetcher {
    client: OnceLock<reqwest::Client>,
    ai_client: OnceLock<reqwest::Client>,
    amll: AmllProvider,
    last_prune: std::sync::Mutex<std::time::Instant>,
}

enum ProviderOutcome {
    Amll(bool, Option<MatchedLyrics>),
    LrclibExact(bool, Option<MatchedLyrics>),
    LrclibSearch(bool, Vec<LrclibItem>),
    Netease(bool, Option<MatchedLyrics>),
    QqMusic(bool, Option<MatchedLyrics>),
    Kugou(bool, Option<MatchedLyrics>),
}

fn duration_within(matched_dur: Option<f64>, target_dur: Option<f64>, max_delta: f64) -> bool {
    match (matched_dur, target_dur) {
        (Some(m), Some(t)) if m > 5.0 && t > 5.0 => (m - t).abs() <= max_delta,
        _ => true,
    }
}

fn is_word_level_format(fmt: LyricFormat) -> bool {
    matches!(fmt, LyricFormat::Ttml | LyricFormat::Yrc | LyricFormat::Krc)
}

fn provider_id_for_name(provider: &str) -> Option<ProviderId> {
    let stripped = provider.strip_prefix("cache:").unwrap_or(provider);
    ProviderId::from_str_loose(stripped)
}

fn provider_routing_bonus(provider: &str, priority: &[ProviderId]) -> f64 {
    let Some(pid) = provider_id_for_name(provider) else {
        return 0.0;
    };
    match priority.iter().position(|&p| p == pid) {
        Some(0) => 90.0,
        Some(1) => 45.0,
        Some(2) => 15.0,
        _ => 0.0,
    }
}

fn format_quality_bonus(fmt: LyricFormat) -> f64 {
    match fmt {
        LyricFormat::Ttml => 140.0,
        LyricFormat::Yrc => 120.0,
        LyricFormat::Krc => 100.0,
        LyricFormat::Lrc | LyricFormat::Plain => 0.0,
    }
}

/// Checks if a secondary translation track has a compatible duration with the primary synced track
/// so we never attach a 3:40 studio translation onto a 4:40 official MV with a 60s cinematic intro!
fn compatible_secondary(
    candidate: Option<&MatchedLyrics>,
    primary_dur: Option<f64>,
) -> Option<String> {
    let c = candidate?;
    let sec = c.secondary_lrc.as_ref()?;
    if duration_within(c.matched_duration, primary_dur, 4.5) {
        Some(sec.clone())
    } else {
        None
    }
}

struct ProviderPool<'a> {
    amll_res: Option<MatchedLyrics>,
    ex_res: Option<MatchedLyrics>,
    all_lrclib_candidates: &'a [LrclibItem],
    ne_res: Option<MatchedLyrics>,
    qq_res: Option<MatchedLyrics>,
    kg_res: Option<MatchedLyrics>,
    all_hyps: &'a [(String, String)],
    query_tags: &'a std::collections::HashSet<&'static str>,
    target_dur: Option<f64>,
    duration: f64,
    artist_trusted: bool,
    expected_lang: ScriptLang,
    expected_iso_lang: &'a str,
    provider_priority: &'a [ProviderId],
    allow_reference_fallback: bool,
}

struct PoolSelection {
    winner: MatchedLyrics,
    candidates: Vec<MatchedLyrics>,
    timing_hint: Option<AlignmentResult>,
}

/// Unified Cross-Provider Consensus & Timing Arbiter:
/// 1. Collects ALL eligible synced candidates (including top 3 duration-diverse LRCLIB edits).
/// 2. Computes Cross-Provider Content Consensus (`+160..+260` agreement bonus, `-380` wrong-outlier penalty).
/// 3. Ranks by `match_score + format_bonus + provider_routing_bonus + line_bonus + consensus_bonus`.
/// 4. Calibrates timing across agreeing providers (helpful for Spotify/SMTC when YT CC isn't available).
fn rank_and_pick_from_pool(pool: ProviderPool<'_>) -> Option<PoolSelection> {
    let ProviderPool {
        amll_res,
        ex_res,
        all_lrclib_candidates,
        ne_res,
        qq_res,
        kg_res,
        all_hyps,
        query_tags,
        target_dur,
        duration,
        artist_trusted,
        expected_lang,
        expected_iso_lang,
        provider_priority,
        allow_reference_fallback,
    } = pool;
    let eligible =
        |m: &MatchedLyrics| -> bool { allow_reference_fallback || !m.is_reference_fallback };

    // Collect top 3 diverse synced LRCLIB items (preserving both studio & MV-length edits!)
    let mut scored_lrclib: Vec<(MatchedLyrics, f64)> = all_lrclib_candidates
        .iter()
        .filter_map(|it| {
            let detail = lrclib::score_lrclib_item_detailed(
                it,
                all_hyps,
                query_tags,
                target_dur,
                artist_trusted,
                expected_lang,
                expected_iso_lang,
                true,
            )?;
            let cand_label = format!("{} {}", it.track_name, it.album_name);
            let is_ref = is_version_mismatch(&cand_label, query_tags);
            if !allow_reference_fallback && is_ref {
                return None;
            }
            let lrc = it.synced_lyrics.as_ref()?;
            let md = if it.duration > 5.0 {
                Some(it.duration)
            } else {
                None
            };
            Some((
                MatchedLyrics {
                    raw_lrc: lrc.clone(),
                    duration: md.unwrap_or(duration),
                    provider: "lrclib_cleaned".to_string(),
                    is_plain: false,
                    format: LyricFormat::Lrc,
                    secondary_lrc: None,
                    is_reference_fallback: is_ref,
                    matched_duration: md,
                    matched_title: it.track_name.clone(),
                    matched_artist: it.artist_name.clone(),
                    match_score: detail.score,
                    title_sim: detail.title_sim,
                    artist_sim: detail.artist_sim,
                    ..Default::default()
                },
                detail.score,
            ))
        })
        .collect();
    scored_lrclib.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));

    let mut diverse_lrclib: Vec<MatchedLyrics> = Vec::new();
    for (cand, _) in scored_lrclib {
        let duplicate = diverse_lrclib.iter().any(|existing| {
            existing.raw_lrc == cand.raw_lrc
                || (existing.matched_title.eq_ignore_ascii_case(&cand.matched_title)
                    && existing
                        .matched_duration
                        .zip(cand.matched_duration)
                        .is_some_and(|(a, b)| (a - b).abs() < 6.0))
        });
        if !duplicate {
            diverse_lrclib.push(cand);
            if diverse_lrclib.len() >= 3 {
                break;
            }
        }
    }

    let ne_ref = ne_res.clone();
    let qq_ref = qq_res.clone();

    let mut candidates: Vec<MatchedLyrics> = Vec::new();
    for opt in [amll_res, ex_res, ne_res, qq_res, kg_res] {
        if let Some(m) = opt.filter(eligible) {
            candidates.push(m);
        }
    }
    for l_cand in diverse_lrclib {
        let already = candidates.iter().any(|e| {
            canonical_provider_family(&e.provider) == "lrclib"
                && (e.raw_lrc == l_cand.raw_lrc
                    || e.matched_duration
                        .zip(l_cand.matched_duration)
                        .is_some_and(|(a, b)| (a - b).abs() < 4.0)
                        && e.matched_title.eq_ignore_ascii_case(&l_cand.matched_title))
        });
        if !already {
            candidates.push(l_cand);
        }
    }

    pick_best_from_candidates(
        candidates,
        target_dur,
        provider_priority,
        ne_ref.as_ref(),
        qq_ref.as_ref(),
    )
}

/// Shared final pool ranker (used by BOTH single-wave `rank_and_pick_from_pool` AND multi-wave
/// `run_planned_search` so Wave 1 + Wave 2 combined pools preserve consensus, provider routing,
/// AMLL duration guard, bilingual translation attachment, and cross-provider timing calibration).
fn pick_best_from_candidates(
    mut candidates: Vec<MatchedLyrics>,
    target_dur: Option<f64>,
    provider_priority: &[ProviderId],
    ne_ref: Option<&MatchedLyrics>,
    qq_ref: Option<&MatchedLyrics>,
) -> Option<PoolSelection> {
    if candidates.is_empty() {
        return None;
    }

    let has_tight_duration_lrc = candidates.iter().any(|m| {
        m.format != LyricFormat::Ttml
            && !m.is_plain
            && duration_within(m.matched_duration, target_dur, 6.0)
    });

    // Compute Cross-Provider Content Consensus across all distinct providers in the pool
    let consensus = compute_cross_provider_consensus(&candidates);
    for (cand, cons) in candidates.iter_mut().zip(consensus.iter()) {
        cand.consensus_count = cons.agreeing_providers;
    }

    let effective_score = |m: &MatchedLyrics, cons_adj: f64| -> f64 {
        let line_bonus = (count_meaningful_lyric_lines(&m.raw_lrc).min(45) as f64) * 1.5;
        let mut sc = m.match_score
            + format_quality_bonus(m.format)
            + provider_routing_bonus(&m.provider, provider_priority)
            + line_bonus
            + cons_adj;
        // Prefer synced over plain when both enter a combined Wave 1 + Wave 2 pool
        if m.is_plain {
            sc -= 500.0;
        }
        // Guard AMLL against severe duration mismatch (>18s, e.g. 5:00 MV vs 3:25 album TTML)
        // when another provider has a tight duration match!
        if m.format == LyricFormat::Ttml
            && has_tight_duration_lrc
            && !duration_within(m.matched_duration, target_dur, 18.0)
        {
            sc -= 360.0;
        }
        // Slight preference for non-fallback over reference fallback when both are eligible
        if m.is_reference_fallback {
            sc -= 200.0;
        }
        sc
    };

    let mut ranked: Vec<(MatchedLyrics, f64)> = candidates
        .into_iter()
        .zip(consensus)
        .map(|(m, c)| {
            let sc = effective_score(&m, c.bonus_penalty);
            (m, sc)
        })
        .collect();

    ranked.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));

    // Attach duration-checked bilingual secondary track to LRCLIB winners when available
    let ne_from_pool = ne_ref.cloned().or_else(|| {
        ranked
            .iter()
            .find(|(m, _)| canonical_provider_family(&m.provider) == "netease")
            .map(|(m, _)| m.clone())
    });
    let qq_from_pool = qq_ref.cloned().or_else(|| {
        ranked
            .iter()
            .find(|(m, _)| canonical_provider_family(&m.provider) == "qqmusic")
            .map(|(m, _)| m.clone())
    });
    for (cand, _) in &mut ranked {
        if cand.secondary_lrc.is_none()
            && (cand.provider == "lrclib_exact" || cand.provider == "lrclib_cleaned")
        {
            cand.secondary_lrc =
                compatible_secondary(ne_from_pool.as_ref(), cand.matched_duration)
                    .or_else(|| compatible_secondary(qq_from_pool.as_ref(), cand.matched_duration));
        }
    }

    let mut ordered_cands: Vec<MatchedLyrics> = ranked.into_iter().map(|(m, _)| m).collect();
    let winner = ordered_cands[0].clone();
    let timing_hint = calibrate_timing_across_providers(&winner, &ordered_cands, target_dur);
    ordered_cands.truncate(5);

    Some(PoolSelection {
        winner,
        candidates: ordered_cands,
        timing_hint,
    })
}

#[cfg(test)]
fn pick_best_from_pool(pool: ProviderPool<'_>) -> Option<MatchedLyrics> {
    rank_and_pick_from_pool(pool).map(|s| s.winner)
}

fn annotate_resolved(mut m: MatchedLyrics, resolved: &ResolvedTrack) -> MatchedLyrics {
    m.resolved_title = resolved.canonical_title.clone();
    m.resolved_artist = resolved.canonical_artist.clone();
    m.resolved_source = resolved.resolve_source.clone();
    m.resolved_providers = resolved
        .provider_priority
        .iter()
        .map(|p| p.as_str().to_string())
        .collect();
    m.resolved_keywords = resolved.search_keywords.clone();
    m.resolved_iso_lang = resolved.expected_iso_lang.clone();
    m.ai_reason = resolved.ai_reason.clone();
    m.ai_ocr_text = resolved.ai_ocr_text.clone();
    m
}

/// Proactive AI-First policy:
/// Runs AI upfront ONLY when AI is configured & `auto_verify` is enabled, there is no manual
/// title override, AND the track comes from YouTube or SoundCloud (leaving Spotify / Apple Music
/// / local players instant while still keeping AI rescue as fallback!).
pub fn should_run_proactive_ai(ctx: &TrackContext, ai_cfg: &AiConfig) -> bool {
    ai_cfg.is_ready()
        && ai_cfg.auto_verify
        && ctx.manual_override.is_none()
        && resolver::is_youtube_or_soundcloud_track(ctx)
}

/// Returns true ONLY when AI determined the video is non-music OR exclusively recommended YouTube CC.
/// If `is_music == true` and AI returned e.g. `["youtube_cc", "lrclib"]`, online music providers still run!
fn should_abort_online_search_for_youtube_cc(resolved: &ResolvedTrack) -> bool {
    if resolved.is_non_music {
        return true;
    }
    !resolved.provider_priority.is_empty()
        && resolved
            .provider_priority
            .iter()
            .all(|&p| p == ProviderId::YoutubeCc)
}

/// Builds a `ProviderConfig` restricted to a specific ordered subset of providers chosen by AI
/// (respecting user's enabled toggles in `base`), plus its complement for Wave 2 safety fallback.
fn split_ai_provider_waves(
    base: ProviderConfig,
    priority: &[ProviderId],
) -> (ProviderConfig, ProviderConfig) {
    let mut wave1 = ProviderConfig {
        enable_amll: false,
        enable_lrclib: false,
        enable_netease: false,
        enable_qqmusic: false,
        enable_kugou: false,
    };
    let mut picked = 0usize;
    for &pid in priority {
        if picked >= 2 {
            break;
        }
        match pid {
            ProviderId::Amll if base.enable_amll => {
                wave1.enable_amll = true;
                picked += 1;
            }
            ProviderId::Lrclib if base.enable_lrclib => {
                wave1.enable_lrclib = true;
                picked += 1;
            }
            ProviderId::Netease if base.enable_netease => {
                wave1.enable_netease = true;
                picked += 1;
            }
            ProviderId::QqMusic if base.enable_qqmusic => {
                wave1.enable_qqmusic = true;
                picked += 1;
            }
            ProviderId::Kugou if base.enable_kugou => {
                wave1.enable_kugou = true;
                picked += 1;
            }
            _ => {}
        }
    }
    let wave2 = ProviderConfig {
        enable_amll: base.enable_amll && !wave1.enable_amll,
        enable_lrclib: base.enable_lrclib && !wave1.enable_lrclib,
        enable_netease: base.enable_netease && !wave1.enable_netease,
        enable_qqmusic: base.enable_qqmusic && !wave1.enable_qqmusic,
        enable_kugou: base.enable_kugou && !wave1.enable_kugou,
    };
    (wave1, wave2)
}

/// Always prefers the ACTUAL playing media duration over catalog (iTunes/Deezer) studio duration,
/// so MV-length synced LRCs aren't penalized in favor of mismatched studio edits!
fn resolve_target_duration(playing_duration: f64, catalog_duration: Option<f64>) -> Option<f64> {
    if playing_duration > 5.0 && playing_duration.is_finite() {
        Some(playing_duration)
    } else {
        catalog_duration.filter(|&d| d > 5.0 && d.is_finite())
    }
}

struct RaceResult {
    any_network_ok: bool,
    winner: Option<MatchedLyrics>,
    candidates: Vec<MatchedLyrics>,
    timing_hint: Option<AlignmentResult>,
}

fn merge_candidate_lists(
    mut primary: Vec<MatchedLyrics>,
    secondary: Vec<MatchedLyrics>,
) -> Vec<MatchedLyrics> {
    for cand in secondary {
        let dup = primary.iter().any(|p| {
            canonical_provider_family(&p.provider) == canonical_provider_family(&cand.provider)
                && p.raw_lrc == cand.raw_lrc
        });
        if !dup {
            primary.push(cand);
        }
    }
    primary.truncate(5);
    primary
}

impl LyricsFetcher {
    pub fn new() -> Self {
        Self {
            client: OnceLock::new(),
            ai_client: OnceLock::new(),
            amll: AmllProvider::new(),
            last_prune: std::sync::Mutex::new(std::time::Instant::now()),
        }
    }

    fn maybe_schedule_periodic_cache_prune(&self) {
        let should_prune = self
            .last_prune
            .lock()
            .map(|mut t| {
                if t.elapsed() >= PERIODIC_PRUNE_INTERVAL {
                    *t = std::time::Instant::now();
                    true
                } else {
                    false
                }
            })
            .unwrap_or(false);
        if should_prune {
            tokio::task::spawn_blocking(|| {
                crate::config::prune_disk_cache(90, 800);
                crate::config::prune_resolve_cache(30, 600);
                crate::config::prune_dsp_word_cache(90, 600);
            });
        }
    }

    /// Lazily builds the shared HTTP client on first network need so cached tracks,
    /// local `.lrc` overrides, Showcase, and YouTube CC never load Windows TLS/Schannel DLLs.
    fn http_client(&self) -> reqwest::Client {
        self.client
            .get_or_init(|| {
                reqwest::Client::builder()
                    .user_agent(concat!(
                        "FloatLyric/",
                        env!("CARGO_PKG_VERSION"),
                        " (https://github.com/AcAndie/Float_Lyric)"
                    ))
                    .timeout(Duration::from_secs(7))
                    .pool_max_idle_per_host(1)
                    .pool_idle_timeout(Duration::from_secs(15))
                    .build()
                    .unwrap_or_else(|e| {
                        crate::logger::log_warn(&format!(
                            "Custom reqwest client build failed ({e}); building minimal timed client"
                        ));
                        reqwest::Client::builder()
                            .timeout(Duration::from_secs(7))
                            .build()
                            .expect("fallback reqwest client with timeout")
                    })
            })
            .clone()
    }

    /// Dedicated no-redirect HTTP client for AI endpoints & thumbnails so HTTP 3xx redirects
    /// can never bypass `validate_ai_base_url` / `verify_ai_endpoint_dns` SSRF checks.
    fn ai_http_client(&self) -> reqwest::Client {
        self.ai_client
            .get_or_init(|| {
                reqwest::Client::builder()
                    .user_agent(concat!(
                        "FloatLyric/",
                        env!("CARGO_PKG_VERSION"),
                        " (https://github.com/AcAndie/Float_Lyric)"
                    ))
                    .redirect(reqwest::redirect::Policy::none())
                    .timeout(Duration::from_secs(15))
                    .pool_max_idle_per_host(1)
                    .pool_idle_timeout(Duration::from_secs(15))
                    .build()
                    .unwrap_or_else(|e| {
                        crate::logger::log_warn(&format!(
                            "Custom AI reqwest client build failed ({e}); building minimal no-redirect client"
                        ));
                        reqwest::Client::builder()
                            .redirect(reqwest::redirect::Policy::none())
                            .timeout(Duration::from_secs(15))
                            .build()
                            .expect("fallback no-redirect AI client")
                    })
            })
            .clone()
    }

    pub fn warmup_background(&self, pcfg: ProviderConfig) {
        if pcfg.enable_amll {
            self.amll
                .trigger_background_refresh_if_needed(|| self.http_client());
        }
    }

    pub async fn extract_compilation_tracklist_with_ai(
        &self,
        req: &AiTracklistRequest,
        ai_cfg: &AiConfig,
    ) -> AiTracklistResponse {
        let client = self.ai_http_client();
        resolver::extract_tracklist_with_ai(&client, req, ai_cfg).await
    }

    pub async fn list_ai_models(&self, req: &AiModelsRequest) -> AiModelsResponse {
        let client = self.ai_http_client();
        resolver::list_ai_models(&client, req).await
    }

    /// Executes an AI-directed plan faithfully in 2 waves:
    /// - Wave 1: queries the top 1-2 platforms AI picked, using AI's title/artist AND exact `search_keywords`.
    /// - Wave 2: runs on the remaining enabled platforms if Wave 1 didn't yield a consensus-confirmed or
    ///   very strong synced match, enabling cross-provider verification and timing calibration.
    async fn run_planned_search(
        &self,
        client: &reqwest::Client,
        resolved: &ResolvedTrack,
        duration: f64,
        pcfg: ProviderConfig,
    ) -> RaceResult {
        if !resolved.ai_directed || resolved.provider_priority.is_empty() {
            return self.run_provider_race(client, resolved, duration, pcfg).await;
        }

        let (wave1_cfg, wave2_cfg) = split_ai_provider_waves(pcfg, &resolved.provider_priority);
        if wave1_cfg.bitmask() == 0 {
            return self.run_provider_race(client, resolved, duration, pcfg).await;
        }

        let r1 = self
            .run_provider_race(client, resolved, duration, wave1_cfg)
            .await;
        if let Some(ref m1) = r1.winner {
            if !m1.is_plain && m1.match_score >= 760.0 && (m1.consensus_count >= 1 || wave2_cfg.bitmask() == 0) {
                return r1;
            }
        }

        if wave2_cfg.bitmask() == 0 {
            return r1;
        }

        let r2 = self
            .run_provider_race(client, resolved, duration, wave2_cfg)
            .await;
        let combined_net = r1.any_network_ok || r2.any_network_ok;
        let combined_pool = merge_candidate_lists(r1.candidates, r2.candidates);
        let target_dur = resolve_target_duration(duration, resolved.canonical_duration);

        // Re-rank the unified Wave 1 + Wave 2 pool through `pick_best_from_candidates` so consensus,
        // provider routing bonus, AMLL duration guard, bilingual attachment, and timing calibration all apply!
        if let Some(sel) =
            pick_best_from_candidates(combined_pool, target_dur, &resolved.provider_priority, None, None)
        {
            return RaceResult {
                any_network_ok: combined_net,
                winner: Some(sel.winner),
                candidates: sel.candidates,
                timing_hint: sel.timing_hint.or(r1.timing_hint).or(r2.timing_hint),
            };
        }
        RaceResult {
            any_network_ok: combined_net,
            winner: r1.winner.or(r2.winner),
            candidates: Vec::new(),
            timing_hint: r1.timing_hint.or(r2.timing_hint),
        }
    }

    async fn run_provider_race(
        &self,
        client: &reqwest::Client,
        resolved: &ResolvedTrack,
        duration: f64,
        pcfg: ProviderConfig,
    ) -> RaceResult {
        let target_dur = resolve_target_duration(duration, resolved.canonical_duration);
        let query_tags = resolved.query_tags.clone();
        let is_remix_query = resolved.version_kind != VersionKind::Original;
        let artist_trusted = resolved.artist_trusted;
        let expected_lang = resolved.expected_lang;
        let expected_iso_lang = resolved.expected_iso_lang.clone();

        // Combine version-preserving hypotheses first (if remix) followed by base hypotheses
        let mut all_hyps: Vec<(String, String)> = Vec::new();
        for h in &resolved.remix_hyps {
            all_hyps.push(h.clone());
        }
        for h in &resolved.base_hyps {
            if !all_hyps.contains(h) {
                all_hyps.push(h.clone());
            }
        }
        if all_hyps.is_empty() {
            return RaceResult {
                any_network_ok: false,
                winner: None,
                candidates: Vec::new(),
                timing_hint: None,
            };
        }

        let mut any_network_ok = false;
        let mut set: JoinSet<ProviderOutcome> = JoinSet::new();

        // Tier 2: Spawn ALL enabled providers into a single Progressive JoinSet
        if pcfg.enable_amll {
            let amll = self.amll.clone();
            let c = client.clone();
            let h = all_hyps.clone();
            let tags = query_tags.clone();
            let iso = expected_iso_lang.clone();
            let amll_dur = target_dur.unwrap_or(duration);
            set.spawn(async move {
                let (ok, res) = amll
                    .search(c, h, tags, amll_dur, artist_trusted, expected_lang, iso)
                    .await;
                ProviderOutcome::Amll(ok, res)
            });
        }

        if pcfg.enable_lrclib {
            if let Some((t, a)) = all_hyps.iter().find(|(_, a)| !a.is_empty()) {
                let c = client.clone();
                let tt = t.clone();
                let aa = a.clone();
                let alb = resolved.canonical_album.clone();
                let tags = query_tags.clone();
                let iso = expected_iso_lang.clone();
                set.spawn(async move {
                    let (ok, res) = lrclib::fetch_exact(
                        c,
                        tt,
                        aa,
                        alb,
                        duration,
                        target_dur,
                        tags,
                        artist_trusted,
                        expected_lang,
                        iso,
                    )
                    .await;
                    ProviderOutcome::LrclibExact(ok, res)
                });
            }

            // Structured search + free-text `?q=` search (critical when artist differs slightly or came from YouTube!)
            let mut search_targets: Vec<(String, String)> = Vec::new();
            if let Some(rh) = resolved.remix_hyps.first() {
                search_targets.push(rh.clone());
            }
            for bh in resolved
                .base_hyps
                .iter()
                .take(if is_remix_query { 2 } else { 3 })
            {
                if !search_targets.contains(bh) {
                    search_targets.push(bh.clone());
                }
            }
            for (idx, hyp) in search_targets.into_iter().enumerate() {
                let c = client.clone();
                let hyp_clone = hyp.clone();
                set.spawn(async move {
                    let (ok, items) = lrclib::fetch_search(c, Some(hyp_clone), false).await;
                    ProviderOutcome::LrclibSearch(ok, items)
                });
                // Also fire free-text `?q=` for the top hypothesis when artist is present
                if idx == 0 && !hyp.1.is_empty() {
                    let c2 = client.clone();
                    set.spawn(async move {
                        let (ok, items) = lrclib::fetch_search(c2, Some(hyp), true).await;
                        ProviderOutcome::LrclibSearch(ok, items)
                    });
                }
            }
            // Execute explicit AI-supplied search_keywords directly on LRCLIB `?q=`!
            for kw in resolved.search_keywords.iter().take(2) {
                let c_kw = client.clone();
                let kw_str = kw.clone();
                set.spawn(async move {
                    let (ok, items) =
                        lrclib::fetch_search(c_kw, Some((kw_str, String::new())), true).await;
                    ProviderOutcome::LrclibSearch(ok, items)
                });
            }
        }

        // Primary search targets for NetEase / QQ / Kugou:
        // Each tuple is `(score_title, score_artist, api_query_override)`.
        // Keeping canonical `(title, artist)` separate from `api_query_override` prevents AI
        // `search_keywords` like `"Idol YOASOBI"` from diluting `token_similarity("Idol YOASOBI", "Idol")`!
        let mut asian_targets: Vec<(String, String, Option<String>)> = Vec::new();
        if let Some((rt, ra)) = resolved.remix_hyps.first() {
            asian_targets.push((rt.clone(), ra.clone(), None));
        }
        if let Some((bt0, ba0)) = resolved.base_hyps.first() {
            if !asian_targets
                .iter()
                .any(|(t, a, q)| q.is_none() && t == bt0 && a == ba0)
            {
                asian_targets.push((bt0.clone(), ba0.clone(), None));
            }
        }
        if !artist_trusted {
            if let Some((bt1, ba1)) = resolved.base_hyps.get(1) {
                if !asian_targets
                    .iter()
                    .any(|(t, a, q)| q.is_none() && t == bt1 && a == ba1)
                {
                    asian_targets.push((bt1.clone(), ba1.clone(), None));
                }
            }
        }
        if resolved.ai_directed {
            let (canon_t, canon_a) = resolved
                .base_hyps
                .first()
                .cloned()
                .unwrap_or_else(|| {
                    (
                        resolved.canonical_title.clone(),
                        resolved.canonical_artist.clone(),
                    )
                });
            for kw in resolved.search_keywords.iter().take(2) {
                let already_covered = asian_targets.iter().any(|(t, a, q)| {
                    let effective_q = q.as_deref().map(str::to_string).unwrap_or_else(|| {
                        if a.is_empty() {
                            t.clone()
                        } else {
                            format!("{t} {a}")
                        }
                    });
                    effective_q.eq_ignore_ascii_case(kw)
                });
                if !already_covered {
                    asian_targets.push((canon_t.clone(), canon_a.clone(), Some(kw.clone())));
                }
            }
        }

        for (ht, ha, q_override) in asian_targets {
            if pcfg.enable_netease {
                let c = client.clone();
                let t = ht.clone();
                let a = ha.clone();
                let qo = q_override.clone();
                let tags = query_tags.clone();
                let iso = expected_iso_lang.clone();
                set.spawn(async move {
                    let (ok, res) = netease::search(
                        c,
                        t,
                        a,
                        qo,
                        target_dur,
                        tags,
                        artist_trusted,
                        expected_lang,
                        iso,
                    )
                    .await;
                    ProviderOutcome::Netease(ok, res)
                });
            }
            if pcfg.enable_qqmusic {
                let c = client.clone();
                let t = ht.clone();
                let a = ha.clone();
                let qo = q_override.clone();
                let tags = query_tags.clone();
                let iso = expected_iso_lang.clone();
                set.spawn(async move {
                    let (ok, res) = qqmusic::search(
                        c,
                        t,
                        a,
                        qo,
                        target_dur,
                        tags,
                        artist_trusted,
                        expected_lang,
                        iso,
                    )
                    .await;
                    ProviderOutcome::QqMusic(ok, res)
                });
            }
            if pcfg.enable_kugou {
                let c = client.clone();
                let t = ht.clone();
                let a = ha.clone();
                let qo = q_override;
                let tags = query_tags.clone();
                let iso = expected_iso_lang.clone();
                set.spawn(async move {
                    let (ok, res) = kugou::search(
                        c,
                        t,
                        a,
                        qo,
                        target_dur,
                        tags,
                        artist_trusted,
                        expected_lang,
                        iso,
                    )
                    .await;
                    ProviderOutcome::Kugou(ok, res)
                });
            }
        }

        let mut amll_res: Option<MatchedLyrics> = None;
        let mut ex_res: Option<MatchedLyrics> = None;
        let mut all_lrclib_candidates: Vec<LrclibItem> = Vec::new();
        let mut ne_res: Option<MatchedLyrics> = None;
        let mut qq_res: Option<MatchedLyrics> = None;
        let mut kg_res: Option<MatchedLyrics> = None;

        let keep_better = |slot: &mut Option<MatchedLyrics>, incoming: Option<MatchedLyrics>| {
            let Some(cand) = incoming else {
                return;
            };
            let replace = match slot {
                None => true,
                Some(cur) => {
                    let cur_eff = cur.match_score + format_quality_bonus(cur.format);
                    let cand_eff = cand.match_score + format_quality_bonus(cand.format);
                    (cur.is_reference_fallback && !cand.is_reference_fallback)
                        || (cur.is_reference_fallback == cand.is_reference_fallback
                            && cand_eff > cur_eff)
                }
            };
            if replace {
                *slot = Some(cand);
            }
        };

        let is_high_confidence_instant_win = |m: &MatchedLyrics| -> bool {
            if m.is_reference_fallback || !is_word_level_format(m.format) {
                return false;
            }
            let artist_ok = !artist_trusted
                || resolved.canonical_artist.is_empty()
                || m.artist_sim >= 0.55;
            let dur_limit = if m.format == LyricFormat::Ttml {
                12.0
            } else {
                6.0
            };
            m.title_sim >= 0.85
                && artist_ok
                && m.match_score >= 820.0
                && duration_within(m.matched_duration, target_dur, dur_limit)
        };

        let enabled_provider_count = pcfg.bitmask().count_ones();
        let overall_deadline =
            tokio::time::Instant::now() + Duration::from_millis(TIER2_OVERALL_DEADLINE_MS);
        let mut grace_deadline: Option<tokio::time::Instant> = None;

        while !set.is_empty() {
            let effective_deadline = match grace_deadline {
                Some(g) => g.min(overall_deadline),
                None => overall_deadline,
            };
            let next_res = tokio::time::timeout_at(effective_deadline, set.join_next()).await;
            let outcome = match next_res {
                Ok(Some(Ok(out))) => out,
                Ok(Some(Err(_))) => continue,
                Ok(None) | Err(_) => break,
            };

            match outcome {
                ProviderOutcome::Amll(ok, res) => {
                    any_network_ok |= ok;
                    keep_better(&mut amll_res, res);
                }
                ProviderOutcome::LrclibExact(ok, res) => {
                    any_network_ok |= ok;
                    keep_better(&mut ex_res, res);
                }
                ProviderOutcome::LrclibSearch(ok, items) => {
                    any_network_ok |= ok;
                    all_lrclib_candidates.extend(items);
                }
                ProviderOutcome::Netease(ok, res) => {
                    any_network_ok |= ok;
                    keep_better(&mut ne_res, res);
                }
                ProviderOutcome::QqMusic(ok, res) => {
                    any_network_ok |= ok;
                    keep_better(&mut qq_res, res);
                }
                ProviderOutcome::Kugou(ok, res) => {
                    any_network_ok |= ok;
                    keep_better(&mut kg_res, res);
                }
            }

            let lrclib_has_strong = ex_res
                .as_ref()
                .is_some_and(|m| !m.is_reference_fallback && m.match_score >= 720.0)
                || all_lrclib_candidates.iter().any(|it| {
                    lrclib::score_lrclib_item_detailed(
                        it,
                        &all_hyps,
                        &query_tags,
                        target_dur,
                        artist_trusted,
                        expected_lang,
                        &expected_iso_lang,
                        true,
                    )
                    .is_some_and(|d| d.score >= 720.0)
                        && !is_version_mismatch(
                            &format!("{} {}", it.track_name, it.album_name),
                            &query_tags,
                        )
                });
            let distinct_strong_providers = usize::from(amll_res.as_ref().is_some_and(|m| !m.is_reference_fallback))
                + usize::from(lrclib_has_strong)
                + usize::from(ne_res.as_ref().is_some_and(|m| !m.is_reference_fallback && m.match_score >= 700.0))
                + usize::from(qq_res.as_ref().is_some_and(|m| !m.is_reference_fallback && m.match_score >= 700.0))
                + usize::from(kg_res.as_ref().is_some_and(|m| !m.is_reference_fallback && m.match_score >= 700.0));

            let has_instant_word_level = amll_res.as_ref().is_some_and(is_high_confidence_instant_win)
                || ne_res.as_ref().is_some_and(is_high_confidence_instant_win)
                || kg_res.as_ref().is_some_and(is_high_confidence_instant_win);

            // Wait for at least 2 distinct providers (or the 900ms grace window) before early-exiting
            // so cross-provider consensus & timing calibration can verify the word-level winner!
            if has_instant_word_level && (enabled_provider_count <= 1 || distinct_strong_providers >= 2) {
                break;
            }

            if grace_deadline.is_none() {
                let has_strong_synced = has_instant_word_level
                    || lrclib_has_strong
                    || qq_res
                        .as_ref()
                        .is_some_and(|m| !m.is_reference_fallback && m.match_score >= 760.0)
                    || ne_res
                        .as_ref()
                        .is_some_and(|m| !m.is_reference_fallback && m.match_score >= 760.0)
                    || kg_res
                        .as_ref()
                        .is_some_and(|m| !m.is_reference_fallback && m.match_score >= 760.0);
                if has_strong_synced {
                    grace_deadline = Some(
                        tokio::time::Instant::now() + Duration::from_millis(PROGRESSIVE_GRACE_MS),
                    );
                }
            }
        }
        set.abort_all();

        // Pass 1: Prefer an EXACT version match (not a reference fallback!)
        if let Some(sel) = rank_and_pick_from_pool(ProviderPool {
            amll_res: amll_res.clone(),
            ex_res: ex_res.clone(),
            all_lrclib_candidates: &all_lrclib_candidates,
            ne_res: ne_res.clone(),
            qq_res: qq_res.clone(),
            kg_res: kg_res.clone(),
            all_hyps: &all_hyps,
            query_tags: &query_tags,
            target_dur,
            duration,
            artist_trusted,
            expected_lang,
            expected_iso_lang: &expected_iso_lang,
            provider_priority: &resolved.provider_priority,
            allow_reference_fallback: false,
        }) {
            return RaceResult {
                any_network_ok,
                winner: Some(sel.winner),
                candidates: sel.candidates,
                timing_hint: sel.timing_hint,
            };
        }

        // Tier 3: Additional hypothesis fallback (when artist_trusted skipped base_hyps[1] or native alt title is at index 2)
        let t3_hyp = if artist_trusted {
            resolved.base_hyps.get(1)
        } else {
            resolved.base_hyps.get(2)
        };
        if let Some((ht, ha)) = t3_hyp {
            let mut t3_set: JoinSet<ProviderOutcome> = JoinSet::new();
            if pcfg.enable_netease {
                let c = client.clone();
                let t = ht.clone();
                let a = ha.clone();
                let tags = query_tags.clone();
                let iso = expected_iso_lang.clone();
                t3_set.spawn(async move {
                    let (ok, res) = netease::search(
                        c,
                        t,
                        a,
                        None,
                        target_dur,
                        tags,
                        false,
                        expected_lang,
                        iso,
                    )
                    .await;
                    ProviderOutcome::Netease(ok, res)
                });
            }
            if pcfg.enable_qqmusic {
                let c = client.clone();
                let t = ht.clone();
                let a = ha.clone();
                let tags = query_tags.clone();
                let iso = expected_iso_lang.clone();
                t3_set.spawn(async move {
                    let (ok, res) = qqmusic::search(
                        c,
                        t,
                        a,
                        None,
                        target_dur,
                        tags,
                        false,
                        expected_lang,
                        iso,
                    )
                    .await;
                    ProviderOutcome::QqMusic(ok, res)
                });
            }
            if pcfg.enable_kugou {
                let c = client.clone();
                let t = ht.clone();
                let a = ha.clone();
                let tags = query_tags.clone();
                let iso = expected_iso_lang.clone();
                t3_set.spawn(async move {
                    let (ok, res) = kugou::search(
                        c,
                        t,
                        a,
                        None,
                        target_dur,
                        tags,
                        false,
                        expected_lang,
                        iso,
                    )
                    .await;
                    ProviderOutcome::Kugou(ok, res)
                });
            }
            let t3_deadline = tokio::time::Instant::now() + Duration::from_millis(3200);
            while !t3_set.is_empty() {
                match tokio::time::timeout_at(t3_deadline, t3_set.join_next()).await {
                    Ok(Some(Ok(ProviderOutcome::Netease(ok, res)))) => {
                        any_network_ok |= ok;
                        keep_better(&mut ne_res, res);
                    }
                    Ok(Some(Ok(ProviderOutcome::QqMusic(ok, res)))) => {
                        any_network_ok |= ok;
                        keep_better(&mut qq_res, res);
                    }
                    Ok(Some(Ok(ProviderOutcome::Kugou(ok, res)))) => {
                        any_network_ok |= ok;
                        keep_better(&mut kg_res, res);
                    }
                    Ok(Some(Ok(_))) | Ok(Some(Err(_))) => continue,
                    Ok(None) | Err(_) => break,
                }
                if ne_res
                    .as_ref()
                    .is_some_and(|m| !m.is_reference_fallback && m.match_score >= 760.0)
                    || qq_res
                        .as_ref()
                        .is_some_and(|m| !m.is_reference_fallback && m.match_score >= 760.0)
                    || kg_res
                        .as_ref()
                        .is_some_and(|m| !m.is_reference_fallback && m.match_score >= 760.0)
                {
                    break;
                }
            }
            t3_set.abort_all();

            if let Some(sel_t3) = rank_and_pick_from_pool(ProviderPool {
                amll_res: None,
                ex_res: None,
                all_lrclib_candidates: &[],
                ne_res: ne_res.clone(),
                qq_res: qq_res.clone(),
                kg_res: kg_res.clone(),
                all_hyps: &all_hyps,
                query_tags: &query_tags,
                target_dur,
                duration,
                artist_trusted: false,
                expected_lang,
                expected_iso_lang: &expected_iso_lang,
                provider_priority: &resolved.provider_priority,
                allow_reference_fallback: false,
            }) {
                return RaceResult {
                    any_network_ok,
                    winner: Some(sel_t3.winner),
                    candidates: sel_t3.candidates,
                    timing_hint: sel_t3.timing_hint,
                };
            }
        }

        // Pass 2 (Remix Reference Fallback)
        if is_remix_query {
            if let Some(mut sel_ref) = rank_and_pick_from_pool(ProviderPool {
                amll_res,
                ex_res,
                all_lrclib_candidates: &all_lrclib_candidates,
                ne_res,
                qq_res,
                kg_res,
                all_hyps: &all_hyps,
                query_tags: &query_tags,
                target_dur,
                duration,
                artist_trusted,
                expected_lang,
                expected_iso_lang: &expected_iso_lang,
                provider_priority: &resolved.provider_priority,
                allow_reference_fallback: true,
            }) {
                sel_ref.winner.is_reference_fallback = true;
                for c in &mut sel_ref.candidates {
                    c.is_reference_fallback = true;
                }
                return RaceResult {
                    any_network_ok,
                    winner: Some(sel_ref.winner),
                    candidates: sel_ref.candidates,
                    timing_hint: sel_ref.timing_hint,
                };
            }
        }

        // Tier 4: Last-resort LRCLIB plainLyrics fallback
        if let Some((best_plain, detail)) = all_lrclib_candidates
            .iter()
            .filter_map(|it| {
                lrclib::score_lrclib_item_detailed(
                    it,
                    &all_hyps,
                    &query_tags,
                    target_dur,
                    artist_trusted,
                    expected_lang,
                    &expected_iso_lang,
                    false,
                )
                .map(|d| (it, d))
            })
            .max_by(|a, b| {
                a.1.score
                    .partial_cmp(&b.1.score)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
        {
            if let Some(ref plain) = best_plain.plain_lyrics {
                if !plain.trim().is_empty() {
                    let md = if best_plain.duration > 5.0 {
                        Some(best_plain.duration)
                    } else {
                        None
                    };
                    let plain_m = MatchedLyrics {
                        raw_lrc: plain.clone(),
                        duration: md.unwrap_or(duration),
                        provider: "lrclib_plain".to_string(),
                        is_plain: true,
                        format: LyricFormat::Plain,
                        secondary_lrc: None,
                        is_reference_fallback: is_remix_query,
                        matched_duration: md,
                        matched_title: best_plain.track_name.clone(),
                        matched_artist: best_plain.artist_name.clone(),
                        match_score: detail.score,
                        title_sim: detail.title_sim,
                        artist_sim: detail.artist_sim,
                        ..Default::default()
                    };
                    return RaceResult {
                        any_network_ok,
                        winner: Some(plain_m.clone()),
                        candidates: vec![plain_m],
                        timing_hint: None,
                    };
                }
            }
        }

        RaceResult {
            any_network_ok,
            winner: None,
            candidates: Vec::new(),
            timing_hint: None,
        }
    }

    /// Full 3-Stage Track Identification + Progressive Multi-Provider Lyrics Matcher:
    /// 0. User dropped/saved manual override (.lrc / .ttml / .yrc / .krc)
    /// 1. Disk cache (`v3|` keyed by sig, duration bucket, provider mask, and manual query override)
    /// 2. Proactive AI-First (for YouTube & SoundCloud when AI `auto_verify` is enabled, with Multimodal
    ///    Vision Thumbnail + Video Frame + CC excerpt + full metadata), OR Stage A+B (Local + iTunes/Deezer)
    /// 3. Progressive multi-provider race (AMLL / LRCLIB / QQ / NetEase / Kugou) with unified score & language guard
    /// 4. Stage C automatic AI fallback if Stage A+B failed to get a strong synced match
    pub async fn match_track_with_context(
        &self,
        ctx: TrackContext,
        bypass_cache: bool,
        force_ai: bool,
        debounce_ms: u64,
        pcfg: ProviderConfig,
        ai_cfg: AiConfig,
    ) -> MatchOutcome {
        self.maybe_schedule_periodic_cache_prune();

        let base_sig = track_signature(&ctx.title, &ctx.artist);
        let cache_sig = scoped_cache_sig_for_ctx(&ctx, &base_sig);
        let cache_key = track_cache_key(&cache_sig, ctx.duration, pcfg);

        // Tier 0: Permanent user manual .lrc/.ttml override (loaded via spawn_blocking; bypassed on force_ai)
        if !force_ai {
            let ov_vid = ctx.video_id.clone();
            let ov_sig = base_sig.clone();
            let ov_dur = ctx.duration;
            if let Ok(Some(ov)) = tokio::task::spawn_blocking(move || {
                load_manual_override_for(&ov_vid, &ov_sig, ov_dur)
            })
            .await
            {
                return MatchOutcome {
                    resolved_title: ctx.title,
                    resolved_artist: ctx.artist,
                    resolved_source: "Tệp .lrc cục bộ".to_string(),
                    resolved_providers: Vec::new(),
                    resolved_keywords: Vec::new(),
                    resolved_iso_lang: String::new(),
                    ai_reason: String::new(),
                    ai_ocr_text: String::new(),
                    is_non_music: false,
                    candidates: vec![ov.clone()],
                    auto_sync_hint: None,
                    studio_duration_hint: None,
                    matched: Some(ov),
                };
            }
        }

        // Tier 1: Local disk cache via spawn_blocking (skip when bypass_cache or force_ai)
        let ai_ready = ai_cfg.is_ready();
        let proactive_ai = should_run_proactive_ai(&ctx, &ai_cfg);
        if !bypass_cache && !force_ai {
            let ck = cache_key.clone();
            let cached_res = tokio::task::spawn_blocking(move || load_cached(&ck, ai_ready))
                .await
                .unwrap_or(CacheLookup::Miss);
            match cached_res {
                CacheLookup::Hit(cached_box, cached_cands) => {
                    let cached = *cached_box;
                    // If user enabled AI auto-verify for YouTube/SoundCloud and the cached hit came
                    // from an older non-AI guess, let AI verify it once and refresh the cache!
                    let needs_ai_upgrade =
                        proactive_ai && !cached.resolved_source.starts_with("AI");
                    if !needs_ai_upgrade {
                        let target_dur = resolve_target_duration(ctx.duration, None);
                        let timing_hint =
                            calibrate_timing_across_providers(&cached, &cached_cands, target_dur);
                        return MatchOutcome {
                            resolved_title: if cached.resolved_title.is_empty() {
                                ctx.title
                            } else {
                                cached.resolved_title.clone()
                            },
                            resolved_artist: if cached.resolved_artist.is_empty() {
                                ctx.artist
                            } else {
                                cached.resolved_artist.clone()
                            },
                            resolved_source: if cached.resolved_source.is_empty() {
                                "Cache".to_string()
                            } else {
                                cached.resolved_source.clone()
                            },
                            resolved_providers: cached.resolved_providers.clone(),
                            resolved_keywords: cached.resolved_keywords.clone(),
                            resolved_iso_lang: cached.resolved_iso_lang.clone(),
                            ai_reason: cached.ai_reason.clone(),
                            ai_ocr_text: cached.ai_ocr_text.clone(),
                            is_non_music: false,
                            candidates: cached_cands,
                            auto_sync_hint: timing_hint,
                            studio_duration_hint: cached.matched_duration,
                            matched: Some(cached),
                        };
                    }
                }
                CacheLookup::NegativeHit => {
                    let local = resolver::resolve_local(&ctx);
                    return MatchOutcome {
                        resolved_title: local.canonical_title,
                        resolved_artist: local.canonical_artist,
                        resolved_source: local.resolve_source,
                        resolved_providers: local
                            .provider_priority
                            .iter()
                            .map(|p| p.as_str().to_string())
                            .collect(),
                        resolved_keywords: local.search_keywords,
                        resolved_iso_lang: local.expected_iso_lang,
                        ai_reason: String::new(),
                        ai_ocr_text: String::new(),
                        is_non_music: false,
                        candidates: Vec::new(),
                        auto_sync_hint: None,
                        studio_duration_hint: local.canonical_duration,
                        matched: None,
                    };
                }
                CacheLookup::Miss => {}
            }
        }

        // Brief debounce on brand-new uncached YouTube/SoundCloud tracks so rapid skipping fires 0 API calls
        // AND YouTube's async VIDEO_META + Video Frame arrive before the single AI Vision call!
        if debounce_ms > 0 && !force_ai && proactive_ai {
            tokio::time::sleep(Duration::from_millis(debounce_ms)).await;
        }

        let client = self.http_client();
        let ai_client = self.ai_http_client();
        let mut ai_ran = false;
        let mut resolved = if (force_ai || proactive_ai) && ai_ready {
            let local = resolver::resolve_local(&ctx);
            ai_ran = true;
            match resolver::resolve_with_ai(&ai_client, &ctx, &ai_cfg, &local, force_ai || bypass_cache)
                .await
            {
                Some(ai_res) => {
                    if should_abort_online_search_for_youtube_cc(&ai_res) {
                        return MatchOutcome {
                            resolved_title: ai_res.canonical_title,
                            resolved_artist: ai_res.canonical_artist,
                            resolved_source: ai_res.resolve_source,
                            resolved_providers: vec!["youtube_cc".to_string()],
                            resolved_keywords: ai_res.search_keywords,
                            resolved_iso_lang: ai_res.expected_iso_lang,
                            ai_reason: ai_res.ai_reason,
                            ai_ocr_text: ai_res.ai_ocr_text,
                            is_non_music: true,
                            candidates: Vec::new(),
                            auto_sync_hint: None,
                            studio_duration_hint: ai_res.canonical_duration,
                            matched: None,
                        };
                    }
                    ai_res
                }
                None => {
                    // Graceful fallback when AI fails (quota 429 / offline / timeout)
                    resolver::resolve_local_and_catalog(&client, &ctx, bypass_cache).await
                }
            }
        } else {
            resolver::resolve_local_and_catalog(&client, &ctx, bypass_cache).await
        };

        let race1 = self
            .run_planned_search(&client, &resolved, ctx.duration, pcfg)
            .await;
        let mut any_network_ok = race1.any_network_ok;
        let mut best_match = race1.winner;
        let mut best_candidates = race1.candidates;
        let mut best_timing_hint = race1.timing_hint;

        // Stage C Automatic AI Fallback (for Spotify / non-YT tracks or when `auto_verify` is off):
        // Trigger ONLY when AI is enabled & ready, hasn't run yet, and Stage A+B failed to get a strong synced match!
        let needs_ai_rescue = !ai_ran
            && ai_ready
            && ctx.manual_override.is_none()
            && match best_match {
                None => true,
                Some(ref m) => m.is_plain || m.match_score < 680.0,
            };

        if needs_ai_rescue {
            ai_ran = true;
            if let Some(ai_resolved) =
                resolver::resolve_with_ai(&ai_client, &ctx, &ai_cfg, &resolved, bypass_cache).await
            {
                if should_abort_online_search_for_youtube_cc(&ai_resolved) {
                    return MatchOutcome {
                        resolved_title: ai_resolved.canonical_title,
                        resolved_artist: ai_resolved.canonical_artist,
                        resolved_source: ai_resolved.resolve_source,
                        resolved_providers: vec!["youtube_cc".to_string()],
                        resolved_keywords: ai_resolved.search_keywords,
                        resolved_iso_lang: ai_resolved.expected_iso_lang,
                        ai_reason: ai_resolved.ai_reason,
                        ai_ocr_text: ai_resolved.ai_ocr_text,
                        is_non_music: true,
                        candidates: Vec::new(),
                        auto_sync_hint: None,
                        studio_duration_hint: ai_resolved.canonical_duration,
                        matched: None,
                    };
                }
                let changed_identity = !ai_resolved
                    .canonical_title
                    .eq_ignore_ascii_case(&resolved.canonical_title)
                    || !ai_resolved
                        .canonical_artist
                        .eq_ignore_ascii_case(&resolved.canonical_artist)
                    || ai_resolved.expected_lang != resolved.expected_lang
                    || ai_resolved.provider_priority != resolved.provider_priority
                    || !ai_resolved.search_keywords.is_empty();

                resolved = ai_resolved;
                if changed_identity {
                    let race2 = self
                        .run_planned_search(&client, &resolved, ctx.duration, pcfg)
                        .await;
                    any_network_ok |= race2.any_network_ok;
                    if let Some(cand2) = race2.winner {
                        let keep_cand2 = match best_match {
                            None => true,
                            Some(ref prev) => {
                                (prev.is_plain && !cand2.is_plain)
                                    || (prev.is_plain == cand2.is_plain
                                        && cand2.match_score >= prev.match_score - 30.0)
                            }
                        };
                        if keep_cand2 {
                            best_match = Some(cand2);
                            best_candidates = merge_candidate_lists(race2.candidates, best_candidates);
                            best_timing_hint = race2.timing_hint.or(best_timing_hint);
                        } else {
                            best_candidates = merge_candidate_lists(best_candidates, race2.candidates);
                        }
                    }
                }
            }
        }

        let resolved_providers: Vec<String> = resolved
            .provider_priority
            .iter()
            .map(|p| p.as_str().to_string())
            .collect();

        if let Some(m) = best_match {
            let annotated = annotate_resolved(m, &resolved);
            let annotated_cands: Vec<MatchedLyrics> = best_candidates
                .into_iter()
                .map(|c| annotate_resolved(c, &resolved))
                .collect();
            let ck_save = cache_key.clone();
            let ann_save = annotated.clone();
            let cands_save = annotated_cands.clone();
            let _ = tokio::task::spawn_blocking(move || {
                save_cached(&ck_save, &ann_save, &cands_save);
            })
            .await;
            return MatchOutcome {
                resolved_title: resolved.canonical_title,
                resolved_artist: resolved.canonical_artist,
                resolved_source: resolved.resolve_source,
                resolved_providers,
                resolved_keywords: resolved.search_keywords,
                resolved_iso_lang: resolved.expected_iso_lang,
                ai_reason: resolved.ai_reason,
                ai_ocr_text: resolved.ai_ocr_text,
                is_non_music: false,
                candidates: annotated_cands,
                auto_sync_hint: best_timing_hint,
                studio_duration_hint: resolved.canonical_duration,
                matched: Some(annotated),
            };
        }

        if any_network_ok {
            let ck_neg = cache_key.clone();
            let _ = tokio::task::spawn_blocking(move || {
                save_negative_cache(&ck_neg, ai_ran);
            })
            .await;
        }

        MatchOutcome {
            resolved_title: resolved.canonical_title,
            resolved_artist: resolved.canonical_artist,
            resolved_source: resolved.resolve_source,
            resolved_providers,
            resolved_keywords: resolved.search_keywords,
            resolved_iso_lang: resolved.expected_iso_lang,
            ai_reason: resolved.ai_reason,
            ai_ocr_text: resolved.ai_ocr_text,
            is_non_music: false,
            candidates: Vec::new(),
            auto_sync_hint: None,
            studio_duration_hint: resolved.canonical_duration,
            matched: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::metadata::{
        detect_script_lang, extract_description_credits, extract_keyword_clues,
        lyric_language_penalty, MusicAttribution,
    };
    use crate::providers::{
        choose_secondary_lrc, clean_artist_text, clean_single_text, detect_version_tags,
        generate_query_hypotheses, generate_search_plan, is_likely_reup_channel,
        token_similarity, version_tag_penalty,
    };

    #[test]
    fn test_vietnamese_title_artist_reversed_order() {
        let hyps = generate_query_hypotheses(
            "Nơi Này Có Anh - Sơn Tùng M-TP (Official Music Video)",
            "Sơn Tùng M-TP Official",
        );
        assert_eq!(hyps[0].0, "Nơi Này Có Anh");
        assert_eq!(hyps[0].1, "Sơn Tùng M-TP");
    }

    #[test]
    fn test_western_artist_title_order_and_pipe() {
        let hyps = generate_query_hypotheses(
            "Sơn Tùng M-TP - Lạc Trôi [Official MV] | 4K",
            "Sơn Tùng M-TP Official",
        );
        assert_eq!(hyps[0].0, "Lạc Trôi");
        assert_eq!(hyps[0].1, "Sơn Tùng M-TP");

        let pipe_hyps = generate_query_hypotheses("LẦN CUỐI (đi bên em xót xa) | Ngọt", "Ngọt");
        assert_eq!(pipe_hyps[0].0, "LẦN CUỐI");
        assert_eq!(pipe_hyps[0].1, "Ngọt");
    }

    #[test]
    fn test_vpop_artist_pipe_song_official_mv_and_cjk_brackets_and_slash() {
        // V-Pop MV format `Artist | SONG TITLE (5+ words) | OFFICIAL MUSIC VIDEO`
        let vpop = generate_query_hypotheses(
            "Sơn Tùng M-TP | CHÚNG TA CỦA HIỆN TẠI | OFFICIAL MUSIC VIDEO",
            "Sơn Tùng M-TP Official",
        );
        assert_eq!(vpop[0].0, "CHÚNG TA CỦA HIỆN TẠI");
        assert_eq!(vpop[0].1, "Sơn Tùng M-TP");

        // Japanese book brackets `YOASOBI「アイドル」 Official Music Video` must NOT delete アイドル!
        let jpop = generate_query_hypotheses(
            "YOASOBI「アイドル」 Official Music Video",
            "Ayase / YOASOBI",
        );
        assert_eq!(jpop[0].0, "アイドル");
        assert_eq!(jpop[0].1, "YOASOBI");

        // Slash format `夜に駆ける / YOASOBI`
        let slash = generate_query_hypotheses("夜に駆ける / YOASOBI", "Ayase / YOASOBI");
        assert_eq!(slash[0].0, "夜に駆ける");
        assert_eq!(slash[0].1, "YOASOBI");

        // Leading browser notification badge `(3) ` and hashtags `#shorts`
        let notif = generate_query_hypotheses(
            "(3) Nơi Này Có Anh - Sơn Tùng M-TP [Official MV] #shorts",
            "Sơn Tùng M-TP Official",
        );
        assert_eq!(notif[0].0, "Nơi Này Có Anh");
        assert_eq!(notif[0].1, "Sơn Tùng M-TP");

        // Re-up channel `7clouds` must be filtered out and both orientations emitted
        assert!(is_likely_reup_channel("7clouds"));
        assert!(is_likely_reup_channel("Nhạc Chill Buồn"));
        let reup = generate_query_hypotheses(
            "Billie Eilish - Birds of a Feather (Lyrics)",
            "7clouds",
        );
        assert!(reup.iter().any(|(t, a)| t == "Birds of a Feather" && a == "Billie Eilish"));
        assert!(!reup.iter().any(|(_, a)| a.eq_ignore_ascii_case("7clouds")));
    }

    #[test]
    fn test_description_credits_and_keywords_extract_native_cjk_on_vietsub() {
        let desc = "\
[Vietsub + Pinyin] Đáp Án Của Bạn - A Nhũng
Tên bài hát: 你的答案 (Đáp Án Của Bạn)
Nguyên xướng: 阿冗 (A Nhũng)
Cảm ơn mọi người đã xem!";
        let credits = extract_description_credits(desc);
        assert!(!credits.is_empty());
        assert_eq!(credits[0].0, "你的答案");
        assert_eq!(credits[0].1, "阿冗");

        // Topic auto-generated description
        let topic = "Provided to YouTube by DistroKid\n\nCắt Đôi Nỗi Sầu · Tăng Duy Tân · Drum7\n\nSingle";
        let topic_credits = extract_description_credits(topic);
        assert_eq!(topic_credits[0].0, "Cắt Đôi Nỗi Sầu");
        assert_eq!(topic_credits[0].1, "Tăng Duy Tân");

        // YouTube keywords with native tags hidden behind Vietnamese title
        let kws = vec![
            "nhạc trung buồn".into(),
            "vietsub".into(),
            "你的答案".into(),
            "阿冗".into(),
            "tiktok 2026".into(),
        ];
        let clues = extract_keyword_clues(&kws, "[Vietsub] Đáp Án Của Bạn");
        assert_eq!(clues[0], "你的答案");
        assert_eq!(clues[1], "阿冗");

        // Local resolver prioritizes Content ID & Description native script
        let ctx = TrackContext {
            title: "[Vietsub] Đáp Án Của Bạn - Nhạc Hoa Buồn".into(),
            artist: "Kênh Nhạc Chill".into(),
            description: Some(desc.into()),
            keywords: kws,
            duration: 219.0,
            ..Default::default()
        };
        let resolved = resolver::resolve_local(&ctx);
        assert_eq!(resolved.canonical_title, "你的答案");
        assert_eq!(resolved.canonical_artist, "阿冗");
        assert_eq!(resolved.expected_lang, ScriptLang::Chinese);
        assert_eq!(resolved.resolve_source, "Mô tả video");

        // Content ID beats raw clickbait title
        let ctx_cid = TrackContext {
            title: "Bài hát hot nhất TikTok nghe là khóc".into(),
            artist: "Nhạc Hay Mỗi Ngày".into(),
            music_attribution: Some(MusicAttribution {
                track: "Idol".into(),
                artist: "YOASOBI".into(),
                album: "THE BOOK 3".into(),
            }),
            ..Default::default()
        };
        let res_cid = resolver::resolve_local(&ctx_cid);
        assert_eq!(res_cid.canonical_title, "Idol");
        assert_eq!(res_cid.canonical_artist, "YOASOBI");
        assert_eq!(res_cid.resolve_source, "YouTube Music ID");
        assert!(res_cid.artist_trusted);
    }

    #[test]
    fn test_script_detection_and_language_mismatch_guard() {
        assert_eq!(detect_script_lang("Nơi Này Có Anh"), ScriptLang::Vietnamese);
        assert_eq!(detect_script_lang("Birds of a Feather"), ScriptLang::EnglishLatin);
        assert_eq!(detect_script_lang("你的答案"), ScriptLang::Chinese);
        assert_eq!(detect_script_lang("夜に駆ける"), ScriptLang::Japanese);
        assert_eq!(detect_script_lang("눈, 코, 입"), ScriptLang::Korean);

        let empty_tags = std::collections::HashSet::new();
        // Chinese lyrics returned for a Vietnamese song MUST receive massive rejection penalty!
        let cn_body = "[00:05.00] 也许世界就这样\n[00:10.00] 我也还在路上";
        let pen_vn_vs_cn = lyric_language_penalty(
            cn_body,
            "Nơi Này Có Anh (中文版)",
            ScriptLang::Vietnamese,
            "vi",
            &empty_tags,
        );
        assert!(pen_vn_vs_cn >= 900.0);

        // Vietnamese lyrics on Vietnamese song -> 0 penalty
        let vn_body = "[00:05.00] Em là ai từ đâu bước đến nơi đây dịu dàng pha sắc nắng";
        assert_eq!(
            lyric_language_penalty(
                vn_body,
                "Nơi Này Có Anh",
                ScriptLang::Vietnamese,
                "vi",
                &empty_tags
            ),
            0.0
        );
    }

    #[test]
    fn test_unified_score_prevents_weak_yrc_from_beating_exact_lrclib() {
        let weak_yrc = MatchedLyrics {
            raw_lrc: "[1000,2000](1000,500,0)Wrong".into(),
            duration: 210.0,
            provider: "netease_yrc".into(),
            format: LyricFormat::Yrc,
            matched_duration: Some(210.0),
            matched_title: "Wrong Song".into(),
            matched_artist: "Other".into(),
            match_score: 520.0,
            title_sim: 0.56,
            artist_sim: 0.10,
            ..Default::default()
        };
        let exact_lrclib = MatchedLyrics {
            raw_lrc: "[00:05.00] Exact right lyrics".into(),
            duration: 210.0,
            provider: "lrclib_exact".into(),
            format: LyricFormat::Lrc,
            matched_duration: Some(210.0),
            matched_title: "Birds of a Feather".into(),
            matched_artist: "Billie Eilish".into(),
            match_score: 1120.0,
            title_sim: 1.0,
            artist_sim: 1.0,
            ..Default::default()
        };

        let picked = pick_best_from_pool(ProviderPool {
            amll_res: None,
            ex_res: Some(exact_lrclib),
            all_lrclib_candidates: &[],
            ne_res: Some(weak_yrc),
            qq_res: None,
            kg_res: None,
            all_hyps: &[("Birds of a Feather".into(), "Billie Eilish".into())],
            query_tags: &std::collections::HashSet::new(),
            target_dur: Some(210.0),
            duration: 210.0,
            artist_trusted: true,
            expected_lang: ScriptLang::EnglishLatin,
            expected_iso_lang: "en",
            provider_priority: &[ProviderId::Lrclib, ProviderId::Amll],
            allow_reference_fallback: false,
        })
        .expect("should pick exact lrclib over weak yrc");

        assert_eq!(picked.provider, "lrclib_exact");
    }

    #[test]
    fn test_ai_provider_routing_and_ai_config_readiness() {
        // Equal-quality candidates: AI provider priority steers selection cleanly!
        let lrclib_hit = MatchedLyrics {
            raw_lrc: "[00:05.00] 也许世界就这样".into(),
            duration: 219.0,
            provider: "lrclib_cleaned".into(),
            format: LyricFormat::Lrc,
            matched_duration: Some(219.0),
            matched_title: "你的答案".into(),
            matched_artist: "阿冗".into(),
            match_score: 1080.0,
            title_sim: 1.0,
            artist_sim: 1.0,
            ..Default::default()
        };
        let qq_hit = MatchedLyrics {
            raw_lrc: "[00:05.00] 也许世界就这样".into(),
            duration: 219.0,
            provider: "qqmusic".into(),
            format: LyricFormat::Lrc,
            matched_duration: Some(219.0),
            matched_title: "你的答案".into(),
            matched_artist: "阿冗".into(),
            match_score: 1060.0,
            title_sim: 1.0,
            artist_sim: 1.0,
            ..Default::default()
        };

        let picked = pick_best_from_pool(ProviderPool {
            amll_res: None,
            ex_res: Some(lrclib_hit),
            all_lrclib_candidates: &[],
            ne_res: None,
            qq_res: Some(qq_hit),
            kg_res: None,
            all_hyps: &[("你的答案".into(), "阿冗".into())],
            query_tags: &std::collections::HashSet::new(),
            target_dur: Some(219.0),
            duration: 219.0,
            artist_trusted: true,
            expected_lang: ScriptLang::Chinese,
            expected_iso_lang: "zh",
            provider_priority: &[ProviderId::QqMusic, ProviderId::Netease],
            allow_reference_fallback: false,
        })
        .expect("AI provider routing should prefer QQ Music when scores are close");
        assert_eq!(picked.provider, "qqmusic");

        // Local Ollama endpoint works without API key; cloud Gemini requires API key
        let mut ollama_cfg = AiConfig {
            provider: crate::config::AiProvider::OpenAiCompatible,
            api_key: String::new(),
            model: "qwen2.5:3b".into(),
            base_url: "http://localhost:11434/v1".into(),
            ..Default::default()
        };
        assert!(ollama_cfg.is_ready());
        ollama_cfg.base_url = "https://api.openai.com/v1".into();
        assert!(!ollama_cfg.is_ready());

        let mut gemini_cfg = AiConfig {
            provider: crate::config::AiProvider::Gemini,
            api_key: String::new(),
            ..Default::default()
        };
        assert!(!gemini_cfg.is_ready());
        gemini_cfg.api_key = "test-key".into();
        assert!(gemini_cfg.is_ready());
    }

    #[test]
    fn test_catalog_and_ai_json_parsers() {
        let itunes = r#"{"resultCount":1,"results":[{"trackName":"BIRDS OF A FEATHER","artistName":"Billie Eilish","collectionName":"HIT ME HARD AND SOFT","trackTimeMillis":210373}]}"#;
        let it_cands = resolver::parse_itunes_candidates(itunes);
        assert_eq!(it_cands.len(), 1);
        assert_eq!(it_cands[0].0, "BIRDS OF A FEATHER");
        assert_eq!(it_cands[0].1, "Billie Eilish");

        let deezer = r#"{"data":[{"title":"Cắt Đôi Nỗi Sầu","duration":184,"artist":{"name":"Tăng Duy Tân"},"album":{"title":"Single"}}]}"#;
        let dz_cands = resolver::parse_deezer_candidates(deezer);
        assert_eq!(dz_cands[0].0, "Cắt Đôi Nỗi Sầu");
        assert_eq!(dz_cands[0].1, "Tăng Duy Tân");

        // AI single-track JSON wrapped in markdown fence (including search_keywords & Vietnamese reason)
        let ai_fenced = "```json\n{\"is_music\":true,\"title\":\"你的答案\",\"artist\":\"阿冗\",\"alt_titles\":[\"Đáp Án Của Bạn\"],\"search_keywords\":[\"你的答案 阿冗\",\"Đáp Án Của Bạn\"],\"language\":\"zh\",\"version\":\"original\",\"providers\":[\"netease\",\"qqmusic\",\"kugou\"],\"reason\":\"Nhạc Hoa gốc ghi trong mô tả, ưu tiên NetEase/QQ\"}\n```";
        let id = resolver::parse_ai_song_identity(ai_fenced).expect("parse AI song JSON");
        assert!(id.is_music);
        assert_eq!(id.title, "你的答案");
        assert_eq!(id.artist, "阿冗");
        assert_eq!(id.search_keywords[0], "你的答案 阿冗");
        assert_eq!(id.providers[0], "netease");
        assert!(id.reason.contains("NetEase"));

        // Verify AI prompt includes YouTube ID, URL, playback position, Content ID, chapters, and local tracklist
        let prompt_ctx = TrackContext {
            video_id: "dQw4w9WgXcQ".into(),
            title: "1 Hour Mix".into(),
            duration: 3600.0,
            current_position: 1112.0,
            chapters: vec![(0.0, "Song 1".into()), (1000.0, "Song 2".into())],
            local_tracklist: vec![(Some(0.0), "Song 1 - Artist A".into())],
            music_attributions: vec![MusicAttribution {
                track: "Never Gonna Give You Up".into(),
                artist: "Rick Astley".into(),
                album: String::new(),
            }],
            ..Default::default()
        };
        let prompt_txt = resolver::build_ai_song_user_prompt(&prompt_ctx);
        assert!(prompt_txt.contains("dQw4w9WgXcQ"));
        assert!(prompt_txt.contains("https://www.youtube.com/watch?v=dQw4w9WgXcQ"));
        assert!(prompt_txt.contains("18:32"));
        assert!(prompt_txt.contains("LocalExtractedTracklist"));
        assert!(prompt_txt.contains("YouTubeContentID_Music"));

        // Verify AI-directed 2-wave provider split obeys AI's top 2 platforms
        let (w1, w2) = split_ai_provider_waves(
            ProviderConfig::default(),
            &[ProviderId::Netease, ProviderId::QqMusic, ProviderId::Lrclib],
        );
        assert!(w1.enable_netease && w1.enable_qqmusic);
        assert!(!w1.enable_lrclib && !w1.enable_amll && !w1.enable_kugou);
        assert!(w2.enable_lrclib && w2.enable_amll && w2.enable_kugou && !w2.enable_netease);

        // AI 1-hour compilation tracklist JSON
        let ai_tl = r#"{"isCompilation":true,"tracks":[{"startSec":0,"title":"Cắt Đôi Nỗi Sầu","artist":"Tăng Duy Tân","language":"vi","providers":["lrclib","qqmusic"]},{"startSec":245,"title":"你的答案","artist":"阿冗","language":"zh","providers":["netease","qqmusic"]}]}"#;
        let (is_comp, tracks) =
            resolver::parse_ai_tracklist_json(ai_tl).expect("parse AI tracklist JSON");
        assert!(is_comp);
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[1].start_sec, Some(245.0));
        assert_eq!(tracks[1].title, "你的答案");
        assert_eq!(tracks[1].providers[0], "netease");
    }

    #[test]
    fn test_clean_text_unicode_case_expansion_no_panic() {
        assert_eq!(clean_single_text("İSTANBUL Official MV"), "İSTANBUL");
        assert_eq!(
            clean_single_text("İSTANBUL feat. Kelvin & Straße Official Video"),
            "İSTANBUL"
        );
        assert_eq!(clean_artist_text("İbrahim feat. Guest"), "İbrahim");
        assert_eq!(clean_single_text("Test 4koma mvc"), "Test 4koma mvc");
    }

    #[test]
    fn test_cjk_and_unicode_token_similarity() {
        assert!(token_similarity("晴天", "晴天 周杰伦") > 0.4);
        assert!(token_similarity("夜に駆ける", "夜に駆ける YOASOBI") > 0.5);
        assert!((token_similarity("ÜBER ALLES", "uber alles") - 1.0).abs() < 0.01);
        assert!((token_similarity("ПРИВЕТ МИР", "привет мир") - 1.0).abs() < 0.01);
    }

    #[test]
    fn test_duration_and_provider_cache_key_separation() {
        let p_all = ProviderConfig::default();
        let mut p_no_qq = p_all;
        p_no_qq.enable_qqmusic = false;

        let k_spotify = track_cache_key("son tung|lac troi", 232.0, p_all);
        let k_mv = track_cache_key("son tung|lac troi", 295.0, p_all);
        let k_no_qq = track_cache_key("son tung|lac troi", 232.0, p_no_qq);

        assert!(k_spotify.starts_with("v3|"));
        assert_ne!(k_spotify, k_mv, "Different song lengths must separate cache keys");
        assert_ne!(k_spotify, k_no_qq, "Provider toggle must invalidate stale cache key");
    }

    #[test]
    fn test_secondary_lrc_filters_unsolicited_chinese_on_latin_track() {
        let latin = "[00:01.00] Hello world tonight";
        let cn_trans = Some("[00:01.00] 今晚你好世界".to_string());
        assert_eq!(choose_secondary_lrc(latin, cn_trans, None), None);

        let jp = "[00:01.00] 夜に駆ける";
        let roma = Some("[00:01.00] yoru ni kakeru".to_string());
        let cn = Some("[00:01.00] 向夜晚奔去".to_string());
        assert_eq!(
            choose_secondary_lrc(jp, cn, roma.clone()),
            roma,
            "Should prefer romalrc over Chinese translation for CJK track"
        );
    }

    #[test]
    fn test_cache_ttl_negative_and_plain_logic() {
        let now = 1_700_000_000i64;
        let neg_fresh = DiskCacheEntry {
            cached_at_unix: now - 600,
            not_found: true,
            ai_tried: false,
            matched: None,
            candidates: Vec::new(),
        };
        assert!(matches!(
            evaluate_cache_entry(neg_fresh, now, false),
            CacheLookup::NegativeHit
        ));

        let neg_old = DiskCacheEntry {
            cached_at_unix: now - NEGATIVE_CACHE_TTL_SECS - 10,
            not_found: true,
            ai_tried: false,
            matched: None,
            candidates: Vec::new(),
        };
        assert!(matches!(
            evaluate_cache_entry(neg_old, now, false),
            CacheLookup::Miss
        ));

        let plain_old = DiskCacheEntry {
            cached_at_unix: now - PLAIN_CACHE_TTL_SECS - 10,
            not_found: false,
            ai_tried: false,
            matched: Some(MatchedLyrics {
                raw_lrc: "hello".into(),
                duration: 180.0,
                provider: "lrclib_plain".into(),
                is_plain: true,
                format: LyricFormat::Plain,
                ..Default::default()
            }),
            candidates: Vec::new(),
        };
        assert!(matches!(
            evaluate_cache_entry(plain_old, now, false),
            CacheLookup::Miss
        ));

        let synced_fresh = DiskCacheEntry {
            cached_at_unix: now - 100,
            not_found: false,
            ai_tried: false,
            matched: Some(MatchedLyrics {
                raw_lrc: "[00:01.00] hi".into(),
                duration: 180.0,
                provider: "netease_yrc".into(),
                is_plain: false,
                format: LyricFormat::Yrc,
                secondary_lrc: Some("[00:01.00] xin chào".into()),
                matched_duration: Some(180.0),
                ..Default::default()
            }),
            candidates: Vec::new(),
        };
        match evaluate_cache_entry(synced_fresh, now, false) {
            CacheLookup::Hit(m, cands) => {
                assert_eq!(m.provider, "cache:netease_yrc");
                assert_eq!(m.format, LyricFormat::Yrc);
                assert_eq!(m.secondary_lrc.as_deref(), Some("[00:01.00] xin chào"));
                assert_eq!(cands.len(), 1);
            }
            _ => panic!("Expected cache hit"),
        }

        let ref_old = DiskCacheEntry {
            cached_at_unix: now - REFERENCE_FALLBACK_CACHE_TTL_SECS - 10,
            not_found: false,
            ai_tried: false,
            matched: Some(MatchedLyrics {
                raw_lrc: "[00:01.00] hi".into(),
                duration: 180.0,
                provider: "lrclib_exact".into(),
                is_plain: false,
                format: LyricFormat::Lrc,
                is_reference_fallback: true,
                matched_duration: Some(180.0),
                ..Default::default()
            }),
            candidates: Vec::new(),
        };
        assert!(matches!(
            evaluate_cache_entry(ref_old, now, false),
            CacheLookup::Miss
        ));
    }

    #[test]
    fn test_remix_signature_separation_and_two_way_penalty() {
        let sig_orig = track_signature("Nơi Này Có Anh", "Sơn Tùng M-TP");
        let sig_remix = track_signature("Nơi Này Có Anh (Vinahouse Remix)", "Sơn Tùng M-TP");
        let sig_speed = track_signature("Nơi Này Có Anh (Speed Up)", "Sơn Tùng M-TP");
        assert_ne!(sig_orig, sig_remix);
        assert_ne!(sig_orig, sig_speed);
        assert_ne!(sig_remix, sig_speed);

        assert!(detect_version_tags("Live Forever - Oasis").is_empty());
        assert!(detect_version_tags("Discover Me").is_empty());
        assert!(detect_version_tags("Our House").is_empty());

        let plan_vh = generate_search_plan("Cắt Đôi Nỗi Sầu (Vinahouse Remix)", "Tăng Duy Tân");
        assert_eq!(plan_vh.version_kind, VersionKind::StructuralRemix);
        assert!(!plan_vh.remix_hyps.is_empty());
        assert!(plan_vh.remix_hyps[0].0.to_lowercase().contains("vinahouse"));

        let plan_su = generate_search_plan("Em Của Ngày Hôm Qua (Speed Up)", "Sơn Tùng M-TP");
        assert_eq!(plan_su.version_kind, VersionKind::LinearTempoShift);

        let pen_remix_cand =
            version_tag_penalty("Cắt Đôi Nỗi Sầu (Vinahouse Remix)", &plan_vh.query_tags);
        let pen_orig_cand = version_tag_penalty("Cắt Đôi Nỗi Sầu", &plan_vh.query_tags);
        assert!(pen_remix_cand < pen_orig_cand);

        // Real DJ artists MUST NOT be falsely penalized as StructuralRemix
        assert!(detect_version_tags("Lean On DJ Snake").is_empty());
        assert!(detect_version_tags("Wild Thoughts DJ Khaled").is_empty());
        assert_eq!(
            crate::providers::classify_version_kind(&detect_version_tags("Song (DJ Remix)")),
            VersionKind::StructuralRemix
        );

        // "Speed Up Ver", "Sped Up Version", "Slowed + Reverb Edit" -> LinearTempoShift (auto rate!)
        for title in [
            "Cupid (Sped Up Version)",
            "Nơi Này Có Anh (Speed Up Ver)",
            "After Dark (Slowed + Reverb Edit)",
        ] {
            let tags = detect_version_tags(title);
            assert_eq!(
                crate::providers::classify_version_kind(&tags),
                VersionKind::LinearTempoShift,
                "Expected LinearTempoShift for '{title}', got tags={tags:?}"
            );
        }

        // "Speed Up" and "Sped Up" unify to the same canonical tag (zero mismatch penalty!)
        let su_tags = detect_version_tags("Cupid (Speed Up)");
        assert_eq!(version_tag_penalty("Cupid (Sped Up)", &su_tags), 0.0);
    }

    #[test]
    fn test_amll_duration_mismatch_yields_to_exact_lrclib_and_secondary_check() {
        let amll_short = MatchedLyrics {
            raw_lrc: "<tt></tt>".into(),
            duration: 200.0,
            provider: "amll_ttml".into(),
            format: LyricFormat::Ttml,
            matched_duration: Some(200.0), // 3:20 album edit
            match_score: 960.0,
            title_sim: 1.0,
            artist_sim: 1.0,
            ..Default::default()
        };
        let lrclib_mv = MatchedLyrics {
            raw_lrc: "[00:45.00] MV start".into(),
            duration: 280.0,
            provider: "lrclib_exact".into(),
            format: LyricFormat::Lrc,
            matched_duration: Some(280.0), // 4:40 MV edit matching playing duration!
            match_score: 1120.0,
            title_sim: 1.0,
            artist_sim: 1.0,
            ..Default::default()
        };
        let ne_short_trans = MatchedLyrics {
            raw_lrc: "[00:05.00] orig".into(),
            duration: 200.0,
            provider: "netease".into(),
            format: LyricFormat::Lrc,
            secondary_lrc: Some("[00:05.00] misaligned translation".into()),
            matched_duration: Some(200.0), // 80s shorter than MV -> MUST NOT attach!
            match_score: 760.0,
            ..Default::default()
        };

        let picked = pick_best_from_pool(ProviderPool {
            amll_res: Some(amll_short),
            ex_res: Some(lrclib_mv),
            all_lrclib_candidates: &[],
            ne_res: Some(ne_short_trans),
            qq_res: None,
            kg_res: None,
            all_hyps: &[("Song".into(), "Artist".into())],
            query_tags: &std::collections::HashSet::new(),
            target_dur: Some(281.0),
            duration: 281.0,
            artist_trusted: true,
            expected_lang: ScriptLang::EnglishLatin,
            expected_iso_lang: "en",
            provider_priority: &[],
            allow_reference_fallback: false,
        })
        .expect("should pick duration-matched MV LRC over mismatched AMLL");

        assert_eq!(picked.provider, "lrclib_exact");
        assert_eq!(
            picked.secondary_lrc, None,
            "Must NOT attach 200s translation onto 280s MV track"
        );
    }

    #[test]
    fn test_ai_search_keyword_scores_against_canonical_title_not_keyword_string() {
        use crate::providers::metadata::score_lyric_candidate;

        let empty_tags = std::collections::HashSet::new();
        // Bug #1 regression: passing combined keyword `"Idol YOASOBI"` as title yields 0.50 < 0.52 -> rejected!
        let bad_t_sim = token_similarity("Idol YOASOBI", "Idol");
        assert!(bad_t_sim < 0.52);
        assert!(score_lyric_candidate(
            bad_t_sim,
            None,
            true,
            Some(213.0),
            Some(213.0),
            "Idol",
            "",
            &empty_tags,
            ScriptLang::Japanese,
            "ja",
        )
        .is_none());

        // With query_override separating API query (`"Idol YOASOBI"`) from canonical scoring (`"Idol"`, `"YOASOBI"`):
        let canon_t_sim = token_similarity("Idol", "Idol");
        let canon_a_sim = token_similarity("YOASOBI", "YOASOBI");
        let score = score_lyric_candidate(
            canon_t_sim,
            Some(canon_a_sim),
            true,
            Some(213.0),
            Some(213.0),
            "Idol",
            "",
            &empty_tags,
            ScriptLang::Japanese,
            "ja",
        )
        .expect("canonical title/artist scoring must accept exact Idol hit");
        assert!(score >= 1100.0);
    }

    #[test]
    fn test_negative_cache_misses_when_ai_newly_enabled() {
        let now = 1_700_000_000i64;
        let neg_no_ai = DiskCacheEntry {
            cached_at_unix: now - 60,
            not_found: true,
            ai_tried: false,
            matched: None,
            candidates: Vec::new(),
        };
        assert!(matches!(
            evaluate_cache_entry(neg_no_ai.clone(), now, false),
            CacheLookup::NegativeHit
        ));
        assert!(
            matches!(evaluate_cache_entry(neg_no_ai, now, true), CacheLookup::Miss),
            "Enabling AI must bypass an earlier non-AI NegativeHit!"
        );

        let neg_with_ai = DiskCacheEntry {
            cached_at_unix: now - 60,
            not_found: true,
            ai_tried: true,
            matched: None,
            candidates: Vec::new(),
        };
        assert!(matches!(
            evaluate_cache_entry(neg_with_ai, now, true),
            CacheLookup::NegativeHit
        ));
    }

    #[test]
    fn test_latin_language_detector_penalizes_english_cover_on_french_song() {
        use crate::providers::metadata::{detect_latin_iso_lang, infer_local_iso_lang};

        assert_eq!(
            infer_local_iso_lang("Indila - Dernière Danse", ScriptLang::EnglishLatin),
            "fr"
        );

        let french_lrc = "\
[00:10.00] Oh ma douce souffrance pourquoi s'acharner tu recommences
[00:16.00] Je ne suis qu'un être sans importance
[00:22.00] Sans lui je suis un peu paro je déambule seule dans le métro
[00:28.00] Une dernière danse pour oublier ma peine immense
[00:34.00] Je veux m'enfuir que tout recommence dans la nuit avec toi";

        let english_cover_lrc = "\
[00:10.00] Oh my sweet suffering why do you keep going on and on
[00:16.00] I'm just a being without importance in this cold world
[00:22.00] Without him I don't know where to go when you are not here
[00:28.00] One last dance to forget all my pain and heartache tonight
[00:34.00] I want to run away so we can start all over again with you";

        assert_eq!(detect_latin_iso_lang(french_lrc), Some("fr"));
        assert_eq!(detect_latin_iso_lang(english_cover_lrc), Some("en"));

        let empty = std::collections::HashSet::new();
        assert_eq!(
            lyric_language_penalty(
                french_lrc,
                "Dernière Danse",
                ScriptLang::EnglishLatin,
                "fr",
                &empty
            ),
            0.0
        );
        let pen = lyric_language_penalty(
            english_cover_lrc,
            "Dernière Danse",
            ScriptLang::EnglishLatin,
            "fr",
            &empty,
        );
        assert!(
            pen >= 480.0,
            "English translation/cover on French song must be heavily penalized, got {pen}"
        );
    }

    #[test]
    fn test_instrumental_placeholder_lrc_rejected_and_full_lyrics_beat_short_snippet() {
        use crate::providers::metadata::{is_placeholder_or_stub_lrc, score_lyric_candidate};

        let placeholder = "[00:00.00] 纯音乐，请欣赏";
        assert!(is_placeholder_or_stub_lrc(placeholder, Some(210.0)));

        let stub = "[00:05.00] Line one\n[00:10.00] Line two";
        assert!(is_placeholder_or_stub_lrc(stub, Some(210.0)));

        let empty = std::collections::HashSet::new();
        assert!(score_lyric_candidate(
            1.0,
            Some(1.0),
            true,
            Some(210.0),
            Some(210.0),
            "Test Song",
            placeholder,
            &empty,
            ScriptLang::Chinese,
            "zh",
        )
        .is_none());

        let short_snippet = (0..6)
            .map(|i| format!("[00:{:02}.00] Short preview lyric line number {}", 5 + i * 5, i + 1))
            .collect::<Vec<_>>()
            .join("\n");
        let full_lrc = (0..32)
            .map(|i| {
                let sec = 8 + i * 6;
                format!(
                    "[{:02}:{:02}.00] Full authentic song lyric line number {}",
                    sec / 60,
                    sec % 60,
                    i + 1
                )
            })
            .collect::<Vec<_>>()
            .join("\n");

        let snippet_score = score_lyric_candidate(
            1.0,
            Some(1.0),
            true,
            Some(210.0),
            Some(210.0),
            "Test Song",
            &short_snippet,
            &empty,
            ScriptLang::EnglishLatin,
            "en",
        )
        .expect("6-line snippet still parseable but penalized");
        let full_score = score_lyric_candidate(
            1.0,
            Some(1.0),
            true,
            Some(210.0),
            Some(210.0),
            "Test Song",
            &full_lrc,
            &empty,
            ScriptLang::EnglishLatin,
            "en",
        )
        .expect("full 32-line LRC accepted");
        assert!(
            full_score > snippet_score + 300.0,
            "Full LRC ({full_score}) must decisively beat 35s snippet ({snippet_score})"
        );
    }

    #[test]
    fn test_ai_music_with_youtube_cc_first_still_searches_secondary_music_providers() {
        let mixed_music = ResolvedTrack {
            is_non_music: false,
            provider_priority: vec![ProviderId::YoutubeCc, ProviderId::Lrclib, ProviderId::Amll],
            ..Default::default()
        };
        assert!(
            !should_abort_online_search_for_youtube_cc(&mixed_music),
            "Music track with [youtube_cc, lrclib] must NOT abort online search!"
        );
        let (w1, _) = split_ai_provider_waves(
            ProviderConfig::default(),
            &mixed_music.provider_priority,
        );
        assert!(w1.enable_lrclib && w1.enable_amll);

        let non_music = ResolvedTrack {
            is_non_music: true,
            provider_priority: vec![ProviderId::YoutubeCc],
            ..Default::default()
        };
        assert!(should_abort_online_search_for_youtube_cc(&non_music));

        let cc_only = ResolvedTrack {
            is_non_music: false,
            provider_priority: vec![ProviderId::YoutubeCc],
            ..Default::default()
        };
        assert!(should_abort_online_search_for_youtube_cc(&cc_only));

        // 1-hour compilation AI cache key separates minute 3 vs minute 25
        let mut mix_ctx = TrackContext {
            video_id: "mix12345678".into(),
            title: "1 Hour Best Songs".into(),
            duration: 3600.0,
            current_position: 185.0,
            ..Default::default()
        };
        let k_m3 = resolver::build_ai_song_cache_key(&mix_ctx);
        mix_ctx.current_position = 1520.0;
        let k_m25 = resolver::build_ai_song_cache_key(&mix_ctx);
        assert_ne!(k_m3, k_m25);
    }

    #[test]
    fn test_target_duration_prefers_actual_playing_mv_over_studio_catalog() {
        // Playing YouTube MV = 280s, iTunes resolved studio track = 220s -> MUST target 280s!
        assert_eq!(resolve_target_duration(280.0, Some(220.0)), Some(280.0));
        // When media duration is unknown (0s), fall back to catalog duration
        assert_eq!(resolve_target_duration(0.0, Some(220.0)), Some(220.0));
    }

    #[test]
    fn test_pool_consensus_rejects_mismatched_yrc_when_two_peers_agree() {
        let true_lrc = "\
[00:10.00] Walking down the midnight avenue under neon skies
[00:16.00] Shadows dancing softly while the silver moonlight shines
[00:22.00] Every heartbeat echoes through the quiet autumn breeze
[00:28.00] Memories returning like the whisper in the trees";
        let wrong_yrc = "\
[10000,3000](10000,500,0)Completely (10500,500,0)wrong (11000,500,0)unrelated (11500,500,0)beach
[16000,3000](16000,500,0)Tropical (16500,500,0)waves (17000,500,0)under (17500,500,0)palm (18000,500,0)trees";

        let lrclib_hit = MatchedLyrics {
            raw_lrc: true_lrc.into(),
            duration: 210.0,
            provider: "lrclib_exact".into(),
            format: LyricFormat::Lrc,
            matched_duration: Some(210.0),
            matched_title: "Midnight Avenue".into(),
            matched_artist: "Singer".into(),
            match_score: 940.0,
            ..Default::default()
        };
        let qq_hit = MatchedLyrics {
            raw_lrc: true_lrc.into(),
            duration: 210.0,
            provider: "qqmusic".into(),
            format: LyricFormat::Lrc,
            matched_duration: Some(210.0),
            matched_title: "Midnight Avenue".into(),
            matched_artist: "Singer".into(),
            match_score: 930.0,
            ..Default::default()
        };
        // NetEase YRC has higher raw score + 120 YRC format bonus, yet completely wrong body!
        let bad_yrc = MatchedLyrics {
            raw_lrc: wrong_yrc.into(),
            duration: 210.0,
            provider: "netease_yrc".into(),
            format: LyricFormat::Yrc,
            matched_duration: Some(210.0),
            matched_title: "Midnight Avenue".into(),
            matched_artist: "Singer".into(),
            match_score: 960.0,
            ..Default::default()
        };

        let sel = rank_and_pick_from_pool(ProviderPool {
            amll_res: None,
            ex_res: Some(lrclib_hit),
            all_lrclib_candidates: &[],
            ne_res: Some(bad_yrc),
            qq_res: Some(qq_hit),
            kg_res: None,
            all_hyps: &[("Midnight Avenue".into(), "Singer".into())],
            query_tags: &std::collections::HashSet::new(),
            target_dur: Some(210.0),
            duration: 210.0,
            artist_trusted: true,
            expected_lang: ScriptLang::EnglishLatin,
            expected_iso_lang: "en",
            provider_priority: &[],
            allow_reference_fallback: false,
        })
        .expect("should select consensus winner");

        assert_ne!(sel.winner.provider, "netease_yrc");
        assert!(sel.winner.consensus_count >= 1);
        assert!(sel.candidates.len() >= 2);
    }

    #[test]
    fn test_proactive_ai_only_runs_for_youtube_and_soundcloud() {
        let ai_on = AiConfig {
            provider: crate::config::AiProvider::Gemini,
            api_key: "test-key".into(),
            model: "gemini-2.5-flash-lite".into(),
            base_url: String::new(),
            auto_verify: true,
            send_images: true,
        };
        let yt_ctx = TrackContext {
            video_id: "FN7ALfpGxiI".into(),
            source_site: "www.youtube.com".into(),
            title: "Nhac buon TikTok".into(),
            ..Default::default()
        };
        assert!(should_run_proactive_ai(&yt_ctx, &ai_on));

        let sc_ctx = TrackContext {
            source_site: "SoundCloud".into(),
            title: "Dap An Cua Ban Remix".into(),
            artist: "DJ Reup".into(),
            ..Default::default()
        };
        assert!(should_run_proactive_ai(&sc_ctx, &ai_on));

        let sc_browser_ctx = TrackContext {
            source_site: "Chrome".into(),
            title: "Some SoundCloud Track".into(),
            artist: "Uploader".into(),
            album: String::new(),
            ..Default::default()
        };
        assert!(should_run_proactive_ai(&sc_browser_ctx, &ai_on));

        // Spotify Desktop & Apple Music MUST skip proactive AI (stay instant!)
        let spotify_ctx = TrackContext {
            source_site: "Spotify.exe".into(),
            title: "Nơi Này Có Anh".into(),
            artist: "Sơn Tùng M-TP".into(),
            album: "m-tp M-TP".into(),
            ..Default::default()
        };
        assert!(!should_run_proactive_ai(&spotify_ctx, &ai_on));

        // Spotify Web inside Chrome has a non-empty album -> skip proactive AI!
        let spotify_web_ctx = TrackContext {
            source_site: "Chrome".into(),
            title: "Blinding Lights".into(),
            artist: "The Weeknd".into(),
            album: "After Hours".into(),
            ..Default::default()
        };
        assert!(!should_run_proactive_ai(&spotify_web_ctx, &ai_on));

        // Respects `auto_verify = false` toggle
        let mut ai_rescue_only = ai_on.clone();
        ai_rescue_only.auto_verify = false;
        assert!(!should_run_proactive_ai(&yt_ctx, &ai_rescue_only));
    }

    #[test]
    fn test_vision_capability_detection_and_frame_sanitizer() {
        let gemini = AiConfig {
            provider: crate::config::AiProvider::Gemini,
            api_key: "k".into(),
            model: "gemini-2.5-flash-lite".into(),
            ..Default::default()
        };
        assert!(resolver::model_likely_supports_vision(&gemini));

        let deepseek = AiConfig {
            provider: crate::config::AiProvider::OpenAiCompatible,
            api_key: "k".into(),
            model: "deepseek-chat".into(),
            base_url: "https://api.deepseek.com/v1".into(),
            ..Default::default()
        };
        assert!(!resolver::model_likely_supports_vision(&deepseek));

        let groq_vision = AiConfig {
            provider: crate::config::AiProvider::OpenAiCompatible,
            api_key: "k".into(),
            model: "meta-llama/llama-4-scout-17b-16e-instruct".into(),
            base_url: "https://api.groq.com/openai/v1".into(),
            ..Default::default()
        };
        assert!(resolver::model_likely_supports_vision(&groq_vision));

        let valid_b64 = "A".repeat(256);
        let data_url = format!("data:image/jpeg;base64,{valid_b64}");
        assert_eq!(resolver::sanitize_inline_jpeg_b64(&data_url), Some(valid_b64));
        assert!(resolver::sanitize_inline_jpeg_b64("too_short").is_none());
        assert!(resolver::sanitize_inline_jpeg_b64(&"!".repeat(200)).is_none());
    }

    #[test]
    fn test_english_titled_vietnamese_song_and_multi_artist_matching() {
        let empty = std::collections::HashSet::new();
        let vn_rap_lyrics = "[00:15.00] Thêm ly macchiato uống sáng cùng cà phê trứng";
        // ASCII title "Breakfast" with unconfirmed ISO lang ("") MUST NOT penalize Vietnamese lyrics!
        assert_eq!(
            lyric_language_penalty(
                vn_rap_lyrics,
                "Breakfast",
                ScriptLang::EnglishLatin,
                "",
                &empty,
            ),
            0.0
        );
        // Explicitly confirmed English track ("en") still penalizes Vietnamese translation/cover
        assert!(
            lyric_language_penalty(
                vn_rap_lyrics,
                "Shape of You",
                ScriptLang::EnglishLatin,
                "en",
                &empty,
            ) >= 450.0
        );

        // Multi-artist comma list matches individual/subset real artists cleanly while rejecting unrelated ones
        assert!(
            crate::providers::artist_similarity("DH, 151 GDucky, Minh", "GDucky") >= 0.70
        );
        assert!(
            crate::providers::artist_similarity("DH, 151 GDucky, Minh", "DH, GDucky") >= 0.85
        );
        assert_eq!(
            crate::providers::artist_similarity("DH, 151 GDucky, Minh", "Dove Cameron"),
            0.0
        );
    }

    #[test]
    fn test_bilingual_vietsub_pipe_prioritizes_native_cjk_song_and_artist() {
        let hyps = generate_query_hypotheses(
            "[Vietsub+Pinyin] Biển, Đảo Và Em - Mã Dã (Crabbit) | 马也_Crabbit - 海屿你",
            "EHPMusicChannel Tiếng Việt",
        );
        assert_eq!(hyps[0].0, "海屿你");
        assert_eq!(hyps[0].1, "马也_Crabbit");
        assert!(is_likely_reup_channel("EHPMusicChannel Tiếng Việt"));

        let ctx = TrackContext {
            video_id: "OmfG5jX1f3g".into(),
            source_site: "www.youtube.com".into(),
            title: "[Vietsub+Pinyin] Biển, Đảo Và Em - Mã Dã (Crabbit) | 马也_Crabbit - 海屿你"
                .into(),
            artist: "EHPMusicChannel Tiếng Việt".into(),
            duration: 245.0,
            ..Default::default()
        };
        let resolved = resolver::resolve_local(&ctx);
        assert_eq!(resolved.canonical_title, "海屿你");
        assert_eq!(resolved.canonical_artist, "马也_Crabbit");
        assert_eq!(resolved.expected_lang, ScriptLang::Chinese);
    }

    #[test]
    fn test_vietnamese_lofi_collab_and_tilde_lyric_quote_cleaned() {
        let hyps = generate_query_hypotheses(
            "Về Quê Ngoại (Lofi Ver.) x Bolero Lofi | Đạt Long Vinh ~ Anh xin mời em đi về miền quê xa lắc lơ...",
            "Bolero Lofi",
        );
        assert_eq!(hyps[0].0, "Về Quê Ngoại");
        assert_eq!(hyps[0].1, "Đạt Long Vinh");
    }

    #[test]
    fn test_override_video_id_isolation_and_txt_duration() {
        let dir = std::env::temp_dir().join(format!("fl_p1_ov_iso_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let sig = "p1_unit_test_iso_artist|p1_unit_test_iso_song";
        let vid = "p1YtIsoVid99";

        // Save Spotify override (empty video_id)
        save_manual_override_for_in(&dir, "", sig, 240.0, "[00:05.00] Spotify line").unwrap();
        assert!(has_manual_override_for_in(&dir, "", sig, 240.0));
        // YouTube video MUST NOT inherit Spotify's override!
        assert!(
            load_manual_override_for_in(&dir, vid, sig, 240.0).is_none(),
            "YouTube video leaked Spotify override!"
        );
        assert!(
            !has_manual_override_for_in(&dir, vid, sig, 240.0),
            "has_manual_override_for leaked Spotify override onto YouTube!"
        );

        // Save YouTube Plain .txt override with 315s duration
        save_manual_override_for_in(&dir, vid, sig, 315.0, "Plain line one\nPlain line two")
            .unwrap();
        let loaded =
            load_manual_override_for_in(&dir, vid, sig, 315.0).expect("load YT plain override");
        assert!(
            (loaded.duration - 315.0).abs() < 0.1,
            "Plain .txt override lost track duration (got {})",
            loaded.duration
        );

        // Clearing YouTube override MUST NOT delete Spotify's override!
        clear_manual_override_for_in(&dir, vid, sig, 240.0);
        assert!(load_manual_override_for_in(&dir, vid, sig, 240.0).is_none());
        assert!(
            load_manual_override_for_in(&dir, "", sig, 240.0).is_some(),
            "Clearing YouTube override deleted Spotify override!"
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
