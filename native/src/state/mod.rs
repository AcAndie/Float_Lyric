mod events;
mod menu_actions;
mod remote;

use crate::align::{
    align_plain_to_cc_prepared, align_synced_to_cc_prepared, score_candidate_against_cc_prepared,
    AlignmentResult, PreparedCcIndex,
};
use crate::audio_capture::{
    load_vocal_energy, AudioCaptureController, AudioCaptureState, DspSessionMode, DspSyncEvent,
    DspTrackSession,
};
use crate::bridge_http::{
    AppRemoteState, BridgeControlRequest, CandidateChoiceInfo, DiagnosticsResponse,
    ExtensionMediaPacket, RemoteControlPatch, SyncPreviewLine,
};
use crate::clock::{AutoSyncSource, LyricTimeMap, MediaClock, MAX_OFFSET_MS, MIN_OFFSET_MS};
use crate::config::{
    app_data_dir, cache_dir, dsp_word_cache_dir, is_autostart_enabled, normalize_hex_color,
    resolve_cache_dir, save_config, set_autostart_enabled, AiConfig, AiProvider, AppConfig,
    DisplayMode, ThemeId,
};
use crate::dsp_sync::{
    delete_dsp_word_cache_in, dsp_word_cache_key, load_dsp_word_cache_in, normalized_chorus_key,
    propagate_learned_line_to_lyrics, save_dsp_word_cache_in, CachedLineWords, DspLockKind,
    DspWordCacheEntry, LearnedLineUpdate, PauseGateEvent, DSP_WORD_CACHE_MIN_AUDIBLE_SEC,
};
use crate::logger;
use crate::lrc::{
    apply_line_relative_word_timings, compute_organic_flow_x, compute_word_emphasis,
    detect_lyric_format, export_warped_lrc, get_launch_seed, lrc_has_enhanced_word_tags,
    parse_any_lyrics, parse_lrc_full, parse_youtube_captions_full, split_line_into_words,
    stagger_flow_x, LyricFormat, LyricWordBubble, SyncedLine, YoutubeCaptionCue,
    SHOWCASE_ENHANCED_LRC,
};
use crate::lyrics::{
    clear_cached_entry_for_ctx, clear_manual_override_for, has_manual_override,
    has_manual_override_for, save_manual_override_for, track_signature, LyricsFetcher,
    MatchOutcome, MatchedLyrics,
};
use crate::menu::{
    MenuSnapshot, CMD_BG_0, CMD_BG_20, CMD_BG_40, CMD_CHECK_UPDATE, CMD_CLEAR_CACHE,
    CMD_CLEAR_OVERRIDE, CMD_CORNER_BL, CMD_CORNER_BR, CMD_CORNER_TL, CMD_CORNER_TR,
    CMD_INSTALL_UPDATE, CMD_MODE_KARAOKE,
    CMD_MODE_KINETIC, CMD_MODE_SCROLL, CMD_OFFSET_M100, CMD_OFFSET_M1000, CMD_OFFSET_M250,
    CMD_OFFSET_M5000, CMD_OFFSET_P100, CMD_OFFSET_P1000, CMD_OFFSET_P250, CMD_OFFSET_P5000,
    CMD_OFFSET_ZERO, CMD_OPEN_DATA_DIR, CMD_PROV_AMLL, CMD_PROV_KUGOU, CMD_PROV_LRCLIB,
    CMD_PROV_NETEASE, CMD_PROV_QQMUSIC, CMD_QUIT, CMD_REFETCH_LYRICS, CMD_REMIX_CLEAR_ANCHORS,
    CMD_REMIX_RATE_085, CMD_REMIX_RATE_100, CMD_REMIX_RATE_120, CMD_REMIX_RATE_125,
    CMD_REMIX_SAVE_LRC, CMD_REMIX_TAP_SYNC, CMD_RESYNC_CC, CMD_SCALE_100, CMD_SCALE_115,
    CMD_SCALE_130, CMD_SCALE_80, CMD_SCALE_90, CMD_SMTC_AUTO, CMD_SMTC_BLOCK_CURRENT,
    CMD_SMTC_CLEAR_BLOCKED, CMD_SMTC_PIN_BASE, CMD_SMTC_PIN_MAX, CMD_SPEED_FAST, CMD_SPEED_NORM,
    CMD_SPEED_SLOW, CMD_THEME_CLASSIC, CMD_THEME_TEAL, CMD_THEME_TWILIGHT, CMD_TOGGLE_AUTOHIDE,
    CMD_TOGGLE_AUTOSTART, CMD_TOGGLE_AUTO_CHECK_UPDATES, CMD_TOGGLE_AUTO_SYNC_AUDIO,
    CMD_TOGGLE_AUTO_SYNC_CC, CMD_TOGGLE_EXCLUDE_CAPTURE,
    CMD_TOGGLE_FULLSCREEN_HIDE, CMD_TOGGLE_FX, CMD_TOGGLE_HEADER, CMD_TOGGLE_HOVER_FADE,
    CMD_TOGGLE_LOCK, CMD_TOGGLE_LOW_RAM, CMD_TOGGLE_PLAY, CMD_TOGGLE_SHOWCASE, CMD_TOGGLE_TOPMOST,
    CMD_TOGGLE_TRANSLATION, CMD_TOGGLE_VISIBLE,
};
use crate::providers::kugou::decrypt_kugou_krc_bytes;
use crate::providers::metadata::{ProviderId, ScriptLang, TrackContext};
use crate::providers::{classify_version_kind, detect_version_tags, token_similarity, VersionKind};
use crate::renderer::{Direct2DRenderer, RenderSnapshot};
use crate::smtc::{friendly_app_label, SmtcController, SmtcSnapshot};
use crate::updater::{
    self, ReleaseInfo, UpdateEvent, UpdateStage, UpdateStatus, CURRENT_VERSION, GITHUB_REPO,
};
use crate::window::{
    compute_corner_pos, is_fullscreen_app_active, VsyncPacer, WakeSender, WindowAction,
};
use std::collections::HashMap;
use std::fs;
use std::sync::atomic::AtomicU32;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedReceiver;
use windows::Win32::Foundation::{HINSTANCE, HWND, POINT, RECT};
use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetWindowRect};

/// Generous watchdog timeout (5.2s) tolerates Chrome background-tab timer throttling
/// while still stopping quickly if a browser crashes without firing `tabs.onRemoved`.
const EXT_WATCHDOG_MS: u64 = 5200;

/// Decides whether an incoming Windows SMTC snapshot should take ownership over an extension source.
/// - Active playing extension (YouTube CC or active TTS) keeps priority while fresh.
/// - Paused TTS or a paused YouTube tab NEVER blocks an actively playing music track from SMTC!
fn should_smtc_preempt_extension(
    ext_is_fresh: bool,
    ext_is_playing: bool,
    ext_is_tts: bool,
    ext_track_sig: &str,
    snap_is_playing: bool,
    snap_is_stopped: bool,
    snap_track_sig: &str,
) -> bool {
    if !ext_is_fresh {
        return true;
    }
    if ext_is_playing {
        return false;
    }
    if snap_is_playing && !snap_is_stopped {
        return ext_is_tts || snap_track_sig != ext_track_sig;
    }
    false
}

/// Extracts only the newly appended trailing words from rolling 2-line YouTube DOM captions
/// by finding the longest case-insensitive suffix/prefix word overlap.
fn extract_new_live_caption_words(prev: &str, curr: &str) -> Vec<String> {
    let curr_words = split_line_into_words(curr);
    if curr_words.is_empty() {
        return Vec::new();
    }
    let prev_words = split_line_into_words(prev);
    if prev_words.is_empty() {
        return curr_words;
    }

    let max_overlap = prev_words.len().min(curr_words.len());
    for overlap in (1..=max_overlap).rev() {
        let matched = prev_words[prev_words.len() - overlap..]
            .iter()
            .zip(&curr_words[..overlap])
            .all(|(a, b)| a.eq_ignore_ascii_case(b));
        if matched {
            return curr_words[overlap..].to_vec();
        }
    }
    curr_words
}

pub struct LyricsReadyMsg {
    pub lookup_token: u64,
    pub outcome: MatchOutcome,
}

#[derive(Debug, Clone)]
pub struct ReferenceCc {
    pub video_id: String,
    pub cues: Vec<YoutubeCaptionCue>,
    pub lang: Option<String>,
    pub is_asr: bool,
}

fn provider_display_name(provider: &str) -> &'static str {
    let p = provider.strip_prefix("cache:").unwrap_or(provider);
    match p {
        "override" => "LRC Cục Bộ",
        "amll_ttml" => "AMLL TTML",
        "netease_yrc" => "NetEase YRC",
        "netease" => "NetEase",
        "qqmusic" => "QQ Music",
        "kugou_krc" => "Kugou KRC",
        "kugou" => "Kugou",
        "lrclib_exact" | "lrclib_cleaned" => "LRCLIB",
        "lrclib_plain" => "LRCLIB (Thuần)",
        _ => "Online",
    }
}

fn format_display_badge(m: &MatchedLyrics, is_manual_override: bool, forced_cc: bool) -> String {
    let mut badge = match m.provider.as_str() {
        "override" => "LRC Cục Bộ".to_string(),
        "amll_ttml" => "AMLL TTML".to_string(),
        "netease_yrc" => "NetEase YRC".to_string(),
        "kugou_krc" => "Kugou KRC".to_string(),
        "qqmusic" => {
            if m.secondary_lrc.is_some() {
                "QQ Music (+Dịch)".to_string()
            } else {
                "QQ Music".to_string()
            }
        }
        "cache:amll_ttml" => "Cache (AMLL)".to_string(),
        "cache:netease_yrc" => "Cache (NetEase YRC)".to_string(),
        "cache:netease" => "Cache (NetEase)".to_string(),
        "cache:qqmusic" => "Cache (QQ Music)".to_string(),
        "cache:kugou_krc" => "Cache (Kugou KRC)".to_string(),
        "cache:kugou" => "Cache (Kugou)".to_string(),
        "cache:lrclib_plain" => {
            if forced_cc {
                "LRCLIB + YT CC".to_string()
            } else {
                "Cache (Ước lượng)".to_string()
            }
        }
        p if p.starts_with("cache") => "Cache (LRCLIB)".to_string(),
        "netease" => {
            if m.secondary_lrc.is_some() {
                "NetEase (+Dịch)".to_string()
            } else {
                "NetEase".to_string()
            }
        }
        "kugou" => "Kugou".to_string(),
        "lrclib_plain" => {
            if forced_cc {
                "LRCLIB + YT CC".to_string()
            } else {
                "LRCLIB (Ước lượng)".to_string()
            }
        }
        _ => "LRCLIB".to_string(),
    };
    if m.is_reference_fallback && !is_manual_override {
        badge.push_str(" · Lời gốc");
    }
    badge
}

fn format_label(fmt: LyricFormat) -> &'static str {
    match fmt {
        LyricFormat::Ttml => "TTML",
        LyricFormat::Yrc => "YRC",
        LyricFormat::Krc => "KRC",
        LyricFormat::Lrc => "LRC",
        LyricFormat::Plain => "Thuần",
    }
}

/// Validates a client wall-clock timestamp so malformed/skewed browser timestamps never distort `MediaClock`.
fn sanitize_client_timestamp_ms(ts_ms: Option<i64>) -> Option<i64> {
    let ts = ts_ms?;
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_millis() as i64;
    let delta = now_ms - ts;
    if (0..=2000).contains(&delta) {
        Some(ts)
    } else {
        None
    }
}

