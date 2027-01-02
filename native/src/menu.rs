use crate::config::DisplayMode;
use crate::smtc::friendly_app_label;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, PostMessageW, SetForegroundWindow,
    TrackPopupMenu, MF_CHECKED, MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, MF_UNCHECKED,
    TPM_BOTTOMALIGN, TPM_RIGHTBUTTON, WM_NULL,
};

// Slim Win32 Context / Tray menu command IDs (detailed settings live in Extension Popup)
pub const CMD_TOGGLE_LOCK: usize = 1001;
pub const CMD_TOGGLE_VISIBLE: usize = 1002;
pub const CMD_TOGGLE_PLAY: usize = 1003;
pub const CMD_TOGGLE_SHOWCASE: usize = 1004;
pub const CMD_MODE_KINETIC: usize = 1005;
pub const CMD_MODE_SCROLL: usize = 1006;
pub const CMD_MODE_KARAOKE: usize = 1007;
pub const CMD_TOGGLE_TRANSLATION: usize = 1009;
pub const CMD_CORNER_BR: usize = 1010;
pub const CMD_CORNER_BL: usize = 1011;
pub const CMD_CORNER_TR: usize = 1012;
pub const CMD_CORNER_TL: usize = 1013;
pub const CMD_OFFSET_M1000: usize = 1059;
pub const CMD_OFFSET_M100: usize = 1061;
pub const CMD_OFFSET_ZERO: usize = 1062;
pub const CMD_OFFSET_P100: usize = 1063;
pub const CMD_OFFSET_P1000: usize = 1065;
pub const CMD_REFETCH_LYRICS: usize = 1078;
pub const CMD_CLEAR_OVERRIDE: usize = 1079;
pub const CMD_OPEN_DATA_DIR: usize = 1081;
pub const CMD_REMIX_TAP_SYNC: usize = 1088;
pub const CMD_REMIX_CLEAR_ANCHORS: usize = 1089;
pub const CMD_CHECK_UPDATE: usize = 1093;
pub const CMD_OPEN_RELEASE: usize = 1094;
pub const CMD_QUIT: usize = 1099;

// Dynamic SMTC source filtering menu IDs (desktop-only, not duplicated in Popup)
pub const CMD_SMTC_AUTO: usize = 1100;
pub const CMD_SMTC_BLOCK_CURRENT: usize = 1101;
pub const CMD_SMTC_CLEAR_BLOCKED: usize = 1102;
pub const CMD_SMTC_PIN_BASE: usize = 1110;
pub const CMD_SMTC_PIN_MAX: usize = 1126;

/// Escapes `&` to `&&` so dynamic song titles or app names (`Simon & Garfunkel`, `R&B`)
/// never render as Win32 menu underline mnemonics.
fn escape_menu_ampersands(s: &str) -> String {
    s.replace('&', "&&")
}

/// Returns true when the slim Tray Menu should surface the conditional Tap-Sync / Remix
/// reset command so desktop-only users can always undo an accidental `Ctrl+Alt+T` or escape Hybrid CC.
pub fn should_show_clear_anchors(anchors_count: usize, lyric_rate: f64, is_hybrid_cc: bool) -> bool {
    anchors_count > 0 || (lyric_rate - 1.0).abs() >= 0.01 || is_hybrid_cc
}

/// Minimal owned snapshot captured from `AppState` BEFORE opening the modal Win32 popup menu.
pub struct MenuSnapshot {
    pub locked: bool,
    pub display_mode: DisplayMode,
    pub show_translation: bool,
    pub corner: String,
    pub smtc_pinned_app: Option<String>,
    pub smtc_blocked_apps: Vec<String>,
    pub visible: bool,
    pub showcase_active: bool,
    pub track_title: String,
    pub source_badge: String,
    pub current_offset_ms: i32,
    pub lyric_rate: f64,
    pub anchors_count: usize,
    pub is_hybrid_cc: bool,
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

    let lock_flags = MF_STRING | if snap.locked { MF_CHECKED } else { MF_UNCHECKED };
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

