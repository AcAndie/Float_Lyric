use crate::lrc::YoutubeCaptionCue;
use crate::logger;
use crate::window::WakeSender;
use serde::Deserialize;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::Semaphore;

pub const BRIDGE_PORT: u16 = 18973;
const MAX_CONCURRENT_CONNS: usize = 8;
const MAX_BODY_BYTES: usize = 1024 * 1024; // 1 MB max payload
const MAX_HEADER_BYTES: usize = 16 * 1024;
const REQUEST_DEADLINE: Duration = Duration::from_secs(5);
const READ_CHUNK_TIMEOUT: Duration = Duration::from_secs(2);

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
}

#[derive(Debug, PartialEq, Eq)]
pub enum RequestValidation {
    Health,
    Update { content_length: usize },
    Reject { status: u16, reason: &'static str },
}

pub fn is_allowed_origin(origin: &str) -> bool {
    let o = origin.trim().to_ascii_lowercase();
    o.starts_with("chrome-extension://") || o.starts_with("moz-extension://")
}

/// Validates HTTP request line + headers strictly:
/// - Rejects browser origins other than extension contexts (`chrome-extension://`, `moz-extension://`)
/// - Exact path matching (`/health`, `/update`)
/// - Requires `Content-Type: application/json` on `POST /update`
/// - Rejects payloads larger than `MAX_BODY_BYTES`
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

    if content_length > MAX_BODY_BYTES {
        return RequestValidation::Reject {
            status: 413,
            reason: "Payload Too Large",
        };
    }

    match (method, path) {
        ("GET", "/health") => RequestValidation::Health,
        ("POST", "/update") => {
            let is_json = content_type
                .map(|ct| ct.to_ascii_lowercase().contains("application/json"))
                .unwrap_or(false);
            if !is_json {
                return RequestValidation::Reject {
                    status: 415,
                    reason: "Unsupported Media Type",
                };
            }
            RequestValidation::Update { content_length }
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

async fn write_response(stream: &mut tokio::net::TcpStream, status: u16, reason: &str, body: &str) {
    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(resp.as_bytes()).await;
}

/// Hardened localhost HTTP/1.1 receiver (`127.0.0.1:18973`) for the Chrome/Edge
/// YouTube CC & Web Music Companion Extension.
/// Uses ~0 MB extra RAM, zero CORS `*` exposure, bounded concurrency, and overall read deadlines.
pub async fn run_http_bridge(
    tx: WakeSender<ExtensionMediaPacket>,
    on_bind_failed: Option<WakeSender<String>>,
) {
    let addr = format!("127.0.0.1:{BRIDGE_PORT}");
    let listener = match TcpListener::bind(&addr).await {
        Ok(l) => {
            logger::log_info(&format!("HTTP bridge listening on {addr}"));
            l
        }
        Err(e) => {
            let msg = format!("Không thể mở cổng Bridge {addr}: {e}");
            logger::log_warn(&msg);
            if let Some(err_tx) = on_bind_failed {
                let _ = err_tx.send(msg);
            }
            return;
        }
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
            )
            .await;
            continue;
        };
        let tx_clone = tx.clone();
        tokio::spawn(async move {
            let _permit = permit;
            let _ = tokio::time::timeout(REQUEST_DEADLINE, async {
                let mut buf = Vec::with_capacity(4096);
                let mut chunk = [0u8; 4096];
                let mut header_end: Option<usize> = None;
                let mut validation: Option<RequestValidation> = None;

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
                                    let val = validate_http_headers(&header_str);
                                    match val {
                                        RequestValidation::Health => {
                                            write_response(
                                                &mut stream,
                                                200,
                                                "OK",
                                                r#"{"ok":true,"app":"FloatLyric-Native"}"#,
                                            )
                                            .await;
                                            return;
                                        }
                                        RequestValidation::Reject { status, reason } => {
                                            write_response(
                                                &mut stream,
                                                status,
                                                reason,
                                                r#"{"ok":false}"#,
                                            )
                                            .await;
                                            return;
                                        }
                                        RequestValidation::Update { .. } => {
                                            validation = Some(val);
                                        }
                                    }
                                } else if buf.len() > MAX_HEADER_BYTES {
                                    write_response(
                                        &mut stream,
                                        431,
                                        "Request Header Fields Too Large",
                                        r#"{"ok":false}"#,
                                    )
                                    .await;
                                    return;
                                }
                            }

                            if let (Some(hend), Some(RequestValidation::Update { content_length })) =
                                (header_end, &validation)
                            {
                                if buf.len() >= hend + *content_length {
                                    break;
                                }
                                if buf.len() > hend + MAX_BODY_BYTES {
                                    write_response(
                                        &mut stream,
                                        413,
                                        "Payload Too Large",
                                        r#"{"ok":false}"#,
                                    )
                                    .await;
                                    return;
                                }
                            }
                        }
                        Ok(Err(_)) => break,
                    }
                }

                let (Some(hend), Some(RequestValidation::Update { content_length })) =
                    (header_end, validation)
                else {
                    return;
                };

                if buf.len() < hend + content_length {
                    write_response(&mut stream, 400, "Bad Request", r#"{"ok":false}"#).await;
                    return;
                }

                let body = &buf[hend..hend + content_length];
                if let Ok(packet) = serde_json::from_slice::<ExtensionMediaPacket>(body) {
                    let _ = tx_clone.send(packet);
                    write_response(&mut stream, 200, "OK", r#"{"ok":true}"#).await;
                } else {
                    write_response(&mut stream, 400, "Bad Request", r#"{"ok":false}"#).await;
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
    }
}
