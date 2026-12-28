#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod align;
mod bridge_http;
mod clock;
mod config;
mod logger;
mod lrc;
mod lyrics;
mod menu;
mod providers;
mod renderer;
mod smtc;
mod state;
mod updater;
mod window;

use bridge_http::{BridgeControlRequest, DiagnosticsResponse, ExtensionMediaPacket};
use clock::{LyricTimeMap, MediaClock};
use config::{load_config, prune_disk_cache};
use lyrics::LyricsFetcher;
use providers::metadata::TrackContext;
use providers::VersionKind;
use renderer::Direct2DRenderer;
use smtc::SmtcSnapshot;
use state::{AppState, LyricsReadyMsg};
use updater::{UpdateEvent, UpdateStatus};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::unbounded_channel;
use window::{
    add_tray_icon, apply_display_affinity, clamp_to_visible_monitor, compute_corner_pos, wnd_proc,
    VsyncPacer, WakeSender, APP_STATE, HK_OFFSET_MINUS, HK_OFFSET_PLUS, HK_TAP_SYNC,
    HK_TOGGLE_LOCK, HK_TOGGLE_VISIBLE, MAX_WIN_H, MAX_WIN_W, MIN_WIN_H, MIN_WIN_W,
    TASKBAR_CREATED_MSG, WM_SHOW_EXISTING,
};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HINSTANCE, HWND, LPARAM, WPARAM,
};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{
    GetDpiForWindow, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
};
use windows::Win32::UI::Shell::DragAcceptFiles;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DispatchMessageW, FindWindowW, GetMessageW, LoadCursorW, PostMessageW,
    RegisterClassExW, RegisterWindowMessageW, ShowWindow, TranslateMessage, CS_HREDRAW, CS_VREDRAW,
    IDC_ARROW, MSG, SW_SHOWNOACTIVATE, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    WS_VISIBLE,
};

