use crate::config::{cache_dir, fnv1a_hex, overrides_dir};
use crate::lrc::{detect_lyric_format, LyricFormat};
use crate::providers::amll::AmllProvider;
use crate::providers::lrclib::{self, LrclibItem};
use crate::providers::{
    generate_search_plan, is_version_mismatch, kugou, netease, qqmusic, track_cache_key,
    track_offset_key, ProviderConfig, VersionKind,
};
use serde::{Deserialize, Serialize};
use std::fs;
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::task::JoinSet;

pub use crate::providers::track_signature;

const NEGATIVE_CACHE_TTL_SECS: i64 = 24 * 3600; // 24 hours
const REFERENCE_FALLBACK_CACHE_TTL_SECS: i64 = 3 * 24 * 3600; // 3 days (check sooner if a real Remix LRC appears!)
const PLAIN_CACHE_TTL_SECS: i64 = 7 * 24 * 3600; // 7 days
const SYNCED_CACHE_TTL_SECS: i64 = 90 * 24 * 3600; // 90 days
const PROGRESSIVE_GRACE_MS: u64 = 850;
const TIER2_OVERALL_DEADLINE_MS: u64 = 4500;

#[derive(Debug, Clone, Serialize, Deserialize)]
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
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DiskCacheEntry {
    #[serde(default)]
    cached_at_unix: i64,
    #[serde(default)]
    not_found: bool,
    matched: Option<MatchedLyrics>,
}

enum CacheLookup {
    Hit(MatchedLyrics),
    NegativeHit,
    Miss,
}

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

// ================================================================
// Persistent Disk Cache (Duration + Provider-aware TTL) & Manual Overrides
// ================================================================

fn load_override_by_key(key: &str) -> Option<MatchedLyrics> {
    let path = overrides_dir().join(format!("{}.lrc", fnv1a_hex(key)));
    let raw = fs::read_to_string(path).ok()?;
    let trimmed = raw.trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        return None;
    }
    let fmt = detect_lyric_format(trimmed);
    Some(MatchedLyrics {
        raw_lrc: trimmed.to_string(),
        duration: 180.0,
        provider: "override".to_string(),
        is_plain: fmt == LyricFormat::Plain,
        format: fmt,
        secondary_lrc: None,
        is_reference_fallback: false,
        matched_duration: None,
    })
}

pub fn load_manual_override(sig: &str, duration: f64) -> Option<MatchedLyrics> {
    let scoped = track_offset_key(sig, duration);
    if scoped != sig {
        if let Some(ov) = load_override_by_key(&scoped) {
            return Some(ov);
        }
    }
    load_override_by_key(sig)
}

pub fn has_manual_override(sig: &str, duration: f64) -> bool {
    if sig.is_empty() {
        return false;
    }
    let scoped = track_offset_key(sig, duration);
    overrides_dir()
        .join(format!("{}.lrc", fnv1a_hex(&scoped)))
        .is_file()
        || overrides_dir()
            .join(format!("{}.lrc", fnv1a_hex(sig)))
            .is_file()
}

pub fn save_manual_override(sig: &str, duration: f64, raw_lrc: &str) {
    let key = track_offset_key(sig, duration);
    let path = overrides_dir().join(format!("{}.lrc", fnv1a_hex(&key)));
    let _ = fs::write(path, raw_lrc.trim_start_matches('\u{feff}'));
}

pub fn clear_manual_override(sig: &str, duration: f64) {
    let scoped = track_offset_key(sig, duration);
    let _ = fs::remove_file(overrides_dir().join(format!("{}.lrc", fnv1a_hex(&scoped))));
    let _ = fs::remove_file(overrides_dir().join(format!("{}.lrc", fnv1a_hex(sig))));
}

pub fn clear_cached_entry(sig: &str, duration: f64, pcfg: ProviderConfig) {
    let scoped = track_cache_key(sig, duration, pcfg);
    let _ = fs::remove_file(cache_dir().join(format!("{}.json", fnv1a_hex(&scoped))));
    let _ = fs::remove_file(cache_dir().join(format!("{}.json", fnv1a_hex(sig))));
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
    CacheLookup::Hit(item)
}

