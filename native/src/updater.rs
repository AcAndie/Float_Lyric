//! Zero-dependency pure-Rust GitHub Releases Self-Updater (`AcAndie/Float_Lyric`):
//! - Checks `releases/latest` asynchronously (~0 MB RAM idle)
//! - Downloads `FloatLyric-*.zip` (or standalone `.exe`) with strict HTTPS host allowlist
//! - Verifies ZIP CRC-32 & blocks Zip-Slip path traversal using `miniz_oxide` (already in Cargo.toml)
//! - Atomically updates `youtube-extension/` alongside `float-lyric.exe`, renames running `.exe` -> `.old`,
//!   installs new `.exe` with rollback on failure, and relaunches cleanly with `--relaunch`!

use crate::logger;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::time::Duration;

pub const GITHUB_REPO: &str = "AcAndie/Float_Lyric";
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

const MAX_DOWNLOAD_BYTES: usize = 25 * 1024 * 1024; // 25 MB safety cap
const MAX_ZIP_ENTRY_BYTES: usize = 16 * 1024 * 1024; // 16 MB per extracted file
const MAX_ZIP_TOTAL_BYTES: usize = 32 * 1024 * 1024; // 32 MB cumulative ZIP-bomb cap
const MAX_ZIP_ENTRIES: usize = 128; // Entry count cap against ZIP bombs
const MIN_EXE_BYTES: usize = 100 * 1024; // Real Rust release .exe is ~1.6-2.5 MB

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseInfo {
    pub version: String,
    pub tag_name: String,
    pub html_url: String,
    pub notes: String,
    pub asset_name: String,
    pub download_url: String,
    pub is_zip: bool,
    #[serde(default)]
    pub sha256_url: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum UpdateStage {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available,
    Downloading,
    ReadyToRestart,
    Error,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateStatus {
    pub stage: UpdateStage,
    pub current_version: String,
    pub latest_version: Option<String>,
    pub release_url: Option<String>,
    pub release_notes: String,
    pub message: String,
    pub extension_updated: bool,
    pub can_self_update: bool,
}

impl UpdateStatus {
    pub fn initial() -> Self {
        Self {
            stage: UpdateStage::Idle,
            current_version: CURRENT_VERSION.to_string(),
            latest_version: None,
            release_url: None,
            release_notes: String::new(),
            message: String::new(),
            extension_updated: std::env::args().any(|a| a == "--extension-updated"),
            // Checked lazily when an update is actually detected or installed (zero disk writes at startup)
            can_self_update: true,
        }
    }
}

pub enum UpdateEvent {
    CheckDone(Result<Option<ReleaseInfo>, String>),
    InstallDone(Result<InstallOutcome, String>),
}

#[derive(Debug, Clone)]
pub struct InstallOutcome {
    pub new_version: String,
    pub extension_updated: bool,
    pub relaunched: bool,
}

#[derive(Deserialize)]
struct GhReleaseResp {
    #[serde(default)]
    tag_name: String,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Deserialize)]
struct GhAsset {
    #[serde(default)]
    name: String,
    #[serde(default)]
    browser_download_url: String,
}

/// Parses `"v0.4.1"` / `"0.4.1"` / `"0.4.1-beta.1"` into `(major, minor, patch)`.
pub fn parse_semver(raw: &str) -> Option<(u32, u32, u32)> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    let core = trimmed.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major: u32 = parts.next()?.parse().ok()?;
    let minor: u32 = parts.next().unwrap_or("0").parse().ok()?;
    let patch: u32 = parts.next().unwrap_or("0").parse().ok()?;
    Some((major, minor, patch))
}

pub fn is_newer_version(latest: &str, current: &str) -> bool {
    match (parse_semver(latest), parse_semver(current)) {
        (Some(l), Some(c)) => l > c,
        _ => false,
    }
}

const MAX_API_JSON_BYTES: usize = 512 * 1024;
const MAX_SHA256SUMS_BYTES: usize = 256 * 1024;

fn validate_github_url_common(url: &str) -> Option<(reqwest::Url, String, String)> {
    let trimmed = url.trim();
    if trimmed.is_empty()
        || trimmed.contains('\\')
        || trimmed
            .bytes()
            .any(|b| b.is_ascii_control() || b == b' ')
    {
        return None;
    }
    let parsed = reqwest::Url::parse(trimmed).ok()?;
    if parsed.scheme() != "https" {
        return None;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }
    if parsed.port().is_some_and(|p| p != 443) {
        return None;
    }
    let host = parsed.host_str()?.to_ascii_lowercase();
    let path_lower = parsed.path().to_ascii_lowercase();
    // Inspect PATH only (never query params like signed CDN response-content-disposition!)
    if path_lower.contains("..")
        || path_lower.contains("%2e")
        || path_lower.contains("%2f")
        || path_lower.contains("%5c")
    {
        return None;
    }
    if let Some(segs) = parsed.path_segments() {
        if segs.into_iter().any(|s| s == ".." || s == ".") {
            return None;
        }
    }
    Some((parsed, host, path_lower))
}

/// Strict allowlist for initial GitHub release asset URLs (must belong directly to this repo's releases).
pub fn is_allowed_release_asset_url(url: &str) -> bool {
    let Some((_, host, path_lower)) = validate_github_url_common(url) else {
        return false;
    };
    host == "github.com" && path_lower.starts_with("/acandie/float_lyric/releases/download/")
}

/// Allowlist for GitHub release downloads AND signed CDN redirects (`objects.githubusercontent.com`, etc.).
pub fn is_allowed_download_url(url: &str) -> bool {
    let Some((_, host, path_lower)) = validate_github_url_common(url) else {
        return false;
    };
    (host == "github.com" && path_lower.starts_with("/acandie/float_lyric/"))
        || host == "objects.githubusercontent.com"
        || host == "release-assets.githubusercontent.com"
}

