use crate::lrc::LyricFormat;
use crate::lyrics::MatchedLyrics;
use crate::providers::{is_version_mismatch, token_similarity, version_tag_penalty};
use serde::Deserialize;
use std::collections::HashSet;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LrclibItem {
    #[serde(default)]
    pub track_name: String,
    #[serde(default)]
    pub artist_name: String,
    #[serde(default)]
    pub album_name: String,
    #[serde(default)]
    pub duration: f64,
    #[serde(default)]
    pub instrumental: bool,
    pub synced_lyrics: Option<String>,
    pub plain_lyrics: Option<String>,
}

pub fn score_lrclib_item(
    it: &LrclibItem,
    hyps: &[(String, String)],
    query_tags: &HashSet<&'static str>,
    target_duration: Option<f64>,
    require_synced: bool,
) -> Option<f64> {
    if it.instrumental {
        return None;
    }
    let has_synced = it
        .synced_lyrics
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty());
    let has_plain = it
        .plain_lyrics
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty());
    if require_synced && !has_synced {
        return None;
    }
    if !has_synced && !has_plain {
        return None;
    }

    let mut best_text_score = 0.0f64;
    let mut best_title_sim = 0.0f64;
    for (ht, ha) in hyps {
        let t_sim = token_similarity(ht, &it.track_name);
        let a_sim = if ha.is_empty() {
            0.35
        } else {
            token_similarity(ha, &it.artist_name)
        };
        let combined = t_sim * 650.0 + a_sim * 360.0;
        if combined > best_text_score {
            best_text_score = combined;
            best_title_sim = t_sim;
        }
    }

    if best_title_sim < 0.38 {
        return None;
    }

    let mut score = if has_synced { 1000.0 } else { 0.0 } + best_text_score;

    // Bonus for Enhanced LRC (<mm:ss.xx>) word-level tags inside synced_lyrics
    if it
        .synced_lyrics
        .as_deref()
        .is_some_and(|s| s.contains('<') && s.contains('>'))
    {
        score += 180.0;
    }

    if let Some(dur) = target_duration {
        if dur > 5.0 && it.duration > 5.0 {
            let delta = (it.duration - dur).abs();
            if delta <= 2.5 {
                score += 360.0;
            }
            score -= (delta * 8.0).min(240.0);
        }
    }

    score -= version_tag_penalty(&format!("{} {}", it.track_name, it.album_name), query_tags);

    Some(score)
}

pub async fn fetch_exact(
    client: reqwest::Client,
    title: String,
    artist: String,
    album: String,
    duration: f64,
    target_dur: Option<f64>,
    query_tags: HashSet<&'static str>,
) -> (bool, Option<MatchedLyrics>) {
    let mut params = vec![("track_name", title), ("artist_name", artist)];
    if !album.trim().is_empty() {
        params.push(("album_name", album.trim().to_string()));
    }
    if let Some(d) = target_dur {
        params.push(("duration", (d.round() as i64).to_string()));
    }
    let Ok(res) = client
        .get("https://lrclib.net/api/get")
        .query(&params)
        .send()
        .await
    else {
        return (false, None);
    };
    if !res.status().is_success() {
        return (true, None);
    }
    let Ok(item) = res.json::<LrclibItem>().await else {
        return (true, None);
    };
    if item.instrumental {
        return (true, None);
    }
    let Some(lrc) = item.synced_lyrics.filter(|s| !s.trim().is_empty()) else {
        return (true, None);
    };
    let cand_label = format!("{} {}", item.track_name, item.album_name);
    let mismatched = is_version_mismatch(&cand_label, &query_tags);
    let actual_dur = if item.duration > 5.0 {
        Some(item.duration)
    } else {
        None
    };
    (
        true,
        Some(MatchedLyrics {
            raw_lrc: lrc,
            duration: actual_dur.unwrap_or(duration),
            provider: "lrclib_exact".to_string(),
            is_plain: false,
            format: LyricFormat::Lrc,
            secondary_lrc: None,
            is_reference_fallback: mismatched,
            matched_duration: actual_dur,
        }),
    )
}

pub async fn fetch_search(
    client: reqwest::Client,
    hyp: Option<(String, String)>,
) -> (bool, Vec<LrclibItem>) {
    let Some((ht, ha)) = hyp else {
        return (false, Vec::new());
    };
    let req = if !ha.is_empty() {
        client
            .get("https://lrclib.net/api/search")
            .query(&[("track_name", ht.as_str()), ("artist_name", ha.as_str())])
    } else {
        client
            .get("https://lrclib.net/api/search")
            .query(&[("q", ht.as_str())])
    };

    match req.send().await {
        Ok(res) => {
            let items = if res.status().is_success() {
                res.json::<Vec<LrclibItem>>().await.unwrap_or_default()
            } else {
                Vec::new()
            };
            (true, items)
        }
        Err(_) => (false, Vec::new()),
    }
}
