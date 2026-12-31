use crate::config::{is_autostart_enabled, AppConfig, DisplayMode, ThemeId};
use crate::smtc::friendly_app_label;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, PostMessageW, SetForegroundWindow,
    TrackPopupMenu, MF_CHECKED, MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, MF_UNCHECKED,
    TPM_BOTTOMALIGN, TPM_RIGHTBUTTON, WM_NULL,
};

// Context / Tray menu command IDs
pub const CMD_TOGGLE_LOCK: usize = 1001;
pub const CMD_TOGGLE_VISIBLE: usize = 1002;
pub const CMD_TOGGLE_PLAY: usize = 1003;
pub const CMD_TOGGLE_SHOWCASE: usize = 1004;
pub const CMD_MODE_KINETIC: usize = 1005;
pub const CMD_MODE_SCROLL: usize = 1006;
pub const CMD_MODE_KARAOKE: usize = 1007;
pub const CMD_TOGGLE_FX: usize = 1008;
pub const CMD_TOGGLE_TRANSLATION: usize = 1009;
pub const CMD_CORNER_BR: usize = 1010;
pub const CMD_CORNER_BL: usize = 1011;
pub const CMD_CORNER_TR: usize = 1012;
pub const CMD_CORNER_TL: usize = 1013;
pub const CMD_THEME_CLASSIC: usize = 1020;
pub const CMD_THEME_TEAL: usize = 1021;
pub const CMD_THEME_TWILIGHT: usize = 1022;
pub const CMD_SCALE_80: usize = 1030;
pub const CMD_SCALE_90: usize = 1031;
pub const CMD_SCALE_100: usize = 1032;
pub const CMD_SCALE_115: usize = 1033;
pub const CMD_SCALE_130: usize = 1034;
pub const CMD_SPEED_SLOW: usize = 1040;
pub const CMD_SPEED_NORM: usize = 1041;
pub const CMD_SPEED_FAST: usize = 1042;
pub const CMD_BG_0: usize = 1050;
pub const CMD_BG_20: usize = 1051;
pub const CMD_BG_40: usize = 1052;
pub const CMD_OFFSET_M5000: usize = 1058;
pub const CMD_OFFSET_M1000: usize = 1059;
pub const CMD_OFFSET_M250: usize = 1060;
pub const CMD_OFFSET_M100: usize = 1061;
pub const CMD_OFFSET_ZERO: usize = 1062;
pub const CMD_OFFSET_P100: usize = 1063;
pub const CMD_OFFSET_P250: usize = 1064;
pub const CMD_OFFSET_P1000: usize = 1065;
pub const CMD_OFFSET_P5000: usize = 1066;
pub const CMD_REMIX_RATE_085: usize = 1067;
pub const CMD_REMIX_RATE_100: usize = 1068;
pub const CMD_REMIX_RATE_120: usize = 1069;
pub const CMD_TOGGLE_AUTOHIDE: usize = 1070;
pub const CMD_TOGGLE_HEADER: usize = 1071;
pub const CMD_TOGGLE_TOPMOST: usize = 1072;
pub const CMD_TOGGLE_AUTOSTART: usize = 1073;
pub const CMD_TOGGLE_FULLSCREEN_HIDE: usize = 1074;
pub const CMD_TOGGLE_HOVER_FADE: usize = 1075;
pub const CMD_TOGGLE_EXCLUDE_CAPTURE: usize = 1076;
pub const CMD_TOGGLE_LOW_RAM: usize = 1077;
pub const CMD_REFETCH_LYRICS: usize = 1078;
pub const CMD_CLEAR_OVERRIDE: usize = 1079;
pub const CMD_CLEAR_CACHE: usize = 1080;
pub const CMD_OPEN_DATA_DIR: usize = 1081;
pub const CMD_PROV_AMLL: usize = 1082;
pub const CMD_PROV_LRCLIB: usize = 1083;
pub const CMD_PROV_NETEASE: usize = 1084;
pub const CMD_PROV_KUGOU: usize = 1085;
pub const CMD_PROV_QQMUSIC: usize = 1086;
pub const CMD_REMIX_RATE_125: usize = 1087;
pub const CMD_REMIX_TAP_SYNC: usize = 1088;
pub const CMD_REMIX_CLEAR_ANCHORS: usize = 1089;
pub const CMD_REMIX_SAVE_LRC: usize = 1090;
pub const CMD_TOGGLE_AUTO_SYNC_CC: usize = 1091;
pub const CMD_RESYNC_CC: usize = 1092;
pub const CMD_CHECK_UPDATE: usize = 1093;
pub const CMD_OPEN_RELEASE: usize = 1094;
pub const CMD_TOGGLE_AUTO_CHECK_UPDATES: usize = 1095;
pub const CMD_TOGGLE_AUTO_SYNC_AUDIO: usize = 1096;
pub const CMD_QUIT: usize = 1099;