/// Parses GitHub `releases/latest` JSON and selects the best Windows release asset
/// (prefers `.zip` bundle containing `.exe` + `youtube-extension/`, falls back to `.exe`).
pub fn parse_github_release_json(json_str: &str, current_version: &str) -> Option<ReleaseInfo> {
    let parsed: GhReleaseResp = serde_json::from_str(json_str).ok()?;
    if parsed.draft || parsed.prerelease {
        return None;
    }
    let clean_ver = parsed.tag_name.trim().trim_start_matches(['v', 'V']).to_string();
    if !is_newer_version(&clean_ver, current_version) {
        return None;
    }

    // Prefer Windows `.zip` package (`FloatLyric-*-win64.zip`), then any `.zip`, fallback to `.exe`
    let zip_asset = parsed
        .assets
        .iter()
        .find(|a| {
            let low = a.name.to_ascii_lowercase();
            low.ends_with(".zip")
                && (low.contains("win64") || low.contains("floatlyric"))
                && is_allowed_release_asset_url(&a.browser_download_url)
        })
        .or_else(|| {
            parsed.assets.iter().find(|a| {
                let low = a.name.to_ascii_lowercase();
                low.ends_with(".zip") && is_allowed_release_asset_url(&a.browser_download_url)
            })
        });
    let exe_asset = parsed.assets.iter().find(|a| {
        let low = a.name.to_ascii_lowercase();
        low.ends_with(".exe") && is_allowed_release_asset_url(&a.browser_download_url)
    });

    let (chosen, is_zip) = match (zip_asset, exe_asset) {
        (Some(z), _) => (z, true),
        (None, Some(e)) => (e, false),
        (None, None) => return None,
    };

    let sha256_url = parsed
        .assets
        .iter()
        .find(|a| {
            let low = a.name.to_ascii_lowercase();
            (low == "sha256sums.txt" || low == "checksums.txt")
                && is_allowed_release_asset_url(&a.browser_download_url)
        })
        .map(|a| a.browser_download_url.clone());

    let notes_summary: String = parsed
        .body
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .take(5)
        .collect::<Vec<_>>()
        .join("\n")
        .chars()
        .take(420)
        .collect();

    Some(ReleaseInfo {
        version: clean_ver,
        tag_name: parsed.tag_name,
        html_url: parsed.html_url,
        notes: notes_summary,
        asset_name: chosen.name.clone(),
        download_url: chosen.browser_download_url.clone(),
        is_zip,
        sha256_url,
    })
}

/// Removes leftover `float-lyric.exe.old` and `youtube-extension.old` from a previous successful self-update.
pub fn cleanup_old_exe_on_startup() {
    if let Ok(exe) = std::env::current_exe() {
        let old = old_exe_path(&exe);
        if old.is_file() {
            // Retry briefly in case the previous process is still exiting
            for _ in 0..5 {
                if fs::remove_file(&old).is_ok() {
                    logger::log_info("Cleaned up previous float-lyric.exe.old");
                    break;
                }
                std::thread::sleep(Duration::from_millis(120));
            }
        }
        if let Some(dir) = exe.parent() {
            for leftover in [
                "youtube-extension.old",
                "youtube-extension.new",
                "youtube-extension.filebak",
            ] {
                let p = dir.join(leftover);
                if p.is_dir() {
                    let _ = fs::remove_dir_all(&p);
                }
            }
        }
        let failed = failed_exe_path(&exe);
        if failed.is_file() {
            let _ = fs::remove_file(&failed);
        }
    }
}

fn old_exe_path(exe: &Path) -> PathBuf {
    let mut os = exe.as_os_str().to_os_string();
    os.push(".old");
    PathBuf::from(os)
}

fn new_exe_path(exe: &Path) -> PathBuf {
    let mut os = exe.as_os_str().to_os_string();
    os.push(".new");
    PathBuf::from(os)
}

fn failed_exe_path(exe: &Path) -> PathBuf {
    let mut os = exe.as_os_str().to_os_string();
    os.push(".failed");
    PathBuf::from(os)
}

pub fn is_current_exe_dir_writable() -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let Some(dir) = exe.parent() else {
        return false;
    };
    let probe = dir.join(".fl_write_probe.tmp");
    if fs::write(&probe, b"ok").is_ok() {
        let _ = fs::remove_file(&probe);
        true
    } else {
        false
    }
}

fn build_api_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent(format!("FloatLyric/{CURRENT_VERSION} (https://github.com/{GITHUB_REPO})"))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= 3 {
                return attempt.error("Quá nhiều chuyển hướng API");
            }
            let url = attempt.url().as_str().to_ascii_lowercase();
            if url.starts_with("https://api.github.com/repos/acandie/float_lyric/") {
                attempt.follow()
            } else {
                attempt.error("Chuyển hướng GitHub API không hợp lệ")
            }
        }))
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|e| format!("Không tạo được HTTP client: {e}"))
}

fn build_download_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent(format!("FloatLyric/{CURRENT_VERSION} (https://github.com/{GITHUB_REPO})"))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= 5 {
                return attempt.error("Quá nhiều chuyển hướng khi tải cập nhật");
            }
            if is_allowed_download_url(attempt.url().as_str()) {
                attempt.follow()
            } else {
                attempt.error("Chặn chuyển hướng tải cập nhật tới tên miền lạ")
            }
        }))
        .timeout(Duration::from_secs(60))
        .build()
        .map_err(|e| format!("Không tạo được HTTP download client: {e}"))
}

/// Checks GitHub Releases for a version newer than `CURRENT_VERSION`.
pub async fn check_latest_release() -> Result<Option<ReleaseInfo>, String> {
    let client = build_api_client()?;
    let url = format!("https://api.github.com/repos/{GITHUB_REPO}/releases/latest");
    let res = client
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .map_err(|e| format!("Không kết nối được GitHub Releases: {e}"))?;

    if res.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if !res.status().is_success() {
        return Err(format!("GitHub trả lỗi HTTP {}", res.status().as_u16()));
    }
    let body = crate::providers::resolver::read_response_text_bounded(res, MAX_API_JSON_BYTES)
        .await
        .map_err(|e| format!("Lỗi đọc phản hồi GitHub: {e}"))?;
    Ok(parse_github_release_json(&body, CURRENT_VERSION))
}

// ================================================================
// Pure-Rust SHA-256 (FIPS 180-4, zero external dependencies)
// ================================================================

pub fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];

    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity(data.len() + 72);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    let mut w = [0u32; 64];
    for chunk in padded.as_chunks::<64>().0 {
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut out = String::with_capacity(64);
    for word in h {
        out.push_str(&format!("{word:08x}"));
    }
    out
}

