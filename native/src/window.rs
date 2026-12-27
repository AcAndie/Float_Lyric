use crate::config::save_config;
use crate::logger;
use crate::menu::{show_popup_menu, CMD_TOGGLE_VISIBLE};
use crate::state::AppState;
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedSender;
use windows::core::{s, w, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MonitorFromRect, MonitorFromWindow, MONITORINFO,
    MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::UnregisterHotKey;
use windows::Win32::UI::Shell::{
    DragFinish, DragQueryFileW, SHQueryUserNotificationState, Shell_NotifyIconW, HDROP, NIF_ICON,
    NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, QUNS_BUSY,
    QUNS_RUNNING_D3D_FULL_SCREEN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, DestroyWindow, GetClassNameW, GetCursorPos, GetForegroundWindow,
    GetWindowLongPtrW, GetWindowRect, IsWindowVisible, LoadIconW, PostMessageW, PostQuitMessage,
    SetWindowDisplayAffinity, SetWindowLongPtrW, SetWindowPos, ShowWindow, GWL_EXSTYLE, HTBOTTOM,
    HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCAPTION, HTCLIENT, HTLEFT, HTRIGHT, HTTOP, HTTOPLEFT,
    HTTOPRIGHT, HTTRANSPARENT, HWND_NOTOPMOST, HWND_TOPMOST, IDI_APPLICATION, MINMAXINFO,
    SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SW_HIDE,
    SW_SHOWNOACTIVATE, WDA_EXCLUDEFROMCAPTURE, WDA_NONE, WM_APP, WM_COMMAND, WM_CONTEXTMENU,
    WM_DESTROY, WM_DPICHANGED, WM_DROPFILES, WM_EXITSIZEMOVE, WM_GETMINMAXINFO, WM_HOTKEY,
    WM_LBUTTONUP, WM_MOVING, WM_NCHITTEST, WM_RBUTTONUP, WM_SIZE, WM_SIZING, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TRANSPARENT,
};

pub const MIN_WIN_W: i32 = 240;
pub const MAX_WIN_W: i32 = 1200;
pub const MIN_WIN_H: i32 = 95;
pub const MAX_WIN_H: i32 = 800;
pub const EDGE_SNAP_THRESHOLD: i32 = 16;
pub const EDGE_SNAP_MARGIN: i32 = 10;

pub const WM_TRAY_ICON: u32 = WM_APP + 1;
pub const WM_WAKE_EVENT: u32 = WM_APP + 2;
pub const WM_SHOW_EXISTING: u32 = WM_APP + 3;

/// Cloneable channel sender that immediately wakes the Win32 UI message loop via `WM_WAKE_EVENT`,
/// eliminating intermediate Tokio relay channels and forwarder tasks.
pub struct WakeSender<T> {
    tx: UnboundedSender<T>,
    hwnd_raw: isize,
}

impl<T> Clone for WakeSender<T> {
    fn clone(&self) -> Self {
        Self {
            tx: self.tx.clone(),
            hwnd_raw: self.hwnd_raw,
        }
    }
}

impl<T> WakeSender<T> {
    pub fn new(tx: UnboundedSender<T>, hwnd: HWND) -> Self {
        Self {
            tx,
            hwnd_raw: hwnd.0 as isize,
        }
    }

    pub fn send(&self, value: T) -> Result<(), tokio::sync::mpsc::error::SendError<T>> {
        self.tx.send(value)?;
        if self.hwnd_raw != 0 {
            unsafe {
                let _ = PostMessageW(
                    HWND(self.hwnd_raw as *mut _),
                    WM_WAKE_EVENT,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
        Ok(())
    }
}

pub static TASKBAR_CREATED_MSG: AtomicU32 = AtomicU32::new(0);

// Global hotkey IDs
pub const HK_TOGGLE_LOCK: i32 = 1;
pub const HK_TOGGLE_VISIBLE: i32 = 2;
pub const HK_OFFSET_MINUS: i32 = 3;
pub const HK_OFFSET_PLUS: i32 = 4;
pub const HK_TAP_SYNC: i32 = 5;

thread_local! {
    pub static APP_STATE: RefCell<Option<AppState>> = const { RefCell::new(None) };
}

/// Deferred Win32 side effects returned by `AppState` methods and executed strictly AFTER
/// releasing `APP_STATE.borrow_mut()`, guaranteeing zero re-entrancy panics.
pub enum WindowAction {
    ApplyLockAndTopmost { locked: bool, always_on_top: bool },
    SetTopmost(bool),
    SetVisible(bool),
    SetDisplayAffinity(bool),
    MoveWindow { x: i32, y: i32, width: i32, height: i32 },
    DestroyWindow,
}

pub unsafe fn execute_window_actions(hwnd: HWND, actions: Vec<WindowAction>) {
    for act in actions {
        match act {
            WindowAction::ApplyLockAndTopmost {
                locked,
                always_on_top,
            } => {
                let mut ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
                if locked {
                    ex |= (WS_EX_TRANSPARENT.0 | WS_EX_LAYERED.0 | WS_EX_NOACTIVATE.0) as isize;
                } else {
                    ex &= !(WS_EX_TRANSPARENT.0 | WS_EX_LAYERED.0 | WS_EX_NOACTIVATE.0) as isize;
                }
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex);
                let _ = SetWindowPos(
                    hwnd,
                    if always_on_top {
                        HWND_TOPMOST
                    } else {
                        HWND_NOTOPMOST
                    },
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                );
            }
            WindowAction::SetTopmost(topmost) => {
                let _ = SetWindowPos(
                    hwnd,
                    if topmost { HWND_TOPMOST } else { HWND_NOTOPMOST },
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                );
            }
            WindowAction::SetVisible(visible) => {
                let _ = ShowWindow(hwnd, if visible { SW_SHOWNOACTIVATE } else { SW_HIDE });
            }
            WindowAction::SetDisplayAffinity(exclude) => {
                apply_display_affinity(hwnd, exclude);
            }
            WindowAction::MoveWindow {
                x,
                y,
                width,
                height,
            } => {
                let _ = SetWindowPos(
                    hwnd,
                    HWND(std::ptr::null_mut()),
                    x,
                    y,
                    width,
                    height,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            WindowAction::DestroyWindow => {
                let _ = DestroyWindow(hwnd);
            }
        }
    }
}

pub unsafe fn apply_display_affinity(hwnd: HWND, exclude: bool) {
    let flag = if exclude {
        WDA_EXCLUDEFROMCAPTURE
    } else {
        WDA_NONE
    };
    if let Err(e) = SetWindowDisplayAffinity(hwnd, flag) {
        logger::log_warn(&format!("SetWindowDisplayAffinity({exclude}) failed: {e}"));
    }
}

/// DWM / DirectComposition VSync Pacer:
/// Replaces jittery 16ms `WM_TIMER` with true hardware refresh-rate pacing (60/120/144/165Hz)
/// using dynamically loaded `DCompositionWaitForCompositorClock` (Win11) with `DwmFlush()` fallback (Win10).
/// Sleeps on a `Condvar` with 0% CPU when music is paused or stopped!
pub struct VsyncPacer {
    active_lock: Mutex<bool>,
    condvar: Condvar,
    shutdown: AtomicBool,
    frame_queued: AtomicBool,
    cap_60fps: AtomicBool,
}

type WaitCompositorClockFn =
    unsafe extern "system" fn(count: u32, handles: *const std::ffi::c_void, timeout_ms: u32) -> u32;

unsafe fn resolve_wait_compositor_clock() -> Option<WaitCompositorClockFn> {
    let hmod = GetModuleHandleW(w!("dcomp.dll"))
        .or_else(|_| LoadLibraryW(w!("dcomp.dll")))
        .ok()?;
    let proc = GetProcAddress(hmod, s!("DCompositionWaitForCompositorClock"))?;
    Some(std::mem::transmute::<
        unsafe extern "system" fn() -> isize,
        WaitCompositorClockFn,
    >(proc))
}

impl VsyncPacer {
    pub fn spawn(hwnd: HWND, cap_60fps: bool) -> Arc<Self> {
        let pacer = Arc::new(Self {
            active_lock: Mutex::new(false),
            condvar: Condvar::new(),
            shutdown: AtomicBool::new(false),
            frame_queued: AtomicBool::new(false),
            cap_60fps: AtomicBool::new(cap_60fps),
        });

        let bg = pacer.clone();
        let hwnd_raw = hwnd.0 as isize;
        let _ = std::thread::Builder::new()
            .name("fl-vsync".to_string())
            .stack_size(256 * 1024)
            .spawn(move || {
                let wait_clock_fn = unsafe { resolve_wait_compositor_clock() };
                if wait_clock_fn.is_some() {
                    logger::log_info("VSync Pacer using DCompositionWaitForCompositorClock");
                } else {
                    logger::log_info("VSync Pacer using DwmFlush fallback");
                }
                let mut last_post = Instant::now() - Duration::from_millis(32);

                loop {
                    {
                        let mut active = match bg.active_lock.lock() {
                            Ok(g) => g,
                            Err(_) => break,
                        };
                        while !*active && !bg.shutdown.load(Ordering::Relaxed) {
                            active = match bg.condvar.wait(active) {
                                Ok(g) => g,
                                Err(_) => return,
                            };
                        }
                    }
                    if bg.shutdown.load(Ordering::Relaxed) {
                        break;
                    }

                    // Wait for next hardware DWM compositor tick (60/120/144/165Hz)
                    let synced = unsafe {
                        if let Some(wait_fn) = wait_clock_fn {
                            // WAIT_OBJECT_0 (0) or WAIT_TIMEOUT (258) — 100ms safety cap
                            wait_fn(0, std::ptr::null(), 100) != 0xFFFF_FFFF
                        } else {
                            DwmFlush().is_ok()
                        }
                    };
                    if !synced {
                        std::thread::sleep(Duration::from_millis(16));
                    }

                    if bg.shutdown.load(Ordering::Relaxed) {
                        break;
                    }

                    // In CPU/WARP low-RAM mode on high-refresh displays (120/144/165Hz),
                    // pace smoothly to ~60Hz aligned to DWM ticks so CPU stays minimal.
                    if bg.cap_60fps.load(Ordering::Relaxed)
                        && last_post.elapsed() < Duration::from_millis(14)
                    {
                        continue;
                    }

                    // Coalesce: never pile up WM_WAKE_EVENT messages if UI thread is still painting
                    if bg
                        .frame_queued
                        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                        .is_ok()
                    {
                        last_post = Instant::now();
                        unsafe {
                            let _ = PostMessageW(
                                HWND(hwnd_raw as *mut _),
                                WM_WAKE_EVENT,
                                WPARAM(0),
                                LPARAM(0),
                            );
                        }
                    }
                }
            });

        pacer
    }

    pub fn set_cap_60fps(&self, cap: bool) {
        self.cap_60fps.store(cap, Ordering::Relaxed);
    }

    pub fn set_active(&self, active: bool) {
        if let Ok(mut guard) = self.active_lock.lock() {
            if *guard != active {
                *guard = active;
                if active {
                    self.condvar.notify_one();
                }
            }
        }
    }

    pub fn mark_frame_started(&self) {
        self.frame_queued.store(false, Ordering::Release);
    }

    pub fn stop(&self) {
        self.shutdown.store(true, Ordering::Relaxed);
        if let Ok(mut guard) = self.active_lock.lock() {
            *guard = false;
        }
        self.condvar.notify_all();
    }
}

/// Detects BOTH Exclusive D3D Fullscreen (`SHQueryUserNotificationState`) AND modern
/// Borderless Fullscreen games / fullscreen browser videos on the same monitor as `our_hwnd`!
pub fn is_fullscreen_app_active(our_hwnd: HWND) -> bool {
    unsafe {
        if SHQueryUserNotificationState()
            .is_ok_and(|st| st == QUNS_RUNNING_D3D_FULL_SCREEN || st == QUNS_BUSY)
        {
            return true;
        }

        let fg = GetForegroundWindow();
        if fg.0.is_null() || fg == our_hwnd || !IsWindowVisible(fg).as_bool() {
            return false;
        }

        // Exclude Windows desktop / wallpaper / taskbar shell windows
        let mut cls_buf = [0u16; 64];
        let cls_len = GetClassNameW(fg, &mut cls_buf) as usize;
        if cls_len > 0 {
            let cls = String::from_utf16_lossy(&cls_buf[..cls_len]);
            if matches!(
                cls.as_str(),
                "Progman"
                    | "WorkerW"
                    | "Shell_TrayWnd"
                    | "Shell_SecondaryTrayWnd"
                    | "Windows.UI.Core.CoreWindow"
            ) {
                return false;
            }
        }

        let fg_mon = MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST);
        let our_mon = MonitorFromWindow(our_hwnd, MONITOR_DEFAULTTONEAREST);
        // On multi-monitor setups, only hide if the fullscreen app covers the monitor Float Lyric sits on
        if fg_mon != our_mon {
            return false;
        }

        let mut fg_rc = RECT::default();
        let mut mon_info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetWindowRect(fg, &mut fg_rc).is_ok()
            && GetMonitorInfoW(fg_mon, &mut mon_info).as_bool()
        {
            let m = mon_info.rcMonitor;
            return fg_rc.left <= m.left
                && fg_rc.top <= m.top
                && fg_rc.right >= m.right
                && fg_rc.bottom >= m.bottom;
        }
        false
    }
}

pub fn compute_corner_pos(
    hwnd_opt: Option<HWND>,
    corner: &str,
    width: i32,
    height: i32,
) -> (i32, i32) {
    let margin = 18;
    unsafe {
        let mon = match hwnd_opt {
            Some(hwnd) => MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST),
            None => MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY),
        };
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(mon, &mut info).as_bool() {
            let work = info.rcWork;
            return match corner {
                "top-left" => (work.left + margin, work.top + margin),
                "top-right" => (
                    (work.right - width - margin).max(work.left),
                    work.top + margin,
                ),
                "bottom-left" => (
                    work.left + margin,
                    (work.bottom - height - margin).max(work.top),
                ),
                _ => (
                    (work.right - width - margin).max(work.left),
                    (work.bottom - height - margin).max(work.top),
                ),
            };
        }
    }
    (margin, margin)
}

/// Clamps a dragged window rectangle strictly inside `work` and applies gentle magnetic snapping.
pub fn clamp_moving_rect(rc: &mut RECT, work: RECT) {
    let w = rc.right - rc.left;
    let h = rc.bottom - rc.top;
    let max_x = (work.right - w).max(work.left);
    let max_y = (work.bottom - h).max(work.top);

    let mut x = rc.left.clamp(work.left, max_x);
    let mut y = rc.top.clamp(work.top, max_y);

    if (x - work.left).abs() <= EDGE_SNAP_THRESHOLD {
        x = (work.left + EDGE_SNAP_MARGIN).min(max_x);
    } else if (max_x - x).abs() <= EDGE_SNAP_THRESHOLD {
        x = (max_x - EDGE_SNAP_MARGIN).max(work.left);
    }
    if (y - work.top).abs() <= EDGE_SNAP_THRESHOLD {
        y = (work.top + EDGE_SNAP_MARGIN).min(max_y);
    } else if (max_y - y).abs() <= EDGE_SNAP_THRESHOLD {
        y = (max_y - EDGE_SNAP_MARGIN).max(work.top);
    }

    rc.left = x;
    rc.top = y;
    rc.right = x + w;
    rc.bottom = y + h;
}

/// Clamps a resized window rectangle strictly inside `work` while keeping width/height within limits.
pub fn clamp_sizing_rect(rc: &mut RECT, work: RECT) {
    rc.left = rc.left.max(work.left);
    rc.top = rc.top.max(work.top);
    rc.right = rc.right.min(work.right);
    rc.bottom = rc.bottom.min(work.bottom);

    if rc.right - rc.left < MIN_WIN_W {
        rc.right = (rc.left + MIN_WIN_W).min(work.right);
        rc.left = (rc.right - MIN_WIN_W).max(work.left);
    }
    if rc.bottom - rc.top < MIN_WIN_H {
        rc.bottom = (rc.top + MIN_WIN_H).min(work.bottom);
        rc.top = (rc.bottom - MIN_WIN_H).max(work.top);
    }
}

fn monitor_work_area_for_cursor_or_hwnd(hwnd: HWND) -> Option<RECT> {
    unsafe {
        let mut pt = POINT::default();
        let mon = if GetCursorPos(&mut pt).is_ok() {
            MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST)
        } else {
            MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST)
        };
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(mon, &mut info).as_bool() {
            Some(info.rcWork)
        } else {
            None
        }
    }
}

