use crate::config::{AiConfig, AiProvider, DisplayMode, ThemeId};
use crate::logger;
use crate::lrc::YoutubeCaptionCue;
use crate::lyrics::LyricsFetcher;
use crate::providers::metadata::MusicAttribution;
use crate::providers::VersionKind;
use crate::updater::UpdateStatus;
use crate::window::WakeSender;
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::{oneshot, Semaphore};

pub const BRIDGE_PORT: u16 = 18973;
const MAX_CONCURRENT_CONNS: usize = 8;
const MAX_BODY_BYTES: usize = 1024 * 1024; // 1 MB max payload for /update
const MAX_CONTROL_BODY_BYTES: usize = 256 * 1024; // 256 KB max payload for /control (allows optional fresh JPEG frame on AI identify)
const MAX_AI_TRACKLIST_BODY_BYTES: usize = 48 * 1024; // 48 KB max payload for /ai-tracklist (long 1h descriptions)
const MAX_HEADER_BYTES: usize = 16 * 1024;
const REQUEST_DEADLINE: Duration = Duration::from_secs(5);
const AI_REQUEST_DEADLINE: Duration = Duration::from_secs(16);
const READ_CHUNK_TIMEOUT: Duration = Duration::from_secs(2);
const CONTROL_REPLY_TIMEOUT: Duration = Duration::from_secs(2);

