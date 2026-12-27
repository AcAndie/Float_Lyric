mod smtc;

use serde::{Deserialize, Serialize};
use smtc::{SharedSmtcState, SmtcUpdatePayload};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, WebviewUrl, WebviewWindowBuilder,
    WindowEvent,
};
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedWindowState {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    corner: String,
    locked: bool,
    always_on_top: bool,
}

impl Default for PersistedWindowState {
    fn default() -> Self {
        Self {
            x: 0,
            y: 0,
            width: 380,
            height: 230,
            corner: "bottom-right".to_string(),
            locked: false,
            always_on_top: true,
        }
    }
}

struct AppRuntimeState {
    smtc: SharedSmtcState,
    window_state: Mutex<PersistedWindowState>,
    http_client: reqwest::Client,
}

fn state_file_path(app: &AppHandle) -> Option<PathBuf> {
    let dir = app.path().app_config_dir().ok()?;
    let _ = fs::create_dir_all(&dir);
    Some(dir.join("window_state.json"))
}

fn load_window_state(app: &AppHandle) -> Option<PersistedWindowState> {
    let path = state_file_path(app)?;
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str::<PersistedWindowState>(&raw).ok()
}

fn save_window_state(app: &AppHandle, state: &PersistedWindowState) {
    if let Some(path) = state_file_path(app) {
        if let Ok(json) = serde_json::to_string_pretty(state) {
            let _ = fs::write(path, json);
        }
    }
}

fn compute_corner_position(app: &AppHandle, corner: &str, width: u32, height: u32) -> (i32, i32) {
    let margin: i32 = 20;
    if let Some(win) = app.get_webview_window("main") {
        if let Ok(Some(monitor)) = win.current_monitor().or_else(|_| win.primary_monitor()) {
            let work = monitor.work_area();
            let area_x = work.position.x;
            let area_y = work.position.y;
            let area_w = work.size.width as i32;
            let area_h = work.size.height as i32;
            let w = width as i32;
            let h = height as i32;

            return match corner {
                "top-left" => (area_x + margin, area_y + margin),
                "top-right" => (area_x + (area_w - w - margin).max(0), area_y + margin),
                "bottom-left" => (area_x + margin, area_y + (area_h - h - margin).max(0)),
                _ => (
                    area_x + (area_w - w - margin).max(0),
                    area_y + (area_h - h - margin).max(0),
                ),
            };
        }
    }
    (margin, margin)
}

fn apply_click_through(app: &AppHandle, locked: bool) -> Result<bool, String> {
    let win = app
        .get_webview_window("main")
        .ok_or_else(|| "Main window not found".to_string())?;

    win.set_ignore_cursor_events(locked)
        .map_err(|e| e.to_string())?;
    let _ = win.set_resizable(!locked);

    if let Some(runtime) = app.try_state::<AppRuntimeState>() {
        if let Ok(mut ws) = runtime.window_state.lock() {
            ws.locked = locked;
            save_window_state(app, &ws);
        }
    }

    let _ = app.emit("widget://lock-changed", locked);
    Ok(locked)
}

fn apply_snap_to_corner(app: &AppHandle, corner: &str) -> Result<(), String> {
    let win = app
        .get_webview_window("main")
        .ok_or_else(|| "Main window not found".to_string())?;
    let size = win.outer_size().unwrap_or(PhysicalSize::new(380, 230));
    let (x, y) = compute_corner_position(app, corner, size.width, size.height);
    win.set_position(PhysicalPosition::new(x, y))
        .map_err(|e| e.to_string())?;

    if let Some(runtime) = app.try_state::<AppRuntimeState>() {
        if let Ok(mut ws) = runtime.window_state.lock() {
            ws.x = x;
            ws.y = y;
            ws.width = size.width;
            ws.height = size.height;
            ws.corner = corner.to_string();
            save_window_state(app, &ws);
        }
    }
    let _ = app.emit("widget://corner-changed", corner);
    Ok(())
}

fn show_or_create_settings_window(app: &AppHandle) -> Result<(), String> {
    if let Some(existing) = app.get_webview_window("settings") {
        let _ = existing.unminimize();
        let _ = existing.show();
        let _ = existing.set_focus();
        return Ok(());
    }

    WebviewWindowBuilder::new(
        app,
        "settings",
        WebviewUrl::App("index.html?window=settings".into()),
    )
    .title("Float Lyric — Cài đặt & Lời bài hát")
    .inner_size(480.0, 620.0)
    .min_inner_size(420.0, 500.0)
    .resizable(true)
    .decorations(true)
    .center()
    .build()
    .map_err(|e| e.to_string())?;

    Ok(())
}

// ================================================================
// Tauri Commands
// ================================================================

#[tauri::command]
fn set_click_through(app: AppHandle, locked: bool) -> Result<bool, String> {
    apply_click_through(&app, locked)
}

#[tauri::command]
fn get_click_through(state: tauri::State<'_, AppRuntimeState>) -> bool {
    state
        .window_state
        .lock()
        .map(|s| s.locked)
        .unwrap_or(false)
}

