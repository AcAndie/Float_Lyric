use crate::lrc::YoutubeCaptionCue;
use serde::Deserialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::mpsc::UnboundedSender;

pub const BRIDGE_PORT: u16 = 18973;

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
    #[serde(default)]
    pub is_playing: bool,
    #[serde(default)]
    pub is_ad: bool,
    /// Full timed YouTube CC captions (parsed from json3) when available
    pub captions: Option<Vec<YoutubeCaptionCue>>,
    #[serde(default)]
    pub captions_lang: Option<String>,
    /// Live CC DOM text fallback when timedtext json3 is unavailable
    pub live_caption_text: Option<String>,
}

/// Ultra-lightweight localhost HTTP/1.1 receiver (`127.0.0.1:18973`) for the Chrome/Edge
/// YouTube CC Companion Extension. Uses ~0 MB extra RAM and zero heavy HTTP server crates.
pub async fn run_http_bridge(tx: UnboundedSender<ExtensionMediaPacket>) {
    let addr = format!("127.0.0.1:{BRIDGE_PORT}");
    let Ok(listener) = TcpListener::bind(&addr).await else {
        return;
    };

    loop {
        let Ok((mut stream, _)) = listener.accept().await else {
            continue;
        };
        let tx_clone = tx.clone();
        tokio::spawn(async move {
            let mut buf = Vec::with_capacity(4096);
            let mut chunk = [0u8; 4096];
            let mut header_end: Option<usize> = None;
            let mut content_length: usize = 0;

            loop {
                match tokio::time::timeout(
                    std::time::Duration::from_secs(2),
                    stream.read(&mut chunk),
                )
                .await
                {
                    Ok(Ok(0)) | Err(_) => break,
                    Ok(Ok(n)) => {
                        buf.extend_from_slice(&chunk[..n]);
                        if header_end.is_none() {
                            if let Some(pos) = find_subsequence(&buf, b"\r\n\r\n") {
                                header_end = Some(pos + 4);
                                let header_str = String::from_utf8_lossy(&buf[..pos]);
                                for line in header_str.lines() {
                                    if let Some((k, v)) = line.split_once(':') {
                                        if k.trim().eq_ignore_ascii_case("content-length") {
                                            content_length = v.trim().parse().unwrap_or(0);
                                        }
                                    }
                                }
                            }
                        }
                        if let Some(hend) = header_end {
                            if buf.len() >= hend + content_length || buf.len() > 4 * 1024 * 1024 {
                                break;
                            }
                        }
                    }
                    Ok(Err(_)) => break,
                }
            }

            let Some(hend) = header_end else {
                return;
            };
            let header_str = String::from_utf8_lossy(&buf[..hend]);
            let first_line = header_str.lines().next().unwrap_or("");

            let cors_headers = "Access-Control-Allow-Origin: *\r\nAccess-Control-Allow-Methods: GET, POST, OPTIONS\r\nAccess-Control-Allow-Headers: Content-Type\r\nAccess-Control-Allow-Private-Network: true\r\nConnection: close\r\n";

            if first_line.starts_with("OPTIONS ") {
                let resp = format!("HTTP/1.1 204 No Content\r\n{cors_headers}\r\n");
                let _ = stream.write_all(resp.as_bytes()).await;
                return;
            }

            if first_line.starts_with("GET /health") {
                let body = r#"{"ok":true,"app":"FloatLyric-Native"}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{cors_headers}\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes()).await;
                return;
            }

            if first_line.starts_with("POST /update") {
                let body = &buf[hend..buf.len().min(hend + content_length)];
                if let Ok(packet) = serde_json::from_slice::<ExtensionMediaPacket>(body) {
                    let _ = tx_clone.send(packet);
                    let resp_body = r#"{"ok":true}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{cors_headers}\r\n{resp_body}",
                        resp_body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                    return;
                }
            }

            let resp = format!("HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n{cors_headers}\r\n");
            let _ = stream.write_all(resp.as_bytes()).await;
        });
    }
}

fn find_subsequence(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}
