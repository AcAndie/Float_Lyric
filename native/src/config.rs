use crate::clock::LyricTimeMap;
use crate::logger;
use crate::providers::track_offset_key;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ,
};

const MAX_TRACK_OFFSETS: usize = 500;
const MAX_QUERY_OVERRIDES: usize = 300;

fn lru_upsert<V>(
    map: &mut HashMap<String, V>,
    order: &mut Vec<String>,
    key: String,
    val: V,
    max_len: usize,
) {
    order.retain(|k| k != &key);
    map.insert(key.clone(), val);
    order.push(key);
    while map.len() > max_len {
        if let Some(oldest) = order.first().cloned() {
            order.remove(0);
            map.remove(&oldest);
        } else if let Some(first_k) = map.keys().next().cloned() {
            map.remove(&first_k);
        } else {
            break;
        }
    }
}

pub fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DisplayMode {
    /// Signature artistic 3-zone rising kinetic words with aurora light FX
    KineticBurst,
    /// Apple-Music-like smooth vertical 3-line scroll
    SoftScroll,
    /// Compact 2-line horizontal karaoke with word-level highlight & translation
    KaraokeLine,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeId {
    AuroraClassic,
    DeepTeal,
    TwilightPrism,
}

#[derive(Debug, Clone, Copy)]
pub struct ThemePalette {
    pub orb_core: [f32; 3],
    pub orb_rgb: [f32; 3],
    pub accent_rgb: [f32; 3],
}

impl ThemeId {
    pub fn palette(self) -> ThemePalette {
        match self {
            ThemeId::AuroraClassic => ThemePalette {
                orb_core: [0.941, 0.992, 0.980],
                orb_rgb: [0.369, 0.918, 0.831],    // #5EEAD4
                accent_rgb: [0.369, 0.918, 0.831], // #5EEAD4
            },
            ThemeId::DeepTeal => ThemePalette {
                orb_core: [0.941, 0.976, 1.0],
                orb_rgb: [0.490, 0.827, 0.988],    // #7DD3FC
                accent_rgb: [0.490, 0.827, 0.988], // #7DD3FC
            },
            ThemeId::TwilightPrism => ThemePalette {
                orb_core: [0.980, 0.961, 1.0],
                orb_rgb: [0.769, 0.710, 0.992],    // #C4B5FD
                accent_rgb: [0.769, 0.710, 0.992], // #C4B5FD
            },
        }
    }

    pub fn accent_hex(self) -> &'static str {
        match self {
            ThemeId::AuroraClassic => "#5eead4",
            ThemeId::DeepTeal => "#7dd3fc",
            ThemeId::TwilightPrism => "#c4b5fd",
        }
    }
}

pub fn normalize_hex_color(raw: &str) -> Option<String> {
    let trimmed = raw.trim().strip_prefix('#').unwrap_or(raw.trim());
    if trimmed.len() != 6 || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some(format!("#{}", trimmed.to_ascii_lowercase()))
}

