use crate::clock::LyricTimeMap;
use crate::providers::track_offset_key;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_SZ,
};

const MAX_TRACK_OFFSETS: usize = 500;
const MAX_QUERY_OVERRIDES: usize = 300;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiProvider {
    #[default]
    Disabled,
    Gemini,
    OpenAiCompatible,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AiConfig {
    pub provider: AiProvider,
    pub api_key: String,
    pub model: String,
    pub base_url: String,
    #[serde(default = "default_true")]
    pub auto_verify: bool,
    #[serde(default = "default_true")]
    pub send_images: bool,
}

impl Default for AiConfig {
    fn default() -> Self {
        Self {
            provider: AiProvider::Disabled,
            api_key: String::new(),
            model: "gemini-2.5-flash-lite".to_string(),
            base_url: "https://api.openai.com/v1".to_string(),
            auto_verify: true,
            send_images: true,
        }
    }
}

pub fn is_local_ai_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.starts_with("http://localhost")
        || lower.starts_with("http://127.0.0.1")
        || lower.starts_with("http://[::1]")
}

impl AiConfig {
    pub fn is_ready(&self) -> bool {
        match self.provider {
            AiProvider::Disabled => false,
            AiProvider::Gemini => !self.api_key.trim().is_empty(),
            AiProvider::OpenAiCompatible => {
                !self.base_url.trim().is_empty()
                    && (!self.api_key.trim().is_empty() || is_local_ai_url(&self.base_url))
            }
        }
    }

    pub fn effective_model(&self) -> String {
        let trimmed = self.model.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
        match self.provider {
            AiProvider::Gemini => "gemini-2.5-flash-lite".to_string(),
            AiProvider::OpenAiCompatible => {
                if is_local_ai_url(&self.base_url) {
                    "qwen2.5:3b".to_string()
                } else {
                    "gpt-4o-mini".to_string()
                }
            }
            AiProvider::Disabled => String::new(),
        }
    }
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
    /// Optional AI song identification & provider router settings (Disabled by default)
    pub ai_provider: AiProvider,
    pub ai_api_key: String,
    pub ai_model: String,
    pub ai_base_url: String,
    /// When AI is configured & ready, proactively verify new tracks upfront (AI-First) instead of rescue-only
    #[serde(default = "default_true")]
    pub ai_auto_verify: bool,
    /// Send compressed YouTube thumbnail & live video frame to Multimodal Vision AI to OCR on-screen titles
    #[serde(default = "default_true")]
    pub ai_send_images: bool,
    /// Persistent user-corrected `(title, artist)` query overrides keyed by raw track/video key
    pub track_query_overrides: HashMap<String, (String, String)>,
    pub track_query_override_order: Vec<String>,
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
            ai_provider: AiProvider::Disabled,
            ai_api_key: String::new(),
            ai_model: "gemini-2.5-flash-lite".to_string(),
            ai_base_url: "https://api.openai.com/v1".to_string(),
            ai_auto_verify: true,
            ai_send_images: true,
            track_query_overrides: HashMap::new(),
            track_query_override_order: Vec::new(),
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

