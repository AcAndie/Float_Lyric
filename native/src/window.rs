use crate::config::save_config;
use crate::logger;
use crate::menu::{show_popup_menu, CMD_TOGGLE_VISIBLE};
use crate::state::AppState;
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedSender;
use windows::core::{s, w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmFlush, DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MonitorFromRect, MonitorFromWindow, MONITORINFO,
    MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::UnregisterHotKey;
use windows::Win32::UI::Shell::{
    DragFinish, DragQueryFileW, SHQueryUserNotificationState, ShellExecuteW, Shell_NotifyIconW,
    HDROP, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, QUNS_BUSY,
    QUNS_RUNNING_D3D_FULL_SCREEN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, DestroyWindow, GetClassNameW, GetClientRect, GetCursorPos,
    GetForegroundWindow, GetWindowLongPtrW, GetWindowRect, IsWindowVisible, IsZoomed, KillTimer,
    LoadIconW, PostMessageW, PostQuitMessage, SetTimer, SetWindowDisplayAffinity,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, GWL_EXSTYLE, GWL_STYLE, HTBOTTOM, HTBOTTOMLEFT,
    HTBOTTOMRIGHT, HTCAPTION, HTCLIENT, HTLEFT, HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT,
    HTTRANSPARENT, HWND_NOTOPMOST, HWND_TOPMOST, IDI_APPLICATION, MINMAXINFO,
    PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_NOZORDER, SW_HIDE, SW_SHOWNOACTIVATE, SW_SHOWNORMAL, WDA_EXCLUDEFROMCAPTURE,
    WDA_NONE, WM_APP, WM_COMMAND, WM_CONTEXTMENU, WM_DESTROY, WM_DISPLAYCHANGE, WM_DPICHANGED,
    WM_DROPFILES, WM_ENTERSIZEMOVE, WM_EXITSIZEMOVE, WM_GETMINMAXINFO, WM_HOTKEY, WM_LBUTTONUP,
    WM_MOVING, WM_NCHITTEST, WM_POWERBROADCAST, WM_RBUTTONUP, WM_SIZE, WM_SIZING, WM_TIMER,
    WS_CAPTION, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TRANSPARENT, WS_THICKFRAME,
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

pub const TIMER_PAUSE_FADE: usize = 1;
pub const TIMER_FS_POLL: usize = 2;
pub const TIMER_IDLE_POLL: usize = 3;
pub const TIMER_CONFIG_SAVE: usize = 4;
pub const TIMER_DSP_CC_GRACE: usize = 5;

fn dpi_scaled_bounds(hwnd: HWND) -> (i32, i32, i32, i32) {
    let scale = unsafe { (GetDpiForWindow(hwnd) as f32 / 96.0).max(1.0) };
    (
        (MIN_WIN_W as f32 * scale).round() as i32,
        (MAX_WIN_W as f32 * scale).round() as i32,
        (MIN_WIN_H as f32 * scale).round() as i32,
        (MAX_WIN_H as f32 * scale).round() as i32,
    )
}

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
    SetPauseFadeTimer(bool),
    SetFsPollTimer(bool),
    SetIdlePollTimer(bool),
    SetDspGraceTimer(bool),
    ScheduleConfigSave,
    OpenShell(String),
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
            WindowAction::SetPauseFadeTimer(enable) => {
                if enable {
                    let _ = SetTimer(hwnd, TIMER_PAUSE_FADE, 1850, None);
                } else {
                    let _ = KillTimer(hwnd, TIMER_PAUSE_FADE);
                }
            }
            WindowAction::SetFsPollTimer(enable) => {
                if enable {
                    let _ = SetTimer(hwnd, TIMER_FS_POLL, 1500, None);
                } else {
                    let _ = KillTimer(hwnd, TIMER_FS_POLL);
                }
            }
            WindowAction::SetIdlePollTimer(enable) => {
                if enable {
                    let _ = SetTimer(hwnd, TIMER_IDLE_POLL, 250, None);
                } else {
                    let _ = KillTimer(hwnd, TIMER_IDLE_POLL);
                }
            }
            WindowAction::SetDspGraceTimer(enable) => {
                if enable {
                    let _ = SetTimer(hwnd, TIMER_DSP_CC_GRACE, 2500, None);
                } else {
                    let _ = KillTimer(hwnd, TIMER_DSP_CC_GRACE);
                }
            }
            WindowAction::ScheduleConfigSave => {
                let _ = SetTimer(hwnd, TIMER_CONFIG_SAVE, 300, None);
            }
            WindowAction::OpenShell(target) => {
                let target_w = HSTRING::from(target.as_str());
                let _ = ShellExecuteW(
                    hwnd,
                    w!("open"),
                    &target_w,
                    PCWSTR::null(),
                    PCWSTR::null(),
                    SW_SHOWNORMAL,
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
                let mut next_warp_post = Instant::now();
                let mut consecutive_instant_waits: u32 = 0;

                loop {
                    {
                        let mut active = match bg.active_lock.lock() {
                            Ok(g) => g,
                            Err(_) => break,
                        };
                        let mut slept = false;
                        while !*active && !bg.shutdown.load(Ordering::Relaxed) {
                            slept = true;
                            active = match bg.condvar.wait(active) {
                                Ok(g) => g,
                                Err(_) => return,
                            };
                        }
                        if slept {
                            next_warp_post = Instant::now();
                            consecutive_instant_waits = 0;
                        }
                    }
                    if bg.shutdown.load(Ordering::Relaxed) {
                        break;
                    }

                    // Wait for next hardware DWM compositor tick (60/120/144/165Hz).
                    // `DCompositionWaitForCompositorClock` returns `0` (`WAIT_OBJECT_0` / `STATUS_SUCCESS`)
                    // on a real compositor tick, and non-zero (`STATUS_GRAPHICS_PRESENT_OCCLUDED`,
                    // `WAIT_TIMEOUT`, `WAIT_FAILED`) when the monitor is off or workstation is locked.
                    let wait_start = Instant::now();
                    let synced = unsafe {
                        if let Some(wait_fn) = wait_clock_fn {
                            wait_fn(0, std::ptr::null(), 100) == 0
                        } else {
                            DwmFlush().is_ok()
                        }
                    };
                    if wait_start.elapsed() < Duration::from_millis(1) {
                        consecutive_instant_waits = consecutive_instant_waits.saturating_add(1);
                    } else {
                        consecutive_instant_waits = 0;
                    }
                    if !synced {
                        // Display is off, occluded, or workstation locked: back off without
                        // painting Direct2D frames into an invisible compositor surface.
                        std::thread::sleep(Duration::from_millis(100));
                        consecutive_instant_waits = 0;
                        continue;
                    }
                    if consecutive_instant_waits >= 3 {
                        std::thread::sleep(Duration::from_millis(16));
                        consecutive_instant_waits = 0;
                    }

                    if bg.shutdown.load(Ordering::Relaxed) {
                        break;
                    }

                    // In CPU/WARP low-RAM mode on high-refresh displays (120/144/165Hz),
                    // pace smoothly to ~60.0 FPS aligned to DWM ticks using a phase accumulator
                    // (avoids dropping to 48 FPS on 144Hz or 30 FPS on 60Hz jitter).
                    let now = Instant::now();
                    if bg.cap_60fps.load(Ordering::Relaxed) {
                        if now > next_warp_post + Duration::from_millis(50) {
                            next_warp_post = now;
                        }
                        if now + Duration::from_millis(2) < next_warp_post {
                            continue;
                        }
                    }

                    // Coalesce: never pile up WM_WAKE_EVENT messages if UI thread is still painting
                    if bg
                        .frame_queued
                        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                        .is_ok()
                    {
                        if bg.cap_60fps.load(Ordering::Relaxed) {
                            next_warp_post =
                                (next_warp_post + Duration::from_micros(16_667)).max(now);
                        }
                        let posted = unsafe {
                            PostMessageW(
                                HWND(hwnd_raw as *mut _),
                                WM_WAKE_EVENT,
                                WPARAM(0),
                                LPARAM(0),
                            )
                            .is_ok()
                        };
                        if !posted {
                            bg.frame_queued.store(false, Ordering::Release);
                            std::thread::sleep(Duration::from_millis(16));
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
/// Uses `DwmGetWindowAttribute(DWMWA_EXTENDED_FRAME_BOUNDS)` so invisible DWM shadow borders
/// on normal maximized windows do NOT false-trigger when Windows Auto-Hide Taskbar is enabled.
pub fn is_fullscreen_app_active(our_hwnd: HWND) -> bool {
    unsafe {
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
        // Check monitor match BEFORE QUNS_* so a fullscreen game on Monitor 1 never hides lyrics on Monitor 2!
        if fg_mon != our_mon {
            return false;
        }

        let quns = SHQueryUserNotificationState().ok();
        if matches!(quns, Some(QUNS_RUNNING_D3D_FULL_SCREEN | QUNS_BUSY)) {
            return true;
        }

        let mut fg_rc = RECT::default();
        let got_rect = DwmGetWindowAttribute(
            fg,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut fg_rc as *mut RECT as *mut std::ffi::c_void,
            std::mem::size_of::<RECT>() as u32,
        )
        .is_ok()
            || GetWindowRect(fg, &mut fg_rc).is_ok();

        let mut mon_info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if got_rect && GetMonitorInfoW(fg_mon, &mut mon_info).as_bool() {
            let m = mon_info.rcMonitor;
            let w = mon_info.rcWork;
            // Covers full monitor bounds AND exceeds taskbar work area (or has zero border inset)
            let covers_monitor = fg_rc.left <= m.left
                && fg_rc.top <= m.top
                && fg_rc.right >= m.right
                && fg_rc.bottom >= m.bottom;
            if !covers_monitor {
                return false;
            }
            // If taskbar is auto-hidden (`rcWork == rcMonitor`), exclude normal maximized/resizable desktop windows
            // (`WS_CAPTION`, `WS_THICKFRAME`, or `IsZoomed`) so maximized browsers/editors never hide lyrics!
            if w.left == m.left && w.top == m.top && w.right == m.right && w.bottom == m.bottom {
                let style = GetWindowLongPtrW(fg, GWL_STYLE) as u32;
                if (style & WS_CAPTION.0) == WS_CAPTION.0
                    || (style & WS_THICKFRAME.0) == WS_THICKFRAME.0
                    || IsZoomed(fg).as_bool()
                {
                    return false;
                }
            }
            return true;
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

/// Clamps a resized window rectangle strictly inside `work` while keeping DPI-scaled width/height within limits.
pub fn clamp_sizing_rect_scaled(rc: &mut RECT, work: RECT, min_w: i32, min_h: i32) {
    rc.left = rc.left.max(work.left);
    rc.top = rc.top.max(work.top);
    rc.right = rc.right.min(work.right);
    rc.bottom = rc.bottom.min(work.bottom);

    if rc.right - rc.left < min_w {
        rc.right = (rc.left + min_w).min(work.right);
        rc.left = (rc.right - min_w).max(work.left);
    }
    if rc.bottom - rc.top < min_h {
        rc.bottom = (rc.top + min_h).min(work.bottom);
        rc.top = (rc.bottom - min_h).max(work.top);
    }
}

fn monitor_work_area_for_hwnd(hwnd: HWND) -> Option<RECT> {
    unsafe {
        let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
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
                // Check the top-right [Khóa & Ẩn] pill button BEFORE the 10px resize border
                // so the top 6px of the button is never hijacked by HTTOP/HTTOPRIGHT!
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

                let border = (10.0 * scale_dpi).round() as i32;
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
                                if !app.ui.fullscreen_hidden {
                                    acts.push(WindowAction::SetVisible(true));
                                }
                            }
                            if !app.ui.fullscreen_hidden {
                                app.show_toast("Float Lyric đang chạy ở khay hệ thống!");
                            }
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
                let actions = APP_STATE.with(|s| {
                    s.try_borrow_mut()
                        .ok()
                        .and_then(|mut g| {
                            g.as_mut().map(|app| {
                                app.renderer.resize(w, h, dpi);
                                app.ensure_pacer();
                                // Repaint 1 frame immediately after ResizeBuffers to prevent a 1-frame blank flash
                                app.tick_and_render()
                            })
                        })
                        .unwrap_or_default()
                });
                if !actions.is_empty() {
                    execute_window_actions(hwnd, actions);
                }
            }
            LRESULT(0)
        }
        WM_TIMER => {
            let tid = wparam.0;
            if tid == TIMER_PAUSE_FADE || tid == TIMER_CONFIG_SAVE {
                let _ = KillTimer(hwnd, tid);
            }
            if tid == TIMER_CONFIG_SAVE {
                APP_STATE.with(|s| {
                    if let Ok(mut g) = s.try_borrow_mut() {
                        if let Some(app) = g.as_mut() {
                            app.flush_pending_config_save();
                        }
                    }
                });
                return LRESULT(0);
            }
            let actions = APP_STATE.with(|s| {
                s.try_borrow_mut()
                    .ok()
                    .and_then(|mut g| {
                        g.as_mut().map(|app| {
                            if tid == TIMER_IDLE_POLL {
                                return app.poll_idle_state();
                            }
                            if tid == TIMER_PAUSE_FADE {
                                app.ui.pause_fade_timer_armed = false;
                                app.ensure_pacer();
                            } else if tid == TIMER_FS_POLL {
                                app.ui.last_fs_check = Instant::now() - Duration::from_secs(5);
                            } else if tid == TIMER_DSP_CC_GRACE {
                                app.dsp.grace_timer_armed = false;
                                let _ = KillTimer(hwnd, TIMER_DSP_CC_GRACE);
                            }
                            app.tick_and_render()
                        })
                    })
                    .unwrap_or_default()
            });
            if !actions.is_empty() {
                execute_window_actions(hwnd, actions);
            }
            LRESULT(0)
        }
        WM_DPICHANGED => {
            if lparam.0 == 0 {
                return LRESULT(0);
            }
            let dpi = (wparam.0 & 0xFFFF) as f32;
            let scale = (dpi / 96.0).max(1.0);
            let min_w = (MIN_WIN_W as f32 * scale).round() as i32;
            let max_w = (MAX_WIN_W as f32 * scale).round() as i32;
            let min_h = (MIN_WIN_H as f32 * scale).round() as i32;
            let max_h = (MAX_WIN_H as f32 * scale).round() as i32;
            let suggested = *(lparam.0 as *const RECT);
            let w = (suggested.right - suggested.left).clamp(min_w, max_w);
            let h = (suggested.bottom - suggested.top).clamp(min_h, max_h);
            let _ = SetWindowPos(
                hwnd,
                HWND(std::ptr::null_mut()),
                suggested.left,
                suggested.top,
                w,
                h,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            let mut crc = RECT::default();
            let (actual_w, actual_h) = if GetClientRect(hwnd, &mut crc).is_ok() {
                (
                    (crc.right - crc.left).max(64),
                    (crc.bottom - crc.top).max(64),
                )
            } else {
                (w, h)
            };
            let actions = APP_STATE.with(|s| {
                s.try_borrow_mut()
                    .ok()
                    .and_then(|mut g| {
                        g.as_mut().map(|app| {
                            app.cfg.width = actual_w.clamp(min_w, max_w);
                            app.cfg.height = actual_h.clamp(min_h, max_h);
                            app.renderer.resize(actual_w as u32, actual_h as u32, dpi);
                            app.ensure_pacer();
                            app.tick_and_render()
                        })
                    })
                    .unwrap_or_default()
            });
            if !actions.is_empty() {
                execute_window_actions(hwnd, actions);
            }
            LRESULT(0)
        }
        WM_GETMINMAXINFO => {
            let mmi = lparam.0 as *mut MINMAXINFO;
            if !mmi.is_null() {
                let (min_w, max_w, min_h, max_h) = dpi_scaled_bounds(hwnd);
                (*mmi).ptMinTrackSize = POINT { x: min_w, y: min_h };
                (*mmi).ptMaxTrackSize = POINT { x: max_w, y: max_h };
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
        WM_ENTERSIZEMOVE => {
            APP_STATE.with(|s| {
                if let Ok(mut g) = s.try_borrow_mut() {
                    if let Some(app) = g.as_mut() {
                        app.ui.in_size_move = true;
                    }
                }
            });
            LRESULT(0)
        }
        WM_SIZING => {
            let rc_ptr = lparam.0 as *mut RECT;
            if !rc_ptr.is_null() {
                // Anchor resize clamping to the window's own monitor (never cursor monitor)
                // so dragging a border 1px across a multi-monitor seam never teleports the window!
                if let Some(work) = monitor_work_area_for_hwnd(hwnd) {
                    let (min_w, _, min_h, _) = dpi_scaled_bounds(hwnd);
                    clamp_sizing_rect_scaled(&mut *rc_ptr, work, min_w, min_h);
                }
            }
            LRESULT(1)
        }
        WM_EXITSIZEMOVE => {
            let mut rc = RECT::default();
            if GetWindowRect(hwnd, &mut rc).is_ok() {
                let (min_w, max_w, min_h, max_h) = dpi_scaled_bounds(hwnd);
                APP_STATE.with(|s| {
                    if let Ok(mut g) = s.try_borrow_mut() {
                        if let Some(app) = g.as_mut() {
                            app.ui.in_size_move = false;
                            app.cfg.x = rc.left;
                            app.cfg.y = rc.top;
                            app.cfg.width = (rc.right - rc.left).clamp(min_w, max_w);
                            app.cfg.height = (rc.bottom - rc.top).clamp(min_h, max_h);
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
            // Query exact path length first so long paths (>1024 UTF-16 chars) are never silently truncated
            let needed = DragQueryFileW(hdrop, 0, None) as usize;
            let path_opt = if needed > 0 && needed <= 32_768 {
                let mut buf = vec![0u16; needed + 1];
                let got = DragQueryFileW(hdrop, 0, Some(&mut buf)) as usize;
                (got > 0).then(|| String::from_utf16_lossy(&buf[..got]))
            } else {
                None
            };
            DragFinish(hdrop);
            if let Some(path_str) = path_opt {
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
        WM_POWERBROADCAST => {
            let ev = wparam.0 as u32;
            if ev == PBT_APMRESUMEAUTOMATIC || ev == PBT_APMRESUMESUSPEND {
                APP_STATE.with(|s| {
                    if let Ok(mut g) = s.try_borrow_mut() {
                        if let Some(app) = g.as_mut() {
                            app.renderer.recover_after_resume();
                            app.smtc_ctrl.notify_resume();
                            app.audio_ctrl.notify_resume();
                            app.last_frame_instant = Instant::now();
                            app.ensure_pacer();
                        }
                    }
                });
            }
            LRESULT(1)
        }
        WM_DISPLAYCHANGE => {
            let mut rc = RECT::default();
            if GetWindowRect(hwnd, &mut rc).is_ok() {
                let dpi = GetDpiForWindow(hwnd) as f32;
                let (min_w, max_w, min_h, max_h) = dpi_scaled_bounds(hwnd);
                let w = (rc.right - rc.left).clamp(min_w, max_w);
                let h = (rc.bottom - rc.top).clamp(min_h, max_h);
                let pinned_corner = APP_STATE.with(|s| {
                    s.try_borrow()
                        .ok()
                        .and_then(|g| g.as_ref().map(|a| a.cfg.corner.clone()))
                        .unwrap_or_default()
                });
                let (cx, cy) = if !pinned_corner.is_empty() {
                    compute_corner_pos(Some(hwnd), &pinned_corner, w, h)
                } else {
                    clamp_to_visible_monitor(rc.left, rc.top, w, h)
                };
                if cx != rc.left || cy != rc.top || w != (rc.right - rc.left) || h != (rc.bottom - rc.top) {
                    let _ = SetWindowPos(
                        hwnd,
                        HWND(std::ptr::null_mut()),
                        cx,
                        cy,
                        w,
                        h,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
                APP_STATE.with(|s| {
                    if let Ok(mut g) = s.try_borrow_mut() {
                        if let Some(app) = g.as_mut() {
                            if cx != app.cfg.x || cy != app.cfg.y {
                                app.cfg.x = cx;
                                app.cfg.y = cy;
                                save_config(&app.cfg);
                            }
                            app.renderer.recover_after_resume();
                            app.renderer.resize(w as u32, h as u32, dpi);
                            app.ensure_pacer();
                        }
                    }
                });
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            let _ = KillTimer(hwnd, TIMER_PAUSE_FADE);
            let _ = KillTimer(hwnd, TIMER_FS_POLL);
            let _ = KillTimer(hwnd, TIMER_IDLE_POLL);
            let _ = KillTimer(hwnd, TIMER_CONFIG_SAVE);
            let _ = KillTimer(hwnd, TIMER_DSP_CC_GRACE);
            APP_STATE.with(|s| {
                if let Ok(mut g) = s.try_borrow_mut() {
                    if let Some(app) = g.as_mut() {
                        app.flush_pending_config_save();
                        app.flush_dsp_word_cache();
                        app.pacer.stop();
                        app.smtc_ctrl.stop();
                        app.audio_ctrl.shutdown();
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
