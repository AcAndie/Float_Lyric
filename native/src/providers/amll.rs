//! AMLL TTML DB (CC0 community-reviewed word-level syllable TTML database).
//! Stores `amll_index.jsonl` + ETag on disk, refreshes asynchronously in the background
//! (never blocking lyric lookups), and stream-scans the index with ~0 MB persistent RAM!

use crate::config::app_data_dir;
use crate::lrc::{parse_ttml_time, LyricFormat};
use crate::logger;
use crate::lyrics::MatchedLyrics;
use crate::providers::metadata::{score_lyric_candidate, ScriptLang};
use crate::providers::{
    artist_similarity, is_definitive_http_miss, is_version_mismatch, strip_vietnamese_diacritics,
    token_similarity, version_tag_penalty,
};
use serde_json::Value;
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant, SystemTime};

/// Process-wide reader-writer lock guarding `amll_index.jsonl` on Windows so background refreshes
/// never tear/corrupt concurrent `stream_find_top_amll_on_disk` readers via `fs::copy`.
fn amll_index_rwlock() -> &'static RwLock<()> {
    static LOCK: OnceLock<RwLock<()>> = OnceLock::new();
    LOCK.get_or_init(|| RwLock::new(()))
}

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
) -> Option<(f64, f64, f64)> {
    let mut best_score = 0.0f64;
    let mut best_title_sim = 0.0f64;
    let mut best_artist_sim = 0.0f64;

    for (ht, ha) in hyps.iter().take(5) {
        let t_sim = token_similarity(ht, &entry.music_name);
        if t_sim < 0.65 {
            continue;
        }
        let a_sim = if ha.is_empty() || entry.artists.is_empty() {
            0.0
        } else {
            artist_similarity(ha, &entry.artists)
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
    let floor = if query_tags.is_empty() {
        620.0
    } else if best_title_sim >= 0.78 {
        420.0
    } else {
        560.0
    };
    if best_score >= floor {
        Some((best_score, best_title_sim, best_artist_sim))
    } else {
        None
    }
}

/// Extracts fast lowercase raw anchors (for CJK & accented exact matches) AND ASCII-folded anchors
/// (for unaccented Vietnamese/European queries like `"Lac Troi"` matching `"Lạc Trôi"` in the index).
fn extract_prefilter_anchors(hyps: &[(String, String)]) -> (Vec<String>, Vec<String>) {
    let mut raw_anchors: Vec<String> = Vec::new();
    let mut folded_anchors: Vec<String> = Vec::new();
    for (ht, _) in hyps.iter().take(5) {
        for tok in ht.split_whitespace() {
            let lower = tok
                .trim_matches(|c: char| !c.is_alphanumeric())
                .to_lowercase();
            if lower.chars().count() >= 2 && !raw_anchors.contains(&lower) {
                raw_anchors.push(lower);
            }
        }
        let folded = strip_vietnamese_diacritics(ht);
        let mut short_folded: Vec<String> = Vec::new();
        for tok in folded.split_whitespace() {
            if tok.len() >= 3 && tok.is_ascii() && !folded_anchors.contains(&tok.to_string()) {
                folded_anchors.push(tok.to_string());
            } else if tok.len() == 2 && tok.is_ascii() && !short_folded.contains(&tok.to_string()) {
                short_folded.push(tok.to_string());
            }
        }
        // Handle short 2-char Vietnamese titles like "Di Ve", "Mo Ho", "Lo Do", "Co Le"
        if folded_anchors.is_empty() {
            folded_anchors.extend(short_folded);
        }
    }
    (raw_anchors, folded_anchors)
}

#[inline]
fn has_accented_latin(s: &str) -> bool {
    s.chars().any(|c| {
        let u = c as u32;
        (0x00C0..=0x024F).contains(&u) || (0x1E00..=0x1EFF).contains(&u)
    })
}

/// Zero-persistent-RAM streaming search over `amll_index.jsonl` via `BufReader`.
#[cfg(test)]
pub fn stream_find_best_amll_in_reader<R: BufRead>(
    reader: R,
    hyps: &[(String, String)],
    query_tags: &HashSet<&'static str>,
) -> Option<AmllIndexEntry> {
    stream_find_top_amll_scored(reader, hyps, query_tags, 1)
        .into_iter()
        .next()
        .map(|(e, _, _)| e)
}

fn stream_find_top_amll_scored<R: BufRead>(
    reader: R,
    hyps: &[(String, String)],
    query_tags: &HashSet<&'static str>,
    limit: usize,
) -> Vec<(AmllIndexEntry, f64, f64)> {
    let (raw_anchors, folded_anchors) = extract_prefilter_anchors(hyps);
    let mut top: Vec<(AmllIndexEntry, f64, f64, f64)> = Vec::with_capacity(limit + 1);

    for line_res in reader.lines() {
        let Ok(line) = line_res else {
            continue;
        };
        if line.len() < 16 {
            continue;
        }
        if !raw_anchors.is_empty() || !folded_anchors.is_empty() {
            let lower_line = line.to_lowercase();
            let raw_hit = raw_anchors.iter().any(|a| lower_line.contains(a.as_str()));
            if !raw_hit {
                // Only fold diacritics on lines containing Latin/Vietnamese extended chars
                // (skips 95%+ of pure ASCII & CJK lines cleanly while catching "Lac Troi" -> "Lạc Trôi")
                let folded_hit = !folded_anchors.is_empty()
                    && has_accented_latin(&line)
                    && {
                        let folded_line = strip_vietnamese_diacritics(&line);
                        folded_anchors
                            .iter()
                            .any(|a| folded_line.contains(a.as_str()))
                    };
                if !folded_hit {
                    continue;
                }
            }
        }
        let Some(entry) = parse_amll_index_line(&line) else {
            continue;
        };
        if let Some((sc, t_sim, a_sim)) = score_amll_entry(&entry, hyps, query_tags) {
            if !top.iter().any(|(e, _, _, _)| e.raw_file == entry.raw_file) {
                top.push((entry, sc, t_sim, a_sim));
                top.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
                top.truncate(limit);
            }
        }
    }

    top.into_iter().map(|(e, _, ts, asim)| (e, ts, asim)).collect()
}

/// Estimates the lyric span/duration from the last `<p>` element in a TTML XML document.
pub fn estimate_ttml_duration(ttml_xml: &str) -> Option<f64> {
    let cleaned = ttml_xml.trim_start_matches('\u{feff}').trim();
    let doc = roxmltree::Document::parse(cleaned).ok()?;
    let mut max_end = 0.0f64;
    for node in doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "p")
    {
        if let Some(end_s) = node.attribute("end").and_then(parse_ttml_time) {
            if end_s.is_finite() && (0.0..=86_400.0).contains(&end_s) {
                max_end = max_end.max(end_s);
            }
        } else if let Some(beg_s) = node.attribute("begin").and_then(parse_ttml_time) {
            if beg_s.is_finite() && (0.0..=86_400.0).contains(&beg_s) {
                max_end = max_end.max(beg_s + 3.5);
            }
        }
    }
    if max_end.is_finite() && max_end > 5.0 {
        Some(max_end)
    } else {
        None
    }
}

fn stream_find_top_amll_on_disk(
    path: &Path,
    hyps: &[(String, String)],
    query_tags: &HashSet<&'static str>,
    limit: usize,
) -> Vec<(AmllIndexEntry, f64, f64)> {
    let _read_guard = amll_index_rwlock().read().ok();
    let Ok(file) = File::open(path) else {
        return Vec::new();
    };
    let reader = BufReader::with_capacity(32 * 1024, file);
    stream_find_top_amll_scored(reader, hyps, query_tags, limit)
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

    #[allow(clippy::too_many_arguments)]
    pub async fn search(
        &self,
        client: reqwest::Client,
        hyps: Vec<(String, String)>,
        query_tags: HashSet<&'static str>,
        duration: f64,
        artist_trusted: bool,
        expected_lang: ScriptLang,
        expected_iso_lang: String,
    ) -> (bool, Option<MatchedLyrics>) {
        // Kick off background refresh if stale/missing without blocking current track!
        self.trigger_background_refresh_if_needed(|| client.clone());

        let cache_path = index_cache_path();
        let has_index = tokio::task::spawn_blocking({
            let p = cache_path.clone();
            move || p.is_file()
        })
        .await
        .unwrap_or(false);
        if !has_index {
            // Index still downloading in background — don't falsely mark network ok for negative cache
            return (false, None);
        }

        let query_tags_for_scan = query_tags.clone();
        let top_entries = tokio::task::spawn_blocking(move || {
            stream_find_top_amll_on_disk(&cache_path, &hyps, &query_tags_for_scan, 3)
        })
        .await
        .unwrap_or_default();

        if top_entries.is_empty() {
            return (true, None);
        }

        let target_dur = if duration > 5.0 { Some(duration) } else { None };
        let mut any_http_ok = false;
        let mut best_match: Option<MatchedLyrics> = None;

        for (entry, t_sim, a_sim) in top_entries {
            let encoded = percent_encode_path_segment(&entry.raw_file);
            let url = format!("{AMLL_RAW_BASE_URL}{encoded}");
            let Ok(res) = client.get(&url).send().await else {
                continue;
            };
            if !res.status().is_success() {
                if is_definitive_http_miss(res.status()) {
                    any_http_ok = true;
                }
                continue;
            }
            let Ok(ttml) =
                crate::providers::resolver::read_response_text_bounded(res, 2 * 1024 * 1024).await
            else {
                continue;
            };
            any_http_ok = true;
            if !ttml.contains("<tt") || !ttml.contains("<p") {
                continue;
            }

            let ttml_dur = estimate_ttml_duration(&ttml);
            let cand_label = format!("{} {}", entry.music_name, entry.album);
            let version_mismatch = is_version_mismatch(&cand_label, &query_tags);
            let a_sim_opt = if entry.artists.is_empty() {
                None
            } else {
                Some(a_sim)
            };
            let Some(final_score) = score_lyric_candidate(
                t_sim,
                a_sim_opt,
                artist_trusted,
                ttml_dur,
                target_dur,
                &cand_label,
                &ttml,
                &query_tags,
                expected_lang,
                &expected_iso_lang,
            ) else {
                continue;
            };

            let candidate = MatchedLyrics {
                raw_lrc: ttml,
                duration: ttml_dur.unwrap_or(if duration > 5.0 { duration } else { 180.0 }),
                provider: "amll_ttml".to_string(),
                is_plain: false,
                format: LyricFormat::Ttml,
                secondary_lrc: None,
                is_reference_fallback: version_mismatch,
                matched_duration: ttml_dur,
                matched_title: entry.music_name,
                matched_artist: entry.artists,
                match_score: final_score,
                title_sim: t_sim,
                artist_sim: a_sim,
                ..Default::default()
            };
            let is_better = best_match
                .as_ref()
                .is_none_or(|cur| candidate.match_score > cur.match_score);
            if is_better {
                let good_dur_match = target_dur.is_none_or(|td| {
                    ttml_dur.is_none_or(|d| (d - td).abs() <= 10.0)
                });
                let strong_hit = candidate.match_score >= 920.0 && good_dur_match;
                best_match = Some(candidate);
                if strong_hit {
                    break;
                }
            }
        }

        (any_http_ok, best_match)
    }
}

async fn refresh_index_on_disk(client: reqwest::Client) -> bool {
    let cache_path = index_cache_path();
    let etag_path = etag_cache_path();
    let existing_etag = tokio::task::spawn_blocking({
        let cp = cache_path.clone();
        let ep = etag_path.clone();
        move || {
            if cp.is_file() {
                fs::read_to_string(&ep)
                    .ok()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
            } else {
                None
            }
        }
    })
    .await
    .ok()
    .flatten();

    let mut req = client
        .get(AMLL_INDEX_URL)
        .timeout(Duration::from_secs(INDEX_FETCH_TIMEOUT_SECS));
    if let Some(etag) = existing_etag {
        req = req.header("If-None-Match", etag);
    }

    let Ok(mut res) = req.send().await else {
        logger::log_warn("AMLL background index refresh failed (network/timeout)");
        return false;
    };

    if res.status() == reqwest::StatusCode::NOT_MODIFIED {
        // Zero-RAM mtime touch off the Tokio worker thread
        let cp = cache_path.clone();
        let _ = tokio::task::spawn_blocking(move || {
            let _wg = amll_index_rwlock().write().ok();
            if let Ok(f) = fs::OpenOptions::new().write(true).open(&cp) {
                let _ = f.set_modified(SystemTime::now());
            }
        })
        .await;
        logger::log_info("AMLL TTML index unchanged (304 Not Modified)");
        return true;
    }

    if !res.status().is_success() {
        return false;
    }

    const MAX_AMLL_INDEX_BYTES: usize = 16 * 1024 * 1024;
    if res
        .content_length()
        .is_some_and(|len| len > MAX_AMLL_INDEX_BYTES as u64)
    {
        logger::log_warn("AMLL TTML index exceeds 16 MB safety cap; aborting download");
        return false;
    }

    let new_etag = res
        .headers()
        .get("etag")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);

    // Stream HTTP chunks over a bounded channel to a `spawn_blocking` writer so:
    // 1. We never block the Tokio runtime with disk writes or renames
    // 2. Peak RAM stays tiny (~128 KB) instead of buffering the entire 1.7+ MB index
    // 3. Final swap holds `amll_index_rwlock().write()` so concurrent readers never observe torn writes!
    let tmp = cache_path.with_extension("jsonl.tmp");
    let (chunk_tx, mut chunk_rx) = tokio::sync::mpsc::channel::<Vec<u8>>(4);
    let tmp_for_writer = tmp.clone();
    let writer_handle = tokio::task::spawn_blocking(move || -> Result<usize, ()> {
        let tmp_file = File::create(&tmp_for_writer).map_err(|_| ())?;
        let mut writer = BufWriter::with_capacity(32 * 1024, tmp_file);
        let mut written: usize = 0;
        while let Some(bytes) = chunk_rx.blocking_recv() {
            if written.saturating_add(bytes.len()) > MAX_AMLL_INDEX_BYTES {
                drop(writer);
                let _ = fs::remove_file(&tmp_for_writer);
                return Err(());
            }
            if writer.write_all(&bytes).is_err() {
                drop(writer);
                let _ = fs::remove_file(&tmp_for_writer);
                return Err(());
            }
            written += bytes.len();
        }
        if writer.flush().is_err() || written < 256 {
            drop(writer);
            let _ = fs::remove_file(&tmp_for_writer);
            return Err(());
        }
        Ok(written)
    });

    let mut total_bytes: usize = 0;
    let mut stream_ok = true;
    loop {
        match res.chunk().await {
            Ok(Some(chunk)) => {
                if total_bytes.saturating_add(chunk.len()) > MAX_AMLL_INDEX_BYTES {
                    logger::log_warn("AMLL TTML index stream exceeded 16 MB safety cap; aborting");
                    stream_ok = false;
                    break;
                }
                total_bytes += chunk.len();
                if chunk_tx.send(chunk.to_vec()).await.is_err() {
                    stream_ok = false;
                    break;
                }
            }
            Ok(None) => break,
            Err(_) => {
                stream_ok = false;
                break;
            }
        }
    }
    drop(chunk_tx);

    let write_ok = matches!(writer_handle.await, Ok(Ok(_)));
    if !stream_ok || !write_ok {
        let tmp_cleanup = tmp.clone();
        let _ = tokio::task::spawn_blocking(move || {
            let _ = fs::remove_file(&tmp_cleanup);
        })
        .await;
        return false;
    }

    let swapped = tokio::task::spawn_blocking(move || {
        let _write_guard = amll_index_rwlock().write().ok();
        if fs::rename(&tmp, &cache_path).is_err() {
            let _ = fs::remove_file(&cache_path);
            if fs::rename(&tmp, &cache_path).is_err() {
                if fs::copy(&tmp, &cache_path).is_err() {
                    let _ = fs::remove_file(&tmp);
                    return false;
                }
                let _ = fs::remove_file(&tmp);
            }
        }
        if let Some(et) = new_etag {
            let _ = fs::write(&etag_path, et);
        }
        true
    })
    .await
    .unwrap_or(false);

    if swapped {
        logger::log_info(&format!("Updated AMLL TTML index ({total_bytes} bytes)"));
    }
    swapped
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

    #[test]
    fn test_amll_unaccented_vietnamese_prefilter_and_duration() {
        let jsonl = concat!(
            r#"{"rawLyricFile":"vn-01.ttml","metadata":{"musicName":"Lạc Trôi","artists":"Sơn Tùng M-TP","album":"Single"}}"#,
            "\n",
            r#"{"rawLyricFile":"jp-02.ttml","metadata":{"musicName":"夜に駆ける","artists":"YOASOBI"}}"#
        );
        // Unaccented YouTube query "Lac Troi" MUST match accented "Lạc Trôi" in JSONL!
        let hyps = vec![("Lac Troi".to_string(), "Son Tung M-TP".to_string())];
        let matched =
            stream_find_best_amll_in_reader(Cursor::new(jsonl.as_bytes()), &hyps, &HashSet::new());
        assert_eq!(
            matched.as_ref().map(|m| m.raw_file.as_str()),
            Some("vn-01.ttml")
        );

        // Short 2-char Vietnamese unaccented title "Mo Ho" MUST match "Mơ Hồ"!
        let jsonl_short = r#"{"rawLyricFile":"vn-short.ttml","metadata":{"musicName":"Mơ Hồ","artists":"Bùi Anh Tuấn"}}"#;
        let hyps_short = vec![("Mo Ho".to_string(), "Bui Anh Tuan".to_string())];
        let matched_short = stream_find_best_amll_in_reader(
            Cursor::new(jsonl_short.as_bytes()),
            &hyps_short,
            &HashSet::new(),
        );
        assert_eq!(
            matched_short.as_ref().map(|m| m.raw_file.as_str()),
            Some("vn-short.ttml")
        );

        let ttml = r#"<tt xmlns="http://www.w3.org/ns/ttml"><body><div><p begin="00:10.000" end="00:15.000">One</p><p begin="03:18.500" end="03:24.250">Last</p></div></body></tt>"#;
        let dur = estimate_ttml_duration(ttml).expect("ttml duration");
        assert!((dur - 204.25).abs() < 0.05);
    }
}