/// Parses a `SHA256SUMS.txt` file and returns the expected lowercase 64-char hex digest for `asset_name`.
pub fn parse_sha256sums_for_asset(sums_text: &str, asset_name: &str) -> Option<String> {
    let target = asset_name.trim().to_ascii_lowercase();
    for line in sums_text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let hash = parts.next()?.trim().to_ascii_lowercase();
        let raw_file = parts.next()?.trim().trim_start_matches('*');
        let file_base = raw_file
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(raw_file)
            .to_ascii_lowercase();
        if hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()) && file_base == target {
            return Some(hash);
        }
    }
    None
}

/// Verifies downloaded asset bytes against a `SHA256SUMS.txt` manifest.
pub fn verify_payload_sha256(
    payload: &[u8],
    sums_text: &str,
    asset_name: &str,
) -> Result<String, String> {
    let expected_sha = parse_sha256sums_for_asset(sums_text, asset_name)
        .ok_or_else(|| format!("SHA256SUMS.txt không chứa mã băm cho {asset_name}"))?;
    let actual_sha = sha256_hex(payload);
    if actual_sha != expected_sha {
        return Err(
            "Sai mã kiểm tra SHA-256 — gói cập nhật bị hỏng hoặc đã bị chỉnh sửa!".to_string(),
        );
    }
    Ok(actual_sha)
}

// ================================================================
// Minimal Pure-Rust ZIP Extractor (Stored + Deflate via miniz_oxide + CRC-32)
// ================================================================

fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn read_u16_le(buf: &[u8], off: usize) -> Option<u16> {
    let slice: [u8; 2] = buf.get(off..off + 2)?.try_into().ok()?;
    Some(u16::from_le_bytes(slice))
}

fn read_u32_le(buf: &[u8], off: usize) -> Option<u32> {
    let slice: [u8; 4] = buf.get(off..off + 4)?.try_into().ok()?;
    Some(u32::from_le_bytes(slice))
}

#[derive(Debug, Clone)]
pub struct ExtractedZipEntry {
    pub path: String,
    pub bytes: Vec<u8>,
}

/// Validates and normalizes a ZIP entry path, blocking Zip-Slip (`..`, root paths, drive letters).
fn sanitize_zip_entry_path(raw: &str) -> Option<String> {
    if raw.is_empty() || raw.contains('\0') || raw.contains(':') {
        return None;
    }
    let normalized = raw.replace('\\', "/");
    let trimmed = normalized.trim_start_matches("./");
    if trimmed.starts_with('/') || trimmed.ends_with('/') {
        return None;
    }
    let mut clean_parts: Vec<&str> = Vec::new();
    for comp in Path::new(trimmed).components() {
        match comp {
            Component::Normal(seg) => {
                let s = seg.to_str()?;
                if s.is_empty() || s == "." || s == ".." {
                    return None;
                }
                clean_parts.push(s);
            }
            _ => return None,
        }
    }
    if clean_parts.is_empty() {
        return None;
    }
    Some(clean_parts.join("/"))
}

