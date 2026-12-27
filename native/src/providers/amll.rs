//! AMLL TTML DB (CC0 community-reviewed word-level syllable TTML database).
//! Caches `metadata/raw-lyrics-index.jsonl` locally for 24 hours so matching runs in <3ms in RAM.

use crate::config::app_data_dir;
use crate::lrc::LyricFormat;
use crate::logger;
use crate::lyrics::MatchedLyrics;
use crate::providers::{detect_version_tags, token_similarity};
use serde_json::Value;
use std::collections::HashSet;
use std::fs;
use std::sync::Arc;
use std::time::{Duration, SystemTime};
use tokio::sync::RwLock;

const AMLL_INDEX_URL: &str =
    "https://raw.githubusercontent.com/amll-dev/amll-ttml-db/refs/heads/main/metadata/raw-lyrics-index.jsonl";
const AMLL_RAW_BASE_URL: &str =
    "https://raw.githubusercontent.com/amll-dev/amll-ttml-db/refs/heads/main/raw-lyrics/";
const INDEX_MAX_AGE_SECS: u64 = 24 * 3600;

#[derive(Debug, Clone)]
pub struct AmllIndexEntry {
    pub raw_file: String,
    pub music_name: String,
    pub artists: String,
    pub album: String,
}

#[derive(Clone, Default)]
pub struct AmllProvider {
    index: Arc<RwLock<Option<Vec<AmllIndexEntry>>>>,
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

pub fn parse_amll_index(raw: &str) -> Vec<AmllIndexEntry> {
    raw.lines().filter_map(parse_amll_index_line).collect()
}

pub fn find_best_amll_entry<'a>(
    entries: &'a [AmllIndexEntry],
    hyps: &[(String, String)],
    query_tags: &HashSet<&'static str>,
) -> Option<&'a AmllIndexEntry> {
    let mut best: Option<(&AmllIndexEntry, f64)> = None;

    for entry in entries {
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

        // Strict precision bar: require strong title match + artist agreement when artist is known
        let has_artist_query = hyps.iter().any(|(_, a)| !a.is_empty());
        if best_title_sim < 0.72 {
            continue;
        }
        if has_artist_query && !entry.artists.is_empty() && best_artist_sim < 0.42 {
            continue;
        }

        let cand_tags = detect_version_tags(&format!("{} {}", entry.music_name, entry.album));
        for tag in cand_tags {
            if !query_tags.contains(tag) {
                best_score -= 550.0;
            }
        }

        if best_score >= 620.0 && best.is_none_or(|(_, bs)| best_score > bs) {
            best = Some((entry, best_score));
        }
    }

    best.map(|(e, _)| e)
}

impl AmllProvider {
    pub fn new() -> Self {
        Self::default()
    }

    async fn ensure_index_loaded(&self, client: &reqwest::Client) -> bool {
        if self.index.read().await.is_some() {
            return true;
        }

        let cache_path = app_data_dir().join("amll_index.jsonl");
        let fresh_on_disk = fs::metadata(&cache_path)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|mt| SystemTime::now().duration_since(mt).ok())
            .is_some_and(|age| age < Duration::from_secs(INDEX_MAX_AGE_SECS));

        let raw_text = if fresh_on_disk {
            fs::read_to_string(&cache_path).ok()
        } else {
            match client.get(AMLL_INDEX_URL).send().await {
                Ok(res) if res.status().is_success() => match res.text().await {
                    Ok(txt) if txt.len() > 256 => {
                        let _ = fs::write(&cache_path, &txt);
                        logger::log_info(&format!(
                            "Updated AMLL TTML index ({} bytes)",
                            txt.len()
                        ));
                        Some(txt)
                    }
                    _ => fs::read_to_string(&cache_path).ok(),
                },
                _ => fs::read_to_string(&cache_path).ok(),
            }
        };

        let Some(txt) = raw_text else {
            return false;
        };
        let parsed = parse_amll_index(&txt);
        if parsed.is_empty() {
            return false;
        }
        let mut guard = self.index.write().await;
        *guard = Some(parsed);
        true
    }

    pub async fn search(
        &self,
        client: reqwest::Client,
        hyps: Vec<(String, String)>,
        query_tags: HashSet<&'static str>,
        duration: f64,
    ) -> (bool, Option<MatchedLyrics>) {
        if !self.ensure_index_loaded(&client).await {
            return (false, None);
        }

        let raw_file = {
            let guard = self.index.read().await;
            let Some(ref entries) = *guard else {
                return (true, None);
            };
            find_best_amll_entry(entries, &hyps, &query_tags).map(|e| e.raw_file.clone())
        };

        let Some(file_name) = raw_file else {
            return (true, None);
        };

        let encoded = url::form_urlencoded::byte_serialize(file_name.as_bytes()).collect::<String>();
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_amll_index_parses_both_object_and_tuple_metadata() {
        let jsonl = concat!(
            r#"{"rawLyricFile":"1711-01-aaaa.ttml","metadata":{"musicName":"Night Dancer","artists":"imase","album":"Single"}}"#,
            "\n",
            r#"{"rawLyricFile":"1712-02-bbbb.ttml","metadata":[["musicName",["Idol"]],["artists",["YOASOBI"]],["album",["THE BOOK 3"]]]}"#
        );
        let entries = parse_amll_index(jsonl);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].music_name, "Night Dancer");
        assert_eq!(entries[0].artists, "imase");
        assert_eq!(entries[1].music_name, "Idol");
        assert_eq!(entries[1].artists, "YOASOBI");

        let hyps = vec![("Idol".to_string(), "YOASOBI".to_string())];
        let matched = find_best_amll_entry(&entries, &hyps, &HashSet::new());
        assert_eq!(matched.map(|m| m.raw_file.as_str()), Some("1712-02-bbbb.ttml"));
    }
}
