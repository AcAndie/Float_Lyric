use crate::config::{DisplayMode, ThemeId};
use crate::logger;
use crate::lrc::YoutubeCaptionCue;
use crate::providers::metadata::MusicAttribution;
use crate::providers::VersionKind;
use crate::updater::UpdateStatus;
use crate::window::WakeSender;
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::{oneshot, Semaphore};

pub const BRIDGE_PORT: u16 = 18973;
const MAX_CONCURRENT_CONNS: usize = 8;
const MAX_BODY_BYTES: usize = 1024 * 1024; // 1 MB max payload for /update
const MAX_CONTROL_BODY_BYTES: usize = 256 * 1024; // 256 KB max payload for /control
const MAX_HEADER_BYTES: usize = 16 * 1024;
const REQUEST_DEADLINE: Duration = Duration::from_secs(5);
const READ_CHUNK_TIMEOUT: Duration = Duration::from_secs(2);
const WRITE_TIMEOUT: Duration = Duration::from_secs(2);
const CONTROL_REPLY_TIMEOUT: Duration = Duration::from_secs(2);

fn default_playback_rate() -> f64 {
    1.0
}

#[derive(Debug, Clone, Default, Deserialize)]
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
    pub video_category: Option<String>,
    /// True when the user explicitly turned on YouTube CC (hooked timedtext/DOM); false for proactive background fetch
    #[serde(default)]
    pub cc_user_enabled: bool,
    /// True when the caption track is YouTube auto-generated speech recognition (`kind === "asr"`)
    #[serde(default)]
    pub cc_is_asr: bool,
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
}