/// Extracts all files from a standard ZIP archive (Method 0 Stored & Method 8 Deflate)
/// with strict CRC-32 validation, Zip-Slip rejection, and entry size bounds.
pub fn extract_zip_entries(zip_bytes: &[u8]) -> Result<Vec<ExtractedZipEntry>, String> {
    if zip_bytes.len() < 22 {
        return Err("Tệp .zip quá nhỏ hoặc bị hỏng".to_string());
    }
    // Locate End of Central Directory (EOCD) signature `PK\x05\x06` scanning backwards from end
    let min_eocd = zip_bytes.len().saturating_sub(65_557);
    let mut eocd_pos: Option<usize> = None;
    for pos in (min_eocd..=zip_bytes.len() - 22).rev() {
        if read_u32_le(zip_bytes, pos) == Some(0x0605_4b50) {
            let comment_len = read_u16_le(zip_bytes, pos + 20).unwrap_or(0) as usize;
            if pos + 22 + comment_len == zip_bytes.len() {
                eocd_pos = Some(pos);
                break;
            }
        }
    }
    let eocd = eocd_pos.ok_or_else(|| "Không tìm thấy header EOCD trong tệp .zip".to_string())?;
    let total_entries = read_u16_le(zip_bytes, eocd + 10).ok_or("EOCD corrupt")? as usize;
    let cd_size = read_u32_le(zip_bytes, eocd + 12).ok_or("EOCD corrupt")? as usize;
    let cd_offset = read_u32_le(zip_bytes, eocd + 16).ok_or("EOCD corrupt")? as usize;

    if total_entries > MAX_ZIP_ENTRIES {
        return Err(format!(
            "Tệp .zip chứa quá nhiều mục ({total_entries} > {MAX_ZIP_ENTRIES})"
        ));
    }

    if cd_offset.checked_add(cd_size).is_none_or(|end| end > zip_bytes.len()) {
        return Err("Central Directory trong tệp .zip không hợp lệ".to_string());
    }

    let mut entries = Vec::with_capacity(total_entries);
    let mut seen_paths_lower: std::collections::HashSet<String> =
        std::collections::HashSet::with_capacity(total_entries);
    let mut total_uncomp_bytes: usize = 0;
    let mut cursor = cd_offset;
    let cd_end = cd_offset + cd_size;

    for _ in 0..total_entries {
        if cursor.checked_add(46).is_none_or(|e| e > cd_end)
            || read_u32_le(zip_bytes, cursor) != Some(0x0201_4b50)
        {
            return Err("Lỗi đọc mục Central Directory trong .zip".to_string());
        }
        let method = read_u16_le(zip_bytes, cursor + 10).ok_or("CD corrupt")?;
        let expected_crc = read_u32_le(zip_bytes, cursor + 16).ok_or("CD corrupt")?;
        let comp_size = read_u32_le(zip_bytes, cursor + 20).ok_or("CD corrupt")? as usize;
        let uncomp_size = read_u32_le(zip_bytes, cursor + 24).ok_or("CD corrupt")? as usize;
        let name_len = read_u16_le(zip_bytes, cursor + 28).ok_or("CD corrupt")? as usize;
        let extra_len = read_u16_le(zip_bytes, cursor + 30).ok_or("CD corrupt")? as usize;
        let comment_len = read_u16_le(zip_bytes, cursor + 32).ok_or("CD corrupt")? as usize;
        let local_off = read_u32_le(zip_bytes, cursor + 42).ok_or("CD corrupt")? as usize;

        let name_start = cursor + 46;
        let name_end = name_start
            .checked_add(name_len)
            .ok_or("Overflow in zip name bounds")?;
        if name_end > cd_end {
            return Err("Tên tệp trong .zip vượt quá giới hạn".to_string());
        }
        let raw_name = std::str::from_utf8(&zip_bytes[name_start..name_end])
            .map_err(|_| "Tên tệp trong .zip không phải UTF-8".to_string())?;

        cursor = name_end
            .checked_add(extra_len)
            .and_then(|v| v.checked_add(comment_len))
            .ok_or("Overflow in zip CD cursor")?;
        if cursor > cd_end {
            return Err("Mục Central Directory trong .zip vượt quá giới hạn".to_string());
        }

        // Skip directory entries cleanly
        if raw_name.ends_with('/') || raw_name.ends_with('\\') {
            continue;
        }
        let Some(safe_path) = sanitize_zip_entry_path(raw_name) else {
            return Err(format!("Đường dẫn không an toàn trong .zip: {raw_name}"));
        };
        if !seen_paths_lower.insert(safe_path.to_ascii_lowercase()) {
            return Err(format!("Tệp .zip chứa mục trùng tên: {safe_path}"));
        }
        if uncomp_size > MAX_ZIP_ENTRY_BYTES {
            return Err(format!("Tệp trong .zip quá lớn: {safe_path}"));
        }
        total_uncomp_bytes = total_uncomp_bytes
            .checked_add(uncomp_size)
            .ok_or_else(|| "Tổng dung lượng giải nén .zip vượt giới hạn".to_string())?;
        if total_uncomp_bytes > MAX_ZIP_TOTAL_BYTES {
            return Err("Tổng dung lượng giải nén .zip vượt quá giới hạn an toàn (32 MB)".to_string());
        }

        // Read Local File Header to locate exact compressed payload offset
        if local_off.checked_add(30).is_none_or(|e| e > zip_bytes.len())
            || read_u32_le(zip_bytes, local_off) != Some(0x0403_4b50)
        {
            return Err(format!("Local header bị hỏng cho {safe_path}"));
        }
        let lh_name_len = read_u16_le(zip_bytes, local_off + 26).ok_or("LH corrupt")? as usize;
        let lh_extra_len = read_u16_le(zip_bytes, local_off + 28).ok_or("LH corrupt")? as usize;
        let data_start = local_off
            .checked_add(30)
            .and_then(|v| v.checked_add(lh_name_len))
            .and_then(|v| v.checked_add(lh_extra_len))
            .ok_or("Overflow in zip local header bounds")?;
        let data_end = data_start
            .checked_add(comp_size)
            .ok_or("Overflow in zip data bounds")?;
        if data_end > zip_bytes.len() {
            return Err(format!("Dữ liệu nén bị cắt cụt cho {safe_path}"));
        }
        let comp_slice = &zip_bytes[data_start..data_end];

        let decoded = match method {
            0 => comp_slice.to_vec(),
            8 => miniz_oxide::inflate::decompress_to_vec_with_limit(comp_slice, MAX_ZIP_ENTRY_BYTES)
                .map_err(|_| format!("Giải nén Deflate thất bại cho {safe_path}"))?,
            other => {
                return Err(format!(
                    "Không hỗ trợ thuật toán nén ZIP ({other}) cho {safe_path}"
                ))
            }
        };

        if decoded.len() != uncomp_size || crc32_ieee(&decoded) != expected_crc {
            return Err(format!(
                "Sai mã kiểm tra CRC-32 (tệp tải bị lỗi): {safe_path}"
            ));
        }

        entries.push(ExtractedZipEntry {
            path: safe_path,
            bytes: decoded,
        });
    }

    Ok(entries)
}

fn write_file_atomic(target: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Không tạo được thư mục {}: {e}", parent.display()))?;
    }
    let mut tmp_os = target.as_os_str().to_os_string();
    tmp_os.push(".fl_tmp");
    let tmp = PathBuf::from(tmp_os);
    fs::write(&tmp, bytes).map_err(|e| format!("Lỗi ghi {}: {e}", tmp.display()))?;
    if fs::rename(&tmp, target).is_err() {
        if let Err(e) = fs::copy(&tmp, target) {
            let _ = fs::remove_file(&tmp);
            return Err(format!("Lỗi chép đè {}: {e}", target.display()));
        }
        let _ = fs::remove_file(&tmp);
    }
    Ok(())
}

/// Maps a sanitized ZIP entry path into either the main `.exe` or a relative path inside `youtube-extension/`.
fn classify_release_entry(entry_path: &str) -> Option<ReleaseTarget<'_>> {
    let lower = entry_path.to_ascii_lowercase();
    if lower == "float-lyric.exe" || lower.ends_with("/float-lyric.exe") {
        return Some(ReleaseTarget::Exe);
    }
    if let Some(rel) = entry_path.strip_prefix("youtube-extension/") {
        if !rel.is_empty() {
            return Some(ReleaseTarget::ExtensionFile(rel));
        }
    }
    if let Some(pos) = entry_path.find("/youtube-extension/") {
        let rel = &entry_path[pos + "/youtube-extension/".len()..];
        if !rel.is_empty() {
            return Some(ReleaseTarget::ExtensionFile(rel));
        }
    }
    None
}

enum ReleaseTarget<'a> {
    Exe,
    ExtensionFile(&'a str),
}

/// Safely rolls back an executable swap even if antivirus holds a read lock on the new `.exe`.
fn rollback_exe_swap(cur_exe: &Path, backup_old: &Path) {
    if !backup_old.exists() {
        return;
    }
    if cur_exe.exists() {
        if let Err(rm_err) = fs::remove_file(cur_exe) {
            let failed = failed_exe_path(cur_exe);
            let _ = fs::remove_file(&failed);
            if let Err(mv_err) = fs::rename(cur_exe, &failed) {
                logger::log_warn(&format!(
                    "CRITICAL: could not clear new exe during rollback (remove: {rm_err}; rename: {mv_err})"
                ));
                return;
            }
        }
    }
    if let Err(e) = fs::rename(backup_old, cur_exe) {
        logger::log_warn(&format!(
            "CRITICAL: failed to restore backup executable {} -> {}: {e}",
            backup_old.display(),
            cur_exe.display()
        ));
    }
}