pub fn parse_hex_rgb(raw: &str) -> Option<[f32; 3]> {
    let norm = normalize_hex_color(raw)?;
    let hex = &norm[1..];
    let r = u8::from_str_radix(&hex[0..2], 16).ok()? as f32 / 255.0;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()? as f32 / 255.0;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()? as f32 / 255.0;
    Some([r, g, b])
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub x: i32,
    pub y: i32,
    pub has_saved_pos: bool,
    pub width: i32,
    pub height: i32,
    /// "bottom-right" | "bottom-left" | "top-right" | "top-left" | "" (custom dragged position)
    pub corner: String,
    pub locked: bool,
    pub always_on_top: bool,
    pub display_mode: DisplayMode,
    pub fx_enabled: bool,
    pub show_translation: bool,
    pub fade_on_hover_locked: bool,
    pub auto_hide_fullscreen: bool,
    pub exclude_from_capture: bool,
    /// Uses WARP software Direct2D (avoids loading iGPU vendor driver for much lower RAM, ~60 FPS cap)
    pub low_ram_mode: bool,
    pub enable_lrclib: bool,
    pub enable_amll: bool,
    pub enable_netease: bool,
    pub enable_qqmusic: bool,
    pub enable_kugou: bool,
    /// Automatically verify & align lyric timestamps using YouTube CC / Auto-ASR & multi-source consensus
    pub auto_sync_with_cc: bool,
    /// Automatically align lyric timing & vocal pacing using isolated Windows Process-Tree Loopback DSP
    #[serde(default = "default_true")]
    pub auto_sync_with_audio: bool,
    #[serde(default = "default_true")]
    pub prosody_enabled: bool,
    /// Silently check GitHub Releases 4 seconds after startup (user can disable for offline/privacy)
    #[serde(default = "default_true")]
    pub auto_check_updates: bool,
    pub theme: ThemeId,
    /// Optional custom hex accent color (`#rrggbb`) overriding `theme` when set
    pub custom_accent_color: Option<String>,
    pub bubble_scale: f32,
    pub float_speed: f32,
    pub backdrop_opacity: f32,
    pub auto_hide_when_paused: bool,
    pub show_track_header: bool,
    pub track_offsets: HashMap<String, i32>,
    /// LRU order (oldest first, most recently adjusted last) for deterministic offset pruning
    pub track_offset_order: Vec<String>,
    /// Per-track Remix/SpeedUp time-warp maps (`lyric_rate`, wide `±60s` offset, piecewise anchors)
    pub track_time_maps: HashMap<String, LyricTimeMap>,
    pub track_time_map_order: Vec<String>,
    /// Optional SMTC SourceAppUserModelId pinned by user (None = Auto)
    pub smtc_pinned_app: Option<String>,
    /// SMTC SourceAppUserModelIds ignored by user
    pub smtc_blocked_apps: Vec<String>,
    /// Persistent user-corrected `(title, artist)` query overrides keyed by raw track/video key
    pub track_query_overrides: HashMap<String, (String, String)>,
    pub track_query_override_order: Vec<String>,
    /// Verified Project 2.5 YouTube CC time maps, isolated from manual/DSP `track_time_maps`
    #[serde(default)]
    pub cc_v2_time_maps: HashMap<String, LyricTimeMap>,
    #[serde(default)]
    pub cc_v2_time_map_order: Vec<String>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            x: 0,
            y: 0,
            has_saved_pos: false,
            width: 390,
            height: 235,
            corner: "bottom-right".to_string(),
            locked: false,
            always_on_top: true,
            display_mode: DisplayMode::KineticBurst,
            fx_enabled: true,
            show_translation: true,
            fade_on_hover_locked: true,
            auto_hide_fullscreen: true,
            exclude_from_capture: false,
            low_ram_mode: true,
            enable_lrclib: true,
            enable_amll: true,
            enable_netease: true,
            enable_qqmusic: true,
            enable_kugou: true,
            auto_sync_with_cc: true,
            auto_sync_with_audio: true,
            prosody_enabled: true,
            auto_check_updates: true,
            theme: ThemeId::AuroraClassic,
            custom_accent_color: None,
            bubble_scale: 1.0,
            float_speed: 1.0,
            backdrop_opacity: 0.0,
            auto_hide_when_paused: true,
            show_track_header: true,
            track_offsets: HashMap::new(),
            track_offset_order: Vec::new(),
            track_time_maps: HashMap::new(),
            track_time_map_order: Vec::new(),
            smtc_pinned_app: None,
            smtc_blocked_apps: Vec::new(),
            track_query_overrides: HashMap::new(),
            track_query_override_order: Vec::new(),
            cc_v2_time_maps: HashMap::new(),
            cc_v2_time_map_order: Vec::new(),
        }
    }
}

impl AppConfig {
    pub fn effective_palette(&self) -> ThemePalette {
        if let Some(rgb) = self.custom_accent_color.as_deref().and_then(parse_hex_rgb) {
            return ThemePalette {
                orb_core: [
                    0.85 + rgb[0] * 0.15,
                    0.85 + rgb[1] * 0.15,
                    0.85 + rgb[2] * 0.15,
                ],
                orb_rgb: rgb,
                accent_rgb: rgb,
            };
        }
        self.theme.palette()
    }

    pub fn effective_accent_hex(&self) -> String {
        self.custom_accent_color
            .as_deref()
            .and_then(normalize_hex_color)
            .unwrap_or_else(|| self.theme.accent_hex().to_string())
    }

    pub fn provider_config(&self) -> crate::providers::ProviderConfig {
        crate::providers::ProviderConfig {
            enable_lrclib: self.enable_lrclib,
            enable_amll: self.enable_amll,
            enable_netease: self.enable_netease,
            enable_qqmusic: self.enable_qqmusic,
            enable_kugou: self.enable_kugou,
        }
    }