fn load_cached(cache_key: &str) -> CacheLookup {
    let path = cache_dir().join(format!("{}.json", fnv1a_hex(cache_key)));
    let Ok(raw) = fs::read_to_string(&path) else {
        return CacheLookup::Miss;
    };
    let now = now_unix_secs();

    if let Ok(entry) = serde_json::from_str::<DiskCacheEntry>(&raw) {
        if entry.not_found || entry.matched.is_some() {
            return evaluate_cache_entry(entry, now);
        }
    }

    CacheLookup::Miss
}

fn save_cached(cache_key: &str, matched: &MatchedLyrics) {
    let path = cache_dir().join(format!("{}.json", fnv1a_hex(cache_key)));
    let entry = DiskCacheEntry {
        cached_at_unix: now_unix_secs(),
        not_found: false,
        matched: Some(matched.clone()),
    };
    if let Ok(json) = serde_json::to_string(&entry) {
        let _ = fs::write(path, json);
    }
}

fn save_negative_cache(cache_key: &str) {
    let path = cache_dir().join(format!("{}.json", fnv1a_hex(cache_key)));
    let entry = DiskCacheEntry {
        cached_at_unix: now_unix_secs(),
        not_found: true,
        matched: None,
    };
    if let Ok(json) = serde_json::to_string(&entry) {
        let _ = fs::write(path, json);
    }
}

pub struct LyricsFetcher {
    client: OnceLock<reqwest::Client>,
    amll: AmllProvider,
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
    allow_reference_fallback: bool,
}

fn pick_best_from_pool(pool: ProviderPool<'_>) -> Option<MatchedLyrics> {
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
        allow_reference_fallback,
    } = pool;
    let eligible = |m: &MatchedLyrics| -> bool { allow_reference_fallback || !m.is_reference_fallback };

    // Determine best duration-matched LRCLIB search candidate first (needed for AMLL duration arbitration)
    let best_lrclib_search = all_lrclib_candidates
        .iter()
        .filter_map(|it| {
            lrclib::score_lrclib_item(it, all_hyps, query_tags, target_dur, true).map(|sc| {
                let cand_label = format!("{} {}", it.track_name, it.album_name);
                let is_ref = is_version_mismatch(&cand_label, query_tags);
                (it, sc, is_ref)
            })
        })
        .filter(|(_, _, is_ref)| allow_reference_fallback || !is_ref)
        .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
        .and_then(|(best, _, is_ref)| {
            best.synced_lyrics.as_ref().map(|lrc| {
                let md = if best.duration > 5.0 {
                    Some(best.duration)
                } else {
                    None
                };
                MatchedLyrics {
                    raw_lrc: lrc.clone(),
                    duration: md.unwrap_or(duration),
                    provider: "lrclib_cleaned".to_string(),
                    is_plain: false,
                    format: LyricFormat::Lrc,
                    secondary_lrc: None,
                    is_reference_fallback: is_ref,
                    matched_duration: md,
                }
            })
        });

    let has_tight_duration_lrc = ex_res
        .as_ref()
        .is_some_and(|m| eligible(m) && duration_within(m.matched_duration, target_dur, 6.0))
        || best_lrclib_search
            .as_ref()
            .is_some_and(|m| duration_within(m.matched_duration, target_dur, 6.0))
        || qq_res
            .as_ref()
            .is_some_and(|m| eligible(m) && duration_within(m.matched_duration, target_dur, 6.0))
        || ne_res
            .as_ref()
            .is_some_and(|m| eligible(m) && duration_within(m.matched_duration, target_dur, 6.0));

    // Priority 1: True Word-Level Karaoke (AMLL TTML > NetEase YRC > Kugou KRC)
    // Guard AMLL against severe duration mismatch (>18s, e.g. 5:00 MV vs 3:25 album TTML)
    // when another provider has a tight duration match!
    if let Some(ref amll_hit) = amll_res {
        if eligible(amll_hit) {
            let amll_dur_ok =
                !has_tight_duration_lrc || duration_within(amll_hit.matched_duration, target_dur, 18.0);
            if amll_dur_ok {
                return Some(amll_hit.clone());
            }
        }
    }
    if let Some(ref ne) = ne_res {
        if eligible(ne) && ne.format == LyricFormat::Yrc {
            return Some(ne.clone());
        }
    }
    if let Some(ref kg) = kg_res {
        if eligible(kg) && kg.format == LyricFormat::Krc {
            return Some(kg.clone());
        }
    }

    // Priority 2: LRCLIB Exact & Scored Search (with duration-checked bilingual bonus)
    if let Some(mut exact_hit) = ex_res.filter(eligible) {
        if exact_hit.secondary_lrc.is_none() {
            exact_hit.secondary_lrc = compatible_secondary(ne_res.as_ref(), exact_hit.matched_duration)
                .or_else(|| compatible_secondary(qq_res.as_ref(), exact_hit.matched_duration));
        }
        return Some(exact_hit);
    }

    if let Some(mut cleaned_hit) = best_lrclib_search {
        if cleaned_hit.secondary_lrc.is_none() {
            cleaned_hit.secondary_lrc =
                compatible_secondary(ne_res.as_ref(), cleaned_hit.matched_duration)
                    .or_else(|| compatible_secondary(qq_res.as_ref(), cleaned_hit.matched_duration));
        }
        return Some(cleaned_hit);
    }

    // Priority 3: Line-level QQ Music / NetEase / Kugou, then deferred AMLL if nothing else matched
    if let Some(qq) = qq_res.filter(eligible) {
        return Some(qq);
    }
    if let Some(ne) = ne_res.filter(eligible) {
        return Some(ne);
    }
    if let Some(kg) = kg_res.filter(eligible) {
        return Some(kg);
    }
    if let Some(amll_hit) = amll_res.filter(eligible) {
        return Some(amll_hit);
    }
    None
}