/// Minimal structured snapshot for deliberate tester feedback; no raw lyrics/logs.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedbackContext {
    pub build_label: &'static str,
    pub video_id: String,
    pub tab_id: Option<i64>,
    pub media_position_sec: f64,
    pub media_duration_sec: f64,
    pub lyric_position_sec: f64,
    pub dsp_summary: String,
    pub cc_summary: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppRemoteState {
    pub ok: bool,
    pub app_version: &'static str,
    pub feedback_context: FeedbackContext,
    pub track_title: String,
    pub track_artist: String,
    pub source_badge: String,
    pub status_hint: String,
    pub bubbles_count: usize,
    pub is_playing: bool,
    pub showcase_active: bool,
    pub has_manual_override: bool,
    pub current_offset_ms: i32,
    pub lyric_rate: f64,
    pub version_kind: VersionKind,
    pub is_reference_fallback: bool,
    pub is_hybrid_cc: bool,
    pub anchors_count: usize,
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
    pub prosody_enabled: bool,
    pub show_translation: bool,
    pub show_track_header: bool,
    pub auto_hide_when_paused: bool,
    pub fade_on_hover_locked: bool,
    pub auto_hide_fullscreen: bool,
    pub exclude_from_capture: bool,
    pub low_ram_mode: bool,
    pub autostart: bool,
    pub auto_check_updates: bool,
    pub enable_amll: bool,
    pub enable_lrclib: bool,
    pub enable_qqmusic: bool,
    pub enable_netease: bool,
    pub enable_kugou: bool,
    pub auto_sync_with_cc: bool,
    pub auto_sync_with_audio: bool,
    pub sync_status_badge: String,
    pub candidate_choices: Vec<CandidateChoiceInfo>,
    pub resolved_title: String,
    pub resolved_artist: String,
    pub resolved_source: String,
    pub matched_title: String,
    pub matched_artist: String,
    pub has_query_override: bool,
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
    pub prosody_enabled: Option<bool>,
    pub show_translation: Option<bool>,
    pub show_track_header: Option<bool>,
    pub auto_hide_when_paused: Option<bool>,
    pub fade_on_hover_locked: Option<bool>,
    pub auto_hide_fullscreen: Option<bool>,
    pub exclude_from_capture: Option<bool>,
    pub low_ram_mode: Option<bool>,
    pub autostart: Option<bool>,
    pub auto_check_updates: Option<bool>,
    pub enable_amll: Option<bool>,
    pub enable_lrclib: Option<bool>,
    pub enable_qqmusic: Option<bool>,
    pub enable_netease: Option<bool>,
    pub enable_kugou: Option<bool>,
    pub auto_sync_with_cc: Option<bool>,
    pub auto_sync_with_audio: Option<bool>,
    /// 1-click candidate switcher from multi-provider pool
    pub select_candidate_idx: Option<usize>,
    /// Manual quick-fix song override from popup (persisted per track/video)
    pub override_query_title: Option<String>,
    pub override_query_artist: Option<String>,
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
    ExtensionPreflight,
    Reject { status: u16, reason: &'static str },
}

pub fn is_allowed_host(host: &str) -> bool {
    let h = host.trim().to_ascii_lowercase();
    matches!(
        h.as_str(),
        "127.0.0.1:18973" | "localhost:18973" | "[::1]:18973"
    )
}

pub fn is_allowed_origin(origin: &str) -> bool {
    let o = origin.trim();
    if o.contains('\r') || o.contains('\n') {
        return false;
    }
    let lower = o.to_ascii_lowercase();
    if let Some(id) = lower.strip_prefix("chrome-extension://") {
        // Real Chrome/Edge/Brave extension IDs are exactly 32 lowercase characters in 'a'..='p'
        return id.len() == 32 && id.bytes().all(|b| (b'a'..=b'p').contains(&b));
    }
    if let Some(uuid) = lower.strip_prefix("moz-extension://") {
        // Firefox WebExtension internal UUID: 8-4-4-4-12 hex digits
        let bytes = uuid.as_bytes();
        if bytes.len() != 36 {
            return false;
        }
        return bytes.iter().enumerate().all(|(i, &b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        });
    }
    false
}

/// Lightweight per-session Extension Origin pin (compatible with Load unpacked):
/// pins the first valid companion extension Origin seen on the bridge and rejects any *different*
/// extension's Origin from calling privileged routes (`/diagnostics`, privileged `/control`).
#[derive(Default)]
pub(crate) struct ExtensionOriginPin(Mutex<Option<String>>);

impl ExtensionOriginPin {
    pub(crate) fn check_or_pin(&self, origin: &str) -> bool {
        if !is_allowed_origin(origin) {
            return false;
        }
        let norm = origin.trim().to_ascii_lowercase();
        let Ok(mut guard) = self.0.lock() else {
            return false;
        };
        match guard.as_deref() {
            None => {
                *guard = Some(norm);
                true
            }
            Some(pinned) => pinned == norm,
        }
    }

    pub(crate) fn allows_cors(&self, origin: &str) -> bool {
        if !is_allowed_origin(origin) {
            return false;
        }
        let norm = origin.trim().to_ascii_lowercase();
        let Ok(guard) = self.0.lock() else {
            return false;
        };
        match guard.as_deref() {
            None => true,
            Some(pinned) => pinned == norm,
        }
    }
}

fn is_json_content_type(ct: Option<&str>) -> bool {
    ct.and_then(|v| v.split(';').next())
        .is_some_and(|media| media.trim().eq_ignore_ascii_case("application/json"))
}

/// Every host-sensitive, config-persisting, cache/override-mutating, or external-network
/// `/control` patch must originate from the pinned companion browser extension context.
/// Visibility, candidate selection, showcase and CC resync can flush/persist timing caches.
/// Keep direct transport (`toggle_play`) and read-only requests compatible with local clients.
pub fn requires_extension_origin_for_control(patch: &RemoteControlPatch) -> bool {
    if patch.adjust_offset_ms.is_some()
        || patch.offset_ms.is_some()
        || patch.lyric_rate.is_some()
        || patch.anchor_line_idx.is_some()
        || patch.locked.is_some()
        || patch.visible.is_some()
        || patch.always_on_top.is_some()
        || patch.corner.is_some()
        || patch.display_mode.is_some()
        || patch.theme.is_some()
        || patch.custom_accent_color.is_some()
        || patch.bubble_scale.is_some()
        || patch.float_speed.is_some()
        || patch.backdrop_opacity.is_some()
        || patch.fx_enabled.is_some()
        || patch.prosody_enabled.is_some()
        || patch.show_translation.is_some()
        || patch.show_track_header.is_some()
        || patch.auto_hide_when_paused.is_some()
        || patch.fade_on_hover_locked.is_some()
        || patch.auto_hide_fullscreen.is_some()
        || patch.exclude_from_capture.is_some()
        || patch.low_ram_mode.is_some()
        || patch.autostart.is_some()
        || patch.auto_check_updates.is_some()
        || patch.enable_amll.is_some()
        || patch.enable_lrclib.is_some()
        || patch.enable_qqmusic.is_some()
        || patch.enable_netease.is_some()
        || patch.enable_kugou.is_some()
        || patch.auto_sync_with_cc.is_some()
        || patch.auto_sync_with_audio.is_some()
        || patch.select_candidate_idx.is_some()
        || patch.override_query_title.is_some()
        || patch.override_query_artist.is_some()
    {
        return true;
    }
    matches!(
        patch.action.as_deref(),
        Some(
            "open_data_dir"
                | "open_release"
                | "clear_cache"
                | "check_update"
                | "save_warped_override"
                | "clear_override"
                | "refetch_lyrics"
                | "clear_query_override"
                | "reset_time_map"
                | "tap_sync_first"
                | "resync_with_cc"
                | "toggle_showcase"
        )
    )
}

/// Validates raw HTTP header bytes strictly before body parsing:
/// - Rejects headers exceeding `MAX_HEADER_BYTES` (`431`) or invalid UTF-8 (`400`)
/// - Rejects `Transfer-Encoding` (`501`), whitespace before `:` (`400`), and duplicate framing headers (`400`)
/// - Requires exact loopback `Host` header (`127.0.0.1:18973` / `localhost:18973` / `[::1]:18973`)
/// - Requires strict extension `Origin` (`chrome-extension://<32 a-p>` / `moz-extension://<uuid>`)
///   on `/diagnostics` and privileged `/control` patches
pub fn validate_http_headers_bytes(raw_headers: &[u8]) -> (RequestValidation, Option<String>) {
    if raw_headers.len() > MAX_HEADER_BYTES {
        return (
            RequestValidation::Reject {
                status: 431,
                reason: "Request Header Fields Too Large",
            },
            None,
        );
    }
    let Ok(header_str) = std::str::from_utf8(raw_headers) else {
        return (
            RequestValidation::Reject {
                status: 400,
                reason: "Invalid UTF-8 Header",
            },
            None,
        );
    };
    validate_http_headers_with_origin(header_str)
}

#[cfg(test)]
pub fn validate_http_headers(header_str: &str) -> RequestValidation {
    validate_http_headers_with_origin(header_str).0
}

fn validate_http_headers_with_origin(header_str: &str) -> (RequestValidation, Option<String>) {
    let mut lines = header_str.lines();
    let first_line = lines.next().unwrap_or("").trim();
    let mut parts = first_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let path = parts.next().unwrap_or("");

    let mut host: Option<&str> = None;
    let mut origin: Option<&str> = None;
    let mut content_type: Option<&str> = None;
    let mut content_length: Option<usize> = None;
    let mut has_invalid_cl = false;
    let mut has_duplicate_header = false;
    let mut has_transfer_encoding = false;
    let mut has_malformed_header = false;

    for line in lines {
        if line.is_empty() {
            continue;
        }
        let Some((k, v)) = line.split_once(':') else {
            has_malformed_header = true;
            continue;
        };
        // RFC 9112 §5.1: no whitespace or control bytes allowed in header field-name (including before ':')
        if k.is_empty()
            || k.bytes()
                .any(|b| b <= b' ' || b == 0x7f || !b.is_ascii())
        {
            has_malformed_header = true;
            continue;
        }
        let val = v.trim();
        if k.eq_ignore_ascii_case("host") {
            if host.is_some() {
                has_duplicate_header = true;
            }
            host = Some(val);
        } else if k.eq_ignore_ascii_case("origin") {
            if origin.is_some() {
                has_duplicate_header = true;
            }
            origin = Some(val);
        } else if k.eq_ignore_ascii_case("content-type") {
            if content_type.is_some() {
                has_duplicate_header = true;
            }
            content_type = Some(val);
        } else if k.eq_ignore_ascii_case("content-length") {
            if content_length.is_some() {
                has_duplicate_header = true;
            }
            match val.parse::<usize>() {
                Ok(n) => content_length = Some(n),
                Err(_) => has_invalid_cl = true,
            }
        } else if k.eq_ignore_ascii_case("transfer-encoding") {
            has_transfer_encoding = true;
        }
    }

    if has_malformed_header {
        return (
            RequestValidation::Reject {
                status: 400,
                reason: "Malformed Header",
            },
            None,
        );
    }

    if has_duplicate_header {
        return (
            RequestValidation::Reject {
                status: 400,
                reason: "Duplicate Header",
            },
            None,
        );
    }

    if has_transfer_encoding {
        return (
            RequestValidation::Reject {
                status: 501,
                reason: "Transfer-Encoding Not Supported",
            },
            None,
        );
    }

    if !host.is_some_and(is_allowed_host) {
        return (
            RequestValidation::Reject {
                status: 403,
                reason: "Forbidden Host",
            },
            None,
        );
    }

    let allowed_origin = match origin {
        Some(orig) if is_allowed_origin(orig) => Some(orig.to_string()),
        Some(_) => {
            return (
                RequestValidation::Reject {
                    status: 403,
                    reason: "Forbidden Origin",
                },
                None,
            );
        }
        None => None,
    };

    if has_invalid_cl {
        return (
            RequestValidation::Reject {
                status: 400,
                reason: "Invalid Content-Length",
            },
            allowed_origin,
        );
    }

    let content_length = content_length.unwrap_or(0);
    let is_json = is_json_content_type(content_type);

    let val = match (method, path) {
        ("GET", "/health") => RequestValidation::Health,
        ("GET", "/state") => RequestValidation::GetState,
        ("GET", "/diagnostics") => {
            if allowed_origin.is_none() {
                RequestValidation::Reject {
                    status: 403,
                    reason: "Extension Origin Required",
                }
            } else {
                RequestValidation::Diagnostics
            }
        }
        ("POST", "/update") => {
            if content_length > MAX_BODY_BYTES {
                RequestValidation::Reject {
                    status: 413,
                    reason: "Payload Too Large",
                }
            } else if !is_json {
                RequestValidation::Reject {
                    status: 415,
                    reason: "Unsupported Media Type",
                }
            } else {
                RequestValidation::Update { content_length }
            }
        }
        ("POST", "/control") => {
            if content_length > MAX_CONTROL_BODY_BYTES {
                RequestValidation::Reject {
                    status: 413,
                    reason: "Payload Too Large",
                }
            } else if !is_json {
                RequestValidation::Reject {
                    status: 415,
                    reason: "Unsupported Media Type",
                }
            } else {
                RequestValidation::Control { content_length }
            }
        }
        ("OPTIONS", "/state" | "/control" | "/update" | "/health" | "/diagnostics") => {
            if allowed_origin.is_some() {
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
    };
    (val, allowed_origin)
}

fn parse_json_body<T: serde::de::DeserializeOwned>(
    buf: &[u8],
    hend: usize,
    content_length: usize,
) -> Result<T, &'static str> {
    if buf.len() < hend + content_length {
        return Err("incomplete_body");
    }
    serde_json::from_slice::<T>(&buf[hend..hend + content_length]).map_err(|_| "invalid_json")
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
    let _ = tokio::time::timeout(WRITE_TIMEOUT, stream.write_all(resp.as_bytes())).await;
}

async fn write_preflight_response(stream: &mut tokio::net::TcpStream, origin: &str) {
    let resp = format!(
        "HTTP/1.1 204 No Content\r\nAccess-Control-Allow-Origin: {origin}\r\nAccess-Control-Allow-Methods: GET, POST\r\nAccess-Control-Allow-Headers: Content-Type\r\nAccess-Control-Max-Age: 600\r\nVary: Origin\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    );
    let _ = tokio::time::timeout(WRITE_TIMEOUT, stream.write_all(resp.as_bytes())).await;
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

fn build_update_response_json(
    video_id: Option<&str>,
    need_meta: bool,
    need_captions: bool,
    preferred_cc_lang: Option<&str>,
) -> String {
    let mut resp_obj = serde_json::json!({
        "ok": true,
        "needCaptions": need_captions,
        "needMeta": need_meta,
        "ignored": video_id.is_none(),
    });
    if let Some(video_id) = video_id.filter(|id| !id.is_empty()) {
        resp_obj["videoId"] = serde_json::Value::String(video_id.to_string());
    }
    if let Some(lang) = preferred_cc_lang {
        resp_obj["preferredCcLang"] = serde_json::Value::String(lang.to_string());
    }
    resp_obj.to_string()
}

pub struct BridgeUpdateRequest {
    pub packet: ExtensionMediaPacket,
    // None: ignored by source arbitration; Some: accepted, with needMeta flag.
    pub reply: oneshot::Sender<Option<bool>>,
}

pub struct BridgeDeps {
    pub tx: WakeSender<BridgeUpdateRequest>,
    pub control_tx: WakeSender<BridgeControlRequest>,
    pub diag_tx: WakeSender<oneshot::Sender<DiagnosticsResponse>>,
    pub active_caption_video: Arc<Mutex<String>>,
    pub preferred_cc_lang: Arc<Mutex<(String, String)>>,
    pub on_bind_failed: Option<WakeSender<String>>,
}

/// Hardened localhost HTTP/1.1 receiver (`127.0.0.1:18973`) for the Chrome/Edge
/// YouTube CC and Remote App Settings Companion Extension.
/// Uses ~0 MB extra RAM, zero CORS `*` exposure, extension origin pinning, bounded concurrency, and deadlines.
pub async fn run_http_bridge(mut deps: BridgeDeps) {
    let addr = format!("127.0.0.1:{BRIDGE_PORT}");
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
        if let Some(err_tx) = deps.on_bind_failed.take() {
            let _ = err_tx.send(msg);
        }
        return;
    };

    let sem = Arc::new(Semaphore::new(MAX_CONCURRENT_CONNS));
    let origin_pin = Arc::new(ExtensionOriginPin::default());

    loop {
        let Ok((mut stream, _)) = listener.accept().await else {
            continue;
        };
        let Ok(permit) = sem.clone().try_acquire_owned() else {
            tokio::spawn(async move {
                write_response(
                    &mut stream,
                    503,
                    "Service Unavailable",
                    r#"{"ok":false,"error":"busy"}"#,
                    None,
                )
                .await;
            });
            continue;
        };
        let tx_clone = deps.tx.clone();
        let control_clone = deps.control_tx.clone();
        let diag_clone = deps.diag_tx.clone();
        let cap_vid_clone = deps.active_caption_video.clone();
        let pref_cc_clone = deps.preferred_cc_lang.clone();
        let origin_pin_clone = origin_pin.clone();
        tokio::spawn(async move {
            let _http_permit = permit;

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
                                    let (val, orig_opt) = validate_http_headers_bytes(&buf[..pos]);
                                    allowed_origin = orig_opt;
                                    // Read-only / rejected routes NEVER mutate the session Origin pin.
                                    let cors_origin = allowed_origin
                                        .as_deref()
                                        .filter(|o| origin_pin_clone.allows_cors(o));
                                    match val {
                                        RequestValidation::Health => {
                                            write_response(
                                                &mut stream,
                                                200,
                                                "OK",
                                                r#"{"ok":true,"app":"FloatLyric-Native"}"#,
                                                cors_origin,
                                            )
                                            .await;
                                            return;
                                        }
                                        RequestValidation::GetState => {
                                            handle_control_roundtrip(
                                                &mut stream,
                                                &control_clone,
                                                None,
                                                cors_origin,
                                            )
                                            .await;
                                            return;
                                        }
                                        RequestValidation::Diagnostics => {
                                            let pinned_ok = allowed_origin
                                                .as_deref()
                                                .is_some_and(|o| origin_pin_clone.check_or_pin(o));
                                            if !pinned_ok {
                                                write_response(
                                                    &mut stream,
                                                    403,
                                                    "Forbidden",
                                                    r#"{"ok":false,"error":"extension_origin_mismatch"}"#,
                                                    None,
                                                )
                                                .await;
                                                return;
                                            }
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
                                            if let Some(orig) = cors_origin {
                                                write_preflight_response(&mut stream, orig).await;
                                            } else {
                                                write_response(
                                                    &mut stream,
                                                    403,
                                                    "Forbidden",
                                                    r#"{"ok":false,"error":"extension_origin_mismatch"}"#,
                                                    None,
                                                )
                                                .await;
                                            }
                                            return;
                                        }
                                        RequestValidation::Reject { status, reason } => {
                                            write_response(
                                                &mut stream,
                                                status,
                                                reason,
                                                r#"{"ok":false}"#,
                                                cors_origin,
                                            )
                                            .await;
                                            return;
                                        }
                                        RequestValidation::Update { .. }
                                        | RequestValidation::Control { .. } => {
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
                                let content_length = match *val {
                                    RequestValidation::Update { content_length }
                                    | RequestValidation::Control { content_length } => {
                                        content_length
                                    }
                                    _ => continue,
                                };
                                if buf.len() >= hend + content_length {
                                    break;
                                }
                            }
                        }
                        Ok(Err(_)) => break,
                    }
                }

                let (Some(hend), Some(val)) = (header_end, validation) else {
                    return;
                };

                let cors_origin = allowed_origin
                    .as_deref()
                    .filter(|o| origin_pin_clone.allows_cors(o));

                match val {
                    RequestValidation::Update { content_length } => {
                        match parse_json_body::<ExtensionMediaPacket>(&buf, hend, content_length) {
                            Ok(packet) => {
                                let need_captions = !packet.is_stopped
                                    && !packet.is_ad
                                    && !packet.video_id.is_empty()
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
                                let resp_video_id = packet.video_id.clone();
                                let (reply, rx) = oneshot::channel();
                                if tx_clone.send(BridgeUpdateRequest { packet, reply }).is_err() {
                                    write_response(&mut stream, 503, "Service Unavailable", r#"{"ok":false}"#, cors_origin).await;
                                    return;
                                }
                                let Ok(Ok(accepted)) = tokio::time::timeout(CONTROL_REPLY_TIMEOUT, rx).await else {
                                    write_response(&mut stream, 504, "Gateway Timeout", r#"{"ok":false}"#, cors_origin).await;
                                    return;
                                };
                                let resp_body = build_update_response_json(
                                    accepted.map(|_| resp_video_id.as_str()),
                                    accepted.unwrap_or(false),
                                    accepted.is_some() && need_captions,
                                    pref_lang.as_deref(),
                                );
                                write_response(
                                    &mut stream,
                                    200,
                                    "OK",
                                    &resp_body,
                                    cors_origin,
                                )
                                .await;
                            }
                            Err(_) => {
                                write_response(
                                    &mut stream,
                                    400,
                                    "Bad Request",
                                    r#"{"ok":false}"#,
                                    cors_origin,
                                )
                                .await;
                            }
                        }
                    }
                    RequestValidation::Control { content_length } => {
                        match parse_json_body::<RemoteControlPatch>(&buf, hend, content_length) {
                            Ok(patch) => {
                                if requires_extension_origin_for_control(&patch) {
                                    let pinned_ok = allowed_origin
                                        .as_deref()
                                        .is_some_and(|o| origin_pin_clone.check_or_pin(o));
                                    if !pinned_ok {
                                        write_response(
                                            &mut stream,
                                            403,
                                            "Forbidden",
                                            r#"{"ok":false,"error":"extension_origin_required"}"#,
                                            None,
                                        )
                                        .await;
                                        return;
                                    }
                                }
                                let reply_cors = allowed_origin
                                    .as_deref()
                                    .filter(|o| origin_pin_clone.allows_cors(o));
                                handle_control_roundtrip(
                                    &mut stream,
                                    &control_clone,
                                    Some(patch),
                                    reply_cors,
                                )
                                .await;
                            }
                            Err(_) => {
                                write_response(
                                    &mut stream,
                                    400,
                                    "Bad Request",
                                    r#"{"ok":false}"#,
                                    cors_origin,
                                )
                                .await;
                            }
                        }
                    }
                    _ => {}
                }
            })
            .await;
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
        let valid_ext = "chrome-extension://abcdefghijklmnopabcdefghijklmnop";
        let ext_post = format!("POST /update HTTP/1.1\r\nHost: 127.0.0.1:18973\r\nOrigin: {valid_ext}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: 42");
        assert_eq!(
            validate_http_headers(&ext_post),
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

        let state_ok = format!("GET /state HTTP/1.1\r\nHost: 127.0.0.1:18973\r\nOrigin: {valid_ext}");
        assert_eq!(validate_http_headers(&state_ok), RequestValidation::GetState);

        let ctrl_ok = format!("POST /control HTTP/1.1\r\nHost: 127.0.0.1:18973\r\nOrigin: {valid_ext}\r\nContent-Type: application/json\r\nContent-Length: 24");
        assert_eq!(
            validate_http_headers(&ctrl_ok),
            RequestValidation::Control { content_length: 24 }
        );

        let ctrl_large_ok = "POST /control HTTP/1.1\r\nHost: 127.0.0.1:18973\r\nContent-Type: application/json\r\nContent-Length: 64000";
        assert_eq!(
            validate_http_headers(ctrl_large_ok),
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

        let ext_preflight = format!("OPTIONS /control HTTP/1.1\r\nHost: 127.0.0.1:18973\r\nOrigin: {valid_ext}");
        assert_eq!(
            validate_http_headers(&ext_preflight),
            RequestValidation::ExtensionPreflight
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
    fn test_bridge_blocks_dns_rebinding_duplicate_headers_and_unauthed_control() {
        let rebind_get = "GET /state HTTP/1.1\r\nHost: evil.example:18973";
        assert_eq!(
            validate_http_headers(rebind_get),
            RequestValidation::Reject {
                status: 403,
                reason: "Forbidden Host"
            }
        );

        let missing_host = "GET /health HTTP/1.1";
        assert_eq!(
            validate_http_headers(missing_host),
            RequestValidation::Reject {
                status: 403,
                reason: "Forbidden Host"
            }
        );

        let dup_origin = "POST /control HTTP/1.1\r\nHost: 127.0.0.1:18973\r\nOrigin: chrome-extension://good\r\nOrigin: https://evil.example\r\nContent-Type: application/json\r\nContent-Length: 2";
        assert_eq!(
            validate_http_headers(dup_origin),
            RequestValidation::Reject {
                status: 400,
                reason: "Duplicate Header"
            }
        );

        let sneaky_ct = "POST /update HTTP/1.1\r\nHost: 127.0.0.1:18973\r\nContent-Type: text/plain; x=application/json\r\nContent-Length: 2";
        assert_eq!(
            validate_http_headers(sneaky_ct),
            RequestValidation::Reject {
                status: 415,
                reason: "Unsupported Media Type"
            }
        );

        assert!(requires_extension_origin_for_control(&RemoteControlPatch {
            autostart: Some(true),
            ..Default::default()
        }));
        assert!(requires_extension_origin_for_control(&RemoteControlPatch {
            action: Some("check_update".into()),
            ..Default::default()
        }));
        assert!(requires_extension_origin_for_control(&RemoteControlPatch {
            offset_ms: Some(500),
            ..Default::default()
        }));
        assert!(requires_extension_origin_for_control(&RemoteControlPatch {
            visible: Some(false),
            ..Default::default()
        }));
        assert!(!requires_extension_origin_for_control(&RemoteControlPatch {
            action: Some("toggle_play".into()),
            ..Default::default()
        }));
        assert!(requires_extension_origin_for_control(&RemoteControlPatch {
            auto_check_updates: Some(false),
            ..Default::default()
        }));
    }

    #[test]
    fn test_update_response_json_escapes_preferred_cc_lang() {
        let raw = build_update_response_json(Some("vid12345678"), true, true, Some("zh\"\\-Hans\n<script>"));
        let val: serde_json::Value =
            serde_json::from_str(&raw).expect("response MUST always be valid JSON");
        assert_eq!(val["ok"], serde_json::Value::Bool(true));
        assert_eq!(val["videoId"], "vid12345678");
        assert_eq!(val["ignored"], false);
        assert_eq!(val["needMeta"], true);
        assert_eq!(val["needCaptions"], serde_json::Value::Bool(true));
        assert!(val.get("allowVideoFrame").is_none());
        assert_eq!(val["preferredCcLang"], "zh\"\\-Hans\n<script>");

        let no_lang = build_update_response_json(None, false, false, None);
        let val2: serde_json::Value = serde_json::from_str(&no_lang).unwrap();
        assert!(val2.get("videoId").is_none());
        assert_eq!(val2["ignored"], true);
        assert_eq!(val2["needCaptions"], serde_json::Value::Bool(false));
        assert!(val2.get("preferredCcLang").is_none());
    }

    #[test]
    fn test_bridge_rejects_chunked_invalid_utf8_oversized_headers_and_unauthed_diagnostics() {
        let valid_chrome = "chrome-extension://abcdefghijklmnopabcdefghijklmnop";
        let valid_ff = "moz-extension://12345678-1234-4123-8123-123456789abc";
        assert!(is_allowed_origin(valid_chrome));
        assert!(is_allowed_origin(valid_ff));
        // Strict origin syntax: reject short IDs, non a-p letters, paths, or trailing chars
        assert!(!is_allowed_origin("chrome-extension://abcdef"));
        assert!(!is_allowed_origin(
            "chrome-extension://abcdefghijklmnopabcdefghijklmnoz"
        ));
        assert!(!is_allowed_origin(
            "chrome-extension://abcdefghijklmnopabcdefghijklmnop/evil"
        ));
        assert!(!is_allowed_origin("moz-extension://not-a-uuid"));

        // Reject Transfer-Encoding (request smuggling guard)
        let chunked = format!(
            "POST /update HTTP/1.1\r\nHost: 127.0.0.1:18973\r\nOrigin: {valid_chrome}\r\nTransfer-Encoding: chunked\r\nContent-Type: application/json"
        );
        assert!(matches!(
            validate_http_headers(&chunked),
            RequestValidation::Reject {
                status: 400 | 501,
                ..
            }
        ));

        // Reject space before colon in header name (RFC 9112 §5.1)
        let obs_space = format!(
            "GET /state HTTP/1.1\r\nHost : 127.0.0.1:18973\r\nOrigin: {valid_chrome}"
        );
        assert_eq!(
            validate_http_headers(&obs_space),
            RequestValidation::Reject {
                status: 400,
                reason: "Malformed Header"
            }
        );

        // Require extension Origin for /diagnostics
        let unauthed_diag = "GET /diagnostics HTTP/1.1\r\nHost: 127.0.0.1:18973";
        assert_eq!(
            validate_http_headers(unauthed_diag),
            RequestValidation::Reject {
                status: 403,
                reason: "Extension Origin Required"
            }
        );
        let authed_diag = format!(
            "GET /diagnostics HTTP/1.1\r\nHost: 127.0.0.1:18973\r\nOrigin: {valid_chrome}"
        );
        assert_eq!(
            validate_http_headers(&authed_diag),
            RequestValidation::Diagnostics
        );

        // Require extension Origin for file-mutating /control actions
        for action in [
            "save_warped_override",
            "clear_override",
            "refetch_lyrics",
            "clear_query_override",
        ] {
            assert!(
                requires_extension_origin_for_control(&RemoteControlPatch {
                    action: Some(action.into()),
                    ..Default::default()
                }),
                "action {action} must require extension Origin"
            );
        }
        assert!(requires_extension_origin_for_control(&RemoteControlPatch {
            override_query_title: Some("New Song".into()),
            ..Default::default()
        }));

        // Reject invalid UTF-8 header bytes and oversized headers (> MAX_HEADER_BYTES)
        let bad_utf8 = b"GET /health HTTP/1.1\r\nHost: 127.0.0.1:18973\r\nX-Bad: \xff\xfe";
        assert_eq!(
            validate_http_headers_bytes(bad_utf8).0,
            RequestValidation::Reject {
                status: 400,
                reason: "Invalid UTF-8 Header"
            }
        );
        let huge_hdr = vec![b'a'; MAX_HEADER_BYTES + 10];
        assert_eq!(
            validate_http_headers_bytes(&huge_hdr).0,
            RequestValidation::Reject {
                status: 431,
                reason: "Request Header Fields Too Large"
            }
        );

        // ExtensionOriginPin accepts first extension and blocks rival extension origin
        let pin = ExtensionOriginPin::default();
        assert!(pin.check_or_pin(valid_chrome));
        assert!(pin.check_or_pin(&valid_chrome.to_ascii_uppercase()));
        let rival_chrome = "chrome-extension://ponmlkjihgfedcbaponmlkjihgfedcba";
        assert!(!pin.check_or_pin(rival_chrome));
    }

    #[test]
    fn test_remote_control_patch_deserializes_auto_sync_with_audio() {
        let off: RemoteControlPatch =
            serde_json::from_str(r#"{"autoSyncWithAudio":false}"#).unwrap();
        assert_eq!(off.auto_sync_with_audio, Some(false));
        let empty: RemoteControlPatch = serde_json::from_str("{}").unwrap();
        assert_eq!(empty.auto_sync_with_audio, None);
    }

    #[test]
    fn test_removed_ai_routes_return_404_and_update_ignores_legacy_ai_fields() {
        let req_tracklist = "POST /ai-tracklist HTTP/1.1\r\nHost: 127.0.0.1:18973\r\nOrigin: chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\r\nContent-Type: application/json\r\nContent-Length: 2";
        assert!(matches!(
            validate_http_headers(req_tracklist),
            RequestValidation::Reject { status: 404, .. }
        ));
        let req_models = "POST /ai-models HTTP/1.1\r\nHost: 127.0.0.1:18973\r\nOrigin: chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\r\nContent-Type: application/json\r\nContent-Length: 2";
        assert!(matches!(
            validate_http_headers(req_models),
            RequestValidation::Reject { status: 404, .. }
        ));
        let legacy_pkt = r#"{"videoId":"dQw4w9WgXcQ","title":"Song","thumbnailUrl":"https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg","videoFrameJpeg":"data:image/jpeg;base64,AAAA","chapters":[],"localTracklist":[]}"#;
        let parsed: ExtensionMediaPacket =
            serde_json::from_str(legacy_pkt).expect("legacy /update payload must parse");
        assert_eq!(parsed.video_id, "dQw4w9WgXcQ");
    }
}