    pub fn ai_config(&self) -> AiConfig {
        AiConfig {
            provider: self.ai_provider,
            api_key: self.ai_api_key.clone(),
            model: self.ai_model.clone(),
            base_url: self.ai_base_url.clone(),
            auto_verify: self.ai_auto_verify,
            send_images: self.ai_send_images,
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
        self.track_query_override_order.retain(|x| x != k);
        self.track_query_overrides.insert(k.to_string(), (t, a));
        self.track_query_override_order.push(k.to_string());
        while self.track_query_overrides.len() > MAX_QUERY_OVERRIDES {
            if let Some(oldest) = self.track_query_override_order.first().cloned() {
                self.track_query_override_order.remove(0);
                self.track_query_overrides.remove(&oldest);
            } else if let Some(first_k) = self.track_query_overrides.keys().next().cloned() {
                self.track_query_overrides.remove(&first_k);
            } else {
                break;
            }
        }
    }

    pub fn clear_track_query_override(&mut self, key: &str) {
        if key.is_empty() {
            return;
        }
        self.track_query_overrides.remove(key);
        self.track_query_override_order.retain(|x| x != key);
    }

    pub fn get_track_offset(&self, sig: &str, duration: f64) -> i32 {
        if sig.is_empty() {
            return 0;
        }
        let scoped = track_offset_key(sig, duration);
        if let Some(&v) = self.track_offsets.get(&scoped) {
            return v;
        }
        *self.track_offsets.get(sig).unwrap_or(&0)
    }

    pub fn set_track_offset(&mut self, sig: &str, duration: f64, offset_ms: i32) {
        if sig.is_empty() {
            return;
        }
        let key = track_offset_key(sig, duration);
        self.track_offset_order.retain(|k| k != &key);
        if offset_ms == 0 {
            self.track_offsets.remove(&key);
            if key != sig {
                self.track_offsets.remove(sig);
                self.track_offset_order.retain(|k| k != sig);
            }
        } else {
            self.track_offsets.insert(key.clone(), offset_ms);
            self.track_offset_order.push(key);
            while self.track_offsets.len() > MAX_TRACK_OFFSETS {
                if let Some(oldest) = self.track_offset_order.first().cloned() {
                    self.track_offset_order.remove(0);
                    self.track_offsets.remove(&oldest);
                } else if let Some(k) = self.track_offsets.keys().next().cloned() {
                    self.track_offsets.remove(&k);
                } else {
                    break;
                }
            }
        }
    }

    pub fn get_track_time_map_for(&self, video_id: &str, sig: &str, duration: f64) -> LyricTimeMap {
        let vid = video_id.trim();
        if !vid.is_empty() && !vid.starts_with("tts:") && !vid.starts_with("ytm:") {
            let key = format!("vid:{vid}");
            if let Some(m) = self.track_time_maps.get(&key) {
                return m.clone();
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
        if !vid.is_empty() && !vid.starts_with("tts:") && !vid.starts_with("ytm:") {
            let key = format!("vid:{vid}");
            self.track_time_map_order.retain(|k| k != &key);
            if map.is_identity() {
                self.track_time_maps.remove(&key);
            } else {
                self.track_time_maps.insert(key.clone(), map.clone());
                self.track_time_map_order.push(key);
                while self.track_time_maps.len() > MAX_TRACK_OFFSETS {
                    if let Some(oldest) = self.track_time_map_order.first().cloned() {
                        self.track_time_map_order.remove(0);
                        self.track_time_maps.remove(&oldest);
                    } else if let Some(k) = self.track_time_maps.keys().next().cloned() {
                        self.track_time_maps.remove(&k);
                    } else {
                        break;
                    }
                }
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
            return m.clone();
        }
        if let Some(m) = self.track_time_maps.get(sig) {
            return m.clone();
        }
        let legacy_off = self.get_track_offset(sig, duration);
        let mut map = LyricTimeMap::default();
        map.set_offset_ms(legacy_off);
        map
    }

    pub fn set_track_time_map(&mut self, sig: &str, duration: f64, map: &LyricTimeMap) {
        if sig.is_empty() {
            return;
        }
        let key = track_offset_key(sig, duration);
        self.track_time_map_order.retain(|k| k != &key);
        if map.is_identity() {
            self.track_time_maps.remove(&key);
            if key != sig {
                self.track_time_maps.remove(sig);
                self.track_time_map_order.retain(|k| k != sig);
            }
            self.set_track_offset(sig, duration, 0);
        } else {
            self.track_time_maps.insert(key.clone(), map.clone());
            self.track_time_map_order.push(key);
            while self.track_time_maps.len() > MAX_TRACK_OFFSETS {
                if let Some(oldest) = self.track_time_map_order.first().cloned() {
                    self.track_time_map_order.remove(0);
                    self.track_time_maps.remove(&oldest);
                } else if let Some(k) = self.track_time_maps.keys().next().cloned() {
                    self.track_time_maps.remove(&k);
                } else {
                    break;
                }
            }
            self.set_track_offset(sig, duration, map.offset_ms);
        }
    }
}

pub fn app_data_dir() -> PathBuf {
    let base = dirs::config_dir().unwrap_or_else(|| PathBuf::from("."));
    let dir = base.join("FloatLyric");
    let _ = fs::create_dir_all(&dir);
    dir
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

pub fn load_config() -> AppConfig {
    let path = app_data_dir().join("native_config.json");
    if let Ok(raw) = fs::read_to_string(path) {
        if let Ok(mut cfg) = serde_json::from_str::<AppConfig>(&raw) {
            // Backfill LRU order lists for configs migrated from older versions
            if cfg.track_offset_order.is_empty() && !cfg.track_offsets.is_empty() {
                cfg.track_offset_order = cfg.track_offsets.keys().cloned().collect();
            }
            if cfg.track_time_map_order.is_empty() && !cfg.track_time_maps.is_empty() {
                cfg.track_time_map_order = cfg.track_time_maps.keys().cloned().collect();
            }
            if cfg.track_query_override_order.is_empty() && !cfg.track_query_overrides.is_empty() {
                cfg.track_query_override_order =
                    cfg.track_query_overrides.keys().cloned().collect();
            }
            return cfg;
        }
    }
    AppConfig::default()
}

/// Atomically writes `native_config.json` via temporary sibling file + rename.
pub fn save_config(cfg: &AppConfig) {
    let dir = app_data_dir();
    let path = dir.join("native_config.json");
    let tmp = dir.join("native_config.json.tmp");
    if let Ok(json) = serde_json::to_string_pretty(cfg) {
        if fs::write(&tmp, json).is_ok() && fs::rename(&tmp, &path).is_err() {
            let _ = fs::copy(&tmp, &path);
            let _ = fs::remove_file(&tmp);
        }
    }
}

/// Prunes old disk cache entries (> `max_age_days` or exceeding `max_files` newest entries).
pub fn prune_disk_cache(max_age_days: u64, max_files: usize) {
    let dir = cache_dir();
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

pub fn set_autostart_enabled(enabled: bool) -> Result<(), String> {
    unsafe {
        let mut hkey = HKEY::default();
        RegOpenKeyExW(HKEY_CURRENT_USER, RUN_SUBKEY, 0, KEY_WRITE, &mut hkey)
            .ok()
            .map_err(|e| format!("RegOpenKeyExW failed: {e}"))?;

        let res = if enabled {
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
            let _ = RegDeleteValueW(hkey, RUN_VALUE);
            Ok(())
        };

        let _ = RegCloseKey(hkey);
        res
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
}
