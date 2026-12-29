//! 3-Stage Canonical Song Identifier & AI Provider Router:
//! - Stage A (0 ms): Manual override -> YouTube Content ID -> Description credits & Keywords -> Smart Title Parser
//! - Stage B (~0.4-2.0s, free/no-auth, cached 30d): iTunes Search API (VN + global) & Deezer Search API
//! - Stage C (optional, cached 30d): AI Metadata Extractor & Provider Router (Gemini / OpenAI-compatible / Ollama)
//!   plus AI 1-hour Compilation Tracklist Extractor (`POST /ai-tracklist`)

use crate::bridge_http::{
    AiModelsRequest, AiModelsResponse, AiTracklistItem, AiTracklistRequest, AiTracklistResponse,
};
use crate::config::{fnv1a_hex, is_local_ai_url, resolve_cache_dir, AiConfig, AiProvider};
use crate::logger;
use crate::providers::metadata::{
    default_provider_priority_for_lang, detect_script_lang, extract_description_credits,
    extract_keyword_clues, has_cjk_or_kana_or_hangul, infer_local_iso_lang, normalize_iso_lang,
    split_bilingual_pair, ProviderId, ResolvedTrack, ScriptLang, TrackContext,
};
use crate::providers::{
    artist_similarity, classify_version_kind, clean_artist_text, clean_single_text,
    detect_version_tags, generate_search_plan, is_likely_reup_channel, strip_vietnamese_diacritics,
    token_similarity, version_tag_penalty, VersionKind,
};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::time::Duration;

const RESOLVE_CACHE_TTL_SECS: i64 = 30 * 24 * 3600; // 30 days
const CATALOG_TIMEOUT_MS: u64 = 2200;
const THUMBNAIL_TIMEOUT_MS: u64 = 2200;
const MAX_THUMBNAIL_BYTES: usize = 350 * 1024;
const MAX_INLINE_FRAME_B64_CHARS: usize = 240_000;
const AI_SINGLE_TIMEOUT_MS: u64 = 6500;
const AI_VISION_TIMEOUT_MS: u64 = 10500;
const AI_TRACKLIST_TIMEOUT_MS: u64 = 13500;

#[derive(Debug, Clone)]
pub struct AiImagePart {
    pub mime_type: &'static str,
    pub base64_data: String,
    pub label: &'static str,
}

/// Returns true ONLY for YouTube (including YouTube Music & browser YouTube) and SoundCloud
/// (SoundCloud app/web or browser SMTC sessions with no album metadata like SoundCloud web),
/// so Spotify / Apple Music / local media players skip upfront AI and stay instant!
pub fn is_youtube_or_soundcloud_track(ctx: &TrackContext) -> bool {
    if !ctx.video_id.is_empty() && !ctx.video_id.starts_with("tts:") {
        return true;
    }
    let site = ctx.source_site.trim().to_ascii_lowercase();
    if site.contains("youtube") || site.contains("soundcloud") {
        return true;
    }
    let artist_low = ctx.artist.trim().to_ascii_lowercase();
    let album_low = ctx.album.trim().to_ascii_lowercase();
    if artist_low.contains("soundcloud")
        || album_low.contains("soundcloud")
        || artist_low.contains("youtube")
    {
        return true;
    }
    // Browser SMTC (Chrome/Edge/Firefox/Brave/Opera/Vivaldi) playing SoundCloud web or YouTube
    // without extension typically has an empty album field (unlike Spotify Web / Apple Music Web).
    let is_browser = site.contains("chrome")
        || site.contains("msedge")
        || site.contains("edge")
        || site.contains("firefox")
        || site.contains("brave")
        || site.contains("opera")
        || site.contains("vivaldi");
    is_browser && ctx.album.trim().is_empty()
}

/// Determines whether the configured AI provider + model is expected to accept multimodal images.
/// Text-only models (e.g. DeepSeek, Groq Llama 3.3, text Ollama models) skip image upload upfront,
/// while unknown OpenAI-compatible endpoints still have automatic HTTP 400/422 text-only fallback!
pub fn model_likely_supports_vision(ai_cfg: &AiConfig) -> bool {
    match ai_cfg.provider {
        AiProvider::Disabled => false,
        AiProvider::Gemini => true,
        AiProvider::OpenAiCompatible => {
            let base = ai_cfg.base_url.trim().to_ascii_lowercase();
            let model = ai_cfg.effective_model().to_ascii_lowercase();
            if base.contains("deepseek.com") || model.contains("deepseek") {
                return false;
            }
            if base.contains("groq.com") {
                return model.contains("llama-4")
                    || model.contains("vision")
                    || model.contains("scout")
                    || model.contains("maverick");
            }
            if is_local_ai_url(&base) {
                return model.contains("gemma3")
                    || model.contains("gemma-3")
                    || model.contains("-vl")
                    || model.contains("vl:")
                    || model.contains("llava")
                    || model.contains("vision")
                    || model.contains("minicpm-v")
                    || model.contains("moondream")
                    || model.contains("bakllava")
                    || model.contains("llama4");
            }
            if base.contains("openrouter.ai") {
                return model.contains("gemini")
                    || model.contains("gpt-4o")
                    || model.contains("gpt-4.1")
                    || model.contains("gpt-5")
                    || model.contains("claude")
                    || model.contains("llama-4")
                    || model.contains("vision")
                    || model.contains("-vl")
                    || model.contains("gemma-3")
                    || model.contains("pixtral");
            }
            if base.contains("api.openai.com") {
                return model.contains("gpt-4o")
                    || model.contains("gpt-4.1")
                    || model.contains("gpt-5")
                    || model.starts_with("o3")
                    || model.starts_with("o4");
            }
            // Custom OpenAI-compatible endpoints: try vision if model name suggests it, else text
            model.contains("vision")
                || model.contains("-vl")
                || model.contains("vl")
                || model.contains("gemini")
                || model.contains("gpt-4")
                || model.contains("gpt-5")
                || model.contains("claude")
                || model.contains("gemma3")
                || model.contains("gemma-3")
                || model.contains("llama-4")
                || model.contains("llava")
        }
    }
}

fn extract_clean_yt_video_id(raw_video_id: &str) -> Option<&str> {
    let clean = raw_video_id
        .strip_prefix("yttrk:")
        .and_then(|rest| rest.split(':').next())
        .unwrap_or(raw_video_id)
        .trim();
    if clean.len() == 11
        && clean
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        Some(clean)
    } else {
        None
    }
}

fn is_allowed_thumbnail_url(url: &str) -> bool {
    let low = url.trim().to_ascii_lowercase();
    low.starts_with("https://i.ytimg.com/")
        || low.starts_with("https://i9.ytimg.com/")
        || low.starts_with("https://img.youtube.com/")
        || low.starts_with("https://lh3.googleusercontent.com/")
}