#[tauri::command]
fn snap_to_corner(app: AppHandle, corner: String) -> Result<(), String> {
    apply_snap_to_corner(&app, &corner)
}

#[tauri::command]
fn set_always_on_top(app: AppHandle, enabled: bool) -> Result<(), String> {
    let win = app
        .get_webview_window("main")
        .ok_or_else(|| "Main window not found".to_string())?;
    win.set_always_on_top(enabled).map_err(|e| e.to_string())?;
    if let Some(runtime) = app.try_state::<AppRuntimeState>() {
        if let Ok(mut ws) = runtime.window_state.lock() {
            ws.always_on_top = enabled;
            save_window_state(&app, &ws);
        }
    }
    Ok(())
}

#[tauri::command]
fn set_overlay_visible(app: AppHandle, visible: bool) -> Result<(), String> {
    let win = app
        .get_webview_window("main")
        .ok_or_else(|| "Main window not found".to_string())?;
    if visible {
        win.show().map_err(|e| e.to_string())?;
    } else {
        win.hide().map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
fn open_settings_window(app: AppHandle) -> Result<(), String> {
    show_or_create_settings_window(&app)
}

#[tauri::command]
fn get_smtc_snapshot(state: tauri::State<'_, AppRuntimeState>) -> Option<SmtcUpdatePayload> {
    state.smtc.lock().ok().and_then(|g| g.clone())
}

#[tauri::command]
fn smtc_media_control(action: String) -> Result<(), String> {
    smtc::control_smtc(&action)
}

#[tauri::command]
async fn fetch_lrclib(
    state: tauri::State<'_, AppRuntimeState>,
    mode: String,
    params: HashMap<String, String>,
) -> Result<String, String> {
    let endpoint = match mode.as_str() {
        "get" => "https://lrclib.net/api/get",
        "search" => "https://lrclib.net/api/search",
        _ => return Err("Invalid LRCLIB mode".to_string()),
    };

    let res = state
        .http_client
        .get(endpoint)
        .query(&params)
        .send()
        .await
        .map_err(|e| e.to_string())?;

    if !res.status().is_success() {
        return Err(format!("LRCLIB returned HTTP {}", res.status().as_u16()));
    }

    res.text().await.map_err(|e| e.to_string())
}

#[tauri::command]
fn broadcast_settings(app: AppHandle, settings_json: String) -> Result<(), String> {
    app.emit("widget://settings-changed", settings_json)
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn broadcast_manual_lyrics(app: AppHandle, payload_json: String) -> Result<(), String> {
    app.emit("widget://manual-lyrics", payload_json)
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn broadcast_offset(app: AppHandle, payload_json: String) -> Result<(), String> {
    app.emit("widget://offset-changed", payload_json)
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn broadcast_showcase(app: AppHandle, payload_json: String) -> Result<(), String> {
    app.emit("widget://showcase-command", payload_json)
        .map_err(|e| e.to_string())
}

// ================================================================
// App Setup: Tray Icon, Global Shortcuts, Window Restore & SMTC
// ================================================================

fn setup_tray(app: &AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    let toggle_lock = MenuItem::with_id(
        app,
        "toggle_lock",
        "Khóa / Mở khóa xuyên chuột (Ctrl+Alt+L)",
        true,
        None::<&str>,
    )?;
    let toggle_visible = MenuItem::with_id(
        app,
        "toggle_visible",
        "Hiện / Ẩn khung lời nhạc (Ctrl+Alt+H)",
        true,
        None::<&str>,
    )?;

    let corner_br = MenuItem::with_id(app, "corner_br", "Góc dưới phải", true, None::<&str>)?;
    let corner_bl = MenuItem::with_id(app, "corner_bl", "Góc dưới trái", true, None::<&str>)?;
    let corner_tr = MenuItem::with_id(app, "corner_tr", "Góc trên phải", true, None::<&str>)?;
    let corner_tl = MenuItem::with_id(app, "corner_tl", "Góc trên trái", true, None::<&str>)?;
    let corner_submenu = Submenu::with_items(
        app,
        "Ghim góc màn hình",
        true,
        &[&corner_br, &corner_bl, &corner_tr, &corner_tl],
    )?;

    let open_settings = MenuItem::with_id(
        app,
        "open_settings",
        "Cài đặt & Tìm lời...",
        true,
        None::<&str>,
    )?;
    let sep = PredefinedMenuItem::separator(app)?;
    let quit = MenuItem::with_id(app, "quit", "Thoát Float Lyric", true, None::<&str>)?;

    let menu = Menu::with_items(
        app,
        &[
            &toggle_lock,
            &toggle_visible,
            &corner_submenu,
            &open_settings,
            &sep,
            &quit,
        ],
    )?;

    let mut builder = TrayIconBuilder::with_id("float-lyric-tray")
        .menu(&menu)
        .tooltip("Float Lyric — Lời nhạc nổi góc màn hình")
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "toggle_lock" => {
                let next = app
                    .try_state::<AppRuntimeState>()
                    .and_then(|s| s.window_state.lock().ok().map(|w| !w.locked))
                    .unwrap_or(true);
                let _ = apply_click_through(app, next);
            }
            "toggle_visible" => {
                if let Some(win) = app.get_webview_window("main") {
                    let vis = win.is_visible().unwrap_or(true);
                    let _ = if vis { win.hide() } else { win.show() };
                }
            }
            "corner_br" => {
                let _ = apply_snap_to_corner(app, "bottom-right");
            }
            "corner_bl" => {
                let _ = apply_snap_to_corner(app, "bottom-left");
            }
            "corner_tr" => {
                let _ = apply_snap_to_corner(app, "top-right");
            }
            "corner_tl" => {
                let _ = apply_snap_to_corner(app, "top-left");
            }
            "open_settings" => {
                let _ = show_or_create_settings_window(app);
            }
            "quit" => {
                app.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let app = tray.app_handle();
                let _ = show_or_create_settings_window(app);
            }
        });

    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }

    builder.build(app)?;
    Ok(())
}

fn setup_global_shortcuts(app: &AppHandle) {
    let lock_shortcut = Shortcut::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::KeyL);
    let hide_shortcut = Shortcut::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::KeyH);

    let _ = app.global_shortcut().on_shortcut(lock_shortcut, |app, _shortcut, event| {
        if event.state() == ShortcutState::Pressed {
            let next = app
                .try_state::<AppRuntimeState>()
                .and_then(|s| s.window_state.lock().ok().map(|w| !w.locked))
                .unwrap_or(true);
            let _ = apply_click_through(app, next);
        }
    });

    let _ = app.global_shortcut().on_shortcut(hide_shortcut, |app, _shortcut, event| {
        if event.state() == ShortcutState::Pressed {
            if let Some(win) = app.get_webview_window("main") {
                let vis = win.is_visible().unwrap_or(true);
                let _ = if vis { win.hide() } else { win.show() };
            }
        }
    });
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let http_client = reqwest::Client::builder()
        .user_agent("FloatLyric/0.1.0 (https://github.com/AcAndie/Float_Lyric)")
        .timeout(Duration::from_secs(8))
        .build()
        .expect("Failed to construct HTTP client");

    let shared_smtc: SharedSmtcState = Arc::new(Mutex::new(None));

    tauri::Builder::default()
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .manage(AppRuntimeState {
            smtc: shared_smtc.clone(),
            window_state: Mutex::new(PersistedWindowState::default()),
            http_client,
        })
        .setup(move |app| {
            let handle = app.handle().clone();

            // Restore saved window position or snap to bottom-right corner on first run
            if let Some(win) = app.get_webview_window("main") {
                if let Some(saved) = load_window_state(&handle) {
                    let w = saved.width.clamp(240, 1200);
                    let h = saved.height.clamp(140, 900);
                    let _ = win.set_size(PhysicalSize::new(w, h));
                    let _ = win.set_position(PhysicalPosition::new(saved.x, saved.y));
                    let _ = win.set_always_on_top(saved.always_on_top);
                    let _ = win.set_ignore_cursor_events(saved.locked);
                    let _ = win.set_resizable(!saved.locked);

                    if let Some(runtime) = app.try_state::<AppRuntimeState>() {
                        if let Ok(mut ws) = runtime.window_state.lock() {
                            *ws = saved;
                        }
                    }
                } else {
                    let _ = apply_snap_to_corner(&handle, "bottom-right");
                }

                // Persist position & size when user drags or resizes the unlocked corner widget
                let handle_for_events = handle.clone();
                win.on_window_event(move |event| match event {
                    WindowEvent::Moved(pos) => {
                        if let Some(runtime) = handle_for_events.try_state::<AppRuntimeState>() {
                            if let Ok(mut ws) = runtime.window_state.lock() {
                                ws.x = pos.x;
                                ws.y = pos.y;
                                save_window_state(&handle_for_events, &ws);
                            }
                        }
                    }
                    WindowEvent::Resized(size) => {
                        if size.width >= 200 && size.height >= 120 {
                            if let Some(runtime) = handle_for_events.try_state::<AppRuntimeState>() {
                                if let Ok(mut ws) = runtime.window_state.lock() {
                                    ws.width = size.width;
                                    ws.height = size.height;
                                    save_window_state(&handle_for_events, &ws);
                                }
                            }
                        }
                    }
                    _ => {}
                });
            }

            let _ = setup_tray(&handle);
            setup_global_shortcuts(&handle);
            smtc::start_smtc_watcher(handle, shared_smtc.clone());

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            set_click_through,
            get_click_through,
            snap_to_corner,
            set_always_on_top,
            set_overlay_visible,
            open_settings_window,
            get_smtc_snapshot,
            smtc_media_control,
            fetch_lrclib,
            broadcast_settings,
            broadcast_manual_lyrics,
            broadcast_offset,
            broadcast_showcase,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Float Lyric");
}