    pub fn get_track_query_override(&self, key: &str) -> Option<(String, String)> {
        if key.is_empty() {
            return None;
        }
        self.track_query_overrides.get(key).cloned()
    }

    pub fn set_track_query_override(&mut self, key: &str, title: String, artist: String) {
        let k = key.trim();
        let t = title.trim().to_string();
        let a = artist.trim().to_string();
        if k.is_empty() || t.is_empty() {
            return;
        }
        lru_upsert(
            &mut self.track_query_overrides,
            &mut self.track_query_override_order,
            k.to_string(),
            (t, a),
            MAX_QUERY_OVERRIDES,
        );
    }

    pub fn clear_track_query_override(&mut self, key: &str) {
        if key.is_empty() {
            return;
        }
        self.track_query_overrides.remove(key);
        self.track_query_override_order.retain(|x| x != key);
    }

    fn get_legacy_track_offset(&self, sig: &str, duration: f64) -> i32 {
        if sig.is_empty() {
            return 0;
        }
        let scoped = track_offset_key(sig, duration);
        if let Some(&v) = self.track_offsets.get(&scoped) {
            return v;
        }
        *self.track_offsets.get(sig).unwrap_or(&0)
    }

    fn clear_legacy_track_offset(&mut self, sig: &str, key: &str) {
        self.track_offsets.remove(key);
        self.track_offset_order.retain(|k| k != key);
        if key != sig {
            self.track_offsets.remove(sig);
            self.track_offset_order.retain(|k| k != sig);
        }
    }

    // Automatic YouTube maps require fresh CC verification. Legacy maps lack a fingerprint.
    // Saved AudioDsp maps are ignored when the user has turned Audio DSP auto-sync OFF.
    fn unverified_map(&self, m: &LyricTimeMap) -> LyricTimeMap {
        match m.effective_auto_sync_source() {
            crate::clock::AutoSyncSource::YoutubeCc => LyricTimeMap::default(),
            crate::clock::AutoSyncSource::AudioDsp if !self.auto_sync_with_audio => {
                LyricTimeMap::default()
            }
            _ => m.clone(),
        }
    }

    pub fn get_cc_v2_time_map(&self, key: &str) -> Option<&LyricTimeMap> {
        self.cc_v2_time_maps.get(key)
    }

    pub fn set_cc_v2_time_map(&mut self, key: &str, map: &LyricTimeMap) -> bool {
        let k = key.trim();
        if k.is_empty() {
            return false;
        }
        if map.is_identity() {
            let removed = self.cc_v2_time_maps.remove(k).is_some();
            if removed {
                self.cc_v2_time_map_order.retain(|x| x != k);
            }
            return removed;
        }
        if self.cc_v2_time_maps.get(k) == Some(map) {
            return false;
        }
        lru_upsert(
            &mut self.cc_v2_time_maps,
            &mut self.cc_v2_time_map_order,
            k.to_string(),
            map.clone(),
            200,
        );
        true
    }

    pub fn get_track_time_map_for(&self, video_id: &str, sig: &str, duration: f64) -> LyricTimeMap {
        let vid = video_id.trim();
        if !vid.is_empty() && !vid.starts_with("ytm:") {
            let key = format!("vid:{vid}");
            if let Some(m) = self.track_time_maps.get(&key) {
                return self.unverified_map(m);
            }
            return LyricTimeMap::default();
        }
        self.get_track_time_map(sig, duration)
    }

    pub fn set_track_time_map_for(
        &mut self,
        video_id: &str,
        sig: &str,
        duration: f64,
        map: &LyricTimeMap,
    ) {
        let vid = video_id.trim();
        if !vid.is_empty() && !vid.starts_with("ytm:") {
            let key = format!("vid:{vid}");
            if map.is_identity() {
                self.track_time_maps.remove(&key);
                self.track_time_map_order.retain(|k| k != &key);
            } else {
                lru_upsert(
                    &mut self.track_time_maps,
                    &mut self.track_time_map_order,
                    key,
                    map.clone(),
                    MAX_TRACK_OFFSETS,
                );
            }
            return;
        }
        self.set_track_time_map(sig, duration, map);
    }

