//! 2-Stage Canonical Song Identifier:
//! - Stage A (0 ms): Manual override -> YouTube Content ID -> Description credits & Keywords -> Smart Title Parser
//! - Stage B (~0.4-2.0s, free/no-auth, cached 30d): iTunes Search API (VN + global) & Deezer Search API

use crate::config::{fnv1a_hex, now_unix_secs, resolve_cache_dir};
use crate::logger;
use crate::providers::metadata::{
    default_provider_priority_for_lang, detect_script_lang, extract_description_credits,
    extract_keyword_clues, has_cjk_or_kana_or_hangul, infer_local_iso_lang, split_bilingual_pair,
    ResolvedTrack, ScriptLang, TrackContext,
};
use crate::providers::{
    artist_similarity, classify_version_kind, clean_artist_text, clean_single_text,
    detect_version_tags, generate_search_plan, has_explicit_original_marker, is_likely_reup_channel, normalize_metadata,
    token_similarity, version_tag_penalty, VersionKind, named_remix_descriptor, matches_named_remix,
};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::time::Duration;

const RESOLVE_CACHE_TTL_SECS: i64 = 30 * 24 * 3600; // 30 days
const RESOLVE_NEGATIVE_TTL_SECS: i64 = 30 * 60;
const CATALOG_TIMEOUT_MS: u64 = 2200;
const MAX_CATALOG_BODY_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CachedCatalogEntry {
    cached_at_unix: i64,
    found: bool,
    title: String,
    artist: String,
    album: String,
    duration: Option<f64>,
    source: String,
}

fn write_json_atomic(path: &std::path::Path, json: &str) {
    crate::config::write_file_atomic(path, json.as_bytes());
}

