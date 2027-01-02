//! QQ Music provider (`musicu.fcg` desktop search + `fcg_query_lyric_new.fcg` synced LRC & translation).
//! Zero authentication required, strong coverage for Vietnamese, Chinese, Japanese, Korean & Pop tracks.

use crate::lrc::{has_lrc_timestamps, LyricFormat};
use crate::logger;
use crate::lyrics::MatchedLyrics;
use crate::providers::metadata::{score_lyric_candidate, ScriptLang};
use crate::providers::{
    artist_similarity, choose_secondary_lrc, is_definitive_http_miss, is_version_mismatch,
    token_similarity, BROWSER_USER_AGENT,
};
use base64::Engine;
use serde::Deserialize;
use std::collections::HashSet;

#[derive(Debug, Deserialize)]
struct QqMusicuResp {
    #[serde(default)]
    code: i32,
    req_0: Option<QqReq0>,
}
#[derive(Debug, Deserialize)]
struct QqReq0 {
    #[serde(default)]
    code: i32,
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
    subtitle: String,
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
    #[serde(default)]
    retcode: i32,
    #[serde(default)]
    code: i32,
    lyric: Option<String>,
    trans: Option<String>,
}

fn decode_basic_html_entities(s: &str) -> String {
    // Unescape `&amp;` first (handles QQ Music's double-encoded `&amp;apos;` / `&amp;#39;`)
    // plus common numeric entities (`&#10;`, `&#32;`, `&#38;`, `&#40;`, `&#41;`, `&#58;`).
    s.replace("&amp;", "&")
        .replace("&#38;", "&")
        .replace("&apos;", "'")
        .replace("&#39;", "'")
        .replace("&quot;", "\"")
        .replace("&#34;", "\"")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&#10;", "\n")
        .replace("&#13;", "")
        .replace("&#32;", " ")
        .replace("&#40;", "(")
        .replace("&#41;", ")")
        .replace("&#58;", ":")
}