    pub fn get_track_time_map(&self, sig: &str, duration: f64) -> LyricTimeMap {
        if sig.is_empty() {
            return LyricTimeMap::default();
        }
        let scoped = track_offset_key(sig, duration);
        if let Some(m) = self.track_time_maps.get(&scoped) {
            return self.unverified_map(m);
        }
        if let Some(m) = self.track_time_maps.get(sig) {
            return self.unverified_map(m);
        }
        // Read-only migration fallback from legacy `track_offsets` saved by older versions
        let legacy_off = self.get_legacy_track_offset(sig, duration);
        let mut map = LyricTimeMap::default();
        map.set_offset_ms(legacy_off);
        map
    }

    pub fn set_track_time_map(&mut self, sig: &str, duration: f64, map: &LyricTimeMap) {
        if sig.is_empty() {
            return;
        }
        let key = track_offset_key(sig, duration);
        if map.is_identity() {
            self.track_time_maps.remove(&key);
            self.track_time_map_order.retain(|k| k != &key);
            if key != sig {
                self.track_time_maps.remove(sig);
                self.track_time_map_order.retain(|k| k != sig);
            }
            self.clear_legacy_track_offset(sig, &key);
        } else {
            lru_upsert(
                &mut self.track_time_maps,
                &mut self.track_time_map_order,
                key,
                map.clone(),
                MAX_TRACK_OFFSETS,
            );
        }
    }
}

#[cfg(test)]
thread_local! {
    static TEST_APP_DATA_DIR: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(crate) fn with_temp_app_data_dir<R>(label: &str, f: impl FnOnce(&std::path::Path) -> R) -> R {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "float_lyric_test_{label}_{}_{}",
        std::process::id(),
        n
    ));
    let _ = fs::remove_dir_all(&dir);
    let _ = fs::create_dir_all(&dir);
    let prev = TEST_APP_DATA_DIR.with(|slot| slot.borrow_mut().replace(dir.clone()));
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(&dir)));
    TEST_APP_DATA_DIR.with(|slot| *slot.borrow_mut() = prev);
    let _ = fs::remove_dir_all(&dir);
    match res {
        Ok(val) => val,
        Err(payload) => std::panic::resume_unwind(payload),
    }
}

pub fn app_data_dir() -> PathBuf {
    #[cfg(test)]
    {
        if let Some(dir) = TEST_APP_DATA_DIR.with(|slot| slot.borrow().clone()) {
            let _ = fs::create_dir_all(&dir);
            return dir;
        }
        static TEST_FALLBACK_DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
        TEST_FALLBACK_DIR
            .get_or_init(|| {
                let dir = std::env::temp_dir()
                    .join(format!("float_lyric_test_default_{}", std::process::id()));
                let _ = fs::create_dir_all(&dir);
                dir
            })
            .clone()
    }
    #[cfg(not(test))]
    {
        static APP_DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
        APP_DIR
            .get_or_init(|| {
                let base = dirs::config_dir().unwrap_or_else(|| PathBuf::from("."));
                let dir = base.join("FloatLyric");
                let _ = fs::create_dir_all(&dir);
                dir
            })
            .clone()
    }
}

pub(crate) fn write_file_atomic(path: &std::path::Path, bytes: &[u8]) {
    let tmp = path.with_extension("json.tmp");
    if fs::write(&tmp, bytes).is_ok() && fs::rename(&tmp, path).is_err() {
        let _ = fs::remove_file(path);
        if fs::rename(&tmp, path).is_err() {
            let _ = fs::write(path, bytes);
            let _ = fs::remove_file(&tmp);
        }
    }
}

pub fn cache_dir() -> PathBuf {
    let dir = app_data_dir().join("lrc_cache");
    let _ = fs::create_dir_all(&dir);
    dir
}

pub fn overrides_dir() -> PathBuf {
    let dir = app_data_dir().join("overrides");
    let _ = fs::create_dir_all(&dir);
    dir
}

pub fn resolve_cache_dir() -> PathBuf {
    let dir = app_data_dir().join("resolve_cache");
    let _ = fs::create_dir_all(&dir);
    dir
}

pub fn dsp_word_cache_dir() -> PathBuf {
    let dir = app_data_dir().join("dsp_word_cache");
    let _ = fs::create_dir_all(&dir);
    dir
}

