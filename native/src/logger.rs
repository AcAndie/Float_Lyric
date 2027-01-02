use crate::config::app_data_dir;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_LOG_BYTES: u64 = 512 * 1024; // 512 KB

static LOG_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

pub fn log_file_path() -> PathBuf {
    app_data_dir().join("float-lyric.log")
}

/// Pure-arithmetic UTC timestamp formatter (`YYYY-MM-DD HH:MM:SSZ`, zero external crates).
fn format_utc_timestamp(unix_secs: u64) -> String {
    let days = (unix_secs / 86_400) as i64;
    let rem = unix_secs % 86_400;
    let hour = rem / 3600;
    let min = (rem % 3600) / 60;
    let sec = rem % 60;

    // Howard Hinnant's civil_from_days algorithm (exact proleptic Gregorian calendar)
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);

    format!("{year:04}-{m:02}-{d:02} {hour:02}:{min:02}:{sec:02}Z")
}

fn is_token_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'+' | b'/' | b'=' | b':')
}

/// Redacts API keys, Bearer tokens, DPAPI blobs, URL credentials, and sensitive query parameters
/// before writing logs or exporting tester diagnostics reports.
pub fn redact_sensitive(input: &str) -> String {
    let mut s = input.to_string();

    // 1. Redact URL userinfo (`://user:pass@host` -> `://[REDACTED]@host`)
    let mut out = String::with_capacity(s.len());
    let mut rest = s.as_str();
    while let Some(scheme_pos) = rest.find("://") {
        let after_scheme = &rest[scheme_pos + 3..];
        let auth_end = after_scheme
            .find(['/', '?', '#', ' ', '\t', '\r', '\n', '"', '\''])
            .unwrap_or(after_scheme.len());
        let auth = &after_scheme[..auth_end];
        if let Some(at_pos) = auth.rfind('@') {
            out.push_str(&rest[..scheme_pos + 3]);
            out.push_str("[REDACTED]");
            out.push_str(&auth[at_pos..]);
            rest = &after_scheme[auth_end..];
        } else {
            out.push_str(&rest[..scheme_pos + 3]);
            rest = after_scheme;
        }
    }
    out.push_str(rest);
    s = out;

    // 2. Redact `Bearer <token>` and `Basic <credentials>` (case-insensitive, 1+ spaces/tabs)
    for scheme in ["bearer", "basic"] {
        s = redact_auth_scheme(&s, scheme);
    }

    // 3. Redact sensitive query/assignment params (including Kugou `accesskey=`)
    for param in [
        "api_key=",
        "apikey=",
        "access_key=",
        "accesskey=",
        "access_token=",
        "auth_token=",
        "token=",
        "secret=",
        "password=",
    ] {
        s = redact_param_value(&s, param, false);
    }
    // Redact generic `key=` only in URL query context (`?key=` / `&key=`) so internal structured
    // log fields like `DSP word cache flushed: key=...` remain intact.
    s = redact_param_value(&s, "key=", true);

    // 4. Redact JSON-style sensitive string fields (`"token": "..."`, `"api_key": "..."`, etc.)
    for field in [
        "api_key",
        "apikey",
        "access_key",
        "accesskey",
        "access_token",
        "auth_token",
        "token",
        "secret",
        "password",
        "authorization",
    ] {
        s = redact_json_string_field(&s, field);
    }

    // 5. Redact well-known secret prefixes (`sk-...`, `gsk_...`, `AIza...`, `dpapi:...`)
    for prefix in ["sk-", "gsk_", "AIza", "dpapi:"] {
        s = redact_prefixed_token(&s, prefix);
    }

    s
}

fn is_auth_token_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'+' | b'/' | b'=')
}

fn redact_auth_scheme(input: &str, scheme_lower: &str) -> String {
    let lower = input.to_ascii_lowercase();
    let slen = scheme_lower.len();
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut pos = 0usize;
    while let Some(rel) = lower[pos..].find(scheme_lower) {
        let start = pos + rel;
        let boundary_ok = start == 0
            || (!bytes[start - 1].is_ascii_alphanumeric() && bytes[start - 1] != b'_');
        let after_scheme = start + slen;
        if !boundary_ok
            || after_scheme >= bytes.len()
            || !matches!(bytes[after_scheme], b' ' | b'\t')
        {
            out.push_str(&input[pos..after_scheme]);
            pos = after_scheme;
            continue;
        }
        let mut val_start = after_scheme;
        while val_start < bytes.len() && matches!(bytes[val_start], b' ' | b'\t') {
            val_start += 1;
        }
        let mut end = val_start;
        while end < bytes.len() && is_auth_token_byte(bytes[end]) {
            end += 1;
        }
        out.push_str(&input[pos..val_start]);
        if end > val_start {
            out.push_str("[REDACTED]");
            pos = end;
        } else {
            pos = val_start;
        }
    }
    out.push_str(&input[pos..]);
    out
}

