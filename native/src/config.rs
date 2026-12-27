use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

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
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub x: i32,
    pub y: i32,
    pub has_saved_pos: bool,
    pub width: i32,
    pub height: i32,
    pub corner: String, // "bottom-right" | "bottom-left" | "top-right" | "top-left"
    pub locked: bool,
    pub always_on_top: bool,
    pub theme: ThemeId,
    pub bubble_scale: f32,
    pub float_speed: f32,
    pub orb_intensity: f32,
    pub backdrop_opacity: f32,
    pub auto_hide_when_paused: bool,
    pub show_track_header: bool,
    pub track_offsets: HashMap<String, i32>,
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
            theme: ThemeId::AuroraClassic,
            bubble_scale: 1.0,
            float_speed: 1.0,
            orb_intensity: 1.0,
            backdrop_opacity: 0.0,
            auto_hide_when_paused: true,
            show_track_header: true,
            track_offsets: HashMap::new(),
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

pub fn load_config() -> AppConfig {
    let path = app_data_dir().join("native_config.json");
    if let Ok(raw) = fs::read_to_string(path) {
        if let Ok(cfg) = serde_json::from_str::<AppConfig>(&raw) {
            return cfg;
        }
    }
    AppConfig::default()
}

pub fn save_config(cfg: &AppConfig) {
    let path = app_data_dir().join("native_config.json");
    if let Ok(json) = serde_json::to_string_pretty(cfg) {
        let _ = fs::write(path, json);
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