fn sanitize_loaded_config(cfg: &mut AppConfig) {
    if !cfg.bubble_scale.is_finite() {
        cfg.bubble_scale = 1.0;
    } else {
        cfg.bubble_scale = cfg.bubble_scale.clamp(0.70, 1.50);
    }
    if !cfg.float_speed.is_finite() {
        cfg.float_speed = 1.0;
    } else {
        cfg.float_speed = cfg.float_speed.clamp(0.55, 1.80);
    }
    if !cfg.backdrop_opacity.is_finite() {
        cfg.backdrop_opacity = 0.0;
    } else {
        cfg.backdrop_opacity = cfg.backdrop_opacity.clamp(0.0, 0.75);
    }
    if let Some(ref c) = cfg.custom_accent_color {
        cfg.custom_accent_color = normalize_hex_color(c);
    }
    for map in cfg.track_time_maps.values_mut() {
        map.lyric_rate = LyricTimeMap::sanitize_lyric_rate(map.lyric_rate);
        map.offset_ms = map
            .offset_ms
            .clamp(crate::clock::MIN_OFFSET_MS, crate::clock::MAX_OFFSET_MS);
        map.anchors.retain(|a| {
            a.media_sec.is_finite()
                && a.lyric_sec.is_finite()
                && a.media_sec >= 0.0
                && a.lyric_sec >= 0.0
        });
        map.anchors.sort_by(|a, b| a.media_sec.total_cmp(&b.media_sec));
    }
}

pub fn load_config() -> AppConfig {
    let path = app_data_dir().join("native_config.json");
    if let Ok(raw) = fs::read_to_string(&path) {
        match serde_json::from_str::<AppConfig>(&raw) {
            Ok(mut cfg) => {
                // Backfill LRU order lists for configs migrated from older versions
                if cfg.track_offset_order.is_empty() && !cfg.track_offsets.is_empty() {
                    cfg.track_offset_order = cfg.track_offsets.keys().cloned().collect();
                }
                if cfg.track_time_map_order.is_empty() && !cfg.track_time_maps.is_empty() {
                    cfg.track_time_map_order = cfg.track_time_maps.keys().cloned().collect();
                }
                if cfg.track_query_override_order.is_empty()
                    && !cfg.track_query_overrides.is_empty()
                {
                    cfg.track_query_override_order =
                        cfg.track_query_overrides.keys().cloned().collect();
                }
                sanitize_loaded_config(&mut cfg);
                return cfg;
            }
            Err(e) => {
                logger::log_warn(&format!(
                    "native_config.json parse failed ({e}); preserving backup as native_config.json.corrupt.bak"
                ));
                let bak = path.with_extension("json.corrupt.bak");
                let _ = fs::copy(&path, &bak);
            }
        }
    }
    AppConfig::default()
}

/// Atomically writes `native_config.json` via temporary sibling file + rename.
pub fn save_config(cfg: &AppConfig) {
    let dir = app_data_dir();
    let path = dir.join("native_config.json");
    let tmp = dir.join("native_config.json.tmp");
    match serde_json::to_string_pretty(cfg) {
        Ok(json) => {
            if let Err(e) = fs::write(&tmp, json) {
                logger::log_warn(&format!("Failed to write temp config: {e}"));
                return;
            }
            if let Err(e) = fs::rename(&tmp, &path) {
                if let Err(e2) = fs::copy(&tmp, &path) {
                    logger::log_warn(&format!("Failed to persist native_config.json ({e}; copy: {e2})"));
                }
                let _ = fs::remove_file(&tmp);
            }
        }
        Err(e) => logger::log_warn(&format!("Failed to serialize native_config.json: {e}")),
    }
}

fn prune_dir_entries(dir: PathBuf, max_age_days: u64, max_files: usize) {
    let Ok(entries) = fs::read_dir(&dir) else {
        return;
    };
    let max_age = Duration::from_secs(max_age_days.saturating_mul(86_400));
    let now = SystemTime::now();

    let mut kept: Vec<(PathBuf, SystemTime)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let mtime = entry
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(now);
        if now.duration_since(mtime).unwrap_or_default() > max_age {
            let _ = fs::remove_file(&path);
        } else {
            kept.push((path, mtime));
        }
    }

    if kept.len() > max_files {
        kept.sort_by_key(|(_, t)| *t);
        let drop_n = kept.len() - max_files;
        for (path, _) in kept.into_iter().take(drop_n) {
            let _ = fs::remove_file(path);
        }
    }
}