    // Submenu 1: Display Mode + Translation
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
                | if snap.display_mode == mode {
                    MF_CHECKED
                } else {
                    MF_UNCHECKED
                };
            let _ = AppendMenuW(sub, f, id, label);
        }
        let _ = AppendMenuW(sub, MF_SEPARATOR, 0, PCWSTR::null());
        let tr_f = MF_STRING
            | if snap.show_translation {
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

    // Submenu 2: Corner
    if let Ok(sub) = CreatePopupMenu() {
        let items = [
            (CMD_CORNER_BR, "bottom-right", w!("Góc dưới phải")),
            (CMD_CORNER_BL, "bottom-left", w!("Góc dưới trái")),
            (CMD_CORNER_TR, "top-right", w!("Góc trên phải")),
            (CMD_CORNER_TL, "top-left", w!("Góc trên trái")),
        ];
        for (id, key, label) in items {
            let f = MF_STRING
                | if snap.corner == key {
                    MF_CHECKED
                } else {
                    MF_UNCHECKED
                };
            let _ = AppendMenuW(sub, f, id, label);
        }
        let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, w!("Ghim góc màn hình"));
    }

    // Submenu 3: Quick Sync
    if let Ok(sub) = CreatePopupMenu() {
        let cur_label = format!(
            "Hiện tại: {}{:.2}s · Nhịp {:.2}x ({} neo)",
            if snap.current_offset_ms >= 0 { "+" } else { "" },
            snap.current_offset_ms as f64 / 1000.0,
            snap.lyric_rate,
            snap.anchors_count
        );
        let _ = AppendMenuW(sub, MF_STRING | MF_GRAYED, 0, &HSTRING::from(cur_label));
        let _ = AppendMenuW(sub, MF_STRING, CMD_OFFSET_M1000, w!("Lùi lời -1.00s"));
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
        let _ = AppendMenuW(sub, MF_STRING, CMD_OFFSET_P1000, w!("Sớm lời +1.00s"));
        let _ = AppendMenuW(sub, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(
            sub,
            MF_STRING,
            CMD_REMIX_TAP_SYNC,
            w!("Neo nhịp câu hiện tại / câu đầu  (Ctrl+Alt+T)"),
        );
        if should_show_clear_anchors(snap.anchors_count, snap.lyric_rate, snap.is_hybrid_cc) {
            let clear_lbl = if snap.is_hybrid_cc
                && snap.anchors_count == 0
                && (snap.lyric_rate - 1.0).abs() < 0.01
            {
                w!("Thoát Hybrid CC && đặt lại lời gốc")
            } else {
                w!("Xóa điểm neo && đặt lại 1.00x")
            };
            let _ = AppendMenuW(
                sub,
                MF_STRING,
                CMD_REMIX_CLEAR_ANCHORS,
                clear_lbl,
            );
        }
        let _ = AppendMenuW(
            sub,
            MF_STRING,
            CMD_REFETCH_LYRICS,
            w!("Tìm lại lời bài này (Bỏ qua cache)"),
        );
        if snap.has_manual_override || snap.source_badge.contains("Cục Bộ") {
            let _ = AppendMenuW(
                sub,
                MF_STRING,
                CMD_CLEAR_OVERRIDE,
                w!("Xóa file .lrc cục bộ của bài này"),
            );
        }
        let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, w!("Đồng bộ nhanh"));
    }

    // Submenu 4: SMTC Source Pin / Filter (desktop-only)
    if let Ok(sub) = CreatePopupMenu() {
        let auto_f = MF_STRING
            | if snap.smtc_pinned_app.is_none() {
                MF_CHECKED
            } else {
                MF_UNCHECKED
            };
        let _ = AppendMenuW(sub, auto_f, CMD_SMTC_AUTO, w!("Tự động (Tất cả ứng dụng)"));
        if !snap.menu_smtc_apps.is_empty() {
            let _ = AppendMenuW(sub, MF_SEPARATOR, 0, PCWSTR::null());
            for (i, app_id) in snap.menu_smtc_apps.iter().enumerate() {
                let is_pinned = snap
                    .smtc_pinned_app
                    .as_deref()
                    .is_some_and(|p| p.eq_ignore_ascii_case(app_id));
                let is_blocked = snap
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
        if !snap.smtc_blocked_apps.is_empty() {
            let clr_label = format!(
                "Xóa danh sách bỏ qua ({} nguồn)",
                snap.smtc_blocked_apps.len()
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

    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    let _ = AppendMenuW(
        menu,
        MF_STRING,
        CMD_OPEN_DATA_DIR,
        w!("Mở thư mục dữ liệu && nhật ký"),
    );
    let check_lbl = format!("Kiểm tra cập nhật (v{})", env!("CARGO_PKG_VERSION"));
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
    let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
    let _ = DestroyMenu(menu);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_should_show_clear_anchors_conditional_visibility() {
        assert!(!should_show_clear_anchors(0, 1.0, false));
        assert!(!should_show_clear_anchors(0, 1.005, false));
        assert!(should_show_clear_anchors(1, 1.0, false));
        assert!(should_show_clear_anchors(0, 1.20, false));
        assert!(should_show_clear_anchors(0, 0.85, false));
        assert!(should_show_clear_anchors(0, 1.0, true));
    }
}