fn redact_param_value(input: &str, param_lower: &str, require_url_query_delim: bool) -> String {
    let lower = input.to_ascii_lowercase();
    let plen = param_lower.len();
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut pos = 0usize;
    while let Some(rel) = lower[pos..].find(param_lower) {
        let start = pos + rel;
        let boundary_ok = if require_url_query_delim {
            start > 0 && matches!(bytes[start - 1], b'?' | b'&')
        } else {
            start == 0 || (!bytes[start - 1].is_ascii_alphanumeric() && bytes[start - 1] != b'_')
        };
        let val_start = start + plen;
        if !boundary_ok {
            out.push_str(&input[pos..val_start]);
            pos = val_start;
            continue;
        }
        let mut end = val_start;
        while end < bytes.len()
            && !matches!(
                bytes[end],
                b'&' | b' ' | b'\t' | b'\r' | b'\n' | b'"' | b'\'' | b')' | b']' | b'}' | b',' | b';'
            )
        {
            end += 1;
        }
        out.push_str(&input[pos..val_start]);
        if end > val_start {
            out.push_str("[REDACTED]");
            pos = end;
        } else {
            pos = val_start;
        }
    }
    out.push_str(&input[pos..]);
    out
}

fn redact_json_string_field(input: &str, field_lower: &str) -> String {
    let needle = format!("\"{field_lower}\"");
    let lower = input.to_ascii_lowercase();
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut pos = 0usize;
    while let Some(rel) = lower[pos..].find(&needle) {
        let start = pos + rel;
        let mut i = start + needle.len();
        while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b':' {
            out.push_str(&input[pos..start + needle.len()]);
            pos = start + needle.len();
            continue;
        }
        i += 1;
        while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'"' {
            out.push_str(&input[pos..i]);
            pos = i;
            continue;
        }
        let val_start = i + 1;
        let mut end = val_start;
        while end < bytes.len() {
            if bytes[end] == b'\\' && end + 1 < bytes.len() {
                end += 2;
                continue;
            }
            if bytes[end] == b'"' {
                break;
            }
            end += 1;
        }
        out.push_str(&input[pos..val_start]);
        if end < bytes.len() && end > val_start {
            out.push_str("[REDACTED]");
            pos = end;
        } else {
            pos = val_start;
        }
    }
    out.push_str(&input[pos..]);
    out
}

fn redact_prefixed_token(input: &str, prefix: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut pos = 0usize;
    while let Some(rel) = input[pos..].find(prefix) {
        let start = pos + rel;
        let boundary_ok = start == 0 || !input.as_bytes()[start - 1].is_ascii_alphanumeric();
        let after = start + prefix.len();
        let bytes = input.as_bytes();
        let mut end = after;
        while end < bytes.len() && is_token_char(bytes[end]) {
            end += 1;
        }
        // Only redact tokens long enough to be real keys/blobs (avoids clobbering prose like "sk-1")
        if boundary_ok && end - start >= 12 {
            out.push_str(&input[pos..start]);
            out.push_str("[REDACTED]");
            pos = end;
        } else {
            out.push_str(&input[pos..after]);
            pos = after;
        }
    }
    out.push_str(&input[pos..]);
    out
}

fn sanitize_log_line(msg: &str) -> String {
    let redacted = redact_sensitive(msg);
    let mut out = String::with_capacity(redacted.len());
    for ch in redacted.chars() {
        if matches!(ch, '\r' | '\n' | '\0') {
            out.push(' ');
        } else {
            out.push(ch);
        }
    }
    out
}

fn write_line(level: &str, msg: &str) {
    let lock = LOG_LOCK.get_or_init(|| Mutex::new(()));
    let Ok(_guard) = lock.lock() else {
        return;
    };

    let path = log_file_path();
    if let Ok(meta) = fs::metadata(&path) {
        if meta.len() > MAX_LOG_BYTES {
            let backup = app_data_dir().join("float-lyric.log.old");
            let _ = fs::remove_file(&backup);
            let _ = fs::rename(&path, &backup);
        }
    }

    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let ts_fmt = format_utc_timestamp(ts);
    let safe_msg = sanitize_log_line(msg);

    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "[{ts_fmt}] [{level}] {safe_msg}");
    }
}

pub fn log_info(msg: &str) {
    write_line("INFO", msg);
}

pub fn log_warn(msg: &str) {
    write_line("WARN", msg);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_logger_redacts_secrets_and_sanitizes_newlines() {
        let raw = "AI err https://user:pw@api.example.com/v1?key=AIzaSySecretKey123456&x=1\r\nBearer eyJhbGciOiJIUzI1NiJ9.abc.def sk-proj-1234567890abcdef";
        let clean = sanitize_log_line(raw);
        assert!(!clean.contains('\r') && !clean.contains('\n'));
        assert!(!clean.contains("user:pw"));
        assert!(!clean.contains("AIzaSySecretKey123456"));
        assert!(!clean.contains("eyJhbGciOiJIUzI1NiJ9"));
        assert!(!clean.contains("sk-proj-1234567890abcdef"));
        assert!(clean.contains("[REDACTED]"));

        assert_eq!(format_utc_timestamp(0), "1970-01-01 00:00:00Z");
        assert_eq!(format_utc_timestamp(1_704_067_200), "2024-01-01 00:00:00Z");
    }
}
