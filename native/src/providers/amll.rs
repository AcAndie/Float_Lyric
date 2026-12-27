//! AMLL TTML DB (CC0 community-reviewed word-level syllable TTML database).
//! Stores `amll_index.jsonl` + ETag on disk, refreshes asynchronously in the background
//! (never blocking lyric lookups), and stream-scans the index with ~0 MB persistent RAM!

use crate::config::app_data_dir;
use crate::lrc::LyricFormat;
use crate::logger;
use crate::lyrics::MatchedLyrics;
use crate::providers::{strip_vietnamese_diacritics, token_similarity, version_tag_penalty};
use serde_json::Value;
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

const AMLL_INDEX_URL: &str =
    "https://raw.githubusercontent.com/amll-dev/amll-ttml-db/refs/heads/main/metadata/raw-lyrics-index.jsonl";
const AMLL_RAW_BASE_URL: &str =
    "https://raw.githubusercontent.com/amll-dev/amll-ttml-db/refs/heads/main/raw-lyrics/";
const INDEX_MAX_AGE_SECS: u64 = 24 * 3600;
const REFRESH_COOLDOWN_SECS: u64 = 300;
const INDEX_FETCH_TIMEOUT_SECS: u64 = 25;

#[derive(Debug, Clone)]
pub struct AmllIndexEntry {
    pub raw_file: String,
    pub music_name: String,
    pub artists: String,
    pub album: String,
}

#[derive(Clone, Default)]
pub struct AmllProvider {
    refresh_in_flight: Arc<AtomicBool>,
    last_refresh_attempt: Arc<Mutex<Option<Instant>>>,
}

fn index_cache_path() -> PathBuf {
    app_data_dir().join("amll_index.jsonl")
}

fn etag_cache_path() -> PathBuf {
    app_data_dir().join("amll_index.etag")
}

/// RFC 3986 percent-encoder for URL path segments (replaces direct `url` crate dependency).
pub fn percent_encode_path_segment(input: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(input.len() + 12);
    for &b in input.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0F) as usize] as char);
        }
    }
    out
}

fn value_to_joined_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.trim().to_string(),
        Value::Array(arr) => arr
            .iter()
            .filter_map(|x| x.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" "),
        _ => String::new(),
    }
}

