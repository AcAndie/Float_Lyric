use crate::lrc::{detect_lyric_format, has_lrc_timestamps, LyricFormat};
use crate::logger;
use crate::lyrics::MatchedLyrics;
use crate::providers::metadata::{score_lyric_candidate, ScriptLang};
use crate::providers::{
    artist_similarity, is_definitive_http_miss, is_version_mismatch, token_similarity,
};
use base64::Engine;
use serde::Deserialize;
use std::collections::HashSet;

const MAX_KRC_OUTPUT_BYTES: usize = 4 * 1024 * 1024; // 4 MB safety cap

#[derive(Deserialize)]
struct KgSearchResp {
    #[serde(default)]
    status: i32,
    #[serde(default)]
    errcode: i32,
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
    #[serde(default)]
    status: i32,
    #[serde(default)]
    errcode: i32,
    content: Option<String>,
}

impl KgDownloadResp {
    fn valid_content(self) -> Option<String> {
        if self.errcode == 0 && (self.status == 0 || self.status == 200) { self.content } else { None }
    }
}

/// Decrypts a Kugou KRC binary blob (`krc1` magic + 16-byte cyclic XOR + RFC 1950 zlib via `miniz_oxide`).
pub fn decrypt_kugou_krc_bytes(krc_bytes: &[u8]) -> Option<String> {
    const KRC_KEY: [u8; 16] = [
        0x40, 0x47, 0x61, 0x77, 0x5E, 0x32, 0x74, 0x47, 0x51, 0x36, 0x31, 0x2D, 0xCE, 0xD2, 0x6E,
        0x69,
    ];
    if krc_bytes.len() < 10 || &krc_bytes[0..4] != b"krc1" {
        return None;
    }
    let mut xored = Vec::with_capacity(krc_bytes.len() - 4);
    for (i, &b) in krc_bytes[4..].iter().enumerate() {
        xored.push(b ^ KRC_KEY[i % KRC_KEY.len()]);
    }
    let inflated =
        miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(&xored, MAX_KRC_OUTPUT_BYTES)
            .ok()?;
    let text = String::from_utf8(inflated).ok()?;
    Some(text.trim_start_matches('\u{feff}').to_string())
}