fn strip_qq_placeholder_lines(raw: &str) -> String {
    let mut out = Vec::new();
    for line in raw.lines() {
        let mut body = line.trim();
        while body.starts_with('[') {
            if let Some(close) = body.find(']') {
                let tag = &body[1..close];
                let looks_ts = tag
                    .split_once(':')
                    .is_some_and(|(m, s)| m.chars().all(|c| c.is_ascii_digit()) && !s.is_empty());
                if looks_ts {
                    body = body[close + 1..].trim();
                    continue;
                }
            }
            break;
        }
        // QQ Music uses `//` as an untranslated/empty translation placeholder line
        if body == "//" || body == "///" {
            continue;
        }
        out.push(line);
    }
    out.join("\n")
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
    let cleaned = strip_qq_placeholder_lines(&decode_basic_html_entities(
        text.trim_start_matches('\u{feff}'),
    ));
    if cleaned.trim().is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

fn decoded_main_lyric(response: &QqLyricResp) -> Option<String> {
    if response.retcode != 0 || response.code != 0 { return None; }
    response.lyric.as_deref().and_then(decode_b64_lrc).filter(|text| has_lrc_timestamps(text))
}

fn best_qq_title_sim(query_title: &str, s: &QqSong) -> f64 {
    let primary = if !s.name.is_empty() {
        s.name.as_str()
    } else {
        s.title.as_str()
    };
    let mut best = token_similarity(query_title, primary);
    if !s.title.is_empty() && s.title != primary {
        best = best.max(token_similarity(query_title, &s.title));
    }
    if !s.subtitle.trim().is_empty() {
        best = best.max(token_similarity(query_title, &s.subtitle));
    }
    best
}

#[allow(clippy::too_many_arguments)]
fn rank_qq_songs(
    songs: Vec<QqSong>,
    title: &str,
    artist: &str,
    target_dur: Option<f64>,
    query_tags: &HashSet<&'static str>,
    artist_trusted: bool,
    expected_lang: ScriptLang,
    expected_iso_lang: &str,
) -> Vec<(QqSong, f64, f64, Option<f64>, String)> {
    let mut ranked: Vec<(QqSong, f64, f64, Option<f64>, String)> = songs
        .into_iter()
        .filter(|s| !s.mid.is_empty())
        .filter_map(|s| {
            let name = if !s.name.is_empty() {
                s.name.as_str()
            } else {
                s.title.as_str()
            };
            let t_sim = best_qq_title_sim(title, &s);
            let singers = s
                .singer
                .iter()
                .map(|x| x.name.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            let a_sim = if artist.is_empty() {
                None
            } else {
                Some(artist_similarity(artist, &singers))
            };
            let album_name = s.album.as_ref().map(|al| al.name.as_str()).unwrap_or("");
            let cand_label = format!("{name} | {album_name}");
            let cand_dur = if s.interval > 5.0 {
                Some(s.interval)
            } else {
                None
            };
            let sc = score_lyric_candidate(
                t_sim,
                a_sim,
                artist_trusted,
                cand_dur,
                target_dur,
                &cand_label,
                "",
                query_tags,
                expected_lang,
                expected_iso_lang,
            )?;
            Some((s, sc, t_sim, a_sim, singers))
        })
        .collect();
    ranked.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    ranked
}

#[allow(clippy::too_many_arguments)]
pub async fn search(
    client: reqwest::Client,
    title: String,
    artist: String,
    target_dur: Option<f64>,
    query_tags: HashSet<&'static str>,
    artist_trusted: bool,
    expected_lang: ScriptLang,
    expected_iso_lang: String,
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
                "num_per_page": 10,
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
        return (is_definitive_http_miss(search_res.status()), None);
    }

    let Ok(parsed) = search_res.json::<QqMusicuResp>().await else {
        return (false, None);
    };
    if parsed.code != 0 || parsed.req_0.as_ref().is_some_and(|r| r.code != 0) {
        logger::log_warn(&format!(
            "QQ Music search error code={} (skipping negative-cache mark)",
            parsed.code
        ));
        return (false, None);
    }
    let Some(songs) = parsed
        .req_0
        .and_then(|r| r.data)
        .and_then(|d| d.body)
        .and_then(|b| b.song)
        .map(|s| s.list) else { return (false, None); };

    let ranked = rank_qq_songs(
        songs,
        &title,
        &artist,
        target_dur,
        &query_tags,
        artist_trusted,
        expected_lang,
        &expected_iso_lang,
    );

    // Probe top 3 candidates and pick the highest-scoring valid match (never blindly take #1 if #2 scores higher!)
    let mut best_match: Option<MatchedLyrics> = None;
    let mut completion = super::LookupCompletion::new();
    completion.record(ranked.len() <= 3);
    for (best, _pre, t_sim, a_sim, singers) in ranked.into_iter().take(3) {
        let Ok(lrc_res) = client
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
        else {
            completion.record(false);
            continue;
        };

        if !lrc_res.status().is_success() {
            completion.record(false);
            continue;
        }
        let Ok(lrc_json) = lrc_res.json::<QqLyricResp>().await else {
            completion.record(false);
            continue;
        };
        let Some(raw_lrc) = decoded_main_lyric(&lrc_json) else {
            completion.record(false);
            continue;
        };

        let matched_dur = if best.interval > 5.0 {
            Some(best.interval)
        } else {
            None
        };
        let best_name = if !best.name.is_empty() {
            best.name.clone()
        } else {
            best.title.clone()
        };
        let album_name = best.album.as_ref().map(|al| al.name.as_str()).unwrap_or("");
        let cand_label = format!("{best_name} | {album_name}");

        let Some(final_score) = score_lyric_candidate(
            t_sim,
            a_sim,
            artist_trusted,
            matched_dur,
            target_dur,
            &cand_label,
            &raw_lrc,
            &query_tags,
            expected_lang,
            &expected_iso_lang,
        ) else {
            continue;
        };

        let trans_opt = lrc_json
            .trans
            .as_deref()
            .and_then(decode_b64_lrc)
            .filter(|s| has_lrc_timestamps(s));
        let secondary_lrc = choose_secondary_lrc(&raw_lrc, trans_opt, None);
        let song_dur = matched_dur.unwrap_or_else(|| target_dur.unwrap_or(180.0));
        let version_mismatch = is_version_mismatch(&cand_label, &query_tags);

        let cand = MatchedLyrics {
            raw_lrc,
            duration: song_dur,
            provider: "qqmusic".to_string(),
            is_plain: false,
            format: LyricFormat::Lrc,
            secondary_lrc,
            is_reference_fallback: version_mismatch,
            matched_duration: matched_dur,
            matched_title: best_name,
            matched_artist: singers,
            match_score: final_score,
            title_sim: t_sim,
            artist_sim: a_sim.unwrap_or(0.0),
            ..Default::default()
        };
        if best_match
            .as_ref()
            .is_none_or(|cur| cand.match_score > cur.match_score)
        {
            let good_dur = target_dur
                .is_none_or(|td| matched_dur.is_none_or(|d| (d - td).abs() <= 8.0));
            let decisive = !cand.is_reference_fallback && cand.match_score >= 920.0 && good_dur;
            best_match = Some(cand);
            if decisive {
                completion.record(false); // Bounded early win leaves other candidates unprobed.
                break;
            }
        }
    }

    (completion.is_complete(), best_match)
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
                subtitle: String::new(),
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
                subtitle: String::new(),
                interval: 260.0,
                singer: vec![QqSinger {
                    name: "Sơn Tùng M-TP".into(),
                }],
                album: None,
            },
        ];

        let ranked = rank_qq_songs(
            songs,
            "Nơi Này Có Anh",
            "Sơn Tùng M-TP",
            Some(260.0),
            &HashSet::new(),
            true,
            ScriptLang::Vietnamese,
            "vi",
        );
        assert_eq!(ranked.first().expect("should pick original").0.mid, "orig_mid");
    }

    #[test]
    fn test_qq_b64_decode_and_html_entities() {
        let raw = "[00:05.00] Don&apos;t stop &amp; shine &amp;apos;ok&#32;&#40;hi&#41;&#10;[00:09.00] Next";
        let b64 = base64::engine::general_purpose::STANDARD.encode(raw);
        let decoded = decode_b64_lrc(&b64).expect("base64 decode");
        assert_eq!(decoded, "[00:05.00] Don't stop & shine 'ok (hi)\n[00:09.00] Next");
    }

    #[test]
    fn test_qq_decode_filters_double_slash_placeholders() {
        let raw = "[00:05.00]//\n[00:09.00] // \n[00:12.00]Real translated line";
        let b64 = base64::engine::general_purpose::STANDARD.encode(raw);
        let decoded = decode_b64_lrc(&b64).expect("base64 decode");
        assert!(!decoded.contains("//"), "QQ '//' placeholder lines must be stripped: {decoded}");
        assert!(decoded.contains("[00:12.00]Real translated line"));
    }
}

#[cfg(test)]
mod completion_tests {
    use super::*;
    #[test]
    fn qq_lyric_error_invalid_base64_and_successful_retry() {
        let b64 = base64::engine::general_purpose::STANDARD.encode("[00:01.00] fixture");
        let blocked = QqLyricResp { code: 429, retcode: 1, lyric: Some(b64.clone()), trans: None };
        assert!(decoded_main_lyric(&blocked).is_none());
        let malformed = QqLyricResp { code: 0, retcode: 0, lyric: Some("!!".into()), trans: None };
        assert!(decoded_main_lyric(&malformed).is_none());
        let retry = QqLyricResp { code: 0, retcode: 0, lyric: Some(b64), trans: None };
        assert_eq!(decoded_main_lyric(&retry).as_deref(), Some("[00:01.00] fixture"));
    }
}
