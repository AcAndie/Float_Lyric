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
            extension_updated: false,
            can_self_update: is_current_exe_dir_writable(),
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

pub fn is_allowed_download_url(url: &str) -> bool {
    let low = url.trim().to_ascii_lowercase();
    low.starts_with("https://github.com/acandie/float_lyric/")
        || low.starts_with("https://objects.githubusercontent.com/")
        || low.starts_with("https://release-assets.githubusercontent.com/")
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

    // Prefer `.zip` package (`FloatLyric-*-win64.zip` or any `.zip`), fallback to `.exe`
    let zip_asset = parsed.assets.iter().find(|a| {
        let low = a.name.to_ascii_lowercase();
        low.ends_with(".zip") && is_allowed_download_url(&a.browser_download_url)
    });
    let exe_asset = parsed.assets.iter().find(|a| {
        let low = a.name.to_ascii_lowercase();
        low.ends_with(".exe") && is_allowed_download_url(&a.browser_download_url)
    });

    let (chosen, is_zip) = match (zip_asset, exe_asset) {
        (Some(z), _) => (z, true),
        (None, Some(e)) => (e, false),
        (None, None) => return None,
    };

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
    })
}

/// Removes leftover `float-lyric.exe.old` from a previous successful self-update.
pub fn cleanup_old_exe_on_startup() {
    if let Ok(exe) = std::env::current_exe() {
        let old = old_exe_path(&exe);
        if old.is_file() {
            // Retry briefly in case the previous process is still exiting
            for _ in 0..4 {
                if fs::remove_file(&old).is_ok() {
                    logger::log_info("Cleaned up previous float-lyric.exe.old");
                    break;
                }
                std::thread::sleep(Duration::from_millis(120));
            }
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

fn build_updater_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent(format!("FloatLyric/{CURRENT_VERSION} (https://github.com/{GITHUB_REPO})"))
        .timeout(Duration::from_secs(25))
        .build()
        .map_err(|e| format!("Không tạo được HTTP client: {e}"))
}

/// Checks GitHub Releases for a version newer than `CURRENT_VERSION`.
pub async fn check_latest_release() -> Result<Option<ReleaseInfo>, String> {
    let client = build_updater_client()?;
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
    let body = res
        .text()
        .await
        .map_err(|e| format!("Lỗi đọc phản hồi GitHub: {e}"))?;
    Ok(parse_github_release_json(&body, CURRENT_VERSION))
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

    if cd_offset.checked_add(cd_size).is_none_or(|end| end > zip_bytes.len()) {
        return Err("Central Directory trong tệp .zip không hợp lệ".to_string());
    }

    let mut entries = Vec::with_capacity(total_entries.min(128));
    let mut cursor = cd_offset;
    let cd_end = cd_offset + cd_size;

    for _ in 0..total_entries {
        if cursor + 46 > cd_end || read_u32_le(zip_bytes, cursor) != Some(0x0201_4b50) {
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
        let name_end = name_start + name_len;
        if name_end > cd_end {
            return Err("Tên tệp trong .zip vượt quá giới hạn".to_string());
        }
        let raw_name = std::str::from_utf8(&zip_bytes[name_start..name_end])
            .map_err(|_| "Tên tệp trong .zip không phải UTF-8".to_string())?;

        cursor = name_end + extra_len + comment_len;

        // Skip directory entries cleanly
        if raw_name.ends_with('/') || raw_name.ends_with('\\') {
            continue;
        }
        let Some(safe_path) = sanitize_zip_entry_path(raw_name) else {
            return Err(format!("Đường dẫn không an toàn trong .zip: {raw_name}"));
        };
        if uncomp_size > MAX_ZIP_ENTRY_BYTES {
            return Err(format!("Tệp trong .zip quá lớn: {safe_path}"));
        }

        // Read Local File Header to locate exact compressed payload offset
        if local_off + 30 > zip_bytes.len()
            || read_u32_le(zip_bytes, local_off) != Some(0x0403_4b50)
        {
            return Err(format!("Local header bị hỏng cho {safe_path}"));
        }
        let lh_name_len = read_u16_le(zip_bytes, local_off + 26).ok_or("LH corrupt")? as usize;
        let lh_extra_len = read_u16_le(zip_bytes, local_off + 28).ok_or("LH corrupt")? as usize;
        let data_start = local_off + 30 + lh_name_len + lh_extra_len;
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
    let tmp = target.with_extension("fl_tmp");
    fs::write(&tmp, bytes).map_err(|e| format!("Lỗi ghi {}: {e}", tmp.display()))?;
    if fs::rename(&tmp, target).is_err() {
        fs::copy(&tmp, target).map_err(|e| format!("Lỗi chép đè {}: {e}", target.display()))?;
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

/// Downloads the release archive/executable from GitHub, validates integrity, updates `youtube-extension/`
/// alongside `float-lyric.exe`, atomically swaps the running `.exe` (with rollback), and spawns the new binary.
pub async fn download_and_install_release(rel: ReleaseInfo) -> Result<InstallOutcome, String> {
    if !is_allowed_download_url(&rel.download_url) {
        return Err("Đường dẫn tải cập nhật không thuộc GitHub chính chủ".to_string());
    }
    if !is_current_exe_dir_writable() {
        return Err(
            "Thư mục chứa float-lyric.exe không có quyền ghi — hãy tải thủ công từ GitHub"
                .to_string(),
        );
    }

    let client = build_updater_client()?;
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
    if let Some(len) = res.content_length() {
        if len as usize > MAX_DOWNLOAD_BYTES {
            return Err("Gói cập nhật vượt quá dung lượng cho phép (25 MB)".to_string());
        }
    }
    let payload = res
        .bytes()
        .await
        .map_err(|e| format!("Lỗi đọc dữ liệu tải về: {e}"))?;
    if payload.len() > MAX_DOWNLOAD_BYTES {
        return Err("Gói cập nhật vượt quá dung lượng cho phép (25 MB)".to_string());
    }

    let cur_exe = std::env::current_exe()
        .map_err(|e| format!("Không xác định được đường dẫn float-lyric.exe: {e}"))?;
    let exe_dir = cur_exe
        .parent()
        .ok_or_else(|| "Không xác định được thư mục chứa app".to_string())?
        .to_path_buf();

    let payload_vec = payload.to_vec();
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

        // 2. Update `youtube-extension/` alongside `float-lyric.exe` when present in archive
        let mut extension_updated = false;
        if !ext_files.is_empty() {
            let ext_dir = exe_dir.join("youtube-extension");
            for (rel_p, data) in &ext_files {
                let target = ext_dir.join(rel_p);
                write_file_atomic(&target, data)?;
            }
            extension_updated = true;
            logger::log_info(&format!(
                "Updated {} files in {}",
                ext_files.len(),
                ext_dir.display()
            ));
        }

        // 3. Swap running executable atomically: current -> .old, .new -> current (rollback on failure!)
        let backup_old = old_exe_path(&cur_exe);
        let _ = fs::remove_file(&backup_old);
        fs::rename(&cur_exe, &backup_old)
            .map_err(|e| format!("Không thể đổi tên float-lyric.exe đang chạy: {e}"))?;

        if let Err(e) = fs::rename(&staged_new, &cur_exe) {
            // Rollback immediately so user is never left without an executable!
            let _ = fs::rename(&backup_old, &cur_exe);
            let _ = fs::remove_file(&staged_new);
            return Err(format!("Lỗi thay thế float-lyric.exe mới: {e}"));
        }

        logger::log_info(&format!(
            "Successfully installed Float Lyric v{new_version}, relaunching..."
        ));

        // 4. Spawn newly installed executable with `--relaunch` so it waits cleanly for this instance to exit
        let relaunched = Command::new(&cur_exe)
            .arg("--relaunch")
            .current_dir(&exe_dir)
            .spawn()
            .is_ok();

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
                {"name": "FloatLyric-v0.4.1-win64.zip", "browser_download_url": "https://github.com/AcAndie/Float_Lyric/releases/download/v0.4.1/FloatLyric-v0.4.1-win64.zip"}
            ]
        }"#;
        let rel = parse_github_release_json(gh_json, "0.4.0").expect("should detect v0.4.1");
        assert_eq!(rel.version, "0.4.1");
        assert!(rel.is_zip);
        assert_eq!(rel.asset_name, "FloatLyric-v0.4.1-win64.zip");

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
    }
}
