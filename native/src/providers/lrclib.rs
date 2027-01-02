use crate::lrc::LyricFormat;
use crate::lyrics::MatchedLyrics;
use crate::providers::metadata::{score_lyric_candidate, ScriptLang};
use crate::providers::{
    artist_similarity, is_definitive_http_miss, is_version_mismatch, token_similarity,
};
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

#[derive(Debug, Clone, Copy)]
pub struct LrclibScoreDetail {
    pub score: f64,
    pub title_sim: f64,
    pub artist_sim: f64,
}

#[allow(clippy::too_many_arguments)]
pub fn score_lrclib_item_detailed(
    it: &LrclibItem,
    hyps: &[(String, String)],
    query_tags: &HashSet<&'static str>,
    target_duration: Option<f64>,
    artist_trusted: bool,
    expected_lang: ScriptLang,
    expected_iso_lang: &str,
    require_synced: bool,
) -> Option<LrclibScoreDetail> {
    if it.instrumental {
        return None;
    }
    let synced_opt = it.synced_lyrics.as_deref().filter(|s| !s.trim().is_empty());
    let plain_opt = it.plain_lyrics.as_deref().filter(|s| !s.trim().is_empty());
    let lyric_body = if require_synced { synced_opt? } else { plain_opt? };

    let mut best_t_sim = 0.0f64;
    let mut best_a_sim: Option<f64> = None;
    let mut best_pair_rank = -1.0f64;
    for (ht, ha) in hyps {
        let t_sim = token_similarity(ht, &it.track_name);
        let a_sim_opt = if ha.is_empty() {
            None
        } else {
            Some(artist_similarity(ha, &it.artist_name))
        };
        let rank = t_sim * 620.0 + a_sim_opt.unwrap_or(0.45) * 340.0;
        if rank > best_pair_rank {
            best_pair_rank = rank;
            best_t_sim = t_sim;
            best_a_sim = a_sim_opt;
        }
    }

    let cand_dur = if it.duration > 5.0 {
        Some(it.duration)
    } else {
        None
    };
    let cand_label = format!("{} | {}", it.track_name, it.album_name);

    let mut score = score_lyric_candidate(
        best_t_sim,
        best_a_sim,
        artist_trusted,
        cand_dur,
        target_duration,
        &cand_label,
        lyric_body,
        query_tags,
        expected_lang,
        expected_iso_lang,
    )?;

    let is_enhanced = require_synced && synced_opt.is_some_and(|s| s.contains('<') && s.contains('>'));
    if is_enhanced {
        score += 80.0;
    }

    Some(LrclibScoreDetail {
        score,
        title_sim: best_t_sim,
        artist_sim: best_a_sim.unwrap_or(0.0),
    })
}

#[allow(clippy::too_many_arguments)]
pub async fn fetch_exact(
    client: reqwest::Client,
    title: String,
    artist: String,
    album: String,
    duration: f64,
    target_dur: Option<f64>,
    query_tags: HashSet<&'static str>,
    artist_trusted: bool,
    expected_lang: ScriptLang,
    expected_iso_lang: String,
) -> (bool, Option<MatchedLyrics>) {
    let mut params = vec![("track_name", title.clone()), ("artist_name", artist.clone())];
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
        return (is_definitive_http_miss(res.status()), None);
    }
    let Ok(item) = res.json::<LrclibItem>().await else {
        return (true, None);
    };
    let hyps = vec![(title, artist)];
    let Some(detail) = score_lrclib_item_detailed(
        &item,
        &hyps,
        &query_tags,
        target_dur,
        artist_trusted,
        expected_lang,
        &expected_iso_lang,
        true,
    ) else {
        return (true, None);
    };
    let Some(lrc) = item.synced_lyrics.filter(|s| !s.trim().is_empty()) else {
        return (true, None);
    };
    let cand_label = format!("{} | {}", item.track_name, item.album_name);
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
            matched_title: item.track_name,
            matched_artist: item.artist_name,
            match_score: detail.score + 20.0,
            title_sim: detail.title_sim,
            artist_sim: detail.artist_sim,
            ..Default::default()
        }),
    )
}

/// Runs LRCLIB `/api/search` using structured `track_name`+`artist_name` OR free-text `?q=`.
/// Free-text `?q=` is critical when artist formatting differs slightly from LRCLIB's exact column.
pub async fn fetch_search(
    client: reqwest::Client,
    hyp: Option<(String, String)>,
    free_text: bool,
) -> (bool, Vec<LrclibItem>) {
    let Some((ht, ha)) = hyp else {
        return (false, Vec::new());
    };
    let q_joined = if ha.is_empty() {
        ht.clone()
    } else {
        format!("{ht} {ha}")
    };
    let req = if free_text || ha.is_empty() {
        client
            .get("https://lrclib.net/api/search")
            .query(&[("q", q_joined.as_str())])
    } else {
        client
            .get("https://lrclib.net/api/search")
            .query(&[("track_name", ht.as_str()), ("artist_name", ha.as_str())])
    };

    match req.send().await {
        Ok(res) => {
            if res.status().is_success() {
                match res.json::<Vec<LrclibItem>>().await {
                    Ok(items) => (true, items),
                    Err(_) => (false, Vec::new()),
                }
            } else {
                (is_definitive_http_miss(res.status()), Vec::new())
            }
        }
        Err(_) => (false, Vec::new()),
    }
}

#[cfg(test)]
mod plain_selection_tests {
    use super::*;

    #[test]
    fn plain_scoring_requires_plain_body_and_ignores_synced_bonus() {
        let mut item = LrclibItem {
            track_name: "Sample Track".into(), artist_name: "Example Artist".into(),
            album_name: String::new(), duration: 45.0, instrumental: false,
            synced_lyrics: Some("[00:01.00]<00:01.00>sample text\n[00:10.00]another test line".into()),
            plain_lyrics: None,
        };
        let hyps = vec![(item.track_name.clone(), item.artist_name.clone())];
        let tags = HashSet::new();
        let score = |it: &LrclibItem| score_lrclib_item_detailed(it, &hyps, &tags, Some(45.0), true, ScriptLang::EnglishLatin, "", false).map(|d| d.score);
        assert!(score(&item).is_none());
        item.plain_lyrics = Some("Sample text for testing\nAnother test line\nA third test line\nOne more example".into());
        let with_synced = score(&item);
        assert!(with_synced.is_some());
        item.synced_lyrics = None;
        assert_eq!(score(&item), with_synced);
    }
}
