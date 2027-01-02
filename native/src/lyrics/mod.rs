use crate::align::{
    calibrate_timing_across_providers, canonical_provider_family,
    compute_cross_provider_consensus, AlignmentResult,
};
use crate::config::{cache_dir, fnv1a_hex, overrides_dir};
use crate::lrc::{detect_lyric_format, LyricFormat};
use crate::providers::amll::AmllProvider;
use crate::providers::lrclib::{self, LrclibItem};
use crate::providers::metadata::{
    count_meaningful_lyric_lines, ProviderId, ResolvedTrack, ScriptLang, TrackContext,
};
use crate::providers::resolver;
use crate::providers::{
    conflicts_named_remix, is_version_mismatch, kugou, lookup_signature, netease, qqmusic, track_cache_key, track_offset_key,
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
    pub resolved_iso_lang: String,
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
    pub resolved_iso_lang: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DiskCacheEntry {
    #[serde(default)]
    cached_at_unix: i64,
    #[serde(default)]
    not_found: bool,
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
    !video_id.trim().is_empty()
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

/// Export completely before touching the existing override, then report persistence failure
/// to the UI. The caller must only reset the active timeline after success.
pub(crate) fn save_warped_override_for(
    video_id: &str,
    sig: &str,
    duration: f64,
    lines: &[crate::lrc::SyncedLine],
    bubbles: &[crate::lrc::LyricWordBubble],
    time_map: &crate::clock::LyricTimeMap,
) -> Result<String, String> {
    let lrc = crate::lrc::export_warped_lrc(lines, bubbles, time_map, Some(duration))
        .map_err(|e| format!("{e}. Giữ nguyên bản cũ."))?;
    save_manual_override_for_in(&overrides_dir(), video_id, sig, duration, &lrc)?;
    Ok(lrc)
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
        format!("{base_sig}|ov:{}", lookup_signature(ov_t, ov_a))
    } else if let Some(ref ma) = ctx.music_attribution {
        format!("{base_sig}|cid:{}", lookup_signature(&ma.track, &ma.artist))
    } else {
        base_sig.to_string()
    };
    // Scope long YouTube compilations & vague/artistless YouTube uploads by video_id
    // with a 2-minute (120s) position bucket for multi-song mixes.
    let clean_vid = ctx.video_id.trim();
    if !clean_vid.is_empty()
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
    let base_sig = lookup_signature(&ctx.title, &ctx.artist);
    let scoped = scoped_cache_sig_for_ctx(ctx, &base_sig);
    if !scoped.is_empty() {
        clear_cached_entry(&scoped, duration, pcfg);
    }
    if !base_sig.is_empty() && scoped != base_sig {
        clear_cached_entry(&base_sig, duration, pcfg);
    }
    if let Some((ref ov_t, ref ov_a)) = ctx.manual_override {
        let ov_sig = format!("{base_sig}|ov:{}", lookup_signature(ov_t, ov_a));
        clear_cached_entry(&ov_sig, duration, pcfg);
    }
    if let Some(ref ma) = ctx.music_attribution {
        let cid_sig = format!("{base_sig}|cid:{}", lookup_signature(&ma.track, &ma.artist));
        clear_cached_entry(&cid_sig, duration, pcfg);
    }
}

fn evaluate_cache_entry(entry: DiskCacheEntry, now_secs: i64) -> CacheLookup {
    let age = (now_secs - entry.cached_at_unix).max(0);
    if entry.not_found {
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

fn load_cached(cache_key: &str) -> CacheLookup {
    load_cached_in(&cache_dir(), cache_key, now_unix_secs())
}

fn load_cached_in(dir: &std::path::Path, cache_key: &str, now: i64) -> CacheLookup {
    let path = dir.join(format!("{}.json", fnv1a_hex(cache_key)));
    let Ok(raw) = fs::read_to_string(&path) else {
        return CacheLookup::Miss;
    };
    if let Ok(entry) = serde_json::from_str::<DiskCacheEntry>(&raw) {
        if entry.not_found || entry.matched.is_some() {
            return evaluate_cache_entry(entry, now);
        }
    }

    CacheLookup::Miss
}

// A cold AMLL index is not a reason to withhold an immediately playable fallback,
// but keeping it for 90 days would prevent the next lookup from trying loaded AMLL.
fn can_persist_positive_match(amll_enabled: bool, amll_index_ready: bool, provider: &str) -> bool {
    !amll_enabled || amll_index_ready || canonical_provider_family(provider) == "amll"
}

fn save_cached(cache_key: &str, matched: &MatchedLyrics, candidates: &[MatchedLyrics]) {
    let path = cache_dir().join(format!("{}.json", fnv1a_hex(cache_key)));
    let entry = DiskCacheEntry {
        cached_at_unix: now_unix_secs(),
        not_found: false,
        matched: Some(matched.clone()),
        candidates: candidates.iter().take(5).cloned().collect(),
    };
    if let Ok(json) = serde_json::to_string(&entry) {
        write_cache_file_atomic(&path, &json);
    }
}

fn save_negative_cache(cache_key: &str) {
    let path = cache_dir().join(format!("{}.json", fnv1a_hex(cache_key)));
    let entry = DiskCacheEntry {
        cached_at_unix: now_unix_secs(),
        not_found: true,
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

impl ProviderOutcome {
    /// Count/score diagnostics only: no query text, lyrics, or network credentials.
    fn log_summary(&self) {
        let (provider, ok, candidate) = match self {
            Self::Amll(ok, c) => ("AMLL", ok, c),
            Self::LrclibExact(ok, c) => ("LRCLIB exact", ok, c),
            Self::Netease(ok, c) => ("NetEase", ok, c),
            Self::QqMusic(ok, c) => ("QQ Music", ok, c),
            Self::Kugou(ok, c) => ("Kugou", ok, c),
            Self::LrclibSearch(ok, items) => {
                crate::logger::log_info(&format!("Lookup LRCLIB search network_ok={ok} items={}", items.len()));
                return;
            }
        };
        let summary = candidate.as_ref().map_or_else(|| "none".to_string(), |c| {
            format!("score={:.0} title={:.0}% artist={:.0}% reference={} plain={}",
                c.match_score, c.title_sim * 100., c.artist_sim * 100., c.is_reference_fallback, c.is_plain)
        });
        crate::logger::log_info(&format!("Lookup {provider} network_ok={ok} candidate={summary}"));
    }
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
            let cand_label = format!("{} | {}", it.track_name, it.album_name);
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
    m.resolved_iso_lang = resolved.expected_iso_lang.clone();
    m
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

impl LyricsFetcher {
    pub fn new() -> Self {
        Self {
            client: OnceLock::new(),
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

    pub fn warmup_background(&self, pcfg: ProviderConfig) {
        if pcfg.enable_amll {
            self.amll
                .trigger_background_refresh_if_needed(|| self.http_client());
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
        let mut all_network_ok = true;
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
        }

        // Primary search targets for NetEase / QQ / Kugou: `(title, artist)`.
        let mut asian_targets: Vec<(String, String)> = Vec::new();
        if let Some((rt, ra)) = resolved.remix_hyps.first() {
            asian_targets.push((rt.clone(), ra.clone()));
        }
        if let Some((bt0, ba0)) = resolved.base_hyps.first() {
            if !asian_targets.iter().any(|(t, a)| t == bt0 && a == ba0) {
                asian_targets.push((bt0.clone(), ba0.clone()));
            }
        }
        if !artist_trusted {
            if let Some((bt1, ba1)) = resolved.base_hyps.get(1) {
                if !asian_targets.iter().any(|(t, a)| t == bt1 && a == ba1) {
                    asian_targets.push((bt1.clone(), ba1.clone()));
                }
            }
        }

        for (ht, ha) in asian_targets {
            if pcfg.enable_netease {
                let c = client.clone();
                let t = ht.clone();
                let a = ha.clone();
                let tags = query_tags.clone();
                let iso = expected_iso_lang.clone();
                set.spawn(async move {
                    let (ok, res) = netease::search(
                        c,
                        t,
                        a,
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
                let tags = query_tags.clone();
                let iso = expected_iso_lang.clone();
                set.spawn(async move {
                    let (ok, res) = qqmusic::search(
                        c,
                        t,
                        a,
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
                let tags = query_tags.clone();
                let iso = expected_iso_lang.clone();
                set.spawn(async move {
                    let (ok, res) = kugou::search(
                        c,
                        t,
                        a,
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
            if conflicts_named_remix(&cand.matched_title, resolved.requested_remix.as_deref()) {
                crate::logger::log_info("Provider candidate rejected: named remix conflict");
                return;
            }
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
                Ok(Some(Err(_))) => { all_network_ok = false; continue; },
                Ok(None) | Err(_) => break,
            };
            outcome.log_summary();

            match outcome {
                ProviderOutcome::Amll(ok, res) => {
                    any_network_ok |= ok;
                    all_network_ok &= ok;
                    keep_better(&mut amll_res, res);
                }
                ProviderOutcome::LrclibExact(ok, res) => {
                    any_network_ok |= ok;
                    all_network_ok &= ok;
                    keep_better(&mut ex_res, res);
                }
                ProviderOutcome::LrclibSearch(ok, items) => {
                    any_network_ok |= ok;
                    all_network_ok &= ok;
                    all_lrclib_candidates.extend(items.into_iter().filter(|it| !conflicts_named_remix(&format!("{} | {}", it.track_name, it.album_name), resolved.requested_remix.as_deref())));
                }
                ProviderOutcome::Netease(ok, res) => {
                    any_network_ok |= ok;
                    all_network_ok &= ok;
                    keep_better(&mut ne_res, res);
                }
                ProviderOutcome::QqMusic(ok, res) => {
                    any_network_ok |= ok;
                    all_network_ok &= ok;
                    keep_better(&mut qq_res, res);
                }
                ProviderOutcome::Kugou(ok, res) => {
                    any_network_ok |= ok;
                    all_network_ok &= ok;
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
                            &format!("{} | {}", it.track_name, it.album_name),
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
        if !set.is_empty() {
            all_network_ok = false;
            crate::logger::log_info(&format!("Lookup primary race stopped with {} unfinished jobs", set.len()));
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
                let reply = tokio::time::timeout_at(t3_deadline, t3_set.join_next()).await;
                if let Ok(Some(Ok(outcome))) = &reply {
                    outcome.log_summary();
                }
                match reply {
                    Ok(Some(Ok(ProviderOutcome::Netease(ok, res)))) => {
                        any_network_ok |= ok;
                        all_network_ok &= ok;
                        keep_better(&mut ne_res, res);
                    }
                    Ok(Some(Ok(ProviderOutcome::QqMusic(ok, res)))) => {
                        any_network_ok |= ok;
                        all_network_ok &= ok;
                        keep_better(&mut qq_res, res);
                    }
                    Ok(Some(Ok(ProviderOutcome::Kugou(ok, res)))) => {
                        any_network_ok |= ok;
                        all_network_ok &= ok;
                        keep_better(&mut kg_res, res);
                    }
                    Ok(Some(Ok(_))) | Ok(Some(Err(_))) => { all_network_ok = false; continue; },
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
            if !t3_set.is_empty() {
                all_network_ok = false;
                crate::logger::log_info(&format!("Lookup fallback race stopped with {} unfinished jobs", t3_set.len()));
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
            // A partial or failed race is not a definitive miss worth caching.
            any_network_ok: any_network_ok && all_network_ok,
            winner: None,
            candidates: Vec::new(),
            timing_hint: None,
        }
    }

    /// Full track matching pipeline:
    /// 0. Manual `.lrc` / `.ttml` / `.yrc` / `.krc` override
    /// 1. Persistent disk cache (revisioned key, duration bucket, provider mask, and manual query override)
    /// 2. Stage A+B (Local Content ID / description / title + free iTunes/Deezer catalog)
    /// 3. Progressive multi-provider race (AMLL / LRCLIB / QQ / NetEase / Kugou)
    pub async fn match_track_with_context(
        &self,
        ctx: TrackContext,
        bypass_cache: bool,
        pcfg: ProviderConfig,
    ) -> MatchOutcome {
        self.maybe_schedule_periodic_cache_prune();

        let base_sig = track_signature(&ctx.title, &ctx.artist);
        let cache_sig = scoped_cache_sig_for_ctx(&ctx, &lookup_signature(&ctx.title, &ctx.artist));
        let cache_key = track_cache_key(&cache_sig, ctx.duration, pcfg);

        // Tier 0: Permanent user manual .lrc/.ttml override
        {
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
                    resolved_iso_lang: String::new(),
                    candidates: vec![ov.clone()],
                    auto_sync_hint: None,
                    studio_duration_hint: None,
                    matched: Some(ov),
                };
            }
        }

        // Tier 1: Local disk cache via spawn_blocking (skip when bypass_cache)
        if !bypass_cache {
            let ck = cache_key.clone();
            let cached_res = tokio::task::spawn_blocking(move || load_cached(&ck))
                .await
                .unwrap_or(CacheLookup::Miss);
            match cached_res {
                CacheLookup::Hit(cached_box, cached_cands) => {
                    crate::logger::log_info("Lookup positive cache hit");
                    let cached = *cached_box;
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
                        resolved_iso_lang: cached.resolved_iso_lang.clone(),
                        candidates: cached_cands,
                        auto_sync_hint: timing_hint,
                        studio_duration_hint: cached.matched_duration,
                        matched: Some(cached),
                    };
                }
                CacheLookup::NegativeHit => {
                    crate::logger::log_info("Lookup negative cache hit");
                    let local = resolver::resolve_local(&ctx);
                    return MatchOutcome {
                        resolved_title: local.canonical_title,
                        resolved_artist: local.canonical_artist,
                        resolved_source: local.resolve_source,
                        resolved_iso_lang: local.expected_iso_lang,
                        candidates: Vec::new(),
                        auto_sync_hint: None,
                        studio_duration_hint: local.canonical_duration,
                        matched: None,
                    };
                }
                CacheLookup::Miss => {}
            }
        }

        let client = self.http_client();
        crate::logger::log_info(&format!("Lookup start provider_mask={:05b} bypass_cache={bypass_cache}", pcfg.bitmask()));
        let resolved = resolver::resolve_local_and_catalog(&client, &ctx, bypass_cache).await;
        let amll_index_ready = !pcfg.enable_amll || tokio::task::spawn_blocking(crate::providers::amll::has_index_on_disk).await.unwrap_or(false);
        let race = self
            .run_provider_race(&client, &resolved, ctx.duration, pcfg)
            .await;

        if let Some(m) = race.winner {
            crate::logger::log_info(&format!("Lookup selected provider={} score={:.0} candidates={}", m.provider, m.match_score, race.candidates.len()));
            let annotated = annotate_resolved(m, &resolved);
            let annotated_cands: Vec<MatchedLyrics> = race
                .candidates
                .into_iter()
                .map(|c| annotate_resolved(c, &resolved))
                .collect();
            if can_persist_positive_match(pcfg.enable_amll, amll_index_ready, &annotated.provider) {
                let ck_save = cache_key.clone();
                let ann_save = annotated.clone();
                let cands_save = annotated_cands.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    save_cached(&ck_save, &ann_save, &cands_save);
                }).await;
            }
            return MatchOutcome {
                resolved_title: resolved.canonical_title,
                resolved_artist: resolved.canonical_artist,
                resolved_source: resolved.resolve_source,
                resolved_iso_lang: resolved.expected_iso_lang,
                candidates: annotated_cands,
                auto_sync_hint: race.timing_hint,
                studio_duration_hint: resolved.canonical_duration,
                matched: Some(annotated),
            };
        }

        crate::logger::log_info(&format!("Lookup no accepted candidate complete_miss={}", race.any_network_ok));
        if race.any_network_ok {
            let ck_neg = cache_key.clone();
            let _ = tokio::task::spawn_blocking(move || {
                save_negative_cache(&ck_neg);
            })
            .await;
        }

        MatchOutcome {
            resolved_title: resolved.canonical_title,
            resolved_artist: resolved.canonical_artist,
            resolved_source: resolved.resolve_source,
            resolved_iso_lang: resolved.expected_iso_lang,
            candidates: Vec::new(),
            auto_sync_hint: None,
            studio_duration_hint: resolved.canonical_duration,
            matched: None,
        }
    }
}

#[cfg(test)]
mod tests;