pub fn clamp_to_visible_monitor(x: i32, y: i32, width: i32, height: i32) -> (i32, i32) {
    unsafe {
        let rc = RECT {
            left: x,
            top: y,
            right: x + width,
            bottom: y + height,
        };
        let mon = MonitorFromRect(&rc, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(mon, &mut info).as_bool() {
            let work = info.rcWork;
            let max_x = (work.right - width).max(work.left);
            let max_y = (work.bottom - height).max(work.top);
            return (x.clamp(work.left, max_x), y.clamp(work.top, max_y));
        }
    }
    (x, y)
}

pub unsafe fn add_tray_icon(hwnd: HWND, hinstance: HINSTANCE) {
    let icon = LoadIconW(hinstance, PCWSTR(std::ptr::without_provenance::<u16>(1)))
        .or_else(|_| LoadIconW(None, IDI_APPLICATION))
        .unwrap_or_default();

    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: WM_TRAY_ICON,
        hIcon: icon,
        ..Default::default()
    };
    let tip: Vec<u16> = "Float Lyric — Lời nhạc góc màn hình (Ctrl+Alt+L khóa/mở)"
        .encode_utf16()
        .collect();
    let copy_len = tip.len().min(nid.szTip.len() - 1);
    nid.szTip[..copy_len].copy_from_slice(&tip[..copy_len]);
    let _ = Shell_NotifyIconW(NIM_ADD, &nid);
}

