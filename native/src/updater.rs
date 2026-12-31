//! Lightweight GitHub Releases Update Checker (`AcAndie/Float_Lyric`):
//! - Checks `releases/latest` asynchronously (~0 MB RAM idle)
//! - Validates that the release URL belongs strictly to `https://github.com/AcAndie/Float_Lyric/releases/...`
//! - Never downloads, extracts, or self-mutates binaries; users open the verified GitHub Releases page directly.

use serde::{Deserialize, Serialize};
use std::time::Duration;

pub const GITHUB_REPO: &str = "AcAndie/Float_Lyric";
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

const MAX_API_JSON_BYTES: usize = 512 * 1024;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseInfo {
    pub version: String,
    pub tag_name: String,
    pub html_url: String,
    pub notes: String,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum UpdateStage {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available,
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
        }
    }
}

pub enum UpdateEvent {
    CheckDone(Result<Option<ReleaseInfo>, String>),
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

/// Strict allowlist for GitHub release web pages opened in the user's browser.
pub fn is_allowed_release_page_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.is_empty()
        || trimmed.contains('\\')
        || trimmed
            .bytes()
            .any(|b| b.is_ascii_control() || b == b' ')
    {
        return false;
    }
    let Ok(parsed) = reqwest::Url::parse(trimmed) else {
        return false;
    };
    if parsed.scheme() != "https" {
        return false;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return false;
    }
    if parsed.port().is_some_and(|p| p != 443) {
        return false;
    }
    let Some(host) = parsed.host_str() else {
        return false;
    };
    if !host.eq_ignore_ascii_case("github.com") {
        return false;
    }
    let path_lower = parsed.path().to_ascii_lowercase();
    if path_lower.contains("..")
        || path_lower.contains("%2e")
        || path_lower.contains("%2f")
        || path_lower.contains("%5c")
    {
        return false;
    }
    if let Some(segs) = parsed.path_segments() {
        if segs.into_iter().any(|s| s == ".." || s == ".") {
            return false;
        }
    }
    path_lower.starts_with("/acandie/float_lyric/releases/")
}

/// Parses GitHub `releases/latest` JSON and returns release metadata if strictly newer.
pub fn parse_github_release_json(json_str: &str, current_version: &str) -> Option<ReleaseInfo> {
    let parsed: GhReleaseResp = serde_json::from_str(json_str).ok()?;
    if parsed.draft || parsed.prerelease {
        return None;
    }
    let clean_ver = parsed
        .tag_name
        .trim()
        .trim_start_matches(['v', 'V'])
        .to_string();
    if !is_newer_version(&clean_ver, current_version) {
        return None;
    }

    let fallback_url = format!("https://github.com/{GITHUB_REPO}/releases/latest");
    let html_url = if is_allowed_release_page_url(&parsed.html_url) {
        parsed.html_url.trim().to_string()
    } else {
        fallback_url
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
        .take(360)
        .collect();

    Some(ReleaseInfo {
        version: clean_ver,
        tag_name: parsed.tag_name.trim().to_string(),
        html_url,
        notes: notes_summary,
    })
}

fn build_api_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent(format!(
            "FloatLyric/{CURRENT_VERSION} (https://github.com/{GITHUB_REPO})"
        ))
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(12))
        .build()
        .map_err(|e| format!("Không tạo được HTTP API client: {e}"))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_is_allowed_release_page_url_strict_allowlist() {
        assert!(is_allowed_release_page_url(
            "https://github.com/AcAndie/Float_Lyric/releases/tag/v0.6.0"
        ));
        assert!(is_allowed_release_page_url(
            "https://github.com/AcAndie/Float_Lyric/releases/latest"
        ));
        assert!(!is_allowed_release_page_url(
            "http://github.com/AcAndie/Float_Lyric/releases/latest"
        ));
        assert!(!is_allowed_release_page_url(
            "https://evil.example/AcAndie/Float_Lyric/releases/latest"
        ));
        assert!(!is_allowed_release_page_url(
            "https://user:pass@github.com/AcAndie/Float_Lyric/releases/latest"
        ));
        assert!(!is_allowed_release_page_url(
            "https://github.com:8443/AcAndie/Float_Lyric/releases/latest"
        ));
        assert!(!is_allowed_release_page_url(
            "https://github.com/AcAndie/Float_Lyric/releases/../evil"
        ));
        assert!(!is_allowed_release_page_url(
            "https://github.com/AcAndie/Float_Lyric/releases/%2e%2e/evil"
        ));
    }

    #[test]
    fn test_semver_comparison_and_github_release_parsing() {
        assert!(is_newer_version("v0.4.1", "0.4.0"));
        assert!(is_newer_version("0.5.0", "0.4.9"));
        assert!(is_newer_version("v1.0.0-beta.1", "0.9.9"));
        assert!(!is_newer_version("v0.4.0", "0.4.0"));
        assert!(!is_newer_version("v0.3.9", "0.4.0"));

        let gh_json = r#"{
            "tag_name": "v0.6.0",
            "html_url": "https://github.com/AcAndie/Float_Lyric/releases/tag/v0.6.0",
            "body": "- Line 1\n- Line 2",
            "draft": false,
            "prerelease": false
        }"#;
        let rel = parse_github_release_json(gh_json, "0.5.0").expect("should detect v0.6.0");
        assert_eq!(rel.version, "0.6.0");
        assert_eq!(rel.tag_name, "v0.6.0");
        assert_eq!(
            rel.html_url,
            "https://github.com/AcAndie/Float_Lyric/releases/tag/v0.6.0"
        );
        assert_eq!(rel.notes, "- Line 1\n- Line 2");

        // Same version returns None
        assert!(parse_github_release_json(gh_json, "0.6.0").is_none());
    }

    #[test]
    fn test_parse_github_release_json_sanitizes_html_url_and_skips_prerelease() {
        let draft = r#"{"tag_name":"v9.9.9","draft":true,"prerelease":false,"html_url":"https://github.com/AcAndie/Float_Lyric/releases/tag/v9.9.9","body":"notes"}"#;
        assert!(parse_github_release_json(draft, "0.5.0").is_none());

        let pre = r#"{"tag_name":"v9.9.9-rc.1","draft":false,"prerelease":true,"html_url":"https://github.com/AcAndie/Float_Lyric/releases/tag/v9.9.9-rc.1","body":"notes"}"#;
        assert!(parse_github_release_json(pre, "0.5.0").is_none());

        let bad_url = r#"{"tag_name":"v0.6.0","draft":false,"prerelease":false,"html_url":"https://evil.example/phish","body":"Line 1\nLine 2"}"#;
        let rel = parse_github_release_json(bad_url, "0.5.0").expect("newer release parsed");
        assert_eq!(rel.version, "0.6.0");
        assert_eq!(
            rel.html_url,
            "https://github.com/AcAndie/Float_Lyric/releases/latest"
        );
        assert_eq!(rel.notes, "Line 1\nLine 2");
    }
}