/// Searches Kugou Music over HTTPS (probing top 3 scored candidates + language validation),
/// prioritizing word-level **KRC** and falling back cleanly to line-level LRC.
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
        return (is_definitive_http_miss(search_res.status()), None);
    }
    let Ok(parsed) = search_res.json::<KgSearchResp>().await else {
        return (false, None);
    };
    if parsed.errcode != 0 || (parsed.status != 0 && parsed.status != 200) {
        logger::log_warn(&format!(
            "Kugou search error status={} errcode={} (skipping negative-cache mark)",
            parsed.status, parsed.errcode
        ));
        return (false, None);
    }

    let mut ranked: Vec<(KgCandidate, f64, f64, Option<f64>)> = parsed
        .candidates
        .into_iter()
        .filter(|c| !c.id.is_empty() && !c.accesskey.is_empty())
        .filter_map(|c| {
            let t_sim = token_similarity(&title, &c.song);
            let a_sim = if artist.is_empty() {
                None
            } else {
                Some(artist_similarity(&artist, &c.singer))
            };
            let d_sec = c.duration / 1000.0;
            let cand_dur = if d_sec > 5.0 { Some(d_sec) } else { None };
            let pre_score = score_lyric_candidate(
                t_sim,
                a_sim,
                artist_trusted,
                cand_dur,
                target_dur,
                &c.song,
                "",
                &query_tags,
                expected_lang,
                &expected_iso_lang,
            )?;
            Some((c, pre_score, t_sim, a_sim))
        })
        .collect();
    ranked.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));

    let mut best_match: Option<MatchedLyrics> = None;
    let rank_cand = |m: &MatchedLyrics| -> f64 {
        m.match_score + if m.format == LyricFormat::Krc { 70.0 } else { 0.0 }
    };

    let mut completion = super::LookupCompletion::new();
    completion.record(ranked.len() <= 3);
    for (best, _pre, t_sim, a_sim) in ranked.into_iter().take(3) {
        let raw_dur = best.duration / 1000.0;
        let matched_dur = if raw_dur > 5.0 { Some(raw_dur) } else { None };
        let song_dur = matched_dur.unwrap_or_else(|| target_dur.unwrap_or(180.0));
        let version_mismatch = is_version_mismatch(&best.song, &query_tags);
        let mut song_cand: Option<MatchedLyrics> = None;
        let mut decoded = false;

        // 1. Try word-level KRC (`fmt=krc`, decrypted via XOR + miniz_oxide zlib)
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
                    if let Some(b64) = dl_json.valid_content() {
                        if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64.trim())
                        {
                            if let Some(krc_text) = decrypt_kugou_krc_bytes(&bytes) {
                                decoded = detect_lyric_format(&krc_text) == LyricFormat::Krc;
                                if detect_lyric_format(&krc_text) == LyricFormat::Krc {
                                    if let Some(final_score) = score_lyric_candidate(
                                        t_sim,
                                        a_sim,
                                        artist_trusted,
                                        matched_dur,
                                        target_dur,
                                        &best.song,
                                        &krc_text,
                                        &query_tags,
                                        expected_lang,
                                        &expected_iso_lang,
                                    ) {
                                        song_cand = Some(MatchedLyrics {
                                            raw_lrc: krc_text,
                                            duration: song_dur,
                                            provider: "kugou_krc".to_string(),
                                            is_plain: false,
                                            format: LyricFormat::Krc,
                                            secondary_lrc: None,
                                            is_reference_fallback: version_mismatch,
                                            matched_duration: matched_dur,
                                            matched_title: best.song.clone(),
                                            matched_artist: best.singer.clone(),
                                            match_score: final_score,
                                            title_sim: t_sim,
                                            artist_sim: a_sim.unwrap_or(0.0),
                                            ..Default::default()
                                        });
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        // 2. Graceful fallback to line-level LRC (`fmt=lrc`)
        if song_cand.is_none() {
            if let Ok(dl_res) = client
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
            {
                if dl_res.status().is_success() {
                    if let Ok(dl_json) = dl_res.json::<KgDownloadResp>().await {
                        if let Some(b64) = dl_json.valid_content() {
                            if let Ok(bytes) =
                                base64::engine::general_purpose::STANDARD.decode(b64.trim())
                            {
                                if let Ok(raw_utf8) = String::from_utf8(bytes) {
                                    decoded |= has_lrc_timestamps(&raw_utf8);
                                    let raw_lrc =
                                        raw_utf8.trim_start_matches('\u{feff}').to_string();
                                    if has_lrc_timestamps(&raw_lrc) {
                                        if let Some(final_score) = score_lyric_candidate(
                                            t_sim,
                                            a_sim,
                                            artist_trusted,
                                            matched_dur,
                                            target_dur,
                                            &best.song,
                                            &raw_lrc,
                                            &query_tags,
                                            expected_lang,
                                            &expected_iso_lang,
                                        ) {
                                            song_cand = Some(MatchedLyrics {
                                                raw_lrc,
                                                duration: song_dur,
                                                provider: "kugou".to_string(),
                                                is_plain: false,
                                                format: LyricFormat::Lrc,
                                                secondary_lrc: None,
                                                is_reference_fallback: version_mismatch,
                                                matched_duration: matched_dur,
                                                matched_title: best.song,
                                                matched_artist: best.singer,
                                                match_score: final_score,
                                                title_sim: t_sim,
                                                artist_sim: a_sim.unwrap_or(0.0),
                                                ..Default::default()
                                            });
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        completion.record(decoded);
        if let Some(cand) = song_cand {
            if best_match
                .as_ref()
                .is_none_or(|cur| rank_cand(&cand) > rank_cand(cur))
            {
                let good_dur = target_dur
                    .is_none_or(|td| matched_dur.is_none_or(|d| (d - td).abs() <= 8.0));
                let decisive = cand.format == LyricFormat::Krc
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
mod tests {
    use super::*;

    #[test]
    fn test_krc_decrypt_with_miniz_oxide_and_checksum_validation() {
        let zlib_dynamic: &[u8] = &[
            0x78, 0x9c, 0x95, 0xd3, 0x31, 0x6a, 0xc3, 0x40, 0x10, 0x85, 0xe1, 0x7e, 0x4e, 0xa1,
            0x03, 0xa8, 0x98, 0x19, 0xed, 0x4a, 0x2b, 0x10, 0x01, 0xe3, 0x32, 0x95, 0x21, 0x24,
            0xc5, 0xe0, 0x42, 0x38, 0xa0, 0xa8, 0x88, 0x0d, 0xc6, 0x2e, 0x7c, 0x82, 0xb4, 0x3e,
            0x47, 0xba, 0xb4, 0x51, 0x91, 0x22, 0xb9, 0x88, 0x6e, 0x12, 0xa4, 0x5a, 0x4f, 0x30,
            0xe5, 0xee, 0xb2, 0xfb, 0xb1, 0xfc, 0x8c, 0x09, 0x33, 0xe7, 0xaa, 0xcc, 0xfb, 0x86,
            0xf3, 0xc0, 0x9c, 0xf3, 0xc3, 0xcb, 0xe9, 0xfc, 0xca, 0x9b, 0xac, 0x99, 0x56, 0x21,
            0x4e, 0x3b, 0x4f, 0xfd, 0xf8, 0xfd, 0x73, 0xec, 0x9e, 0xfb, 0x71, 0xf8, 0xb8, 0x70,
            0xd6, 0xa4, 0xc8, 0x79, 0x9c, 0x4f, 0xb6, 0xe3, 0xf0, 0x75, 0xd8, 0x5d, 0xdb, 0x63,
            0x97, 0x35, 0x32, 0x5d, 0x48, 0xf3, 0x13, 0x7f, 0xf7, 0xdf, 0xcf, 0xf7, 0xc7, 0xb7,
            0xeb, 0xad, 0x65, 0xb2, 0x22, 0x2e, 0x12, 0x82, 0x09, 0x71, 0x11, 0x42, 0x56, 0x2e,
            0xff, 0x42, 0x31, 0xa1, 0x2e, 0x42, 0xc9, 0xd2, 0xf2, 0x2f, 0x0a, 0x4c, 0x14, 0x2e,
            0xa2, 0x20, 0x13, 0x10, 0x23, 0x60, 0x23, 0xb8, 0x8c, 0x40, 0x26, 0xa0, 0x46, 0xc4,
            0x46, 0x74, 0x19, 0x91, 0x4c, 0x40, 0x8e, 0x12, 0x1b, 0xa5, 0xcb, 0x28, 0xc9, 0x04,
            0xf4, 0xa8, 0xb0, 0x51, 0xb9, 0x8c, 0x8a, 0x4c, 0x41, 0x8f, 0x84, 0x8d, 0xe4, 0x32,
            0x12, 0x99, 0x82, 0x1e, 0x35, 0x36, 0x6a, 0x97, 0x51, 0x93, 0x29, 0xe8, 0x21, 0x2b,
            0x53, 0x2e, 0xbe, 0x31, 0x17, 0x26, 0x53, 0x90, 0x44, 0xd6, 0x26, 0xdd, 0x39, 0xea,
            0xf2, 0x0f, 0x1e, 0x54, 0x79, 0xb2,
        ];
        const KRC_KEY: [u8; 16] = [
            0x40, 0x47, 0x61, 0x77, 0x5E, 0x32, 0x74, 0x47, 0x51, 0x36, 0x31, 0x2D, 0xCE, 0xD2,
            0x6E, 0x69,
        ];
        let mut fake_krc = b"krc1".to_vec();
        for (i, &b) in zlib_dynamic.iter().enumerate() {
            fake_krc.push(b ^ KRC_KEY[i % 16]);
        }
        let decrypted = decrypt_kugou_krc_bytes(&fake_krc).expect("KRC decrypt failed");
        assert!(decrypted.contains("TiếngViệt0"));
        assert!(decrypted.contains("ĐêmKhuya11"));

        // Corrupt last byte (Adler-32 checksum) -> miniz_oxide must reject it!
        *fake_krc.last_mut().unwrap() ^= 0xFF;
        assert!(decrypt_kugou_krc_bytes(&fake_krc).is_none());
    }
}

#[cfg(test)]
mod completion_tests {
    use super::*;
    #[test]
    fn kugou_download_error_body_cannot_be_treated_as_content() {
        let blocked: KgDownloadResp = serde_json::from_str(r#"{"status":429,"errcode":1,"content":"dGVzdA=="}"#).unwrap();
        assert!(blocked.valid_content().is_none());
        let valid: KgDownloadResp = serde_json::from_str(r#"{"status":200,"errcode":0,"content":"dGVzdA=="}"#).unwrap();
        assert_eq!(valid.valid_content().as_deref(), Some("dGVzdA=="));
        assert!(serde_json::from_str::<KgSearchResp>(r#"{"status":200}"#).is_err());
    }
}