pub unsafe fn remove_tray_icon(hwnd: HWND) {
    let nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        ..Default::default()
    };
    let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
}

unsafe fn open_context_menu_safely(hwnd: HWND) {
    // Capture owned MenuSnapshot and IMMEDIATELY drop APP_STATE borrow BEFORE TrackPopupMenu!
    let snapshot_opt = APP_STATE.with(|s| {
        s.try_borrow_mut()
            .ok()
            .and_then(|mut g| g.as_mut().map(|app| app.build_menu_snapshot()))
    });
    if let Some(snap) = snapshot_opt {
        show_popup_menu(hwnd, &snap);
    }
}

pub unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let taskbar_created = TASKBAR_CREATED_MSG.load(Ordering::Relaxed);
    if taskbar_created != 0 && msg == taskbar_created {
        let hinst_opt = APP_STATE.with(|s| {
            s.try_borrow()
                .ok()
                .and_then(|g| g.as_ref().map(|a| a.hinstance))
        });
        if let Some(hinstance) = hinst_opt {
            add_tray_icon(hwnd, hinstance);
            logger::log_info("Restored system tray icon after TaskbarCreated");
        }
        return LRESULT(0);
    }

    match msg {
        WM_NCHITTEST => {
            let locked = APP_STATE.with(|s| {
                s.try_borrow()
                    .ok()
                    .and_then(|g| g.as_ref().map(|a| a.cfg.locked))
                    .unwrap_or(false)
            });
            if locked {
                return LRESULT(HTTRANSPARENT as isize);
            }
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let mut rc = RECT::default();
            if GetWindowRect(hwnd, &mut rc).is_ok() {
                let border = 10;
                let left = x < rc.left + border;
                let right = x >= rc.right - border;
                let top = y < rc.top + border;
                let bottom = y >= rc.bottom - border;
                if top && left {
                    return LRESULT(HTTOPLEFT as isize);
                }
                if top && right {
                    return LRESULT(HTTOPRIGHT as isize);
                }
                if bottom && left {
                    return LRESULT(HTBOTTOMLEFT as isize);
                }
                if bottom && right {
                    return LRESULT(HTBOTTOMRIGHT as isize);
                }
                if left {
                    return LRESULT(HTLEFT as isize);
                }
                if right {
                    return LRESULT(HTRIGHT as isize);
                }
                if top {
                    return LRESULT(HTTOP as isize);
                }
                if bottom {
                    return LRESULT(HTBOTTOM as isize);
                }

                // Make the top-right [Khóa & Ẩn] pill button directly clickable!
                let scale_dpi = (GetDpiForWindow(hwnd) as f32 / 96.0).max(1.0);
                let local_x = (x - rc.left) as f32 / scale_dpi;
                let local_y = (y - rc.top) as f32 / scale_dpi;
                let dip_w = (rc.right - rc.left) as f32 / scale_dpi;
                let lock_btn_x = (dip_w - 94.0).max(80.0);
                if (2.0..=26.0).contains(&local_y)
                    && local_x >= lock_btn_x
                    && local_x <= dip_w - 4.0
                {
                    return LRESULT(HTCLIENT as isize);
                }
            }
            LRESULT(HTCAPTION as isize)
        }
        WM_LBUTTONUP => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let mut rc = RECT::default();
            if GetWindowRect(hwnd, &mut rc).is_ok() {
                let scale_dpi = (GetDpiForWindow(hwnd) as f32 / 96.0).max(1.0);
                let dip_w = (rc.right - rc.left) as f32 / scale_dpi;
                let local_x = x as f32 / scale_dpi;
                let local_y = y as f32 / scale_dpi;
                let lock_btn_x = (dip_w - 94.0).max(80.0);
                if (2.0..=26.0).contains(&local_y)
                    && local_x >= lock_btn_x
                    && local_x <= dip_w - 4.0
                {
                    let actions = APP_STATE.with(|s| {
                        s.try_borrow_mut()
                            .ok()
                            .and_then(|mut g| {
                                g.as_mut().map(|app| {
                                    if !app.cfg.locked {
                                        app.apply_lock_style(true, true)
                                    } else {
                                        Vec::new()
                                    }
                                })
                            })
                            .unwrap_or_default()
                    });
                    execute_window_actions(hwnd, actions);
                }
            }
            LRESULT(0)
        }
        WM_CONTEXTMENU => {
            open_context_menu_safely(hwnd);
            LRESULT(0)
        }
        WM_TRAY_ICON => {
            let ev = (lparam.0 & 0xFFFF) as u32;
            if ev == WM_RBUTTONUP || ev == WM_LBUTTONUP {
                open_context_menu_safely(hwnd);
            }
            LRESULT(0)
        }
        WM_SHOW_EXISTING => {
            let actions = APP_STATE.with(|s| {
                s.try_borrow_mut()
                    .ok()
                    .and_then(|mut g| {
                        g.as_mut().map(|app| {
                            let mut acts = Vec::new();
                            if !app.visible {
                                app.visible = true;
                                acts.push(WindowAction::SetVisible(true));
                            }
                            app.show_toast("Float Lyric đang chạy ở khay hệ thống!");
                            acts
                        })
                    })
                    .unwrap_or_default()
            });
            execute_window_actions(hwnd, actions);
            LRESULT(0)
        }
        WM_COMMAND => {
            let cmd = wparam.0 & 0xFFFF;
            let actions = APP_STATE.with(|s| {
                s.try_borrow_mut()
                    .ok()
                    .and_then(|mut g| g.as_mut().map(|app| app.handle_menu_command(cmd)))
                    .unwrap_or_default()
            });
            execute_window_actions(hwnd, actions);
            LRESULT(0)
        }
        WM_HOTKEY => {
            let id = wparam.0 as i32;
            let actions = APP_STATE.with(|s| {
                s.try_borrow_mut()
                    .ok()
                    .and_then(|mut g| {
                        g.as_mut().map(|app| match id {
                            HK_TOGGLE_LOCK => app.apply_lock_style(!app.cfg.locked, true),
                            HK_TOGGLE_VISIBLE => app.handle_menu_command(CMD_TOGGLE_VISIBLE),
                            HK_OFFSET_MINUS => {
                                app.adjust_offset(-100, false);
                                Vec::new()
                            }
                            HK_OFFSET_PLUS => {
                                app.adjust_offset(100, false);
                                Vec::new()
                            }
                            HK_TAP_SYNC => {
                                app.tap_sync_hotkey();
                                Vec::new()
                            }
                            _ => Vec::new(),
                        })
                    })
                    .unwrap_or_default()
            });
            execute_window_actions(hwnd, actions);
            LRESULT(0)
        }
        WM_WAKE_EVENT => {
            let actions = APP_STATE.with(|s| {
                s.try_borrow_mut()
                    .ok()
                    .and_then(|mut g| g.as_mut().map(|app| app.tick_and_render()))
                    .unwrap_or_default()
            });
            if !actions.is_empty() {
                execute_window_actions(hwnd, actions);
            }
            LRESULT(0)
        }
        WM_SIZE => {
            let w = (lparam.0 & 0xFFFF) as u32;
            let h = ((lparam.0 >> 16) & 0xFFFF) as u32;
            if w > 64 && h > 64 {
                let dpi = GetDpiForWindow(hwnd) as f32;
                APP_STATE.with(|s| {
                    if let Ok(mut g) = s.try_borrow_mut() {
                        if let Some(app) = g.as_mut() {
                            app.renderer.resize(w, h, dpi);
                            app.ensure_pacer();
                        }
                    }
                });
            }
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let dpi = (wparam.0 & 0xFFFF) as f32;
            let suggested = *(lparam.0 as *const RECT);
            let w = (suggested.right - suggested.left).max(200);
            let h = (suggested.bottom - suggested.top).max(120);
            let _ = SetWindowPos(
                hwnd,
                HWND(std::ptr::null_mut()),
                suggested.left,
                suggested.top,
                w,
                h,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            APP_STATE.with(|s| {
                if let Ok(mut g) = s.try_borrow_mut() {
                    if let Some(app) = g.as_mut() {
                        app.renderer.resize(w as u32, h as u32, dpi);
                        app.ensure_pacer();
                    }
                }
            });
            LRESULT(0)
        }
        WM_GETMINMAXINFO => {
            let mmi = lparam.0 as *mut MINMAXINFO;
            if !mmi.is_null() {
                (*mmi).ptMinTrackSize = POINT {
                    x: MIN_WIN_W,
                    y: MIN_WIN_H,
                };
                (*mmi).ptMaxTrackSize = POINT {
                    x: MAX_WIN_W,
                    y: MAX_WIN_H,
                };
            }
            LRESULT(0)
        }
        WM_MOVING => {
            let rc_ptr = lparam.0 as *mut RECT;
            if !rc_ptr.is_null() {
                if let Some(work) = monitor_work_area_for_cursor_or_hwnd(hwnd) {
                    clamp_moving_rect(&mut *rc_ptr, work);
                }
            }
            LRESULT(1)
        }
        WM_SIZING => {
            let rc_ptr = lparam.0 as *mut RECT;
            if !rc_ptr.is_null() {
                if let Some(work) = monitor_work_area_for_cursor_or_hwnd(hwnd) {
                    clamp_sizing_rect(&mut *rc_ptr, work);
                }
            }
            LRESULT(1)
        }
        WM_EXITSIZEMOVE => {
            let mut rc = RECT::default();
            if GetWindowRect(hwnd, &mut rc).is_ok() {
                APP_STATE.with(|s| {
                    if let Ok(mut g) = s.try_borrow_mut() {
                        if let Some(app) = g.as_mut() {
                            app.cfg.x = rc.left;
                            app.cfg.y = rc.top;
                            app.cfg.width = (rc.right - rc.left).clamp(MIN_WIN_W, MAX_WIN_W);
                            app.cfg.height = (rc.bottom - rc.top).clamp(MIN_WIN_H, MAX_WIN_H);
                            app.cfg.has_saved_pos = true;
                            // Clear corner checkmark when dragged to custom position
                            app.cfg.corner.clear();
                            save_config(&app.cfg);
                        }
                    }
                });
            }
            LRESULT(0)
        }
        WM_DROPFILES => {
            let hdrop = HDROP(wparam.0 as *mut _);
            let mut buf = [0u16; 1024];
            let len = DragQueryFileW(hdrop, 0, Some(&mut buf)) as usize;
            DragFinish(hdrop);
            if len > 0 {
                let path_str = String::from_utf16_lossy(&buf[..len]);
                APP_STATE.with(|s| {
                    if let Ok(mut g) = s.try_borrow_mut() {
                        if let Some(app) = g.as_mut() {
                            app.apply_dropped_lrc_file(&path_str);
                        }
                    }
                });
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            APP_STATE.with(|s| {
                if let Ok(g) = s.try_borrow() {
                    if let Some(app) = g.as_ref() {
                        app.pacer.stop();
                        app.smtc_ctrl.stop();
                    }
                }
            });
            let _ = UnregisterHotKey(hwnd, HK_TOGGLE_LOCK);
            let _ = UnregisterHotKey(hwnd, HK_TOGGLE_VISIBLE);
            let _ = UnregisterHotKey(hwnd, HK_OFFSET_MINUS);
            let _ = UnregisterHotKey(hwnd, HK_OFFSET_PLUS);
            let _ = UnregisterHotKey(hwnd, HK_TAP_SYNC);
            remove_tray_icon(hwnd);
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_clamp_moving_rect_stays_in_screen_and_snaps() {
        let work = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        let mut rc = RECT {
            left: 1850,
            top: 980,
            right: 1850 + 390,
            bottom: 980 + 235,
        };
        clamp_moving_rect(&mut rc, work);
        assert!(rc.right <= work.right);
        assert!(rc.bottom <= work.bottom);
        assert_eq!(rc.right, work.right - EDGE_SNAP_MARGIN);
        assert_eq!(rc.bottom, work.bottom - EDGE_SNAP_MARGIN);

        let mut tl = RECT {
            left: -50,
            top: -30,
            right: 340,
            bottom: 205,
        };
        clamp_moving_rect(&mut tl, work);
        assert_eq!(tl.left, EDGE_SNAP_MARGIN);
        assert_eq!(tl.top, EDGE_SNAP_MARGIN);
    }
}
