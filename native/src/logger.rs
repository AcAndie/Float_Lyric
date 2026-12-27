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

    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "[{ts}] [{level}] {msg}");
    }
}

pub fn log_info(msg: &str) {
    write_line("INFO", msg);
}

pub fn log_warn(msg: &str) {
    write_line("WARN", msg);
}
