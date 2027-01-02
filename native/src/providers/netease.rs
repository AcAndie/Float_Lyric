use crate::logger;
use crate::lrc::{detect_lyric_format, has_lrc_timestamps, LyricFormat};
use crate::lyrics::MatchedLyrics;
use crate::providers::metadata::{score_lyric_candidate, ScriptLang};
use crate::providers::{
    artist_similarity, choose_secondary_lrc, is_version_mismatch, token_similarity,
    BROWSER_USER_AGENT,
};
use serde::Deserialize;
use std::collections::HashSet;

#[derive(Deserialize)]
struct NeSearchResp {
    #[serde(default)]
    code: i32,
    result: Option<NeSearchResult>,
}
#[derive(Deserialize)]
struct NeSearchResult {
    songs: Option<Vec<NeSong>>,
    #[serde(rename = "songCount")]
    song_count: Option<u64>,
}
#[derive(Deserialize)]
struct NeSong {
    id: u64,
    name: String,
    #[serde(default, alias = "dt")]
    duration: f64,
    #[serde(default, alias = "ar")]
    artists: Vec<NeArtist>,
    #[serde(default, alias = "al")]
    album: Option<NeAlbum>,
    #[serde(default, alias = "alia")]
    alias: Vec<String>,
    #[serde(default)]
    tns: Vec<String>,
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
    #[serde(default)]
    code: i32,
    #[serde(default)]
    nolyric: bool,
    lrc: Option<NeLrcObj>,
    yrc: Option<NeLrcObj>,
    tlyric: Option<NeLrcObj>,
    romalrc: Option<NeLrcObj>,
}
#[derive(Deserialize)]
struct NeLrcObj {
    lyric: Option<String>,
}

fn lyric_probe_resolved(resp: &NeLyricResp) -> bool {
    (resp.code == 0 || resp.code == 200) && (resp.nolyric
        || resp.lrc.as_ref().and_then(|l| l.lyric.as_deref()).is_some_and(has_lrc_timestamps)
        || resp.yrc.as_ref().and_then(|y| y.lyric.as_deref()).is_some_and(|text| detect_lyric_format(text) == LyricFormat::Yrc))
}

fn best_netease_title_sim(query_title: &str, song: &NeSong) -> f64 {
    let mut best = token_similarity(query_title, &song.name);
    for alt in song.alias.iter().chain(song.tns.iter()) {
        if !alt.trim().is_empty() {
            best = best.max(token_similarity(query_title, alt));
        }
    }
    best
}

async fn fetch_netease_songs(client: &reqwest::Client, query: &str) -> (bool, Vec<NeSong>) {
    // 1. Primary web search endpoint
    if let Ok(search_res) = client
        .post("https://music.163.com/api/search/get/web")
        .header("Referer", "https://music.163.com/")
        .header("User-Agent", BROWSER_USER_AGENT)
        .header("Accept", "application/json, text/plain, */*")
        .header("Cookie", "os=pc; appver=2.9.7")
        .form(&[
            ("s", query),
            ("type", "1"),
            ("limit", "10"),
            ("offset", "0"),
        ])
        .send()
        .await
    {
        if search_res.status().is_success() {
            if let Ok(parsed) = search_res.json::<NeSearchResp>().await {
                if parsed.code == 0 || parsed.code == 200 {
                    if let Some(songs) = parsed.result.and_then(|r| r.songs) {
                        if !songs.is_empty() {
                            return (true, songs);
                        }
                    }
                } else {
                    logger::log_warn(&format!(
                        "NetEase web search anti-bot/error code={} (skipping negative-cache mark)",
                        parsed.code
                    ));
                }
            }
        }
    }

    // 2. Fallback cloudsearch endpoint (resilient when `/api/search/get/web` rate-limits or returns empty!)
    if let Ok(search_res) = client
        .post("https://music.163.com/api/cloudsearch/pc")
        .header("Referer", "https://music.163.com/")
        .header("User-Agent", BROWSER_USER_AGENT)
        .header("Accept", "application/json, text/plain, */*")
        .header("Cookie", "os=pc; appver=2.9.7")
        .form(&[
            ("s", query),
            ("type", "1"),
            ("limit", "10"),
            ("offset", "0"),
        ])
        .send()
        .await
    {
        if search_res.status().is_success() {
            if let Ok(parsed) = search_res.json::<NeSearchResp>().await {
                if parsed.code == 0 || parsed.code == 200 {
                    if let Some(result) = parsed.result {
                        if let Some(songs) = result.songs { return (true, songs); }
                        if result.song_count == Some(0) { return (true, Vec::new()); }
                    }
                } else {
                    logger::log_warn(&format!(
                        "NetEase cloudsearch anti-bot/error code={}",
                        parsed.code
                    ));
                }
            }
        }
    }

    (false, Vec::new())
}