/// Escapes `&` to `&&` so dynamic song titles or app names (`Simon & Garfunkel`, `R&B`)
/// never render as Win32 menu underline mnemonics.
fn escape_menu_ampersands(s: &str) -> String {
    s.replace('&', "&&")
}

// Dynamic SMTC source filtering menu IDs
pub const CMD_SMTC_AUTO: usize = 1100;
pub const CMD_SMTC_BLOCK_CURRENT: usize = 1101;
pub const CMD_SMTC_CLEAR_BLOCKED: usize = 1102;
pub const CMD_SMTC_PIN_BASE: usize = 1110;
pub const CMD_SMTC_PIN_MAX: usize = 1126;

/// Owned snapshot captured from `AppState` BEFORE opening the modal Win32 popup menu.
/// Releasing the `RefCell` borrow before `TrackPopupMenu` prevents re-entrancy panics
/// when `WM_WAKE_EVENT` / `WM_COMMAND` arrive during the menu's nested message loop!
pub struct MenuSnapshot {
    pub cfg: AppConfig,
    pub visible: bool,
    pub showcase_active: bool,
    pub track_title: String,
    pub source_badge: String,
    pub current_offset_ms: i32,
    pub lyric_rate: f64,
    pub anchors_count: usize,
    pub has_manual_override: bool,
    pub current_smtc_app_id: String,
    pub menu_smtc_apps: Vec<String>,
    pub update_latest_version: Option<String>,
}

