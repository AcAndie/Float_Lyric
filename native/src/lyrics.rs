use crate::config::{cache_dir, fnv1a_hex, overrides_dir};
use crate::lrc::{detect_lyric_format, LyricFormat};
use crate::providers::amll::AmllProvider;
use crate::providers::lrclib::{self, LrclibItem};
use crate::providers::{
    detect_version_tags, generate_query_hypotheses, kugou, netease, qqmusic, track_cache_key,
    track_offset_key, ProviderConfig,
};
use serde::{Deserialize, Serialize};
use std::fs;
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub use crate::providers::track_signature;

const NEGATIVE_CACHE_TTL_SECS: i64 = 24 * 3600; // 24 hours
const PLAIN_CACHE_TTL_SECS: i64 = 7 * 24 * 3600; // 7 days
const SYNCED_CACHE_TTL_SECS: i64 = 90 * 24 * 3600; // 90 days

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

    /// Truly Parallel Multi-Provider Matcher prioritizing Word-Level Karaoke (TTML / YRC / KRC / eLRC)
    /// over Line-Level LRC (LRCLIB / QQ Music / NetEase / Kugou) over Plain fallback:
    /// 0. User dropped/saved manual override (.lrc / .ttml / .yrc / .krc)
    /// 1. Local disk cache keyed by `(sig, duration_bucket, provider_bitmask)`
    /// 2. Full-parallel fan-out: AMLL TTML (streaming disk index) + LRCLIB Exact + LRCLIB Search
    ///    + NetEase (YRC + filtered tlyric/romalrc) + QQ Music (LRC + filtered trans) + Kugou (KRC)
    /// 3. Reversed-hypothesis fallback for NetEase / QQ Music / Kugou if nothing synced found yet
    /// 4. LRCLIB Plain Lyrics fallback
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
        let hyps = generate_query_hypotheses(title, artist);
        let query_tags = detect_version_tags(&format!("{title} {artist}"));
        let mut any_network_ok = false;

        let client = self.http_client();

        // Tier 2: Launch ALL enabled providers in parallel so no single slow source blocks others!
        let amll_task = if pcfg.enable_amll {
            let amll = self.amll.clone();
            let c = client.clone();
            let h = hyps.clone();
            let tags = query_tags.clone();
            Some(tokio::spawn(async move {
                amll.search(c, h, tags, duration).await
            }))
        } else {
            None
        };

        let lrclib_exact_task = if pcfg.enable_lrclib {
            hyps.iter().find(|(_, a)| !a.is_empty()).map(|(t, a)| {
                tokio::spawn(lrclib::fetch_exact(
                    client.clone(),
                    t.clone(),
                    a.clone(),
                    album.to_string(),
                    duration,
                    target_dur,
                ))
            })
        } else {
            None
        };

        let mut lrclib_tasks = Vec::new();
        if pcfg.enable_lrclib {
            for hyp in hyps.iter().take(3) {
                lrclib_tasks.push(tokio::spawn(lrclib::fetch_search(
                    client.clone(),
                    Some(hyp.clone()),
                )));
            }
        }

        let ne_task = if pcfg.enable_netease {
            hyps.first().map(|(ht, ha)| {
                tokio::spawn(netease::search(
                    client.clone(),
                    ht.clone(),
                    ha.clone(),
                    target_dur,
                    query_tags.clone(),
                ))
            })
        } else {
            None
        };

        let qq_task = if pcfg.enable_qqmusic {
            hyps.first().map(|(ht, ha)| {
                tokio::spawn(qqmusic::search(
                    client.clone(),
                    ht.clone(),
                    ha.clone(),
                    target_dur,
                    query_tags.clone(),
                ))
            })
        } else {
            None
        };

        let kg_task = if pcfg.enable_kugou {
            hyps.first().map(|(ht, ha)| {
                tokio::spawn(kugou::search(
                    client.clone(),
                    ht.clone(),
                    ha.clone(),
                    target_dur,
                    query_tags.clone(),
                ))
            })
        } else {
            None
        };

        // Collect all parallel results
        let (amll_ok, amll_res) = match amll_task {
            Some(t) => t.await.unwrap_or((false, None)),
            None => (false, None),
        };
        let (ex_ok, ex_res) = match lrclib_exact_task {
            Some(t) => t.await.unwrap_or((false, None)),
            None => (false, None),
        };
        let mut all_lrclib_candidates: Vec<LrclibItem> = Vec::new();
        for task in lrclib_tasks {
            let (ok, items) = task.await.unwrap_or((false, Vec::new()));
            if ok {
                any_network_ok = true;
            }
            all_lrclib_candidates.extend(items);
        }
        let (ne_ok, ne_res) = match ne_task {
            Some(t) => t.await.unwrap_or((false, None)),
            None => (false, None),
        };
        let (qq_ok, qq_res) = match qq_task {
            Some(t) => t.await.unwrap_or((false, None)),
            None => (false, None),
        };
        let (kg_ok, kg_res) = match kg_task {
            Some(t) => t.await.unwrap_or((false, None)),
            None => (false, None),
        };

        if amll_ok || ex_ok || ne_ok || qq_ok || kg_ok {
            any_network_ok = true;
        }

        // Priority 1: True word-level karaoke (AMLL TTML > NetEase YRC > Kugou KRC)
        if let Some(amll_hit) = amll_res {
            save_cached(&cache_key, &amll_hit);
            return Some(amll_hit);
        }
        if let Some(ref ne) = ne_res {
            if ne.format == LyricFormat::Yrc {
                save_cached(&cache_key, ne);
                return Some(ne.clone());
            }
        }
        if let Some(ref kg) = kg_res {
            if kg.format == LyricFormat::Krc {
                save_cached(&cache_key, kg);
                return Some(kg.clone());
            }
        }

        // Optional bonus bilingual translation from NetEase or QQ Music
        let bonus_secondary = ne_res
            .as_ref()
            .and_then(|n| n.secondary_lrc.clone())
            .or_else(|| qq_res.as_ref().and_then(|q| q.secondary_lrc.clone()));

        // Priority 2: LRCLIB Exact & Scored Search
        if let Some(mut exact_hit) = ex_res {
            if exact_hit.secondary_lrc.is_none() {
                exact_hit.secondary_lrc = bonus_secondary;
            }
            save_cached(&cache_key, &exact_hit);
            return Some(exact_hit);
        }

        if let Some((best, _)) = all_lrclib_candidates
            .iter()
            .filter_map(|it| {
                lrclib::score_lrclib_item(it, &hyps, &query_tags, target_dur, true)
                    .map(|sc| (it, sc))
            })
            .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
        {
            if let Some(ref lrc) = best.synced_lyrics {
                let matched = MatchedLyrics {
                    raw_lrc: lrc.clone(),
                    duration: if best.duration > 5.0 {
                        best.duration
                    } else {
                        duration
                    },
                    provider: "lrclib_cleaned".to_string(),
                    is_plain: false,
                    format: LyricFormat::Lrc,
                    secondary_lrc: bonus_secondary,
                };
                save_cached(&cache_key, &matched);
                return Some(matched);
            }
        }

        // Priority 3: Line-level QQ Music / NetEase / Kugou
        if let Some(qq) = qq_res {
            save_cached(&cache_key, &qq);
            return Some(qq);
        }
        if let Some(ne) = ne_res {
            save_cached(&cache_key, &ne);
            return Some(ne);
        }
        if let Some(kg) = kg_res {
            save_cached(&cache_key, &kg);
            return Some(kg);
        }

        // Tier 3: Second-hypothesis fallback (handles reversed "Title - Artist" on Asian tracks)
        if let Some((ht, ha)) = hyps.get(1) {
            let ne2 = if pcfg.enable_netease {
                Some(tokio::spawn(netease::search(
                    client.clone(),
                    ht.clone(),
                    ha.clone(),
                    target_dur,
                    query_tags.clone(),
                )))
            } else {
                None
            };
            let qq2 = if pcfg.enable_qqmusic {
                Some(tokio::spawn(qqmusic::search(
                    client.clone(),
                    ht.clone(),
                    ha.clone(),
                    target_dur,
                    query_tags.clone(),
                )))
            } else {
                None
            };
            let kg2 = if pcfg.enable_kugou {
                Some(tokio::spawn(kugou::search(
                    client.clone(),
                    ht.clone(),
                    ha.clone(),
                    target_dur,
                    query_tags.clone(),
                )))
            } else {
                None
            };
            let (ne2_ok, ne2_res) = match ne2 {
                Some(t) => t.await.unwrap_or((false, None)),
                None => (false, None),
            };
            let (qq2_ok, qq2_res) = match qq2 {
                Some(t) => t.await.unwrap_or((false, None)),
                None => (false, None),
            };
            let (kg2_ok, kg2_res) = match kg2 {
                Some(t) => t.await.unwrap_or((false, None)),
                None => (false, None),
            };
            if ne2_ok || qq2_ok || kg2_ok {
                any_network_ok = true;
            }
            if let Some(ne) = ne2_res {
                save_cached(&cache_key, &ne);
                return Some(ne);
            }
            if let Some(qq) = qq2_res {
                save_cached(&cache_key, &qq);
                return Some(qq);
            }
            if let Some(kg) = kg2_res {
                save_cached(&cache_key, &kg);
                return Some(kg);
            }
        }

        // Tier 4: Last-resort LRCLIB plainLyrics fallback (cached with 7-day TTL)
        if let Some((best_plain, _)) = all_lrclib_candidates
            .iter()
            .filter_map(|it| {
                lrclib::score_lrclib_item(it, &hyps, &query_tags, target_dur, false)
                    .map(|sc| (it, sc))
            })
            .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
        {
            if let Some(ref plain) = best_plain.plain_lyrics {
                if !plain.trim().is_empty() {
                    let matched = MatchedLyrics {
                        raw_lrc: plain.clone(),
                        duration: if best_plain.duration > 5.0 {
                            best_plain.duration
                        } else {
                            duration
                        },
                        provider: "lrclib_plain".to_string(),
                        is_plain: true,
                        format: LyricFormat::Plain,
                        secondary_lrc: None,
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
        choose_secondary_lrc, clean_artist_text, clean_single_text, token_similarity,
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
    }
}