/// Pure helper deciding whether incoming CC should replace an existing `ReferenceCc` for the same video.
fn should_upgrade_ref_cc(
    existing: Option<&ReferenceCc>,
    video_id: &str,
    incoming_is_asr: bool,
    incoming_len: usize,
) -> bool {
    if incoming_len == 0 || video_id.is_empty() || video_id.starts_with("tts:") {
        return false;
    }
    match existing {
        None => true,
        Some(cur) if cur.video_id != video_id => true,
        // Manual CC ALWAYS upgrades Auto-ASR!
        Some(cur) if cur.is_asr && !incoming_is_asr => true,
        // Never downgrade Manual CC back to Auto-ASR
        Some(cur) if !cur.is_asr && incoming_is_asr => false,
        // Same tier: upgrade if substantially more cues arrived
        Some(cur) => incoming_len > cur.cues.len() + 3,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CcPolicyDecision {
    ApplyImmediately,
    BufferAsFallback,
    Ignore,
}

fn has_ascii_word(haystack_lower: &str, word: &str) -> bool {
    let mut start = 0;
    while let Some(rel) = haystack_lower[start..].find(word) {
        let pos = start + rel;
        let end = pos + word.len();
        let left_ok = pos == 0
            || !haystack_lower[..pos]
                .chars()
                .next_back()
                .is_some_and(char::is_alphanumeric);
        let right_ok = end == haystack_lower.len()
            || !haystack_lower[end..]
                .chars()
                .next()
                .is_some_and(char::is_alphanumeric);
        if left_ok && right_ok {
            return true;
        }
        start = pos + 1;
    }
    false
}

fn looks_like_music_video(pkt: &ExtensionMediaPacket, ctx: &TrackContext) -> bool {
    if pkt.video_id.starts_with("ytm:") || pkt.video_id.starts_with("yttrk:") {
        return true;
    }
    if ctx.music_attribution.is_some() || !ctx.music_attributions.is_empty() {
        return true;
    }
    let cat_lower = ctx
        .video_category
        .as_deref()
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_default();
    if cat_lower == "music" {
        return true;
    }
    // Explicitly non-music YouTube categories (talks, tutorials, news, gaming, tech...)
    if matches!(
        cat_lower.as_str(),
        "education"
            | "science & technology"
            | "news & politics"
            | "howto & style"
            | "gaming"
            | "sports"
            | "autos & vehicles"
            | "pets & animals"
            | "nonprofits & activism"
    ) {
        return false;
    }
    if pkt
        .source_site
        .as_deref()
        .is_some_and(|s| s.contains("music.youtube"))
    {
        return true;
    }
    // If VIDEO_META hasn't delivered category yet on a song-length video (<= 9 min),
    // treat as potential music so YouTube CC never preempts online lyric lookup prematurely!
    if ctx.video_category.is_none() && ctx.duration > 30.0 && ctx.duration <= 540.0 {
        return true;
    }
    let lower = ctx.title.to_lowercase();
    let has_explicit_music_cue = has_ascii_word(&lower, "mv")
        || has_ascii_word(&lower, "lyric")
        || has_ascii_word(&lower, "lyrics")
        || has_ascii_word(&lower, "vietsub")
        || has_ascii_word(&lower, "remix")
        || has_ascii_word(&lower, "cover")
        || has_ascii_word(&lower, "ost")
        || has_ascii_word(&lower, "karaoke")
        || has_ascii_word(&lower, "acoustic")
        || has_ascii_word(&lower, "lofi")
        || has_ascii_word(&lower, "nightcore")
        || has_ascii_word(&lower, "vinahouse")
        || has_ascii_word(&lower, "official audio")
        || has_ascii_word(&lower, "official video")
        || lower.contains("nhạc")
        || ctx.title.contains('「')
        || ctx.title.contains('『')
        || ctx.title.contains('《');
    if has_explicit_music_cue {
        return true;
    }
    // Generic separators (" - " / " | ") only imply a song when the category isn't a talk/vlog/entertainment category
    // and duration is song-like (<= 9 min), so podcasts like "How to host a podcast | Ep. 42" stay non-music!
    let is_ambiguous_non_music_cat = matches!(
        cat_lower.as_str(),
        "people & blogs" | "entertainment" | "comedy" | "film & animation"
    );
    !is_ambiguous_non_music_cat
        && ctx.duration <= 540.0
        && (lower.contains(" - ") || lower.contains(" | "))
}

/// Decides how incoming YouTube captions should interact with online synced lyrics:
/// - TTS -> always apply immediately
/// - Music videos -> NEVER cancel/overwrite online synced lyrics!
///   * Background proactive ASR (`!cc_user_enabled`) -> keep hidden in `ref_cc` for auto-sync only (`Ignore`).
///   * Manual CC OR user-enabled CC (`cc_user_enabled`) -> buffer as fallback (`BufferAsFallback`) so
///     online lyrics ALWAYS win if found, and if no online lyrics exist, YouTube CC displays immediately!
/// - Non-music spoken videos (talks/podcasts/tutorials) -> apply immediately in Tier 1 (both Manual CC & Auto-ASR).
fn decide_cc_policy(
    is_tts: bool,
    cc_user_enabled: bool,
    cc_is_asr: bool,
    is_music: bool,
) -> CcPolicyDecision {
    if is_tts {
        return CcPolicyDecision::ApplyImmediately;
    }
    if is_music {
        if cc_is_asr && !cc_user_enabled {
            CcPolicyDecision::Ignore
        } else {
            CcPolicyDecision::BufferAsFallback
        }
    } else {
        CcPolicyDecision::ApplyImmediately
    }
}

/// Checks whether a background-throttled browser YouTube session should still be protected
/// against a browser SMTC update (prevents Spotify Web / SoundCloud / Zing tabs from being swallowed!).
#[allow(clippy::too_many_arguments)]
fn should_keep_browser_bg_protection(
    protected: bool,
    is_browser: bool,
    snap_playing: bool,
    snap_stopped: bool,
    is_yt_tracklist: bool,
    protected_sig: &str,
    protected_title: &str,
    snap_sig: &str,
    snap_title: &str,
) -> bool {
    if !protected || !is_browser || !snap_playing || snap_stopped {
        return false;
    }
    if snap_title.trim().is_empty() && snap_sig.is_empty() {
        return true;
    }
    if !protected_sig.is_empty() && snap_sig == protected_sig {
        return true;
    }
    if !protected_title.is_empty() && token_similarity(snap_title, protected_title) >= 0.55 {
        return true;
    }
    // For mix tracklists (`yttrk:`), the browser SMTC title is the parent compilation video title
    is_yt_tracklist && !protected_title.is_empty() && token_similarity(snap_title, protected_title) >= 0.35
}

/// Checks whether a YouTube CC language code (e.g. `"en"`, `"en-US"`) conflicts with the
/// expected song language (e.g. `"fr"` from AI). Returns `false` if they conflict!
fn cc_lang_matches_expected(cc_lang: Option<&str>, expected_iso_lang: &str) -> bool {
    let exp = expected_iso_lang.trim().to_ascii_lowercase();
    if exp.is_empty() {
        return true;
    }
    let Some(raw_cc) = cc_lang.map(str::trim).filter(|s| !s.is_empty()) else {
        return true;
    };
    let cc_prefix = raw_cc
        .to_ascii_lowercase()
        .split(['-', '_'])
        .next()
        .unwrap_or("")
        .to_string();
    if cc_prefix.is_empty() {
        return true;
    }
    cc_prefix == exp
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExtMetaUpgrade {
    None,
    /// Stale SPA title updated or YouTube Content ID arrived -> MUST replace even cached online lyrics!
    IdentityChanged,
    /// Delayed description / keywords arrived -> re-lookup (bypassing earlier NegativeHit) if still unresolved or title-only.
    RichMetaAdded,
}

/// Classifies whether a follow-up packet for the SAME `video_id` carries upgraded metadata
/// (e.g. SPA title caught up after navigation, or delayed Content ID / description / keywords / video frame arrived).
fn classify_ext_meta_upgrade(
    prev_title: &str,
    prev_ctx: &TrackContext,
    pkt: &ExtensionMediaPacket,
    has_online_lyrics: bool,
    resolved_source: &str,
    lookup_in_debounce: bool,
) -> ExtMetaUpgrade {
    if pkt.video_id.starts_with("tts:") {
        return ExtMetaUpgrade::None;
    }
    // 1. Stale title updated to real new title for this video_id (even if stale title hit cache in 1ms!)
    if !pkt.title.trim().is_empty() && pkt.title.trim() != prev_title.trim() {
        return ExtMetaUpgrade::IdentityChanged;
    }
    // 2. YouTube Content ID ("Music in this video") arrived asynchronously (audio-fingerprinted truth!)
    if pkt.music_attribution.is_some() && prev_ctx.music_attribution != pkt.music_attribution {
        return ExtMetaUpgrade::IdentityChanged;
    }
    // 3. Description / keywords / thumbnail / video frame arrived after initial packet
    let got_new_desc = pkt.description.as_ref().is_some_and(|d| !d.trim().is_empty())
        && prev_ctx.description.is_none();
    let got_new_kws = !pkt.keywords.is_empty() && prev_ctx.keywords.is_empty();
    let got_new_frame = pkt
        .video_frame_jpeg
        .as_ref()
        .is_some_and(|f| !f.trim().is_empty())
        && prev_ctx.video_frame_jpeg.is_none();
    let got_new_thumb = pkt
        .thumbnail_url
        .as_ref()
        .is_some_and(|u| !u.trim().is_empty())
        && prev_ctx.thumbnail_url.is_none();

    if got_new_desc || got_new_kws || got_new_frame || got_new_thumb {
        // If the first lookup is still sleeping in its debounce window, upgrade it cleanly
        // so the single AI Vision request gets ALL metadata + BOTH images (0 duplicate API calls)!
        if lookup_in_debounce {
            return ExtMetaUpgrade::RichMetaAdded;
        }
        // Otherwise only re-run if we still have no online lyrics or had a non-authoritative guess
        let is_authoritative = matches!(resolved_source, "YouTube Music ID" | "Sửa tay")
            || resolved_source.starts_with("AI");
        if !has_online_lyrics || (!is_authoritative && (got_new_desc || got_new_kws || got_new_frame)) {
            return ExtMetaUpgrade::RichMetaAdded;
        }
    }
    ExtMetaUpgrade::None
}

fn extract_url_origin(url: &str) -> String {
    let trimmed = url.trim().to_ascii_lowercase();
    let (scheme, rest) = if let Some(r) = trimmed.strip_prefix("https://") {
        ("https://", r)
    } else if let Some(r) = trimmed.strip_prefix("http://") {
        ("http://", r)
    } else {
        return String::new();
    };
    let authority = rest.split('/').next().unwrap_or("");
    if authority.is_empty() {
        String::new()
    } else {
        format!("{scheme}{authority}")
    }
}

fn is_browser_smtc_app(app_id: &str) -> bool {
    let label = friendly_app_label(app_id);
    if matches!(
        label.as_str(),
        "Google Chrome" | "Microsoft Edge" | "Firefox" | "Brave" | "Opera" | "Vivaldi"
    ) {
        return true;
    }
    let low = app_id.to_ascii_lowercase();
    low.contains("chrome")
        || low.contains("msedge")
        || low.contains("firefox")
        || low.contains("brave")
        || low.contains("opera")
        || low.contains("vivaldi")
}

/// Applies AI provider / endpoint / model / key changes safely:
/// - Validates remote OpenAI-compatible URLs (blocks SSRF & plaintext HTTP downgrade)
/// - Automatically wipes the previous vendor's API key if the user switches to a different
///   AI provider or endpoint origin (`scheme://host[:port]`) without supplying a new key!
fn apply_ai_config_patch(cfg: &mut AppConfig, patch: &RemoteControlPatch) -> bool {
    let prev_provider = cfg.ai_provider;
    let prev_origin = extract_url_origin(&cfg.ai_base_url);
    let mut changed = false;

    if let Some(p) = patch.ai_provider {
        if p != cfg.ai_provider {
            cfg.ai_provider = p;
            changed = true;
        }
    }
    if let Some(ref m) = patch.ai_model {
        let trimmed = m.trim().to_string();
        let valid_model = cfg.ai_provider != AiProvider::Gemini
            || trimmed.is_empty()
            || crate::providers::resolver::is_valid_gemini_model_slug(&trimmed);
        if valid_model && trimmed != cfg.ai_model {
            cfg.ai_model = trimmed;
            changed = true;
        }
    }
    if let Some(ref u) = patch.ai_base_url {
        let trimmed = u.trim().to_string();
        let allow_url = if cfg.ai_provider == AiProvider::OpenAiCompatible {
            crate::providers::resolver::validate_ai_base_url(&trimmed).is_ok()
        } else {
            trimmed.is_empty()
                || crate::providers::resolver::validate_ai_base_url(&trimmed).is_ok()
        };
        if allow_url && trimmed != cfg.ai_base_url {
            cfg.ai_base_url = trimmed;
            changed = true;
        } else if !allow_url && !trimmed.is_empty() {
            logger::log_warn(&format!(
                "Rejected unsafe AI base URL patch: {}",
                trimmed.chars().take(64).collect::<String>()
            ));
            // If an attempted downgrade targeted a different origin, also ensure key cannot leak
            if extract_url_origin(&trimmed) != prev_origin && !cfg.ai_api_key.is_empty() {
                cfg.ai_api_key.clear();
                changed = true;
            }
        }
    }
    if let Some(v) = patch.ai_auto_verify {
        if v != cfg.ai_auto_verify {
            cfg.ai_auto_verify = v;
            changed = true;
        }
    }
    if let Some(v) = patch.ai_send_images {
        if v != cfg.ai_send_images {
            cfg.ai_send_images = v;
            changed = true;
        }
    }

    if let Some(ref k) = patch.ai_api_key {
        let trimmed = k.trim().to_string();
        if trimmed != cfg.ai_api_key {
            cfg.ai_api_key = trimmed;
            changed = true;
        }
    } else {
        let new_origin = extract_url_origin(&cfg.ai_base_url);
        let switched_active_provider =
            cfg.ai_provider != AiProvider::Disabled && cfg.ai_provider != prev_provider;
        let switched_endpoint_origin = cfg.ai_provider == AiProvider::OpenAiCompatible
            && !new_origin.is_empty()
            && new_origin != prev_origin;
        if (switched_active_provider || switched_endpoint_origin) && !cfg.ai_api_key.is_empty() {
            cfg.ai_api_key.clear();
            changed = true;
        }
    }

    changed
}

pub struct AppState {
    pub hwnd: HWND,
    pub hinstance: HINSTANCE,
    pub cfg: AppConfig,
    pub visible: bool,
    pub renderer: Direct2DRenderer,
    pub pacer: Arc<VsyncPacer>,
    pub clock: MediaClock,
    pub start_instant: Instant,
    pub last_frame_instant: Instant,

    // Current track & lyrics
    pub track_title: String,
    pub track_artist: String,
    pub track_sig: String,
    pub resolved_title: String,
    pub resolved_artist: String,
    pub resolved_source: String,
    pub resolved_providers: Vec<String>,
    pub resolved_keywords: Vec<String>,
    pub resolved_iso_lang: String,
    pub ai_reason: String,
    pub ai_ocr_text: String,
    pub matched_title: String,
    pub matched_artist: String,
    pub current_track_ctx: TrackContext,
    pub pending_fallback_cc: Option<(Vec<YoutubeCaptionCue>, Option<String>)>,
    /// Hidden YouTube CC / Auto-ASR reference retained for the current video (NEVER overwritten by online lyrics!)
    pub ref_cc: Option<ReferenceCc>,
    pub cc_fetch_state: String,
    /// Multi-provider candidate pool for CC text verification & 1-click candidate switching
    pub candidate_pool: Vec<MatchedLyrics>,
    pub candidate_cc_scores: Vec<Option<f64>>,
    pub active_candidate_idx: usize,
    pub user_picked_candidate: bool,
    pub pending_provider_sync_hint: Option<AlignmentResult>,
    pub sync_status_badge: String,
    pub last_auto_aligned_key: String,
    /// True once online/AI synced lyrics have loaded for the active track (blocks YT CC & Live DOM CC from overwriting!)
    pub has_online_lyrics: bool,
    /// Video ID for which the user explicitly requested online/AI lyrics (blocks YT CC hijack)
    pub suppress_cc_for_video: String,
    pub source_badge: String,
    pub status_hint: String,
    pub bubbles: Vec<LyricWordBubble>,
    pub lines: Vec<SyncedLine>,
    pub is_live_wall_mode: bool,
    pub live_seq: u64,
    pub last_live_caption: String,
    pub current_offset_ms: i32,
    pub current_time_map: LyricTimeMap,
    pub current_version_kind: VersionKind,
    pub is_reference_fallback: bool,
    pub reference_orig_duration: Option<f64>,
    pub lookup_token: u64,
    pub active_lookup_handle: Option<tokio::task::JoinHandle<()>>,
    pub lookup_in_flight: bool,
    pub lookup_started_at: Option<Instant>,
    pub showcase_active: bool,
    pub showcase_prev_video_id: String,
    pub showcase_prev_sig: String,
    pub has_manual_override: bool,
    pub playback_stopped: bool,

    // Source arbitration (YouTube Extension takes priority while active)
    pub last_ext_update: Option<Instant>,
    pub last_ext_video_id: String,
    pub ext_driving: bool,
    pub browser_bg_protected: bool,
    pub browser_bg_protected_sig: String,
    pub browser_bg_protected_title: String,
    pub active_ext_tab_id: Option<i64>,
    pub active_ext_playing_at: Option<Instant>,
    pub ext_has_captions: bool,
    pub ext_cc_user_enabled: bool,
    pub was_in_ad: bool,
    pub latest_smtc_snapshot: Option<SmtcSnapshot>,
    pub current_smtc_app_id: String,
    pub menu_smtc_apps: Vec<String>,
    pub autostart_enabled: bool,

    // Smooth pause fade, locked hover-dim, fullscreen auto-hide & toast
    pub paused_since: Option<Instant>,
    pub pause_fade_timer_armed: bool,
    pub idle_poll_timer_armed: bool,
    pub config_save_pending: bool,
    pub paused_fade_alpha: f32,
    pub hover_dim_alpha: f32,
    pub last_fs_check: Instant,
    pub in_fullscreen_app: bool,
    pub fullscreen_hidden: bool,
    pub in_size_move: bool,
    pub was_idle_trimmed: bool,
    pub toast_text: String,
    pub toast_until: Option<Instant>,

    // Async background channels (single-threaded Tokio Handle + graceful shutdown trigger)
    pub rt: tokio::runtime::Handle,
    pub _rt_shutdown: Option<tokio::sync::oneshot::Sender<()>>,
    pub fetcher: Arc<LyricsFetcher>,
    pub shared_ai_config: Arc<RwLock<AiConfig>>,
    pub smtc_ctrl: SmtcController,
    pub smtc_rx: UnboundedReceiver<SmtcSnapshot>,
    pub audio_ctrl: AudioCaptureController,
    pub dsp_rx: UnboundedReceiver<DspSyncEvent>,
    pub shared_vocal_energy: Arc<AtomicU32>,
    pub dsp_capture_state: AudioCaptureState,
    pub dsp_track_gen: u64,
    pub dsp_active_session_key: String,
    pub dsp_cc_grace_started_at: Option<Instant>,
    pub dsp_grace_timer_armed: bool,
    pub dsp_session_time_map: Option<LyricTimeMap>,
    pub dsp_pause_hold_sec: Option<f64>,
    pub dsp_plain_pos: Option<f64>,
    pub dsp_visual_offset_bias_sec: f64,
    pub dsp_last_lock_kind: Option<DspLockKind>,
    pub dsp_last_clock_sync: Instant,
    pub plain_upgraded_by_cc: bool,
    pub dsp_word_cache_key: String,
    pub dsp_word_cache_complete: bool,
    pub dsp_learned_from_cache: bool,
    pub dsp_applied_word_timings: bool,
    pub dsp_eligible_line_count: usize,
    pub dsp_learned_confidences: HashMap<usize, f32>,
    pub dsp_session_learned_words: HashMap<usize, (Option<String>, CachedLineWords)>,
    pub dsp_session_audible_sec: f64,
    pub dsp_worker_audible_sec: f64,
    pub dsp_word_attempt_recorded: bool,
    pub ext_rx: UnboundedReceiver<ExtensionMediaPacket>,
    pub control_rx: UnboundedReceiver<BridgeControlRequest>,
    pub diag_rx: UnboundedReceiver<tokio::sync::oneshot::Sender<DiagnosticsResponse>>,
    pub active_caption_video: Arc<Mutex<String>>,
    pub preferred_cc_lang: Arc<Mutex<(String, String)>>,
    pub lyrics_tx: WakeSender<LyricsReadyMsg>,
    pub lyrics_rx: UnboundedReceiver<LyricsReadyMsg>,
    pub notice_rx: UnboundedReceiver<String>,
    pub update_status: UpdateStatus,
    pub pending_release: Option<ReleaseInfo>,
    pub update_check_user_initiated: bool,
    pub startup_update_abort: Option<tokio::task::AbortHandle>,
    pub update_tx: WakeSender<UpdateEvent>,
    pub update_rx: UnboundedReceiver<UpdateEvent>,
}

impl AppState {
    fn set_active_caption_video(&self, video_id: &str) {
        if let Ok(mut guard) = self.active_caption_video.lock() {
            guard.clear();
            guard.push_str(video_id);
        }
    }

    fn set_preferred_cc_lang(&self, video_id: &str, iso_lang: &str) {
        if let Ok(mut guard) = self.preferred_cc_lang.lock() {
            guard.0.clear();
            guard.0.push_str(video_id);
            guard.1.clear();
            guard.1.push_str(iso_lang);
        }
    }

    pub fn show_toast(&mut self, msg: impl Into<String>) {
        self.toast_text = msg.into();
        self.toast_until = Some(Instant::now() + Duration::from_millis(2300));
        self.ensure_pacer();
    }

    pub fn ensure_pacer(&mut self) {
        if self.visible {
            self.was_idle_trimmed = false;
            self.pacer.set_active(true);
        }
    }

    pub fn stop_pacer(&mut self) {
        self.pacer.set_active(false);
    }

    pub fn flush_pending_config_save(&mut self) {
        if self.config_save_pending {
            self.config_save_pending = false;
            save_config(&self.cfg);
        }
    }

    pub fn apply_lock_style(&mut self, locked: bool, notify: bool) -> Vec<WindowAction> {
        self.cfg.locked = locked;
        save_config(&self.cfg);
        if notify {
            self.show_toast(if locked {
                "Đã khóa xuyên chuột & ẩn khung · Ctrl+Alt+L để mở"
            } else {
                "Đã mở khóa — Kéo khung đặt góc hoặc chuột phải để chỉnh"
            });
        }
        self.ensure_pacer();
        vec![WindowAction::ApplyLockAndTopmost {
            locked,
            always_on_top: self.cfg.always_on_top,
        }]
    }

    fn cancel_active_lookup(&mut self) {
        self.lookup_token += 1;
        self.lookup_in_flight = false;
        self.lookup_started_at = None;
        if let Some(handle) = self.active_lookup_handle.take() {
            handle.abort();
        }
    }

    fn extract_caption_excerpt(&self, video_id: &str) -> Vec<String> {
        let Some(ref rcc) = self.ref_cc else {
            return Vec::new();
        };
        if !video_id.is_empty() && rcc.video_id != video_id {
            return Vec::new();
        }
        let mut out = Vec::new();
        for cue in &rcc.cues {
            let t = cue.text.trim();
            if t.chars().count() < 3 {
                continue;
            }
            if t.starts_with('[') && t.ends_with(']') {
                continue;
            }
            if !out.iter().any(|x: &String| x.eq_ignore_ascii_case(t)) {
                out.push(t.to_string());
                if out.len() >= 8 {
                    break;
                }
            }
        }
        out
    }

    /// Shared track-identity & lyric-candidate reset called across every track transition
    /// (stop, SMTC change, video change, SPA identity upgrade, showcase enter, manual drop)
    /// so no stale metadata, candidate pool, or lookup state leaks across tracks.
    fn reset_track_lyric_state(&mut self, clear_ref_cc: bool) {
        self.flush_dsp_word_cache();
        self.reset_dsp_word_cache_state();
        self.resolved_title.clear();
        self.resolved_artist.clear();
        self.resolved_source.clear();
        self.resolved_providers.clear();
        self.resolved_keywords.clear();
        self.resolved_iso_lang.clear();
        self.ai_reason.clear();
        self.ai_ocr_text.clear();
        self.matched_title.clear();
        self.matched_artist.clear();
        self.pending_fallback_cc = None;
        if clear_ref_cc {
            self.ref_cc = None;
            self.cc_fetch_state.clear();
        }
        self.candidate_pool.clear();
        self.candidate_cc_scores.clear();
        self.active_candidate_idx = 0;
        self.plain_upgraded_by_cc = false;
        self.reset_audio_dsp_session();
        self.user_picked_candidate = false;
        self.pending_provider_sync_hint = None;
        self.sync_status_badge.clear();
        self.last_auto_aligned_key.clear();
        self.has_online_lyrics = false;
        self.suppress_cc_for_video.clear();
        self.is_reference_fallback = false;
        self.reference_orig_duration = None;
        self.bubbles.clear();
        self.lines.clear();
        self.renderer.clear_word_cache();
        self.set_preferred_cc_lang("", "");
    }

    pub fn clear_stopped_playback(&mut self) {
        self.cancel_active_lookup();
        self.clock.reset(0.0, false, 0.0, 1.0);
        self.reset_track_lyric_state(true);
        self.track_title.clear();
        self.track_artist.clear();
        self.track_sig.clear();
        self.current_track_ctx = TrackContext::default();
        self.source_badge.clear();
        self.last_ext_video_id.clear();
        self.set_active_caption_video("");
        self.last_ext_update = None;
        self.ext_driving = false;
        self.browser_bg_protected = false;
        self.browser_bg_protected_sig.clear();
        self.browser_bg_protected_title.clear();
        self.active_ext_tab_id = None;
        self.active_ext_playing_at = None;
        self.last_live_caption.clear();
        self.audio_ctrl.stop_capture();
        self.dsp_capture_state = AudioCaptureState::Idle;
        self.reset_audio_dsp_session();
        self.ext_has_captions = false;
        self.ext_cc_user_enabled = false;
        self.was_in_ad = false;
        self.has_manual_override = false;
        self.is_live_wall_mode = false;
        self.current_offset_ms = 0;
        self.current_time_map = LyricTimeMap::default();
        self.current_version_kind = VersionKind::Original;
        self.playback_stopped = true;
        self.status_hint =
            "Đang chờ nhạc từ YouTube / Spotify...\nChuột phải để chạy thử hoặc tùy chỉnh"
                .to_string();
        self.ensure_pacer();
    }

    pub fn apply_smtc_snapshot(&mut self, snap: SmtcSnapshot) {
        self.current_smtc_app_id = snap.source_app_id.clone();

        if snap.is_stopped {
            if !self.track_sig.is_empty() || !self.bubbles.is_empty() {
                self.clear_stopped_playback();
            }
            return;
        }

        self.playback_stopped = false;
        let sig = track_signature(&snap.title, &snap.artist);
        let dur_jumped = self.clock.duration > 5.0
            && snap.duration > 5.0
            && (snap.duration - self.clock.duration).abs() > 12.0;
        let changed = sig != self.track_sig || dur_jumped;

        if changed {
            self.cancel_active_lookup();
            self.reset_track_lyric_state(true);
            self.track_title = snap.title.clone();
            self.track_artist = snap.artist.clone();
            self.track_sig = sig.clone();
            self.current_version_kind =
                classify_version_kind(&detect_version_tags(&format!("{} {}", snap.title, snap.artist)));
            self.is_live_wall_mode = false;
            self.ext_has_captions = false;
            self.ext_cc_user_enabled = false;
            self.has_manual_override = has_manual_override(&sig, snap.duration);
            self.last_ext_video_id.clear();
            self.set_active_caption_video("");
            self.current_time_map = self.cfg.get_track_time_map(&sig, snap.duration);
            self.current_offset_ms = self.current_time_map.offset_ms;
            self.lines.clear();
            self.renderer.clear_word_cache();
            self.source_badge = friendly_app_label(&snap.source_app_id);
            self.clock
                .reset(snap.position, snap.is_playing, snap.duration, snap.playback_rate);
            if snap.is_playing {
                let ts_opt = (snap.last_updated_unix_ms > 0).then_some(snap.last_updated_unix_ms);
                self.clock.sync_position(snap.position, ts_opt, true);
            }
            let ctx = TrackContext {
                source_site: snap.source_app_id.clone(),
                title: snap.title,
                artist: snap.artist,
                album: snap.album,
                duration: snap.duration,
                manual_override: self.cfg.get_track_query_override(&sig),
                ..Default::default()
            };
            self.current_track_ctx = ctx.clone();
            self.trigger_async_lyrics_lookup(ctx, false, false);
        } else {
            if snap.duration > 5.0 {
                self.clock.duration = snap.duration;
            }
            self.clock.set_playback_rate(snap.playback_rate);
            self.clock.set_playing(snap.is_playing);
            if snap.last_updated_unix_ms > 0 || !snap.is_playing {
                let prev_t = self.clock.current_time();
                let ts_opt = (snap.last_updated_unix_ms > 0).then_some(snap.last_updated_unix_ms);
                self.clock.sync_position(snap.position, ts_opt, false);
                if (self.clock.current_time() - prev_t).abs() > 1.0
                    && !self.dsp_active_session_key.is_empty()
                {
                    self.dsp_pause_hold_sec = None;
                    self.audio_ctrl.sync_clock(
                        self.dsp_track_gen,
                        self.clock.current_time(),
                        self.clock.playback_rate(),
                        true,
                    );
                }
            }
        }

        self.ensure_pacer();
    }

    pub fn snap_to_corner(&mut self, corner: &str) -> Vec<WindowAction> {
        self.cfg.corner = corner.to_string();
        let (x, y) = compute_corner_pos(Some(self.hwnd), corner, self.cfg.width, self.cfg.height);
        self.cfg.x = x;
        self.cfg.y = y;
        self.cfg.has_saved_pos = true;
        save_config(&self.cfg);
        self.ensure_pacer();
        vec![WindowAction::MoveWindow {
            x,
            y,
            width: self.cfg.width,
            height: self.cfg.height,
        }]
    }

    pub fn effective_lyric_time(&self) -> f64 {
        let media_t = self.clock.current_time();
        if self.is_live_wall_mode || self.showcase_active {
            (media_t + (self.current_offset_ms as f64) / 1000.0).max(0.0)
        } else if self.active_candidate_is_plain() {
            if let Some(plain_t) = self.dsp_plain_pos {
                plain_t.max(0.0)
            } else {
                self.current_time_map.media_to_lyric(media_t)
            }
        } else {
            let tm = self
                .dsp_session_time_map
                .as_ref()
                .unwrap_or(&self.current_time_map);
            let mut eff = (tm.media_to_lyric(media_t) + self.dsp_visual_offset_bias_sec).max(0.0);
            if let Some(hold) = self.dsp_pause_hold_sec {
                eff = eff.min(hold);
            }
            eff
        }
    }

    pub(crate) fn active_candidate_is_plain(&self) -> bool {
        let cand_is_plain = self
            .candidate_pool
            .get(self.active_candidate_idx)
            .is_some_and(|c| c.is_plain);
        is_effective_plain(
            cand_is_plain,
            self.plain_upgraded_by_cc,
            self.current_time_map.effective_auto_sync_source(),
        )
    }

    pub(crate) fn active_candidate_can_learn_words(&self) -> bool {
        let Some(cand) = self.candidate_pool.get(self.active_candidate_idx) else {
            return false;
        };
        cand.format == LyricFormat::Lrc
            && !cand.is_plain
            && cand.provider != "override"
            && !self.has_manual_override
            && !lrc_has_enhanced_word_tags(&cand.raw_lrc)
            && count_eligible_word_lines(&self.lines, &self.bubbles) > 0
    }

    fn current_candidate_dsp_word_cache_key(&self) -> Option<String> {
        let cand = self.candidate_pool.get(self.active_candidate_idx)?;
        Some(dsp_word_cache_key(
            &self.last_ext_video_id,
            &self.track_sig,
            self.clock.duration,
            &cand.provider,
            &cand.raw_lrc,
        ))
    }

    pub(crate) fn reset_dsp_word_cache_state(&mut self) {
        self.dsp_word_cache_key.clear();
        self.dsp_word_cache_complete = false;
        self.dsp_learned_from_cache = false;
        self.dsp_applied_word_timings = false;
        self.dsp_eligible_line_count = 0;
        self.dsp_learned_confidences.clear();
        self.dsp_session_learned_words.clear();
        self.dsp_session_audible_sec = 0.0;
        self.dsp_worker_audible_sec = 0.0;
        self.dsp_word_attempt_recorded = false;
    }

    fn restore_active_candidate_lrc_bubbles(&mut self) {
        let Some(cand) = self.candidate_pool.get(self.active_candidate_idx).cloned() else {
            return;
        };
        let fmt = if cand.is_plain {
            LyricFormat::Plain
        } else {
            cand.format
        };
        let dur_hint = if self.clock.duration > 5.0 {
            self.clock.duration
        } else {
            cand.duration
        };
        let restored = parse_any_lyrics(&cand.raw_lrc, fmt, cand.secondary_lrc.as_deref(), dur_hint);
        if !restored.bubbles.is_empty() {
            self.bubbles = restored.bubbles;
            self.lines = restored.lines;
            self.renderer.clear_word_cache();
        }
    }

    pub(crate) fn apply_dsp_word_cache_if_eligible(&mut self) {
        if !self.cfg.auto_sync_with_audio
            || !self.has_online_lyrics
            || self.showcase_active
            || self.is_live_wall_mode
            || !self.active_candidate_can_learn_words()
        {
            return;
        }
        let Some(key) = self.current_candidate_dsp_word_cache_key() else {
            return;
        };
        if key == self.dsp_word_cache_key {
            return;
        }
        self.dsp_word_cache_key = key.clone();
        self.dsp_word_cache_complete = false;
        self.dsp_learned_from_cache = false;
        self.dsp_applied_word_timings = false;
        self.dsp_eligible_line_count = count_eligible_word_lines(&self.lines, &self.bubbles);
        self.dsp_learned_confidences.clear();
        self.dsp_session_learned_words.clear();
        self.dsp_session_audible_sec = 0.0;
        self.dsp_worker_audible_sec = 0.0;
        self.dsp_word_attempt_recorded = false;

        if let Some(entry) = load_dsp_word_cache_in(&dsp_word_cache_dir(), &key) {
            let (confs, applied) =
                apply_dsp_word_cache_entry(&self.lines, &mut self.bubbles, &entry);
            self.dsp_word_cache_complete = entry.complete;
            self.dsp_learned_from_cache = !entry.lines.is_empty() && applied > 0;
            self.dsp_applied_word_timings = applied > 0;
            self.dsp_learned_confidences = confs;
            if applied > 0 {
                self.renderer.clear_word_cache();
            }
            logger::log_info(&format!(
                "DSP word cache warm-start: applied={} cached_lines={} complete={}",
                applied,
                entry.lines.len(),
                entry.complete
            ));
        }
        self.update_dsp_status_badge();
    }

    pub fn flush_dsp_word_cache(&mut self) {
        let dir = dsp_word_cache_dir();
        let total_audible_sec = self.dsp_session_audible_sec + self.dsp_worker_audible_sec;
        let saved = flush_dsp_word_cache_in(
            &dir,
            &self.dsp_word_cache_key,
            &mut self.dsp_word_cache_complete,
            self.dsp_eligible_line_count,
            &mut self.dsp_session_learned_words,
            total_audible_sec,
            &mut self.dsp_word_attempt_recorded,
        );
        if saved {
            logger::log_info(&format!(
                "DSP word cache flushed: key={} words={}/{} complete={}",
                self.dsp_word_cache_key,
                self.dsp_learned_confidences.len(),
                self.dsp_eligible_line_count,
                self.dsp_word_cache_complete
            ));
        }
    }

    fn delete_current_dsp_word_cache(&self) {
        let key_opt = if !self.dsp_word_cache_key.is_empty() {
            Some(self.dsp_word_cache_key.clone())
        } else {
            self.current_candidate_dsp_word_cache_key()
        };
        if let Some(key) = key_opt {
            delete_dsp_word_cache_in(&dsp_word_cache_dir(), &key);
        }
    }

    pub fn reset_audio_dsp_session(&mut self) {
        commit_worker_audible_progress(
            &mut self.dsp_session_audible_sec,
            &mut self.dsp_worker_audible_sec,
        );
        self.dsp_track_gen = self.dsp_track_gen.wrapping_add(1);
        self.dsp_session_time_map = None;
        self.dsp_pause_hold_sec = None;
        self.dsp_plain_pos = None;
        self.dsp_visual_offset_bias_sec = 0.0;
        self.dsp_last_lock_kind = None;
        self.dsp_active_session_key.clear();
        self.dsp_cc_grace_started_at = None;
        if self.sync_status_badge.starts_with("🎧 DSP:") {
            self.sync_status_badge.clear();
        }
    }

    pub(crate) fn should_run_audio_dsp(&self, now: Instant) -> DspRunDecision {
        let grace_elapsed_ms = self
            .dsp_cc_grace_started_at
            .map(|t| now.saturating_duration_since(t).as_millis() as u64)
            .unwrap_or(0);
        let input = DspRunInput {
            auto_sync_with_audio: self.cfg.auto_sync_with_audio,
            auto_sync_with_cc: self.cfg.auto_sync_with_cc,
            is_playing: self.clock.is_playing,
            playback_stopped: self.playback_stopped,
            visible: self.visible,
            fullscreen_hidden: self.fullscreen_hidden,
            showcase_active: self.showcase_active,
            is_live_wall_mode: self.is_live_wall_mode,
            has_online_lyrics: self.has_online_lyrics,
            ext_has_captions: self.ext_has_captions,
            is_tts: self.last_ext_video_id.starts_with("tts:"),
            has_lines: !self.lines.is_empty(),
            has_manual_override: self.has_manual_override,
            user_customized_map: self.current_time_map.is_user_customized(),
            auto_sync_source: self.current_time_map.effective_auto_sync_source(),
            is_plain: self.active_candidate_is_plain(),
            can_learn_words: self.active_candidate_can_learn_words(),
            word_cache_complete: self.dsp_word_cache_complete,
            ext_driving: self.ext_driving,
            cc_fetch_state: self.cc_fetch_state.as_str(),
            grace_elapsed_ms,
            media_pos_sec: self.clock.current_time(),
        };
        evaluate_audio_dsp_decision(&input)
    }

    pub(crate) fn update_dsp_status_badge(&mut self) {
        let is_word_learn_only = self.current_time_map.effective_auto_sync_source()
            == AutoSyncSource::YoutubeCc
            && !self.dsp_active_session_key.is_empty();
        if let Some(next_badge) = compute_dsp_status_badge(
            &self.sync_status_badge,
            self.cfg.auto_sync_with_audio,
            self.active_candidate_is_plain(),
            &self.dsp_capture_state,
            self.dsp_last_lock_kind,
            self.current_offset_ms,
            is_word_learn_only,
            self.dsp_learned_confidences.len(),
            self.dsp_eligible_line_count,
            self.dsp_word_cache_complete,
            self.dsp_applied_word_timings,
            self.dsp_learned_from_cache,
        ) {
            self.sync_status_badge = next_badge;
        }
    }

    pub fn refresh_audio_dsp_state(&mut self) -> Vec<WindowAction> {
        let mut actions = Vec::new();
        let now = Instant::now();
        if self.ext_driving
            && self.cfg.auto_sync_with_cc
            && self.cc_fetch_state.is_empty()
            && self.has_online_lyrics
            && self.dsp_cc_grace_started_at.is_none()
        {
            self.dsp_cc_grace_started_at = Some(now);
        }

        match self.should_run_audio_dsp(now) {
            DspRunDecision::Stop => {
                if self.dsp_grace_timer_armed {
                    self.dsp_grace_timer_armed = false;
                    actions.push(WindowAction::SetDspGraceTimer(false));
                }
                if !self.dsp_active_session_key.is_empty()
                    || self.dsp_capture_state != AudioCaptureState::Idle
                    || self.dsp_plain_pos.is_some()
                    || self.dsp_pause_hold_sec.is_some()
                {
                    self.flush_dsp_word_cache();
                    commit_worker_audible_progress(
                        &mut self.dsp_session_audible_sec,
                        &mut self.dsp_worker_audible_sec,
                    );
                    self.dsp_track_gen = self.dsp_track_gen.wrapping_add(1);
                    self.audio_ctrl.stop_capture();
                    self.dsp_capture_state = AudioCaptureState::Idle;
                    self.dsp_active_session_key.clear();
                    self.dsp_pause_hold_sec = None;
                    self.dsp_plain_pos = None;
                    self.update_dsp_status_badge();
                } else if self.cfg.auto_sync_with_audio
                    && self.dsp_word_cache_complete
                    && self.dsp_applied_word_timings
                {
                    self.update_dsp_status_badge();
                }
            }
            DspRunDecision::DeferForCcGrace => {
                if !self.dsp_active_session_key.is_empty()
                    || self.dsp_capture_state != AudioCaptureState::Idle
                {
                    self.flush_dsp_word_cache();
                    commit_worker_audible_progress(
                        &mut self.dsp_session_audible_sec,
                        &mut self.dsp_worker_audible_sec,
                    );
                    self.dsp_track_gen = self.dsp_track_gen.wrapping_add(1);
                    self.audio_ctrl.stop_capture();
                    self.dsp_capture_state = AudioCaptureState::Idle;
                    self.dsp_active_session_key.clear();
                }
                if !self.dsp_grace_timer_armed {
                    self.dsp_grace_timer_armed = true;
                    actions.push(WindowAction::SetDspGraceTimer(true));
                }
            }
            DspRunDecision::Run {
                mode,
                start_in_mid_mode,
            } => {
                if self.dsp_grace_timer_armed {
                    self.dsp_grace_timer_armed = false;
                    actions.push(WindowAction::SetDspGraceTimer(false));
                }
                let session_key = if mode == DspSessionMode::WordLearnOnly {
                    format!(
                        "{}|{}|{}|{:?}|{:?}|{}|{}|{:.3}|{}|{}",
                        self.track_sig,
                        self.last_ext_video_id,
                        self.active_candidate_idx,
                        mode,
                        self.current_time_map.effective_auto_sync_source(),
                        self.current_offset_ms,
                        self.current_time_map.anchors.len(),
                        self.current_time_map.lyric_rate,
                        self.ext_driving,
                        self.current_smtc_app_id
                    )
                } else {
                    format!(
                        "{}|{}|{}|{:?}|{}|{}",
                        self.track_sig,
                        self.last_ext_video_id,
                        self.active_candidate_idx,
                        mode,
                        self.ext_driving,
                        self.current_smtc_app_id
                    )
                };
                if session_key != self.dsp_active_session_key {
                    commit_worker_audible_progress(
                        &mut self.dsp_session_audible_sec,
                        &mut self.dsp_worker_audible_sec,
                    );
                    self.dsp_track_gen = self.dsp_track_gen.wrapping_add(1);
                    self.dsp_active_session_key = session_key;
                    self.dsp_pause_hold_sec = None;
                    self.dsp_plain_pos = None;
                    self.dsp_last_clock_sync = now;
                    let learns_words = matches!(
                        mode,
                        DspSessionMode::LiveAlignAndLearn | DspSessionMode::WordLearnOnly
                    );
                    let (words_per_line, learned_confidences) = if learns_words {
                        if self.dsp_word_cache_key.is_empty() {
                            if let Some(key) = self.current_candidate_dsp_word_cache_key() {
                                self.dsp_word_cache_key = key;
                                self.dsp_word_cache_complete = false;
                                self.dsp_learned_from_cache = false;
                                self.dsp_applied_word_timings = false;
                                self.dsp_learned_confidences.clear();
                                self.dsp_session_learned_words.clear();
                                self.dsp_session_audible_sec = 0.0;
                                self.dsp_worker_audible_sec = 0.0;
                                self.dsp_word_attempt_recorded = false;
                            }
                        }
                        self.dsp_eligible_line_count =
                            count_eligible_word_lines(&self.lines, &self.bubbles);
                        (
                            build_words_per_line(&self.lines, &self.bubbles),
                            self.dsp_learned_confidences.clone(),
                        )
                    } else {
                        (Vec::new(), HashMap::new())
                    };
                    let sess = DspTrackSession {
                        track_gen: self.dsp_track_gen,
                        smtc_app_id: self.current_smtc_app_id.clone(),
                        ext_driving: self.ext_driving,
                        mode,
                        duration_sec: self.clock.duration,
                        initial_offset_sec: self.current_time_map.offset_ms as f64 / 1000.0,
                        lyric_rate: self.current_time_map.lyric_rate,
                        anchors: self.current_time_map.anchors.clone(),
                        start_in_mid_mode,
                        media_anchor_sec: self.clock.current_time(),
                        playback_rate: self.clock.playback_rate(),
                        lines: self.lines.clone(),
                        words_per_line,
                        learned_confidences,
                    };
                    self.audio_ctrl.start_session(sess);
                    self.update_dsp_status_badge();
                }
            }
        }
        actions
    }

    pub fn set_auto_sync_with_audio(&mut self, enabled: bool) -> Vec<WindowAction> {
        if enabled == self.cfg.auto_sync_with_audio {
            return Vec::new();
        }
        if !enabled {
            self.flush_dsp_word_cache();
        }
        self.cfg.auto_sync_with_audio = enabled;
        save_config(&self.cfg);
        if !enabled {
            self.audio_ctrl.stop_capture();
            self.dsp_capture_state = AudioCaptureState::Idle;
            self.reset_audio_dsp_session();
            if reset_time_map_if_source_matches(&mut self.current_time_map, AutoSyncSource::AudioDsp)
            {
                self.current_offset_ms = 0;
                self.persist_current_time_map();
            }
            if self.dsp_applied_word_timings {
                self.restore_active_candidate_lrc_bubbles();
            }
            self.reset_dsp_word_cache_state();
        } else {
            self.apply_dsp_word_cache_if_eligible();
        }
        let actions = self.refresh_audio_dsp_state();
        self.ensure_pacer();
        actions
    }

    pub fn set_auto_sync_with_cc(&mut self, enabled: bool) -> Vec<WindowAction> {
        if enabled == self.cfg.auto_sync_with_cc {
            return Vec::new();
        }
        self.cfg.auto_sync_with_cc = enabled;
        save_config(&self.cfg);
        self.last_auto_aligned_key.clear();
        if enabled {
            self.reconcile_lyrics_and_cc(false);
        } else if reset_time_map_if_source_matches(
            &mut self.current_time_map,
            AutoSyncSource::YoutubeCc,
        ) {
            self.current_offset_ms = 0;
            self.persist_current_time_map();
            if !self.sync_status_badge.starts_with("🎧 DSP:") {
                self.sync_status_badge.clear();
            }
        }
        let actions = self.refresh_audio_dsp_state();
        self.ensure_pacer();
        actions
    }

    pub fn audio_dsp_diag_summary(&self) -> String {
        let state_str = match &self.dsp_capture_state {
            AudioCaptureState::Idle => "Idle".to_string(),
            AudioCaptureState::Listening { app_label } => format!("Listening({app_label})"),
            AudioCaptureState::StandbyNoTarget => "StandbyNoTarget".to_string(),
            AudioCaptureState::StandbyUnsupportedOs => "StandbyUnsupportedOs".to_string(),
        };
        format!(
            "enabled={} | state={} | source={:?} | lock={:?} | words={}/{} | cache_complete={}",
            self.cfg.auto_sync_with_audio,
            state_str,
            self.current_time_map.effective_auto_sync_source(),
            self.dsp_last_lock_kind,
            self.dsp_learned_confidences.len(),
            self.dsp_eligible_line_count,
            self.dsp_word_cache_complete
        )
    }

    fn persist_current_time_map(&mut self) {
        if !self.track_sig.is_empty() && !self.showcase_active && self.track_sig != "showcase" {
            self.cfg.set_track_time_map_for(
                &self.last_ext_video_id,
                &self.track_sig,
                self.clock.duration,
                &self.current_time_map,
            );
            save_config(&self.cfg);
        }
    }

    pub fn adjust_offset(&mut self, delta_ms: i32, reset: bool) {
        let next = if reset {
            0
        } else {
            self.current_offset_ms
                .saturating_add(delta_ms)
                .clamp(MIN_OFFSET_MS, MAX_OFFSET_MS)
        };
        self.current_offset_ms = next;
        self.current_time_map.set_offset_ms(next);
        self.reset_audio_dsp_session();
        self.persist_current_time_map();
        self.show_toast(format!(
            "Bù trễ lời: {}{:.2}s",
            if next >= 0 { "+" } else { "" },
            next as f64 / 1000.0
        ));
    }

    pub fn set_lyric_rate(&mut self, rate: f64, silent: bool) {
        let next = LyricTimeMap::sanitize_lyric_rate(rate);
        if (next - self.current_time_map.lyric_rate).abs() < 0.002 {
            return;
        }
        self.current_time_map.set_lyric_rate(next);
        self.reset_audio_dsp_session();
        self.persist_current_time_map();
        if !silent {
            self.show_toast(format!("Nhịp lời (Remix / Speed Up): {:.2}x", next));
        }
        self.ensure_pacer();
    }

    pub fn anchor_line_at_current_time(&mut self, line_idx: usize) {
        if self.showcase_active || self.is_live_wall_mode || self.lines.is_empty() {
            self.show_toast("Chưa có lời bài hát để neo nhịp");
            return;
        }
        let clamped_idx = line_idx.min(self.lines.len() - 1);
        let lyric_sec = self.lines[clamped_idx].start_time;
        let media_sec = self.clock.current_time();
        let solved_rate = self
            .current_time_map
            .add_or_update_anchor(media_sec, lyric_sec);
        self.current_offset_ms = self.current_time_map.offset_ms;
        self.reset_audio_dsp_session();
        self.persist_current_time_map();
        let count = self.current_time_map.anchors.len();
        if let Some(r) = solved_rate {
            self.show_toast(format!(
                "Neo câu #{} · Tự khóa nhịp {:.2}x ({} điểm neo)",
                clamped_idx + 1,
                r,
                count
            ));
        } else {
            self.show_toast(format!(
                "Đã neo câu #{} tại {:.1}s ({} điểm neo)",
                clamped_idx + 1,
                media_sec,
                count
            ));
        }
        self.ensure_pacer();
    }

    /// Global hotkey `Ctrl+Alt+T`:
    /// - First tap anchors Line #1 (instant DJ-intro / MV-intro sync!)
    /// - Subsequent taps lock tempo drift: if lyrics just passed `prev` (<=2.5s, slowed/late audio)
    ///   anchor `prev`; otherwise pull `next_pos` forward (speed-up/early audio).
    ///   For big DJ drops or repeated choruses, click the exact line in the Extension Popup.
    pub fn tap_sync_hotkey(&mut self) {
        if self.showcase_active || self.is_live_wall_mode || self.lines.is_empty() {
            self.show_toast("Chưa có lời bài hát để neo nhịp");
            return;
        }
        if self.current_time_map.anchors.is_empty() {
            self.anchor_line_at_current_time(0);
            return;
        }
        let eff_t = self.effective_lyric_time();
        let next_pos = self.lines.partition_point(|l| l.start_time <= eff_t);
        let chosen = if next_pos == 0 {
            0
        } else if next_pos >= self.lines.len() {
            self.lines.len() - 1
        } else {
            let prev = next_pos - 1;
            let elapsed_in_prev = (eff_t - self.lines[prev].start_time).max(0.0);
            let line_span = (self.lines[next_pos].start_time - self.lines[prev].start_time).max(0.5);
            if elapsed_in_prev <= (line_span * 0.42).min(2.2) {
                prev
            } else {
                next_pos
            }
        };
        self.anchor_line_at_current_time(chosen);
    }

    pub fn clear_time_anchors(&mut self, reset_rate: bool) {
        self.current_time_map.anchors.clear();
        if reset_rate {
            self.current_time_map.lyric_rate = 1.0;
            self.current_time_map.offset_ms = 0;
            self.current_offset_ms = 0;
            self.delete_current_dsp_word_cache();
            if self.dsp_applied_word_timings {
                self.restore_active_candidate_lrc_bubbles();
            }
            self.reset_dsp_word_cache_state();
        }
        self.current_time_map.set_auto_synced(AutoSyncSource::None);
        self.reset_audio_dsp_session();
        self.persist_current_time_map();
        self.show_toast(if reset_rate {
            "Đã đặt lại toàn bộ đồng bộ Remix (1.00x · 0.00s)"
        } else {
            "Đã xóa các điểm neo Remix"
        });
        self.ensure_pacer();
    }

    pub fn save_warped_override(&mut self) {
        let has_key = !self.track_sig.is_empty()
            || (!self.last_ext_video_id.is_empty() && !self.last_ext_video_id.starts_with("tts:"));
        if !has_key
            || self.showcase_active
            || self.is_live_wall_mode
            || self.lines.is_empty()
        {
            self.show_toast("Chưa có lời bài hát hợp lệ để lưu .lrc");
            return;
        }
        let warped_lrc = export_warped_lrc(&self.lines, &self.bubbles, &self.current_time_map);
        if warped_lrc.trim().is_empty() {
            return;
        }
        let dur = self.clock.duration;
        self.flush_dsp_word_cache();
        self.reset_dsp_word_cache_state();
        save_manual_override_for(&self.last_ext_video_id, &self.track_sig, dur, &warped_lrc);
        self.candidate_pool.clear();
        self.candidate_cc_scores.clear();
        self.sync_status_badge.clear();
        self.last_auto_aligned_key.clear();
        self.current_time_map = LyricTimeMap::default();
        self.current_offset_ms = 0;
        self.persist_current_time_map();
        let parsed = parse_lrc_full(&warped_lrc, if dur > 5.0 { dur } else { 180.0 });
        self.bubbles = parsed.bubbles;
        self.lines = parsed.lines;
        self.has_manual_override = true;
        self.has_online_lyrics = false;
        self.is_reference_fallback = false;
        if !self.last_ext_video_id.is_empty() && !self.last_ext_video_id.starts_with("tts:") {
            self.set_active_caption_video(&self.last_ext_video_id);
        }
        self.source_badge = "LRC Remix Đã Lưu".to_string();
        self.renderer.clear_word_cache();
        self.show_toast("Đã lưu bản lời Remix cố định (.lrc) cho bài này!");
        self.ensure_pacer();
    }

    pub fn toggle_showcase(&mut self) -> Vec<WindowAction> {
        let mut actions = Vec::new();
        if self.showcase_active {
            self.showcase_active = false;
            self.showcase_prev_video_id.clear();
            self.showcase_prev_sig.clear();
            self.reset_track_lyric_state(true);
            self.set_active_caption_video("");
            self.track_sig.clear();
            self.last_ext_video_id.clear();
            if let Some(smtc_snap) = self
                .latest_smtc_snapshot
                .clone()
                .filter(|s| s.is_playing && !s.is_stopped)
            {
                self.ext_driving = false;
                self.last_ext_update = None;
                self.apply_smtc_snapshot(smtc_snap);
            } else {
                self.clear_stopped_playback();
            }
            self.show_toast("Đã tắt chạy thử · Quay lại tự bắt nhạc");
        } else {
            self.showcase_prev_video_id = self.last_ext_video_id.clone();
            self.showcase_prev_sig = self.track_sig.clone();
            self.showcase_active = true;
            self.cancel_active_lookup();
            self.reset_track_lyric_state(true);
            self.current_track_ctx = TrackContext::default();
            self.has_manual_override = false;
            self.set_active_caption_video("");
            if !self.visible {
                self.visible = true;
                if !self.fullscreen_hidden {
                    actions.push(WindowAction::SetVisible(true));
                }
            }
            self.playback_stopped = false;
            self.is_live_wall_mode = false;
            self.track_title = "Đêm Cực Quang".to_string();
            self.track_artist = "Chế độ chạy thử · Enhanced LRC".to_string();
            self.track_sig = "showcase".to_string();
            self.source_badge = "Chạy thử".to_string();
            self.current_offset_ms = 0;
            self.current_time_map = LyricTimeMap::default();
            self.current_version_kind = VersionKind::Original;
            let synced = parse_lrc_full(SHOWCASE_ENHANCED_LRC, 35.0);
            self.bubbles = synced.bubbles;
            self.lines = synced.lines;
            self.renderer.clear_word_cache();
            self.clock.reset(0.0, true, 35.0, 1.0);
            self.paused_since = None;
            self.paused_fade_alpha = 1.0;
            self.show_toast("Đang chạy thử hiệu ứng lời nhạc (Enhanced LRC)");
        }
        self.ensure_pacer();
        actions
    }

    fn current_query_override_key(&self) -> String {
        if !self.last_ext_video_id.is_empty() && !self.last_ext_video_id.starts_with("tts:") {
            format!("vid:{}", self.last_ext_video_id)
        } else {
            self.track_sig.clone()
        }
    }

    pub fn trigger_async_lyrics_lookup(
        &mut self,
        ctx: TrackContext,
        bypass_cache: bool,
        force_ai: bool,
    ) {
        let ai_cfg = self.cfg.ai_config();
        let proactive_ai = crate::lyrics::should_run_proactive_ai(&ctx, &ai_cfg);
        let debounce_ms = if force_ai || !proactive_ai {
            0
        } else if ctx.video_frame_jpeg.is_some() || ctx.video_id.is_empty() {
            450
        } else {
            750
        };
        self.trigger_async_lyrics_lookup_with_debounce(ctx, bypass_cache, force_ai, debounce_ms);
    }

    pub fn trigger_async_lyrics_lookup_with_debounce(
        &mut self,
        mut ctx: TrackContext,
        bypass_cache: bool,
        force_ai: bool,
        debounce_ms: u64,
    ) {
        self.cancel_active_lookup();
        let token = self.lookup_token;
        if ctx.caption_excerpt.is_empty() {
            ctx.caption_excerpt = self.extract_caption_excerpt(&ctx.video_id);
        }
        let fetcher = self.fetcher.clone();
        let pcfg = self.cfg.provider_config();
        let ai_cfg = self.cfg.ai_config();
        let proactive_ai = crate::lyrics::should_run_proactive_ai(&ctx, &ai_cfg);
        let tx = self.lyrics_tx.clone();
        self.status_hint = if force_ai || proactive_ai {
            if ai_cfg.send_images {
                format!("🤖 AI đang phân tích bài & ảnh video: {}...", ctx.title)
            } else {
                format!("🤖 AI đang nhận diện bài: {}...", ctx.title)
            }
        } else {
            format!("Đang tìm lời: {}...", ctx.title)
        };

        self.lookup_in_flight = true;
        self.lookup_started_at = Some(Instant::now());
        let handle = self.rt.spawn(async move {
            let outcome = fetcher
                .match_track_with_context(ctx, bypass_cache, force_ai, debounce_ms, pcfg, ai_cfg)
                .await;
            let _ = tx.send(LyricsReadyMsg {
                lookup_token: token,
                outcome,
            });
        });
        self.active_lookup_handle = Some(handle);
    }

    fn not_found_status_hint(&self, is_non_music: bool) -> String {
        if is_non_music {
            if self.cc_fetch_state == "none" {
                "Video không phải nhạc và không có phụ đề CC".to_string()
            } else {
                "Video không phải nhạc · Bật nút CC trên YouTube để hiện phụ đề".to_string()
            }
        } else if self.cc_fetch_state == "none" {
            "Chưa tìm thấy lời (video không có CC) · Sửa tên bài, bật AI hoặc kéo thả .lrc"
                .to_string()
        } else {
            "Chưa tìm thấy lời · Bật nút CC trên YouTube để hiện phụ đề, sửa tên bài hoặc kéo thả .lrc"
                .to_string()
        }
    }

    /// Activates YouTube CC fallback when online lyrics are unavailable:
    /// 1) Buffered manual CC (matching expected language, or any language if user explicitly turned CC ON)
    /// 2) Full `self.ref_cc` cues (Manual or Auto-ASR) whenever user explicitly turned YouTube `[CC]` ON!
    fn maybe_activate_user_cc_fallback(&mut self) -> bool {
        if self.has_online_lyrics
            || self.has_manual_override
            || self.ext_has_captions
            || self.showcase_active
            || self.last_ext_video_id.is_empty()
            || self.last_ext_video_id.starts_with("tts:")
        {
            return false;
        }
        let vid = self.last_ext_video_id.clone();

        if let Some((fallback_cues, fallback_lang)) = self.pending_fallback_cc.take() {
            if self.ext_cc_user_enabled
                || cc_lang_matches_expected(fallback_lang.as_deref(), &self.resolved_iso_lang)
            {
                return self.apply_youtube_captions(
                    &vid,
                    &fallback_cues,
                    fallback_lang.as_deref(),
                    None,
                    false,
                );
            }
        }

        if self.ext_cc_user_enabled {
            if let Some((cues, lang, is_asr)) = self
                .ref_cc
                .as_ref()
                .filter(|r| r.video_id == vid && !r.cues.is_empty())
                .map(|r| (r.cues.clone(), r.lang.clone(), r.is_asr))
            {
                if self.apply_youtube_captions(&vid, &cues, lang.as_deref(), None, false) {
                    if is_asr {
                        self.source_badge = match lang.as_deref() {
                            Some(l) if !l.is_empty() => format!("YouTube CC (Auto · {l})"),
                            _ => "YouTube CC (Auto)".to_string(),
                        };
                    }
                    return true;
                }
            }
        }

        false
    }

    fn apply_youtube_captions(
        &mut self,
        video_id: &str,
        cues: &[YoutubeCaptionCue],
        captions_lang: Option<&str>,
        source_site: Option<&str>,
        cancel_online_lookup: bool,
    ) -> bool {
        if cues.is_empty() {
            return false;
        }
        let parsed = parse_youtube_captions_full(cues);
        if parsed.bubbles.is_empty() {
            return false;
        }
        if cancel_online_lookup {
            self.cancel_active_lookup();
        }
        self.is_live_wall_mode = false;
        self.ext_has_captions = true;
        if !video_id.starts_with("tts:") {
            self.set_active_caption_video(video_id);
        }
        self.bubbles = parsed.bubbles;
        self.lines = parsed.lines;
        self.renderer.clear_word_cache();
        self.source_badge = match captions_lang {
            Some("tts") => match source_site {
                Some(site) if !site.is_empty() => format!("TTS · {site}"),
                _ => "TTS Đọc Trang".to_string(),
            },
            Some(lang) if !lang.is_empty() => format!("YouTube CC ({lang})"),
            _ => "YouTube CC".to_string(),
        };
        self.status_hint.clear();
        true
    }

    pub fn apply_dropped_lrc_file(&mut self, path_str: &str) {
        let lower = path_str.to_lowercase();
        if !lower.ends_with(".lrc")
            && !lower.ends_with(".txt")
            && !lower.ends_with(".ttml")
            && !lower.ends_with(".yrc")
            && !lower.ends_with(".krc")
        {
            self.show_toast("Hỗ trợ kéo thả tệp .lrc, .ttml, .yrc, .krc hoặc .txt");
            return;
        }
        // Read via File::open + Read::take(MAX+1) to eliminate metadata/read TOCTOU races
        const MAX_DROP_BYTES: u64 = 2 * 1024 * 1024;
        let Ok(file) = fs::File::open(path_str) else {
            self.show_toast("Không đọc được tệp lời nhạc");
            return;
        };
        let mut raw_bytes = Vec::new();
        if std::io::Read::read_to_end(&mut std::io::Read::take(file, MAX_DROP_BYTES + 1), &mut raw_bytes).is_err() {
            self.show_toast("Không đọc được tệp lời nhạc");
            return;
        }
        if raw_bytes.len() as u64 > MAX_DROP_BYTES {
            self.show_toast("Tệp lời nhạc quá lớn (tối đa 2 MB)");
            return;
        }

        let decoded_str = if raw_bytes.starts_with(b"krc1") {
            match decrypt_kugou_krc_bytes(&raw_bytes) {
                Some(s) => s,
                None => {
                    self.show_toast("Không giải mã được tệp .krc");
                    return;
                }
            }
        } else {
            match String::from_utf8(raw_bytes) {
                Ok(s) => s,
                Err(_) => {
                    self.show_toast("Tệp lời nhạc phải dùng mã hóa UTF-8");
                    return;
                }
            }
        };

        let cleaned = decoded_str.trim_start_matches('\u{feff}').trim();
        if cleaned.is_empty() {
            return;
        }

        let fmt = detect_lyric_format(cleaned);
        let dur = if self.clock.duration > 5.0 {
            self.clock.duration
        } else {
            180.0
        };
        let parsed = parse_any_lyrics(cleaned, fmt, None, dur);
        if parsed.bubbles.is_empty() {
            self.show_toast("Tệp không có dòng lời hợp lệ");
            return;
        }

        let saved_permanently =
            !self.track_sig.is_empty() && !self.showcase_active && self.track_sig != "showcase";
        if saved_permanently {
            save_manual_override_for(
                &self.last_ext_video_id,
                &self.track_sig,
                self.clock.duration,
                cleaned,
            );
        }
        self.cancel_active_lookup();
        self.showcase_active = false;
        self.showcase_prev_video_id.clear();
        self.showcase_prev_sig.clear();
        self.reset_track_lyric_state(false);
        self.is_live_wall_mode = false;
        self.ext_has_captions = false;
        self.resolved_source = "Tệp .lrc cục bộ".to_string();
        self.has_manual_override = saved_permanently;
        self.current_time_map = LyricTimeMap::default();
        self.current_offset_ms = 0;
        self.persist_current_time_map();
        if self.playback_stopped {
            self.playback_stopped = false;
            self.paused_fade_alpha = 1.0;
            self.paused_since = Some(Instant::now());
        }
        if !self.last_ext_video_id.is_empty() && !self.last_ext_video_id.starts_with("tts:") {
            self.set_active_caption_video(&self.last_ext_video_id);
        }
        self.bubbles = parsed.bubbles;
        self.lines = parsed.lines;
        self.renderer.clear_word_cache();
        self.source_badge = match fmt {
            LyricFormat::Ttml => "TTML Cục Bộ".to_string(),
            LyricFormat::Yrc => "YRC Cục Bộ".to_string(),
            LyricFormat::Krc => "KRC Cục Bộ".to_string(),
            LyricFormat::Lrc => "LRC Cục Bộ".to_string(),
            LyricFormat::Plain => "Lời Cục Bộ (Ước lượng)".to_string(),
        };
        self.status_hint.clear();
        self.show_toast(if saved_permanently {
            "Đã gán & lưu tệp lời cho bài này!"
        } else {
            "Đã nạp tạm tệp lời (chưa có bài đang phát để lưu vĩnh viễn)"
        });
    }

    fn apply_online_candidate(&mut self, idx: usize, forced_cc_aligned: bool) -> bool {
        let Some(m) = self.candidate_pool.get(idx).cloned() else {
            return false;
        };
        let fmt = if m.is_plain {
            LyricFormat::Plain
        } else {
            m.format
        };
        let dur_hint = if self.clock.duration > 5.0 {
            self.clock.duration
        } else {
            m.duration
        };
        let synced = parse_any_lyrics(&m.raw_lrc, fmt, m.secondary_lrc.as_deref(), dur_hint);
        if synced.bubbles.is_empty() {
            return false;
        }
        self.flush_dsp_word_cache();
        self.reset_dsp_word_cache_state();
        self.active_candidate_idx = idx;
        self.pending_fallback_cc = None;
        self.ext_has_captions = false;
        self.is_live_wall_mode = false;
        self.has_online_lyrics = true;
        self.has_manual_override = m.provider == "override";
        self.is_reference_fallback = m.is_reference_fallback;
        self.reference_orig_duration = m.matched_duration;
        self.matched_title = m.matched_title.clone();
        self.matched_artist = m.matched_artist.clone();
        self.bubbles = synced.bubbles;
        self.lines = synced.lines;
        self.renderer.clear_word_cache();
        self.source_badge = format_display_badge(&m, self.has_manual_override, forced_cc_aligned);
        self.status_hint.clear();
        self.apply_dsp_word_cache_if_eligible();
        true
    }

    /// Unified bidirectional reconciliation between Online Lyrics (`candidate_pool`) and
    /// YouTube CC Reference (`ref_cc`), plus Cross-Provider Timing Calibration for Spotify/SMTC:
    /// - Runs identically whether CC arrives BEFORE online lyrics OR online lyrics arrive FIRST from cache!
    /// - Automatically switches to a better-matching candidate in `candidate_pool` if YT CC proves the
    ///   initial pick had wrong text.
    /// - Upgrades `Plain` lyrics to synced lyrics via Forced Alignment (`align_plain_to_cc`).
    /// - Aligns `Synced` lyrics (`TTML`/`YRC`/`KRC`/`LRC`) onto YT CC via `LyricTimeMap` while
    ///   preserving 100% of word-level karaoke timing AND respecting user manual adjustments!
    ///
    /// Returns `true` when YouTube CC alignment successfully matched & applied.
    pub fn reconcile_lyrics_and_cc(&mut self, force_resync: bool) -> bool {
        if self.showcase_active
            || self.is_live_wall_mode
            || self.has_manual_override
            || self.last_ext_video_id.starts_with("tts:")
            || !self.has_online_lyrics
            || self.candidate_pool.is_empty()
        {
            return false;
        }

        let matching_cc = self
            .ref_cc
            .as_ref()
            .filter(|cc| {
                !cc.video_id.is_empty()
                    && cc.video_id == self.last_ext_video_id
                    && cc_lang_matches_expected(cc.lang.as_deref(), &self.resolved_iso_lang)
            })
            .cloned();

        let key_vid = self.last_ext_video_id.clone();
        let key_auto = self.cfg.auto_sync_with_cc;
        let key_cc_len = matching_cc.as_ref().map(|c| c.cues.len()).unwrap_or(0);
        let key_is_asr = matching_cc.as_ref().is_some_and(|c| c.is_asr);
        let make_align_key = |cand_idx: usize| -> String {
            format!(
                "{key_vid}|cand:{cand_idx}|cc:{key_cc_len}|asr:{key_is_asr}|auto:{key_auto}|force:{force_resync}"
            )
        };
        let initial_align_key = make_align_key(self.active_candidate_idx);
        if !force_resync && self.last_auto_aligned_key == initial_align_key {
            return false;
        }

        // Build the CC token stream + inverted index ONCE and share it across all candidate scoring + alignment!
        let prepared_cc = matching_cc
            .as_ref()
            .and_then(|cc| PreparedCcIndex::build(&cc.cues));

        // Step A: Score all pooled candidates against YouTube CC for text verification
        if let (Some(ref cc), Some(ref prep)) = (&matching_cc, &prepared_cc) {
            if self.candidate_cc_scores.len() != self.candidate_pool.len()
                || self.candidate_cc_scores.iter().all(Option::is_none)
                || force_resync
            {
                self.candidate_cc_scores = self
                    .candidate_pool
                    .iter()
                    .map(|cand| {
                        score_candidate_against_cc_prepared(cand, &cc.cues, prep, cc.is_asr)
                    })
                    .collect();
            }

            // If user didn't manually lock a candidate, check if another pooled candidate matches CC far better!
            if !self.user_picked_candidate && self.candidate_pool.len() > 1 {
                let cur_sc = self
                    .candidate_cc_scores
                    .get(self.active_candidate_idx)
                    .copied()
                    .flatten();
                if let Some((best_i, best_sc)) = self
                    .candidate_cc_scores
                    .iter()
                    .enumerate()
                    .filter_map(|(i, s)| s.map(|v| (i, v)))
                    .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
                {
                    let cur_val = cur_sc.unwrap_or(0.0);
                    let clearly_better = best_i != self.active_candidate_idx
                        && best_sc >= 0.30
                        && (cur_val < 0.12 || best_sc >= cur_val + 0.22);
                    if clearly_better && self.apply_online_candidate(best_i, false) {
                        if !self.current_time_map.is_user_customized() {
                            self.current_time_map = LyricTimeMap::default();
                            self.current_offset_ms = 0;
                        }
                        let prov = provider_display_name(&self.candidate_pool[best_i].provider);
                        self.show_toast(format!(
                            "✓ YT CC xác thực: chuyển sang {prov} (khớp {}%)",
                            (best_sc * 100.0).round() as i32
                        ));
                    }
                }
            }
        }

        // Recompute align_key AFTER Step A so any auto-switched candidate index is accurately cached!
        let align_key = make_align_key(self.active_candidate_idx);

        let Some(active_cand) = self.candidate_pool.get(self.active_candidate_idx).cloned() else {
            return false;
        };

        // Step B: Plain lyrics -> upgrade to full SyncedLyrics via YouTube CC Forced Alignment!
        let user_customized = self.current_time_map.is_user_customized();
        if active_cand.is_plain {
            if self.cfg.auto_sync_with_cc && (!user_customized || force_resync) {
                if let (Some(ref cc), Some(ref prep)) = (&matching_cc, &prepared_cc) {
                    let dur = if self.clock.duration > 5.0 {
                        self.clock.duration
                    } else {
                        active_cand.duration
                    };
                    if let Some((synced, info)) = align_plain_to_cc_prepared(
                        &active_cand.raw_lrc,
                        &cc.cues,
                        prep,
                        cc.is_asr,
                        dur,
                    ) {
                        logger::log_info(&format!(
                            "Auto-sync {:?}: {} (overlap={:.0}%, {}/{} lines, res={:.2}s)",
                            info.mode,
                            info.summary_label,
                            info.text_overlap_ratio * 100.0,
                            info.matched_lines,
                            info.total_lines,
                            info.median_residual_sec
                        ));
                        self.bubbles = synced.bubbles;
                        self.lines = synced.lines;
                        self.plain_upgraded_by_cc = true;
                        self.renderer.clear_word_cache();
                        self.source_badge =
                            format_display_badge(&active_cand, self.has_manual_override, true);
                        self.sync_status_badge = info.summary_label.clone();
                        self.current_time_map = info.time_map;
                        self.current_offset_ms = self.current_time_map.offset_ms;
                        self.persist_current_time_map();
                        self.last_auto_aligned_key = align_key;
                        self.show_toast(info.summary_label);
                        self.ensure_pacer();
                        return true;
                    }
                }
            }
            self.sync_status_badge = if self.cc_fetch_state == "pot_gated" {
                "⚠ Lời thuần · Bật CC YouTube 1s để tự tạo timestamp".to_string()
            } else {
                "Lời thuần (ước lượng thời gian)".to_string()
            };
            self.last_auto_aligned_key = align_key;
            return false;
        }

        // Step C: Synced lyrics <-> YouTube CC Geometric Alignment (preserves word-level timing!)
        if self.cfg.auto_sync_with_cc {
            if let (Some(ref cc), Some(ref prep)) = (&matching_cc, &prepared_cc) {
                if let Some(aln) =
                    align_synced_to_cc_prepared(&self.lines, &cc.cues, prep, cc.is_asr)
                {
                    logger::log_info(&format!(
                        "Auto-sync {:?}: {} (overlap={:.0}%, {}/{} lines, res={:.2}s)",
                        aln.mode,
                        aln.summary_label,
                        aln.text_overlap_ratio * 100.0,
                        aln.matched_lines,
                        aln.total_lines,
                        aln.median_residual_sec
                    ));
                    if !user_customized || force_resync {
                        let changed = self.current_time_map != aln.time_map;
                        self.current_time_map = aln.time_map;
                        self.current_offset_ms = self.current_time_map.offset_ms;
                        self.persist_current_time_map();
                        self.sync_status_badge = aln.summary_label.clone();
                        self.last_auto_aligned_key = align_key;
                        if changed || force_resync {
                            self.show_toast(aln.summary_label);
                        }
                        self.ensure_pacer();
                        return true;
                    } else {
                        self.sync_status_badge = format!(
                            "✓ Khớp CC ({} câu) · Đang giữ chỉnh tay",
                            aln.matched_lines
                        );
                        self.last_auto_aligned_key = align_key;
                        return true;
                    }
                }
            }
        }

        // Step D: Fallback when YT CC isn't available/compatible -> Cross-Provider Calibration & status.
        // Never overwrite persisted user offset when an explicit `force_resync` (CMD_RESYNC_CC) found no YT CC!
        if !force_resync {
            if let Some(hint) = self.pending_provider_sync_hint.clone() {
                if !user_customized {
                    self.current_time_map = hint.time_map;
                    self.current_offset_ms = self.current_time_map.offset_ms;
                    self.persist_current_time_map();
                    self.sync_status_badge = hint.summary_label;
                    self.last_auto_aligned_key = align_key;
                    self.ensure_pacer();
                    return false;
                }
            }
        }

        if active_cand.consensus_count >= 1 {
            self.sync_status_badge =
                format!("✓ Đồng thuận {} nguồn", active_cand.consensus_count + 1);
        } else if !self.last_ext_video_id.is_empty()
            && self.cfg.auto_sync_with_cc
            && self.cc_fetch_state == "pot_gated"
            && matching_cc.is_none()
        {
            self.sync_status_badge = "⚠ Bật nút CC trên YouTube 1s để tự căn giờ".to_string();
        } else {
            self.sync_status_badge.clear();
        }
        self.last_auto_aligned_key = align_key;
        false
    }

    pub fn select_candidate_by_index(&mut self, idx: usize) {
        if idx >= self.candidate_pool.len() || self.showcase_active {
            return;
        }
        self.user_picked_candidate = true;
        if self.apply_online_candidate(idx, false) {
            self.plain_upgraded_by_cc = false;
            self.reset_audio_dsp_session();
            if !self.current_time_map.is_user_customized() {
                self.current_time_map = LyricTimeMap::default();
                self.current_offset_ms = 0;
            }
            self.last_auto_aligned_key.clear();
            self.reconcile_lyrics_and_cc(false);
            let prov = provider_display_name(&self.candidate_pool[idx].provider);
            self.show_toast(format!("Đã chuyển sang bản lời: {prov}"));
            self.ensure_pacer();
        }
    }

    pub fn trigger_update_check(&mut self, user_initiated: bool) {
        if matches!(
            self.update_status.stage,
            UpdateStage::Checking | UpdateStage::Downloading | UpdateStage::ReadyToRestart
        ) {
            return;
        }
        // Cancel any pending 4s startup check so we never run duplicate concurrent checks
        if let Some(h) = self.startup_update_abort.take() {
            h.abort();
        }
        self.update_check_user_initiated = user_initiated;
        self.update_status.stage = UpdateStage::Checking;
        self.update_status.message = "Đang kiểm tra bản mới trên GitHub...".to_string();
        if user_initiated {
            self.show_toast("Đang kiểm tra cập nhật mới...");
        }
        let tx = self.update_tx.clone();
        self.rt.spawn(async move {
            let res = updater::check_latest_release().await;
            let _ = tx.send(UpdateEvent::CheckDone(res));
        });
    }

    pub fn trigger_update_install(&mut self) -> Vec<WindowAction> {
        let mut actions = Vec::new();
        if matches!(
            self.update_status.stage,
            UpdateStage::Downloading | UpdateStage::ReadyToRestart
        ) {
            return actions;
        }
        let Some(rel) = self.pending_release.clone() else {
            self.trigger_update_check(true);
            return actions;
        };
        if !self.update_status.can_self_update {
            if let Some(act) = self.open_github_url_action(&rel.html_url) {
                actions.push(act);
            }
            self.show_toast("Đã mở trang tải cập nhật trên GitHub (thư mục app chỉ đọc)");
            return actions;
        }
        self.update_status.stage = UpdateStage::Downloading;
        self.update_status.message = format!("Đang tải & cài đặt v{}...", rel.version);
        self.show_toast(format!("⬇ Đang tải Float Lyric v{}...", rel.version));
        let tx = self.update_tx.clone();
        self.rt.spawn(async move {
            let res = updater::download_and_install_release(rel).await;
            let _ = tx.send(UpdateEvent::InstallDone(res));
        });
        actions
    }

    fn open_github_url_action(&self, url: &str) -> Option<WindowAction> {
        let trimmed = url.trim();
        let low = trimmed.to_ascii_lowercase();
        if low == "https://github.com/acandie/float_lyric"
            || low.starts_with("https://github.com/acandie/float_lyric/")
        {
            Some(WindowAction::OpenShell(trimmed.to_string()))
        } else {
            None
        }
    }

    fn is_cursor_inside_window(&self) -> bool {
        unsafe {
            let mut pt = POINT::default();
            let mut rc = RECT::default();
            if GetCursorPos(&mut pt).is_ok() && GetWindowRect(self.hwnd, &mut rc).is_ok() {
                return pt.x >= rc.left && pt.x <= rc.right && pt.y >= rc.top && pt.y <= rc.bottom;
            }
        }
        false
    }

    pub fn tick_and_render(&mut self) -> Vec<WindowAction> {
        self.pacer.mark_frame_started();
        let mut actions = self.process_incoming_events();

        if !self.visible {
            return actions;
        }

        let now = Instant::now();
        let dt = (now - self.last_frame_instant)
            .as_secs_f32()
            .clamp(0.001, 0.05);
        self.last_frame_instant = now;
        let now_sec = self.start_instant.elapsed().as_secs_f64();

        // Smart Extension Watchdog:
        // If Chrome throttles a background YouTube tab or TTS stays paused past 5.2s while SMTC
        // STILL shows Playing, hand off smoothly to SMTC instead of leaving lyrics blank/stuck!
        if !self.showcase_active && self.ext_driving {
            let stale = self
                .last_ext_update
                .is_none_or(|t| t.elapsed() > Duration::from_millis(EXT_WATCHDOG_MS));
            if stale {
                let was_playing = self.clock.is_playing;
                let was_tts = self.last_ext_video_id.starts_with("tts:");
                let was_yt_tracklist = self.last_ext_video_id.starts_with("yttrk:");
                self.ext_driving = false;
                self.last_ext_update = None;
                self.active_ext_tab_id = None;
                self.active_ext_playing_at = None;
                if let Some(smtc_snap) = self
                    .latest_smtc_snapshot
                    .clone()
                    .filter(|s| s.is_playing && !s.is_stopped)
                {
                    let smtc_sig = track_signature(&smtc_snap.title, &smtc_snap.artist);
                    let from_browser = is_browser_smtc_app(&smtc_snap.source_app_id);
                    let same_browser_tracklist =
                        was_yt_tracklist && !self.bubbles.is_empty() && from_browser;
                    let same_browser_online_lyrics = !was_tts
                        && self.has_online_lyrics
                        && !self.bubbles.is_empty()
                        && from_browser
                        && (smtc_sig == self.track_sig
                            || token_similarity(&smtc_snap.title, &self.track_title) >= 0.60
                            || (!self.resolved_title.is_empty()
                                && token_similarity(&smtc_snap.title, &self.resolved_title)
                                    >= 0.60));
                    if same_browser_tracklist {
                        // Throttled background YouTube mix tab: preserve active tracklist song & block SMTC clobber!
                        self.browser_bg_protected = true;
                        self.browser_bg_protected_sig = smtc_sig.clone();
                        self.browser_bg_protected_title = smtc_snap.title.clone();
                        self.clock.set_playing(true);
                        self.clock.set_playback_rate(smtc_snap.playback_rate);
                    } else if same_browser_online_lyrics
                        || (!was_tts && smtc_sig == self.track_sig && !self.bubbles.is_empty())
                    {
                        // Same song still playing in throttled browser tab -> keep AI/ContentID lyrics & sync from SMTC!
                        self.browser_bg_protected = from_browser;
                        self.browser_bg_protected_sig = smtc_sig.clone();
                        self.browser_bg_protected_title = smtc_snap.title.clone();
                        self.clock.set_playing(true);
                        self.clock.set_playback_rate(smtc_snap.playback_rate);
                        if smtc_snap.last_updated_unix_ms > 0 {
                            self.clock.sync_position(
                                smtc_snap.position,
                                Some(smtc_snap.last_updated_unix_ms),
                                false,
                            );
                        }
                    } else {
                        self.browser_bg_protected = false;
                        self.browser_bg_protected_sig.clear();
                        self.browser_bg_protected_title.clear();
                        self.apply_smtc_snapshot(smtc_snap);
                    }
                } else if was_playing {
                    self.clear_stopped_playback();
                }
            }
        }

        // Loop showcase preview seamlessly
        if self.showcase_active && self.clock.is_playing && self.clock.current_time() >= 34.5 {
            self.clock.reset(0.0, true, 35.0, 1.0);
            self.renderer.clear_word_cache();
        }

        // Expire toast
        if let Some(until) = self.toast_until {
            if now >= until {
                self.toast_text.clear();
                self.toast_until = None;
            }
        }

        // Periodic Exclusive + Borderless Fullscreen detection (every 1.2s)
        if self.cfg.auto_hide_fullscreen && !self.in_size_move {
            if self.last_fs_check.elapsed() >= Duration::from_millis(1200) {
                self.last_fs_check = now;
                self.in_fullscreen_app = is_fullscreen_app_active(self.hwnd);
            }
        } else {
            self.in_fullscreen_app = false;
        }

        // True HWND hide when a fullscreen game/video is active (even if unlocked!) so toasts
        // never paint over games and DComp stops presenting. Poll via TIMER_FS_POLL while hidden.
        let want_fs_hide =
            self.cfg.auto_hide_fullscreen && self.in_fullscreen_app && !self.in_size_move;
        if want_fs_hide != self.fullscreen_hidden {
            self.fullscreen_hidden = want_fs_hide;
            actions.push(WindowAction::SetFsPollTimer(want_fs_hide));
            if self.visible {
                actions.push(WindowAction::SetVisible(!want_fs_hide));
            }
            if want_fs_hide {
                actions.extend(self.refresh_audio_dsp_state());
                if self.idle_poll_timer_armed {
                    self.idle_poll_timer_armed = false;
                    actions.push(WindowAction::SetIdlePollTimer(false));
                }
                self.stop_pacer();
                if !self.was_idle_trimmed {
                    self.renderer.trim_gpu_memory();
                    self.was_idle_trimmed = true;
                }
                return actions;
            }
            self.ensure_pacer();
        } else if self.fullscreen_hidden {
            actions.extend(self.refresh_audio_dsp_state());
            self.stop_pacer();
            return actions;
        }

        // Reconcile Audio DSP capture lifecycle & periodic clock sync
        actions.extend(self.refresh_audio_dsp_state());
        if !self.dsp_active_session_key.is_empty()
            && self.clock.is_playing
            && self.dsp_last_clock_sync.elapsed() >= Duration::from_secs(2)
        {
            self.dsp_last_clock_sync = now;
            self.audio_ctrl.sync_clock(
                self.dsp_track_gen,
                self.clock.current_time(),
                self.clock.playback_rate(),
                false,
            );
        }

        // Smoothly decay visual offset easing bias without ever rewinding lyric time backward!
        if self.dsp_visual_offset_bias_sec.abs() > 0.001 {
            self.dsp_visual_offset_bias_sec =
                advance_visual_offset_bias(self.dsp_visual_offset_bias_sec, dt as f64);
        }

        // Smooth auto-hide fade when paused or stopped (arms a 1-shot Win32 timer for the 1.8s
        // pause delay so CPU stays 0% while waiting and still fades out reliably on SMTC players!)
        let paused_fade_target: f32;
        if self.playback_stopped {
            if self.pause_fade_timer_armed {
                self.pause_fade_timer_armed = false;
                actions.push(WindowAction::SetPauseFadeTimer(false));
            }
            paused_fade_target = 0.0;
            self.paused_fade_alpha = (self.paused_fade_alpha - dt * 4.2).max(0.0);
        } else if self.clock.is_playing {
            self.paused_since = None;
            if self.pause_fade_timer_armed {
                self.pause_fade_timer_armed = false;
                actions.push(WindowAction::SetPauseFadeTimer(false));
            }
            paused_fade_target = 1.0;
            self.paused_fade_alpha = (self.paused_fade_alpha + dt * 4.5).min(1.0);
        } else {
            let ps = *self.paused_since.get_or_insert(now);
            if self.cfg.auto_hide_when_paused {
                if ps.elapsed() > Duration::from_millis(1800) {
                    if self.pause_fade_timer_armed {
                        self.pause_fade_timer_armed = false;
                        actions.push(WindowAction::SetPauseFadeTimer(false));
                    }
                    paused_fade_target = 0.0;
                    self.paused_fade_alpha = (self.paused_fade_alpha - dt * 2.5).max(0.0);
                } else {
                    paused_fade_target = 1.0;
                    self.paused_fade_alpha = 1.0;
                    if !self.pause_fade_timer_armed {
                        self.pause_fade_timer_armed = true;
                        actions.push(WindowAction::SetPauseFadeTimer(true));
                    }
                }
            } else {
                if self.pause_fade_timer_armed {
                    self.pause_fade_timer_armed = false;
                    actions.push(WindowAction::SetPauseFadeTimer(false));
                }
                paused_fade_target = 1.0;
                self.paused_fade_alpha = 1.0;
            }
        }

        // Smooth Fade-on-Hover when locked click-through so user can read/click behind lyrics
        let hover_dim_target = if self.cfg.locked
            && self.cfg.fade_on_hover_locked
            && self.is_cursor_inside_window()
        {
            0.16
        } else {
            1.0
        };
        self.hover_dim_alpha += (hover_dim_target - self.hover_dim_alpha) * (dt * 7.5).min(1.0);
        if (self.hover_dim_alpha - hover_dim_target).abs() < 0.005 {
            self.hover_dim_alpha = hover_dim_target;
        }

        let effective_time = self.effective_lyric_time();

        let live_vocal_energy = if self.cfg.fx_enabled
            && self.clock.is_playing
            && matches!(self.dsp_capture_state, AudioCaptureState::Listening { .. })
        {
            load_vocal_energy(&self.shared_vocal_energy)
        } else {
            0.0
        };

        let snap = RenderSnapshot {
            bubbles: &self.bubbles,
            lines: &self.lines,
            is_live_wall_mode: self.is_live_wall_mode,
            track_title: &self.track_title,
            track_artist: &self.track_artist,
            source_badge: &self.source_badge,
            status_hint: &self.status_hint,
            toast_text: &self.toast_text,
            effective_time,
            now_sec,
            dt,
            is_playing: self.clock.is_playing,
            paused_fade_alpha: self.paused_fade_alpha,
            paused_fade_target,
            hover_dim_alpha: self.hover_dim_alpha,
            hover_dim_target,
            vocal_energy: live_vocal_energy,
            cfg: &self.cfg,
        };

        let needs_more = self.renderer.render(&snap);
        self.pacer.set_cap_60fps(self.renderer.is_using_warp());
        if !needs_more {
            self.stop_pacer();
            if !self.was_idle_trimmed {
                self.renderer.trim_gpu_memory();
                self.was_idle_trimmed = true;
            }
            // When paused with lyrics kept visible on screen, arm a lightweight 250ms Win32 timer
            // (0% GPU) solely to detect locked hover-dim or fullscreen game entry.
            let want_idle_poll = self.visible
                && !self.fullscreen_hidden
                && self.paused_fade_alpha > 0.005
                && ((self.cfg.locked && self.cfg.fade_on_hover_locked)
                    || self.cfg.auto_hide_fullscreen);
            if want_idle_poll != self.idle_poll_timer_armed {
                self.idle_poll_timer_armed = want_idle_poll;
                actions.push(WindowAction::SetIdlePollTimer(want_idle_poll));
            }
        } else {
            self.was_idle_trimmed = false;
            if self.idle_poll_timer_armed {
                self.idle_poll_timer_armed = false;
                actions.push(WindowAction::SetIdlePollTimer(false));
            }
        }

        actions
    }

    /// Lightweight idle-only check triggered every 250ms while paused & visible.
    /// Does ZERO Direct2D rendering unless hover state or fullscreen state actually changes.
    pub fn poll_idle_state(&mut self) -> Vec<WindowAction> {
        if !self.visible || self.fullscreen_hidden || self.clock.is_playing {
            if self.idle_poll_timer_armed {
                self.idle_poll_timer_armed = false;
                return vec![WindowAction::SetIdlePollTimer(false)];
            }
            return Vec::new();
        }
        let hover_target = if self.cfg.locked
            && self.cfg.fade_on_hover_locked
            && self.is_cursor_inside_window()
        {
            0.16
        } else {
            1.0
        };
        let hover_changed = (hover_target - self.hover_dim_alpha).abs() > 0.005;
        let fs_changed = if self.cfg.auto_hide_fullscreen
            && !self.in_size_move
            && self.last_fs_check.elapsed() >= Duration::from_millis(1200)
        {
            self.last_fs_check = Instant::now();
            let now_fs = is_fullscreen_app_active(self.hwnd);
            if now_fs != self.in_fullscreen_app {
                self.in_fullscreen_app = now_fs;
                true
            } else {
                false
            }
        } else {
            false
        };
        if hover_changed || fs_changed {
            self.ensure_pacer();
            self.tick_and_render()
        } else {
            Vec::new()
        }
    }

}

fn apply_manual_ai_video_frame(
    ctx: &mut TrackContext,
    current_ctx: &mut TrackContext,
    allow_vision: bool,
    fresh_frame: Option<&str>,
) {
    if !allow_vision {
        ctx.video_frame_jpeg = None;
        current_ctx.video_frame_jpeg = None;
        return;
    }
    if let Some(frame) = fresh_frame {
        if !frame.trim().is_empty() {
            ctx.video_frame_jpeg = Some(frame.to_string());
            current_ctx.video_frame_jpeg = Some(frame.to_string());
        }
    }
}

fn should_apply_update_check_result(stage: &UpdateStage) -> bool {
    !matches!(stage, UpdateStage::Downloading | UpdateStage::ReadyToRestart)
}

const DSP_CC_GRACE_MS: u64 = 2_500;
const DSP_LEARNER_MIN_WORDS: usize = 2;
const DSP_LEARNER_MAX_WORDS: usize = 32;
const DSP_LEARNER_MIN_LINE_SPAN_SEC: f64 = 0.15;

pub(crate) fn build_words_per_line(
    lines: &[SyncedLine],
    bubbles: &[LyricWordBubble],
) -> Vec<Vec<String>> {
    lines
        .iter()
        .map(|line| {
            if line.word_end_idx > line.word_start_idx && line.word_end_idx <= bubbles.len() {
                bubbles[line.word_start_idx..line.word_end_idx]
                    .iter()
                    .map(|b| b.text.clone())
                    .collect()
            } else {
                Vec::new()
            }
        })
        .collect()
}

pub(crate) fn count_eligible_word_lines(
    lines: &[SyncedLine],
    bubbles: &[LyricWordBubble],
) -> usize {
    lines
        .iter()
        .filter(|line| {
            let wc = if line.word_end_idx > line.word_start_idx && line.word_end_idx <= bubbles.len()
            {
                line.word_end_idx - line.word_start_idx
            } else {
                0
            };
            line.start_time.is_finite()
                && line.end_time.is_finite()
                && line.end_time > line.start_time + DSP_LEARNER_MIN_LINE_SPAN_SEC
                && (DSP_LEARNER_MIN_WORDS..=DSP_LEARNER_MAX_WORDS).contains(&wc)
        })
        .count()
}

pub(crate) fn apply_dsp_word_cache_entry(
    lines: &[SyncedLine],
    bubbles: &mut [LyricWordBubble],
    entry: &DspWordCacheEntry,
) -> (HashMap<usize, f32>, usize) {
    let mut learned_confidences = HashMap::new();
    let mut applied_count = 0usize;

    for (&line_idx, cached) in &entry.lines {
        if cached.confidence.is_finite()
            && apply_line_relative_word_timings(lines, bubbles, line_idx, &cached.words)
        {
            learned_confidences.insert(line_idx, cached.confidence);
            applied_count += 1;
        }
    }

    if !entry.chorus_templates.is_empty() {
        for (line_idx, target) in lines.iter().enumerate() {
            if learned_confidences.contains_key(&line_idx) {
                continue;
            }
            let wc = if target.word_end_idx > target.word_start_idx
                && target.word_end_idx <= bubbles.len()
            {
                target.word_end_idx - target.word_start_idx
            } else {
                0
            };
            if !(DSP_LEARNER_MIN_WORDS..=DSP_LEARNER_MAX_WORDS).contains(&wc) {
                continue;
            }
            let target_span = target.end_time - target.start_time;
            if !target_span.is_finite() || target_span <= DSP_LEARNER_MIN_LINE_SPAN_SEC {
                continue;
            }
            let Some(key) = normalized_chorus_key(&target.text) else {
                continue;
            };
            let Some(tpl) = entry.chorus_templates.get(&key) else {
                continue;
            };
            if tpl.words.len() != wc {
                continue;
            }
            let Some(src_span) = tpl
                .words
                .last()
                .map(|&(_, e)| e as f64 / 1000.0)
                .filter(|&s| s.is_finite() && s > DSP_LEARNER_MIN_LINE_SPAN_SEC)
            else {
                continue;
            };
            let ratio = target_span / src_span;
            if !(0.75..=1.25).contains(&ratio) {
                continue;
            }
            let scaled: Vec<(u32, u32)> = tpl
                .words
                .iter()
                .map(|&(rs, re)| {
                    let s = ((rs as f64) * ratio).round().max(0.0) as u32;
                    let e = ((re as f64) * ratio).round().max(s as f64) as u32;
                    (s, e)
                })
                .collect();
            if apply_line_relative_word_timings(lines, bubbles, line_idx, &scaled) {
                applied_count += 1;
            }
        }
    }

    (learned_confidences, applied_count)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn flush_dsp_word_cache_in(
    dir: &std::path::Path,
    key: &str,
    complete: &mut bool,
    eligible_lines: usize,
    session_learned: &mut HashMap<usize, (Option<String>, CachedLineWords)>,
    session_audible_sec: f64,
    attempt_recorded: &mut bool,
) -> bool {
    if key.is_empty() || *complete || eligible_lines == 0 {
        return false;
    }
    let count_attempt =
        session_audible_sec >= DSP_WORD_CACHE_MIN_AUDIBLE_SEC && !*attempt_recorded;
    if session_learned.is_empty() && !count_attempt {
        return false;
    }
    let mut entry = load_dsp_word_cache_in(dir, key).unwrap_or_default();
    let batch: Vec<(usize, Option<String>, CachedLineWords)> = session_learned
        .iter()
        .map(|(&idx, (ck, cw))| (idx, ck.clone(), cw.clone()))
        .collect();
    let effective_audible = if count_attempt {
        session_audible_sec
    } else {
        0.0
    };
    let should_save = entry.merge_session(&batch, effective_audible, eligible_lines);
    if count_attempt {
        *attempt_recorded = true;
    }
    *complete = entry.complete;
    if should_save || *complete {
        session_learned.clear();
    }
    if should_save {
        save_dsp_word_cache_in(dir, key, &entry);
        true
    } else {
        false
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn compute_dsp_status_badge(
    current_badge: &str,
    auto_sync_with_audio: bool,
    is_plain: bool,
    capture_state: &AudioCaptureState,
    last_lock_kind: Option<DspLockKind>,
    current_offset_ms: i32,
    is_word_learn_only: bool,
    learned_count: usize,
    eligible_count: usize,
    word_cache_complete: bool,
    applied_word_timings: bool,
    learned_from_cache: bool,
) -> Option<String> {
    if !dsp_can_own_status_badge(current_badge) {
        return None;
    }
    let is_listening = matches!(capture_state, AudioCaptureState::Listening { .. });
    if is_plain && is_listening {
        return Some("🎧 DSP: hãm nhịp lời thuần".to_string());
    }
    if is_listening
        && eligible_count > 0
        && !word_cache_complete
        && (is_word_learn_only || learned_count > 0)
    {
        return Some(format!(
            "🎧 DSP: học từng từ ({learned_count}/{eligible_count} câu)"
        ));
    }
    if let Some(kind) = last_lock_kind {
        if is_listening {
            return if kind == DspLockKind::Verified || current_offset_ms.abs() <= 140 {
                Some("🎧 DSP: chuẩn nhịp".to_string())
            } else {
                let off_sec = current_offset_ms as f64 / 1000.0;
                Some(format!(
                    "🎧 DSP: khóa {}{:.2}s",
                    if off_sec >= 0.0 { "+" } else { "" },
                    off_sec
                ))
            };
        }
    }
    if is_listening {
        return Some("🎧 DSP: đang lắng nghe...".to_string());
    }
    match capture_state {
        AudioCaptureState::StandbyNoTarget => {
            Some("🎧 DSP: chờ tách tiến trình phát".to_string())
        }
        AudioCaptureState::StandbyUnsupportedOs | AudioCaptureState::Idle => {
            if auto_sync_with_audio
                && applied_word_timings
                && (word_cache_complete || learned_from_cache)
            {
                Some("🎧 DSP: từng từ (cache)".to_string())
            } else if current_badge.starts_with("🎧 DSP:") {
                Some(String::new())
            } else {
                None
            }
        }
        AudioCaptureState::Listening { .. } => None,
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct DspRunInput<'a> {
    pub auto_sync_with_audio: bool,
    pub auto_sync_with_cc: bool,
    pub is_playing: bool,
    pub playback_stopped: bool,
    pub visible: bool,
    pub fullscreen_hidden: bool,
    pub showcase_active: bool,
    pub is_live_wall_mode: bool,
    pub has_online_lyrics: bool,
    pub ext_has_captions: bool,
    pub is_tts: bool,
    pub has_lines: bool,
    pub has_manual_override: bool,
    pub user_customized_map: bool,
    pub auto_sync_source: AutoSyncSource,
    pub is_plain: bool,
    pub can_learn_words: bool,
    pub word_cache_complete: bool,
    pub ext_driving: bool,
    pub cc_fetch_state: &'a str,
    pub grace_elapsed_ms: u64,
    pub media_pos_sec: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DspRunDecision {
    Run {
        mode: DspSessionMode,
        start_in_mid_mode: bool,
    },
    DeferForCcGrace,
    Stop,
}

pub(crate) fn evaluate_audio_dsp_decision(inp: &DspRunInput<'_>) -> DspRunDecision {
    if !inp.auto_sync_with_audio
        || !inp.is_playing
        || inp.playback_stopped
        || !inp.visible
        || inp.fullscreen_hidden
        || inp.showcase_active
        || inp.is_live_wall_mode
        || !inp.has_online_lyrics
        || inp.ext_has_captions
        || inp.is_tts
        || !inp.has_lines
        || inp.has_manual_override
        || inp.user_customized_map
    {
        return DspRunDecision::Stop;
    }

    // YouTube CC startup grace window (2.5s): avoid WASAPI churn and let YT CC settle first
    if inp.ext_driving
        && inp.auto_sync_with_cc
        && inp.cc_fetch_state.is_empty()
        && inp.grace_elapsed_ms < DSP_CC_GRACE_MS
    {
        return DspRunDecision::DeferForCcGrace;
    }

    // Confirmed YouTube CC alignment always owns live timing; run WordLearnOnly iff eligible & incomplete
    if inp.auto_sync_source == AutoSyncSource::YoutubeCc {
        return if !inp.is_plain && inp.can_learn_words && !inp.word_cache_complete {
            DspRunDecision::Run {
                mode: DspSessionMode::WordLearnOnly,
                start_in_mid_mode: true,
            }
        } else {
            DspRunDecision::Stop
        };
    }

    if inp.is_plain {
        return DspRunDecision::Run {
            mode: DspSessionMode::PlainPace,
            start_in_mid_mode: false,
        };
    }

    let mode = if inp.can_learn_words && !inp.word_cache_complete {
        DspSessionMode::LiveAlignAndLearn
    } else {
        DspSessionMode::LiveAlignOnly
    };
    let start_in_mid_mode =
        inp.auto_sync_source == AutoSyncSource::AudioDsp || inp.media_pos_sec > 5.0;
    DspRunDecision::Run {
        mode,
        start_in_mid_mode,
    }
}

/// Resets `map` back to identity iff its effective auto-sync provenance matches `target`.
/// Guarantees toggling YT CC OFF never wipes an Audio DSP lock and vice versa.
pub(crate) fn reset_time_map_if_source_matches(
    map: &mut LyricTimeMap,
    target: AutoSyncSource,
) -> bool {
    if map.effective_auto_sync_source() == target {
        *map = LyricTimeMap::default();
        true
    } else {
        false
    }
}

pub(crate) fn should_accept_dsp_event(
    auto_sync_with_audio: bool,
    has_active_session: bool,
    current_gen: u64,
    event_gen: u64,
) -> bool {
    auto_sync_with_audio && has_active_session && current_gen == event_gen
}

pub(crate) fn record_worker_audible_progress(current_worker: &mut f64, reported: f64) {
    if reported.is_finite() && reported > *current_worker {
        *current_worker = reported;
    }
}

pub(crate) fn commit_worker_audible_progress(committed: &mut f64, current_worker: &mut f64) {
    if current_worker.is_finite() && *current_worker > 0.0 {
        *committed += *current_worker;
    }
    *current_worker = 0.0;
}

pub(crate) fn record_learned_line_update(
    updated_lines: &[usize],
    update: &LearnedLineUpdate,
    applied_word_timings: &mut bool,
    learned_confidences: &mut HashMap<usize, f32>,
    session_learned_words: &mut HashMap<usize, (Option<String>, CachedLineWords)>,
) -> bool {
    if updated_lines.is_empty() {
        return false;
    }
    *applied_word_timings = true;
    if !updated_lines.contains(&update.line_idx) {
        return true;
    }
    let should_update_conf = learned_confidences
        .get(&update.line_idx)
        .is_none_or(|&prev| update.timing.confidence > prev);
    if should_update_conf {
        learned_confidences.insert(update.line_idx, update.timing.confidence);
    }
    let should_buffer = session_learned_words
        .get(&update.line_idx)
        .is_none_or(|(_, prev)| update.timing.confidence > prev.confidence);
    if should_buffer {
        session_learned_words.insert(
            update.line_idx,
            (update.chorus_key.clone(), update.timing.clone()),
        );
    }
    true
}

pub(crate) fn apply_dsp_offset_preserving_session_drops(
    persisted: &mut LyricTimeMap,
    session: &mut Option<LyricTimeMap>,
    new_offset_ms: i32,
) {
    persisted.offset_ms = new_offset_ms;
    persisted.set_auto_synced(AutoSyncSource::AudioDsp);
    if let Some(ref mut sess) = session {
        sess.offset_ms = new_offset_ms;
        sess.set_auto_synced(AutoSyncSource::AudioDsp);
    }
}

/// Decays visual offset easing bias cleanly toward `0.0`:
/// - When `bias > 0.0` (from a negative offset update), clamps decay rate to `0.85 * dt` so
///   `media_t + bias` stays strictly monotonic forward (`d(eff)/dt >= 0.15`, never rewinds!).
/// - When `bias < 0.0` (catching forward), eases smoothly over ~0.6s.
pub(crate) fn advance_visual_offset_bias(bias: f64, dt: f64) -> f64 {
    if !bias.is_finite() || !dt.is_finite() || dt <= 0.0 {
        return 0.0;
    }
    let next = if bias > 0.0 {
        (bias - dt * 0.85).max(0.0)
    } else {
        let decay = (1.0 - dt * 4.5).clamp(0.0, 1.0);
        bias * decay
    };
    if next.abs() < 0.004 {
        0.0
    } else {
        next
    }
}

pub(crate) fn is_effective_plain(
    cand_is_plain: bool,
    plain_upgraded_by_cc: bool,
    auto_sync_source: AutoSyncSource,
) -> bool {
    cand_is_plain && !plain_upgraded_by_cc && auto_sync_source != AutoSyncSource::YoutubeCc
}

pub(crate) fn dsp_can_own_status_badge(badge: &str) -> bool {
    badge.is_empty()
        || badge.starts_with("🎧 DSP:")
        || badge.starts_with("Lời thuần")
        || badge.starts_with("✓ Đồng thuận")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_new_live_caption_words_deduplicates_rolling_lines() {
        let prev = "Indifference is one of the silent";
        let curr = "of the silent killers of success";
        let added = extract_new_live_caption_words(prev, curr);
        assert_eq!(added, vec!["killers", "of", "success"]);

        let same = extract_new_live_caption_words(curr, curr);
        assert!(same.is_empty());

        let fresh = extract_new_live_caption_words(curr, "Completely new sentence");
        assert_eq!(fresh, vec!["Completely", "new", "sentence"]);
    }

    #[test]
    fn test_smtc_preempts_paused_tts_but_respects_active_extension() {
        // Active playing YouTube CC / TTS keeps priority over SMTC while fresh
        assert!(!should_smtc_preempt_extension(
            true,
            true,
            false,
            "imagine dragons|sharks",
            true,
            false,
            "imagine dragons|sharks"
        ));
        assert!(!should_smtc_preempt_extension(
            true,
            true,
            true,
            "royalroad|chapter 1",
            true,
            false,
            "imagine dragons|sharks"
        ));

        // Paused TTS MUST immediately yield to actively playing music from SMTC!
        assert!(should_smtc_preempt_extension(
            true,
            false,
            true,
            "royalroad|chapter 1",
            true,
            false,
            "imagine dragons|sharks"
        ));

        // Paused YouTube tab yields to a DIFFERENT actively playing SMTC track (e.g. Spotify)
        assert!(should_smtc_preempt_extension(
            true,
            false,
            false,
            "youtube|paused song",
            true,
            false,
            "imagine dragons|sharks"
        ));

        // Stale extension (>5.2s) always lets SMTC take over
        assert!(should_smtc_preempt_extension(
            false,
            true,
            false,
            "youtube|song",
            true,
            false,
            "youtube|song"
        ));
    }

    #[test]
    fn test_cc_policy_blocks_background_asr_and_buffers_manual_on_music() {
        // TTS always applies immediately
        assert_eq!(
            decide_cc_policy(true, false, false, false),
            CcPolicyDecision::ApplyImmediately
        );
        // Music video: EVEN IF YouTube player had CC toggle left ON, buffer manual CC as fallback
        // so real online/AI synced lyrics ALWAYS win!
        assert_eq!(
            decide_cc_policy(false, true, false, true),
            CcPolicyDecision::BufferAsFallback
        );
        // Music video: user-enabled ASR buffers as fallback (never beats online lyrics, but works when user turns on CC!)
        assert_eq!(
            decide_cc_policy(false, true, true, true),
            CcPolicyDecision::BufferAsFallback
        );
        // Music video background proactive ASR (user did NOT turn on CC) -> hidden sync reference only (`Ignore`)
        assert_eq!(
            decide_cc_policy(false, false, true, true),
            CcPolicyDecision::Ignore
        );
        // Non-music talk/tutorial -> apply immediately
        assert_eq!(
            decide_cc_policy(false, false, false, false),
            CcPolicyDecision::ApplyImmediately
        );
        // Language mismatch check: French song must REJECT English YT CC fallback!
        assert!(!cc_lang_matches_expected(Some("en"), "fr"));
        assert!(!cc_lang_matches_expected(Some("en-US"), "fr"));
        assert!(cc_lang_matches_expected(Some("fr"), "fr"));
        assert!(cc_lang_matches_expected(Some("fr-FR"), "fr"));
        assert!(cc_lang_matches_expected(Some("en"), ""));
    }

    #[test]
    fn test_spa_stale_title_update_retriggers_even_when_cached_lyrics_loaded() {
        let prev_ctx = TrackContext {
            video_id: "newVid123".into(),
            title: "Old Stale Song".into(),
            ..Default::default()
        };
        let pkt_title_fixed = ExtensionMediaPacket {
            video_id: "newVid123".into(),
            title: "Real New Song - Artist".into(),
            artist: "Channel".into(),
            position: 2.0,
            duration: 210.0,
            playback_rate: 1.0,
            is_playing: true,
            is_stopped: false,
            is_ad: false,
            force_snap: false,
            captured_at_ms: None,
            cc_fetch_state: None,
            captions: None,
            captions_lang: None,
            live_caption_text: None,
            tab_id: None,
            source_site: None,
            description: None,
            keywords: Vec::new(),
            music_attribution: None,
            music_attributions: Vec::new(),
            chapters: Vec::new(),
            local_tracklist: Vec::new(),
            video_category: None,
            cc_user_enabled: false,
            cc_is_asr: false,
            preferred_language: None,
            preferred_providers: Vec::new(),
            search_keywords: Vec::new(),
            thumbnail_url: None,
            video_frame_jpeg: None,
        };
        // Even if the stale title already hit disk cache (`has_online_lyrics == true`), real title MUST retrigger!
        assert_eq!(
            classify_ext_meta_upgrade("Old Stale Song", &prev_ctx, &pkt_title_fixed, true, "Cache", false),
            ExtMetaUpgrade::IdentityChanged
        );

        let mut pkt_cid = pkt_title_fixed.clone();
        pkt_cid.title = "Old Stale Song".into();
        pkt_cid.music_attribution = Some(crate::providers::metadata::MusicAttribution {
            track: "你的答案".into(),
            artist: "阿冗".into(),
            album: String::new(),
        });
        assert_eq!(
            classify_ext_meta_upgrade("Old Stale Song", &prev_ctx, &pkt_cid, true, "Tiêu đề", false),
            ExtMetaUpgrade::IdentityChanged
        );

        let mut pkt_desc = pkt_title_fixed.clone();
        pkt_desc.title = "Old Stale Song".into();
        pkt_desc.description = Some("Bài hát: 你的答案\nNguyên xướng: 阿冗".into());
        assert_eq!(
            classify_ext_meta_upgrade("Old Stale Song", &prev_ctx, &pkt_desc, false, "Tiêu đề", false),
            ExtMetaUpgrade::RichMetaAdded
        );

        // Video frame arriving while lookup is in debounce window upgrades without waiting for failure
        let mut pkt_frame = pkt_title_fixed;
        pkt_frame.title = "Old Stale Song".into();
        pkt_frame.video_frame_jpeg = Some("AAAA".repeat(60));
        assert_eq!(
            classify_ext_meta_upgrade("Old Stale Song", &prev_ctx, &pkt_frame, false, "", true),
            ExtMetaUpgrade::RichMetaAdded
        );
        // Once AI already resolved & loaded lyrics, a late frame does not re-trigger duplicate AI call
        assert_eq!(
            classify_ext_meta_upgrade("Old Stale Song", &prev_ctx, &pkt_frame, true, "AI", false),
            ExtMetaUpgrade::None
        );
    }

    #[test]
    fn test_ai_config_patch_clears_old_key_on_vendor_or_host_change() {
        let mut cfg = AppConfig {
            ai_provider: AiProvider::OpenAiCompatible,
            ai_base_url: "https://api.openai.com/v1".into(),
            ai_api_key: "sk-openai-secret".into(),
            ai_model: "gpt-4o-mini".into(),
            ..Default::default()
        };

        // Changing model on the SAME host keeps the saved API key
        let same_host_patch = RemoteControlPatch {
            ai_provider: Some(AiProvider::OpenAiCompatible),
            ai_base_url: Some("https://api.openai.com/v1".into()),
            ai_model: Some("gpt-4.1-mini".into()),
            ..Default::default()
        };
        assert!(apply_ai_config_patch(&mut cfg, &same_host_patch));
        assert_eq!(cfg.ai_api_key, "sk-openai-secret");

        // Switching OpenAI -> Groq WITHOUT supplying a new key MUST wipe the old OpenAI key!
        let switch_to_groq = RemoteControlPatch {
            ai_provider: Some(AiProvider::OpenAiCompatible),
            ai_base_url: Some("https://api.groq.com/openai/v1".into()),
            ai_model: Some("llama-3.3-70b-versatile".into()),
            ..Default::default()
        };
        assert!(apply_ai_config_patch(&mut cfg, &switch_to_groq));
        assert!(
            cfg.ai_api_key.is_empty(),
            "Switching vendor host must clear previous vendor's API key"
        );

        // HTTPS -> HTTP downgrade on same hostname MUST be rejected AND clear saved key!
        cfg.ai_base_url = "https://api.openai.com/v1".into();
        cfg.ai_api_key = "sk-openai-secret-2".into();
        let http_downgrade = RemoteControlPatch {
            ai_provider: Some(AiProvider::OpenAiCompatible),
            ai_base_url: Some("http://api.openai.com/v1".into()),
            ..Default::default()
        };
        assert!(apply_ai_config_patch(&mut cfg, &http_downgrade));
        assert_eq!(cfg.ai_base_url, "https://api.openai.com/v1");
        assert!(
            cfg.ai_api_key.is_empty(),
            "Attempted HTTPS->HTTP downgrade must never retain saved API key"
        );

        // Gemini model path traversal MUST be rejected
        cfg.ai_provider = AiProvider::Gemini;
        cfg.ai_model = "gemini-2.5-flash-lite".into();
        let bad_model = RemoteControlPatch {
            ai_model: Some("../operations/secret?x=1".into()),
            ..Default::default()
        };
        assert!(!apply_ai_config_patch(&mut cfg, &bad_model));
        assert_eq!(cfg.ai_model, "gemini-2.5-flash-lite");
    }

    #[test]
    fn test_ref_cc_upgrade_prefers_manual_over_asr_and_never_downgrades() {
        assert!(should_upgrade_ref_cc(None, "vid1", true, 12));
        let asr_ref = ReferenceCc {
            video_id: "vid1".into(),
            cues: vec![
                YoutubeCaptionCue {
                    start_ms: 1000.0,
                    duration_ms: 2000.0,
                    text: "a".into(),
                    segs: vec![],
                };
                12
            ],
            lang: Some("vi".into()),
            is_asr: true,
        };
        // Manual CC upgrades ASR even with fewer cues!
        assert!(should_upgrade_ref_cc(Some(&asr_ref), "vid1", false, 8));
        // Auto-ASR NEVER downgrades existing Manual CC!
        let manual_ref = ReferenceCc {
            is_asr: false,
            ..asr_ref
        };
        assert!(!should_upgrade_ref_cc(Some(&manual_ref), "vid1", true, 50));
        // New video always accepted
        assert!(should_upgrade_ref_cc(Some(&manual_ref), "vid2", true, 10));
    }

    #[test]
    fn test_manual_ai_video_frame_rejected_when_vision_opt_in_disabled() {
        let mut ctx = TrackContext {
            video_frame_jpeg: Some("stale_frame".into()),
            ..Default::default()
        };
        let mut current = TrackContext {
            video_frame_jpeg: Some("stale_frame".into()),
            ..Default::default()
        };

        // When Vision opt-in is OFF, manual AI trigger MUST NOT store or forward any video frame
        apply_manual_ai_video_frame(&mut ctx, &mut current, false, Some("base64jpegdata"));
        assert!(ctx.video_frame_jpeg.is_none());
        assert!(current.video_frame_jpeg.is_none());

        // When Vision opt-in is ON, fresh non-empty frame is accepted
        apply_manual_ai_video_frame(&mut ctx, &mut current, true, Some("base64jpegdata"));
        assert_eq!(ctx.video_frame_jpeg.as_deref(), Some("base64jpegdata"));
        assert_eq!(current.video_frame_jpeg.as_deref(), Some("base64jpegdata"));
    }

    #[test]
    fn test_update_check_done_ignored_during_download_or_restart() {
        assert!(should_apply_update_check_result(&UpdateStage::Idle));
        assert!(should_apply_update_check_result(&UpdateStage::Checking));
        assert!(should_apply_update_check_result(&UpdateStage::Available));
        assert!(should_apply_update_check_result(&UpdateStage::Error));
        assert!(!should_apply_update_check_result(&UpdateStage::Downloading));
        assert!(!should_apply_update_check_result(
            &UpdateStage::ReadyToRestart
        ));
    }

    #[test]
    fn test_looks_like_music_video_word_boundaries_and_non_music_asr_policy() {
        let make_pkt = |title: &str, cat: &str| {
            let pkt = ExtensionMediaPacket {
                video_id: "talkVid12345".into(),
                title: title.into(),
                duration: 900.0,
                video_category: Some(cat.into()),
                ..Default::default()
            };
            let ctx = TrackContext {
                video_id: pkt.video_id.clone(),
                title: pkt.title.clone(),
                duration: pkt.duration,
                video_category: pkt.video_category.clone(),
                ..Default::default()
            };
            (pkt, ctx)
        };

        // Words like "host", "post", "recover", "discover", or " | " / " - " on People & Blogs talks MUST NOT trigger music
        let (p1, c1) = make_pkt("How to host a podcast | Ep. 42", "People & Blogs");
        assert!(!looks_like_music_video(&p1, &c1));

        let (p2, c2) = make_pkt("How to recover deleted files - Full Guide", "People & Blogs");
        assert!(!looks_like_music_video(&p2, &c2));

        let (p3, c3) = make_pkt("Most popular ghost stories", "Entertainment");
        assert!(!looks_like_music_video(&p3, &c3));

        // Real OST / Cover / Music still detected
        let (p4, c4) = make_pkt("Die With A Smile (Acoustic Cover)", "Entertainment");
        assert!(looks_like_music_video(&p4, &c4));
        let (p5, c5) = make_pkt("Goblin OST - Stay With Me", "Entertainment");
        assert!(looks_like_music_video(&p5, &c5));

        // Non-music spoken video with Auto-ASR applies immediately in Tier 1
        assert_eq!(
            decide_cc_policy(false, false, true, false),
            CcPolicyDecision::ApplyImmediately
        );

        // `browser_bg_protected` keeps protecting the SAME browser song, but releases on a different site/song!
        assert!(should_keep_browser_bg_protection(
            true,
            true,
            true,
            false,
            false,
            "sontung|lactroi",
            "Lạc Trôi - Sơn Tùng M-TP",
            "sontung|lactroi",
            "Lạc Trôi - Sơn Tùng M-TP"
        ));
        assert!(!should_keep_browser_bg_protection(
            true,
            true,
            true,
            false,
            false,
            "sontung|lactroi",
            "Lạc Trôi - Sơn Tùng M-TP",
            "theweeknd|blindinglights",
            "Blinding Lights - The Weeknd"
        ));
    }

    #[test]
    fn test_diagnostics_redacts_urls_and_tokens() {
        let sample = "Error calling https://admin:secret@proxy.local/v1?api_key=AIzaSy1234567890abcd&token=tok999\nHeader: Bearer sk-live-1234567890abcdef";
        let redacted = logger::redact_sensitive(sample);
        assert!(!redacted.contains("admin:secret"));
        assert!(!redacted.contains("AIzaSy1234567890abcd"));
        assert!(!redacted.contains("tok999"));
        assert!(!redacted.contains("sk-live-1234567890abcdef"));
        assert!(redacted.contains("[REDACTED]"));
    }

    #[test]
    fn test_should_run_audio_dsp_stops_when_paused_hidden_fullscreen_or_manual() {
        let base = DspRunInput {
            auto_sync_with_audio: true,
            auto_sync_with_cc: true,
            is_playing: true,
            playback_stopped: false,
            visible: true,
            fullscreen_hidden: false,
            showcase_active: false,
            is_live_wall_mode: false,
            has_online_lyrics: true,
            ext_has_captions: false,
            is_tts: false,
            has_lines: true,
            has_manual_override: false,
            user_customized_map: false,
            auto_sync_source: crate::clock::AutoSyncSource::None,
            is_plain: false,
            can_learn_words: false,
            word_cache_complete: false,
            ext_driving: false,
            cc_fetch_state: "",
            grace_elapsed_ms: 0,
            media_pos_sec: 1.0,
        };
        assert_eq!(
            evaluate_audio_dsp_decision(&base),
            DspRunDecision::Run {
                mode: DspSessionMode::LiveAlignOnly,
                start_in_mid_mode: false
            }
        );

        assert_eq!(
            evaluate_audio_dsp_decision(&DspRunInput { auto_sync_with_audio: false, ..base }),
            DspRunDecision::Stop
        );
        assert_eq!(
            evaluate_audio_dsp_decision(&DspRunInput { is_playing: false, ..base }),
            DspRunDecision::Stop
        );
        assert_eq!(
            evaluate_audio_dsp_decision(&DspRunInput { visible: false, ..base }),
            DspRunDecision::Stop
        );
        assert_eq!(
            evaluate_audio_dsp_decision(&DspRunInput { fullscreen_hidden: true, ..base }),
            DspRunDecision::Stop
        );
        assert_eq!(
            evaluate_audio_dsp_decision(&DspRunInput { showcase_active: true, ..base }),
            DspRunDecision::Stop
        );
        assert_eq!(
            evaluate_audio_dsp_decision(&DspRunInput { is_live_wall_mode: true, ..base }),
            DspRunDecision::Stop
        );
        assert_eq!(
            evaluate_audio_dsp_decision(&DspRunInput { has_manual_override: true, ..base }),
            DspRunDecision::Stop
        );
        assert_eq!(
            evaluate_audio_dsp_decision(&DspRunInput { user_customized_map: true, ..base }),
            DspRunDecision::Stop
        );
    }

    #[test]
    fn test_should_run_audio_dsp_yields_to_yt_cc_and_defers_during_2500ms_grace() {
        let yt_pending = DspRunInput {
            auto_sync_with_audio: true,
            auto_sync_with_cc: true,
            is_playing: true,
            playback_stopped: false,
            visible: true,
            fullscreen_hidden: false,
            showcase_active: false,
            is_live_wall_mode: false,
            has_online_lyrics: true,
            ext_has_captions: false,
            is_tts: false,
            has_lines: true,
            has_manual_override: false,
            user_customized_map: false,
            auto_sync_source: crate::clock::AutoSyncSource::None,
            is_plain: false,
            can_learn_words: false,
            word_cache_complete: false,
            ext_driving: true,
            cc_fetch_state: "",
            grace_elapsed_ms: 1000,
            media_pos_sec: 1.0,
        };
        assert_eq!(
            evaluate_audio_dsp_decision(&yt_pending),
            DspRunDecision::DeferForCcGrace
        );
        assert_eq!(
            evaluate_audio_dsp_decision(&DspRunInput { grace_elapsed_ms: 2600, ..yt_pending }),
            DspRunDecision::Run {
                mode: DspSessionMode::LiveAlignOnly,
                start_in_mid_mode: false
            }
        );
        assert_eq!(
            evaluate_audio_dsp_decision(&DspRunInput { cc_fetch_state: "none", ..yt_pending }),
            DspRunDecision::Run {
                mode: DspSessionMode::LiveAlignOnly,
                start_in_mid_mode: false
            }
        );
        assert_eq!(
            evaluate_audio_dsp_decision(&DspRunInput { cc_fetch_state: "pot_gated", ..yt_pending }),
            DspRunDecision::Run {
                mode: DspSessionMode::LiveAlignOnly,
                start_in_mid_mode: false
            }
        );

        // Confirmed YT CC alignment -> Stop (yields on both Play #1 and Play #2!)
        assert_eq!(
            evaluate_audio_dsp_decision(&DspRunInput {
                auto_sync_source: crate::clock::AutoSyncSource::YoutubeCc,
                cc_fetch_state: "ok",
                ..yt_pending
            }),
            DspRunDecision::Stop
        );

        // Persisted AudioDsp alignment -> warm-starts in mid-song +-4s mode!
        assert_eq!(
            evaluate_audio_dsp_decision(&DspRunInput {
                auto_sync_source: crate::clock::AutoSyncSource::AudioDsp,
                ext_driving: false,
                ..yt_pending
            }),
            DspRunDecision::Run {
                mode: DspSessionMode::LiveAlignOnly,
                start_in_mid_mode: true
            }
        );
    }

    #[test]
    fn test_toggling_cc_and_audio_sync_never_clobber_each_other() {
        let mut dsp_map = LyricTimeMap {
            offset_ms: -3500,
            ..Default::default()
        };
        dsp_map.set_auto_synced(crate::clock::AutoSyncSource::AudioDsp);
        assert!(!reset_time_map_if_source_matches(
            &mut dsp_map,
            crate::clock::AutoSyncSource::YoutubeCc
        ));
        assert_eq!(dsp_map.offset_ms, -3500);
        assert!(reset_time_map_if_source_matches(
            &mut dsp_map,
            crate::clock::AutoSyncSource::AudioDsp
        ));
        assert!(dsp_map.is_identity());

        let mut cc_map = LyricTimeMap {
            offset_ms: 4200,
            ..Default::default()
        };
        cc_map.set_auto_synced(crate::clock::AutoSyncSource::YoutubeCc);
        assert!(!reset_time_map_if_source_matches(
            &mut cc_map,
            crate::clock::AutoSyncSource::AudioDsp
        ));
        assert_eq!(cc_map.offset_ms, 4200);
        assert!(reset_time_map_if_source_matches(
            &mut cc_map,
            crate::clock::AutoSyncSource::YoutubeCc
        ));
        assert!(cc_map.is_identity());
    }

    #[test]
    fn test_dsp_event_guard_rejects_stale_gen_and_stopped_session() {
        assert!(should_accept_dsp_event(true, true, 5, 5));
        assert!(!should_accept_dsp_event(false, true, 5, 5));
        assert!(!should_accept_dsp_event(true, false, 5, 5));
        assert!(!should_accept_dsp_event(true, true, 6, 5));
    }

    #[test]
    fn test_post_drop_mid_refinement_preserves_session_drop_anchors() {
        let mut persisted = LyricTimeMap::default();
        persisted.set_auto_synced(AutoSyncSource::AudioDsp);
        let mut session = Some(persisted.clone());
        session
            .as_mut()
            .unwrap()
            .add_session_drop_anchor_pair(40.0, 50.0, 40.0);

        apply_dsp_offset_preserving_session_drops(&mut persisted, &mut session, -500);
        assert_eq!(persisted.offset_ms, -500);
        assert!(persisted.anchors.is_empty(), "Persisted map must NEVER carry session drop anchors");
        let sess = session.expect("Session map with DJ-drop anchors must be preserved");
        assert_eq!(sess.offset_ms, -500);
        assert_eq!(sess.anchors.len(), 2);
    }

    #[test]
    fn test_visual_offset_easing_never_rewinds_on_negative_correction() {
        // Negative offset update of -1.0s sets initial visual bias = +1.0s
        let mut bias = 1.0f64;
        let mut media_t = 20.0f64;
        let dt = 1.0 / 60.0;
        let mut prev_eff = media_t + bias;
        for _ in 0..180 {
            media_t += dt;
            bias = advance_visual_offset_bias(bias, dt);
            let eff = media_t + bias;
            assert!(
                eff >= prev_eff - 1e-6,
                "Monotonic visual easing must NEVER rewind backward: prev={prev_eff:.4}, eff={eff:.4}"
            );
            prev_eff = eff;
        }
        assert!(bias.abs() < 0.01, "Bias should converge to 0, got {bias:.4}");
    }

    #[test]
    fn test_plain_upgraded_by_cc_not_reclassified_on_cc_toggle_off() {
        assert!(is_effective_plain(true, false, AutoSyncSource::None));
        assert!(!is_effective_plain(true, true, AutoSyncSource::YoutubeCc));
        // After toggling auto_sync_with_cc OFF, auto_sync_source resets to None,
        // but CC-upgraded lines stay synced (NOT plain)!
        assert!(!is_effective_plain(true, true, AutoSyncSource::None));
    }

    #[test]
    fn test_heuristic_tempo_rate_source_allows_audio_dsp() {
        let mut tm = LyricTimeMap {
            lyric_rate: 1.25,
            ..Default::default()
        };
        tm.set_auto_synced(AutoSyncSource::CrossProvider);
        assert_eq!(tm.effective_auto_sync_source(), AutoSyncSource::CrossProvider);
        assert!(!reset_time_map_if_source_matches(&mut tm, AutoSyncSource::YoutubeCc));
        assert!((tm.lyric_rate - 1.25).abs() < 1e-6);
    }

    #[test]
    fn test_dsp_can_own_status_badge_policy() {
        assert!(dsp_can_own_status_badge(""));
        assert!(dsp_can_own_status_badge("🎧 DSP: đang lắng nghe..."));
        assert!(dsp_can_own_status_badge("Lời thuần (ước lượng thời gian)"));
        assert!(dsp_can_own_status_badge("✓ Đồng thuận 3 nguồn"));
        assert!(!dsp_can_own_status_badge("🎯 Tự căn YT CC (+1.20s · 18 câu)"));
        assert!(!dsp_can_own_status_badge("✓ Khớp chuẩn YT CC (24 câu)"));
        assert!(!dsp_can_own_status_badge("⚠ Bật nút CC trên YouTube 1s để tự căn giờ"));
    }

    #[test]
    fn test_should_run_audio_dsp_runs_word_learn_only_under_yt_cc_until_cache_complete() {
        let base = DspRunInput {
            auto_sync_with_audio: true,
            auto_sync_with_cc: true,
            is_playing: true,
            playback_stopped: false,
            visible: true,
            fullscreen_hidden: false,
            showcase_active: false,
            is_live_wall_mode: false,
            has_online_lyrics: true,
            ext_has_captions: false,
            is_tts: false,
            has_lines: true,
            has_manual_override: false,
            user_customized_map: false,
            auto_sync_source: AutoSyncSource::YoutubeCc,
            is_plain: false,
            can_learn_words: true,
            word_cache_complete: false,
            ext_driving: true,
            cc_fetch_state: "ok",
            grace_elapsed_ms: 0,
            media_pos_sec: 1.0,
        };

        // Role 3: synced line-level LRC under YT CC runs WordLearnOnly until cache complete
        assert_eq!(
            evaluate_audio_dsp_decision(&base),
            DspRunDecision::Run {
                mode: DspSessionMode::WordLearnOnly,
                start_in_mid_mode: true,
            }
        );

        // Once cache is complete -> Stop (0% CPU)
        assert_eq!(
            evaluate_audio_dsp_decision(&DspRunInput {
                word_cache_complete: true,
                ..base
            }),
            DspRunDecision::Stop
        );

        // Native word-level format (TTML/YRC/KRC/Enhanced LRC) under YT CC -> Stop (0% CPU)
        assert_eq!(
            evaluate_audio_dsp_decision(&DspRunInput {
                can_learn_words: false,
                ..base
            }),
            DspRunDecision::Stop
        );

        // Grace window check runs BEFORE Role 1/2/3 when cc_fetch_state is still empty
        assert_eq!(
            evaluate_audio_dsp_decision(&DspRunInput {
                cc_fetch_state: "",
                grace_elapsed_ms: 500,
                ..base
            }),
            DspRunDecision::DeferForCcGrace
        );

        // Without YT CC: incomplete cache -> LiveAlignAndLearn; complete cache -> LiveAlignOnly
        let no_cc = DspRunInput {
            auto_sync_source: AutoSyncSource::None,
            ext_driving: false,
            cc_fetch_state: "",
            ..base
        };
        assert_eq!(
            evaluate_audio_dsp_decision(&no_cc),
            DspRunDecision::Run {
                mode: DspSessionMode::LiveAlignAndLearn,
                start_in_mid_mode: false,
            }
        );
        assert_eq!(
            evaluate_audio_dsp_decision(&DspRunInput {
                word_cache_complete: true,
                ..no_cc
            }),
            DspRunDecision::Run {
                mode: DspSessionMode::LiveAlignOnly,
                start_in_mid_mode: false,
            }
        );

        // Plain lyrics stay on PlainPace even if can_learn_words were somehow true
        assert_eq!(
            evaluate_audio_dsp_decision(&DspRunInput {
                is_plain: true,
                ..no_cc
            }),
            DspRunDecision::Run {
                mode: DspSessionMode::PlainPace,
                start_in_mid_mode: false,
            }
        );
    }

    #[test]
    fn test_dsp_word_cache_flush_guards_noop_and_prevents_double_count_attempts() {
        let dir = std::env::temp_dir().join(format!(
            "float_lyric_state_flush_test_{}_{}",
            std::process::id(),
            crate::config::now_unix_secs()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let key = "test_track_key_01";
        let mut complete = false;
        let mut attempt_recorded = false;
        let mut learned: HashMap<usize, (Option<String>, CachedLineWords)> = HashMap::new();

        // 1. Brief < 20s skip with 0 lines -> NO disk write
        assert!(!flush_dsp_word_cache_in(
            &dir,
            key,
            &mut complete,
            20,
            &mut learned,
            12.0,
            &mut attempt_recorded
        ));
        assert!(!dir.join(format!("{key}.json")).exists());
        assert!(!attempt_recorded);

        // 2. Brief < 20s with 2 lines (< 6 min and < 35%) -> NO disk write, keeps buffered lines
        learned.insert(
            0,
            (
                Some("hello world again".into()),
                CachedLineWords {
                    confidence: 0.78,
                    words: vec![(0, 400), (400, 900), (900, 1400)],
                },
            ),
        );
        learned.insert(
            1,
            (
                None,
                CachedLineWords {
                    confidence: 0.80,
                    words: vec![(0, 500), (500, 1100)],
                },
            ),
        );
        assert!(!flush_dsp_word_cache_in(
            &dir,
            key,
            &mut complete,
            20,
            &mut learned,
            15.0,
            &mut attempt_recorded
        ));
        assert!(!dir.join(format!("{key}.json")).exists());
        assert_eq!(learned.len(), 2, "Sub-threshold buffer must be retained");

        // 3. Crossing 20s audible -> saves once, increments attempts to 1, clears buffer
        assert!(flush_dsp_word_cache_in(
            &dir,
            key,
            &mut complete,
            20,
            &mut learned,
            24.0,
            &mut attempt_recorded
        ));
        assert!(attempt_recorded);
        assert!(learned.is_empty());
        let saved = load_dsp_word_cache_in(&dir, key).expect("entry saved");
        assert_eq!(saved.attempts, 1);
        assert_eq!(saved.lines.len(), 2);

        // 4. Subsequent flush on pause/exit with no new lines -> NO-OP, attempts stays 1
        assert!(!flush_dsp_word_cache_in(
            &dir,
            key,
            &mut complete,
            20,
            &mut learned,
            28.0,
            &mut attempt_recorded
        ));
        let saved2 = load_dsp_word_cache_in(&dir, key).expect("entry still present");
        assert_eq!(saved2.attempts, 1, "Repeated flushes must NEVER double-count attempts");

        // 5. Subsequent flush with 1 new line -> updates disk, attempts STILL 1
        learned.insert(
            2,
            (
                None,
                CachedLineWords {
                    confidence: 0.85,
                    words: vec![(0, 350), (350, 900)],
                },
            ),
        );
        assert!(flush_dsp_word_cache_in(
            &dir,
            key,
            &mut complete,
            20,
            &mut learned,
            35.0,
            &mut attempt_recorded
        ));
        let saved3 = load_dsp_word_cache_in(&dir, key).expect("entry updated");
        assert_eq!(saved3.attempts, 1);
        assert_eq!(saved3.lines.len(), 3);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_worker_audible_progress_accumulates_across_restarts() {
        let dir = std::env::temp_dir().join(format!(
            "float_lyric_state_accum_test_{}_{}",
            std::process::id(),
            crate::config::now_unix_secs()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let key = "test_accum_key_01";
        let mut committed = 0.0f64;
        let mut worker = 0.0f64;
        let mut complete = false;
        let mut attempt_recorded = false;
        let mut learned: HashMap<usize, (Option<String>, CachedLineWords)> = HashMap::new();

        // Worker 1 plays 12s -> below 20s threshold
        record_worker_audible_progress(&mut worker, 6.0);
        record_worker_audible_progress(&mut worker, 12.0);
        assert!(!flush_dsp_word_cache_in(
            &dir,
            key,
            &mut complete,
            20,
            &mut learned,
            committed + worker,
            &mut attempt_recorded
        ));
        commit_worker_audible_progress(&mut committed, &mut worker);
        assert!((committed - 12.0).abs() < 1e-6);
        assert_eq!(worker, 0.0);

        // Worker 2 restarts and plays another 12s -> total 24s >= 20s!
        record_worker_audible_progress(&mut worker, 6.0);
        record_worker_audible_progress(&mut worker, 12.0);
        assert!(flush_dsp_word_cache_in(
            &dir,
            key,
            &mut complete,
            20,
            &mut learned,
            committed + worker,
            &mut attempt_recorded
        ));
        let saved = load_dsp_word_cache_in(&dir, key).expect("entry saved after 12s + 12s = 24s");
        assert_eq!(saved.attempts, 1);

        // Repeated flush while worker 2 keeps running must NOT double-count attempts
        record_worker_audible_progress(&mut worker, 14.0);
        assert!(!flush_dsp_word_cache_in(
            &dir,
            key,
            &mut complete,
            20,
            &mut learned,
            committed + worker,
            &mut attempt_recorded
        ));
        commit_worker_audible_progress(&mut committed, &mut worker);
        assert!((committed - 26.0).abs() < 1e-6);
        assert_eq!(worker, 0.0);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_record_learned_line_update_only_persists_applied_line_idx() {
        let mut applied = false;
        let mut confs: HashMap<usize, f32> = HashMap::new();
        let mut buffered: HashMap<usize, (Option<String>, CachedLineWords)> = HashMap::new();
        let update = LearnedLineUpdate {
            line_idx: 0,
            chorus_key: Some("shine bright".to_string()),
            timing: CachedLineWords {
                confidence: 0.88,
                words: vec![(0, 400), (400, 900)],
            },
        };

        // Propagated chorus line 2 updated, but source line 0 was rejected
        assert!(record_learned_line_update(
            &[2],
            &update,
            &mut applied,
            &mut confs,
            &mut buffered
        ));
        assert!(applied, "propagated line update must mark applied_word_timings");
        assert!(
            !confs.contains_key(&0),
            "rejected line_idx 0 must NOT be inserted into dsp_learned_confidences"
        );
        assert!(
            !buffered.contains_key(&0),
            "rejected line_idx 0 must NOT be inserted into dsp_session_learned_words"
        );

        // When source line 0 IS in updated_lines, it must be recorded
        assert!(record_learned_line_update(
            &[0, 2],
            &update,
            &mut applied,
            &mut confs,
            &mut buffered
        ));
        assert_eq!(confs.get(&0).copied(), Some(0.88));
        assert!(buffered.contains_key(&0));
    }

    #[test]
    fn test_apply_dsp_word_cache_entry_warm_starts_exact_and_chorus_templates() {
        let raw = "[00:01.00] shine bright like diamonds\n\
                   [00:03.00] walking through the rain\n\
                   [00:07.00] shine bright like diamonds\n\
                   [00:09.00] shine bright like diamonds\n\
                   [00:14.00] ending line here\n";
        let mut synced = parse_lrc_full(raw, 20.0);
        assert_eq!(synced.lines.len(), 5);
        // Line 0 span = 2.0s; line 2 span = 2.0s (ratio 1.0, valid); line 3 span = 5.0s (ratio 2.5, rejected)
        let words_per_line = build_words_per_line(&synced.lines, &synced.bubbles);
        assert_eq!(words_per_line[0].len(), 4);
        assert_eq!(count_eligible_word_lines(&synced.lines, &synced.bubbles), 5);

        let orig_line3_w1_start = synced.bubbles[synced.lines[3].word_start_idx + 1].start_time;

        let mut entry = DspWordCacheEntry::default();
        let line0_words = vec![(0, 300), (300, 750), (750, 1200), (1200, 2000)];
        entry.lines.insert(
            0,
            CachedLineWords {
                confidence: 0.88,
                words: line0_words.clone(),
            },
        );
        entry.chorus_templates.insert(
            normalized_chorus_key(&synced.lines[0].text).unwrap(),
            CachedLineWords {
                confidence: 0.88,
                words: line0_words,
            },
        );

        let (confs, applied) =
            apply_dsp_word_cache_entry(&synced.lines, &mut synced.bubbles, &entry);
        assert_eq!(applied, 2, "line 0 (exact) + line 2 (chorus scaled); line 3 outside ±25%");
        assert_eq!(confs.len(), 1);
        assert_eq!(confs.get(&0).copied(), Some(0.88));
        assert!(!confs.contains_key(&2), "chorus fallback must stay learnable");
        let line2_ratio = (synced.lines[2].end_time - synced.lines[2].start_time) / 2.0;
        let expected_line2_w1 = synced.lines[2].start_time + 0.30 * line2_ratio;
        assert!((synced.bubbles[synced.lines[0].word_start_idx + 1].start_time - 1.30).abs() < 0.01);
        assert!(
            (synced.bubbles[synced.lines[2].word_start_idx + 1].start_time - expected_line2_w1)
                .abs()
                < 0.01
        );
        assert!(
            (synced.bubbles[synced.lines[3].word_start_idx + 1].start_time - orig_line3_w1_start)
                .abs()
                < 1e-6
        );
    }

    #[test]
    fn test_compute_dsp_status_badge_learning_cache_and_yt_cc_protection() {
        let listening = AudioCaptureState::Listening {
            app_label: "Chrome".into(),
        };
        // YT CC badge must never be overwritten
        assert_eq!(
            compute_dsp_status_badge(
                "🎯 Tự căn YT CC (+1.20s · 18 câu)",
                true,
                false,
                &listening,
                None,
                0,
                true,
                3,
                20,
                false,
                true,
                false
            ),
            None
        );

        // WordLearnOnly shows progress
        assert_eq!(
            compute_dsp_status_badge(
                "",
                true,
                false,
                &listening,
                None,
                0,
                true,
                3,
                20,
                false,
                true,
                false
            ),
            Some("🎧 DSP: học từng từ (3/20 câu)".to_string())
        );

        // LiveAlignAndLearn shows lock badge before first learned line, then switches to progress
        assert_eq!(
            compute_dsp_status_badge(
                "",
                true,
                false,
                &listening,
                Some(DspLockKind::Verified),
                0,
                false,
                0,
                20,
                false,
                false,
                false
            ),
            Some("🎧 DSP: chuẩn nhịp".to_string())
        );
        assert_eq!(
            compute_dsp_status_badge(
                "🎧 DSP: chuẩn nhịp",
                true,
                false,
                &listening,
                Some(DspLockKind::Verified),
                0,
                false,
                2,
                20,
                false,
                true,
                false
            ),
            Some("🎧 DSP: học từng từ (2/20 câu)".to_string())
        );

        // Complete cache while Idle (0% CPU) keeps cache badge
        assert_eq!(
            compute_dsp_status_badge(
                "",
                true,
                false,
                &AudioCaptureState::Idle,
                None,
                0,
                false,
                16,
                20,
                true,
                true,
                true
            ),
            Some("🎧 DSP: từng từ (cache)".to_string())
        );

        // Toggled off clears DSP badge
        assert_eq!(
            compute_dsp_status_badge(
                "🎧 DSP: từng từ (cache)",
                false,
                false,
                &AudioCaptureState::Idle,
                None,
                0,
                false,
                0,
                0,
                false,
                false,
                false
            ),
            Some(String::new())
        );
    }
}