/// Parses a single JSONL line from AMLL `raw-lyrics-index.jsonl`, resilient to both
/// object-style `metadata: {"musicName": ...}` and tuple-array `metadata: [["musicName", [...]]]`.
pub fn parse_amll_index_line(line: &str) -> Option<AmllIndexEntry> {
    let val: Value = serde_json::from_str(line.trim()).ok()?;
    let raw_file = val.get("rawLyricFile")?.as_str()?.trim().to_string();
    if raw_file.is_empty() {
        return None;
    }

    let mut music_name = String::new();
    let mut artists = String::new();
    let mut album = String::new();

    if let Some(meta) = val.get("metadata") {
        match meta {
            Value::Object(map) => {
                if let Some(v) = map.get("musicName") {
                    music_name = value_to_joined_string(v);
                }
                if let Some(v) = map.get("artists") {
                    artists = value_to_joined_string(v);
                }
                if let Some(v) = map.get("album") {
                    album = value_to_joined_string(v);
                }
            }
            Value::Array(pairs) => {
                for pair in pairs {
                    let Some(arr) = pair.as_array() else {
                        continue;
                    };
                    if arr.len() < 2 {
                        continue;
                    }
                    let key = arr[0].as_str().unwrap_or("");
                    let joined = value_to_joined_string(&arr[1]);
                    if joined.is_empty() {
                        continue;
                    }
                    match key {
                        "musicName" if music_name.is_empty() => music_name = joined,
                        "artists" => {
                            if !artists.is_empty() {
                                artists.push(' ');
                            }
                            artists.push_str(&joined);
                        }
                        "album" if album.is_empty() => album = joined,
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    if music_name.is_empty() {
        return None;
    }

    Some(AmllIndexEntry {
        raw_file,
        music_name,
        artists,
        album,
    })
}

fn score_amll_entry(
    entry: &AmllIndexEntry,
    hyps: &[(String, String)],
    query_tags: &HashSet<&'static str>,
) -> Option<f64> {
    let mut best_score = 0.0f64;
    let mut best_title_sim = 0.0f64;
    let mut best_artist_sim = 0.0f64;

    for (ht, ha) in hyps.iter().take(3) {
        let t_sim = token_similarity(ht, &entry.music_name);
        if t_sim < 0.65 {
            continue;
        }
        let a_sim = if ha.is_empty() || entry.artists.is_empty() {
            0.0
        } else {
            token_similarity(ha, &entry.artists)
        };
        let sc = t_sim * 680.0 + a_sim * 380.0;
        if sc > best_score {
            best_score = sc;
            best_title_sim = t_sim;
            best_artist_sim = a_sim;
        }
    }

    let has_artist_query = hyps.iter().any(|(_, a)| !a.is_empty());
    if best_title_sim < 0.72 {
        return None;
    }
    if has_artist_query && !entry.artists.is_empty() && best_artist_sim < 0.42 {
        return None;
    }

    best_score -= version_tag_penalty(&format!("{} {}", entry.music_name, entry.album), query_tags);
    if best_score >= 620.0 {
        Some(best_score)
    } else {
        None
    }
}

/// Extracts fast lowercase anchor tokens from title hypotheses so streaming scans skip
/// >99% of non-matching JSONL lines before ever running `serde_json` or `HashSet` allocations.
fn extract_prefilter_anchors(hyps: &[(String, String)]) -> Vec<String> {
    let mut anchors: Vec<String> = Vec::new();
    for (ht, _) in hyps.iter().take(3) {
        // Keep both raw lowercase tokens (for CJK / accented exact match) and ASCII-folded anchors
        for tok in ht.split_whitespace() {
            let lower = tok
                .trim_matches(|c: char| !c.is_alphanumeric())
                .to_lowercase();
            if lower.chars().count() >= 2 && !anchors.contains(&lower) {
                anchors.push(lower);
            }
        }
        let folded = strip_vietnamese_diacritics(ht);
        for tok in folded.split_whitespace() {
            if tok.len() >= 3 && tok.is_ascii() && !anchors.contains(&tok.to_string()) {
                anchors.push(tok.to_string());
            }
        }
    }
    anchors
}

/// Zero-persistent-RAM streaming search over `amll_index.jsonl` via `BufReader`.
pub fn stream_find_best_amll_in_reader<R: BufRead>(
    reader: R,
    hyps: &[(String, String)],
    query_tags: &HashSet<&'static str>,
) -> Option<AmllIndexEntry> {
    let anchors = extract_prefilter_anchors(hyps);
    let mut best: Option<(AmllIndexEntry, f64)> = None;

    for line_res in reader.lines() {
        let Ok(line) = line_res else {
            continue;
        };
        if line.len() < 16 {
            continue;
        }
        if !anchors.is_empty() {
            let lower_line = line.to_lowercase();
            if !anchors.iter().any(|a| lower_line.contains(a.as_str())) {
                continue;
            }
        }
        let Some(entry) = parse_amll_index_line(&line) else {
            continue;
        };
        if let Some(sc) = score_amll_entry(&entry, hyps, query_tags) {
            if best.as_ref().is_none_or(|(_, bs)| sc > *bs) {
                best = Some((entry, sc));
            }
        }
    }

    best.map(|(e, _)| e)
}

fn stream_find_best_amll_on_disk(
    path: &Path,
    hyps: &[(String, String)],
    query_tags: &HashSet<&'static str>,
) -> Option<AmllIndexEntry> {
    let file = File::open(path).ok()?;
    let reader = BufReader::with_capacity(32 * 1024, file);
    stream_find_best_amll_in_reader(reader, hyps, query_tags)
}

impl AmllProvider {
    pub fn new() -> Self {
        Self::default()
    }

    /// Spawns a non-blocking background refresh of `amll_index.jsonl` with ETag (`If-None-Match`)
    /// and a dedicated 25s request timeout. Calls `make_client` ONLY when the disk index is stale/missing.
    pub fn trigger_background_refresh_if_needed<F>(&self, make_client: F)
    where
        F: FnOnce() -> reqwest::Client,
    {
        let cache_path = index_cache_path();
        let fresh_on_disk = fs::metadata(&cache_path)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|mt| SystemTime::now().duration_since(mt).ok())
            .is_some_and(|age| age < Duration::from_secs(INDEX_MAX_AGE_SECS));

        if fresh_on_disk {
            return;
        }

        if let Ok(mut guard) = self.last_refresh_attempt.lock() {
            if guard.is_some_and(|t| t.elapsed() < Duration::from_secs(REFRESH_COOLDOWN_SECS)) {
                return;
            }
            *guard = Some(Instant::now());
        }

        if self
            .refresh_in_flight
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return;
        }

        let client = make_client();
        let flag = self.refresh_in_flight.clone();
        tokio::spawn(async move {
            let _ = refresh_index_on_disk(client).await;
            flag.store(false, Ordering::SeqCst);
        });
    }

    pub async fn search(
        &self,
        client: reqwest::Client,
        hyps: Vec<(String, String)>,
        query_tags: HashSet<&'static str>,
        duration: f64,
    ) -> (bool, Option<MatchedLyrics>) {
        // Kick off background refresh if stale/missing without blocking current track!
        self.trigger_background_refresh_if_needed(|| client.clone());

        let cache_path = index_cache_path();
        if !cache_path.is_file() {
            // Index still downloading in background — don't falsely mark network ok for negative cache
            return (false, None);
        }

        let matched_entry = tokio::task::spawn_blocking(move || {
            stream_find_best_amll_on_disk(&cache_path, &hyps, &query_tags)
        })
        .await
        .ok()
        .flatten();

        let Some(entry) = matched_entry else {
            return (true, None);
        };

        let encoded = percent_encode_path_segment(&entry.raw_file);
        let url = format!("{AMLL_RAW_BASE_URL}{encoded}");
        let Ok(res) = client.get(&url).send().await else {
            return (false, None);
        };
        if !res.status().is_success() {
            return (true, None);
        }
        let Ok(ttml) = res.text().await else {
            return (true, None);
        };
        if !ttml.contains("<tt") || !ttml.contains("<p") {
            return (true, None);
        }

        (
            true,
            Some(MatchedLyrics {
                raw_lrc: ttml,
                duration: if duration > 5.0 { duration } else { 180.0 },
                provider: "amll_ttml".to_string(),
                is_plain: false,
                format: LyricFormat::Ttml,
                secondary_lrc: None,
            }),
        )
    }
}

async fn refresh_index_on_disk(client: reqwest::Client) -> bool {
    let cache_path = index_cache_path();
    let etag_path = etag_cache_path();
    let mut req = client
        .get(AMLL_INDEX_URL)
        .timeout(Duration::from_secs(INDEX_FETCH_TIMEOUT_SECS));
    if cache_path.is_file() {
        if let Ok(etag) = fs::read_to_string(&etag_path) {
            let trimmed = etag.trim();
            if !trimmed.is_empty() {
                req = req.header("If-None-Match", trimmed);
            }
        }
    }

    let Ok(mut res) = req.send().await else {
        logger::log_warn("AMLL background index refresh failed (network/timeout)");
        return false;
    };

    if res.status() == reqwest::StatusCode::NOT_MODIFIED {
        // Zero-RAM mtime touch without reading or rewriting the 1.7 MB index file
        if let Ok(f) = fs::OpenOptions::new().write(true).open(&cache_path) {
            let _ = f.set_modified(SystemTime::now());
        }
        logger::log_info("AMLL TTML index unchanged (304 Not Modified)");
        return true;
    }

    if !res.status().is_success() {
        return false;
    }

    let new_etag = res
        .headers()
        .get("etag")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);

    // Stream chunks directly to temp file so we never buffer the entire 1.7+ MB index in RAM
    let tmp = cache_path.with_extension("jsonl.tmp");
    let Ok(tmp_file) = File::create(&tmp) else {
        return false;
    };
    let mut writer = BufWriter::with_capacity(32 * 1024, tmp_file);
    let mut total_bytes: usize = 0;

    loop {
        match res.chunk().await {
            Ok(Some(chunk)) => {
                if writer.write_all(&chunk).is_err() {
                    drop(writer);
                    let _ = fs::remove_file(&tmp);
                    return false;
                }
                total_bytes += chunk.len();
            }
            Ok(None) => break,
            Err(_) => {
                drop(writer);
                let _ = fs::remove_file(&tmp);
                return false;
            }
        }
    }

    if writer.flush().is_err() || total_bytes < 256 {
        drop(writer);
        let _ = fs::remove_file(&tmp);
        return false;
    }
    drop(writer);

    if fs::rename(&tmp, &cache_path).is_err() {
        if fs::copy(&tmp, &cache_path).is_err() {
            let _ = fs::remove_file(&tmp);
            return false;
        }
        let _ = fs::remove_file(&tmp);
    }
    if let Some(et) = new_etag {
        let _ = fs::write(&etag_path, et);
    }
    logger::log_info(&format!("Updated AMLL TTML index ({total_bytes} bytes)"));
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn test_percent_encode_path_segment() {
        assert_eq!(
            percent_encode_path_segment("1712-02-bbbb.ttml"),
            "1712-02-bbbb.ttml"
        );
        assert_eq!(
            percent_encode_path_segment("a b/c#1.ttml"),
            "a%20b%2Fc%231.ttml"
        );
    }

    #[test]
    fn test_amll_streaming_index_parses_both_object_and_tuple_metadata() {
        let jsonl = concat!(
            r#"{"rawLyricFile":"1711-01-aaaa.ttml","metadata":{"musicName":"Night Dancer","artists":"imase","album":"Single"}}"#,
            "\n",
            r#"{"rawLyricFile":"1712-02-bbbb.ttml","metadata":[["musicName",["Idol"]],["artists",["YOASOBI"]],["album",["THE BOOK 3"]]]}"#,
            "\n",
            r#"{"rawLyricFile":"1713-03-cccc.ttml","metadata":[["musicName",["Idol (Remix)"]],["artists",["YOASOBI"]]]}"#
        );
        let hyps = vec![("Idol".to_string(), "YOASOBI".to_string())];
        let matched =
            stream_find_best_amll_in_reader(Cursor::new(jsonl.as_bytes()), &hyps, &HashSet::new());
        assert_eq!(
            matched.as_ref().map(|m| m.raw_file.as_str()),
            Some("1712-02-bbbb.ttml")
        );
    }
}