pub unsafe fn show_popup_menu(hwnd: HWND, snap: &MenuSnapshot) {
    let Ok(menu) = CreatePopupMenu() else { return };

    let status_line = if snap.track_title.is_empty() {
        "Float Lyric · Chưa phát nhạc".to_string()
    } else {
        format!(
            "{} [{}]",
            escape_menu_ampersands(&snap.track_title.chars().take(30).collect::<String>()),
            escape_menu_ampersands(if snap.source_badge.is_empty() {
                "SMTC"
            } else {
                &snap.source_badge
            })
        )
    };
    let _ = AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, &HSTRING::from(status_line));
    if let Some(ref latest) = snap.update_latest_version {
        let up_lbl = format!("⬆ Có bản mới v{latest} — Mở trang tải");
        let _ = AppendMenuW(menu, MF_STRING, CMD_OPEN_RELEASE, &HSTRING::from(up_lbl));
    }
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());

    let lock_flags = MF_STRING | if snap.cfg.locked { MF_CHECKED } else { MF_UNCHECKED };
    let _ = AppendMenuW(
        menu,
        lock_flags,
        CMD_TOGGLE_LOCK,
        w!("Khóa xuyên chuột && Ẩn khung  (Ctrl+Alt+L)"),
    );

    let vis_flags = MF_STRING | if snap.visible { MF_CHECKED } else { MF_UNCHECKED };
    let _ = AppendMenuW(
        menu,
        vis_flags,
        CMD_TOGGLE_VISIBLE,
        w!("Hiện khung lời nhạc  (Ctrl+Alt+H)"),
    );

    let _ = AppendMenuW(menu, MF_STRING, CMD_TOGGLE_PLAY, w!("Phát / Tạm dừng nhạc"));

    let demo_flags = MF_STRING
        | if snap.showcase_active {
            MF_CHECKED
        } else {
            MF_UNCHECKED
        };
    let _ = AppendMenuW(
        menu,
        demo_flags,
        CMD_TOGGLE_SHOWCASE,
        w!("Chạy thử hiệu ứng lời nhạc"),
    );

    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());

    // Submenu: Display Mode
    if let Ok(sub) = CreatePopupMenu() {
        let items = [
            (
                CMD_MODE_KINETIC,
                DisplayMode::KineticBurst,
                w!("Bắn chữ nghệ thuật (Mặc định)"),
            ),
            (
                CMD_MODE_SCROLL,
                DisplayMode::SoftScroll,
                w!("Cuộn câu êm (3 dòng kiểu Apple Music)"),
            ),
            (
                CMD_MODE_KARAOKE,
                DisplayMode::KaraokeLine,
                w!("Karaoke 2 dòng gọn (Kèm dòng dịch)"),
            ),
        ];
        for (id, mode, label) in items {
            let f = MF_STRING
                | if snap.cfg.display_mode == mode {
                    MF_CHECKED
                } else {
                    MF_UNCHECKED
                };
            let _ = AppendMenuW(sub, f, id, label);
        }
        let _ = AppendMenuW(sub, MF_SEPARATOR, 0, PCWSTR::null());
        if snap.cfg.display_mode == DisplayMode::KineticBurst {
            let fx_f = MF_STRING
                | if snap.cfg.fx_enabled {
                    MF_CHECKED
                } else {
                    MF_UNCHECKED
                };
            let _ = AppendMenuW(sub, fx_f, CMD_TOGGLE_FX, w!("Hiệu ứng hạt sáng && tia lửa"));
        }
        let tr_f = MF_STRING
            | if snap.cfg.show_translation {
                MF_CHECKED
            } else {
                MF_UNCHECKED
            };
        let _ = AppendMenuW(
            sub,
            tr_f,
            CMD_TOGGLE_TRANSLATION,
            w!("Hiện dòng dịch / phiên âm (Song ngữ)"),
        );
        let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, w!("Kiểu hiển thị lời"));
    }

    // Submenu: Corner
    if let Ok(sub) = CreatePopupMenu() {
        let items = [
            (CMD_CORNER_BR, "bottom-right", w!("Góc dưới phải")),
            (CMD_CORNER_BL, "bottom-left", w!("Góc dưới trái")),
            (CMD_CORNER_TR, "top-right", w!("Góc trên phải")),
            (CMD_CORNER_TL, "top-left", w!("Góc trên trái")),
        ];
        for (id, key, label) in items {
            let f = MF_STRING
                | if snap.cfg.corner == key {
                    MF_CHECKED
                } else {
                    MF_UNCHECKED
                };
            let _ = AppendMenuW(sub, f, id, label);
        }
        let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, w!("Ghim góc màn hình"));
    }

    // Submenu: Theme
    if let Ok(sub) = CreatePopupMenu() {
        let items = [
            (
                CMD_THEME_CLASSIC,
                ThemeId::AuroraClassic,
                w!("Bắc Cực Quang (Xanh ngọc)"),
            ),
            (
                CMD_THEME_TEAL,
                ThemeId::DeepTeal,
                w!("Lam Ngọc Sâu (Xanh băng)"),
            ),
            (
                CMD_THEME_TWILIGHT,
                ThemeId::TwilightPrism,
                w!("Hoàng Hôn Cực Quang (Tím)"),
            ),
        ];
        for (id, tid, label) in items {
            let f = MF_STRING
                | if snap.cfg.custom_accent_color.is_none() && snap.cfg.theme == tid {
                    MF_CHECKED
                } else {
                    MF_UNCHECKED
                };
            let _ = AppendMenuW(sub, f, id, label);
        }
        if let Some(ref hex) = snap.cfg.custom_accent_color {
            let _ = AppendMenuW(sub, MF_SEPARATOR, 0, PCWSTR::null());
            let custom_lbl = format!("Màu tùy chỉnh ({hex})");
            let _ = AppendMenuW(
                sub,
                MF_STRING | MF_GRAYED | MF_CHECKED,
                0,
                &HSTRING::from(custom_lbl),
            );
        }
        let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, w!("Màu ánh sáng"));
    }

    // Submenu: Font Scale
    if let Ok(sub) = CreatePopupMenu() {
        let items = [
            (CMD_SCALE_80, 0.80f32, w!("Nhỏ (80%)")),
            (CMD_SCALE_90, 0.90, w!("Gọn (90%)")),
            (CMD_SCALE_100, 1.00, w!("Chuẩn (100%)")),
            (CMD_SCALE_115, 1.15, w!("Lớn (115%)")),
            (CMD_SCALE_130, 1.30, w!("Rất lớn (130%)")),
        ];
        for (id, val, label) in items {
            let f = MF_STRING
                | if (snap.cfg.bubble_scale - val).abs() < 0.03 {
                    MF_CHECKED
                } else {
                    MF_UNCHECKED
                };
            let _ = AppendMenuW(sub, f, id, label);
        }
        let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, w!("Cỡ chữ lời nhạc"));
    }

    // Submenu: Float Speed (contextually relevant only in KineticBurst mode!)
    if snap.cfg.display_mode == DisplayMode::KineticBurst {
        if let Ok(sub) = CreatePopupMenu() {
            let items = [
                (CMD_SPEED_SLOW, 0.75f32, w!("Chậm (0.75x)")),
                (CMD_SPEED_NORM, 1.00, w!("Vừa (1.0x)")),
                (CMD_SPEED_FAST, 1.30, w!("Nhanh (1.3x)")),
            ];
            for (id, val, label) in items {
                let f = MF_STRING
                    | if (snap.cfg.float_speed - val).abs() < 0.05 {
                        MF_CHECKED
                    } else {
                        MF_UNCHECKED
                    };
                let _ = AppendMenuW(sub, f, id, label);
            }
            let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, w!("Tốc độ bay lên"));
        }
    }

    // Submenu: Backdrop
    if let Ok(sub) = CreatePopupMenu() {
        let items = [
            (CMD_BG_0, 0.0f32, w!("Ẩn nền hoàn toàn (Chỉ hiện chữ)")),
            (CMD_BG_20, 0.20, w!("Nền mờ nhẹ (20%)")),
            (CMD_BG_40, 0.40, w!("Nền mờ vừa (40%)")),
        ];
        for (id, val, label) in items {
            let f = MF_STRING
                | if (snap.cfg.backdrop_opacity - val).abs() < 0.05 {
                    MF_CHECKED
                } else {
                    MF_UNCHECKED
                };
            let _ = AppendMenuW(sub, f, id, label);
        }
        let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, w!("Nền khung lời"));
    }

    // Submenu: Sync Offset & Remix Tempo/Tap-Sync (±60s, lyric_rate, 2-point anchor)
    if let Ok(sub) = CreatePopupMenu() {
        let cur_label = format!(
            "Hiện tại: {}{:.2}s · Nhịp {:.2}x ({} neo)",
            if snap.current_offset_ms >= 0 { "+" } else { "" },
            snap.current_offset_ms as f64 / 1000.0,
            snap.lyric_rate,
            snap.anchors_count
        );
        let _ = AppendMenuW(sub, MF_STRING | MF_GRAYED, 0, &HSTRING::from(cur_label));
        let _ = AppendMenuW(sub, MF_STRING, CMD_OFFSET_M5000, w!("Lùi lời -5.00s (Intro MV/DJ)"));
        let _ = AppendMenuW(sub, MF_STRING, CMD_OFFSET_M1000, w!("Lùi lời -1.00s"));
        let _ = AppendMenuW(sub, MF_STRING, CMD_OFFSET_M250, w!("Lùi lời -0.25s"));
        let _ = AppendMenuW(
            sub,
            MF_STRING,
            CMD_OFFSET_M100,
            w!("Lùi lời -0.10s  (Ctrl+Alt+[)"),
        );
        let _ = AppendMenuW(sub, MF_STRING, CMD_OFFSET_ZERO, w!("Đặt bù trễ về 0.00s"));
        let _ = AppendMenuW(
            sub,
            MF_STRING,
            CMD_OFFSET_P100,
            w!("Sớm lời +0.10s  (Ctrl+Alt+])"),
        );
        let _ = AppendMenuW(sub, MF_STRING, CMD_OFFSET_P250, w!("Sớm lời +0.25s"));
        let _ = AppendMenuW(sub, MF_STRING, CMD_OFFSET_P1000, w!("Sớm lời +1.00s"));
        let _ = AppendMenuW(sub, MF_STRING, CMD_OFFSET_P5000, w!("Sớm lời +5.00s"));
        let _ = AppendMenuW(sub, MF_SEPARATOR, 0, PCWSTR::null());
        let rate_items = [
            (CMD_REMIX_RATE_085, 0.85f64, w!("Nhịp lời: Slowed (0.85x)")),
            (CMD_REMIX_RATE_100, 1.00, w!("Nhịp lời: Chuẩn (1.00x)")),
            (CMD_REMIX_RATE_120, 1.20, w!("Nhịp lời: Speed Up (1.20x)")),
            (CMD_REMIX_RATE_125, 1.25, w!("Nhịp lời: Nightcore (1.25x)")),
        ];
        for (id, val, label) in rate_items {
            let f = MF_STRING
                | if (snap.lyric_rate - val).abs() < 0.02 {
                    MF_CHECKED
                } else {
                    MF_UNCHECKED
                };
            let _ = AppendMenuW(sub, f, id, label);
        }
        let _ = AppendMenuW(sub, MF_SEPARATOR, 0, PCWSTR::null());
        let cc_sync_f = MF_STRING
            | if snap.cfg.auto_sync_with_cc {
                MF_CHECKED
            } else {
                MF_UNCHECKED
            };
        let _ = AppendMenuW(
            sub,
            cc_sync_f,
            CMD_TOGGLE_AUTO_SYNC_CC,
            w!("Tự đồng bộ nhịp bằng YouTube CC"),
        );
        let audio_sync_f = MF_STRING
            | if snap.cfg.auto_sync_with_audio {
                MF_CHECKED
            } else {
                MF_UNCHECKED
            };
        let _ = AppendMenuW(
            sub,
            audio_sync_f,
            CMD_TOGGLE_AUTO_SYNC_AUDIO,
            w!("Tự đồng bộ nhịp bằng giọng hát (Audio DSP)"),
        );
        let _ = AppendMenuW(
            sub,
            MF_STRING,
            CMD_RESYNC_CC,
            w!("Tự căn giờ lại (YouTube CC)"),
        );
        let _ = AppendMenuW(sub, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(
            sub,
            MF_STRING,
            CMD_REMIX_TAP_SYNC,
            w!("Neo nhịp câu hiện tại / câu đầu  (Ctrl+Alt+T)"),
        );
        if snap.anchors_count > 0 || (snap.lyric_rate - 1.0).abs() >= 0.01 {
            let _ = AppendMenuW(
                sub,
                MF_STRING,
                CMD_REMIX_SAVE_LRC,
                w!("Lưu bản căn chỉnh Remix thành .lrc cố định"),
            );
            let _ = AppendMenuW(
                sub,
                MF_STRING,
                CMD_REMIX_CLEAR_ANCHORS,
                w!("Xóa điểm neo && đặt lại nhịp 1.00x"),
            );
        }
        let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, w!("Đồng bộ && Remix bài này"));
    }

    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());

    // Submenu: SMTC Source Pin / Filter
    if let Ok(sub) = CreatePopupMenu() {
        let auto_f = MF_STRING
            | if snap.cfg.smtc_pinned_app.is_none() {
                MF_CHECKED
            } else {
                MF_UNCHECKED
            };
        let _ = AppendMenuW(sub, auto_f, CMD_SMTC_AUTO, w!("Tự động (Tất cả ứng dụng)"));
        if !snap.menu_smtc_apps.is_empty() {
            let _ = AppendMenuW(sub, MF_SEPARATOR, 0, PCWSTR::null());
            for (i, app_id) in snap.menu_smtc_apps.iter().enumerate() {
                let is_pinned = snap
                    .cfg
                    .smtc_pinned_app
                    .as_deref()
                    .is_some_and(|p| p.eq_ignore_ascii_case(app_id));
                let is_blocked = snap
                    .cfg
                    .smtc_blocked_apps
                    .iter()
                    .any(|b| b.eq_ignore_ascii_case(app_id));
                let app_lbl = escape_menu_ampersands(&friendly_app_label(app_id));
                let label = if is_blocked {
                    format!("Ghim: {app_lbl} (đang bỏ qua)")
                } else {
                    format!("Ghim: {app_lbl}")
                };
                let f = MF_STRING | if is_pinned { MF_CHECKED } else { MF_UNCHECKED };
                let _ = AppendMenuW(sub, f, CMD_SMTC_PIN_BASE + i, &HSTRING::from(label));
            }
        }
        let _ = AppendMenuW(sub, MF_SEPARATOR, 0, PCWSTR::null());
        if !snap.current_smtc_app_id.is_empty() {
            let blk_label = format!(
                "Bỏ qua nguồn hiện tại ({})",
                escape_menu_ampersands(&friendly_app_label(&snap.current_smtc_app_id))
            );
            let _ = AppendMenuW(
                sub,
                MF_STRING,
                CMD_SMTC_BLOCK_CURRENT,
                &HSTRING::from(blk_label),
            );
        }
        if !snap.cfg.smtc_blocked_apps.is_empty() {
            let clr_label = format!(
                "Xóa danh sách bỏ qua ({} nguồn)",
                snap.cfg.smtc_blocked_apps.len()
            );
            let _ = AppendMenuW(
                sub,
                MF_STRING,
                CMD_SMTC_CLEAR_BLOCKED,
                &HSTRING::from(clr_label),
            );
        }
        let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, w!("Nguồn nhạc SMTC"));
    }

    // Submenu: Online Lyrics Providers
    if let Ok(sub) = CreatePopupMenu() {
        let items = [
            (
                CMD_PROV_AMLL,
                snap.cfg.enable_amll,
                w!("AMLL TTML (Karaoke từng chữ CC0)"),
            ),
            (
                CMD_PROV_LRCLIB,
                snap.cfg.enable_lrclib,
                w!("LRCLIB (Cộng đồng chuẩn)"),
            ),
            (
                CMD_PROV_QQMUSIC,
                snap.cfg.enable_qqmusic,
                w!("QQ Music (LRC + Dịch)"),
            ),
            (
                CMD_PROV_NETEASE,
                snap.cfg.enable_netease,
                w!("NetEase (YRC từng chữ + Dịch/Romaji)"),
            ),
            (
                CMD_PROV_KUGOU,
                snap.cfg.enable_kugou,
                w!("Kugou (KRC từng chữ + Dịch)"),
            ),
        ];
        for (id, on, label) in items {
            let f = MF_STRING | if on { MF_CHECKED } else { MF_UNCHECKED };
            let _ = AppendMenuW(sub, f, id, label);
        }
        let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, w!("Nguồn lời trực tuyến"));
    }

    // Submenu: Overlay Behavior (keeps root menu clean & scannable!)
    if let Ok(sub) = CreatePopupMenu() {
        let items = [
            (
                CMD_TOGGLE_AUTOHIDE,
                snap.cfg.auto_hide_when_paused,
                w!("Tự mờ ẩn khi tạm dừng"),
            ),
            (
                CMD_TOGGLE_HOVER_FADE,
                snap.cfg.fade_on_hover_locked,
                w!("Làm mờ chữ khi rê chuột qua (lúc khóa)"),
            ),
            (
                CMD_TOGGLE_HEADER,
                snap.cfg.show_track_header,
                w!("Hiện tên bài hát mờ ở đáy"),
            ),
            (
                CMD_TOGGLE_TOPMOST,
                snap.cfg.always_on_top,
                w!("Luôn nổi trên cùng"),
            ),
            (
                CMD_TOGGLE_FULLSCREEN_HIDE,
                snap.cfg.auto_hide_fullscreen,
                w!("Tự ẩn khi Fullscreen (Game / Video)"),
            ),
            (
                CMD_TOGGLE_EXCLUDE_CAPTURE,
                snap.cfg.exclude_from_capture,
                w!("Ẩn khỏi chia sẻ && quay màn hình (OBS/Zoom)"),
            ),
            (
                CMD_TOGGLE_LOW_RAM,
                snap.cfg.low_ram_mode,
                w!("Tiết kiệm RAM (Render CPU/WARP, không nạp driver GPU)"),
            ),
            (
                CMD_TOGGLE_AUTOSTART,
                is_autostart_enabled(),
                w!("Khởi động cùng Windows"),
            ),
            (
                CMD_TOGGLE_AUTO_CHECK_UPDATES,
                snap.cfg.auto_check_updates,
                w!("Tự kiểm tra cập nhật khi mở app"),
            ),
        ];
        for (id, on, label) in items {
            let f = MF_STRING | if on { MF_CHECKED } else { MF_UNCHECKED };
            let _ = AppendMenuW(sub, f, id, label);
        }
        let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, w!("Hành vi && Hệ thống"));
    }

    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    let _ = AppendMenuW(
        menu,
        MF_STRING,
        CMD_REFETCH_LYRICS,
        w!("Tìm lại lời bài này (Bỏ qua cache)"),
    );
    if snap.has_manual_override || snap.source_badge.contains("Cục Bộ") {
        let _ = AppendMenuW(
            menu,
            MF_STRING,
            CMD_CLEAR_OVERRIDE,
            w!("Xóa file .lrc đã gán cho bài này"),
        );
    }
    let _ = AppendMenuW(
        menu,
        MF_STRING,
        CMD_CLEAR_CACHE,
        w!("Xóa toàn bộ bộ nhớ đệm lời"),
    );
    let _ = AppendMenuW(
        menu,
        MF_STRING,
        CMD_OPEN_DATA_DIR,
        w!("Mở thư mục dữ liệu && nhật ký lỗi"),
    );
    let check_lbl = format!(
        "Kiểm tra cập nhật mới (v{})",
        env!("CARGO_PKG_VERSION")
    );
    let _ = AppendMenuW(
        menu,
        MF_STRING,
        CMD_CHECK_UPDATE,
        &HSTRING::from(check_lbl),
    );
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    let _ = AppendMenuW(menu, MF_STRING, CMD_QUIT, w!("Thoát Float Lyric"));

    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    let _ = SetForegroundWindow(hwnd);
    let _ = TrackPopupMenu(
        menu,
        TPM_BOTTOMALIGN | TPM_RIGHTBUTTON,
        pt.x,
        pt.y,
        0,
        hwnd,
        None,
    );
    // MSDN tray menu spec: post WM_NULL so clicking outside dismisses cleanly on next open
    let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
    let _ = DestroyMenu(menu);
}