impl LyricsFetcher {
    pub fn new() -> Self {
        Self {
            client: OnceLock::new(),
            amll: AmllProvider::new(),
        }
    }

    /// Lazily builds the shared HTTP client on first network need so cached tracks,
    /// local `.lrc` overrides, Showcase, and YouTube CC never load Windows TLS/Schannel DLLs.
    fn http_client(&self) -> reqwest::Client {
        self.client
            .get_or_init(|| {
                reqwest::Client::builder()
                    .user_agent("FloatLyric/0.4.0 (https://github.com/AcAndie/Float_Lyric)")
                    .timeout(Duration::from_secs(7))
                    .pool_max_idle_per_host(1)
                    .pool_idle_timeout(Duration::from_secs(15))
                    .build()
                    .expect("Failed to create HTTP client")
            })
            .clone()
    }

    pub fn warmup_background(&self, pcfg: ProviderConfig) {
        if pcfg.enable_amll {
            self.amll
                .trigger_background_refresh_if_needed(|| self.http_client());
        }
    }

    /// Progressive-Race Multi-Provider Matcher (eliminates 7–14s tail-latency blocking!):
    /// 0. User dropped/saved manual override (.lrc / .ttml / .yrc / .krc)
    /// 1. Local disk cache keyed by `(sig, duration_bucket, provider_bitmask)`
    /// 2. Progressive parallel fan-out via `JoinSet`:
    ///    - Remix-aware: searches version-preserving hypotheses alongside base hypotheses
    ///    - Immediate win on duration-verified Word-Level match (AMLL TTML / NetEase YRC / Kugou KRC)
    ///    - 850ms grace window after first strong Line-Level match so a hung server never blocks lyrics!
    ///    - 4.5s overall deadline on Tier 2
    /// 3. Reversed-hypothesis fallback for Asian tracks if nothing synced found yet
    /// 4. Reference-original fallback (for Remixes / Speed Up / Slowed with no dedicated Remix LRC)
    /// 5. LRCLIB Plain Lyrics fallback
    pub async fn match_track(
        &self,
        title: &str,
        artist: &str,
        album: &str,
        duration: f64,
        bypass_cache: bool,
        pcfg: ProviderConfig,
    ) -> Option<MatchedLyrics> {
        let sig = track_signature(title, artist);
        let cache_key = track_cache_key(&sig, duration, pcfg);

        // Tier 0: Permanent user manual override
        if let Some(ov) = load_manual_override(&sig, duration) {
            return Some(ov);
        }

        // Tier 1: Local disk cache (duration + provider aware)
        if !bypass_cache {
            match load_cached(&cache_key) {
                CacheLookup::Hit(cached) => return Some(cached),
                CacheLookup::NegativeHit => return None,
                CacheLookup::Miss => {}
            }
        }

        let target_dur = if duration > 5.0 { Some(duration) } else { None };
        let plan = generate_search_plan(title, artist);
        let query_tags = plan.query_tags.clone();
        let is_remix_query = plan.version_kind != VersionKind::Original;

        // Combine version-preserving hypotheses first (if remix) followed by base hypotheses
        let mut all_hyps: Vec<(String, String)> = Vec::new();
        for h in &plan.remix_hyps {
            all_hyps.push(h.clone());
        }
        for h in &plan.base_hyps {
            if !all_hyps.contains(h) {
                all_hyps.push(h.clone());
            }
        }

        let mut any_network_ok = false;
        let client = self.http_client();
        let mut set: JoinSet<ProviderOutcome> = JoinSet::new();

        // Tier 2: Spawn ALL enabled providers into a single Progressive JoinSet
        if pcfg.enable_amll {
            let amll = self.amll.clone();
            let c = client.clone();
            let h = all_hyps.clone();
            let tags = query_tags.clone();
            set.spawn(async move {
                let (ok, res) = amll.search(c, h, tags, duration).await;
                ProviderOutcome::Amll(ok, res)
            });
        }

        if pcfg.enable_lrclib {
            if let Some((t, a)) = all_hyps.iter().find(|(_, a)| !a.is_empty()) {
                let c = client.clone();
                let tt = t.clone();
                let aa = a.clone();
                let alb = album.to_string();
                let tags = query_tags.clone();
                set.spawn(async move {
                    let (ok, res) =
                        lrclib::fetch_exact(c, tt, aa, alb, duration, target_dur, tags).await;
                    ProviderOutcome::LrclibExact(ok, res)
                });
            }
            // For remixes, search both remix_hyps[0] and base_hyps[0..2] in parallel
            let mut search_targets: Vec<(String, String)> = Vec::new();
            if let Some(rh) = plan.remix_hyps.first() {
                search_targets.push(rh.clone());
            }
            for bh in plan.base_hyps.iter().take(if is_remix_query { 2 } else { 3 }) {
                if !search_targets.contains(bh) {
                    search_targets.push(bh.clone());
                }
            }
            for hyp in search_targets {
                let c = client.clone();
                set.spawn(async move {
                    let (ok, items) = lrclib::fetch_search(c, Some(hyp)).await;
                    ProviderOutcome::LrclibSearch(ok, items)
                });
            }
        }

        // Primary search targets for NetEase / QQ / Kugou:
        // - Original track: `base_hyps[0]`
        // - Remix track: BOTH `remix_hyps[0]` (try to find true Remix LRC) AND `base_hyps[0]` (reference fallback)
        let mut asian_targets: Vec<(String, String)> = Vec::new();
        if let Some(rh) = plan.remix_hyps.first() {
            asian_targets.push(rh.clone());
        }
        if let Some(bh) = plan.base_hyps.first() {
            if !asian_targets.contains(bh) {
                asian_targets.push(bh.clone());
            }
        }

        for (ht, ha) in asian_targets {
            if pcfg.enable_netease {
                let c = client.clone();
                let t = ht.clone();
                let a = ha.clone();
                let tags = query_tags.clone();
                set.spawn(async move {
                    let (ok, res) = netease::search(c, t, a, target_dur, tags).await;
                    ProviderOutcome::Netease(ok, res)
                });
            }
            if pcfg.enable_qqmusic {
                let c = client.clone();
                let t = ht.clone();
                let a = ha.clone();
                let tags = query_tags.clone();
                set.spawn(async move {
                    let (ok, res) = qqmusic::search(c, t, a, target_dur, tags).await;
                    ProviderOutcome::QqMusic(ok, res)
                });
            }
            if pcfg.enable_kugou {
                let c = client.clone();
                let t = ht.clone();
                let a = ha.clone();
                let tags = query_tags.clone();
                set.spawn(async move {
                    let (ok, res) = kugou::search(c, t, a, target_dur, tags).await;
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
                    // Always prefer exact version match over reference fallback, and word-level over line-level
                    (cur.is_reference_fallback && !cand.is_reference_fallback)
                        || (cur.is_reference_fallback == cand.is_reference_fallback
                            && !is_word_level_format(cur.format)
                            && is_word_level_format(cand.format))
                }
            };
            if replace {
                *slot = Some(cand);
            }
        };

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

            // Immediate Win check: duration-verified Word-Level exact match -> return immediately!
            let amll_instant_win = amll_res.as_ref().is_some_and(|m| {
                !m.is_reference_fallback && duration_within(m.matched_duration, target_dur, 15.0)
            });
            let yrc_instant_win = ne_res.as_ref().is_some_and(|m| {
                !m.is_reference_fallback
                    && m.format == LyricFormat::Yrc
                    && duration_within(m.matched_duration, target_dur, 6.0)
            });
            let krc_instant_win = kg_res.as_ref().is_some_and(|m| {
                !m.is_reference_fallback
                    && m.format == LyricFormat::Krc
                    && duration_within(m.matched_duration, target_dur, 6.0)
            });
            if amll_instant_win || yrc_instant_win || krc_instant_win {
                break;
            }

            // Grace Window trigger: once we have a strong synced non-fallback candidate,
            // wait at most 850ms for fast word-level sources so a hung server never blocks for 7s!
            if grace_deadline.is_none() {
                let has_strong_synced = ex_res.as_ref().is_some_and(|m| !m.is_reference_fallback)
                    || qq_res.as_ref().is_some_and(|m| !m.is_reference_fallback)
                    || ne_res.as_ref().is_some_and(|m| !m.is_reference_fallback)
                    || kg_res.as_ref().is_some_and(|m| !m.is_reference_fallback)
                    || all_lrclib_candidates.iter().any(|it| {
                        lrclib::score_lrclib_item(it, &all_hyps, &query_tags, target_dur, true)
                            .is_some()
                            && !is_version_mismatch(
                                &format!("{} {}", it.track_name, it.album_name),
                                &query_tags,
                            )
                    });
                if has_strong_synced {
                    grace_deadline =
                        Some(tokio::time::Instant::now() + Duration::from_millis(PROGRESSIVE_GRACE_MS));
                }
            }
        }
        set.abort_all();

        // Pass 1: Prefer an EXACT version match (not a reference fallback!)
        if let Some(best_exact) = pick_best_from_pool(ProviderPool {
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
            allow_reference_fallback: false,
        }) {
            save_cached(&cache_key, &best_exact);
            return Some(best_exact);
        }

        // Tier 3: Second-hypothesis fallback (handles reversed "Title - Artist" on Asian tracks)
        if let Some((ht, ha)) = plan.base_hyps.get(1) {
            let mut t3_set: JoinSet<ProviderOutcome> = JoinSet::new();
            if pcfg.enable_netease {
                let c = client.clone();
                let t = ht.clone();
                let a = ha.clone();
                let tags = query_tags.clone();
                t3_set.spawn(async move {
                    let (ok, res) = netease::search(c, t, a, target_dur, tags).await;
                    ProviderOutcome::Netease(ok, res)
                });
            }
            if pcfg.enable_qqmusic {
                let c = client.clone();
                let t = ht.clone();
                let a = ha.clone();
                let tags = query_tags.clone();
                t3_set.spawn(async move {
                    let (ok, res) = qqmusic::search(c, t, a, target_dur, tags).await;
                    ProviderOutcome::QqMusic(ok, res)
                });
            }
            if pcfg.enable_kugou {
                let c = client.clone();
                let t = ht.clone();
                let a = ha.clone();
                let tags = query_tags.clone();
                t3_set.spawn(async move {
                    let (ok, res) = kugou::search(c, t, a, target_dur, tags).await;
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
                if ne_res.as_ref().is_some_and(|m| !m.is_reference_fallback)
                    || qq_res.as_ref().is_some_and(|m| !m.is_reference_fallback)
                    || kg_res.as_ref().is_some_and(|m| !m.is_reference_fallback)
                {
                    break;
                }
            }
            t3_set.abort_all();

            if let Some(best_t3) = pick_best_from_pool(ProviderPool {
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
                allow_reference_fallback: false,
            }) {
                save_cached(&cache_key, &best_t3);
                return Some(best_t3);
            }
        }

        // Pass 2 (Remix Reference Fallback): No dedicated Remix LRC found — return the best Original
        // lyrics explicitly flagged `is_reference_fallback = true` so Phase 2 Tempo-Warp & Tap-Sync
        // can align it cleanly to the Remix/SpeedUp/Slowed track!
        if is_remix_query {
            if let Some(mut ref_hit) = pick_best_from_pool(ProviderPool {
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
                allow_reference_fallback: true,
            }) {
                ref_hit.is_reference_fallback = true;
                save_cached(&cache_key, &ref_hit);
                return Some(ref_hit);
            }
        }

        // Tier 4: Last-resort LRCLIB plainLyrics fallback (cached with 7-day TTL)
        if let Some((best_plain, _)) = all_lrclib_candidates
            .iter()
            .filter_map(|it| {
                lrclib::score_lrclib_item(it, &all_hyps, &query_tags, target_dur, false)
                    .map(|sc| (it, sc))
            })
            .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
        {
            if let Some(ref plain) = best_plain.plain_lyrics {
                if !plain.trim().is_empty() {
                    let md = if best_plain.duration > 5.0 {
                        Some(best_plain.duration)
                    } else {
                        None
                    };
                    let matched = MatchedLyrics {
                        raw_lrc: plain.clone(),
                        duration: md.unwrap_or(duration),
                        provider: "lrclib_plain".to_string(),
                        is_plain: true,
                        format: LyricFormat::Plain,
                        secondary_lrc: None,
                        is_reference_fallback: is_remix_query,
                        matched_duration: md,
                    };
                    save_cached(&cache_key, &matched);
                    return Some(matched);
                }
            }
        }

        if any_network_ok {
            save_negative_cache(&cache_key);
        }

        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::{
        choose_secondary_lrc, clean_artist_text, clean_single_text, detect_version_tags,
        generate_query_hypotheses, token_similarity, version_tag_penalty,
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
            cached_at_unix: now - 3600,
            not_found: true,
            matched: None,
        };
        assert!(matches!(
            evaluate_cache_entry(neg_fresh, now),
            CacheLookup::NegativeHit
        ));

        let neg_old = DiskCacheEntry {
            cached_at_unix: now - NEGATIVE_CACHE_TTL_SECS - 10,
            not_found: true,
            matched: None,
        };
        assert!(matches!(
            evaluate_cache_entry(neg_old, now),
            CacheLookup::Miss
        ));

        let plain_old = DiskCacheEntry {
            cached_at_unix: now - PLAIN_CACHE_TTL_SECS - 10,
            not_found: false,
            matched: Some(MatchedLyrics {
                raw_lrc: "hello".into(),
                duration: 180.0,
                provider: "lrclib_plain".into(),
                is_plain: true,
                format: LyricFormat::Plain,
                secondary_lrc: None,
                is_reference_fallback: false,
                matched_duration: None,
            }),
        };
        assert!(matches!(
            evaluate_cache_entry(plain_old, now),
            CacheLookup::Miss
        ));

        let synced_fresh = DiskCacheEntry {
            cached_at_unix: now - 100,
            not_found: false,
            matched: Some(MatchedLyrics {
                raw_lrc: "[00:01.00] hi".into(),
                duration: 180.0,
                provider: "netease_yrc".into(),
                is_plain: false,
                format: LyricFormat::Yrc,
                secondary_lrc: Some("[00:01.00] xin chào".into()),
                is_reference_fallback: false,
                matched_duration: Some(180.0),
            }),
        };
        match evaluate_cache_entry(synced_fresh, now) {
            CacheLookup::Hit(m) => {
                assert_eq!(m.provider, "cache:netease_yrc");
                assert_eq!(m.format, LyricFormat::Yrc);
                assert_eq!(m.secondary_lrc.as_deref(), Some("[00:01.00] xin chào"));
            }
            _ => panic!("Expected cache hit"),
        }

        // Reference fallback (original lyrics used for a Remix) expires after 3 days, not 90 days!
        let ref_old = DiskCacheEntry {
            cached_at_unix: now - REFERENCE_FALLBACK_CACHE_TTL_SECS - 10,
            not_found: false,
            matched: Some(MatchedLyrics {
                raw_lrc: "[00:01.00] hi".into(),
                duration: 180.0,
                provider: "lrclib_exact".into(),
                is_plain: false,
                format: LyricFormat::Lrc,
                secondary_lrc: None,
                is_reference_fallback: true,
                matched_duration: Some(180.0),
            }),
        };
        assert!(matches!(evaluate_cache_entry(ref_old, now), CacheLookup::Miss));
    }

    #[test]
    fn test_remix_signature_separation_and_two_way_penalty() {
        let sig_orig = track_signature("Nơi Này Có Anh", "Sơn Tùng M-TP");
        let sig_remix = track_signature("Nơi Này Có Anh (Vinahouse Remix)", "Sơn Tùng M-TP");
        let sig_speed = track_signature("Nơi Này Có Anh (Speed Up)", "Sơn Tùng M-TP");
        assert_ne!(sig_orig, sig_remix);
        assert_ne!(sig_orig, sig_speed);
        assert_ne!(sig_remix, sig_speed);

        // False-positive guard on ordinary song titles!
        assert!(detect_version_tags("Live Forever - Oasis").is_empty());
        assert!(detect_version_tags("Discover Me").is_empty());
        assert!(detect_version_tags("Our House").is_empty());

        // Plan classification
        let plan_vh = generate_search_plan("Cắt Đôi Nỗi Sầu (Vinahouse Remix)", "Tăng Duy Tân");
        assert_eq!(plan_vh.version_kind, VersionKind::StructuralRemix);
        assert!(!plan_vh.remix_hyps.is_empty());
        assert!(plan_vh.remix_hyps[0].0.to_lowercase().contains("vinahouse"));

        let plan_su = generate_search_plan("Em Của Ngày Hôm Qua (Speed Up)", "Sơn Tùng M-TP");
        assert_eq!(plan_su.version_kind, VersionKind::LinearTempoShift);

        // Two-way penalty: when searching a Remix, actual Remix candidate beats Original!
        let pen_remix_cand =
            version_tag_penalty("Cắt Đôi Nỗi Sầu (Vinahouse Remix)", &plan_vh.query_tags);
        let pen_orig_cand = version_tag_penalty("Cắt Đôi Nỗi Sầu", &plan_vh.query_tags);
        assert!(
            pen_remix_cand < pen_orig_cand,
            "Remix candidate ({pen_remix_cand}) must beat Original ({pen_orig_cand})"
        );
    }

    #[test]
    fn test_amll_duration_mismatch_yields_to_exact_lrclib_and_secondary_check() {
        let amll_short = MatchedLyrics {
            raw_lrc: "<tt></tt>".into(),
            duration: 200.0,
            provider: "amll_ttml".into(),
            is_plain: false,
            format: LyricFormat::Ttml,
            secondary_lrc: None,
            is_reference_fallback: false,
            matched_duration: Some(200.0), // 3:20 album edit
        };
        let lrclib_mv = MatchedLyrics {
            raw_lrc: "[00:45.00] MV start".into(),
            duration: 280.0,
            provider: "lrclib_exact".into(),
            is_plain: false,
            format: LyricFormat::Lrc,
            secondary_lrc: None,
            is_reference_fallback: false,
            matched_duration: Some(280.0), // 4:40 MV edit matching playing duration!
        };
        let ne_short_trans = MatchedLyrics {
            raw_lrc: "[00:05.00] orig".into(),
            duration: 200.0,
            provider: "netease".into(),
            is_plain: false,
            format: LyricFormat::Lrc,
            secondary_lrc: Some("[00:05.00] misaligned translation".into()),
            is_reference_fallback: false,
            matched_duration: Some(200.0), // 80s shorter than MV -> MUST NOT attach!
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
            allow_reference_fallback: false,
        })
        .expect("should pick duration-matched MV LRC over mismatched AMLL");

        assert_eq!(picked.provider, "lrclib_exact");
        assert_eq!(
            picked.secondary_lrc, None,
            "Must NOT attach 200s translation onto 280s MV track"
        );
    }
}