/// Applies `youtube-extension/` files in-place when Chrome holds an open handle on the folder,
/// backing up every overwritten file first and rolling back ALL edits on any write error.
fn apply_extension_files_in_place_with_rollback(
    ext_dir: &Path,
    ext_files: &[(String, Vec<u8>)],
) -> Result<(), String> {
    let bak_dir = ext_dir
        .parent()
        .map(|p| p.join("youtube-extension.filebak"))
        .unwrap_or_else(|| ext_dir.with_extension("filebak"));
    let _ = fs::remove_dir_all(&bak_dir);

    let mut backed_up: Vec<String> = Vec::new();
    let mut newly_created: Vec<String> = Vec::new();

    for (rel_p, data) in ext_files {
        let target = ext_dir.join(rel_p);
        let existed = target.is_file();
        if existed {
            let bak_target = bak_dir.join(rel_p);
            if let Some(parent) = bak_target.parent() {
                if let Err(e) = fs::create_dir_all(parent) {
                    rollback_in_place_ext(ext_dir, &bak_dir, &backed_up, &newly_created);
                    return Err(format!("Không tạo được bản sao lưu {rel_p}: {e}"));
                }
            }
            if let Err(e) = fs::copy(&target, &bak_target) {
                rollback_in_place_ext(ext_dir, &bak_dir, &backed_up, &newly_created);
                return Err(format!("Không sao lưu được {rel_p}: {e}"));
            }
            backed_up.push(rel_p.clone());
        }

        if let Err(copy_err) = write_file_atomic(&target, data) {
            rollback_in_place_ext(ext_dir, &bak_dir, &backed_up, &newly_created);
            return Err(copy_err);
        }
        if !existed {
            newly_created.push(rel_p.clone());
        }
    }

    let _ = fs::remove_dir_all(&bak_dir);
    Ok(())
}

fn rollback_in_place_ext(
    ext_dir: &Path,
    bak_dir: &Path,
    backed_up: &[String],
    newly_created: &[String],
) {
    for rel_p in backed_up.iter().rev() {
        let bak_target = bak_dir.join(rel_p);
        let target = ext_dir.join(rel_p);
        if let Ok(orig_bytes) = fs::read(&bak_target) {
            let _ = write_file_atomic(&target, &orig_bytes);
        }
    }
    for rel_p in newly_created.iter().rev() {
        let _ = fs::remove_file(ext_dir.join(rel_p));
    }
    let _ = fs::remove_dir_all(bak_dir);
}