/// Prunes old `lrc_cache` entries (> `max_age_days` or exceeding `max_files` newest entries).
pub fn prune_disk_cache(max_age_days: u64, max_files: usize) {
    prune_dir_entries(cache_dir(), max_age_days, max_files);
}

/// Prunes old `resolve_cache` entries (iTunes/Deezer catalog resolution cache) to prevent unbounded growth.
pub fn prune_resolve_cache(max_age_days: u64, max_files: usize) {
    prune_dir_entries(resolve_cache_dir(), max_age_days, max_files);
}

/// Prunes old `dsp_word_cache` entries (passive DSP-learned word timings) to prevent unbounded growth.
pub fn prune_dsp_word_cache(max_age_days: u64, max_files: usize) {
    prune_dir_entries(dsp_word_cache_dir(), max_age_days, max_files);
}

pub fn fnv1a_hex(input: &str) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in input.as_bytes() {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{:016x}", hash)
}

const RUN_SUBKEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const RUN_VALUE: PCWSTR = w!("FloatLyric");

pub fn is_autostart_enabled() -> bool {
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, RUN_SUBKEY, 0, KEY_READ, &mut hkey).is_err() {
            return false;
        }
        let mut size: u32 = 0;
        let exists = RegQueryValueExW(hkey, RUN_VALUE, None, None, None, Some(&mut size)).is_ok()
            && size > 2;
        let _ = RegCloseKey(hkey);
        exists
    }
}

struct RegKeyGuard(HKEY);

impl Drop for RegKeyGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