fn main() -> windows::core::Result<()> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);

        updater::cleanup_old_exe_on_startup();

        let class_name = w!("FloatLyricNativeD2DWindow");

        // Single-instance guard with `--relaunch` handoff retry so self-updates restart cleanly!
        let is_relaunch = std::env::args().any(|a| a == "--relaunch");
        let max_attempts = if is_relaunch { 45 } else { 1 };
        let mut instance_mutex = None;
        for attempt in 0..max_attempts {
            let h = CreateMutexW(None, false, w!("Local\\FloatLyricSingleInstanceMutex"));
            if GetLastError() == ERROR_ALREADY_EXISTS {
                if let Ok(handle) = h {
                    let _ = CloseHandle(handle);
                }
                if attempt + 1 < max_attempts {
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                }
                if let Ok(existing) = FindWindowW(class_name, PCWSTR::null()) {
                    let _ = PostMessageW(existing, WM_SHOW_EXISTING, WPARAM(0), LPARAM(0));
                }
                return Ok(());
            }
            instance_mutex = h.ok();
            break;
        }

        TASKBAR_CREATED_MSG.store(
            RegisterWindowMessageW(w!("TaskbarCreated")),
            Ordering::Relaxed,
        );

        let hinstance: HINSTANCE = GetModuleHandleW(None)?.into();

        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinstance,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: class_name,
            ..Default::default()
        };
        RegisterClassExW(&wc);

        let mut cfg = load_config();
        cfg.width = cfg.width.clamp(MIN_WIN_W, MAX_WIN_W);
        cfg.height = cfg.height.clamp(MIN_WIN_H, MAX_WIN_H);
        if !cfg.has_saved_pos {
            let (x, y) = compute_corner_pos(None, &cfg.corner, cfg.width, cfg.height);
            cfg.x = x;
            cfg.y = y;
        } else {
            let (cx, cy) = clamp_to_visible_monitor(cfg.x, cfg.y, cfg.width, cfg.height);
            cfg.x = cx;
            cfg.y = cy;
        }

        let mut ex_style = WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP;
        if cfg.always_on_top {
            ex_style |= WS_EX_TOPMOST;
        }
        if cfg.locked {
            ex_style |= WS_EX_TRANSPARENT | WS_EX_LAYERED | WS_EX_NOACTIVATE;
        }

        let hwnd = CreateWindowExW(
            ex_style,
            class_name,
            w!("Float Lyric"),
            WS_POPUP | WS_VISIBLE,
            cfg.x,
            cfg.y,
            cfg.width,
            cfg.height,
            None,
            None,
            hinstance,
            None,
        )?;

        if cfg.exclude_from_capture {
            apply_display_affinity(hwnd, true);
        }

        DragAcceptFiles(hwnd, true);
        add_tray_icon(hwnd, hinstance);

        // Register Global Hotkeys and notify user on conflicts
        let mods = HOT_KEY_MODIFIERS(MOD_CONTROL.0 | MOD_ALT.0 | MOD_NOREPEAT.0);
        let mut failed_hotkeys: Vec<&str> = Vec::new();
        for (id, vk, label) in [
            (HK_TOGGLE_LOCK, 'L' as u32, "Ctrl+Alt+L"),
            (HK_TOGGLE_VISIBLE, 'H' as u32, "Ctrl+Alt+H"),
            (HK_OFFSET_MINUS, 0xDB, "Ctrl+Alt+["),
            (HK_OFFSET_PLUS, 0xDD, "Ctrl+Alt+]"),
            (HK_TAP_SYNC, 'T' as u32, "Ctrl+Alt+T"),
        ] {
            if RegisterHotKey(hwnd, id, mods, vk).is_err() {
                logger::log_warn(&format!("Failed to register global hotkey {label}"));
                failed_hotkeys.push(label);
            }
        }

        let dpi = GetDpiForWindow(hwnd) as f32;
        let renderer = Direct2DRenderer::new(
            hwnd,
            cfg.width as u32,
            cfg.height as u32,
            dpi,
            cfg.low_ram_mode,
        )?;
        let pacer = VsyncPacer::spawn(hwnd, cfg.low_ram_mode);

        // Lightweight single-threaded `current_thread` Tokio runtime on one small-stack OS thread
        // (eliminates multi-thread work-stealing scheduler & oversized default thread pools).
        let (rt_ready_tx, rt_ready_rx) = std::sync::mpsc::sync_channel(1);
        let _ = std::thread::Builder::new()
            .name("fl-async".to_string())
            .stack_size(512 * 1024)
            .spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .max_blocking_threads(2)
                    .thread_keep_alive(Duration::from_secs(5))
                    .thread_stack_size(512 * 1024)
                    .build()
                    .expect("Failed to start Tokio runtime");
                let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
                let _ = rt_ready_tx.send((rt.handle().clone(), shutdown_tx));
                rt.block_on(async move {
                    let _ = shutdown_rx.await;
                });
            });
        let (rt_handle, rt_shutdown) = rt_ready_rx
            .recv()
            .expect("Failed to initialize background Tokio runtime");

        // Background housekeeping: prune stale cache files (>30 days or >600 files)
        rt_handle.spawn_blocking(|| prune_disk_cache(30, 600));

        let fetcher = Arc::new(LyricsFetcher::new());

        let (smtc_raw_tx, smtc_rx) = unbounded_channel::<SmtcSnapshot>();
        let (ext_raw_tx, ext_rx) = unbounded_channel::<ExtensionMediaPacket>();
        let (control_raw_tx, control_rx) = unbounded_channel::<BridgeControlRequest>();
        let (diag_raw_tx, diag_rx) =
            unbounded_channel::<tokio::sync::oneshot::Sender<DiagnosticsResponse>>();
        let (lyrics_raw_tx, lyrics_rx) = unbounded_channel::<LyricsReadyMsg>();
        let (notice_raw_tx, notice_rx) = unbounded_channel::<String>();
        let (update_raw_tx, update_rx) = unbounded_channel::<UpdateEvent>();

        let smtc_tx = WakeSender::new(smtc_raw_tx, hwnd);
        let ext_tx = WakeSender::new(ext_raw_tx, hwnd);
        let control_tx = WakeSender::new(control_raw_tx, hwnd);
        let diag_tx = WakeSender::new(diag_raw_tx, hwnd);
        let lyrics_tx = WakeSender::new(lyrics_raw_tx, hwnd);
        let notice_tx = WakeSender::new(notice_raw_tx, hwnd);
        let update_tx = WakeSender::new(update_raw_tx, hwnd);

        let active_caption_video = Arc::new(Mutex::new(String::new()));
        let preferred_cc_lang = Arc::new(Mutex::new((String::new(), String::new())));
        let shared_ai_config = Arc::new(RwLock::new(cfg.ai_config()));

        let smtc_ctrl = smtc::spawn_smtc_watcher(
            smtc_tx,
            cfg.smtc_pinned_app.clone(),
            cfg.smtc_blocked_apps.clone(),
        );
        rt_handle.spawn(bridge_http::run_http_bridge(
            ext_tx,
            control_tx,
            diag_tx,
            active_caption_video.clone(),
            preferred_cc_lang.clone(),
            fetcher.clone(),
            shared_ai_config.clone(),
            Some(notice_tx),
        ));

        // Silent background update check 4 seconds after startup (zero startup latency!)
        let startup_up_tx = update_tx.clone();
        rt_handle.spawn(async move {
            tokio::time::sleep(Duration::from_secs(4)).await;
            let res = updater::check_latest_release().await;
            let _ = startup_up_tx.send(UpdateEvent::CheckDone(res));
        });

        let now = Instant::now();
        let mut state = AppState {
            hwnd,
            hinstance,
            cfg,
            visible: true,
            renderer,
            pacer,
            clock: MediaClock::new(),
            start_instant: now,
            last_frame_instant: now,
            track_title: String::new(),
            track_artist: String::new(),
            track_sig: String::new(),
            resolved_title: String::new(),
            resolved_artist: String::new(),
            resolved_source: String::new(),
            resolved_providers: Vec::new(),
            resolved_keywords: Vec::new(),
            resolved_iso_lang: String::new(),
            ai_reason: String::new(),
            ai_ocr_text: String::new(),
            matched_title: String::new(),
            matched_artist: String::new(),
            current_track_ctx: TrackContext::default(),
            pending_fallback_cc: None,
            ref_cc: None,
            cc_fetch_state: String::new(),
            candidate_pool: Vec::new(),
            candidate_cc_scores: Vec::new(),
            active_candidate_idx: 0,
            user_picked_candidate: false,
            pending_provider_sync_hint: None,
            sync_status_badge: String::new(),
            sync_confidence: 0.0,
            last_auto_aligned_key: String::new(),
            has_online_lyrics: false,
            suppress_cc_for_video: String::new(),
            source_badge: String::new(),
            status_hint:
                "Đang chờ nhạc từ YouTube / Spotify...\nChuột phải để chạy thử hoặc tùy chỉnh"
                    .to_string(),
            bubbles: Vec::new(),
            lines: Vec::new(),
            is_live_wall_mode: false,
            live_seq: 0,
            last_live_caption: String::new(),
            current_offset_ms: 0,
            current_time_map: LyricTimeMap::default(),
            current_version_kind: VersionKind::Original,
            is_reference_fallback: false,
            reference_orig_duration: None,
            lookup_token: 0,
            active_lookup_handle: None,
            lookup_in_flight: false,
            lookup_started_at: None,
            showcase_active: false,
            showcase_prev_video_id: String::new(),
            showcase_prev_sig: String::new(),
            has_manual_override: false,
            playback_stopped: true,
            last_ext_update: None,
            last_ext_video_id: String::new(),
            ext_driving: false,
            active_ext_tab_id: None,
            active_ext_playing_at: None,
            ext_has_captions: false,
            was_in_ad: false,
            latest_smtc_snapshot: None,
            current_smtc_app_id: String::new(),
            menu_smtc_apps: Vec::new(),
            paused_since: None,
            paused_fade_alpha: 1.0,
            hover_dim_alpha: 1.0,
            last_fs_check: now,
            in_fullscreen_app: false,
            was_idle_trimmed: false,
            toast_text: String::new(),
            toast_until: None,
            rt: rt_handle,
            _rt_shutdown: Some(rt_shutdown),
            fetcher,
            shared_ai_config,
            smtc_ctrl,
            smtc_rx,
            ext_rx,
            control_rx,
            diag_rx,
            active_caption_video,
            preferred_cc_lang,
            lyrics_tx,
            lyrics_rx,
            notice_rx,
            update_status: UpdateStatus::initial(),
            pending_release: None,
            update_check_user_initiated: false,
            update_tx,
            update_rx,
        };
        if !failed_hotkeys.is_empty() {
            state.show_toast(format!(
                "Phím tắt bị trùng với app khác: {}",
                failed_hotkeys.join(", ")
            ));
        }
        logger::log_info("Float Lyric v0.4.0 started");
        state.ensure_pacer();
        let _ = state.tick_and_render();

        APP_STATE.with(|cell| {
            *cell.borrow_mut() = Some(state);
        });

        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, HWND(std::ptr::null_mut()), 0, 0).into() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        APP_STATE.with(|cell| {
            *cell.borrow_mut() = None;
        });

        if let Some(h) = instance_mutex {
            let _ = CloseHandle(h);
        }
    }

    Ok(())
}