/// Downloads the release archive/executable from GitHub, validates integrity, updates `youtube-extension/`
/// alongside `float-lyric.exe`, atomically swaps the running `.exe` (with rollback), and spawns the new binary.
pub async fn download_and_install_release(rel: ReleaseInfo) -> Result<InstallOutcome, String> {
    if !is_allowed_release_asset_url(&rel.download_url) {
        return Err("Đường dẫn tải cập nhật không thuộc GitHub chính chủ".to_string());
    }
    let Some(ref sums_url) = rel.sha256_url else {
        return Err(
            "Bản phát hành thiếu tệp xác thực SHA256SUMS.txt — từ chối tự cập nhật để đảm bảo an toàn"
                .to_string(),
        );
    };
    if !is_allowed_release_asset_url(sums_url) {
        return Err("Đường dẫn SHA256SUMS.txt không thuộc GitHub chính chủ".to_string());
    }
    if !is_current_exe_dir_writable() {
        return Err(
            "Thư mục chứa float-lyric.exe không có quyền ghi — hãy tải thủ công từ GitHub"
                .to_string(),
        );
    }

    let client = build_download_client()?;
    let res = client
        .get(&rel.download_url)
        .timeout(Duration::from_secs(60))
        .send()
        .await
        .map_err(|e| format!("Lỗi tải bản cập nhật: {e}"))?;
    if !res.status().is_success() {
        return Err(format!(
            "Tải bản cập nhật thất bại (HTTP {})",
            res.status().as_u16()
        ));
    }
    let payload = crate::providers::resolver::read_response_bytes_bounded(res, MAX_DOWNLOAD_BYTES)
        .await
        .map_err(|_| "Gói cập nhật vượt quá dung lượng cho phép (25 MB) hoặc lỗi đường truyền".to_string())?;

    // Mandatory SHA-256 verification against release SHA256SUMS.txt
    let sums_res = client
        .get(sums_url)
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .map_err(|e| format!("Không tải được tệp kiểm tra SHA256SUMS.txt: {e}"))?;
    if !sums_res.status().is_success() {
        return Err(format!(
            "Tải SHA256SUMS.txt thất bại (HTTP {})",
            sums_res.status().as_u16()
        ));
    }
    let sums_text =
        crate::providers::resolver::read_response_text_bounded(sums_res, MAX_SHA256SUMS_BYTES)
            .await
            .map_err(|e| format!("Lỗi đọc SHA256SUMS.txt: {e}"))?;
    let actual_sha = verify_payload_sha256(&payload, &sums_text, &rel.asset_name)?;
    logger::log_info(&format!(
        "Verified SHA-256 for {} ({})",
        rel.asset_name,
        &actual_sha[..12]
    ));

    let cur_exe = std::env::current_exe()
        .map_err(|e| format!("Không xác định được đường dẫn float-lyric.exe: {e}"))?;
    let exe_dir = cur_exe
        .parent()
        .ok_or_else(|| "Không xác định được thư mục chứa app".to_string())?
        .to_path_buf();

    let payload_vec = payload;
    let is_zip = rel.is_zip;
    let new_version = rel.version.clone();

    // Perform extraction & atomic swap on a blocking thread
    tokio::task::spawn_blocking(move || {
        let mut exe_bytes: Option<Vec<u8>> = None;
        let mut ext_files: Vec<(String, Vec<u8>)> = Vec::new();

        if is_zip {
            let entries = extract_zip_entries(&payload_vec)?;
            for entry in entries {
                match classify_release_entry(&entry.path) {
                    Some(ReleaseTarget::Exe) => exe_bytes = Some(entry.bytes),
                    Some(ReleaseTarget::ExtensionFile(rel_p)) => {
                        ext_files.push((rel_p.to_string(), entry.bytes));
                    }
                    None => {}
                }
            }
        } else {
            exe_bytes = Some(payload_vec);
        }

        let new_exe_data =
            exe_bytes.ok_or_else(|| "Gói cập nhật không chứa file float-lyric.exe".to_string())?;
        if new_exe_data.len() < MIN_EXE_BYTES || !new_exe_data.starts_with(b"MZ") {
            return Err("File float-lyric.exe trong gói cập nhật không hợp lệ".to_string());
        }

        // 1. Stage new executable as `float-lyric.exe.new` first
        let staged_new = new_exe_path(&cur_exe);
        fs::write(&staged_new, &new_exe_data)
            .map_err(|e| format!("Không ghi được file tạm .exe.new: {e}"))?;

        // 2. Stage `youtube-extension/` cleanly into `youtube-extension.new` before touching live files
        let ext_dir = exe_dir.join("youtube-extension");
        let ext_staging = exe_dir.join("youtube-extension.new");
        let ext_backup = exe_dir.join("youtube-extension.old");
        let has_ext_update = !ext_files.is_empty();
        if has_ext_update {
            let _ = fs::remove_dir_all(&ext_staging);
            for (rel_p, data) in &ext_files {
                let target = ext_staging.join(rel_p);
                if let Err(e) = write_file_atomic(&target, data) {
                    let _ = fs::remove_file(&staged_new);
                    let _ = fs::remove_dir_all(&ext_staging);
                    return Err(e);
                }
            }
        }

        // 3. Swap running executable atomically: current -> .old, .new -> current (rollback on failure!)
        let backup_old = old_exe_path(&cur_exe);
        let _ = fs::remove_file(&backup_old);
        if let Err(e) = fs::rename(&cur_exe, &backup_old) {
            let _ = fs::remove_file(&staged_new);
            let _ = fs::remove_dir_all(&ext_staging);
            return Err(format!("Không thể đổi tên float-lyric.exe đang chạy: {e}"));
        }

        if let Err(e) = fs::rename(&staged_new, &cur_exe) {
            // Rollback immediately so user is never left without an executable!
            rollback_exe_swap(&cur_exe, &backup_old);
            let _ = fs::remove_file(&staged_new);
            let _ = fs::remove_dir_all(&ext_staging);
            return Err(format!("Lỗi thay thế float-lyric.exe mới: {e}"));
        }

        // 4. Atomically swap staged `youtube-extension.new` into place (with full rollback on error)
        let mut extension_updated = false;
        if has_ext_update {
            let _ = fs::remove_dir_all(&ext_backup);
            let had_existing_ext = ext_dir.is_dir();
            if had_existing_ext {
                if let Err(e) = fs::rename(&ext_dir, &ext_backup) {
                    // Fallback: backup & copy staged files in-place if Chrome holds an open folder handle
                    logger::log_warn(&format!(
                        "Could not rename youtube-extension ({e}); applying backed-up per-file overwrite"
                    ));
                    if let Err(copy_err) =
                        apply_extension_files_in_place_with_rollback(&ext_dir, &ext_files)
                    {
                        let _ = fs::remove_dir_all(&ext_staging);
                        rollback_exe_swap(&cur_exe, &backup_old);
                        return Err(copy_err);
                    }
                    let _ = fs::remove_dir_all(&ext_staging);
                    extension_updated = true;
                } else if let Err(e) = fs::rename(&ext_staging, &ext_dir) {
                    let _ = fs::rename(&ext_backup, &ext_dir);
                    let _ = fs::remove_dir_all(&ext_staging);
                    rollback_exe_swap(&cur_exe, &backup_old);
                    return Err(format!("Lỗi thay thế thư mục youtube-extension: {e}"));
                } else {
                    let _ = fs::remove_dir_all(&ext_backup);
                    extension_updated = true;
                }
            } else if let Err(e) = fs::rename(&ext_staging, &ext_dir) {
                let _ = fs::remove_dir_all(&ext_staging);
                rollback_exe_swap(&cur_exe, &backup_old);
                return Err(format!("Lỗi cài đặt thư mục youtube-extension: {e}"));
            } else {
                extension_updated = true;
            }
            if extension_updated {
                logger::log_info(&format!(
                    "Updated {} files in {}",
                    ext_files.len(),
                    ext_dir.display()
                ));
            }
        }

        logger::log_info(&format!(
            "Successfully installed Float Lyric v{new_version}, relaunching..."
        ));

        // 5. Spawn newly installed executable with `--relaunch` so it waits cleanly for this instance to exit
        let mut relaunch_cmd = Command::new(&cur_exe);
        relaunch_cmd.arg("--relaunch");
        if extension_updated {
            relaunch_cmd.arg("--extension-updated");
        }
        let relaunched = relaunch_cmd.current_dir(&exe_dir).spawn().is_ok();

        Ok(InstallOutcome {
            new_version,
            extension_updated,
            relaunched,
        })
    })
    .await
    .map_err(|e| format!("Lỗi tiến trình cập nhật: {e}"))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_semver_comparison_and_github_release_parsing() {
        assert!(is_newer_version("v0.4.1", "0.4.0"));
        assert!(is_newer_version("0.5.0", "0.4.9"));
        assert!(is_newer_version("v1.0.0-beta.1", "0.9.9"));
        assert!(!is_newer_version("v0.4.0", "0.4.0"));
        assert!(!is_newer_version("v0.3.9", "0.4.0"));

        let gh_json = r#"{
            "tag_name": "v0.4.1",
            "html_url": "https://github.com/AcAndie/Float_Lyric/releases/tag/v0.4.1",
            "body": "- Tự đồng bộ nhịp YouTube CC\n- Đồng thuận 5 nguồn",
            "draft": false,
            "prerelease": false,
            "assets": [
                {"name": "float-lyric.exe", "browser_download_url": "https://github.com/AcAndie/Float_Lyric/releases/download/v0.4.1/float-lyric.exe"},
                {"name": "FloatLyric-v0.4.1-win64.zip", "browser_download_url": "https://github.com/AcAndie/Float_Lyric/releases/download/v0.4.1/FloatLyric-v0.4.1-win64.zip"},
                {"name": "SHA256SUMS.txt", "browser_download_url": "https://github.com/AcAndie/Float_Lyric/releases/download/v0.4.1/SHA256SUMS.txt"}
            ]
        }"#;
        let rel = parse_github_release_json(gh_json, "0.4.0").expect("should detect v0.4.1");
        assert_eq!(rel.version, "0.4.1");
        assert!(rel.is_zip);
        assert_eq!(rel.asset_name, "FloatLyric-v0.4.1-win64.zip");
        assert_eq!(
            rel.sha256_url.as_deref(),
            Some("https://github.com/AcAndie/Float_Lyric/releases/download/v0.4.1/SHA256SUMS.txt")
        );

        // Same version returns None
        assert!(parse_github_release_json(gh_json, "0.4.1").is_none());

        // Rejects foreign untrusted download host!
        assert!(!is_allowed_download_url("https://evil.example/FloatLyric.zip"));
        assert!(is_allowed_download_url(
            "https://objects.githubusercontent.com/github-production-release-asset-123/test.zip"
        ));
    }

    /// Helper to build a valid minimal ZIP archive with Stored (0) and Deflate (8) entries.
    fn build_test_zip(files: &[(&str, &[u8], u16)]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut cd = Vec::new();

        for &(name, content, method) in files {
            let local_off = out.len() as u32;
            let crc = crc32_ieee(content);
            let comp = if method == 8 {
                miniz_oxide::deflate::compress_to_vec(content, 6)
            } else {
                content.to_vec()
            };
            let name_b = name.as_bytes();

            // Local File Header
            out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&method.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&(comp.len() as u32).to_le_bytes());
            out.extend_from_slice(&(content.len() as u32).to_le_bytes());
            out.extend_from_slice(&(name_b.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(name_b);
            out.extend_from_slice(&comp);

            // Central Directory Header
            cd.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&method.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&crc.to_le_bytes());
            cd.extend_from_slice(&(comp.len() as u32).to_le_bytes());
            cd.extend_from_slice(&(content.len() as u32).to_le_bytes());
            cd.extend_from_slice(&(name_b.len() as u16).to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u32.to_le_bytes());
            cd.extend_from_slice(&local_off.to_le_bytes());
            cd.extend_from_slice(name_b);
        }

        let cd_off = out.len() as u32;
        let cd_size = cd.len() as u32;
        out.extend_from_slice(&cd);

        // End of Central Directory (EOCD)
        out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(files.len() as u16).to_le_bytes());
        out.extend_from_slice(&(files.len() as u16).to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_off.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    #[test]
    fn test_pure_rust_zip_extract_deflate_stored_crc_and_zipslip_guard() {
        let zip = build_test_zip(&[
            ("FloatLyric/float-lyric.exe", b"MZ_FAKE_BINARY_CONTENT_1234567890", 8),
            ("FloatLyric/youtube-extension/manifest.json", b"{\"version\":\"1.5.1\"}", 0),
        ]);
        let entries = extract_zip_entries(&zip).expect("should extract valid zip");
        assert_eq!(entries.len(), 2);
        assert!(matches!(
            classify_release_entry(&entries[0].path),
            Some(ReleaseTarget::Exe)
        ));
        assert!(matches!(
            classify_release_entry(&entries[1].path),
            Some(ReleaseTarget::ExtensionFile("manifest.json"))
        ));
        assert_eq!(entries[1].bytes, b"{\"version\":\"1.5.1\"}");

        // Corrupt a byte inside the stored file payload -> CRC-32 check MUST reject it!
        let mut corrupt = zip.clone();
        let pos = corrupt
            .windows(7)
            .position(|w| w == b"version")
            .expect("locate stored string");
        corrupt[pos] ^= 0xFF;
        assert!(extract_zip_entries(&corrupt).is_err());

        // Zip-Slip path traversal MUST be rejected!
        let evil_zip = build_test_zip(&[("../../Windows/evil.dll", b"bad", 0)]);
        assert!(extract_zip_entries(&evil_zip).is_err());

        // Entry count cap MUST reject ZIP bombs with > MAX_ZIP_ENTRIES files
        let bomb_names: Vec<String> = (0..135).map(|i| format!("f{i}.txt")).collect();
        let bomb_files: Vec<(&str, &[u8], u16)> =
            bomb_names.iter().map(|n| (n.as_str(), b"x".as_slice(), 0)).collect();
        let bomb_zip = build_test_zip(&bomb_files);
        assert!(extract_zip_entries(&bomb_zip).is_err());
    }

    #[test]
    fn test_sha256_vectors_and_sums_parser() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let sums = "# Release checksums\nba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad  FloatLyric-v0.4.1-win64.zip\ne3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855 *float-lyric.exe\n";
        assert_eq!(
            parse_sha256sums_for_asset(sums, "FloatLyric-v0.4.1-win64.zip").as_deref(),
            Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        );
        assert_eq!(
            parse_sha256sums_for_asset(sums, "float-lyric.exe").as_deref(),
            Some("e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855")
        );
        assert!(parse_sha256sums_for_asset(sums, "missing.zip").is_none());
    }

    #[test]
    fn test_download_url_allowlist_blocks_bypass_tricks() {
        assert!(is_allowed_download_url(
            "https://github.com/AcAndie/Float_Lyric/releases/download/v0.4.1/FloatLyric-v0.4.1-win64.zip"
        ));
        assert!(is_allowed_download_url(
            "https://release-assets.githubusercontent.com/github-production-release-asset/123/test.zip"
        ));
        // HTTP downgrade must be blocked
        assert!(!is_allowed_download_url(
            "http://github.com/AcAndie/Float_Lyric/releases/download/v0.4.1/test.zip"
        ));
        // Different GitHub repo / spoofing / path traversal must be blocked
        assert!(!is_allowed_download_url(
            "https://github.com/OtherUser/Float_Lyric/releases/download/v0.4.1/test.zip"
        ));
        assert!(!is_allowed_download_url(
            "https://github.com/AcAndie/Float_Lyric/../OtherUser/Evil/releases/download/v1/test.zip"
        ));
        assert!(!is_allowed_download_url(
            "https://objects.githubusercontent.com.evil.example/payload.zip"
        ));
    }

    #[test]
    fn test_zip_bomb_total_decompressed_bytes_guard() {
        // 3 entries x 12 MB = 36 MB > MAX_ZIP_TOTAL_BYTES (32 MB),
        // even though each individual entry is < MAX_ZIP_ENTRY_BYTES (16 MB)
        // and Deflate compresses 12 MB of zeros down to ~12 KB!
        let twelve_mb = vec![0u8; 12 * 1024 * 1024];
        let bomb_zip = build_test_zip(&[
            ("part1.bin", &twelve_mb, 8),
            ("part2.bin", &twelve_mb, 8),
            ("part3.bin", &twelve_mb, 8),
        ]);
        assert!(
            bomb_zip.len() < 200 * 1024,
            "Compressed ZIP bomb should be tiny, got {} bytes",
            bomb_zip.len()
        );
        let err = extract_zip_entries(&bomb_zip).expect_err("36 MB cumulative ZIP MUST be rejected");
        assert!(
            err.contains("32 MB"),
            "Expected cumulative 32 MB ZIP bomb error, got: {err}"
        );
    }

    #[test]
    fn test_verify_payload_sha256_match_mismatch_and_missing_asset() {
        let payload = b"FloatLyric release zip bytes";
        let good_hash = sha256_hex(payload);
        let sums = format!("{good_hash}  FloatLyric-v0.4.1-win64.zip\n");

        // Exact match succeeds
        let verified = verify_payload_sha256(payload, &sums, "FloatLyric-v0.4.1-win64.zip")
            .expect("matching SHA-256 must pass");
        assert_eq!(verified, good_hash);

        // Tampered payload MUST fail with SHA-256 mismatch error
        let err = verify_payload_sha256(
            b"Tampered bytes!",
            &sums,
            "FloatLyric-v0.4.1-win64.zip",
        )
        .expect_err("tampered payload must fail SHA-256 verification");
        assert!(err.contains("SHA-256"), "Unexpected error: {err}");

        // Asset absent from manifest MUST fail
        let missing = verify_payload_sha256(payload, &sums, "float-lyric.exe")
            .expect_err("missing asset entry must fail");
        assert!(missing.contains("float-lyric.exe"));
    }

    #[test]
    fn test_updater_p0_url_query_percent_encoding_and_dup_zip_entries() {
        // Legitimate GitHub CDN signed redirect containing `%2e` in query parameter MUST be allowed
        assert!(is_allowed_download_url(
            "https://objects.githubusercontent.com/github-production-release-asset-123/asset?response-content-disposition=attachment%3B%20filename%3DFloatLyric-v0%2e4%2e1.zip"
        ));
        // Path traversal encoded as `%2e%2e` in PATH must STILL be blocked
        assert!(!is_allowed_download_url(
            "https://github.com/AcAndie/Float_Lyric/%2e%2e/OtherUser/Evil/releases/download/v1/a.zip"
        ));
        // Non-standard port or embedded userinfo must be blocked
        assert!(!is_allowed_download_url(
            "https://github.com:8443/AcAndie/Float_Lyric/releases/download/v0.4.1/a.zip"
        ));

        // Duplicate / NTFS case-colliding entries in ZIP MUST be rejected
        let dup_zip = build_test_zip(&[
            ("youtube-extension/popup.js", b"good", 0),
            ("youtube-extension/Popup.js", b"evil", 0),
        ]);
        assert!(extract_zip_entries(&dup_zip).is_err());
    }

    #[test]
    fn test_updater_requires_sha256sums_manifest() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let rel = ReleaseInfo {
            version: "0.4.1".to_string(),
            tag_name: "v0.4.1".to_string(),
            html_url: "https://github.com/AcAndie/Float_Lyric/releases/tag/v0.4.1".to_string(),
            notes: String::new(),
            asset_name: "FloatLyric-v0.4.1-win64.zip".to_string(),
            download_url: "https://github.com/AcAndie/Float_Lyric/releases/download/v0.4.1/FloatLyric-v0.4.1-win64.zip".to_string(),
            is_zip: true,
            sha256_url: None,
        };
        let err = rt
            .block_on(download_and_install_release(rel))
            .expect_err("Missing SHA256SUMS.txt MUST be rejected before downloading");
        assert!(
            err.contains("SHA256SUMS.txt"),
            "Expected mandatory SHA256SUMS.txt error, got: {err}"
        );
    }

    #[test]
    fn test_updater_inplace_extension_rollback_restores_original_files() {
        let unique = format!(
            "fl_updater_rollback_test_{}",
            std::process::id()
        );
        let root = std::env::temp_dir().join(unique);
        let ext_dir = root.join("youtube-extension");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&ext_dir).unwrap();

        // Seed existing v1 file + directory blocker where v2 tries to write a file
        fs::write(ext_dir.join("manifest.json"), b"{\"version\":\"1.0.0\"}").unwrap();
        fs::create_dir_all(ext_dir.join("blocked.js")).unwrap();

        let files = vec![
            ("manifest.json".to_string(), b"{\"version\":\"2.0.0\"}".to_vec()),
            ("brand_new.js".to_string(), b"console.log(2);".to_vec()),
            ("blocked.js".to_string(), b"should fail on directory".to_vec()),
        ];
        let res = apply_extension_files_in_place_with_rollback(&ext_dir, &files);
        assert!(res.is_err(), "Writing over a directory must fail");

        // Original file MUST be restored to v1 and newly created file MUST be removed
        assert_eq!(
            fs::read(ext_dir.join("manifest.json")).unwrap(),
            b"{\"version\":\"1.0.0\"}"
        );
        assert!(!ext_dir.join("brand_new.js").exists());
        assert!(!root.join("youtube-extension.filebak").exists());

        // Test exe rollback helper too
        let cur_exe = root.join("float-lyric.exe");
        let bak_exe = root.join("float-lyric.exe.old");
        fs::write(&cur_exe, b"MZ_NEW").unwrap();
        fs::write(&bak_exe, b"MZ_OLD").unwrap();
        rollback_exe_swap(&cur_exe, &bak_exe);
        assert_eq!(fs::read(&cur_exe).unwrap(), b"MZ_OLD");
        assert!(!bak_exe.exists());

        let _ = fs::remove_dir_all(&root);
    }
}