fn default_playback_rate() -> f64 {
    1.0
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionMediaPacket {
    #[serde(default)]
    pub video_id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub artist: String,
    #[serde(default)]
    pub position: f64,
    #[serde(default)]
    pub duration: f64,
    #[serde(default = "default_playback_rate")]
    pub playback_rate: f64,
    #[serde(default)]
    pub is_playing: bool,
    #[serde(default)]
    pub is_stopped: bool,
    #[serde(default)]
    pub is_ad: bool,
    /// When true (explicit user seek / Prev / Next sentence), snap clock immediately instead of PLL smoothing
    #[serde(default)]
    pub force_snap: bool,
    /// Client wall-clock timestamp (Unix ms) when `position` was read from `<video>.currentTime`
    #[serde(default)]
    pub captured_at_ms: Option<i64>,
    /// Status of background caption fetch (`"ok"` | `"none"` | `"pot_gated"`)
    #[serde(default)]
    pub cc_fetch_state: Option<String>,
    /// Full timed YouTube CC captions (parsed from json3) when available
    pub captions: Option<Vec<YoutubeCaptionCue>>,
    #[serde(default)]
    pub captions_lang: Option<String>,
    /// Live CC DOM text fallback when timedtext json3 is unavailable
    pub live_caption_text: Option<String>,
    /// Optional tab identifier from background.js for multi-tab arbitration
    #[serde(default)]
    pub tab_id: Option<i64>,
    #[serde(default)]
    pub source_site: Option<String>,
    /// Rich YouTube metadata (sent once per video/meta refresh, omitted on heartbeats)
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub keywords: Vec<String>,
    #[serde(default)]
    pub music_attribution: Option<MusicAttribution>,
    #[serde(default)]
    pub music_attributions: Vec<MusicAttribution>,
    #[serde(default)]
    pub chapters: Vec<AiTracklistChapter>,
    #[serde(default)]
    pub local_tracklist: Vec<LocalTracklistEntry>,
    #[serde(default)]
    pub video_category: Option<String>,
    /// True when the user explicitly turned on YouTube CC (hooked timedtext/DOM); false for proactive background fetch
    #[serde(default)]
    pub cc_user_enabled: bool,
    /// True when the caption track is YouTube auto-generated speech recognition (`kind === "asr"`)
    #[serde(default)]
    pub cc_is_asr: bool,
    /// Optional language / provider / keyword hints carried from an AI-extracted compilation tracklist item
    #[serde(default)]
    pub preferred_language: Option<String>,
    #[serde(default)]
    pub preferred_providers: Vec<String>,
    #[serde(default)]
    pub search_keywords: Vec<String>,
    /// Best YouTube cover/thumbnail URL for Vision AI OCR
    #[serde(default)]
    pub thumbnail_url: Option<String>,
    /// Lightweight base64 JPEG frame captured from `<video>` (sent once per video/track change for Vision AI OCR)
    #[serde(default)]
    pub video_frame_jpeg: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalTracklistEntry {
    #[serde(default)]
    pub start_sec: Option<f64>,
    #[serde(default)]
    pub label: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiTracklistChapter {
    #[serde(default)]
    pub start_sec: f64,
    #[serde(default)]
    pub raw_text: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiTracklistRequest {
    #[serde(default)]
    pub video_id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub duration: f64,
    #[serde(default)]
    pub current_position: f64,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub keywords: Vec<String>,
    #[serde(default)]
    pub chapters: Vec<AiTracklistChapter>,
    #[serde(default)]
    pub local_tracklist: Vec<LocalTracklistEntry>,
    #[serde(default)]
    pub music_attributions: Vec<MusicAttribution>,
    #[serde(default)]
    pub bypass_cache: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiTracklistItem {
    pub start_sec: Option<f64>,
    pub title: String,
    #[serde(default)]
    pub artist: String,
    #[serde(default)]
    pub search_keywords: Vec<String>,
    #[serde(default)]
    pub language: String,
    #[serde(default)]
    pub providers: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiTracklistResponse {
    pub ok: bool,
    #[serde(default)]
    pub cached: bool,
    #[serde(default)]
    pub is_compilation: bool,
    #[serde(default)]
    pub tracks: Vec<AiTracklistItem>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiModelsRequest {
    pub provider: AiProvider,
    #[serde(default)]
    pub api_key: String,
    #[serde(default)]
    pub base_url: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AiModelsResponse {
    pub ok: bool,
    pub models: Vec<String>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncPreviewLine {
    pub idx: usize,
    pub start_sec: f64,
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CandidateChoiceInfo {
    pub idx: usize,
    pub provider: String,
    pub format: String,
    pub title: String,
    pub artist: String,
    pub duration_sec: Option<f64>,
    pub consensus_count: usize,
    pub cc_match_pct: Option<u8>,
    pub is_active: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticsResponse {
    pub ok: bool,
    pub report_text: String,
    pub github_issue_url: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppRemoteState {
    pub ok: bool,
    pub app_version: &'static str,
    pub track_title: String,
    pub track_artist: String,
    pub source_badge: String,
    pub status_hint: String,
    pub bubbles_count: usize,
    pub lines_count: usize,
    pub is_playing: bool,
    pub playback_stopped: bool,
    pub showcase_active: bool,
    pub has_manual_override: bool,
    pub current_offset_ms: i32,
    pub lyric_rate: f64,
    pub version_kind: VersionKind,
    pub is_reference_fallback: bool,
    pub anchors_count: usize,
    pub media_position: f64,
    pub active_line_idx: Option<usize>,
    pub sync_preview_lines: Vec<SyncPreviewLine>,
    pub visible: bool,
    pub locked: bool,
    pub always_on_top: bool,
    pub corner: String,
    pub display_mode: DisplayMode,
    pub theme: ThemeId,
    pub custom_accent_color: Option<String>,
    pub effective_accent_hex: String,
    pub bubble_scale: f32,
    pub float_speed: f32,
    pub backdrop_opacity: f32,
    pub fx_enabled: bool,
    pub show_translation: bool,
    pub show_track_header: bool,
    pub auto_hide_when_paused: bool,
    pub fade_on_hover_locked: bool,
    pub auto_hide_fullscreen: bool,
    pub exclude_from_capture: bool,
    pub low_ram_mode: bool,
    pub autostart: bool,
    pub enable_amll: bool,
    pub enable_lrclib: bool,
    pub enable_qqmusic: bool,
    pub enable_netease: bool,
    pub enable_kugou: bool,
    pub auto_sync_with_cc: bool,
    pub sync_status_badge: String,
    pub sync_confidence: f32,
    pub has_ref_cc: bool,
    pub ref_cc_is_asr: bool,
    pub cc_fetch_state: String,
    pub candidate_choices: Vec<CandidateChoiceInfo>,
    pub resolved_title: String,
    pub resolved_artist: String,
    pub resolved_source: String,
    pub resolved_providers: Vec<String>,
    pub resolved_keywords: Vec<String>,
    pub ai_reason: String,
    pub ai_ocr_text: String,
    pub matched_title: String,
    pub matched_artist: String,
    pub has_query_override: bool,
    pub ai_provider: AiProvider,
    pub ai_model: String,
    pub ai_base_url: String,
    pub ai_has_api_key: bool,
    pub ai_auto_verify: bool,
    pub ai_send_images: bool,
    pub update_status: UpdateStatus,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteControlPatch {
    pub action: Option<String>,
    pub silent: Option<bool>,
    pub adjust_offset_ms: Option<i32>,
    pub offset_ms: Option<i32>,
    pub lyric_rate: Option<f64>,
    pub adjust_lyric_rate: Option<f64>,
    /// Pins `lines[idx].start_time` onto the current media playback position (Remix Tap-Sync / DJ Drop jump)
    pub anchor_line_idx: Option<usize>,
    pub locked: Option<bool>,
    pub visible: Option<bool>,
    pub always_on_top: Option<bool>,
    pub corner: Option<String>,
    pub display_mode: Option<DisplayMode>,
    pub theme: Option<ThemeId>,
    /// "#rrggbb" to apply a custom accent color, or "" to reset back to `theme`
    pub custom_accent_color: Option<String>,
    pub bubble_scale: Option<f32>,
    pub float_speed: Option<f32>,
    pub backdrop_opacity: Option<f32>,
    pub fx_enabled: Option<bool>,
    pub show_translation: Option<bool>,
    pub show_track_header: Option<bool>,
    pub auto_hide_when_paused: Option<bool>,
    pub fade_on_hover_locked: Option<bool>,
    pub auto_hide_fullscreen: Option<bool>,
    pub exclude_from_capture: Option<bool>,
    pub low_ram_mode: Option<bool>,
    pub autostart: Option<bool>,
    pub enable_amll: Option<bool>,
    pub enable_lrclib: Option<bool>,
    pub enable_qqmusic: Option<bool>,
    pub enable_netease: Option<bool>,
    pub enable_kugou: Option<bool>,
    pub auto_sync_with_cc: Option<bool>,
    /// 1-click candidate switcher from multi-provider pool
    pub select_candidate_idx: Option<usize>,
    /// Manual quick-fix song override from popup (persisted per track/video)
    pub override_query_title: Option<String>,
    pub override_query_artist: Option<String>,
    /// Optional AI song identification & provider routing settings
    pub ai_provider: Option<AiProvider>,
    pub ai_api_key: Option<String>,
    pub ai_model: Option<String>,
    pub ai_base_url: Option<String>,
    pub ai_auto_verify: Option<bool>,
    pub ai_send_images: Option<bool>,
    /// Optional fresh base64 JPEG captured from the live `<video>` when clicking "Dùng AI"
    pub video_frame_jpeg: Option<String>,
}

pub struct BridgeControlRequest {
    pub patch: Option<RemoteControlPatch>,
    pub reply: oneshot::Sender<AppRemoteState>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum RequestValidation {
    Health,
    GetState,
    Diagnostics,
    Update { content_length: usize },
    Control { content_length: usize },
    AiTracklist { content_length: usize },
    AiModels { content_length: usize },
    ExtensionPreflight,
    Reject { status: u16, reason: &'static str },
}

pub fn is_allowed_origin(origin: &str) -> bool {
    let o = origin.trim().to_ascii_lowercase();
    !o.contains('\r')
        && !o.contains('\n')
        && (o.starts_with("chrome-extension://") || o.starts_with("moz-extension://"))
}

fn extract_allowed_origin(header_str: &str) -> Option<String> {
    for line in header_str.lines().skip(1) {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("origin") {
                let val = v.trim();
                if is_allowed_origin(val) {
                    return Some(val.to_string());
                }
            }
        }
    }
    None
}

/// Ensures saved API keys are NEVER reused across different OpenAI-compatible vendor endpoints
/// (e.g. switching from OpenAI to Groq or DeepSeek without entering a new key).
pub(crate) fn should_reuse_saved_ai_key(saved: &AiConfig, req: &AiModelsRequest) -> bool {
    if saved.provider != req.provider || saved.api_key.trim().is_empty() {
        return false;
    }
    match req.provider {
        AiProvider::Disabled => false,
        AiProvider::Gemini => true,
        AiProvider::OpenAiCompatible => {
            let s_url = saved.base_url.trim().trim_end_matches('/').to_ascii_lowercase();
            let r_url = req.base_url.trim().trim_end_matches('/').to_ascii_lowercase();
            !s_url.is_empty() && s_url == r_url
        }
    }
}

/// Validates HTTP request line + headers strictly:
/// - Rejects browser origins other than extension contexts (`chrome-extension://`, `moz-extension://`)
/// - Exact path matching (`/health`, `/state`, `/update`, `/control`)
/// - Requires `Content-Type: application/json` on `POST /update` and `POST /control`
/// - Rejects oversized payloads
pub fn validate_http_headers(header_str: &str) -> RequestValidation {
    let mut lines = header_str.lines();
    let first_line = lines.next().unwrap_or("").trim();
    let mut parts = first_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let path = parts.next().unwrap_or("");

    let mut origin: Option<&str> = None;
    let mut content_type: Option<&str> = None;
    let mut content_length: usize = 0;
    let mut has_invalid_cl = false;

    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim();
            let val = v.trim();
            if key.eq_ignore_ascii_case("origin") {
                origin = Some(val);
            } else if key.eq_ignore_ascii_case("content-type") {
                content_type = Some(val);
            } else if key.eq_ignore_ascii_case("content-length") {
                match val.parse::<usize>() {
                    Ok(n) => content_length = n,
                    Err(_) => has_invalid_cl = true,
                }
            }
        }
    }

    if let Some(orig) = origin {
        if !is_allowed_origin(orig) {
            return RequestValidation::Reject {
                status: 403,
                reason: "Forbidden Origin",
            };
        }
    }

    if has_invalid_cl {
        return RequestValidation::Reject {
            status: 400,
            reason: "Invalid Content-Length",
        };
    }

    let is_json = content_type
        .map(|ct| ct.to_ascii_lowercase().contains("application/json"))
        .unwrap_or(false);

    match (method, path) {
        ("GET", "/health") => RequestValidation::Health,
        ("GET", "/state") => RequestValidation::GetState,
        ("GET", "/diagnostics") => RequestValidation::Diagnostics,
        ("POST", "/update") => {
            if content_length > MAX_BODY_BYTES {
                return RequestValidation::Reject {
                    status: 413,
                    reason: "Payload Too Large",
                };
            }
            if !is_json {
                return RequestValidation::Reject {
                    status: 415,
                    reason: "Unsupported Media Type",
                };
            }
            RequestValidation::Update { content_length }
        }
        ("POST", "/control") => {
            if content_length > MAX_CONTROL_BODY_BYTES {
                return RequestValidation::Reject {
                    status: 413,
                    reason: "Payload Too Large",
                };
            }
            if !is_json {
                return RequestValidation::Reject {
                    status: 415,
                    reason: "Unsupported Media Type",
                };
            }
            RequestValidation::Control { content_length }
        }
        ("POST", "/ai-tracklist") => {
            if content_length > MAX_AI_TRACKLIST_BODY_BYTES {
                return RequestValidation::Reject {
                    status: 413,
                    reason: "Payload Too Large",
                };
            }
            if !is_json {
                return RequestValidation::Reject {
                    status: 415,
                    reason: "Unsupported Media Type",
                };
            }
            RequestValidation::AiTracklist { content_length }
        }
        ("POST", "/ai-models") => {
            if content_length > MAX_CONTROL_BODY_BYTES {
                return RequestValidation::Reject {
                    status: 413,
                    reason: "Payload Too Large",
                };
            }
            if !is_json {
                return RequestValidation::Reject {
                    status: 415,
                    reason: "Unsupported Media Type",
                };
            }
            RequestValidation::AiModels { content_length }
        }
        ("OPTIONS", "/state" | "/control" | "/update" | "/health" | "/diagnostics" | "/ai-tracklist" | "/ai-models") => {
            if origin.is_some_and(is_allowed_origin) {
                RequestValidation::ExtensionPreflight
            } else {
                RequestValidation::Reject {
                    status: 403,
                    reason: "CORS Preflight Disabled",
                }
            }
        }
        ("OPTIONS", _) => RequestValidation::Reject {
            status: 403,
            reason: "CORS Preflight Disabled",
        },
        _ => RequestValidation::Reject {
            status: 404,
            reason: "Not Found",
        },
    }
}

async fn write_response(
    stream: &mut tokio::net::TcpStream,
    status: u16,
    reason: &str,
    body: &str,
    allowed_origin: Option<&str>,
) {
    let cors_headers = match allowed_origin {
        Some(orig) => format!("Access-Control-Allow-Origin: {orig}\r\nVary: Origin\r\n"),
        None => String::new(),
    };
    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\n{cors_headers}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(resp.as_bytes()).await;
}

async fn write_preflight_response(stream: &mut tokio::net::TcpStream, origin: &str) {
    let resp = format!(
        "HTTP/1.1 204 No Content\r\nAccess-Control-Allow-Origin: {origin}\r\nAccess-Control-Allow-Methods: GET, POST\r\nAccess-Control-Allow-Headers: Content-Type\r\nAccess-Control-Max-Age: 600\r\nVary: Origin\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    );
    let _ = stream.write_all(resp.as_bytes()).await;
}

async fn handle_control_roundtrip(
    stream: &mut tokio::net::TcpStream,
    control_tx: &WakeSender<BridgeControlRequest>,
    patch: Option<RemoteControlPatch>,
    allowed_origin: Option<&str>,
) {
    let (reply_tx, reply_rx) = oneshot::channel();
    if control_tx
        .send(BridgeControlRequest {
            patch,
            reply: reply_tx,
        })
        .is_err()
    {
        write_response(
            stream,
            503,
            "Service Unavailable",
            r#"{"ok":false,"error":"app_closing"}"#,
            allowed_origin,
        )
        .await;
        return;
    }
    match tokio::time::timeout(CONTROL_REPLY_TIMEOUT, reply_rx).await {
        Ok(Ok(state)) => match serde_json::to_string(&state) {
            Ok(json) => write_response(stream, 200, "OK", &json, allowed_origin).await,
            Err(_) => {
                write_response(
                    stream,
                    500,
                    "Internal Server Error",
                    r#"{"ok":false}"#,
                    allowed_origin,
                )
                .await
            }
        },
        _ => {
            write_response(
                stream,
                504,
                "Gateway Timeout",
                r#"{"ok":false,"error":"timeout"}"#,
                allowed_origin,
            )
            .await
        }
    }
}

/// Hardened localhost HTTP/1.1 receiver (`127.0.0.1:18973`) for the Chrome/Edge
/// YouTube CC, Web TTS Reader, and Remote App Settings Companion Extension.
/// Uses ~0 MB extra RAM, zero CORS `*` exposure, bounded concurrency, and overall read deadlines.
#[allow(clippy::too_many_arguments)]
pub async fn run_http_bridge(
    tx: WakeSender<ExtensionMediaPacket>,
    control_tx: WakeSender<BridgeControlRequest>,
    diag_tx: WakeSender<oneshot::Sender<DiagnosticsResponse>>,
    active_caption_video: Arc<Mutex<String>>,
    preferred_cc_lang: Arc<Mutex<(String, String)>>,
    fetcher: Arc<LyricsFetcher>,
    ai_config: Arc<RwLock<AiConfig>>,
    on_bind_failed: Option<WakeSender<String>>,
) {
    let addr = format!("127.0.0.1:{BRIDGE_PORT}");
    // Brief retry loop handles seamless port handoff during `--relaunch` right after self-update
    let mut listener_opt = None;
    let mut last_err = String::new();
    for attempt in 0..10 {
        match TcpListener::bind(&addr).await {
            Ok(l) => {
                logger::log_info(&format!("HTTP bridge listening on {addr}"));
                listener_opt = Some(l);
                break;
            }
            Err(e) => {
                last_err = e.to_string();
                if attempt < 9 {
                    tokio::time::sleep(Duration::from_millis(150)).await;
                }
            }
        }
    }
    let Some(listener) = listener_opt else {
        let msg = format!("Không thể mở cổng Bridge {addr}: {last_err}");
        logger::log_warn(&msg);
        if let Some(err_tx) = on_bind_failed {
            let _ = err_tx.send(msg);
        }
        return;
    };

    let sem = Arc::new(Semaphore::new(MAX_CONCURRENT_CONNS));

    loop {
        let Ok((mut stream, _)) = listener.accept().await else {
            continue;
        };
        let Ok(permit) = sem.clone().try_acquire_owned() else {
            let _ = write_response(
                &mut stream,
                503,
                "Service Unavailable",
                r#"{"ok":false,"error":"busy"}"#,
                None,
            )
            .await;
            continue;
        };
        let tx_clone = tx.clone();
        let control_clone = control_tx.clone();
        let diag_clone = diag_tx.clone();
        let cap_vid_clone = active_caption_video.clone();
        let pref_cc_clone = preferred_cc_lang.clone();
        let fetcher_clone = fetcher.clone();
        let ai_cfg_clone = ai_config.clone();
        tokio::spawn(async move {
            let _permit = permit;
            let mut ai_tracklist_job: Option<(AiTracklistRequest, Option<String>)> = None;
            let mut ai_models_job: Option<(AiModelsRequest, Option<String>)> = None;

            let _ = tokio::time::timeout(REQUEST_DEADLINE, async {
                let mut buf = Vec::with_capacity(4096);
                let mut chunk = [0u8; 4096];
                let mut header_end: Option<usize> = None;
                let mut validation: Option<RequestValidation> = None;
                let mut allowed_origin: Option<String> = None;

                loop {
                    match tokio::time::timeout(READ_CHUNK_TIMEOUT, stream.read(&mut chunk)).await {
                        Ok(Ok(0)) | Err(_) => break,
                        Ok(Ok(n)) => {
                            let prev_len = buf.len();
                            buf.extend_from_slice(&chunk[..n]);

                            if header_end.is_none() {
                                let scan_from = prev_len.saturating_sub(3);
                                if let Some(rel) = find_subsequence(&buf[scan_from..], b"\r\n\r\n")
                                {
                                    let pos = scan_from + rel;
                                    header_end = Some(pos + 4);
                                    let header_str = String::from_utf8_lossy(&buf[..pos]);
                                    allowed_origin = extract_allowed_origin(&header_str);
                                    let val = validate_http_headers(&header_str);
                                    match val {
                                        RequestValidation::Health => {
                                            write_response(
                                                &mut stream,
                                                200,
                                                "OK",
                                                r#"{"ok":true,"app":"FloatLyric-Native"}"#,
                                                allowed_origin.as_deref(),
                                            )
                                            .await;
                                            return;
                                        }
                                        RequestValidation::GetState => {
                                            handle_control_roundtrip(
                                                &mut stream,
                                                &control_clone,
                                                None,
                                                allowed_origin.as_deref(),
                                            )
                                            .await;
                                            return;
                                        }
                                        RequestValidation::Diagnostics => {
                                            let (d_tx, d_rx) = oneshot::channel();
                                            if diag_clone.send(d_tx).is_ok() {
                                                if let Ok(Ok(resp)) = tokio::time::timeout(
                                                    CONTROL_REPLY_TIMEOUT,
                                                    d_rx,
                                                )
                                                .await
                                                {
                                                    if let Ok(json) = serde_json::to_string(&resp) {
                                                        write_response(
                                                            &mut stream,
                                                            200,
                                                            "OK",
                                                            &json,
                                                            allowed_origin.as_deref(),
                                                        )
                                                        .await;
                                                        return;
                                                    }
                                                }
                                            }
                                            write_response(
                                                &mut stream,
                                                503,
                                                "Service Unavailable",
                                                r#"{"ok":false}"#,
                                                allowed_origin.as_deref(),
                                            )
                                            .await;
                                            return;
                                        }
                                        RequestValidation::ExtensionPreflight => {
                                            if let Some(ref orig) = allowed_origin {
                                                write_preflight_response(&mut stream, orig).await;
                                            }
                                            return;
                                        }
                                        RequestValidation::Reject { status, reason } => {
                                            write_response(
                                                &mut stream,
                                                status,
                                                reason,
                                                r#"{"ok":false}"#,
                                                allowed_origin.as_deref(),
                                            )
                                            .await;
                                            return;
                                        }
                                        RequestValidation::Update { .. }
                                        | RequestValidation::Control { .. }
                                        | RequestValidation::AiTracklist { .. }
                                        | RequestValidation::AiModels { .. } => {
                                            validation = Some(val);
                                        }
                                    }
                                } else if buf.len() > MAX_HEADER_BYTES {
                                    write_response(
                                        &mut stream,
                                        431,
                                        "Request Header Fields Too Large",
                                        r#"{"ok":false}"#,
                                        None,
                                    )
                                    .await;
                                    return;
                                }
                            }

                            if let (Some(hend), Some(ref val)) = (header_end, &validation) {
                                let (content_length, max_body) = match *val {
                                    RequestValidation::Update { content_length } => {
                                        (content_length, MAX_BODY_BYTES)
                                    }
                                    RequestValidation::Control { content_length } => {
                                        (content_length, MAX_CONTROL_BODY_BYTES)
                                    }
                                    RequestValidation::AiTracklist { content_length } => {
                                        (content_length, MAX_AI_TRACKLIST_BODY_BYTES)
                                    }
                                    RequestValidation::AiModels { content_length } => {
                                        (content_length, MAX_CONTROL_BODY_BYTES)
                                    }
                                    _ => continue,
                                };
                                if buf.len() >= hend + content_length {
                                    break;
                                }
                                if buf.len() > hend + max_body {
                                    write_response(
                                        &mut stream,
                                        413,
                                        "Payload Too Large",
                                        r#"{"ok":false}"#,
                                        allowed_origin.as_deref(),
                                    )
                                    .await;
                                    return;
                                }
                            }
                        }
                        Ok(Err(_)) => break,
                    }
                }

                let (Some(hend), Some(val)) = (header_end, validation) else {
                    return;
                };

                match val {
                    RequestValidation::Update { content_length } => {
                        if buf.len() < hend + content_length {
                            write_response(
                                &mut stream,
                                400,
                                "Bad Request",
                                r#"{"ok":false}"#,
                                allowed_origin.as_deref(),
                            )
                            .await;
                            return;
                        }
                        let body = &buf[hend..hend + content_length];
                        if let Ok(packet) = serde_json::from_slice::<ExtensionMediaPacket>(body) {
                            let need_captions = !packet.is_stopped
                                && !packet.is_ad
                                && !packet.video_id.is_empty()
                                && !packet.video_id.starts_with("tts:")
                                && !packet.video_id.starts_with("yttrk:")
                                && packet.captions.as_ref().is_none_or(|c| c.is_empty())
                                && cap_vid_clone
                                    .lock()
                                    .map(|cur| *cur != packet.video_id)
                                    .unwrap_or(false);
                            let pref_lang = pref_cc_clone.lock().ok().and_then(|guard| {
                                if !guard.1.is_empty() && guard.0 == packet.video_id {
                                    Some(guard.1.clone())
                                } else {
                                    None
                                }
                            });
                            let _ = tx_clone.send(packet);
                            let resp_body = match pref_lang {
                                Some(lang) => format!(
                                    r#"{{"ok":true,"needCaptions":{},"preferredCcLang":"{}"}}"#,
                                    if need_captions { "true" } else { "false" },
                                    lang
                                ),
                                None => {
                                    if need_captions {
                                        r#"{"ok":true,"needCaptions":true}"#.to_string()
                                    } else {
                                        r#"{"ok":true,"needCaptions":false}"#.to_string()
                                    }
                                }
                            };
                            write_response(
                                &mut stream,
                                200,
                                "OK",
                                &resp_body,
                                allowed_origin.as_deref(),
                            )
                            .await;
                        } else {
                            write_response(
                                &mut stream,
                                400,
                                "Bad Request",
                                r#"{"ok":false}"#,
                                allowed_origin.as_deref(),
                            )
                            .await;
                        }
                    }
                    RequestValidation::Control { content_length } => {
                        if buf.len() < hend + content_length {
                            write_response(
                                &mut stream,
                                400,
                                "Bad Request",
                                r#"{"ok":false}"#,
                                allowed_origin.as_deref(),
                            )
                            .await;
                            return;
                        }
                        let body = &buf[hend..hend + content_length];
                        if let Ok(patch) = serde_json::from_slice::<RemoteControlPatch>(body) {
                            handle_control_roundtrip(
                                &mut stream,
                                &control_clone,
                                Some(patch),
                                allowed_origin.as_deref(),
                            )
                            .await;
                        } else {
                            write_response(
                                &mut stream,
                                400,
                                "Bad Request",
                                r#"{"ok":false}"#,
                                allowed_origin.as_deref(),
                            )
                            .await;
                        }
                    }
                    RequestValidation::AiTracklist { content_length } => {
                        if buf.len() < hend + content_length {
                            write_response(
                                &mut stream,
                                400,
                                "Bad Request",
                                r#"{"ok":false,"error":"incomplete_body"}"#,
                                allowed_origin.as_deref(),
                            )
                            .await;
                            return;
                        }
                        let body = &buf[hend..hend + content_length];
                        if let Ok(req) = serde_json::from_slice::<AiTracklistRequest>(body) {
                            ai_tracklist_job = Some((req, allowed_origin.clone()));
                        } else {
                            write_response(
                                &mut stream,
                                400,
                                "Bad Request",
                                r#"{"ok":false,"error":"invalid_json"}"#,
                                allowed_origin.as_deref(),
                            )
                            .await;
                        }
                    }
                    RequestValidation::AiModels { content_length } => {
                        if buf.len() < hend + content_length {
                            write_response(
                                &mut stream,
                                400,
                                "Bad Request",
                                r#"{"ok":false,"error":"incomplete_body"}"#,
                                allowed_origin.as_deref(),
                            )
                            .await;
                            return;
                        }
                        let body = &buf[hend..hend + content_length];
                        if let Ok(req) = serde_json::from_slice::<AiModelsRequest>(body) {
                            ai_models_job = Some((req, allowed_origin.clone()));
                        } else {
                            write_response(
                                &mut stream,
                                400,
                                "Bad Request",
                                r#"{"ok":false,"error":"invalid_json"}"#,
                                allowed_origin.as_deref(),
                            )
                            .await;
                        }
                    }
                    _ => {}
                }
            })
            .await;

            // Execute slow AI tracklist extraction outside the 5s HTTP read deadline (16s total cap)
            if let Some((req, allowed_origin)) = ai_tracklist_job {
                let ai_cfg = ai_cfg_clone
                    .read()
                    .map(|g| g.clone())
                    .unwrap_or_default();
                let resp = match tokio::time::timeout(
                    AI_REQUEST_DEADLINE,
                    fetcher_clone.extract_compilation_tracklist_with_ai(&req, &ai_cfg),
                )
                .await
                {
                    Ok(r) => r,
                    Err(_) => AiTracklistResponse {
                        ok: false,
                        cached: false,
                        is_compilation: false,
                        tracks: Vec::new(),
                        error: Some("AI phản hồi quá thời gian chờ (16s)".to_string()),
                    },
                };
                if let Ok(json) = serde_json::to_string(&resp) {
                    write_response(&mut stream, 200, "OK", &json, allowed_origin.as_deref()).await;
                }
            }

            if let Some((mut req, allowed_origin)) = ai_models_job {
                // Only reuse saved API key when BOTH provider AND endpoint base_url match!
                if req.api_key.trim().is_empty() {
                    if let Ok(saved) = ai_cfg_clone.read() {
                        if should_reuse_saved_ai_key(&saved, &req) {
                            req.api_key = saved.api_key.clone();
                        }
                    }
                }
                let resp = match tokio::time::timeout(
                    Duration::from_secs(10),
                    fetcher_clone.list_ai_models(&req),
                )
                .await
                {
                    Ok(r) => r,
                    Err(_) => AiModelsResponse {
                        ok: false,
                        models: Vec::new(),
                        error: Some("Hết thời gian chờ tải danh sách model (10s)".to_string()),
                    },
                };
                if let Ok(json) = serde_json::to_string(&resp) {
                    write_response(&mut stream, 200, "OK", &json, allowed_origin.as_deref()).await;
                }
            }
        });
    }
}

fn find_subsequence(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_bridge_rejects_foreign_origin_and_non_json() {
        let evil = "POST /update HTTP/1.1\r\nHost: 127.0.0.1:18973\r\nOrigin: https://evil.example\r\nContent-Type: application/json\r\nContent-Length: 2";
        assert_eq!(
            validate_http_headers(evil),
            RequestValidation::Reject {
                status: 403,
                reason: "Forbidden Origin"
            }
        );

        let no_cors_text = "POST /update HTTP/1.1\r\nHost: 127.0.0.1:18973\r\nContent-Type: text/plain\r\nContent-Length: 2";
        assert_eq!(
            validate_http_headers(no_cors_text),
            RequestValidation::Reject {
                status: 415,
                reason: "Unsupported Media Type"
            }
        );

        let oversized = "POST /update HTTP/1.1\r\nHost: 127.0.0.1:18973\r\nContent-Type: application/json\r\nContent-Length: 2000000";
        assert_eq!(
            validate_http_headers(oversized),
            RequestValidation::Reject {
                status: 413,
                reason: "Payload Too Large"
            }
        );
    }

    #[test]
    fn test_bridge_accepts_extension_and_exact_routes() {
        let ext_post = "POST /update HTTP/1.1\r\nHost: 127.0.0.1:18973\r\nOrigin: chrome-extension://abcdefghijklmnop\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: 42";
        assert_eq!(
            validate_http_headers(ext_post),
            RequestValidation::Update { content_length: 42 }
        );

        let no_origin_post = "POST /update HTTP/1.1\r\nHost: 127.0.0.1:18973\r\nContent-Type: application/json\r\nContent-Length: 10";
        assert_eq!(
            validate_http_headers(no_origin_post),
            RequestValidation::Update { content_length: 10 }
        );

        let health_ok = "GET /health HTTP/1.1\r\nHost: 127.0.0.1:18973";
        assert_eq!(validate_http_headers(health_ok), RequestValidation::Health);

        let health_typo = "GET /healthz HTTP/1.1\r\nHost: 127.0.0.1:18973";
        assert_eq!(
            validate_http_headers(health_typo),
            RequestValidation::Reject {
                status: 404,
                reason: "Not Found"
            }
        );

        let state_ok =
            "GET /state HTTP/1.1\r\nHost: 127.0.0.1:18973\r\nOrigin: chrome-extension://abcdef";
        assert_eq!(validate_http_headers(state_ok), RequestValidation::GetState);

        let ctrl_ok = "POST /control HTTP/1.1\r\nHost: 127.0.0.1:18973\r\nOrigin: chrome-extension://abcdef\r\nContent-Type: application/json\r\nContent-Length: 24";
        assert_eq!(
            validate_http_headers(ctrl_ok),
            RequestValidation::Control { content_length: 24 }
        );

        let ctrl_frame_ok = "POST /control HTTP/1.1\r\nHost: 127.0.0.1:18973\r\nContent-Type: application/json\r\nContent-Length: 64000";
        assert_eq!(
            validate_http_headers(ctrl_frame_ok),
            RequestValidation::Control {
                content_length: 64000
            }
        );

        let ctrl_oversized = "POST /control HTTP/1.1\r\nHost: 127.0.0.1:18973\r\nContent-Type: application/json\r\nContent-Length: 300000";
        assert_eq!(
            validate_http_headers(ctrl_oversized),
            RequestValidation::Reject {
                status: 413,
                reason: "Payload Too Large"
            }
        );

        let ext_preflight = "OPTIONS /control HTTP/1.1\r\nHost: 127.0.0.1:18973\r\nOrigin: chrome-extension://abcdef";
        assert_eq!(
            validate_http_headers(ext_preflight),
            RequestValidation::ExtensionPreflight
        );

        let ai_tl_ok = "POST /ai-tracklist HTTP/1.1\r\nHost: 127.0.0.1:18973\r\nOrigin: chrome-extension://abcdef\r\nContent-Type: application/json\r\nContent-Length: 512";
        assert_eq!(
            validate_http_headers(ai_tl_ok),
            RequestValidation::AiTracklist { content_length: 512 }
        );

        let evil_preflight =
            "OPTIONS /control HTTP/1.1\r\nHost: 127.0.0.1:18973\r\nOrigin: https://evil.example";
        assert_eq!(
            validate_http_headers(evil_preflight),
            RequestValidation::Reject {
                status: 403,
                reason: "Forbidden Origin"
            }
        );
    }

    #[test]
    fn test_ai_models_key_not_reused_across_different_base_url() {
        let saved_openai = AiConfig {
            provider: AiProvider::OpenAiCompatible,
            api_key: "sk-openai-only".into(),
            model: "gpt-4o-mini".into(),
            base_url: "https://api.openai.com/v1".into(),
            ..Default::default()
        };
        let req_same = AiModelsRequest {
            provider: AiProvider::OpenAiCompatible,
            api_key: String::new(),
            base_url: "https://api.openai.com/v1/".into(),
        };
        assert!(should_reuse_saved_ai_key(&saved_openai, &req_same));

        let req_groq = AiModelsRequest {
            provider: AiProvider::OpenAiCompatible,
            api_key: String::new(),
            base_url: "https://api.groq.com/openai/v1".into(),
        };
        assert!(
            !should_reuse_saved_ai_key(&saved_openai, &req_groq),
            "Must NEVER send saved OpenAI key to Groq endpoint!"
        );

        let req_gemini = AiModelsRequest {
            provider: AiProvider::Gemini,
            api_key: String::new(),
            base_url: String::new(),
        };
        assert!(!should_reuse_saved_ai_key(&saved_openai, &req_gemini));
    }
}
