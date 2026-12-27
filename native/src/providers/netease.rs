use crate::lrc::{detect_lyric_format, has_lrc_timestamps, LyricFormat};
use crate::lyrics::MatchedLyrics;
use crate::providers::{
    choose_secondary_lrc, is_version_mismatch, token_similarity, version_tag_penalty,
    BROWSER_USER_AGENT,
};
use serde::Deserialize;
use std::collections::HashSet;

#[derive(Deserialize)]
struct NeSearchResp {
    result: Option<NeSearchResult>,
}
#[derive(Deserialize)]
struct NeSearchResult {
    songs: Option<Vec<NeSong>>,
}
#[derive(Deserialize)]
struct NeSong {
    id: u64,
    name: String,
    #[serde(default)]
    duration: f64,
    #[serde(default)]
    artists: Vec<NeArtist>,
    #[serde(default)]
    album: Option<NeAlbum>,
}
#[derive(Deserialize)]
struct NeArtist {
    name: String,
}
#[derive(Deserialize)]
struct NeAlbum {
    #[serde(default)]
    name: String,
}
#[derive(Deserialize)]
struct NeLyricResp {
    lrc: Option<NeLrcObj>,
    yrc: Option<NeLrcObj>,
    tlyric: Option<NeLrcObj>,
    romalrc: Option<NeLrcObj>,
}
#[derive(Deserialize)]
struct NeLrcObj {
    lyric: Option<String>,
}

/// Searches NetEase Cloud Music and fetches word-level **YRC** (`/api/song/lyric/v1` with `yv=1`)
/// plus filtered bilingual `tlyric` / `romalrc`, falling back gracefully to standard LRC.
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

    let Ok(search_res) = client
        .post("https://music.163.com/api/search/get/web")
        .header("Referer", "https://music.163.com/")
        .header("User-Agent", BROWSER_USER_AGENT)
        .header("Accept", "application/json, text/plain, */*")
        .form(&[
            ("s", query.as_str()),
            ("type", "1"),
            ("limit", "8"),
            ("offset", "0"),
        ])
        .send()
        .await
    else {
        return (false, None);
    };

    if !search_res.status().is_success() {
        return (true, None);
    }
    let Ok(parsed) = search_res.json::<NeSearchResp>().await else {
        return (true, None);
    };
    let Some(songs) = parsed.result.and_then(|r| r.songs) else {
        return (true, None);
    };

    let Some(best_song) = songs
        .into_iter()
        .filter(|s| token_similarity(&title, &s.name) >= 0.42)
        .max_by(|a, b| {
            let sc = |s: &NeSong| -> f64 {
                let a_names = s
                    .artists
                    .iter()
                    .map(|x| x.name.as_str())
                    .collect::<Vec<_>>()
                    .join(" ");
                let album_name = s.album.as_ref().map(|al| al.name.as_str()).unwrap_or("");
                let mut score = token_similarity(&title, &s.name) * 600.0;
                if !artist.is_empty() {
                    score += token_similarity(&artist, &a_names) * 320.0;
                }
                if let Some(td) = target_dur {
                    let d_sec = s.duration / 1000.0;
                    if d_sec > 5.0 {
                        score -= ((d_sec - td).abs() * 10.0).min(240.0);
                    }
                }
                score -= version_tag_penalty(&format!("{} {album_name}", s.name), &query_tags);
                score
            };
            sc(a)
                .partial_cmp(&sc(b))
                .unwrap_or(std::cmp::Ordering::Equal)
        })
    else {
        return (true, None);
    };

    // Try v1 endpoint first (returns YRC word-level + tlyric + romalrc); fallback to legacy endpoint
    let v1_url = format!(
        "https://music.163.com/api/song/lyric/v1?id={}&cp=false&tv=1&lv=1&rv=1&kv=1&yv=1&ytv=1&yrv=1",
        best_song.id
    );
    let mut lrc_json: Option<NeLyricResp> = None;
    if let Ok(res) = client
        .get(&v1_url)
        .header("Referer", "https://music.163.com/")
        .header("User-Agent", BROWSER_USER_AGENT)
        .header("Accept", "application/json, text/plain, */*")
        .send()
        .await
    {
        if res.status().is_success() {
            lrc_json = res.json::<NeLyricResp>().await.ok();
        }
    }

    let has_content = lrc_json.as_ref().is_some_and(|j| {
        j.yrc
            .as_ref()
            .and_then(|o| o.lyric.as_deref())
            .is_some_and(|s| !s.trim().is_empty())
            || j.lrc
                .as_ref()
                .and_then(|o| o.lyric.as_deref())
                .is_some_and(|s| !s.trim().is_empty())
    });

    if !has_content {
        let legacy_url = format!(
            "https://music.163.com/api/song/lyric?id={}&lv=1&kv=1&tv=-1&rv=1",
            best_song.id
        );
        if let Ok(res) = client
            .get(&legacy_url)
            .header("Referer", "https://music.163.com/")
            .header("User-Agent", BROWSER_USER_AGENT)
            .header("Accept", "application/json, text/plain, */*")
            .send()
            .await
        {
            if res.status().is_success() {
                lrc_json = res.json::<NeLyricResp>().await.ok();
            }
        }
    }

    let Some(resp) = lrc_json else {
        return (true, None);
    };

    let tlyric = resp.tlyric.and_then(|t| t.lyric).filter(|s| has_lrc_timestamps(s));
    let romalrc = resp.romalrc.and_then(|r| r.lyric).filter(|s| has_lrc_timestamps(s));
    let raw_song_dur = best_song.duration / 1000.0;
    let matched_dur = if raw_song_dur > 5.0 {
        Some(raw_song_dur)
    } else {
        None
    };
    let song_dur = matched_dur.unwrap_or_else(|| target_dur.unwrap_or(180.0));
    let album_name = best_song
        .album
        .as_ref()
        .map(|al| al.name.as_str())
        .unwrap_or("");
    let version_mismatch = is_version_mismatch(&format!("{} {album_name}", best_song.name), &query_tags);

    // Prefer YRC word-level karaoke when available!
    if let Some(yrc_raw) = resp.yrc.and_then(|y| y.lyric) {
        if detect_lyric_format(&yrc_raw) == LyricFormat::Yrc {
            let secondary_lrc = choose_secondary_lrc(&yrc_raw, tlyric, romalrc);
            return (
                true,
                Some(MatchedLyrics {
                    raw_lrc: yrc_raw,
                    duration: song_dur,
                    provider: "netease_yrc".to_string(),
                    is_plain: false,
                    format: LyricFormat::Yrc,
                    secondary_lrc,
                    is_reference_fallback: version_mismatch,
                    matched_duration: matched_dur,
                }),
            );
        }
    }

    // Standard synced LRC + optional bilingual translation/romanization
    if let Some(raw_lrc) = resp.lrc.and_then(|l| l.lyric) {
        if has_lrc_timestamps(&raw_lrc) {
            let secondary_lrc = choose_secondary_lrc(&raw_lrc, tlyric, romalrc);
            return (
                true,
                Some(MatchedLyrics {
                    raw_lrc,
                    duration: song_dur,
                    provider: "netease".to_string(),
                    is_plain: false,
                    format: LyricFormat::Lrc,
                    secondary_lrc,
                    is_reference_fallback: version_mismatch,
                    matched_duration: matched_dur,
                }),
            );
        }
    }

    (true, None)
}
