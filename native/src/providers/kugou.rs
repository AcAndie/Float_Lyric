use crate::lrc::{detect_lyric_format, has_lrc_timestamps, LyricFormat};
use crate::logger;
use crate::lyrics::MatchedLyrics;
use crate::providers::token_similarity;
use crate::zlib_inflate::decrypt_kugou_krc_bytes;
use base64::Engine;
use serde::Deserialize;

#[derive(Deserialize)]
struct KgSearchResp {
    #[serde(default)]
    candidates: Vec<KgCandidate>,
}
#[derive(Deserialize)]
struct KgCandidate {
    id: String,
    accesskey: String,
    #[serde(default)]
    song: String,
    #[serde(default)]
    singer: String,
    #[serde(default)]
    duration: f64, // milliseconds
}
#[derive(Deserialize)]
struct KgDownloadResp {
    content: Option<String>,
}

/// Searches Kugou Music over HTTPS, prioritizing word-level **KRC** (`krc1` + XOR + zlib DEFLATE
/// with embedded `[language:]` translations), and falling back cleanly to line-level LRC.
pub async fn search(
    client: reqwest::Client,
    title: String,
    artist: String,
    target_dur: Option<f64>,
) -> (bool, Option<MatchedLyrics>) {
    let keyword = if artist.is_empty() {
        title.clone()
    } else {
        format!("{artist} - {title}")
    };
    let dur_ms = (target_dur.unwrap_or(180.0) * 1000.0).round() as i64;

    let search_res = match client
        .get("https://lyrics.kugou.com/search")
        .query(&[
            ("ver", "1"),
            ("man", "yes"),
            ("client", "pc"),
            ("keyword", keyword.as_str()),
            ("duration", &dur_ms.to_string()),
        ])
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            logger::log_warn(&format!("Kugou HTTPS search failed: {e}"));
            return (false, None);
        }
    };

    if !search_res.status().is_success() {
        return (true, None);
    }
    let Ok(parsed) = search_res.json::<KgSearchResp>().await else {
        return (true, None);
    };
    let Some(best) = parsed
        .candidates
        .into_iter()
        .filter(|c| {
            !c.id.is_empty()
                && !c.accesskey.is_empty()
                && token_similarity(&title, &c.song) >= 0.42
        })
        .max_by(|a, b| {
            let sc = |c: &KgCandidate| -> f64 {
                let mut score = token_similarity(&title, &c.song) * 600.0;
                if !artist.is_empty() {
                    score += token_similarity(&artist, &c.singer) * 320.0;
                }
                if let Some(td) = target_dur {
                    let d_sec = c.duration / 1000.0;
                    if d_sec > 5.0 {
                        score -= ((d_sec - td).abs() * 10.0).min(240.0);
                    }
                }
                score
            };
            sc(a)
                .partial_cmp(&sc(b))
                .unwrap_or(std::cmp::Ordering::Equal)
        })
    else {
        return (true, None);
    };

    let song_dur = (best.duration / 1000.0).max(target_dur.unwrap_or(180.0));

    // 1. Try word-level KRC (`fmt=krc`, decrypted via XOR + pure-Rust zlib DEFLATE)
    if let Ok(dl_res) = client
        .get("https://lyrics.kugou.com/download")
        .query(&[
            ("ver", "1"),
            ("client", "pc"),
            ("id", best.id.as_str()),
            ("accesskey", best.accesskey.as_str()),
            ("fmt", "krc"),
            ("charset", "utf8"),
        ])
        .send()
        .await
    {
        if dl_res.status().is_success() {
            if let Ok(dl_json) = dl_res.json::<KgDownloadResp>().await {
                if let Some(b64) = dl_json.content {
                    if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64.trim())
                    {
                        if let Some(krc_text) = decrypt_kugou_krc_bytes(&bytes) {
                            if detect_lyric_format(&krc_text) == LyricFormat::Krc {
                                return (
                                    true,
                                    Some(MatchedLyrics {
                                        raw_lrc: krc_text,
                                        duration: song_dur,
                                        provider: "kugou_krc".to_string(),
                                        is_plain: false,
                                        format: LyricFormat::Krc,
                                        secondary_lrc: None,
                                    }),
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    // 2. Graceful fallback to line-level LRC (`fmt=lrc`)
    let Ok(dl_res) = client
        .get("https://lyrics.kugou.com/download")
        .query(&[
            ("ver", "1"),
            ("client", "pc"),
            ("id", best.id.as_str()),
            ("accesskey", best.accesskey.as_str()),
            ("fmt", "lrc"),
            ("charset", "utf8"),
        ])
        .send()
        .await
    else {
        return (true, None);
    };

    if !dl_res.status().is_success() {
        return (true, None);
    }
    let Ok(dl_json) = dl_res.json::<KgDownloadResp>().await else {
        return (true, None);
    };
    let Some(b64) = dl_json.content else {
        return (true, None);
    };
    let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64.trim()) else {
        return (true, None);
    };
    let Ok(raw_utf8) = String::from_utf8(bytes) else {
        return (true, None);
    };
    let raw_lrc = raw_utf8.trim_start_matches('\u{feff}').to_string();
    if !has_lrc_timestamps(&raw_lrc) {
        return (true, None);
    }

    (
        true,
        Some(MatchedLyrics {
            raw_lrc,
            duration: song_dur,
            provider: "kugou".to_string(),
            is_plain: false,
            format: LyricFormat::Lrc,
            secondary_lrc: None,
        }),
    )
}