async fn fetch_netease_lyric_resp(client: &reqwest::Client, song_id: u64) -> Option<NeLyricResp> {
    let v1_url = format!(
        "https://music.163.com/api/song/lyric/v1?id={song_id}&cp=false&tv=1&lv=1&rv=1&kv=1&yv=1&ytv=1&yrv=1"
    );
    let mut lrc_json: Option<NeLyricResp> = None;
    if let Ok(res) = client
        .get(&v1_url)
        .header("Referer", "https://music.163.com/")
        .header("User-Agent", BROWSER_USER_AGENT)
        .header("Accept", "application/json, text/plain, */*")
        .header("Cookie", "os=pc; appver=2.9.7")
        .send()
        .await
    {
        if res.status().is_success() {
            if let Ok(parsed) = res.json::<NeLyricResp>().await {
                if parsed.code == 0 || parsed.code == 200 {
                    lrc_json = Some(parsed);
                } else {
                    logger::log_warn(&format!(
                        "NetEase lyric/v1 rejected id={song_id} code={}",
                        parsed.code
                    ));
                }
            }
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

    if !has_content && !lrc_json.as_ref().is_some_and(|j| j.nolyric) {
        // The richer endpoint without content is not proof that legacy lyrics are absent.
        lrc_json = None;
        let legacy_url = format!(
            "https://music.163.com/api/song/lyric?id={song_id}&lv=1&kv=1&tv=-1&rv=1"
        );
        if let Ok(res) = client
            .get(&legacy_url)
            .header("Referer", "https://music.163.com/")
            .header("User-Agent", BROWSER_USER_AGENT)
            .header("Accept", "application/json, text/plain, */*")
            .header("Cookie", "os=pc; appver=2.9.7")
            .send()
            .await
        {
            if res.status().is_success() {
                if let Ok(parsed) = res.json::<NeLyricResp>().await {
                    if parsed.code == 0 || parsed.code == 200 {
                        lrc_json = Some(parsed);
                    }
                }
            }
        }
    }
    lrc_json
}

/// Searches NetEase Cloud Music (with `/api/cloudsearch/pc` fallback + top-3 candidate probing),
/// fetches word-level **YRC** + filtered bilingual `tlyric` / `romalrc`, and validates lyric language!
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

    let (ok, songs) = fetch_netease_songs(&client, &query).await;
    if !ok || songs.is_empty() {
        return (ok, None);
    }

    // Score and rank top 3 matching candidates (never abandon on #1 if #1 has no lyrics or wrong language!)
    let mut ranked: Vec<(NeSong, f64, f64, Option<f64>, String)> = songs
        .into_iter()
        .filter_map(|s| {
            let t_sim = best_netease_title_sim(&title, &s);
            let a_names = s
                .artists
                .iter()
                .map(|x| x.name.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            let a_sim = if artist.is_empty() {
                None
            } else {
                Some(artist_similarity(&artist, &a_names))
            };
            let album_name = s.album.as_ref().map(|al| al.name.as_str()).unwrap_or("");
            let cand_label = format!("{} | {album_name}", s.name);
            let d_sec = s.duration / 1000.0;
            let cand_dur = if d_sec > 5.0 { Some(d_sec) } else { None };
            let pre_score = score_lyric_candidate(
                t_sim,
                a_sim,
                artist_trusted,
                cand_dur,
                target_dur,
                &cand_label,
                "",
                &query_tags,
                expected_lang,
                &expected_iso_lang,
            )?;
            Some((s, pre_score, t_sim, a_sim, a_names))
        })
        .collect();

    ranked.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));

    // Probe top 3 candidates and keep the highest-scoring lyric (preferring YRC word-level bonus)
    let mut best_match: Option<MatchedLyrics> = None;
    let rank_cand = |m: &MatchedLyrics| -> f64 {
        m.match_score + if m.format == LyricFormat::Yrc { 70.0 } else { 0.0 }
    };

    let mut completion = super::LookupCompletion::new();
    completion.record(ranked.len() <= 3);
    for (song, _pre, t_sim, a_sim, a_names) in ranked.into_iter().take(3) {
        let Some(resp) = fetch_netease_lyric_resp(&client, song.id).await else {
            completion.record(false);
            continue;
        };
        completion.record(lyric_probe_resolved(&resp));
        let tlyric = resp.tlyric.and_then(|t| t.lyric).filter(|s| has_lrc_timestamps(s));
        let romalrc = resp.romalrc.and_then(|r| r.lyric).filter(|s| has_lrc_timestamps(s));
        let raw_song_dur = song.duration / 1000.0;
        let matched_dur = if raw_song_dur > 5.0 {
            Some(raw_song_dur)
        } else {
            None
        };
        let song_dur = matched_dur.unwrap_or_else(|| target_dur.unwrap_or(180.0));
        let album_name = song.album.as_ref().map(|al| al.name.as_str()).unwrap_or("");
        let cand_label = format!("{} | {album_name}", song.name);
        let version_mismatch = is_version_mismatch(&cand_label, &query_tags);
        let mut song_cand: Option<MatchedLyrics> = None;

        // Prefer YRC word-level karaoke when available AND passes language guard
        if let Some(yrc_raw) = resp.yrc.and_then(|y| y.lyric) {
            if detect_lyric_format(&yrc_raw) == LyricFormat::Yrc {
                if let Some(final_score) = score_lyric_candidate(
                    t_sim,
                    a_sim,
                    artist_trusted,
                    matched_dur,
                    target_dur,
                    &cand_label,
                    &yrc_raw,
                    &query_tags,
                    expected_lang,
                    &expected_iso_lang,
                ) {
                    let secondary_lrc = choose_secondary_lrc(&yrc_raw, tlyric.clone(), romalrc.clone());
                    song_cand = Some(MatchedLyrics {
                        raw_lrc: yrc_raw,
                        duration: song_dur,
                        provider: "netease_yrc".to_string(),
                        is_plain: false,
                        format: LyricFormat::Yrc,
                        secondary_lrc,
                        is_reference_fallback: version_mismatch,
                        matched_duration: matched_dur,
                        matched_title: song.name.clone(),
                        matched_artist: a_names.clone(),
                        match_score: final_score,
                        title_sim: t_sim,
                        artist_sim: a_sim.unwrap_or(0.0),
                        ..Default::default()
                    });
                }
            }
        }

        // Standard synced LRC fallback if YRC wasn't available or failed validation
        if song_cand.is_none() {
            if let Some(raw_lrc) = resp.lrc.and_then(|l| l.lyric) {
                if has_lrc_timestamps(&raw_lrc) {
                    if let Some(final_score) = score_lyric_candidate(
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
                    ) {
                        let secondary_lrc = choose_secondary_lrc(&raw_lrc, tlyric, romalrc);
                        song_cand = Some(MatchedLyrics {
                            raw_lrc,
                            duration: song_dur,
                            provider: "netease".to_string(),
                            is_plain: false,
                            format: LyricFormat::Lrc,
                            secondary_lrc,
                            is_reference_fallback: version_mismatch,
                            matched_duration: matched_dur,
                            matched_title: song.name,
                            matched_artist: a_names,
                            match_score: final_score,
                            title_sim: t_sim,
                            artist_sim: a_sim.unwrap_or(0.0),
                            ..Default::default()
                        });
                    }
                }
            }
        }

        if let Some(cand) = song_cand {
            if best_match
                .as_ref()
                .is_none_or(|cur| rank_cand(&cand) > rank_cand(cur))
            {
                let good_dur = target_dur
                    .is_none_or(|td| matched_dur.is_none_or(|d| (d - td).abs() <= 8.0));
                let decisive = cand.format == LyricFormat::Yrc
                    && !cand.is_reference_fallback
                    && cand.match_score >= 920.0
                    && good_dur;
                best_match = Some(cand);
                if decisive {
                    completion.record(false); // Bounded early win leaves other candidates unprobed.
                    break;
                }
            }
        }
    }

    (completion.is_complete(), best_match)
}

#[cfg(test)]
mod completion_tests {
    use super::*;
    #[test]
    fn netease_only_explicit_absence_or_valid_lyrics_resolve_probe() {
        for payload in [r#"{"code":200}"#, r#"{"code":200,"lrc":{"lyric":"error"}}"#, r#"{"code":429,"nolyric":true}"#] {
            let resp: NeLyricResp = serde_json::from_str(payload).unwrap();
            assert!(!lyric_probe_resolved(&resp));
        }
        let missing: NeLyricResp = serde_json::from_str(r#"{"code":200,"nolyric":true}"#).unwrap();
        assert!(lyric_probe_resolved(&missing));
        let valid: NeLyricResp = serde_json::from_str(r#"{"code":200,"lrc":{"lyric":"[00:01.00] fixture"}}"#).unwrap();
        assert!(lyric_probe_resolved(&valid));
    }
}