pub fn set_autostart_enabled(enabled: bool) -> Result<(), String> {
    unsafe {
        let mut hkey = HKEY::default();
        if enabled {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                RUN_SUBKEY,
                0,
                None,
                REG_OPTION_NON_VOLATILE,
                KEY_WRITE,
                None,
                &mut hkey,
                None,
            )
            .ok()
            .map_err(|e| format!("RegCreateKeyExW failed: {e}"))?;
        } else {
            let err = RegOpenKeyExW(HKEY_CURRENT_USER, RUN_SUBKEY, 0, KEY_WRITE, &mut hkey);
            if err == ERROR_FILE_NOT_FOUND {
                return Ok(());
            }
            err.ok().map_err(|e| format!("RegOpenKeyExW failed: {e}"))?;
        }
        let _guard = RegKeyGuard(hkey);

        if enabled {
            let exe = std::env::current_exe()
                .map_err(|e| format!("current_exe failed: {e}"))?;
            let quoted = format!("\"{}\"", exe.display());
            let wide: Vec<u16> = HSTRING::from(quoted)
                .as_wide()
                .iter()
                .copied()
                .chain(std::iter::once(0u16))
                .collect();
            let bytes = std::slice::from_raw_parts(
                wide.as_ptr() as *const u8,
                wide.len() * std::mem::size_of::<u16>(),
            );
            RegSetValueExW(hkey, RUN_VALUE, 0, REG_SZ, Some(bytes))
                .ok()
                .map_err(|e| format!("RegSetValueExW failed: {e}"))
        } else {
            let err = RegDeleteValueW(hkey, RUN_VALUE);
            if err == ERROR_SUCCESS || err == ERROR_FILE_NOT_FOUND {
                Ok(())
            } else {
                Err(format!("RegDeleteValueW failed: {:?}", err))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_custom_hex_color_normalization_and_palette() {
        assert_eq!(normalize_hex_color("#FF6B9D").as_deref(), Some("#ff6b9d"));
        assert_eq!(normalize_hex_color("5eead4").as_deref(), Some("#5eead4"));
        assert_eq!(normalize_hex_color("#fff"), None);
        assert_eq!(normalize_hex_color("#zzzzzz"), None);

        let mut cfg = AppConfig::default();
        assert_eq!(cfg.effective_accent_hex(), "#5eead4");

        cfg.custom_accent_color = Some("#FF8000".to_string());
        assert_eq!(cfg.effective_accent_hex(), "#ff8000");
        let pal = cfg.effective_palette();
        assert!((pal.accent_rgb[0] - 1.0).abs() < 0.01);
        assert!((pal.accent_rgb[1] - 0.502).abs() < 0.01);
        assert!(pal.accent_rgb[2] < 0.01);
        assert!(pal.orb_core[0] >= 0.99 && pal.orb_core[2] >= 0.84);
    }

    #[test]
    fn quarantine_legacy_youtube_map_without_discarding_manual_or_dsp() {
        let mut cfg = AppConfig::default();
        let mut map = LyricTimeMap::default();
        map.set_offset_ms(3500);
        for source in [crate::clock::AutoSyncSource::None, crate::clock::AutoSyncSource::YoutubeCc, crate::clock::AutoSyncSource::AudioDsp] {
            map.set_auto_synced(source);
            cfg.set_track_time_map_for("chapter", "song", 180., &map);
            assert_eq!(cfg.get_track_time_map_for("chapter", "song", 180.).is_identity(), source == crate::clock::AutoSyncSource::YoutubeCc);
        }
    }

    #[test]
    fn test_video_scoped_time_maps_isolated_from_spotify_and_other_videos() {
        let mut cfg = AppConfig::default();
        let mut mv_map = LyricTimeMap::default();
        mv_map.set_offset_ms(-18_000);
        assert!(mv_map.is_user_customized());

        cfg.set_track_time_map_for("ytMvVid1234", "artist|song", 220.0, &mv_map);
        // Same song on Spotify (empty video_id, same 220s bucket!) MUST NOT inherit MV's -18s intro offset!
        let spotify_map = cfg.get_track_time_map_for("", "artist|song", 220.0);
        assert!(spotify_map.is_identity());

        // Different YouTube video (Official Audio, same 220s bucket!) MUST NOT inherit MV's -18s offset!
        let audio_map = cfg.get_track_time_map_for("ytAudio5678", "artist|song", 220.0);
        assert!(audio_map.is_identity());

        // Same YouTube MV video retrieves its exact saved map!
        let loaded_mv = cfg.get_track_time_map_for("ytMvVid1234", "artist|song", 220.0);
        assert_eq!(loaded_mv.offset_ms, -18_000);
    }

    #[test]
    fn test_auto_check_updates_defaults_true_and_persists_false() {
        assert!(AppConfig::default().auto_check_updates);
        let parsed_empty: AppConfig = serde_json::from_str("{}").expect("default deserialization");
        assert!(parsed_empty.auto_check_updates);
        let parsed_off: AppConfig =
            serde_json::from_str(r#"{"auto_check_updates":false}"#).expect("false deserialization");
        assert!(!parsed_off.auto_check_updates);
    }

    #[test]
    fn test_time_map_migrates_legacy_offset_without_dual_writing() {
        let mut cfg = AppConfig::default();
        cfg.track_offsets.insert("artist|legacy".into(), -1500);
        // Legacy entry is still read via get_track_time_map
        assert_eq!(cfg.get_track_time_map("artist|legacy", 200.0).offset_ms, -1500);

        // Writing a new time map does NOT dual-write into legacy `track_offsets`
        let mut tm = LyricTimeMap::default();
        tm.set_offset_ms(2500);
        cfg.set_track_time_map("artist|fresh", 200.0, &tm);
        assert!(!cfg.track_offsets.contains_key("artist|fresh"));
        assert_eq!(cfg.track_offsets.len(), 1);
        assert_eq!(cfg.get_track_time_map("artist|fresh", 200.0).offset_ms, 2500);

        // Resetting migrated track back to identity also clears the legacy key
        cfg.set_track_time_map("artist|legacy", 200.0, &LyricTimeMap::default());
        assert_eq!(cfg.get_track_time_map("artist|legacy", 200.0).offset_ms, 0);
        assert!(cfg.track_offsets.is_empty());
    }

    #[test]
    fn test_config_auto_sync_with_audio_defaults_true_for_legacy_json() {
        assert!(AppConfig::default().auto_sync_with_audio);
        let cfg: AppConfig = serde_json::from_str("{}").unwrap();
        assert!(cfg.auto_sync_with_audio);
        assert!(cfg.prosody_enabled);
        let off: AppConfig = serde_json::from_str(r#"{"auto_sync_with_audio":false}"#).unwrap();
        assert!(!off.auto_sync_with_audio);
    }

    #[test]
    fn test_dsp_word_cache_dir_and_prune_max_files() {
        assert_eq!(
            dsp_word_cache_dir().file_name().and_then(|n| n.to_str()),
            Some("dsp_word_cache")
        );
        let dir = std::env::temp_dir().join(format!(
            "float_lyric_prune_test_{}_{}",
            std::process::id(),
            now_unix_secs()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        for i in 0..5 {
            fs::write(dir.join(format!("entry_{i}.json")), b"{}").unwrap();
            std::thread::sleep(Duration::from_millis(15));
        }
        prune_dir_entries(dir.clone(), 90, 2);
        let remaining: usize = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| e.path().is_file())
            .count();
        assert_eq!(remaining, 2);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_legacy_v050_config_with_ai_dpapi_fields_loads_cleanly() {
        let legacy_json = r#"{
            "corner": "top-left",
            "bubble_scale": 1.15,
            "ai_provider": "gemini",
            "ai_api_key": "dpapi:QUFBQUFB",
            "ai_model": "gemini-2.5-flash-lite",
            "ai_base_url": "https://api.openai.com/v1",
            "ai_auto_verify": true,
            "ai_send_images": true
        }"#;
        let cfg: AppConfig =
            serde_json::from_str(legacy_json).expect("legacy v0.5.0 config must deserialize");
        assert_eq!(cfg.corner, "top-left");
        assert!((cfg.bubble_scale - 1.15).abs() < 0.001);
        let saved = serde_json::to_string(&cfg).unwrap();
        assert!(!saved.contains("ai_provider"));
        assert!(!saved.contains("ai_api_key"));
    }

    #[test]
    fn cc_v2_time_maps_isolated_from_manual_maps_and_skip_identity() {
        let mut cfg = AppConfig::default();
        let mut manual = LyricTimeMap::default();
        manual.set_offset_ms(1250);
        cfg.set_track_time_map_for("manual_vid", "artist|manual", 200.0, &manual);

        // Identity YouTube CC map must NOT mark config dirty for disk write
        let mut identity_cc = LyricTimeMap::default();
        identity_cc.set_auto_synced(crate::clock::AutoSyncSource::YoutubeCc);
        assert!(
            !cfg.set_cc_v2_time_map("cc2|vid0|0|abc|123", &identity_cc),
            "identity verified CC map must not trigger save_config"
        );

        // Writing 520 verified CC maps must NEVER evict the user's manual map in `track_time_maps`
        let mut shifted_cc = LyricTimeMap {
            offset_ms: -4500,
            ..Default::default()
        };
        shifted_cc.set_auto_synced(crate::clock::AutoSyncSource::YoutubeCc);
        for i in 0..520 {
            let key = format!("cc2|vid{i}|0|abc|{i}");
            assert!(cfg.set_cc_v2_time_map(&key, &shifted_cc));
        }
        assert_eq!(
            cfg.get_track_time_map_for("manual_vid", "artist|manual", 200.0)
                .offset_ms,
            1250,
            "YouTube CC v2 cache must never evict manual track_time_maps entries"
        );
        assert!(
            !cfg.track_time_maps.keys().any(|k| k.contains("cc2|")),
            "cc2| entries must stay out of track_time_maps"
        );
        // Second identical write must be a no-op (no extra disk write)
        assert!(!cfg.set_cc_v2_time_map("cc2|vid519|0|abc|519", &shifted_cc));
        // Cached v2 map must be readable back on exact key match
        assert_eq!(
            cfg.get_cc_v2_time_map("cc2|vid519|0|abc|519")
                .map(|m| m.offset_ms),
            Some(-4500)
        );
    }

    #[test]
    fn test_app_data_dir_isolated_from_real_appdata() {
        let real_appdata = dirs::config_dir().map(|d| d.join("FloatLyric"));
        let default_test_dir = app_data_dir();
        if let Some(ref real) = real_appdata {
            assert_ne!(
                &default_test_dir, real,
                "tests must never read/write real %APPDATA%\\FloatLyric"
            );
        }
        with_temp_app_data_dir("cfg_roundtrip", |dir| {
            assert_eq!(app_data_dir(), dir);
            let cfg = AppConfig {
                bubble_scale: 1.25,
                ..Default::default()
            };
            save_config(&cfg);
            let loaded = load_config();
            assert!((loaded.bubble_scale - 1.25).abs() < 1e-6);
            assert!(dir.join("native_config.json").exists());
        });
    }
}
