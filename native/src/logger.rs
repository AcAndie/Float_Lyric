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

    // 2. Redact `Bearer <token>` (case-insensitive)
    s = redact_after_case_insensitive(&s, "bearer ", |b| {
        b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'+' | b'/' | b'=')
    });

    // 3. Redact sensitive query/assignment params (`key=`, `api_key=`, `apikey=`, `token=`, `access_token=`, `secret=`)
    for param in [
        "api_key=",
        "apikey=",
        "access_token=",
        "auth_token=",
        "token=",
        "secret=",
        "key=",
    ] {
        s = redact_param_value(&s, param);
    }

    // 4. Redact well-known secret prefixes (`sk-...`, `gsk_...`, `AIza...`, `dpapi:...`)
    for prefix in ["sk-", "gsk_", "AIza", "dpapi:"] {
        s = redact_prefixed_token(&s, prefix);
    }

    s
}

fn redact_after_case_insensitive(input: &str, marker_lower: &str, pred: fn(u8) -> bool) -> String {
    let lower = input.to_ascii_lowercase();
    let mlen = marker_lower.len();
    let mut out = String::with_capacity(input.len());
    let mut pos = 0usize;
    while let Some(rel) = lower[pos..].find(marker_lower) {
        let start = pos + rel;
        let val_start = start + mlen;
        let bytes = input.as_bytes();
        let mut end = val_start;
        while end < bytes.len() && pred(bytes[end]) {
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

fn redact_param_value(input: &str, param_lower: &str) -> String {
    let lower = input.to_ascii_lowercase();
    let plen = param_lower.len();
    let mut out = String::with_capacity(input.len());
    let mut pos = 0usize;
    while let Some(rel) = lower[pos..].find(param_lower) {
        let start = pos + rel;
        // Require boundary before param name (`?`, `&`, space, punctuation, or start of string)
        let boundary_ok = start == 0
            || !input.as_bytes()[start - 1].is_ascii_alphanumeric()
                && input.as_bytes()[start - 1] != b'_';
        let val_start = start + plen;
        if !boundary_ok {
            out.push_str(&input[pos..val_start]);
            pos = val_start;
            continue;
        }
        let bytes = input.as_bytes();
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