fn detect_image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        Some("image/jpeg")
    } else if bytes.len() >= 8 && &bytes[0..8] == b"\x89PNG\r\n\x1a\n" {
        Some("image/png")
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

/// Sanitizes an inline data-URI or raw base64 image frame and returns `(mime_type, clean_b64)`.
pub fn sanitize_inline_image_b64(raw: &str) -> Option<(&'static str, String)> {
    let trimmed = raw.trim();
    let (prefix_mime, payload) = if let Some(p) = trimmed
        .strip_prefix("data:image/jpeg;base64,")
        .or_else(|| trimmed.strip_prefix("data:image/jpg;base64,"))
    {
        (Some("image/jpeg"), p.trim())
    } else if let Some(p) = trimmed.strip_prefix("data:image/png;base64,") {
        (Some("image/png"), p.trim())
    } else if let Some(p) = trimmed.strip_prefix("data:image/webp;base64,") {
        (Some("image/webp"), p.trim())
    } else {
        (None, trimmed)
    };
    if payload.len() < 128 || payload.len() > MAX_INLINE_FRAME_B64_CHARS {
        return None;
    }
    if !payload
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=' | b'-' | b'_'))
    {
        return None;
    }
    let detected_mime = base64::engine::general_purpose::STANDARD
        .decode(&payload[..payload.len().min(32)])
        .ok()
        .and_then(|hdr| detect_image_mime(&hdr));
    let mime = detected_mime.or(prefix_mime).unwrap_or("image/jpeg");
    Some((mime, payload.to_string()))
}

#[cfg(test)]
pub fn sanitize_inline_jpeg_b64(raw: &str) -> Option<String> {
    sanitize_inline_image_b64(raw).map(|(_, b64)| b64)
}

async fn fetch_youtube_thumbnail_image(
    client: &reqwest::Client,
    ctx: &TrackContext,
) -> Option<AiImagePart> {
    let mut urls: Vec<String> = Vec::new();
    if let Some(ref u) = ctx.thumbnail_url {
        let trimmed = u.trim();
        if is_allowed_thumbnail_url(trimmed) {
            urls.push(trimmed.to_string());
        }
    }
    if let Some(vid) = extract_clean_yt_video_id(&ctx.video_id) {
        let hq720 = format!("https://i.ytimg.com/vi/{vid}/hq720.jpg");
        let hqdef = format!("https://i.ytimg.com/vi/{vid}/hqdefault.jpg");
        if !urls.iter().any(|x| x == &hq720) {
            urls.push(hq720);
        }
        if !urls.iter().any(|x| x == &hqdef) {
            urls.push(hqdef);
        }
    }

    for url in urls.into_iter().take(3) {
        let Ok(res) = client
            .get(&url)
            .timeout(Duration::from_millis(THUMBNAIL_TIMEOUT_MS))
            .send()
            .await
        else {
            continue;
        };
        if !res.status().is_success() {
            continue;
        }
        let Ok(bytes) = read_response_bytes_bounded(res, MAX_THUMBNAIL_BYTES).await else {
            continue;
        };
        if bytes.len() < 512 {
            continue;
        }
        let Some(mime_type) = detect_image_mime(&bytes) else {
            continue;
        };
        let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
        return Some(AiImagePart {
            mime_type,
            base64_data: b64,
            label: "YouTube Thumbnail (cover art)",
        });
    }
    None
}

use crate::config::now_unix_secs;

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

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiSongIdentity {
    #[serde(default = "default_true")]
    pub is_music: bool,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub artist: String,
    #[serde(default, alias = "alt_titles")]
    pub alt_titles: Vec<String>,
    #[serde(default, alias = "search_keywords")]
    pub search_keywords: Vec<String>,
    #[serde(default)]
    pub language: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub providers: Vec<String>,
    #[serde(default)]
    pub reason: String,
    #[serde(default, alias = "ocr_text")]
    pub ocr_text: String,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CachedAiSongEntry {
    cached_at_unix: i64,
    identity: AiSongIdentity,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CachedAiTracklistEntry {
    cached_at_unix: i64,
    is_compilation: bool,
    tracks: Vec<AiTracklistItem>,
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

fn push_unique_hyp(list: &mut Vec<(String, String)>, t: String, a: String) {
    let tt = t.trim().to_string();
    let aa = a.trim().to_string();
    if tt.is_empty() {
        return;
    }
    let key = format!(
        "{}|{}",
        strip_vietnamese_diacritics(&tt),
        strip_vietnamese_diacritics(&aa)
    );
    if !list.iter().any(|(et, ea)| {
        format!(
            "{}|{}",
            strip_vietnamese_diacritics(et),
            strip_vietnamese_diacritics(ea)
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
                let norm_t = strip_vietnamese_diacritics(bt);
                if !norm_t.contains(preferred) {
                    push_unique_hyp(&mut out, format!("{bt} {preferred}"), ba.clone());
                }
                break;
            }
        }
    }
    out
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
            let query_tags = detect_version_tags(&format!("{} {}", ctx.title, ctx.artist));
            let version_kind = classify_version_kind(&query_tags);
            for v in split_bilingual_pair(&tt) {
                push_unique_hyp(&mut base_hyps, v, aa.clone());
            }
            push_unique_hyp(&mut base_hyps, tt.clone(), aa.clone());
            if !aa.is_empty() {
                push_unique_hyp(&mut base_hyps, tt.clone(), String::new());
            }
            let expected_lang = ctx
                .preferred_language
                .unwrap_or_else(|| detect_script_lang(&tt));
            let expected_iso_lang = ctx
                .preferred_iso_lang
                .as_deref()
                .map(normalize_iso_lang)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| infer_local_iso_lang(&tt, expected_lang));
            let provider_priority = if !ctx.preferred_providers.is_empty() {
                ctx.preferred_providers.clone()
            } else {
                default_provider_priority_for_lang(expected_lang, version_kind)
            };
            let ov_plan = generate_search_plan(&tt, "");
            let remix_hyps = build_remix_hyps(&base_hyps, &ov_plan.remix_hyps, &query_tags);
            return ResolvedTrack {
                canonical_title: tt,
                canonical_artist: aa.clone(),
                canonical_album: ctx.album.clone(),
                canonical_duration: if ctx.duration > 5.0 { Some(ctx.duration) } else { None },
                base_hyps,
                remix_hyps,
                search_keywords: ctx.search_keywords.clone(),
                query_tags,
                version_kind,
                expected_lang,
                expected_iso_lang,
                artist_trusted: !aa.is_empty(),
                resolve_source: "Sửa tay".to_string(),
                provider_priority,
                ai_reason: String::new(),
                ai_ocr_text: String::new(),
                ai_directed: false,
                is_non_music: false,
            };
        }
    }

    let mut canonical_title = String::new();
    let mut canonical_artist = String::new();
    let mut canonical_album = ctx.album.clone();
    let mut artist_trusted = false;
    let mut resolve_source = "Tiêu đề".to_string();

    // 1. YouTube Official Content ID ("Music in this video") — audio-fingerprinted truth!
    if let Some(ref ma) = ctx.music_attribution {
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
        if canonical_title.is_empty() || (desc_has_native && !raw_has_native && resolve_source == "Tiêu đề") {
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
        // Pair first 2 native keywords together (often [song_name, artist_name]) and individually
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
    let plan = generate_search_plan(&ctx.title, &ctx.artist);
    for (ht, ha) in &plan.base_hyps {
        push_unique_hyp(&mut base_hyps, ht.clone(), ha.clone());
    }

    if canonical_title.is_empty() {
        if let Some((ht, ha)) = base_hyps.first() {
            canonical_title = ht.clone();
            canonical_artist = ha.clone();
            // Trust artist when SMTC gave an album or clean non-reup artist without separator ambiguity
            let clean_ch = clean_artist_text(&ctx.artist);
            artist_trusted = !ha.is_empty()
                && (!ctx.album.trim().is_empty()
                    || (!clean_ch.is_empty() && token_similarity(&clean_ch, ha) >= 0.45));
        } else {
            canonical_title = ctx.title.trim().to_string();
            canonical_artist = clean_artist_text(&ctx.artist);
        }
    }

    // Infer expected language: explicit preferred_language > native title > description/keyword native > title script
    let expected_lang = ctx.preferred_language.unwrap_or_else(|| {
        let ct_lang = detect_script_lang(&canonical_title);
        if ct_lang != ScriptLang::MixedOrUnknown {
            // If video title is Vietnamese Vietsub but we extracted a CJK/Kana/Hangul hypothesis, prefer that native script!
            if ct_lang == ScriptLang::Vietnamese {
                if let Some((native_t, _)) = base_hyps
                    .iter()
                    .find(|(t, _)| has_cjk_or_kana_or_hangul(t))
                {
                    let nl = detect_script_lang(native_t);
                    if nl.is_cjk_family() {
                        return nl;
                    }
                }
            }
            ct_lang
        } else {
            detect_script_lang(&ctx.title)
        }
    });

    let expected_iso_lang = ctx
        .preferred_iso_lang
        .as_deref()
        .map(normalize_iso_lang)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| {
            let h = infer_local_iso_lang(&canonical_title, expected_lang);
            if !h.is_empty() {
                h
            } else {
                infer_local_iso_lang(&ctx.title, expected_lang)
            }
        });

    let provider_priority = if !ctx.preferred_providers.is_empty() {
        ctx.preferred_providers.clone()
    } else {
        default_provider_priority_for_lang(expected_lang, plan.version_kind)
    };

    let remix_hyps = build_remix_hyps(&base_hyps, &plan.remix_hyps, &plan.query_tags);
    let ai_directed = !ctx.preferred_providers.is_empty() && !ctx.search_keywords.is_empty();

    ResolvedTrack {
        canonical_title,
        canonical_artist,
        canonical_album,
        canonical_duration: if ctx.duration > 5.0 { Some(ctx.duration) } else { None },
        base_hyps,
        remix_hyps,
        search_keywords: ctx.search_keywords.clone(),
        query_tags: plan.query_tags,
        version_kind: plan.version_kind,
        expected_lang,
        expected_iso_lang,
        artist_trusted,
        resolve_source,
        provider_priority,
        ai_reason: String::new(),
        ai_ocr_text: String::new(),
        ai_directed,
        is_non_music: false,
    }
}

/// Decides whether Stage B (free iTunes + Deezer catalog canonicalization) should run.
/// Skips Spotify/Apple Music tracks with trusted album metadata and YouTube Content ID / manual overrides.
pub fn should_query_catalog(ctx: &TrackContext, local: &ResolvedTrack) -> bool {
    if ctx.manual_override.is_some() || ctx.music_attribution.is_some() {
        return false;
    }
    if local.resolve_source == "Mô tả video" && local.artist_trusted {
        return false;
    }
    // Clean SMTC from Spotify / Apple Music already has canonical album + artist
    if !ctx.album.trim().is_empty() && local.artist_trusted && ctx.video_id.is_empty() {
        return false;
    }
    // Messy YouTube titles, re-up channels, unaccented titles, missing artists, or ambiguous `A - B` -> resolve!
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
    #[serde(default)]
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
    #[serde(default)]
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

pub fn parse_itunes_candidates(json: &str) -> Vec<(String, String, String, Option<f64>)> {
    let Ok(parsed) = serde_json::from_str::<ItunesResp>(json) else {
        return Vec::new();
    };
    parsed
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
        .collect()
}

pub fn parse_deezer_candidates(json: &str) -> Vec<(String, String, String, Option<f64>)> {
    let Ok(parsed) = serde_json::from_str::<DeezerResp>(json) else {
        return Vec::new();
    };
    parsed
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
        .collect()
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
    (
        true,
        parse_itunes_candidates(&txt)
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
    // Deezer returns HTTP 200 with `{"error":{"type":"Exception","code":4,"message":"Quota limit exceeded"}}`
    if deezer_json_has_error(&txt) {
        logger::log_warn("Deezer catalog quota/API error (skipping negative-cache mark)");
        return (false, Vec::new());
    }
    (
        true,
        parse_deezer_candidates(&txt)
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
    let cand_title_clean = clean_single_text(&cand.title);
    let cand_artist_clean = clean_artist_text(&cand.artist);
    if cand_title_clean.is_empty() || cand_artist_clean.is_empty() {
        return None;
    }

    // Score candidate against BOTH parsed hypotheses AND the full combined raw text
    // (critical when raw title had swapped `Artist - Title` on a re-up channel!)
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

    // Also measure combined bag-of-tokens match (`title + artist` against raw context)
    let cand_full = format!("{cand_title_clean} {cand_artist_clean}");
    let full_sim = token_similarity(combined_context, &cand_full);

    // Must meaningfully match the song title AND have at least some signal against the overall context
    if best_t_sim < 0.52 && full_sim < 0.52 {
        return None;
    }

    let mut score = best_hyp_score.max(full_sim * 860.0);

    // Strong artist verification bonus when artist also appears in title/channel/description
    let artist_in_ctx = token_similarity(combined_context, &cand_artist_clean);
    if best_a_sim >= 0.55 || artist_in_ctx >= 0.35 {
        score += 180.0;
    } else if !local.canonical_artist.is_empty() && local.artist_trusted && best_a_sim < 0.20 {
        score -= 320.0;
    }

    // Duration verification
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

    score -= version_tag_penalty(&format!("{} {}", cand.title, cand.album), &local.query_tags);

    // Strict confidence floor so catalog never overwrites a real song with an unrelated hit
    if score >= 620.0 {
        Some(score)
    } else {
        None
    }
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

    // Build free-text search term combining cleanest title + artist (works regardless of Artist-Title order!)
    let (h0_t, h0_a) = resolved
        .base_hyps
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

    let cache_key = format!(
        "cat_v1|{}|{}",
        strip_vietnamese_diacritics(&term),
        if ctx.duration > 5.0 {
            (ctx.duration / 15.0).round() as i32
        } else {
            0
        }
    );

    if !bypass_cache {
        if let Some(entry) =
            load_json_cache_async::<CachedCatalogEntry>("cat", cache_key.clone()).await
        {
            if now_unix_secs() - entry.cached_at_unix < RESOLVE_CACHE_TTL_SECS {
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

    let is_vn_context = resolved.expected_lang == ScriptLang::Vietnamese
        || detect_script_lang(&ctx.title) == ScriptLang::Vietnamese;
    let itunes_country = if is_vn_context { Some("VN") } else { None };

    // Use JoinSet (instead of detached tokio::spawn) so aborting on song change cancels both catalog queries!
    let mut cat_set: tokio::task::JoinSet<(bool, Vec<CatalogCandidate>)> =
        tokio::task::JoinSet::new();
    cat_set.spawn(fetch_itunes_search(
        client.clone(),
        term.clone(),
        itunes_country,
    ));
    cat_set.spawn(fetch_deezer_search(client.clone(), term.clone()));

    let mut any_catalog_network_ok = false;
    let mut all_cands: Vec<CatalogCandidate> = Vec::new();
    while let Some(res) = cat_set.join_next().await {
        if let Ok((ok, cands)) = res {
            any_catalog_network_ok |= ok;
            all_cands.extend(cands);
        }
    }

    // If VN storefront returned empty for an international track with Vietnamese surrounding text, try global iTunes
    if all_cands.is_empty() && itunes_country.is_some() {
        let (gl_ok, gl_cands) = fetch_itunes_search(client.clone(), term.clone(), None).await;
        any_catalog_network_ok |= gl_ok;
        all_cands = gl_cands;
    }

    let combined_ctx = format!(
        "{} {} {}",
        clean_single_text(&ctx.title),
        clean_artist_text(&ctx.artist),
        ctx.keywords.iter().take(6).cloned().collect::<Vec<_>>().join(" ")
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
    } else if any_catalog_network_ok {
        // Only write negative 30-day catalog cache when at least one catalog API actually responded cleanly!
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
    // Prepend canonical catalog `(title, artist)` at index 0 while preserving original hypotheses as fallbacks
    let mut new_hyps: Vec<(String, String)> = Vec::new();
    for v in split_bilingual_pair(&title) {
        push_unique_hyp(&mut new_hyps, v, artist.clone());
    }
    push_unique_hyp(&mut new_hyps, title.clone(), artist.clone());
    for (et, ea) in resolved.base_hyps.drain(..) {
        push_unique_hyp(&mut new_hyps, et, ea);
    }
    resolved.base_hyps = new_hyps;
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

// ================================================================
// Stage C: Optional AI Song Identifier, Provider Router & 1-Hour Tracklist Extractor
// ================================================================

/// Extracts a raw JSON object string from LLM output (handles markdown fences ```` ```json ... ``` ````).
pub fn extract_json_object(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    let start = trimmed.find('{')?;
    let end = trimmed.rfind('}')?;
    if end >= start {
        Some(&trimmed[start..=end])
    } else {
        None
    }
}

#[derive(Deserialize)]
struct GeminiResp {
    #[serde(default)]
    candidates: Vec<GeminiCandidate>,
}
#[derive(Deserialize)]
struct GeminiCandidate {
    content: Option<GeminiContent>,
}
#[derive(Deserialize)]
struct GeminiContent {
    #[serde(default)]
    parts: Vec<GeminiPart>,
}
#[derive(Deserialize)]
struct GeminiPart {
    text: Option<String>,
}

#[derive(Deserialize)]
struct OpenAiResp {
    #[serde(default)]
    choices: Vec<OpenAiChoice>,
}
#[derive(Deserialize)]
struct OpenAiChoice {
    message: Option<OpenAiMsg>,
}
#[derive(Deserialize)]
struct OpenAiMsg {
    content: Option<String>,
}

pub fn parse_gemini_text_response(raw_json: &str) -> Option<String> {
    let parsed: GeminiResp = serde_json::from_str(raw_json).ok()?;
    parsed
        .candidates
        .into_iter()
        .next()?
        .content?
        .parts
        .into_iter()
        .find_map(|p| p.text)
}

pub fn parse_openai_text_response(raw_json: &str) -> Option<String> {
    let parsed: OpenAiResp = serde_json::from_str(raw_json).ok()?;
    parsed
        .choices
        .into_iter()
        .next()?
        .message?
        .content
}

/// Validates Gemini model slugs (`[a-zA-Z0-9._-]`, no path traversal or query/fragment injection).
pub fn is_valid_gemini_model_slug(model: &str) -> bool {
    let m = model.trim();
    !m.is_empty()
        && m.len() <= 128
        && !m.contains("..")
        && !m.starts_with('.')
        && !m.starts_with('-')
        && m.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

const MAX_CATALOG_BODY_BYTES: usize = 2 * 1024 * 1024;
const MAX_AI_RESPONSE_BYTES: usize = 2 * 1024 * 1024;

pub(crate) async fn read_response_bytes_bounded(
    mut res: reqwest::Response,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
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
    Ok(out)
}

pub(crate) async fn read_response_text_bounded(
    res: reqwest::Response,
    max_bytes: usize,
) -> Result<String, String> {
    let bytes = read_response_bytes_bounded(res, max_bytes).await?;
    String::from_utf8(bytes).map_err(|_| "Phản hồi HTTP không phải UTF-8 hợp lệ".to_string())
}

pub(crate) fn is_forbidden_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            let [a, b, _, _] = v4.octets();
            v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_multicast()
                || a == 0 // 0.0.0.0/8 ("this host on this network")
                || (a == 100 && (64..=127).contains(&b)) // RFC 6598 CGNAT
                || (a == 198 && (b == 18 || b == 19)) // RFC 2544 benchmarking
                || a >= 240 // reserved future use
        }
        std::net::IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_forbidden_ip(std::net::IpAddr::V4(v4));
            }
            if let Some(v4) = v6.to_ipv4() {
                if !v6.is_loopback() && !v6.is_unspecified() {
                    return is_forbidden_ip(std::net::IpAddr::V4(v4));
                }
            }
            let segs = v6.segments();
            let seg0 = segs[0];
            let seg1 = segs[1];
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (seg0 & 0xfe00) == 0xfc00 // ULA fc00::/7
                || (seg0 & 0xffc0) == 0xfe80 // link-local fe80::/10
                || (seg0 & 0xffc0) == 0xfec0 // deprecated site-local fec0::/10
                || (seg0 == 0x0064 && seg1 == 0xff9b) // NAT64 64:ff9b::/96 & 64:ff9b:1::/48
                || (seg0 == 0x2001 && seg1 == 0x0db8) // documentation
        }
    }
}

/// Validates an OpenAI-compatible AI endpoint URL against SSRF & plaintext key leaks using WHATWG URL parsing:
/// - Rejects whitespace, control chars, backslashes (`\`), embedded credentials (`user:pass@`), query/fragment
/// - Allows `http://` ONLY for explicit local loopback hosts (`localhost`, `127.0.0.1`, `[::1]`)
///   and never pointing at Float Lyric's own bridge port (`18973`)
/// - For `https://`, normalizes IP literals (blocking decimal/hex/octal/shorthand IPv4, IPv4-mapped IPv6,
///   NAT64, link-local, RFC1918, CGNAT, loopback) and blocks cloud metadata / `.internal` hostnames
pub fn validate_ai_base_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err("Thiếu Endpoint URL".to_string());
    }
    if trimmed.len() > 512
        || trimmed
            .bytes()
            .any(|b| b <= 0x20 || b == 0x7F || b == b'?' || b == b'#' || b == b'\\')
    {
        return Err("Endpoint URL chứa ký tự không hợp lệ".to_string());
    }

    let url = reqwest::Url::parse(trimmed)
        .map_err(|_| "Endpoint URL không hợp lệ".to_string())?;
    let is_https = match url.scheme() {
        "https" => true,
        "http" => false,
        _ => {
            return Err(
                "Endpoint URL phải bắt đầu bằng https:// (hoặc http://localhost cho Ollama)"
                    .to_string(),
            );
        }
    };

    if !url.username().is_empty() || url.password().is_some() {
        return Err("Endpoint URL không được chứa thông tin đăng nhập (user:pass@)".to_string());
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err("Endpoint URL không được chứa query hoặc fragment".to_string());
    }

    let Some(host_raw) = url.host_str() else {
        return Err("Tên miền trong Endpoint URL không hợp lệ".to_string());
    };
    let host_lower = host_raw.to_ascii_lowercase();
    if host_lower.is_empty() || host_lower.contains("..") || host_lower.ends_with('.') {
        return Err("Tên miền trong Endpoint URL không hợp lệ".to_string());
    }

    let port = url.port_or_known_default();
    let bare = host_lower
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(&host_lower);
    let parsed_ip = bare.parse::<std::net::IpAddr>().ok();

    let is_explicit_loopback = matches!(host_lower.as_str(), "localhost" | "127.0.0.1" | "[::1]");
    let is_any_loopback = is_explicit_loopback
        || parsed_ip.is_some_and(|ip| match ip {
            std::net::IpAddr::V4(v4) => v4.is_loopback(),
            std::net::IpAddr::V6(v6) => {
                v6.is_loopback() || v6.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback())
            }
        });

    if is_any_loopback && port == Some(crate::bridge_http::BRIDGE_PORT) {
        return Err(
            "Không thể trỏ AI Endpoint về chính cổng Bridge cục bộ của Float Lyric".to_string(),
        );
    }

    if !is_https {
        if !is_explicit_loopback {
            return Err(
                "Chỉ cho phép HTTPS cho máy chủ AI từ xa (HTTP chỉ dành cho localhost/Ollama)"
                    .to_string(),
            );
        }
        return Ok(trimmed.to_string());
    }

    if matches!(
        host_lower.as_str(),
        "metadata.google.internal" | "metadata.goog" | "instance-data"
    ) || host_lower.ends_with(".internal")
        || host_lower.ends_with(".local")
        || host_lower.ends_with(".localhost")
    {
        return Err("Không cho phép gọi địa chỉ nội bộ làm AI Endpoint".to_string());
    }

    if let Some(ip) = parsed_ip {
        if !is_explicit_loopback && is_forbidden_ip(ip) {
            return Err("Không cho phép gọi địa chỉ IP nội bộ/link-local làm AI Endpoint".to_string());
        }
    }

    Ok(trimmed.to_string())
}

/// Resolves DNS for remote custom AI endpoints before connecting and rejects domains
/// that resolve to loopback, RFC1918 private, CGNAT, or link-local/metadata IP addresses.
async fn verify_ai_endpoint_dns(base_url: &str) -> Result<(), String> {
    if is_local_ai_url(base_url) {
        return Ok(());
    }
    let url = reqwest::Url::parse(base_url)
        .map_err(|_| "Endpoint URL không hợp lệ".to_string())?;
    let Some(host_raw) = url.host_str() else {
        return Err("Tên miền trong Endpoint URL không hợp lệ".to_string());
    };
    let host_bare = host_raw
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host_raw);
    let port = url.port_or_known_default().unwrap_or(443);

    if let Ok(ip) = host_bare.parse::<std::net::IpAddr>() {
        if is_forbidden_ip(ip) {
            return Err("Không cho phép gọi địa chỉ IP nội bộ/link-local làm AI Endpoint".to_string());
        }
        return Ok(());
    }

    let addrs = tokio::time::timeout(
        Duration::from_secs(3),
        tokio::net::lookup_host((host_bare, port)),
    )
    .await
    .map_err(|_| "Hết thời gian phân giải tên miền AI Endpoint".to_string())?
    .map_err(|e| format!("Không phân giải được tên miền AI Endpoint: {e}"))?;

    let mut resolved_any = false;
    for addr in addrs {
        resolved_any = true;
        if is_forbidden_ip(addr.ip()) {
            return Err(
                "Tên miền AI Endpoint phân giải về địa chỉ IP nội bộ/link-local không được phép"
                    .to_string(),
            );
        }
    }
    if !resolved_any {
        return Err("Không tìm thấy địa chỉ IP cho tên miền AI Endpoint".to_string());
    }
    Ok(())
}

async fn call_llm_json_multimodal(
    client: &reqwest::Client,
    ai_cfg: &AiConfig,
    system_prompt: &str,
    user_prompt: &str,
    images: &[AiImagePart],
    timeout_ms: u64,
) -> Result<String, String> {
    if !ai_cfg.is_ready() {
        return Err("AI chưa được bật hoặc thiếu API key".to_string());
    }
    let model = ai_cfg.effective_model();
    match ai_cfg.provider {
        AiProvider::Disabled => Err("AI đang tắt".to_string()),
        AiProvider::Gemini => {
            if !is_valid_gemini_model_slug(&model) {
                return Err("Tên model Gemini không hợp lệ".to_string());
            }
            let url = format!(
                "https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent"
            );
            let mut parts = vec![serde_json::json!({ "text": user_prompt })];
            for img in images {
                parts.push(serde_json::json!({
                    "inline_data": {
                        "mime_type": img.mime_type,
                        "data": img.base64_data
                    }
                }));
            }
            let body = serde_json::json!({
                "system_instruction": { "parts": [{ "text": system_prompt }] },
                "contents": [{ "role": "user", "parts": parts }],
                "generationConfig": {
                    "temperature": 0.1,
                    "responseMimeType": "application/json"
                }
            });
            let res = client
                .post(&url)
                .header("x-goog-api-key", ai_cfg.api_key.trim())
                .timeout(Duration::from_millis(timeout_ms))
                .json(&body)
                .send()
                .await
                .map_err(|e| format!("Lỗi gọi Gemini API: {e}"))?;
            let status = res.status();
            let txt = read_response_text_bounded(res, MAX_AI_RESPONSE_BYTES)
                .await
                .map_err(|e| format!("Lỗi đọc phản hồi Gemini: {e}"))?;
            if !status.is_success() {
                // If Gemini rejected an image part (HTTP 400), retry cleanly with text-only once
                if !images.is_empty() && status.as_u16() == 400 {
                    logger::log_warn("Gemini rejected multimodal image payload (HTTP 400), retrying text-only");
                    return Box::pin(call_llm_json_multimodal(
                        client,
                        ai_cfg,
                        system_prompt,
                        user_prompt,
                        &[],
                        AI_SINGLE_TIMEOUT_MS,
                    ))
                    .await;
                }
                return Err(format!("Gemini trả lỗi HTTP {}", status.as_u16()));
            }
            parse_gemini_text_response(&txt)
                .ok_or_else(|| "Gemini không trả về nội dung văn bản".to_string())
        }
        AiProvider::OpenAiCompatible => {
            let base = validate_ai_base_url(&ai_cfg.base_url)?;
            verify_ai_endpoint_dns(&base).await?;
            let url = if base.ends_with("/chat/completions") {
                base.clone()
            } else {
                format!("{base}/chat/completions")
            };
            let user_content = if images.is_empty() {
                serde_json::Value::String(user_prompt.to_string())
            } else {
                let mut content_arr = vec![serde_json::json!({
                    "type": "text",
                    "text": user_prompt
                })];
                for img in images {
                    content_arr.push(serde_json::json!({
                        "type": "image_url",
                        "image_url": {
                            "url": format!("data:{};base64,{}", img.mime_type, img.base64_data),
                            "detail": "auto"
                        }
                    }));
                }
                serde_json::Value::Array(content_arr)
            };
            let mut body = serde_json::json!({
                "model": model,
                "temperature": 0.1,
                "messages": [
                    { "role": "system", "content": system_prompt },
                    { "role": "user", "content": user_content }
                ]
            });
            if !is_local_ai_url(&base) {
                body["response_format"] = serde_json::json!({ "type": "json_object" });
            }
            let mut req = client
                .post(&url)
                .timeout(Duration::from_millis(timeout_ms))
                .json(&body);
            if !ai_cfg.api_key.trim().is_empty() {
                req = req.header("Authorization", format!("Bearer {}", ai_cfg.api_key.trim()));
            }
            let res = req
                .send()
                .await
                .map_err(|e| format!("Lỗi gọi AI endpoint: {e}"))?;
            let status = res.status();
            let txt = read_response_text_bounded(res, MAX_AI_RESPONSE_BYTES)
                .await
                .map_err(|e| format!("Lỗi đọc phản hồi AI: {e}"))?;
            if !status.is_success() {
                // Automatic graceful text-only fallback if an OpenAI-compatible model rejects image_url!
                if !images.is_empty() && matches!(status.as_u16(), 400 | 422) {
                    logger::log_warn(&format!(
                        "AI endpoint rejected multimodal image input (HTTP {}), falling back to text-only",
                        status.as_u16()
                    ));
                    return Box::pin(call_llm_json_multimodal(
                        client,
                        ai_cfg,
                        system_prompt,
                        user_prompt,
                        &[],
                        AI_SINGLE_TIMEOUT_MS,
                    ))
                    .await;
                }
                return Err(format!("AI endpoint trả lỗi HTTP {}", status.as_u16()));
            }
            parse_openai_text_response(&txt)
                .ok_or_else(|| "AI endpoint không trả về nội dung".to_string())
        }
    }
}

pub fn parse_ai_song_identity(raw_text: &str) -> Option<AiSongIdentity> {
    let json_slice = extract_json_object(raw_text)?;
    let mut id: AiSongIdentity = serde_json::from_str(json_slice).ok()?;
    id.title = id.title.trim().to_string();
    id.artist = id.artist.trim().to_string();
    id.ocr_text = id.ocr_text.trim().to_string();
    Some(id)
}

fn format_mmss_sec(sec: f64) -> String {
    let total = sec.max(0.0).floor() as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

/// Keeps BOTH top intro/credits AND bottom tracklist/attribution lines of a long YouTube description
/// so credits/tracklists at the bottom are never lost to naive front-truncation.
pub fn build_smart_description_excerpt(desc: &str, max_chars: usize) -> String {
    let trimmed = desc.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    let head_cap = max_chars / 2;
    let tail_cap = max_chars.saturating_sub(head_cap).saturating_sub(24);
    let head: String = trimmed.chars().take(head_cap).collect();
    let total_chars = trimmed.chars().count();
    let tail: String = trimmed
        .chars()
        .skip(total_chars.saturating_sub(tail_cap))
        .collect();
    format!("{head}\n...[đã rút gọn]...\n{tail}")
}

/// Builds the full structured prompt passed to AI for song identification + provider routing:
/// includes YouTube video ID & URL, source site, current playback timestamp, Content ID credits,
/// chapters, locally extracted tracklist, keywords, caption/Auto-ASR lyric excerpt, attached images,
/// and smart description excerpt!
#[cfg(test)]
pub fn build_ai_song_user_prompt(ctx: &TrackContext) -> String {
    build_ai_song_user_prompt_with_images(ctx, &[])
}

pub fn build_ai_song_user_prompt_with_images(ctx: &TrackContext, image_labels: &[&str]) -> String {
    let clean_vid = ctx
        .video_id
        .strip_prefix("yttrk:")
        .and_then(|rest| rest.split(':').next())
        .unwrap_or(&ctx.video_id);
    let yt_url = if !clean_vid.is_empty()
        && !clean_vid.starts_with("ytm:")
        && !clean_vid.starts_with("tts:")
    {
        format!("https://www.youtube.com/watch?v={clean_vid}")
    } else {
        String::new()
    };

    let mut content_id_lines: Vec<String> = Vec::new();
    if let Some(ref ma) = ctx.music_attribution {
        if !ma.track.is_empty() {
            content_id_lines.push(format!("{} - {} ({})", ma.track, ma.artist, ma.album));
        }
    }
    for m in ctx.music_attributions.iter().take(25) {
        let entry = format!("{} - {}", m.track, m.artist);
        if !content_id_lines.iter().any(|x| x.starts_with(&entry)) {
            content_id_lines.push(entry);
        }
    }

    let chapters_text = ctx
        .chapters
        .iter()
        .take(40)
        .map(|(s, t)| format!("{} ({:.0}s): {}", format_mmss_sec(*s), s, t))
        .collect::<Vec<_>>()
        .join("\n");

    let local_tl_text = ctx
        .local_tracklist
        .iter()
        .take(40)
        .enumerate()
        .map(|(i, (st, lbl))| match st {
            Some(s) => format!("{}. [{}] {}", i + 1, format_mmss_sec(*s), lbl),
            None => format!("{}. {}", i + 1, lbl),
        })
        .collect::<Vec<_>>()
        .join("\n");

    let kw_clip = ctx
        .keywords
        .iter()
        .take(25)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");

    let desc_clip = build_smart_description_excerpt(ctx.description.as_deref().unwrap_or(""), 5000);

    let mut out = format!(
        "SourceSite: {}\nYouTubeVideoID: {}\nYouTubeURL: {}\nTitle: {}\nChannel/Artist: {}\nAlbum: {}\nCategory: {}\nDuration: {} ({:.0}s)\nCurrentPlaybackPos: {} ({:.0}s)\n",
        ctx.source_site,
        clean_vid,
        yt_url,
        ctx.title,
        ctx.artist,
        ctx.album,
        ctx.video_category.as_deref().unwrap_or(""),
        format_mmss_sec(ctx.duration),
        ctx.duration,
        format_mmss_sec(ctx.current_position),
        ctx.current_position,
    );
    if !image_labels.is_empty() {
        let numbered: Vec<String> = image_labels
            .iter()
            .enumerate()
            .map(|(i, lbl)| format!("[{}] {lbl}", i + 1))
            .collect();
        out.push_str(&format!("AttachedImages: {}\n", numbered.join(", ")));
    }
    if !content_id_lines.is_empty() {
        out.push_str("YouTubeContentID_Music:\n");
        out.push_str(&content_id_lines.join("\n"));
        out.push('\n');
    }
    if !ctx.caption_excerpt.is_empty() {
        let cap_lines: Vec<String> = ctx
            .caption_excerpt
            .iter()
            .take(8)
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
            .collect();
        if !cap_lines.is_empty() {
            out.push_str("CaptionLyricsExcerpt:\n");
            out.push_str(&cap_lines.join("\n"));
            out.push('\n');
        }
    }
    if !kw_clip.is_empty() {
        out.push_str(&format!("Keywords: {kw_clip}\n"));
    }
    if !chapters_text.is_empty() {
        out.push_str("Chapters:\n");
        out.push_str(&chapters_text);
        out.push('\n');
    }
    if !local_tl_text.is_empty() {
        out.push_str("LocalExtractedTracklist:\n");
        out.push_str(&local_tl_text);
        out.push('\n');
    }
    if !desc_clip.is_empty() {
        out.push_str("Description:\n");
        out.push_str(&desc_clip);
    }
    out
}

/// Builds the disk cache key for `ai_song`, scoping by AI provider, model, vision toggle, and an
/// aligned 2-minute (120s) position bucket on long compilation videos (`duration >= 600s` and not `yttrk:`).
pub fn build_ai_song_cache_key_for_cfg(ctx: &TrackContext, ai_cfg: &AiConfig) -> String {
    let prov = match ai_cfg.provider {
        AiProvider::Disabled => "off",
        AiProvider::Gemini => "gem",
        AiProvider::OpenAiCompatible => "oai",
    };
    let vis = if ai_cfg.send_images { "v1" } else { "v0" };
    let model = ai_cfg.model.trim().to_ascii_lowercase();
    let base = if !ctx.video_id.is_empty() {
        format!(
            "aisong_v4|{prov}|{model}|{vis}|vid:{}|t:{}",
            ctx.video_id,
            strip_vietnamese_diacritics(&ctx.title)
        )
    } else {
        format!(
            "aisong_v4|{prov}|{model}|{vis}|{}|{}",
            strip_vietnamese_diacritics(&ctx.title),
            strip_vietnamese_diacritics(&ctx.artist)
        )
    };
    if ctx.duration >= 600.0 && !ctx.video_id.starts_with("yttrk:") {
        let pos_bucket = (ctx.current_position.max(0.0) / 120.0).floor() as u64;
        format!("{base}|b:{pos_bucket}")
    } else {
        base
    }
}

#[cfg(test)]
pub fn build_ai_song_cache_key(ctx: &TrackContext) -> String {
    build_ai_song_cache_key_for_cfg(ctx, &AiConfig::default())
}

/// Stage C1: Calls configured AI (Gemini / OpenAI-compatible / Ollama) — optionally with BOTH
/// YouTube Thumbnail AND Live Video Frame (Multimodal Vision OCR) — to identify the exact
/// original song title, original artist, OCR text from images, explicit search keywords, native
/// language, optimal lyric provider ordering, and a concise Vietnamese reason.
pub async fn resolve_with_ai(
    client: &reqwest::Client,
    ctx: &TrackContext,
    ai_cfg: &AiConfig,
    base: &ResolvedTrack,
    bypass_cache: bool,
) -> Option<ResolvedTrack> {
    if !ai_cfg.is_ready() {
        return None;
    }
    let cache_key = build_ai_song_cache_key_for_cfg(ctx, ai_cfg);

    let identity = if !bypass_cache {
        load_json_cache_async::<CachedAiSongEntry>("ai_song", cache_key.clone())
            .await
            .filter(|e| now_unix_secs() - e.cached_at_unix < RESOLVE_CACHE_TTL_SECS)
            .map(|e| e.identity)
    } else {
        None
    };

    let identity = match identity {
        Some(cached) => cached,
        None => {
            let mut images: Vec<AiImagePart> = Vec::new();
            if ai_cfg.send_images && model_likely_supports_vision(ai_cfg) {
                if let Some(thumb) = fetch_youtube_thumbnail_image(client, ctx).await {
                    images.push(thumb);
                }
                if let Some(ref raw_frame) = ctx.video_frame_jpeg {
                    if let Some((mime, clean_b64)) = sanitize_inline_image_b64(raw_frame) {
                        images.push(AiImagePart {
                            mime_type: mime,
                            base64_data: clean_b64,
                            label: "Live Video Frame (on-screen capture)",
                        });
                    }
                }
            }

            let image_labels: Vec<&str> = images.iter().map(|i| i.label).collect();
            let timeout_ms = if images.is_empty() {
                AI_SINGLE_TIMEOUT_MS
            } else {
                AI_VISION_TIMEOUT_MS
            };

            let system_prompt = "You are a multimodal music metadata expert & synced-lyrics router. Given ALL clues — attached images (YouTube cover thumbnail AND live video frame), video ID, URL, title, channel/uploader, playback timestamp, Content ID, caption lyrics excerpt, chapters, tracklist, keywords, description — identify the EXACT song playing at CurrentPlaybackPos and plan how to fetch its synced lyrics. Return ONLY strict JSON: {\"is_music\":bool,\"title\":string,\"artist\":string,\"alt_titles\":string[],\"search_keywords\":string[],\"language\":\"vi\"|\"en\"|\"fr\"|\"es\"|\"de\"|\"it\"|\"pt\"|\"zh\"|\"ja\"|\"ko\"|\"ru\"|\"th\"|\"other\",\"version\":\"original\"|\"remix\"|\"speed_up\"|\"slowed\"|\"cover\"|\"live\",\"providers\":string[],\"ocr_text\":string,\"reason\":string}. Rules: 1) CAREFULLY READ any song title, artist name, CJK/Kana/Hangul/Vietnamese text printed on the attached thumbnail OR directly inside the video frame! Many videos have vague/clickbait titles & empty descriptions while printing the real song name on the cover or video screen. Put any relevant song/artist text read from the images in ocr_text (<= 100 chars, or empty if none). 2) Also use CaptionLyricsExcerpt (if provided) to recognize the song from its lyrics when title/images are vague. 3) If this is a multi-song mix/compilation, pick the exact song playing at CurrentPlaybackPos (especially check the Live Video Frame for currently shown track name!). 4) Put the ORIGINAL native-script song title & real singer in title/artist (never a re-up channel name like 7clouds/Nhac Chill/DJ re-up). 5) Put 2-4 high-precision search strings in search_keywords (e.g. native title+artist, romanized/English title+artist). 6) Order providers best-first from [\"amll\",\"lrclib\",\"qqmusic\",\"netease\",\"kugou\",\"youtube_cc\"] (US-UK/French/European/Spotify->lrclib,amll; Chinese/Douyin->netease,qqmusic,kugou; Japanese/Anime->amll,netease,lrclib; K-Pop->amll,lrclib,netease; V-Pop->lrclib,qqmusic,netease; spoken/non-music->youtube_cc). 7) Write reason in concise Vietnamese (<= 140 chars) explaining which song, language & clues you used.";

            let user_prompt = build_ai_song_user_prompt_with_images(ctx, &image_labels);

            match call_llm_json_multimodal(
                client,
                ai_cfg,
                system_prompt,
                &user_prompt,
                &images,
                timeout_ms,
            )
            .await
            {
                Ok(text) => match parse_ai_song_identity(&text) {
                    Some(parsed) => {
                        // Never poison the 30-day AI cache with an empty-title music response!
                        if !parsed.is_music || !parsed.title.trim().is_empty() {
                            save_json_cache_async(
                                "ai_song",
                                cache_key.clone(),
                                CachedAiSongEntry {
                                    cached_at_unix: now_unix_secs(),
                                    identity: parsed.clone(),
                                },
                            )
                            .await;
                        }
                        parsed
                    }
                    None => {
                        logger::log_warn("AI song identity JSON parse failed");
                        return None;
                    }
                },
                Err(e) => {
                    logger::log_warn(&e);
                    return None;
                }
            }
        }
    };

    let mut out = base.clone();
    out.ai_reason = identity.reason.trim().to_string();
    out.ai_ocr_text = identity.ocr_text.trim().to_string();
    out.ai_directed = true;

    if !identity.is_music {
        out.is_non_music = true;
        out.resolve_source = "AI (Không phải nhạc)".to_string();
        out.provider_priority = vec![ProviderId::YoutubeCc];
        return Some(out);
    }
    if identity.title.is_empty() {
        return None;
    }

    // Refine version tags & kind if AI explicitly detected Remix / Speed Up / Slowed / Cover / Live
    match identity.version.trim().to_ascii_lowercase().as_str() {
        "remix" => {
            out.query_tags.insert("remix");
            out.version_kind = VersionKind::StructuralRemix;
        }
        "speed_up" | "sped_up" | "speedup" => {
            out.query_tags.insert("speed up");
            out.version_kind = classify_version_kind(&out.query_tags);
        }
        "slowed" => {
            out.query_tags.insert("slowed");
            out.version_kind = classify_version_kind(&out.query_tags);
        }
        "cover" => {
            out.query_tags.insert("cover");
            out.version_kind = VersionKind::StructuralRemix;
        }
        "live" => {
            out.query_tags.insert("live");
            out.version_kind = VersionKind::StructuralRemix;
        }
        _ => {}
    }

    let mut new_hyps: Vec<(String, String)> = Vec::new();
    push_unique_hyp(&mut new_hyps, identity.title.clone(), identity.artist.clone());
    for alt in &identity.alt_titles {
        let a = alt.trim();
        if !a.is_empty() {
            push_unique_hyp(&mut new_hyps, a.to_string(), identity.artist.clone());
        }
    }
    if !identity.artist.is_empty() {
        push_unique_hyp(&mut new_hyps, identity.title.clone(), String::new());
    }
    for (et, ea) in base.base_hyps.iter() {
        push_unique_hyp(&mut new_hyps, et.clone(), ea.clone());
    }

    let mut keywords: Vec<String> = identity
        .search_keywords
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| s.chars().count() >= 2)
        .take(4)
        .collect();
    let default_kw = if identity.artist.is_empty() {
        identity.title.clone()
    } else {
        format!("{} {}", identity.title, identity.artist)
    };
    if !keywords.iter().any(|k| k.eq_ignore_ascii_case(&default_kw)) {
        keywords.insert(0, default_kw);
    }

    let lang = {
        let from_code = ScriptLang::from_iso_code(&identity.language);
        if from_code != ScriptLang::MixedOrUnknown {
            from_code
        } else {
            detect_script_lang(&identity.title)
        }
    };

    let mut providers: Vec<ProviderId> = identity
        .providers
        .iter()
        .filter_map(|p| ProviderId::from_str_loose(p))
        .collect();
    if providers.is_empty() {
        providers = default_provider_priority_for_lang(lang, out.version_kind);
    }

    let iso_clean = identity
        .language
        .trim()
        .to_ascii_lowercase()
        .split(['-', '_'])
        .next()
        .unwrap_or("")
        .to_string();
    let iso_lang = if iso_clean.len() == 2 && iso_clean.chars().all(|c| c.is_ascii_alphabetic()) {
        iso_clean
    } else {
        String::new()
    };

    out.canonical_title = identity.title.clone();
    out.canonical_artist = identity.artist.clone();
    out.remix_hyps = if out.query_tags.is_empty() {
        Vec::new()
    } else {
        let ai_plan = generate_search_plan(&identity.title, "");
        build_remix_hyps(&new_hyps, &ai_plan.remix_hyps, &out.query_tags)
    };
    out.base_hyps = new_hyps;
    out.search_keywords = keywords;
    out.expected_lang = lang;
    out.expected_iso_lang = iso_lang;
    out.artist_trusted = !identity.artist.is_empty();
    out.resolve_source = "AI".to_string();
    out.provider_priority = providers;
    Some(out)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawAiTracklistPayload {
    #[serde(default, alias = "is_compilation")]
    is_compilation: bool,
    #[serde(default)]
    tracks: Vec<RawAiTrackItem>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawAiTrackItem {
    #[serde(default, alias = "start_sec")]
    start_sec: Option<f64>,
    #[serde(default)]
    title: String,
    #[serde(default)]
    artist: String,
    #[serde(default, alias = "search_keywords")]
    search_keywords: Vec<String>,
    #[serde(default)]
    language: String,
    #[serde(default)]
    providers: Vec<String>,
}

pub fn parse_ai_tracklist_json(raw_text: &str) -> Option<(bool, Vec<AiTracklistItem>)> {
    let json_slice = extract_json_object(raw_text)?;
    let parsed: RawAiTracklistPayload = serde_json::from_str(json_slice).ok()?;
    let tracks: Vec<AiTracklistItem> = parsed
        .tracks
        .into_iter()
        .filter_map(|t| {
            let title = t.title.trim().to_string();
            if title.chars().count() < 2 {
                return None;
            }
            let start_sec = t.start_sec.filter(|s| s.is_finite() && *s >= 0.0);
            let providers: Vec<String> = t
                .providers
                .iter()
                .filter_map(|p| ProviderId::from_str_loose(p).map(|id| id.as_str().to_string()))
                .collect();
            let search_keywords: Vec<String> = t
                .search_keywords
                .iter()
                .map(|s| s.trim().to_string())
                .filter(|s| s.chars().count() >= 2)
                .take(3)
                .collect();
            Some(AiTracklistItem {
                start_sec,
                title,
                artist: t.artist.trim().to_string(),
                search_keywords,
                language: t.language.trim().to_ascii_lowercase(),
                providers,
            })
        })
        .take(80)
        .collect();
    Some((parsed.is_compilation || tracks.len() >= 2, tracks))
}

/// Stage C2: Extracts a structured multi-song tracklist (with timestamps, canonical titles/artists,
/// explicit search keywords, languages, and provider routing) for 1-hour music mixes / compilations.
pub async fn extract_tracklist_with_ai(
    client: &reqwest::Client,
    req: &AiTracklistRequest,
    ai_cfg: &AiConfig,
) -> AiTracklistResponse {
    if !ai_cfg.is_ready() {
        return AiTracklistResponse {
            ok: false,
            cached: false,
            is_compilation: false,
            tracks: Vec::new(),
            error: Some("Hãy bật AI và chọn model / nhập API key trong Cài đặt AI".to_string()),
        };
    }

    let cache_key = if !req.video_id.trim().is_empty() {
        format!("aitl_v2|{}", req.video_id.trim())
    } else {
        format!("aitl_v2|{}", strip_vietnamese_diacritics(&req.title))
    };

    if let Some(entry) =
        load_json_cache_async::<CachedAiTracklistEntry>("ai_tl", cache_key.clone()).await
    {
        if now_unix_secs() - entry.cached_at_unix < RESOLVE_CACHE_TTL_SECS {
            return AiTracklistResponse {
                ok: true,
                cached: true,
                is_compilation: entry.is_compilation,
                tracks: entry.tracks,
                error: None,
            };
        }
    }

    let yt_url = if !req.video_id.trim().is_empty() {
        format!("https://www.youtube.com/watch?v={}", req.video_id.trim())
    } else {
        String::new()
    };
    let desc_clip = build_smart_description_excerpt(&req.description, 10000);
    let kw_clip = req
        .keywords
        .iter()
        .take(25)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    let chapters_text = req
        .chapters
        .iter()
        .take(80)
        .map(|c| format!("{} ({:.0}s): {}", format_mmss_sec(c.start_sec), c.start_sec, c.raw_text))
        .collect::<Vec<_>>()
        .join("\n");
    let local_tl_text = req
        .local_tracklist
        .iter()
        .take(80)
        .enumerate()
        .map(|(i, t)| match t.start_sec {
            Some(s) => format!("{}. [{}] {}", i + 1, format_mmss_sec(s), t.label),
            None => format!("{}. {}", i + 1, t.label),
        })
        .collect::<Vec<_>>()
        .join("\n");
    let attr_text = req
        .music_attributions
        .iter()
        .take(50)
        .map(|a| format!("{} - {}", a.track, a.artist))
        .collect::<Vec<_>>()
        .join("\n");

    let system_prompt = "You extract a clean ordered song tracklist from a YouTube music mix/nonstop/album video using ALL clues (video ID, URL, chapters, locally extracted tracklist, Content ID credits, keywords, description). Return ONLY strict JSON: {\"isCompilation\":bool,\"tracks\":[{\"startSec\":number|null,\"title\":string,\"artist\":string,\"searchKeywords\":string[],\"language\":\"vi\"|\"en\"|\"zh\"|\"ja\"|\"ko\"|\"other\",\"providers\":string[]}]}. Rules: 1) Convert any timestamp (MM:SS, H:MM:SS, 1h02m) to integer seconds in startSec (or null if untimed). 2) Put CLEAN ORIGINAL native-script song title and real singer in title/artist (strip numbers, DJ spam, emojis). 3) Add 1-2 exact searchKeywords per song for lyric lookup. 4) Skip Intro/Outro/Sponsor. 5) Order best lyric providers per song from [\"amll\",\"lrclib\",\"qqmusic\",\"netease\",\"kugou\"].";

    let user_prompt = format!(
        "YouTubeVideoID: {}\nYouTubeURL: {}\nVideoTitle: {}\nDuration: {} ({:.0}s)\nCurrentPlaybackPos: {} ({:.0}s)\nKeywords: {}\nChapters:\n{}\nLocalExtractedTracklist:\n{}\nYouTubeContentID_Music:\n{}\nDescription:\n{}",
        req.video_id,
        yt_url,
        req.title,
        format_mmss_sec(req.duration),
        req.duration,
        format_mmss_sec(req.current_position),
        req.current_position,
        kw_clip,
        chapters_text,
        local_tl_text,
        attr_text,
        desc_clip
    );

    match call_llm_json_multimodal(
        client,
        ai_cfg,
        system_prompt,
        &user_prompt,
        &[],
        AI_TRACKLIST_TIMEOUT_MS,
    )
    .await
    {
        Ok(raw_text) => match parse_ai_tracklist_json(&raw_text) {
            Some((is_compilation, tracks)) => {
                // Never poison the 30-day tracklist cache with an empty tracklist `[]`!
                if !tracks.is_empty() {
                    save_json_cache_async(
                        "ai_tl",
                        cache_key,
                        CachedAiTracklistEntry {
                            cached_at_unix: now_unix_secs(),
                            is_compilation,
                            tracks: tracks.clone(),
                        },
                    )
                    .await;
                }
                AiTracklistResponse {
                    ok: true,
                    cached: false,
                    is_compilation,
                    tracks,
                    error: None,
                }
            }
            None => AiTracklistResponse {
                ok: false,
                cached: false,
                is_compilation: false,
                tracks: Vec::new(),
                error: Some("AI trả về định dạng JSON không hợp lệ".to_string()),
            },
        },
        Err(e) => AiTracklistResponse {
            ok: false,
            cached: false,
            is_compilation: false,
            tracks: Vec::new(),
            error: Some(e),
        },
    }
}

// ================================================================
// Live AI Model Discovery (`POST /ai-models`: Gemini / Ollama / OpenAI-compatible)
// ================================================================

#[derive(Deserialize)]
struct GeminiModelsResp {
    #[serde(default)]
    models: Vec<GeminiModelItem>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GeminiModelItem {
    #[serde(default)]
    name: String,
    #[serde(default)]
    supported_generation_methods: Vec<String>,
}

#[derive(Deserialize)]
struct OllamaTagsResp {
    #[serde(default)]
    models: Vec<OllamaTagItem>,
}
#[derive(Deserialize)]
struct OllamaTagItem {
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
struct OpenAiModelsResp {
    #[serde(default)]
    data: Vec<OpenAiModelItem>,
}
#[derive(Deserialize)]
struct OpenAiModelItem {
    #[serde(default)]
    id: String,
}

/// Queries live available models from Gemini, local Ollama, or OpenAI-compatible endpoints
/// so users can pick a verified model from a dropdown instead of guessing model slugs.
pub async fn list_ai_models(
    client: &reqwest::Client,
    req: &AiModelsRequest,
) -> AiModelsResponse {
    match req.provider {
        AiProvider::Disabled => AiModelsResponse {
            ok: false,
            models: Vec::new(),
            error: Some("Hãy chọn một nhà cung cấp AI trước".to_string()),
        },
        AiProvider::Gemini => {
            if req.api_key.trim().is_empty() {
                return AiModelsResponse {
                    ok: false,
                    models: Vec::new(),
                    error: Some("Hãy nhập Google AI Studio API key để tải danh sách model".to_string()),
                };
            }
            let res = match client
                .get("https://generativelanguage.googleapis.com/v1beta/models")
                .header("x-goog-api-key", req.api_key.trim())
                .timeout(Duration::from_secs(8))
                .send()
                .await
            {
                Ok(r) => r,
                Err(e) => {
                    return AiModelsResponse {
                        ok: false,
                        models: Vec::new(),
                        error: Some(format!("Không kết nối được Gemini API: {e}")),
                    };
                }
            };
            if !res.status().is_success() {
                return AiModelsResponse {
                    ok: false,
                    models: Vec::new(),
                    error: Some(format!(
                        "Gemini từ chối yêu cầu (HTTP {} — kiểm tra lại API key)",
                        res.status().as_u16()
                    )),
                };
            }
            let Ok(bytes) = read_response_bytes_bounded(res, MAX_AI_RESPONSE_BYTES).await else {
                return AiModelsResponse {
                    ok: false,
                    models: Vec::new(),
                    error: Some("Không đọc được danh sách model từ Gemini".to_string()),
                };
            };
            let Ok(parsed) = serde_json::from_slice::<GeminiModelsResp>(&bytes) else {
                return AiModelsResponse {
                    ok: false,
                    models: Vec::new(),
                    error: Some("Không đọc được danh sách model từ Gemini".to_string()),
                };
            };
            let mut models: Vec<String> = parsed
                .models
                .into_iter()
                .filter(|m| {
                    m.supported_generation_methods
                        .iter()
                        .any(|meth| meth == "generateContent")
                })
                .filter_map(|m| {
                    let short = m.name.strip_prefix("models/").unwrap_or(&m.name).trim();
                    if short.starts_with("gemini-") && !short.contains("embedding") && !short.contains("aqa") {
                        Some(short.to_string())
                    } else {
                        None
                    }
                })
                .collect();
            models.sort();
            models.dedup();
            // Put fast flash models near the top
            models.sort_by_key(|m| {
                if m.contains("2.5-flash-lite") {
                    0
                } else if m.contains("2.5-flash") {
                    1
                } else if m.contains("2.0-flash") {
                    2
                } else if m.contains("flash") {
                    3
                } else {
                    4
                }
            });
            AiModelsResponse {
                ok: true,
                models,
                error: None,
            }
        }
        AiProvider::OpenAiCompatible => {
            let base = match validate_ai_base_url(&req.base_url) {
                Ok(b) => b,
                Err(msg) => {
                    return AiModelsResponse {
                        ok: false,
                        models: Vec::new(),
                        error: Some(msg),
                    };
                }
            };
            if let Err(msg) = verify_ai_endpoint_dns(&base).await {
                return AiModelsResponse {
                    ok: false,
                    models: Vec::new(),
                    error: Some(msg),
                };
            }

            // Try Ollama native `/api/tags` first when pointing at local port 11434
            let is_ollama_port = reqwest::Url::parse(&base)
                .ok()
                .and_then(|u| u.port())
                == Some(11434);
            if is_local_ai_url(&base) && is_ollama_port {
                let origin = base.strip_suffix("/v1").unwrap_or(&base);
                let tags_url = format!("{origin}/api/tags");
                if let Ok(res) = client
                    .get(&tags_url)
                    .timeout(Duration::from_secs(5))
                    .send()
                    .await
                {
                    if res.status().is_success() {
                        if let Ok(bytes) =
                            read_response_bytes_bounded(res, MAX_AI_RESPONSE_BYTES).await
                        {
                            if let Ok(parsed) = serde_json::from_slice::<OllamaTagsResp>(&bytes) {
                                let models: Vec<String> = parsed
                                    .models
                                    .into_iter()
                                    .map(|m| m.name.trim().to_string())
                                    .filter(|s| !s.is_empty())
                                    .collect();
                                return AiModelsResponse {
                                    ok: true,
                                    models,
                                    error: None,
                                };
                            }
                        }
                    }
                }
            }

            let url = format!("{base}/models");
            let mut http = client.get(&url).timeout(Duration::from_secs(8));
            if !req.api_key.trim().is_empty() {
                http = http.header("Authorization", format!("Bearer {}", req.api_key.trim()));
            }
            let res = match http.send().await {
                Ok(r) => r,
                Err(e) => {
                    return AiModelsResponse {
                        ok: false,
                        models: Vec::new(),
                        error: Some(format!("Không kết nối được {url}: {e}")),
                    };
                }
            };
            if !res.status().is_success() {
                return AiModelsResponse {
                    ok: false,
                    models: Vec::new(),
                    error: Some(format!(
                        "Endpoint trả lỗi HTTP {} (kiểm tra lại API key / URL)",
                        res.status().as_u16()
                    )),
                };
            }
            let Ok(bytes) = read_response_bytes_bounded(res, MAX_AI_RESPONSE_BYTES).await else {
                return AiModelsResponse {
                    ok: false,
                    models: Vec::new(),
                    error: Some("Không đọc được danh sách model từ endpoint".to_string()),
                };
            };
            let Ok(parsed) = serde_json::from_slice::<OpenAiModelsResp>(&bytes) else {
                return AiModelsResponse {
                    ok: false,
                    models: Vec::new(),
                    error: Some("Không đọc được danh sách model từ endpoint".to_string()),
                };
            };
            let mut models: Vec<String> = parsed
                .data
                .into_iter()
                .map(|m| m.id.trim().to_string())
                .filter(|id| {
                    !id.is_empty()
                        && !id.contains("embed")
                        && !id.contains("whisper")
                        && !id.contains("tts")
                        && !id.contains("dall-e")
                        && !id.contains("moderation")
                })
                .take(40)
                .collect();
            models.sort();
            models.dedup();
            AiModelsResponse {
                ok: true,
                models,
                error: None,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ai_url_ssrf_and_gemini_model_validation() {
        assert!(validate_ai_base_url("https://api.openai.com/v1").is_ok());
        assert!(validate_ai_base_url("https://api.groq.com/openai/v1/").is_ok());
        assert!(validate_ai_base_url("http://localhost:11434/v1").is_ok());
        assert!(validate_ai_base_url("http://127.0.0.1:11434/v1").is_ok());
        assert!(validate_ai_base_url("http://[::1]:11434/v1").is_ok());

        // Block remote plaintext HTTP, cloud metadata, RFC1918, self-bridge SSRF, credentials, queries
        assert!(validate_ai_base_url("http://api.openai.com/v1").is_err());
        assert!(validate_ai_base_url("http://169.254.169.254/latest/meta-data").is_err());
        assert!(validate_ai_base_url("https://169.254.169.254/latest").is_err());
        assert!(validate_ai_base_url("https://192.168.1.1/v1").is_err());
        assert!(validate_ai_base_url("https://metadata.google.internal/v1").is_err());
        assert!(validate_ai_base_url("http://127.0.0.1:18973").is_err());
        assert!(validate_ai_base_url("http://localhost.evil.com:11434/v1").is_err());
        assert!(validate_ai_base_url("https://user:pass@api.openai.com/v1").is_err());
        assert!(validate_ai_base_url("https://api.openai.com/v1?foo=bar").is_err());

        assert!(is_valid_gemini_model_slug("gemini-2.5-flash-lite"));
        assert!(is_valid_gemini_model_slug("gemini-2.0-flash-exp"));
        assert!(!is_valid_gemini_model_slug(""));
        assert!(!is_valid_gemini_model_slug("../other-endpoint"));
        assert!(!is_valid_gemini_model_slug("gemini-2.5/models"));
        assert!(!is_valid_gemini_model_slug("gemini-2.5?key=leak"));
    }

    #[test]
    fn test_ai_url_ssrf_blocks_ipv4_mapped_v6_hex_octal_backslash_trailing_dot() {
        // IPv4-mapped IPv6 bypasses
        assert!(validate_ai_base_url("https://[::ffff:169.254.169.254]/v1").is_err());
        assert!(validate_ai_base_url("https://[::ffff:127.0.0.1]:18973/v1").is_err());
        assert!(validate_ai_base_url("https://[::ffff:192.168.1.1]/v1").is_err());
        assert!(validate_ai_base_url("https://[::ffff:10.0.0.1]/v1").is_err());
        assert!(validate_ai_base_url("https://[::ffff:100.64.0.1]/v1").is_err());
        assert!(validate_ai_base_url("https://[64:ff9b::169.254.169.254]/v1").is_err());

        // Non-canonical IPv4 encodings (decimal, hex, octal, shorthand) & 0.0.0.0/8
        assert!(validate_ai_base_url("https://2852039166/v1").is_err());
        assert!(validate_ai_base_url("https://0xa9fea9fe/v1").is_err());
        assert!(validate_ai_base_url("https://0251.0376.0251.0376/v1").is_err());
        assert!(validate_ai_base_url("https://127.1:18973/v1").is_err());
        assert!(validate_ai_base_url("https://0177.0.0.1:18973/v1").is_err());
        assert!(validate_ai_base_url("https://10.1/v1").is_err());
        assert!(validate_ai_base_url("https://0.1.2.3/v1").is_err());

        // Backslash authority confusion & trailing-dot FQDN bypasses
        assert!(validate_ai_base_url("https://169.254.169.254\\foo").is_err());
        assert!(validate_ai_base_url("https://127.0.0.1\\foo").is_err());
        assert!(validate_ai_base_url("https://metadata.google.internal./v1").is_err());
        assert!(validate_ai_base_url("http://localhost.:18973/v1").is_err());
        assert!(validate_ai_base_url("https://localhost.:18973/v1").is_err());

        // Valid remote & local URLs remain accepted
        assert!(validate_ai_base_url("https://localhost:11434/v1").is_ok());
        assert!(validate_ai_base_url("https://openrouter.ai/api/v1").is_ok());
    }

    #[test]
    fn test_deezer_error_json_detected_and_ai_cache_key_includes_cfg() {
        assert!(deezer_json_has_error(
            r#"{"error":{"type":"Exception","message":"Quota limit exceeded","code":4}}"#
        ));
        assert!(!deezer_json_has_error(r#"{"data":[]}"#));

        let ctx = TrackContext {
            video_id: "vid12345678".into(),
            title: "Song A".into(),
            duration: 180.0,
            ..Default::default()
        };
        let cfg_text = AiConfig {
            provider: AiProvider::Gemini,
            model: "gemini-2.5-flash-lite".into(),
            send_images: false,
            ..Default::default()
        };
        let cfg_vision = AiConfig {
            send_images: true,
            ..cfg_text.clone()
        };
        let cfg_model2 = AiConfig {
            model: "gemini-2.5-flash".into(),
            ..cfg_text.clone()
        };
        let k_text = build_ai_song_cache_key_for_cfg(&ctx, &cfg_text);
        let k_vis = build_ai_song_cache_key_for_cfg(&ctx, &cfg_vision);
        let k_m2 = build_ai_song_cache_key_for_cfg(&ctx, &cfg_model2);
        assert_ne!(k_text, k_vis);
        assert_ne!(k_text, k_m2);
    }
}