async fn load_json_cache_async<T>(prefix: &'static str, key: String) -> Option<T>
where
    T: for<'de> Deserialize<'de> + Send + 'static,
{
    tokio::task::spawn_blocking(move || {
        let path = resolve_cache_dir().join(format!("{prefix}_{}.json", fnv1a_hex(&key)));
        let raw = fs::read_to_string(path).ok()?;
        serde_json::from_str(&raw).ok()
    })
    .await
    .ok()
    .flatten()
}

async fn save_json_cache_async<T>(prefix: &'static str, key: String, value: T)
where
    T: Serialize + Send + 'static,
{
    let _ = tokio::task::spawn_blocking(move || {
        let path = resolve_cache_dir().join(format!("{prefix}_{}.json", fnv1a_hex(&key)));
        if let Ok(json) = serde_json::to_string(&value) {
            write_json_atomic(&path, &json);
        }
    })
    .await;
}

pub(crate) async fn read_response_text_bounded(
    mut res: reqwest::Response,
    max_bytes: usize,
) -> Result<String, String> {
    if let Some(len) = res.content_length() {
        if len > max_bytes as u64 {
            return Err(format!("Phản hồi HTTP vượt quá giới hạn ({max_bytes} bytes)"));
        }
    }
    let cap = res
        .content_length()
        .map(|l| (l as usize).min(max_bytes).min(64 * 1024))
        .unwrap_or(0);
    let mut out = Vec::with_capacity(cap);
    while let Some(chunk) = res
        .chunk()
        .await
        .map_err(|e| format!("Lỗi đọc luồng HTTP: {e}"))?
    {
        if out.len().saturating_add(chunk.len()) > max_bytes {
            return Err(format!("Phản hồi HTTP vượt quá giới hạn ({max_bytes} bytes)"));
        }
        out.extend_from_slice(&chunk);
    }
    String::from_utf8(out).map_err(|_| "Phản hồi HTTP không phải UTF-8 hợp lệ".to_string())
}

fn push_unique_hyp(list: &mut Vec<(String, String)>, t: String, a: String) {
    let tt = t.trim().to_string();
    let aa = a.trim().to_string();
    if tt.is_empty() {
        return;
    }
    let key = format!(
        "{}|{}",
        normalize_metadata(&tt),
        normalize_metadata(&aa)
    );
    if !list.iter().any(|(et, ea)| {
        format!(
            "{}|{}",
            normalize_metadata(et),
            normalize_metadata(ea)
        ) == key
    }) {
        list.push((tt, aa));
    }
}

fn build_remix_hyps(
    base_hyps: &[(String, String)],
    seeded_remix_hyps: &[(String, String)],
    query_tags: &HashSet<&'static str>,
) -> Vec<(String, String)> {
    if query_tags.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for h in seeded_remix_hyps {
        push_unique_hyp(&mut out, h.0.clone(), h.1.clone());
    }
    if let Some((bt, ba)) = base_hyps.first() {
        for preferred in [
            "vinahouse",
            "remix",
            "speed up",
            "slowed",
            "nightcore",
            "lofi",
            "acoustic",
            "live",
            "cover",
            "mashup",
        ] {
            if query_tags.contains(preferred) {
                let norm_t = normalize_metadata(bt);
                if !norm_t.contains(preferred) {
                    push_unique_hyp(&mut out, format!("{bt} {preferred}"), ba.clone());
                }
                break;
            }
        }
    }
    out
}

fn explicit_version(title: &str, artist: &str, tags: &HashSet<&'static str>) -> bool {
    !tags.is_empty() || has_explicit_original_marker(title) || has_explicit_original_marker(artist)
}

fn requested_remixer(title: &str, artist: &str, tags: &HashSet<&'static str>) -> Option<String> {
    tags.contains("remix")
        .then(|| named_remix_descriptor(title).or_else(|| named_remix_descriptor(artist)))
        .flatten()
}

/// Stage A (0 ms, local): builds the initial `ResolvedTrack` from manual overrides,
/// YouTube Content ID (`music_attribution`), structured description credits, keywords,
/// and the fixed smart title/artist parser.
pub fn resolve_local(ctx: &TrackContext) -> ResolvedTrack {
    let mut base_hyps: Vec<(String, String)> = Vec::new();

    // 0. User Manual Query Override (highest priority, 100% trusted)
    if let Some((ref ov_t, ref ov_a)) = ctx.manual_override {
        let tt = ov_t.trim().to_string();
        let aa = ov_a.trim().to_string();
        if !tt.is_empty() {
            // An explicit version in the manual query wins. An untagged title
            // correction must not erase a known remix on the playing video.
            let ov_plan = generate_search_plan(&tt, &aa);
            let use_override_version = explicit_version(&tt, &aa, &ov_plan.query_tags);
            let (query_tags, requested_remix, mut seeds) = if use_override_version {
                let name = requested_remixer(&tt, &aa, &ov_plan.query_tags);
                (ov_plan.query_tags, name, ov_plan.remix_hyps)
            } else {
                let mut tags = detect_version_tags(&ctx.title);
                tags.extend(detect_version_tags(&ctx.artist));
                let name = requested_remixer(&ctx.title, &ctx.artist, &tags);
                (tags, name, Vec::new())
            };
            if let Some(name) = requested_remix.as_deref() {
                // Preserve the exact named version on the corrected title, not
                // the stale upload title from which an inherited version came.
                let version_title = if matches_named_remix(&tt, name) {
                    tt.clone()
                } else {
                    format!("{tt} ({name} Remix)")
                };
                let mut named = vec![(version_title, aa.clone())];
                for (t, a) in seeds {
                    push_unique_hyp(&mut named, t, a);
                }
                seeds = named;
            }
            let version_kind = classify_version_kind(&query_tags);
            for v in split_bilingual_pair(&tt) {
                push_unique_hyp(&mut base_hyps, v, aa.clone());
            }
            push_unique_hyp(&mut base_hyps, tt.clone(), aa.clone());
            if !aa.is_empty() {
                push_unique_hyp(&mut base_hyps, tt.clone(), String::new());
            }
            let expected_lang = detect_script_lang(&tt);
            let expected_iso_lang = infer_local_iso_lang(&tt, expected_lang);
            let provider_priority = default_provider_priority_for_lang(expected_lang, version_kind);
            let remix_hyps = build_remix_hyps(&base_hyps, &seeds, &query_tags);
            return ResolvedTrack {
                canonical_title: tt,
                canonical_artist: aa.clone(),
                canonical_album: ctx.album.clone(),
                canonical_duration: if ctx.duration > 5.0 { Some(ctx.duration) } else { None },
                base_hyps,
                remix_hyps,
                requested_remix,
                query_tags,
                version_kind,
                expected_lang,
                expected_iso_lang,
                artist_trusted: !aa.is_empty(),
                resolve_source: "Sửa tay".to_string(),
                provider_priority,
            };
        }
    }

    let mut canonical_title = String::new();
    let mut canonical_artist = String::new();
    let mut canonical_album = ctx.album.clone();
    let mut artist_trusted = false;
    let mut resolve_source = "Tiêu đề".to_string();

    let plan = generate_search_plan(&ctx.title, &ctx.artist);
    // Content ID can describe a different track by the same artist. Different
    // scripts alone are not a contradiction (e.g. transliteration).
    let conflicting_pair = ctx.music_attribution.as_ref().and_then(|ma| {
        let attribution_title = clean_single_text(&ma.track);
        let attribution_artist = clean_artist_text(&ma.artist);
        let explicit_pair = ctx.title.contains(" - ") || ctx.title.contains(" – ") || ctx.title.contains(" — ");
        let comparable: Vec<_> = plan.base_hyps.iter().filter(|(t, a)| {
            !a.is_empty() && artist_similarity(a, &attribution_artist) >= 0.80
                && has_cjk_or_kana_or_hangul(t) == has_cjk_or_kana_or_hangul(&attribution_title)
        }).collect();
        if explicit_pair && !attribution_title.is_empty() && !comparable.is_empty()
            && comparable.iter().all(|(t, _)| token_similarity(t, &attribution_title) < 0.45) {
            comparable.first().map(|p| (*p).clone())
        } else { None }
    });
    if let Some((t, a)) = conflicting_pair.as_ref() {
        logger::log_info("Music attribution conflicts with explicit song/artist pair; keeping video identity");
        canonical_title = t.clone();
        canonical_artist = a.clone();
        artist_trusted = !a.is_empty();
        push_unique_hyp(&mut base_hyps, t.clone(), a.clone());
    }

    // 1. YouTube Official Content ID ("Music in this video")
    if let Some(ma) = ctx.music_attribution.as_ref().filter(|_| conflicting_pair.is_none()) {
        let ma_t = clean_single_text(&ma.track);
        let ma_a = clean_artist_text(&ma.artist);
        if !ma_t.is_empty() {
            canonical_title = ma_t.clone();
            canonical_artist = ma_a.clone();
            if !ma.album.trim().is_empty() {
                canonical_album = ma.album.trim().to_string();
            }
            artist_trusted = !ma_a.is_empty();
            resolve_source = "YouTube Music ID".to_string();
            for v in split_bilingual_pair(&ma.track) {
                push_unique_hyp(&mut base_hyps, v, ma_a.clone());
            }
            push_unique_hyp(&mut base_hyps, ma_t, ma_a);
        }
    }

    // 2. Description Structured Credits (`Bài hát:`, `Tên gốc:`, `Song:`, `Nguyên xướng:`, `歌名:`, `原唱:`, Topic `·`)
    let desc_pairs = ctx
        .description
        .as_deref()
        .map(extract_description_credits)
        .unwrap_or_default();
    if !desc_pairs.is_empty() {
        let desc_has_native = desc_pairs
            .iter()
            .any(|(t, _)| has_cjk_or_kana_or_hangul(t));
        let raw_has_native = has_cjk_or_kana_or_hangul(&ctx.title);
        if canonical_title.is_empty()
            || (desc_has_native && !raw_has_native && resolve_source == "Tiêu đề")
        {
            let best = desc_pairs
                .iter()
                .find(|(t, _)| has_cjk_or_kana_or_hangul(t))
                .or_else(|| desc_pairs.first())
                .cloned();
            if let Some((dt, da)) = best {
                canonical_title = dt;
                canonical_artist = da.clone();
                artist_trusted = !da.is_empty();
                resolve_source = "Mô tả video".to_string();
            }
        }
        for (dt, da) in desc_pairs {
            push_unique_hyp(&mut base_hyps, dt, da);
        }
    }

    // 3. YouTube Keywords (native-script tags hidden on Vietsub/re-up uploads!)
    let kw_clues = extract_keyword_clues(&ctx.keywords, &ctx.title);
    let native_kws: Vec<String> = kw_clues
        .iter()
        .filter(|k| has_cjk_or_kana_or_hangul(k))
        .cloned()
        .collect();
    if !native_kws.is_empty() {
        if native_kws.len() >= 2 {
            push_unique_hyp(&mut base_hyps, native_kws[0].clone(), native_kws[1].clone());
            push_unique_hyp(&mut base_hyps, native_kws[1].clone(), native_kws[0].clone());
        }
        for nk in native_kws.iter().take(2) {
            push_unique_hyp(&mut base_hyps, nk.clone(), String::new());
        }
        if canonical_title.is_empty() {
            canonical_title = native_kws[0].clone();
            if native_kws.len() >= 2 {
                canonical_artist = native_kws[1].clone();
            }
            resolve_source = "Từ khóa video".to_string();
        }
    }

    // 4. Smart Title/Artist Parser hypotheses
    for (ht, ha) in &plan.base_hyps {
        push_unique_hyp(&mut base_hyps, ht.clone(), ha.clone());
    }

    if canonical_title.is_empty() {
        if let Some((ht, ha)) = base_hyps.first() {
            canonical_title = ht.clone();
            canonical_artist = ha.clone();
            let clean_ch = clean_artist_text(&ctx.artist);
            artist_trusted = !ha.is_empty()
                && (!ctx.album.trim().is_empty()
                    || (!clean_ch.is_empty() && token_similarity(&clean_ch, ha) >= 0.45));
        } else {
            canonical_title = ctx.title.trim().to_string();
            canonical_artist = clean_artist_text(&ctx.artist);
        }
    }

    // Infer expected language: native title > description/keyword native > title script
    let expected_lang = {
        let ct_lang = detect_script_lang(&canonical_title);
        if ct_lang != ScriptLang::MixedOrUnknown {
            if ct_lang == ScriptLang::Vietnamese {
                if let Some((native_t, _)) = base_hyps
                    .iter()
                    .find(|(t, _)| has_cjk_or_kana_or_hangul(t))
                {
                    let nl = detect_script_lang(native_t);
                    if nl.is_cjk_family() {
                        nl
                    } else {
                        ct_lang
                    }
                } else {
                    ct_lang
                }
            } else {
                ct_lang
            }
        } else {
            detect_script_lang(&ctx.title)
        }
    };

    let expected_iso_lang = {
        let h = infer_local_iso_lang(&canonical_title, expected_lang);
        if !h.is_empty() {
            h
        } else {
            infer_local_iso_lang(&ctx.title, expected_lang)
        }
    };

    // Keep explicit video version evidence even when Content ID points to a
    // studio/alternate reference. Only use accepted attribution as version
    // evidence if the video itself did not specify a version.
    let attribution_version = ctx.music_attribution.as_ref().filter(|_| {
        resolve_source == "YouTube Music ID"
            && !explicit_version(&ctx.title, &ctx.artist, &plan.query_tags)
    });
    let (version_plan, version_title, version_artist) = if let Some(ma) = attribution_version {
        (generate_search_plan(&ma.track, &ma.artist), ma.track.as_str(), ma.artist.as_str())
    } else {
        (plan, ctx.title.as_str(), ctx.artist.as_str())
    };
    let requested_remix = requested_remixer(version_title, version_artist, &version_plan.query_tags);
    let provider_priority = default_provider_priority_for_lang(expected_lang, version_plan.version_kind);
    let remix_hyps = build_remix_hyps(&base_hyps, &version_plan.remix_hyps, &version_plan.query_tags);

    ResolvedTrack {
        canonical_title,
        canonical_artist,
        canonical_album,
        canonical_duration: if ctx.duration > 5.0 { Some(ctx.duration) } else { None },
        base_hyps,
        remix_hyps,
        requested_remix,
        query_tags: version_plan.query_tags,
        version_kind: version_plan.version_kind,
        expected_lang,
        expected_iso_lang,
        artist_trusted,
        resolve_source,
        provider_priority,
    }
}

/// Decides whether Stage B (free iTunes + Deezer catalog canonicalization) should run.
/// Skips Spotify/Apple Music tracks with trusted album metadata and YouTube Content ID / manual overrides.
pub fn should_query_catalog(ctx: &TrackContext, local: &ResolvedTrack) -> bool {
    if ctx.manual_override.is_some() || local.resolve_source == "YouTube Music ID" {
        return false;
    }
    if local.resolve_source == "Mô tả video" && local.artist_trusted {
        return false;
    }
    if !ctx.album.trim().is_empty() && local.artist_trusted && ctx.video_id.is_empty() {
        return false;
    }
    !local.artist_trusted
        || is_likely_reup_channel(&ctx.artist)
        || !ctx.video_id.is_empty()
        || local.canonical_artist.is_empty()
}

// ================================================================
// Stage B: Free Catalog Canonicalization (iTunes Search API + Deezer API)
// ================================================================

#[derive(Debug, Clone)]
struct CatalogCandidate {
    title: String,
    artist: String,
    album: String,
    duration: Option<f64>,
    source: &'static str,
}

#[derive(Deserialize)]
struct ItunesResp {
    results: Vec<ItunesItem>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ItunesItem {
    #[serde(default)]
    track_name: String,
    #[serde(default)]
    artist_name: String,
    #[serde(default)]
    collection_name: String,
    #[serde(default)]
    track_time_millis: Option<f64>,
}

#[derive(Deserialize)]
struct DeezerResp {
    data: Vec<DeezerItem>,
}

#[derive(Deserialize)]
struct DeezerItem {
    #[serde(default)]
    title: String,
    #[serde(default)]
    duration: f64,
    #[serde(default)]
    artist: Option<DeezerArtist>,
    #[serde(default)]
    album: Option<DeezerAlbum>,
}

#[derive(Deserialize)]
struct DeezerArtist {
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
struct DeezerAlbum {
    #[serde(default)]
    title: String,
}

type CatalogMetadata = (String, String, String, Option<f64>);

pub fn parse_itunes_candidates(json: &str) -> Option<Vec<CatalogMetadata>> {
    let Ok(parsed) = serde_json::from_str::<ItunesResp>(json) else {
        return None;
    };
    Some(parsed
        .results
        .into_iter()
        .filter(|it| !it.track_name.trim().is_empty() && !it.artist_name.trim().is_empty())
        .map(|it| {
            let dur = it
                .track_time_millis
                .map(|ms| ms / 1000.0)
                .filter(|&s| s > 5.0);
            (it.track_name, it.artist_name, it.collection_name, dur)
        })
        .collect())
}

pub fn parse_deezer_candidates(json: &str) -> Option<Vec<CatalogMetadata>> {
    let Ok(parsed) = serde_json::from_str::<DeezerResp>(json) else {
        return None;
    };
    Some(parsed
        .data
        .into_iter()
        .filter_map(|it| {
            let artist = it.artist?.name;
            if it.title.trim().is_empty() || artist.trim().is_empty() {
                return None;
            }
            let album = it.album.map(|a| a.title).unwrap_or_default();
            let dur = if it.duration > 5.0 {
                Some(it.duration)
            } else {
                None
            };
            Some((it.title, artist, album, dur))
        })
        .collect())
}

async fn fetch_itunes_search(
    client: reqwest::Client,
    term: String,
    country: Option<&'static str>,
) -> (bool, Vec<CatalogCandidate>) {
    let mut params = vec![
        ("term", term.as_str()),
        ("media", "music"),
        ("entity", "song"),
        ("limit", "6"),
    ];
    if let Some(c) = country {
        params.push(("country", c));
    }
    let Ok(res) = client
        .get("https://itunes.apple.com/search")
        .query(&params)
        .timeout(Duration::from_millis(CATALOG_TIMEOUT_MS))
        .send()
        .await
    else {
        return (false, Vec::new());
    };
    if !res.status().is_success() {
        return (false, Vec::new());
    }
    let Ok(txt) = read_response_text_bounded(res, MAX_CATALOG_BODY_BYTES).await else {
        return (false, Vec::new());
    };
    let Some(candidates) = parse_itunes_candidates(&txt) else { return (false, Vec::new()); };
    (
        true,
        candidates
            .into_iter()
            .map(|(title, artist, album, duration)| CatalogCandidate {
                title,
                artist,
                album,
                duration,
                source: "iTunes",
            })
            .collect(),
    )
}

pub(crate) fn deezer_json_has_error(json: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(json)
        .ok()
        .is_some_and(|v| v.get("error").is_some_and(|e| !e.is_null()))
}

async fn fetch_deezer_search(
    client: reqwest::Client,
    query: String,
) -> (bool, Vec<CatalogCandidate>) {
    let Ok(res) = client
        .get("https://api.deezer.com/search")
        .query(&[("q", query.as_str()), ("limit", "6")])
        .timeout(Duration::from_millis(CATALOG_TIMEOUT_MS))
        .send()
        .await
    else {
        return (false, Vec::new());
    };
    if !res.status().is_success() {
        return (false, Vec::new());
    }
    let Ok(txt) = read_response_text_bounded(res, MAX_CATALOG_BODY_BYTES).await else {
        return (false, Vec::new());
    };
    if deezer_json_has_error(&txt) {
        logger::log_warn("Deezer catalog quota/API error (skipping negative-cache mark)");
        return (false, Vec::new());
    }
    let Some(candidates) = parse_deezer_candidates(&txt) else { return (false, Vec::new()); };
    (
        true,
        candidates
            .into_iter()
            .map(|(title, artist, album, duration)| CatalogCandidate {
                title,
                artist,
                album,
                duration,
                source: "Deezer",
            })
            .collect(),
    )
}

fn score_catalog_candidate(
    cand: &CatalogCandidate,
    combined_context: &str,
    local: &ResolvedTrack,
    target_dur: Option<f64>,
) -> Option<f64> {
    if !super::version_candidate_compatible(&format!("{} | {}", cand.title, cand.album), &local.query_tags, false) { return None; }
    if local.requested_remix.as_deref().is_some_and(|name| !matches_named_remix(&format!("{} | {}", cand.title, cand.album), name)) {
        return None;
    }
    let cand_title_clean = clean_single_text(&cand.title);
    let cand_artist_clean = clean_artist_text(&cand.artist);
    if cand_title_clean.is_empty() || cand_artist_clean.is_empty() {
        return None;
    }

    let mut best_hyp_score = 0.0f64;
    let mut best_t_sim = 0.0f64;
    let mut best_a_sim = 0.0f64;
    for (ht, ha) in local.base_hyps.iter().take(4) {
        let ts = token_similarity(ht, &cand_title_clean);
        let asim = if ha.is_empty() {
            token_similarity(combined_context, &cand_artist_clean) * 0.75
        } else {
            artist_similarity(ha, &cand_artist_clean)
        };
        let sc = ts * 620.0 + asim * 360.0;
        if sc > best_hyp_score {
            best_hyp_score = sc;
            best_t_sim = ts;
            best_a_sim = asim;
        }
    }

    let cand_full = format!("{cand_title_clean} {cand_artist_clean}");
    let full_sim = token_similarity(combined_context, &cand_full);

    if best_t_sim < 0.52 && full_sim < 0.52 {
        return None;
    }

    let mut score = best_hyp_score.max(full_sim * 860.0);

    let artist_in_ctx = token_similarity(combined_context, &cand_artist_clean);
    if best_a_sim >= 0.55 || artist_in_ctx >= 0.35 {
        score += 180.0;
    } else if !local.canonical_artist.is_empty() && local.artist_trusted && best_a_sim < 0.20 {
        score -= 320.0;
    }

    if let (Some(cd), Some(td)) = (cand.duration, target_dur) {
        let delta = (cd - td).abs();
        if delta <= 3.0 {
            score += 240.0;
        } else if delta <= 10.0 {
            score += 110.0;
        } else if local.version_kind == VersionKind::Original && delta > 65.0 {
            score -= 280.0;
        }
    }

    score -= version_tag_penalty(&format!("{} | {}", cand.title, cand.album), &local.query_tags);

    if score >= 620.0 {
        Some(score)
    } else {
        None
    }
}

fn catalog_cache_key(title: &str, artist: &str, ctx: &TrackContext, local: &ResolvedTrack, country: Option<&str>) -> String {
    let mut tags: Vec<_> = local.query_tags.iter().copied().collect();
    tags.sort_unstable();
    let normalize = |s: &str| normalize_metadata(s).split_whitespace().collect::<Vec<_>>().join(" ");
    // Distinguish version, name, country and duration even if the canonical title is identical.
    format!("cat_v4|{}|{}|{:?}|{}|{}|{}|{}", normalize(title), normalize(artist),
        local.version_kind, tags.join(","), local.requested_remix.as_deref().unwrap_or(""),
        country.unwrap_or("global"), super::duration_bucket(ctx.duration))
}

fn catalog_entry_fresh(entry: &CachedCatalogEntry, now: i64) -> bool {
    let ttl = if entry.found { RESOLVE_CACHE_TTL_SECS } else { RESOLVE_NEGATIVE_TTL_SECS };
    now.saturating_sub(entry.cached_at_unix) < ttl
}

/// Runs Stage A (local) + optional Stage B (cached iTunes + Deezer catalog lookup) to produce
/// a richly canonicalized `ResolvedTrack` ready for multi-provider lyrics lookup.
pub async fn resolve_local_and_catalog(
    client: &reqwest::Client,
    ctx: &TrackContext,
    bypass_cache: bool,
) -> ResolvedTrack {
    let mut resolved = resolve_local(ctx);
    if !should_query_catalog(ctx, &resolved) {
        return resolved;
    }

    let (h0_t, h0_a) = (if !resolved.remix_hyps.is_empty() { &resolved.remix_hyps } else { &resolved.base_hyps })
        .first()
        .cloned()
        .unwrap_or_else(|| (resolved.canonical_title.clone(), resolved.canonical_artist.clone()));
    let term = if h0_a.is_empty() {
        h0_t.clone()
    } else {
        format!("{h0_t} {h0_a}")
    };
    if term.trim().chars().count() < 2 {
        return resolved;
    }

    let is_vn_context = resolved.expected_lang == ScriptLang::Vietnamese
        || detect_script_lang(&ctx.title) == ScriptLang::Vietnamese;
    let itunes_country = if is_vn_context { Some("VN") } else { None };
    let cache_key = catalog_cache_key(&h0_t, &h0_a, ctx, &resolved, itunes_country);

    if !bypass_cache {
        if let Some(entry) =
            load_json_cache_async::<CachedCatalogEntry>("cat", cache_key.clone()).await
        {
            if catalog_entry_fresh(&entry, now_unix_secs()) {
                if entry.found && !entry.title.is_empty() {
                    apply_catalog_match(
                        &mut resolved,
                        entry.title,
                        entry.artist,
                        entry.album,
                        entry.duration,
                        entry.source,
                    );
                }
                return resolved;
            }
        }
    }

    let mut cat_set: tokio::task::JoinSet<(bool, Vec<CatalogCandidate>)> =
        tokio::task::JoinSet::new();
    cat_set.spawn(fetch_itunes_search(
        client.clone(),
        term.clone(),
        itunes_country,
    ));
    cat_set.spawn(fetch_deezer_search(client.clone(), term.clone()));

    let mut completion = super::LookupCompletion::new();
    let mut all_cands: Vec<CatalogCandidate> = Vec::new();
    while let Some(res) = cat_set.join_next().await {
        if let Ok((ok, cands)) = res {
            completion.record(ok);
            all_cands.extend(cands);
        } else { completion.record(false); }
    }

    if all_cands.is_empty() && itunes_country.is_some() {
        let (gl_ok, gl_cands) = fetch_itunes_search(client.clone(), term.clone(), None).await;
        completion.record(gl_ok);
        all_cands = gl_cands;
    }

    let combined_ctx = format!(
        "{} {} {}",
        clean_single_text(&ctx.title),
        clean_artist_text(&ctx.artist),
        ctx.keywords
            .iter()
            .take(6)
            .cloned()
            .collect::<Vec<_>>()
            .join(" ")
    );
    let target_dur = if ctx.duration > 5.0 {
        Some(ctx.duration)
    } else {
        None
    };

    let best = all_cands
        .into_iter()
        .filter_map(|c| {
            score_catalog_candidate(&c, &combined_ctx, &resolved, target_dur).map(|sc| (c, sc))
        })
        .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));

    if let Some((cand, _)) = best {
        let clean_t = clean_single_text(&cand.title);
        let clean_a = clean_artist_text(&cand.artist);
        let final_t = if clean_t.is_empty() {
            cand.title.clone()
        } else {
            clean_t
        };
        let final_a = if clean_a.is_empty() {
            cand.artist.clone()
        } else {
            clean_a
        };
        save_json_cache_async(
            "cat",
            cache_key,
            CachedCatalogEntry {
                cached_at_unix: now_unix_secs(),
                found: true,
                title: final_t.clone(),
                artist: final_a.clone(),
                album: cand.album.clone(),
                duration: cand.duration,
                source: cand.source.to_string(),
            },
        )
        .await;
        apply_catalog_match(
            &mut resolved,
            final_t,
            final_a,
            cand.album,
            cand.duration,
            cand.source.to_string(),
        );
    } else if completion.is_complete() {
        save_json_cache_async(
            "cat",
            cache_key,
            CachedCatalogEntry {
                cached_at_unix: now_unix_secs(),
                found: false,
                title: String::new(),
                artist: String::new(),
                album: String::new(),
                duration: None,
                source: String::new(),
            },
        )
        .await;
    }

    resolved
}

fn apply_catalog_match(
    resolved: &mut ResolvedTrack,
    title: String,
    artist: String,
    album: String,
    duration: Option<f64>,
    source: String,
) {
    let mut new_hyps: Vec<(String, String)> = Vec::new();
    for v in split_bilingual_pair(&title) {
        push_unique_hyp(&mut new_hyps, v, artist.clone());
    }
    push_unique_hyp(&mut new_hyps, title.clone(), artist.clone());
    for (et, ea) in resolved.base_hyps.drain(..) {
        push_unique_hyp(&mut new_hyps, et, ea);
    }
    resolved.base_hyps = new_hyps;
    if !resolved.query_tags.is_empty() {
        // The catalog may correct spelling or artist. Rebuild a version-preserving canonical
        // hypothesis first, then retain the upload hypotheses as fallback.
        let mut version_title = title.clone();
        if let Some(name) = resolved.requested_remix.as_deref() {
            if !matches_named_remix(&version_title, name) {
                version_title.push_str(&format!(" ({name} remix)"));
            }
        }
        let existing = detect_version_tags(&version_title);
        let mut missing: Vec<_> = resolved.query_tags.difference(&existing).copied().collect();
        missing.sort_unstable();
        if !missing.is_empty() {
            version_title.push_str(&format!(" ({})", missing.join(" ")));
        }
        let mut seeds = vec![(version_title, artist.clone())];
        for (t, a) in std::mem::take(&mut resolved.remix_hyps) {
            push_unique_hyp(&mut seeds, t, a);
        }
        resolved.remix_hyps = build_remix_hyps(&resolved.base_hyps, &seeds, &resolved.query_tags);
    }
    resolved.canonical_title = title.clone();
    resolved.canonical_artist = artist.clone();
    if !album.trim().is_empty() {
        resolved.canonical_album = album;
    }
    if duration.is_some() {
        resolved.canonical_duration = duration;
    }
    resolved.artist_trusted = !artist.is_empty();
    resolved.resolve_source = source;
    let cat_lang = detect_script_lang(&title);
    if cat_lang != ScriptLang::MixedOrUnknown {
        resolved.expected_lang = cat_lang;
        let inferred_iso = infer_local_iso_lang(&title, cat_lang);
        if !inferred_iso.is_empty() {
            resolved.expected_iso_lang = inferred_iso;
        }
        resolved.provider_priority =
            default_provider_priority_for_lang(cat_lang, resolved.version_kind);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_title_beats_conflicting_same_artist_attribution() {
        let ctx = TrackContext {
            title: "[Lyrics+Vietsub] Cry For Me - Michita ft. Ami".into(),
            artist: "DREAMY".into(),
            video_id: "synthetic-video".into(),
            music_attribution: Some(crate::providers::metadata::MusicAttribution {
                track: "Ozora Crystal".into(), artist: "MiChita".into(), ..Default::default()
            }),
            ..Default::default()
        };
        let resolved = resolve_local(&ctx);
        assert_eq!(resolved.canonical_title.to_lowercase(), "cry for me");
        assert!(resolved.expected_iso_lang.is_empty());
        assert!(resolved.base_hyps.iter().all(|(t, _)| !t.eq_ignore_ascii_case("Ozora Crystal")));
        assert!(should_query_catalog(&ctx, &resolved));
    }

    #[test]
    fn named_remix_must_match_catalog_and_cache_identity() {
        let ctx = TrackContext {
            title: "Payphone - Maroon 5 | Vicetone Remix (Lyrics + Vietsub)".into(),
            artist: "Top Tik Tok".into(),
            ..Default::default()
        };
        let local = resolve_local(&ctx);
        assert_eq!(local.requested_remix.as_deref(), Some("vicetone"));
        assert!(local.remix_hyps[0].0.to_lowercase().contains("vicetone remix"));
        let mut cand = CatalogCandidate {
            title: "Payphone (Supreme Cuts Remix)".into(), artist: "Maroon 5".into(), album: String::new(), duration: Some(240.0), source: "test"
        };
        assert!(score_catalog_candidate(&cand, &ctx.title, &local, Some(240.0)).is_none());
        cand.title = "Payphone (Beta Vicetone Remix)".into();
        assert!(score_catalog_candidate(&cand, &ctx.title, &local, Some(240.0)).is_none());
        cand.title = "Payphone (Vicetone Remix)".into();
        assert!(score_catalog_candidate(&cand, &ctx.title, &local, Some(240.0)).is_some());
        assert!(crate::providers::conflicts_named_remix("Payphone (Supreme Cuts Remix)", local.requested_remix.as_deref()));
        assert!(!crate::providers::conflicts_named_remix("Payphone", local.requested_remix.as_deref()));
        assert_ne!(crate::providers::track_signature(&ctx.title, &ctx.artist), crate::providers::track_signature("Payphone - Maroon 5 | Supreme Cuts Remix", &ctx.artist));
    }

    #[test]
    fn test_deezer_error_json_detected() {
        assert!(deezer_json_has_error(
            r#"{"error":{"type":"Exception","message":"Quota limit exceeded","code":4}}"#
        ));
        assert!(!deezer_json_has_error(r#"{"data":[]}"#));
    }

    #[test]
    fn catalog_version_and_named_remix_keys_are_isolated() {
        let make = |title: &str| {
            let ctx = TrackContext { title: title.into(), artist: "Demo Artist".into(), duration: 180.0, ..Default::default() };
            let local = resolve_local(&ctx);
            // Deliberately use IDENTICAL query terms: only the requested version differs.
            let key = catalog_cache_key("Demo Song", "Demo Artist", &ctx, &local, None);
            (ctx, local, key)
        };
        let (ctx, original, k0) = make("Demo Song");
        let (_, acoustic, ka) = make("Demo Song (Acoustic)");
        let (_, remix, kr) = make("Demo Song (Remix)");
        let (_, speed, ks) = make("Demo Song (Speed Up)");
        let (_, _, kx) = make("Demo Song (Alpha Remix)");
        let (_, _, ky) = make("Demo Song (Beta Remix)");
        assert_eq!([&k0, &ka, &kr, &ks, &kx, &ky].into_iter().collect::<HashSet<_>>().len(), 6);
        assert!(k0.starts_with("cat_v4|"));
        assert_ne!(fnv1a_hex(&k0), fnv1a_hex(&k0.replacen("cat_v4|", "cat_v3|", 1)));
        assert_ne!(fnv1a_hex(&k0), fnv1a_hex("cat_v2|demo song demo artist|12"));
        assert_ne!(k0, catalog_cache_key("Demo Song", "Demo Artist", &ctx, &original, Some("VN")));
        let mut cand = CatalogCandidate { title: "Demo Song (Acoustic)".into(), artist: "Demo Artist".into(), album: String::new(), duration: Some(180.0), source: "fixture" };
        assert!(score_catalog_candidate(&cand, "Demo Song Demo Artist", &original, Some(180.0)).is_none());
        assert!(score_catalog_candidate(&cand, "Demo Song Demo Artist", &acoustic, Some(180.0)).is_some());
        assert!(score_catalog_candidate(&cand, "Demo Song Demo Artist", &remix, Some(180.0)).is_none());
        cand.title = "Demo Song".into();
        assert!(score_catalog_candidate(&cand, "Demo Song Demo Artist", &acoustic, Some(180.0)).is_none());
        assert!(score_catalog_candidate(&cand, "Demo Song Demo Artist", &speed, Some(180.0)).is_none());
        assert!(score_catalog_candidate(&cand, "Demo Song Demo Artist", &original, Some(180.0)).is_some());
    }

    #[test]
    fn catalog_malformed_or_degraded_search_cannot_prove_a_negative() {
        assert!(parse_itunes_candidates("<html>blocked</html>").is_none());
        assert!(parse_itunes_candidates(r#"{"error":"rate limit"}"#).is_none());
        assert!(parse_deezer_candidates(r#"{"error":{"code":4}}"#).is_none());
        assert!(parse_itunes_candidates(r#"{"results":[]}"#).unwrap().is_empty());
        assert!(parse_deezer_candidates(r#"{"data":[]}"#).unwrap().is_empty());
        let mut attempt = super::super::LookupCompletion::new();
        attempt.record(true); // iTunes VN genuine empty result
        attempt.record(false); // Deezer timeout
        attempt.record(false); // global iTunes HTTP 429
        assert!(!attempt.is_complete());
        let mut retry = super::super::LookupCompletion::new();
        retry.record(true);
        retry.record(true);
        assert!(retry.is_complete());
        let mut entry = CachedCatalogEntry { cached_at_unix: 1000, found: false, title: String::new(), artist: String::new(), album: String::new(), duration: None, source: String::new() };
        assert!(catalog_entry_fresh(&entry, 1000 + RESOLVE_NEGATIVE_TTL_SECS - 1));
        assert!(!catalog_entry_fresh(&entry, 1000 + RESOLVE_NEGATIVE_TTL_SECS));
        entry.found = true;
        assert!(catalog_entry_fresh(&entry, 1000 + RESOLVE_NEGATIVE_TTL_SECS));
        assert!(!catalog_entry_fresh(&entry, 1000 + RESOLVE_CACHE_TTL_SECS));
    }


    #[test]
    fn catalog_match_rebuilds_named_version_hypotheses() {
        let ctx = TrackContext { title: "Demo Song (Alpha Remix)".into(), artist: "Unverified Artist".into(), ..Default::default() };
        let mut resolved = resolve_local(&ctx);
        assert_eq!(resolved.requested_remix.as_deref(), Some("alpha"));
        apply_catalog_match(&mut resolved, "Canonical Song".into(), "Canonical Artist".into(), String::new(), Some(180.0), "fixture".into());
        assert_eq!(resolved.remix_hyps[0].1, "Canonical Artist");
        assert!(resolved.remix_hyps[0].0.starts_with("Canonical Song"));
        assert!(matches_named_remix(&resolved.remix_hyps[0].0, "alpha"));
        assert!(resolved.remix_hyps.iter().any(|(t, _)| t.contains("Demo Song")));
    }

}
