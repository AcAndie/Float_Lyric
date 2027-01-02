//! Versioned DSP word-cache schema, merge and disk persistence.

use super::*;

pub const DSP_WORD_CACHE_VERSION: u8 = 3;
pub const DSP_WORD_CACHE_TTL_SECS: i64 = 90 * 24 * 3600;
pub const DSP_WORD_CACHE_MAX_ATTEMPTS: u8 = 3;
pub const DSP_WORD_CACHE_COMPLETE_PCT: usize = 80;
pub const DSP_WORD_CACHE_MIN_LINES: usize = 6;
pub const DSP_WORD_CACHE_SHORT_PCT: usize = 35;
pub const DSP_WORD_CACHE_MIN_AUDIBLE_SEC: f64 = 20.0;
pub const DSP_WORD_CACHE_UPGRADE_MARGIN: f32 = 0.08;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CachedLineWords {
    pub confidence: f32,
    pub words: Vec<(u32, u32)>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DspWordCacheEntry {
    pub version: u8,
    pub cached_at_unix: i64,
    pub complete: bool,
    pub attempts: u8,
    pub eligible_lines: usize,
    pub lines: HashMap<usize, CachedLineWords>,
    #[serde(default, skip_serializing)]
    pub chorus_templates: HashMap<String, CachedLineWords>,
}

/// Computes a cache key scoped identically to `AppConfig::get_track_time_map_for`,
/// including provider and raw LRC hash so candidate switches invalidate automatically.
pub fn dsp_word_cache_key(
    video_id: &str,
    track_sig: &str,
    duration: f64,
    provider: &str,
    raw_lrc: &str,
) -> String {
    let vid = video_id.trim();
    let scope = if !vid.is_empty() && !vid.starts_with("ytm:") {
        format!("vid:{vid}")
    } else {
        crate::providers::track_offset_key(track_sig, duration)
    };
    let lrc_hash = crate::config::fnv1a_hex(raw_lrc);
    // A+ changes learned timings; old v3 entries remain on disk but must not
    // bypass the new confidence gate or mix with freshly learned lines.
    crate::config::fnv1a_hex(&format!("pacing-a1|{scope}|{provider}|{lrc_hash}"))
}

impl DspWordCacheEntry {
    /// Merges newly learned line word timings into this cache entry and returns whether it should be persisted.
    pub fn merge_session(
        &mut self,
        newly_learned: &[(usize, Option<String>, CachedLineWords)],
        audible_sec: f64,
        eligible_lines: usize,
    ) -> bool {
        if self.complete || eligible_lines == 0 {
            return false;
        }

        let had_existing = !self.lines.is_empty() || self.attempts > 0 || self.cached_at_unix > 0;
        let mut lines_updated = false;

        for (line_idx, _chorus_key, candidate) in newly_learned {
            if !candidate.confidence.is_finite() || candidate.words.is_empty() {
                continue;
            }
            let should_replace_line = match self.lines.get(line_idx) {
                None => true,
                Some(existing) => {
                    candidate.confidence - existing.confidence
                        >= DSP_WORD_CACHE_UPGRADE_MARGIN - 1e-5
                }
            };
            if should_replace_line {
                self.lines.insert(*line_idx, candidate.clone());
                lines_updated = true;
            }
        }

        let safe_audible = if audible_sec.is_finite() {
            audible_sec.max(0.0)
        } else {
            0.0
        };
        let attempts_incremented = safe_audible >= DSP_WORD_CACHE_MIN_AUDIBLE_SEC;
        if attempts_incremented {
            self.attempts = self.attempts.saturating_add(1);
        }

        let covered_complete = self.lines.len().saturating_mul(100)
            >= eligible_lines.saturating_mul(DSP_WORD_CACHE_COMPLETE_PCT);
        if covered_complete || self.attempts >= DSP_WORD_CACHE_MAX_ATTEMPTS {
            self.complete = true;
        }

        let meets_min_lines = self.lines.len() >= DSP_WORD_CACHE_MIN_LINES;
        let meets_short_pct = self.lines.len().saturating_mul(100)
            >= eligible_lines.saturating_mul(DSP_WORD_CACHE_SHORT_PCT);
        let should_persist = meets_min_lines
            || meets_short_pct
            || (had_existing && lines_updated)
            || attempts_incremented;

        if should_persist {
            self.version = DSP_WORD_CACHE_VERSION;
            self.eligible_lines = eligible_lines;
            self.cached_at_unix = crate::config::now_unix_secs();
        }
        should_persist
    }
}

fn is_valid_dsp_cache_key(key: &str) -> bool {
    !key.is_empty()
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn dsp_word_cache_path(dir: &Path, key: &str) -> PathBuf {
    dir.join(format!("{key}.json"))
}

pub fn load_dsp_word_cache_in(dir: &Path, key: &str) -> Option<DspWordCacheEntry> {
    if !is_valid_dsp_cache_key(key) {
        return None;
    }
    let raw = std::fs::read_to_string(dsp_word_cache_path(dir, key)).ok()?;
    let entry: DspWordCacheEntry = serde_json::from_str(&raw).ok()?;
    if entry.version != DSP_WORD_CACHE_VERSION || !entry.chorus_templates.is_empty() {
        return None;
    }
    let now = crate::config::now_unix_secs();
    if entry.cached_at_unix <= 0
        || now.saturating_sub(entry.cached_at_unix) > DSP_WORD_CACHE_TTL_SECS
    {
        return None;
    }
    Some(entry)
}

pub fn save_dsp_word_cache_in(dir: &Path, key: &str, entry: &DspWordCacheEntry) {
    if !is_valid_dsp_cache_key(key) {
        return;
    }
    let _ = std::fs::create_dir_all(dir);
    if let Ok(json) = serde_json::to_vec(entry) {
        crate::config::write_file_atomic(&dsp_word_cache_path(dir, key), &json);
    }
}

pub fn delete_dsp_word_cache_in(dir: &Path, key: &str) {
    if !is_valid_dsp_cache_key(key) {
        return;
    }
    let _ = std::fs::remove_file(dsp_word_cache_path(dir, key));
}
