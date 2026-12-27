//! QQ Music provider (`musicu.fcg` desktop search + `fcg_query_lyric_new.fcg` synced LRC & translation).
//! Zero authentication required, strong coverage for Vietnamese, Chinese, Japanese, Korean & Pop tracks.

use crate::lrc::{has_lrc_timestamps, LyricFormat};
use crate::logger;
use crate::lyrics::MatchedLyrics;
use crate::providers::{
    choose_secondary_lrc, is_version_mismatch, token_similarity, version_tag_penalty,
    BROWSER_USER_AGENT,
};
use base64::Engine;
use serde::Deserialize;
use std::collections::HashSet;

#[derive(Debug, Deserialize)]
struct QqMusicuResp {
    req_0: Option<QqReq0>,
}
#[derive(Debug, Deserialize)]
struct QqReq0 {
    data: Option<QqReq0Data>,
}
#[derive(Debug, Deserialize)]
struct QqReq0Data {
    body: Option<QqSearchBody>,
}
#[derive(Debug, Deserialize)]
struct QqSearchBody {
    song: Option<QqSongWrap>,
}
#[derive(Debug, Deserialize)]
struct QqSongWrap {
    #[serde(default)]
    list: Vec<QqSong>,
}
#[derive(Debug, Clone, Deserialize)]
struct QqSong {
    #[serde(default)]
    mid: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    interval: f64, // seconds
    #[serde(default)]
    singer: Vec<QqSinger>,
    #[serde(default)]
    album: Option<QqAlbum>,
}
#[derive(Debug, Clone, Deserialize)]
struct QqSinger {
    #[serde(default)]
    name: String,
}
#[derive(Debug, Clone, Deserialize)]
struct QqAlbum {
    #[serde(default)]
    name: String,
}

#[derive(Debug, Deserialize)]
struct QqLyricResp {
    lyric: Option<String>,
    trans: Option<String>,
}

fn decode_basic_html_entities(s: &str) -> String {
    s.replace("&apos;", "'")
        .replace("&#39;", "'")
        .replace("&quot;", "\"")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
}

fn decode_b64_lrc(b64: &str) -> Option<String> {
    let trimmed = b64.trim();
    if trimmed.is_empty() {
        return None;
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(trimmed)
        .ok()?;
    let text = String::from_utf8(bytes).ok()?;
    let cleaned = decode_basic_html_entities(text.trim_start_matches('\u{feff}'));
    if cleaned.trim().is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

fn pick_best_qq_song(
    songs: Vec<QqSong>,
    title: &str,
    artist: &str,
    target_dur: Option<f64>,
    query_tags: &HashSet<&'static str>,
) -> Option<QqSong> {
    songs
        .into_iter()
        .filter(|s| {
            let name = if !s.name.is_empty() {
                &s.name
            } else {
                &s.title
            };
            !s.mid.is_empty() && token_similarity(title, name) >= 0.42
        })
        .max_by(|a, b| {
            let score = |s: &QqSong| -> f64 {
                let name = if !s.name.is_empty() {
                    &s.name
                } else {
                    &s.title
                };
                let singers = s
                    .singer
                    .iter()
                    .map(|x| x.name.as_str())
                    .collect::<Vec<_>>()
                    .join(" ");
                let album_name = s.album.as_ref().map(|al| al.name.as_str()).unwrap_or("");
                let mut sc = token_similarity(title, name) * 620.0;
                if !artist.is_empty() {
                    sc += token_similarity(artist, &singers) * 330.0;
                }
                if let Some(td) = target_dur {
                    if s.interval > 5.0 {
                        let delta = (s.interval - td).abs();
                        if delta <= 2.5 {
                            sc += 240.0;
                        }
                        sc -= (delta * 10.0).min(240.0);
                    }
                }
                sc -= version_tag_penalty(&format!("{name} {album_name}"), query_tags);
                sc
            };
            score(a)
                .partial_cmp(&score(b))
                .unwrap_or(std::cmp::Ordering::Equal)
        })
}

pub async fn search(
    client: reqwest::Client,
    title: String,
    artist: String,
    target_dur: Option<f64>,
    query_tags: HashSet<&'static str>,
) -> (bool, Option<MatchedLyrics>) {
    let query = if artist.is_empty() {
        title.clone()
    } else {
        format!("{title} {artist}")
    };

    let body = serde_json::json!({
        "comm": { "ct": 24, "cv": 0 },
        "req_0": {
            "module": "music.search.SearchCgiService",
            "method": "DoSearchForQQMusicDesktop",
            "param": {
                "query": query,
                "num_per_page": 8,
                "page_num": 1,
                "search_type": 0
            }
        }
    });

    let search_res = match client
        .post("https://u.y.qq.com/cgi-bin/musicu.fcg")
        .header("Referer", "https://y.qq.com/")
        .header("Origin", "https://y.qq.com")
        .header("User-Agent", BROWSER_USER_AGENT)
        .json(&body)
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            logger::log_warn(&format!("QQ Music search failed: {e}"));
            return (false, None);
        }
    };

    if !search_res.status().is_success() {
        return (true, None);
    }

    let Ok(parsed) = search_res.json::<QqMusicuResp>().await else {
        return (true, None);
    };
    let songs = parsed
        .req_0
        .and_then(|r| r.data)
        .and_then(|d| d.body)
        .and_then(|b| b.song)
        .map(|s| s.list)
        .unwrap_or_default();

    let Some(best) = pick_best_qq_song(songs, &title, &artist, target_dur, &query_tags) else {
        return (true, None);
    };

    let lrc_res = match client
        .get("https://c.y.qq.com/lyric/fcgi-bin/fcg_query_lyric_new.fcg")
        .query(&[
            ("songmid", best.mid.as_str()),
            ("format", "json"),
            ("nobase64", "0"),
        ])
        .header("Referer", "https://y.qq.com/")
        .header("User-Agent", BROWSER_USER_AGENT)
        .send()
        .await
    {
        Ok(r) => r,
        Err(_) => return (true, None),
    };

    if !lrc_res.status().is_success() {
        return (true, None);
    }
    let Ok(lrc_json) = lrc_res.json::<QqLyricResp>().await else {
        return (true, None);
    };

    let Some(raw_lrc) = lrc_json.lyric.as_deref().and_then(decode_b64_lrc) else {
        return (true, None);
    };
    if !has_lrc_timestamps(&raw_lrc) {
        return (true, None);
    }

    let trans_opt = lrc_json
        .trans
        .as_deref()
        .and_then(decode_b64_lrc)
        .filter(|s| has_lrc_timestamps(s));
    let secondary_lrc = choose_secondary_lrc(&raw_lrc, trans_opt, None);
    let matched_dur = if best.interval > 5.0 {
        Some(best.interval)
    } else {
        None
    };
    let song_dur = matched_dur.unwrap_or_else(|| target_dur.unwrap_or(180.0));
    let best_name = if !best.name.is_empty() {
        best.name.as_str()
    } else {
        best.title.as_str()
    };
    let album_name = best.album.as_ref().map(|al| al.name.as_str()).unwrap_or("");
    let version_mismatch = is_version_mismatch(&format!("{best_name} {album_name}"), &query_tags);

    (
        true,
        Some(MatchedLyrics {
            raw_lrc,
            duration: song_dur,
            provider: "qqmusic".to_string(),
            is_plain: false,
            format: LyricFormat::Lrc,
            secondary_lrc,
            is_reference_fallback: version_mismatch,
            matched_duration: matched_dur,
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_qq_candidate_scoring_rejects_unrequested_remix() {
        let songs = vec![
            QqSong {
                mid: "remix_mid".into(),
                name: "Nơi Này Có Anh (Remix)".into(),
                title: String::new(),
                interval: 260.0,
                singer: vec![QqSinger {
                    name: "Sơn Tùng M-TP".into(),
                }],
                album: None,
            },
            QqSong {
                mid: "orig_mid".into(),
                name: "Nơi Này Có Anh".into(),
                title: String::new(),
                interval: 260.0,
                singer: vec![QqSinger {
                    name: "Sơn Tùng M-TP".into(),
                }],
                album: None,
            },
        ];

        let best = pick_best_qq_song(
            songs,
            "Nơi Này Có Anh",
            "Sơn Tùng M-TP",
            Some(260.0),
            &HashSet::new(),
        )
        .expect("should pick original");
        assert_eq!(best.mid, "orig_mid");
    }

    #[test]
    fn test_qq_b64_decode_and_html_entities() {
        let raw = "[00:05.00] Don&apos;t stop &amp; shine";
        let b64 = base64::engine::general_purpose::STANDARD.encode(raw);
        let decoded = decode_b64_lrc(&b64).expect("base64 decode");
        assert_eq!(decoded, "[00:05.00] Don't stop & shine");
    }
}
