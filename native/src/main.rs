#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod bridge_http;
mod config;
mod logger;
mod lrc;
mod lyrics;
mod providers;
mod renderer;
mod smtc;
mod zlib_inflate;

use bridge_http::ExtensionMediaPacket;
use config::{
    app_data_dir, cache_dir, is_autostart_enabled, load_config, prune_disk_cache, save_config,
    set_autostart_enabled, AppConfig, DisplayMode, ThemeId,
};
use lrc::{
    compute_organic_flow_x, compute_word_emphasis, detect_lyric_format, get_launch_seed,
    parse_any_lyrics, parse_lrc_full, parse_youtube_captions_full, split_line_into_words,
    LyricFormat, LyricWordBubble, SyncedLine, SHOWCASE_ENHANCED_LRC,
};
use lyrics::{
    clear_cached_entry, clear_manual_override, has_manual_override, save_manual_override,
    track_signature, LyricsFetcher, MatchedLyrics,
};
use renderer::{Direct2DRenderer, RenderSnapshot};
use smtc::{friendly_app_label, SmtcController, SmtcSnapshot};
use std::cell::RefCell;
use std::fs;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HINSTANCE, HWND, LPARAM, LRESULT, POINT,
    RECT, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MonitorFromRect, MonitorFromWindow, MONITORINFO,
    MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{
    GetDpiForWindow, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
};
use windows::Win32::UI::Shell::{
    DragAcceptFiles, DragFinish, DragQueryFileW, SHQueryUserNotificationState, ShellExecuteW,
    Shell_NotifyIconW, HDROP, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE,
    NOTIFYICONDATAW, QUNS_BUSY, QUNS_RUNNING_D3D_FULL_SCREEN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, FindWindowW, GetCursorPos, GetMessageW, GetWindowLongPtrW, GetWindowRect,
    KillTimer, LoadCursorW, LoadIconW, PostMessageW, PostQuitMessage, RegisterClassExW,
    RegisterWindowMessageW, SetForegroundWindow, SetTimer, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, TrackPopupMenu, TranslateMessage, CS_HREDRAW, CS_VREDRAW, GWL_EXSTYLE, HTBOTTOM,
    HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCAPTION, HTCLIENT, HTLEFT, HTRIGHT, HTTOP, HTTOPLEFT,
    HTTOPRIGHT, HTTRANSPARENT, HWND_NOTOPMOST, HWND_TOPMOST, IDC_ARROW, IDI_APPLICATION,
    MF_CHECKED, MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, MINMAXINFO, MSG,
    SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SW_HIDE,
    SW_SHOWNOACTIVATE, SW_SHOWNORMAL, TPM_BOTTOMALIGN, TPM_RIGHTBUTTON, WM_APP, WM_COMMAND,
    WM_CONTEXTMENU, WM_DESTROY, WM_DPICHANGED, WM_DROPFILES, WM_EXITSIZEMOVE, WM_GETMINMAXINFO,
    WM_HOTKEY, WM_LBUTTONUP, WM_MOVING, WM_NCHITTEST, WM_NULL, WM_RBUTTONUP, WM_SIZE, WM_SIZING,
    WM_TIMER, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP, WS_VISIBLE,
};

const MIN_WIN_W: i32 = 240;
const MAX_WIN_W: i32 = 1200;
const MIN_WIN_H: i32 = 95;
const MAX_WIN_H: i32 = 800;
const EDGE_SNAP_THRESHOLD: i32 = 16;
const EDGE_SNAP_MARGIN: i32 = 10;
const EXT_WATCHDOG_MS: u64 = 2800;

const TIMER_FRAME: usize = 1;
const WM_TRAY_ICON: u32 = WM_APP + 1;
const WM_WAKE_EVENT: u32 = WM_APP + 2;
const WM_SHOW_EXISTING: u32 = WM_APP + 3;

static TASKBAR_CREATED_MSG: AtomicU32 = AtomicU32::new(0);

// Global hotkey IDs
const HK_TOGGLE_LOCK: i32 = 1;
const HK_TOGGLE_VISIBLE: i32 = 2;
const HK_OFFSET_MINUS: i32 = 3;
const HK_OFFSET_PLUS: i32 = 4;

// Context / Tray menu command IDs
const CMD_TOGGLE_LOCK: usize = 1001;
const CMD_TOGGLE_VISIBLE: usize = 1002;
const CMD_TOGGLE_PLAY: usize = 1003;
const CMD_TOGGLE_SHOWCASE: usize = 1004;
const CMD_MODE_KINETIC: usize = 1005;
const CMD_MODE_SCROLL: usize = 1006;
const CMD_MODE_KARAOKE: usize = 1007;
const CMD_TOGGLE_FX: usize = 1008;
const CMD_TOGGLE_TRANSLATION: usize = 1009;
const CMD_CORNER_BR: usize = 1010;
const CMD_CORNER_BL: usize = 1011;
const CMD_CORNER_TR: usize = 1012;
const CMD_CORNER_TL: usize = 1013;
const CMD_THEME_CLASSIC: usize = 1020;
const CMD_THEME_TEAL: usize = 1021;
const CMD_THEME_TWILIGHT: usize = 1022;
const CMD_SCALE_80: usize = 1030;
const CMD_SCALE_90: usize = 1031;
const CMD_SCALE_100: usize = 1032;
const CMD_SCALE_115: usize = 1033;
const CMD_SCALE_130: usize = 1034;
const CMD_SPEED_SLOW: usize = 1040;
const CMD_SPEED_NORM: usize = 1041;
const CMD_SPEED_FAST: usize = 1042;
const CMD_BG_0: usize = 1050;
const CMD_BG_20: usize = 1051;
const CMD_BG_40: usize = 1052;
const CMD_OFFSET_M250: usize = 1060;
const CMD_OFFSET_M100: usize = 1061;
const CMD_OFFSET_ZERO: usize = 1062;
const CMD_OFFSET_P100: usize = 1063;
const CMD_OFFSET_P250: usize = 1064;
const CMD_TOGGLE_AUTOHIDE: usize = 1070;
const CMD_TOGGLE_HEADER: usize = 1071;
const CMD_TOGGLE_TOPMOST: usize = 1072;
const CMD_TOGGLE_AUTOSTART: usize = 1073;
const CMD_TOGGLE_FULLSCREEN_HIDE: usize = 1074;
const CMD_TOGGLE_HOVER_FADE: usize = 1075;
const CMD_PROV_AMLL: usize = 1082;
const CMD_PROV_LRCLIB: usize = 1083;
const CMD_PROV_NETEASE: usize = 1084;
const CMD_PROV_KUGOU: usize = 1085;
const CMD_REFETCH_LYRICS: usize = 1078;
const CMD_CLEAR_OVERRIDE: usize = 1079;
const CMD_CLEAR_CACHE: usize = 1080;
const CMD_OPEN_DATA_DIR: usize = 1081;
const CMD_QUIT: usize = 1099;

// Dynamic SMTC source filtering menu IDs
const CMD_SMTC_AUTO: usize = 1100;
const CMD_SMTC_BLOCK_CURRENT: usize = 1101;
const CMD_SMTC_CLEAR_BLOCKED: usize = 1102;
const CMD_SMTC_PIN_BASE: usize = 1110;
const CMD_SMTC_PIN_MAX: usize = 1126;

struct LyricsReadyMsg {
    lookup_token: u64,
    matched: Option<MatchedLyrics>,
}

struct MediaClock {
    base_pos: f64,
    anchor: Instant,
    is_playing: bool,
    duration: f64,
}

impl MediaClock {
    fn new() -> Self {
        Self {
            base_pos: 0.0,
            anchor: Instant::now(),
            is_playing: false,
            duration: 0.0,
        }
    }

    fn current_time(&self) -> f64 {
        if !self.is_playing {
            return self.base_pos;
        }
        let elapsed = self.anchor.elapsed().as_secs_f64();
        let t = self.base_pos + elapsed;
        if self.duration > 5.0 {
            t.min(self.duration)
        } else {
            t
        }
    }

    fn sync_position(&mut self, pos: f64, last_updated_unix_ms: Option<i64>, force_snap: bool) {
        if !pos.is_finite() || pos < 0.0 {
            return;
        }
        let mut target = pos;
        if self.is_playing {
            if let Some(updated_ms) = last_updated_unix_ms {
                let now_ms = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_millis() as i64)
                    .unwrap_or(updated_ms);
                let lag = (now_ms - updated_ms) as f64 / 1000.0;
                // Bound lag by track duration (not hardcoded 180s!) so >3min songs never jump back to 0:00
                let max_lag = if self.duration > 5.0 {
                    self.duration + 10.0
                } else {
                    1800.0
                };
                if lag > 0.0 && lag < max_lag {
                    target += lag;
                }
            }
        }
        if self.duration > 5.0 {
            target = target.min(self.duration);
        }

        let cur = self.current_time();
        let drift = (target - cur).abs();
        if force_snap || !self.is_playing || drift > 0.45 {
            self.base_pos = target;
            self.anchor = Instant::now();
        } else if drift > 0.09 {
            self.base_pos = cur + (target - cur) * 0.35;
            self.anchor = Instant::now();
        }
    }

    fn set_playing(&mut self, playing: bool) {
        let cur = self.current_time();
        self.base_pos = cur;
        self.anchor = Instant::now();
        self.is_playing = playing;
    }

    fn reset(&mut self, pos: f64, playing: bool, duration: f64) {
        self.base_pos = pos.max(0.0);
        self.anchor = Instant::now();
        self.is_playing = playing;
        self.duration = duration.max(0.0);
    }
}

struct AppState {
    hwnd: HWND,
    hinstance: HINSTANCE,
    cfg: AppConfig,
    visible: bool,
    renderer: Direct2DRenderer,
    clock: MediaClock,
    start_instant: Instant,
    last_frame_instant: Instant,
    timer_active: bool,

    // Current track & lyrics
    track_title: String,
    track_artist: String,
    track_sig: String,
    source_badge: String,
    status_hint: String,
    bubbles: Vec<LyricWordBubble>,
    lines: Vec<SyncedLine>,
    is_live_wall_mode: bool,
    live_seq: u64,
    last_live_caption: String,
    current_offset_ms: i32,
    lookup_token: u64,
    showcase_active: bool,
    has_manual_override: bool,
    playback_stopped: bool,

    // Source arbitration (YouTube Extension takes priority while fresh)
    last_ext_update: Option<Instant>,
    last_ext_video_id: String,
    ext_driving: bool,
    active_ext_tab_id: Option<i64>,
    active_ext_playing_at: Option<Instant>,
    ext_has_captions: bool,
    was_in_ad: bool,
    latest_smtc_snapshot: Option<SmtcSnapshot>,
    current_smtc_app_id: String,
    menu_smtc_apps: Vec<String>,

    // Smooth pause fade, locked hover-dim, fullscreen auto-hide & toast
    paused_since: Option<Instant>,
    paused_fade_alpha: f32,
    hover_dim_alpha: f32,
    chrome_alpha: f32,
    last_fs_check: Instant,
    in_fullscreen_app: bool,
    toast_text: String,
    toast_until: Option<Instant>,

    // Async background channels
    rt: tokio::runtime::Runtime,
    fetcher: Arc<LyricsFetcher>,
    smtc_ctrl: SmtcController,
    smtc_rx: UnboundedReceiver<SmtcSnapshot>,
    ext_rx: UnboundedReceiver<ExtensionMediaPacket>,
    lyrics_tx: UnboundedSender<LyricsReadyMsg>,
    lyrics_rx: UnboundedReceiver<LyricsReadyMsg>,
    notice_rx: UnboundedReceiver<String>,
}

thread_local! {
    static APP_STATE: RefCell<Option<AppState>> = const { RefCell::new(None) };
}

impl AppState {
    fn show_toast(&mut self, msg: impl Into<String>) {
        self.toast_text = msg.into();
        self.toast_until = Some(Instant::now() + Duration::from_millis(2300));
        self.ensure_timer();
    }

    fn ensure_timer(&mut self) {
        if !self.timer_active && self.visible {
            unsafe {
                let _ = SetTimer(self.hwnd, TIMER_FRAME, 16, None);
            }
            self.timer_active = true;
            self.last_frame_instant = Instant::now();
        }
    }

    fn stop_timer(&mut self) {
        if self.timer_active {
            unsafe {
                let _ = KillTimer(self.hwnd, TIMER_FRAME);
            }
            self.timer_active = false;
        }
    }

    fn apply_lock_style(&mut self, locked: bool, notify: bool) {
        self.cfg.locked = locked;
        save_config(&self.cfg);
        unsafe {
            let mut ex = GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE);
            if locked {
                ex |= (WS_EX_TRANSPARENT.0 | WS_EX_LAYERED.0 | WS_EX_NOACTIVATE.0) as isize;
            } else {
                ex &= !(WS_EX_TRANSPARENT.0 | WS_EX_LAYERED.0 | WS_EX_NOACTIVATE.0) as isize;
            }
            SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, ex);
            let _ = SetWindowPos(
                self.hwnd,
                if self.cfg.always_on_top {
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
        if notify {
            self.show_toast(if locked {
                "Đã khóa xuyên chuột & ẩn khung · Ctrl+Alt+L để mở"
            } else {
                "Đã mở khóa — Kéo khung đặt góc hoặc chuột phải để chỉnh"
            });
        }
        if locked {
            self.chrome_alpha = 0.0;
        }
        self.ensure_timer();
    }

    fn clear_stopped_playback(&mut self) {
        self.lookup_token += 1;
        self.clock.reset(0.0, false, 0.0);
        self.bubbles.clear();
        self.lines.clear();
        self.renderer.clear_word_cache();
        self.track_title.clear();
        self.track_artist.clear();
        self.track_sig.clear();
        self.source_badge.clear();
        self.last_ext_video_id.clear();
        self.last_ext_update = None;
        self.ext_driving = false;
        self.ext_has_captions = false;
        self.was_in_ad = false;
        self.has_manual_override = false;
        self.is_live_wall_mode = false;
        self.playback_stopped = true;
        self.status_hint =
            "Đang chờ nhạc từ YouTube / Spotify...\nChuột phải để chạy thử hoặc tùy chỉnh"
                .to_string();
        self.ensure_timer();
    }

    fn apply_smtc_snapshot(&mut self, snap: SmtcSnapshot) {
        self.current_smtc_app_id = snap.source_app_id.clone();

        if snap.is_stopped {
            if !self.track_sig.is_empty() || !self.bubbles.is_empty() {
                self.clear_stopped_playback();
            }
            return;
        }

        self.playback_stopped = false;
        let sig = track_signature(&snap.title, &snap.artist);
        let changed = sig != self.track_sig;

        if changed {
            self.track_title = snap.title.clone();
            self.track_artist = snap.artist.clone();
            self.track_sig = sig.clone();
            self.is_live_wall_mode = false;
            self.ext_has_captions = false;
            self.has_manual_override = has_manual_override(&sig);
            self.last_ext_video_id.clear();
            self.current_offset_ms = *self.cfg.track_offsets.get(&sig).unwrap_or(&0);
            self.bubbles.clear();
            self.lines.clear();
            self.renderer.clear_word_cache();
            self.source_badge = friendly_app_label(&snap.source_app_id);
            self.clock.reset(snap.position, snap.is_playing, snap.duration);
            if snap.is_playing {
                self.clock
                    .sync_position(snap.position, Some(snap.last_updated_unix_ms), true);
            }
            self.trigger_async_lyrics_lookup(
                snap.title,
                snap.artist,
                snap.album,
                snap.duration,
                false,
            );
        } else {
            if snap.duration > 5.0 {
                self.clock.duration = snap.duration;
            }
            self.clock.set_playing(snap.is_playing);
            self.clock
                .sync_position(snap.position, Some(snap.last_updated_unix_ms), false);
        }

        self.ensure_timer();
    }

    fn apply_topmost(&mut self, topmost: bool) {
        self.cfg.always_on_top = topmost;
        save_config(&self.cfg);
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                if topmost { HWND_TOPMOST } else { HWND_NOTOPMOST },
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
        self.show_toast(if topmost {
            "Đã bật Luôn nổi trên cùng"
        } else {
            "Đã tắt Luôn nổi trên cùng"
        });
    }

    fn snap_to_corner(&mut self, corner: &str) {
        self.cfg.corner = corner.to_string();
        let (x, y) = compute_corner_pos(Some(self.hwnd), corner, self.cfg.width, self.cfg.height);
        self.cfg.x = x;
        self.cfg.y = y;
        self.cfg.has_saved_pos = true;
        save_config(&self.cfg);
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                HWND(std::ptr::null_mut()),
                x,
                y,
                self.cfg.width,
                self.cfg.height,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        self.ensure_timer();
    }

    fn adjust_offset(&mut self, delta_ms: i32, reset: bool) {
        let next = if reset {
            0
        } else {
            (self.current_offset_ms + delta_ms).clamp(-5000, 5000)
        };
        self.current_offset_ms = next;
        if !self.track_sig.is_empty() {
            if next == 0 {
                self.cfg.track_offsets.remove(&self.track_sig);
            } else {
                self.cfg.track_offsets.insert(self.track_sig.clone(), next);
            }
            save_config(&self.cfg);
        }
        self.show_toast(format!(
            "Bù trễ lời: {}{:.2}s",
            if next >= 0 { "+" } else { "" },
            next as f64 / 1000.0
        ));
    }

    fn toggle_showcase(&mut self) {
        if self.showcase_active {
            self.showcase_active = false;
            self.clear_stopped_playback();
            self.show_toast("Đã tắt chạy thử · Quay lại tự bắt nhạc");
        } else {
            self.showcase_active = true;
            self.playback_stopped = false;
            self.is_live_wall_mode = false;
            self.track_title = "Đêm Cực Quang".to_string();
            self.track_artist = "Chế độ chạy thử · Enhanced LRC".to_string();
            self.track_sig = "showcase".to_string();
            self.source_badge = "Chạy thử".to_string();
            self.current_offset_ms = 0;
            let synced = parse_lrc_full(SHOWCASE_ENHANCED_LRC, 35.0);
            self.bubbles = synced.bubbles;
            self.lines = synced.lines;
            self.renderer.clear_word_cache();
            self.clock.reset(0.0, true, 35.0);
            self.paused_since = None;
            self.paused_fade_alpha = 1.0;
            self.show_toast("Đang chạy thử hiệu ứng lời nhạc (Enhanced LRC)");
        }
        self.ensure_timer();
    }

    fn trigger_async_lyrics_lookup(
        &mut self,
        title: String,
        artist: String,
        album: String,
        duration: f64,
        bypass_cache: bool,
    ) {
        self.lookup_token += 1;
        let token = self.lookup_token;
        let fetcher = self.fetcher.clone();
        let pcfg = self.cfg.provider_config();
        let tx = self.lyrics_tx.clone();
        let hwnd_raw = self.hwnd.0 as isize;
        self.status_hint = format!("Đang tìm lời: {title}...");

        self.rt.spawn(async move {
            let matched = fetcher
                .match_track(&title, &artist, &album, duration, bypass_cache, pcfg)
                .await;
            let _ = tx.send(LyricsReadyMsg {
                lookup_token: token,
                matched,
            });
            unsafe {
                let _ = PostMessageW(HWND(hwnd_raw as *mut _), WM_WAKE_EVENT, WPARAM(0), LPARAM(0));
            }
        });
    }

    fn apply_dropped_lrc_file(&mut self, path_str: &str) {
        let lower = path_str.to_lowercase();
        if !lower.ends_with(".lrc")
            && !lower.ends_with(".txt")
            && !lower.ends_with(".ttml")
            && !lower.ends_with(".yrc")
            && !lower.ends_with(".krc")
        {
            self.show_toast("Hỗ trợ kéo thả tệp .lrc, .ttml, .yrc, .krc hoặc .txt");
            return;
        }
        let Ok(raw_bytes) = fs::read(path_str) else {
            self.show_toast("Không đọc được tệp lời nhạc");
            return;
        };

        // Support both plain UTF-8 KRC and encrypted binary `krc1` files!
        let decoded_str = if raw_bytes.starts_with(b"krc1") {
            match zlib_inflate::decrypt_kugou_krc_bytes(&raw_bytes) {
                Some(s) => s,
                None => {
                    self.show_toast("Không giải mã được tệp .krc");
                    return;
                }
            }
        } else {
            match String::from_utf8(raw_bytes) {
                Ok(s) => s,
                Err(_) => {
                    self.show_toast("Tệp lời nhạc phải dùng mã hóa UTF-8");
                    return;
                }
            }
        };

        let cleaned = decoded_str.trim_start_matches('\u{feff}').trim();
        if cleaned.is_empty() {
            return;
        }

        let fmt = detect_lyric_format(cleaned);
        let dur = if self.clock.duration > 5.0 { self.clock.duration } else { 180.0 };
        let parsed = parse_any_lyrics(cleaned, fmt, None, dur);
        if parsed.bubbles.is_empty() {
            self.show_toast("Tệp không có dòng lời hợp lệ");
            return;
        }

        if !self.track_sig.is_empty() {
            save_manual_override(&self.track_sig, cleaned);
        }
        self.lookup_token += 1;
        self.showcase_active = false;
        self.is_live_wall_mode = false;
        self.ext_has_captions = false;
        self.has_manual_override = true;
        self.bubbles = parsed.bubbles;
        self.lines = parsed.lines;
        self.renderer.clear_word_cache();
        self.source_badge = match fmt {
            LyricFormat::Ttml => "TTML Cục Bộ".to_string(),
            LyricFormat::Yrc => "YRC Cục Bộ".to_string(),
            LyricFormat::Krc => "KRC Cục Bộ".to_string(),
            LyricFormat::Lrc => "LRC Cục Bộ".to_string(),
            LyricFormat::Plain => "Lời Cục Bộ (Ước lượng)".to_string(),
        };
        self.status_hint.clear();
        self.show_toast("Đã gán & lưu tệp lời cho bài này!");
    }

    fn process_incoming_events(&mut self) {
        // 0. Drain startup/background warning notices (e.g. port bind conflict)
        while let Ok(notice) = self.notice_rx.try_recv() {
            self.show_toast(notice);
        }

        // 1. Drain completed async lyric lookups
        while let Ok(msg) = self.lyrics_rx.try_recv() {
            if msg.lookup_token != self.lookup_token || self.showcase_active {
                continue;
            }
            if let Some(m) = msg.matched {
                self.is_live_wall_mode = false;
                self.has_manual_override = m.provider == "override";
                let fmt = if m.is_plain { LyricFormat::Plain } else { m.format };
                let synced = parse_any_lyrics(
                    &m.raw_lrc,
                    fmt,
                    m.secondary_lrc.as_deref(),
                    m.duration,
                );
                self.bubbles = synced.bubbles;
                self.lines = synced.lines;
                self.renderer.clear_word_cache();
                self.source_badge = match m.provider.as_str() {
                    "override" => "LRC Cục Bộ".to_string(),
                    "amll_ttml" => "AMLL TTML".to_string(),
                    "netease_yrc" => "NetEase YRC".to_string(),
                    "kugou_krc" => "Kugou KRC".to_string(),
                    "cache:amll_ttml" => "Cache (AMLL)".to_string(),
                    "cache:netease_yrc" => "Cache (NetEase YRC)".to_string(),
                    "cache:netease" => "Cache (NetEase)".to_string(),
                    "cache:kugou_krc" => "Cache (Kugou KRC)".to_string(),
                    "cache:kugou" => "Cache (Kugou)".to_string(),
                    "cache:lrclib_plain" => "Cache (Ước lượng)".to_string(),
                    p if p.starts_with("cache") => "Cache (LRCLIB)".to_string(),
                    "netease" => {
                        if m.secondary_lrc.is_some() {
                            "NetEase (+Dịch)".to_string()
                        } else {
                            "NetEase".to_string()
                        }
                    }
                    "kugou" => "Kugou".to_string(),
                    "lrclib_title" => "LRCLIB (Tên bài)".to_string(),
                    "lrclib_plain" => "LRCLIB (Ước lượng)".to_string(),
                    _ => "LRCLIB".to_string(),
                };
                self.status_hint.clear();
            } else if !self.ext_has_captions {
                self.status_hint =
                    "Chưa tìm thấy lời · Bật CC YouTube hoặc kéo thả file .lrc vào đây".to_string();
            }
            self.ensure_timer();
        }

        // 2. Drain YouTube CC / Web Extension packets (HIGHEST PRIORITY while active!)
        let mut ext_packets = Vec::new();
        while let Ok(pkt) = self.ext_rx.try_recv() {
            ext_packets.push(pkt);
        }
        for pkt in ext_packets {
            if self.showcase_active {
                continue;
            }

            // Immediate stop signal sent when YouTube / Web Music tab is closed or navigated away!
            if pkt.is_stopped {
                let matches_active = pkt.tab_id.is_none()
                    || self.active_ext_tab_id.is_none()
                    || pkt.tab_id == self.active_ext_tab_id;
                if matches_active {
                    self.active_ext_tab_id = None;
                    self.active_ext_playing_at = None;
                    self.ext_driving = false;
                    self.last_ext_update = None;
                    // Fall back immediately to another playing SMTC app if any, else clear lyrics cleanly!
                    if let Some(smtc_snap) = self
                        .latest_smtc_snapshot
                        .clone()
                        .filter(|s| s.is_playing && !s.is_stopped)
                    {
                        self.apply_smtc_snapshot(smtc_snap);
                    } else {
                        self.clear_stopped_playback();
                    }
                }
                continue;
            }

            // Native-side multi-tab arbitration: prevent a paused background tab from hijacking an active playing tab
            if let Some(tid) = pkt.tab_id {
                if pkt.is_playing && !pkt.is_ad {
                    self.active_ext_tab_id = Some(tid);
                    self.active_ext_playing_at = Some(Instant::now());
                } else if self.active_ext_tab_id.is_some_and(|active| active != tid)
                    && self
                        .active_ext_playing_at
                        .is_some_and(|t| t.elapsed() < Duration::from_millis(2500))
                {
                    continue;
                }
            }
            self.last_ext_update = Some(Instant::now());
            self.ext_driving = true;
            self.playback_stopped = false;

            // Skip YouTube ads cleanly without overwriting main track position
            if pkt.is_ad {
                self.was_in_ad = true;
                self.clock.set_playing(false);
                self.status_hint = "Đang phát quảng cáo YouTube...".to_string();
                self.ensure_timer();
                continue;
            }

            let exited_ad = self.was_in_ad;
            if exited_ad {
                self.was_in_ad = false;
                if self.status_hint.contains("quảng cáo") {
                    self.status_hint.clear();
                }
            }

            let video_changed = !pkt.video_id.is_empty() && pkt.video_id != self.last_ext_video_id;
            if video_changed {
                self.last_ext_video_id = pkt.video_id.clone();
                self.ext_has_captions = false;
                self.last_live_caption.clear();
                self.is_live_wall_mode = false;
                self.track_title = pkt.title.clone();
                self.track_artist = pkt.artist.clone();
                self.track_sig = track_signature(&pkt.title, &pkt.artist);
                self.has_manual_override = has_manual_override(&self.track_sig);
                self.current_offset_ms = *self.cfg.track_offsets.get(&self.track_sig).unwrap_or(&0);
                if let Some(ref site) = pkt.source_site {
                    if !site.is_empty() {
                        self.source_badge = site.clone();
                    }
                }
                self.bubbles.clear();
                self.lines.clear();
                self.renderer.clear_word_cache();
                self.clock.reset(pkt.position, pkt.is_playing, pkt.duration);

                if (self.has_manual_override || pkt.captions.as_ref().is_none_or(|c| c.is_empty()))
                    && !pkt.title.is_empty()
                {
                    self.trigger_async_lyrics_lookup(
                        pkt.title.clone(),
                        pkt.artist.clone(),
                        String::new(),
                        pkt.duration,
                        false,
                    );
                }
            } else {
                if pkt.duration > 5.0 {
                    self.clock.duration = pkt.duration;
                }
                self.clock.set_playing(pkt.is_playing);
                self.clock.sync_position(pkt.position, None, exited_ad);
            }

            // Full YouTube CC captions array arrived! Overrides online search unless user saved a manual .lrc override!
            if !self.has_manual_override {
                if let Some(ref cues) = pkt.captions {
                    if !cues.is_empty() {
                        let parsed = parse_youtube_captions_full(cues);
                        if !parsed.bubbles.is_empty() {
                            self.lookup_token += 1;
                            self.is_live_wall_mode = false;
                            self.ext_has_captions = true;
                            self.bubbles = parsed.bubbles;
                            self.lines = parsed.lines;
                            self.renderer.clear_word_cache();
                            self.source_badge = match pkt.captions_lang.as_deref() {
                                Some(lang) if !lang.is_empty() => format!("YouTube CC ({lang})"),
                                _ => "YouTube CC".to_string(),
                            };
                            self.status_hint.clear();
                        }
                    }
                }
            }

            // Live CC DOM fallback (when YouTube pot token blocked json3 but user turned CC on!)
            if !self.ext_has_captions && !self.has_manual_override {
                if let Some(ref live_txt) = pkt.live_caption_text {
                    let clean = live_txt.trim();
                    if !clean.is_empty() && clean != self.last_live_caption {
                        let new_part = if let Some(rest) = clean.strip_prefix(&self.last_live_caption)
                        {
                            rest.trim()
                        } else {
                            clean
                        };
                        self.last_live_caption = clean.to_string();
                        let words = split_line_into_words(new_part);
                        if !words.is_empty() {
                            if !self.is_live_wall_mode {
                                self.bubbles.clear();
                                self.lines.clear();
                                self.renderer.clear_word_cache();
                                self.is_live_wall_mode = true;
                                self.source_badge = "YouTube CC Live".to_string();
                                self.status_hint.clear();
                            }
                            let now_sec = self.start_instant.elapsed().as_secs_f64();
                            let w_count = words.len();
                            let line_idx = self.live_seq as usize;
                            for (i, w_text) in words.into_iter().enumerate() {
                                self.live_seq += 1;
                                let seq = self.live_seq;
                                let emphasis =
                                    compute_word_emphasis(&w_text, 0.45, 0.45, i + 1 == w_count);
                                let flow_x = compute_organic_flow_x(seq as usize, emphasis);
                                self.bubbles.push(LyricWordBubble {
                                    id: 1_000_000 + seq,
                                    text: w_text,
                                    start_time: now_sec + i as f64 * 0.16,
                                    end_time: now_sec + 3.0,
                                    line_index: line_idx,
                                    emphasis,
                                    flow_x,
                                    seed: get_launch_seed(seq as usize),
                                    spawn_wall_sec: Some(now_sec + i as f64 * 0.14),
                                });
                            }
                            if self.bubbles.len() > 40 {
                                let drop_n = self.bubbles.len() - 40;
                                self.bubbles.drain(0..drop_n);
                            }
                        }
                    }
                }
            }

            self.ensure_timer();
        }

        // 3. Drain Windows SMTC packets — ALWAYS cache latest_smtc_snapshot so we never lose Stop events!
        let ext_is_fresh = self
            .last_ext_update
            .is_some_and(|t| t.elapsed() < Duration::from_millis(EXT_WATCHDOG_MS));

        let mut smtc_packets = Vec::new();
        while let Ok(s) = self.smtc_rx.try_recv() {
            smtc_packets.push(s);
        }
        for snap in smtc_packets {
            self.latest_smtc_snapshot = Some(snap.clone());
            if self.showcase_active || ext_is_fresh {
                continue;
            }
            self.ext_driving = false;
            self.apply_smtc_snapshot(snap);
        }
    }

    fn is_cursor_inside_window(&self) -> bool {
        unsafe {
            let mut pt = POINT::default();
            let mut rc = RECT::default();
            if GetCursorPos(&mut pt).is_ok() && GetWindowRect(self.hwnd, &mut rc).is_ok() {
                return pt.x >= rc.left && pt.x <= rc.right && pt.y >= rc.top && pt.y <= rc.bottom;
            }
        }
        false
    }

    fn tick_and_render(&mut self) {
        self.process_incoming_events();

        let now = Instant::now();
        let dt = (now - self.last_frame_instant).as_secs_f32().clamp(0.001, 0.05);
        self.last_frame_instant = now;
        let now_sec = self.start_instant.elapsed().as_secs_f64();

        // Extension Heartbeat Watchdog:
        // If browser/YouTube tab closed unexpectedly without sending a stop packet,
        // stop playback automatically after 2.8s instead of running lyrics forever!
        if !self.showcase_active && self.ext_driving && self.clock.is_playing {
            let stale = self
                .last_ext_update
                .is_none_or(|t| t.elapsed() > Duration::from_millis(EXT_WATCHDOG_MS));
            if stale {
                self.ext_driving = false;
                self.last_ext_update = None;
                self.active_ext_tab_id = None;
                if let Some(smtc_snap) = self
                    .latest_smtc_snapshot
                    .clone()
                    .filter(|s| s.is_playing && !s.is_stopped)
                {
                    self.apply_smtc_snapshot(smtc_snap);
                } else {
                    self.clear_stopped_playback();
                }
            }
        }

        // Loop showcase preview seamlessly
        if self.showcase_active && self.clock.is_playing && self.clock.current_time() >= 34.5 {
            self.clock.reset(0.0, true, 35.0);
            self.renderer.clear_word_cache();
        }

        // Expire toast
        if let Some(until) = self.toast_until {
            if now >= until {
                self.toast_text.clear();
                self.toast_until = None;
            }
        }

        // Periodic Fullscreen Exclusive / Presentation detection (every 1.5s)
        if self.cfg.auto_hide_fullscreen && self.last_fs_check.elapsed() >= Duration::from_millis(1500) {
            self.last_fs_check = now;
            self.in_fullscreen_app = unsafe {
                SHQueryUserNotificationState().is_ok_and(|st| {
                    st == QUNS_RUNNING_D3D_FULL_SCREEN || st == QUNS_BUSY
                })
            };
        } else if !self.cfg.auto_hide_fullscreen {
            self.in_fullscreen_app = false;
        }

        // Unambiguous edit chrome:
        // - LOCKED (`cfg.locked == true`): 0.0 ALWAYS — pure floating lyrics, 100% click-through, NEVER pops up on hover!
        // - UNLOCKED (`cfg.locked == false`): 1.0 ALWAYS — shows edit frame + 1-click [Khóa & Ẩn] button so user knows it is in edit mode!
        self.chrome_alpha = if self.cfg.locked { 0.0 } else { 1.0 };

        // Smooth auto-hide fade when paused, stopped, or in exclusive fullscreen game
        if self.in_fullscreen_app && self.cfg.locked {
            self.paused_fade_alpha = (self.paused_fade_alpha - dt * 5.0).max(0.0);
        } else if self.playback_stopped {
            self.paused_fade_alpha = (self.paused_fade_alpha - dt * 4.2).max(0.0);
        } else if self.clock.is_playing {
            self.paused_since = None;
            self.paused_fade_alpha = (self.paused_fade_alpha + dt * 4.5).min(1.0);
        } else {
            let ps = *self.paused_since.get_or_insert(now);
            if self.cfg.auto_hide_when_paused && ps.elapsed() > Duration::from_millis(1800) {
                self.paused_fade_alpha = (self.paused_fade_alpha - dt * 2.5).max(0.0);
            } else {
                self.paused_fade_alpha = 1.0;
            }
        }

        // Smooth Fade-on-Hover when locked click-through so user can read/click behind lyrics!
        let hover_dim_target = if self.cfg.locked
            && self.cfg.fade_on_hover_locked
            && self.is_cursor_inside_window()
        {
            0.16
        } else {
            1.0
        };
        self.hover_dim_alpha += (hover_dim_target - self.hover_dim_alpha) * (dt * 7.5).min(1.0);
        if (self.hover_dim_alpha - hover_dim_target).abs() < 0.005 {
            self.hover_dim_alpha = hover_dim_target;
        }

        let effective_time = self.clock.current_time() + (self.current_offset_ms as f64) / 1000.0;

        let snap = RenderSnapshot {
            bubbles: &self.bubbles,
            lines: &self.lines,
            is_live_wall_mode: self.is_live_wall_mode,
            track_title: &self.track_title,
            track_artist: &self.track_artist,
            source_badge: &self.source_badge,
            status_hint: &self.status_hint,
            toast_text: &self.toast_text,
            effective_time,
            now_sec,
            dt,
            is_playing: self.clock.is_playing,
            paused_fade_alpha: self.paused_fade_alpha,
            hover_dim_alpha: self.hover_dim_alpha,
            chrome_alpha: self.chrome_alpha,
            cfg: &self.cfg,
        };

        let needs_more = self.renderer.render(&snap);
        if !needs_more {
            self.stop_timer();
        }
    }

    fn handle_menu_command(&mut self, cmd: usize) {
        match cmd {
            CMD_TOGGLE_LOCK => self.apply_lock_style(!self.cfg.locked, true),
            CMD_TOGGLE_VISIBLE => {
                self.visible = !self.visible;
                unsafe {
                    let _ = ShowWindow(
                        self.hwnd,
                        if self.visible { SW_SHOWNOACTIVATE } else { SW_HIDE },
                    );
                }
                if self.visible {
                    self.ensure_timer();
                } else {
                    self.stop_timer();
                }
            }
            CMD_TOGGLE_PLAY => {
                if self.showcase_active {
                    let next = !self.clock.is_playing;
                    self.clock.set_playing(next);
                    self.ensure_timer();
                } else {
                    smtc::toggle_play_pause(self.smtc_ctrl.filter.clone());
                }
            }
            CMD_TOGGLE_SHOWCASE => self.toggle_showcase(),
            CMD_MODE_KINETIC => {
                self.cfg.display_mode = DisplayMode::KineticBurst;
                save_config(&self.cfg);
                self.show_toast("Kiểu lời: Bắn chữ nghệ thuật (Trái → Phải)");
            }
            CMD_MODE_SCROLL => {
                self.cfg.display_mode = DisplayMode::SoftScroll;
                save_config(&self.cfg);
                self.renderer.clear_word_cache();
                self.show_toast("Kiểu lời: Cuộn câu êm (3 dòng)");
            }
            CMD_MODE_KARAOKE => {
                self.cfg.display_mode = DisplayMode::KaraokeLine;
                save_config(&self.cfg);
                self.renderer.clear_word_cache();
                self.show_toast("Kiểu lời: Karaoke 2 dòng gọn");
            }
            CMD_TOGGLE_FX => {
                self.cfg.fx_enabled = !self.cfg.fx_enabled;
                save_config(&self.cfg);
                self.show_toast(if self.cfg.fx_enabled {
                    "Đã bật hiệu ứng ánh sáng & hạt"
                } else {
                    "Đã tắt hiệu ứng hạt (Chỉ hiện chữ sạch)"
                });
            }
            CMD_TOGGLE_TRANSLATION => {
                self.cfg.show_translation = !self.cfg.show_translation;
                save_config(&self.cfg);
                self.show_toast(if self.cfg.show_translation {
                    "Đã bật dòng dịch / phiên âm (Song ngữ)"
                } else {
                    "Đã tắt dòng dịch phụ"
                });
            }
            CMD_CORNER_BR => self.snap_to_corner("bottom-right"),
            CMD_CORNER_BL => self.snap_to_corner("bottom-left"),
            CMD_CORNER_TR => self.snap_to_corner("top-right"),
            CMD_CORNER_TL => self.snap_to_corner("top-left"),
            CMD_THEME_CLASSIC => {
                self.cfg.theme = ThemeId::AuroraClassic;
                save_config(&self.cfg);
                self.show_toast("Màu: Bắc Cực Quang");
            }
            CMD_THEME_TEAL => {
                self.cfg.theme = ThemeId::DeepTeal;
                save_config(&self.cfg);
                self.show_toast("Màu: Lam Ngọc Sâu");
            }
            CMD_THEME_TWILIGHT => {
                self.cfg.theme = ThemeId::TwilightPrism;
                save_config(&self.cfg);
                self.show_toast("Màu: Hoàng Hôn Cực Quang");
            }
            CMD_SCALE_80 => self.set_scale(0.80),
            CMD_SCALE_90 => self.set_scale(0.90),
            CMD_SCALE_100 => self.set_scale(1.00),
            CMD_SCALE_115 => self.set_scale(1.15),
            CMD_SCALE_130 => self.set_scale(1.30),
            CMD_SPEED_SLOW => {
                self.cfg.float_speed = 0.75;
                save_config(&self.cfg);
                self.show_toast("Tốc độ bay: Chậm (0.75x)");
            }
            CMD_SPEED_NORM => {
                self.cfg.float_speed = 1.0;
                save_config(&self.cfg);
                self.show_toast("Tốc độ bay: Vừa (1.0x)");
            }
            CMD_SPEED_FAST => {
                self.cfg.float_speed = 1.3;
                save_config(&self.cfg);
                self.show_toast("Tốc độ bay: Nhanh (1.3x)");
            }
            CMD_BG_0 => {
                self.cfg.backdrop_opacity = 0.0;
                save_config(&self.cfg);
                self.show_toast("Nền trong suốt 100% · Bấm 'Khóa & Ẩn' (Ctrl+Alt+L) để xuyên chuột");
            }
            CMD_BG_20 => {
                self.cfg.backdrop_opacity = 0.22;
                save_config(&self.cfg);
                self.show_toast("Nền: Mờ nhẹ 20%");
            }
            CMD_BG_40 => {
                self.cfg.backdrop_opacity = 0.42;
                save_config(&self.cfg);
                self.show_toast("Nền: Mờ vừa 40%");
            }
            CMD_OFFSET_M250 => self.adjust_offset(-250, false),
            CMD_OFFSET_M100 => self.adjust_offset(-100, false),
            CMD_OFFSET_ZERO => self.adjust_offset(0, true),
            CMD_OFFSET_P100 => self.adjust_offset(100, false),
            CMD_OFFSET_P250 => self.adjust_offset(250, false),
            CMD_TOGGLE_AUTOHIDE => {
                self.cfg.auto_hide_when_paused = !self.cfg.auto_hide_when_paused;
                save_config(&self.cfg);
                self.ensure_timer();
            }
            CMD_TOGGLE_HEADER => {
                self.cfg.show_track_header = !self.cfg.show_track_header;
                save_config(&self.cfg);
                self.ensure_timer();
            }
            CMD_TOGGLE_TOPMOST => {
                self.apply_topmost(!self.cfg.always_on_top);
            }
            CMD_TOGGLE_AUTOSTART => {
                let next = !is_autostart_enabled();
                match set_autostart_enabled(next) {
                    Ok(()) => self.show_toast(if next {
                        "Đã bật Khởi động cùng Windows"
                    } else {
                        "Đã tắt Khởi động cùng Windows"
                    }),
                    Err(e) => {
                        logger::log_warn(&format!("Autostart toggle failed: {e}"));
                        self.show_toast("Không thay đổi được mục khởi động cùng Windows");
                    }
                }
            }
            CMD_TOGGLE_FULLSCREEN_HIDE => {
                self.cfg.auto_hide_fullscreen = !self.cfg.auto_hide_fullscreen;
                save_config(&self.cfg);
                self.show_toast(if self.cfg.auto_hide_fullscreen {
                    "Đã bật tự ẩn khi chơi game Fullscreen"
                } else {
                    "Đã tắt tự ẩn khi chơi game Fullscreen"
                });
            }
            CMD_TOGGLE_HOVER_FADE => {
                self.cfg.fade_on_hover_locked = !self.cfg.fade_on_hover_locked;
                save_config(&self.cfg);
                self.show_toast(if self.cfg.fade_on_hover_locked {
                    "Đã bật làm mờ chữ khi rê chuột qua lúc khóa"
                } else {
                    "Đã tắt làm mờ chữ khi rê chuột qua"
                });
            }
            CMD_PROV_AMLL => {
                self.cfg.enable_amll = !self.cfg.enable_amll;
                save_config(&self.cfg);
                self.show_toast(if self.cfg.enable_amll {
                    "Đã bật nguồn AMLL TTML (Karaoke từng chữ)"
                } else {
                    "Đã tắt nguồn AMLL TTML"
                });
            }
            CMD_PROV_LRCLIB => {
                self.cfg.enable_lrclib = !self.cfg.enable_lrclib;
                save_config(&self.cfg);
                self.show_toast(if self.cfg.enable_lrclib {
                    "Đã bật nguồn LRCLIB"
                } else {
                    "Đã tắt nguồn LRCLIB"
                });
            }
            CMD_PROV_NETEASE => {
                self.cfg.enable_netease = !self.cfg.enable_netease;
                save_config(&self.cfg);
                self.show_toast(if self.cfg.enable_netease {
                    "Đã bật nguồn NetEase (YRC + Dịch)"
                } else {
                    "Đã tắt nguồn NetEase"
                });
            }
            CMD_PROV_KUGOU => {
                self.cfg.enable_kugou = !self.cfg.enable_kugou;
                save_config(&self.cfg);
                self.show_toast(if self.cfg.enable_kugou {
                    "Đã bật nguồn Kugou (KRC từng chữ)"
                } else {
                    "Đã tắt nguồn Kugou"
                });
            }
            CMD_SMTC_AUTO => {
                self.cfg.smtc_pinned_app = None;
                save_config(&self.cfg);
                if let Ok(mut f) = self.smtc_ctrl.filter.write() {
                    f.pinned_app = None;
                }
                self.smtc_ctrl.notify_filter_changed();
                self.show_toast("Nguồn SMTC: Tự động bắt tất cả ứng dụng");
            }
            CMD_SMTC_BLOCK_CURRENT => {
                if !self.current_smtc_app_id.is_empty() {
                    let app_id = self.current_smtc_app_id.clone();
                    if !self
                        .cfg
                        .smtc_blocked_apps
                        .iter()
                        .any(|b| b.eq_ignore_ascii_case(&app_id))
                    {
                        self.cfg.smtc_blocked_apps.push(app_id.clone());
                        if self
                            .cfg
                            .smtc_pinned_app
                            .as_deref()
                            .is_some_and(|p| p.eq_ignore_ascii_case(&app_id))
                        {
                            self.cfg.smtc_pinned_app = None;
                        }
                        save_config(&self.cfg);
                        if let Ok(mut f) = self.smtc_ctrl.filter.write() {
                            f.blocked_apps = self.cfg.smtc_blocked_apps.clone();
                            f.pinned_app = self.cfg.smtc_pinned_app.clone();
                        }
                        self.smtc_ctrl.notify_filter_changed();
                        self.show_toast(format!("Đã bỏ qua nguồn: {}", friendly_app_label(&app_id)));
                    }
                }
            }
            CMD_SMTC_CLEAR_BLOCKED => {
                self.cfg.smtc_blocked_apps.clear();
                save_config(&self.cfg);
                if let Ok(mut f) = self.smtc_ctrl.filter.write() {
                    f.blocked_apps.clear();
                }
                self.smtc_ctrl.notify_filter_changed();
                self.show_toast("Đã xóa danh sách ứng dụng bị bỏ qua");
            }
            cmd if (CMD_SMTC_PIN_BASE..CMD_SMTC_PIN_MAX).contains(&cmd) => {
                let idx = cmd - CMD_SMTC_PIN_BASE;
                if let Some(app_id) = self.menu_smtc_apps.get(idx).cloned() {
                    self.cfg.smtc_pinned_app = Some(app_id.clone());
                    self.cfg
                        .smtc_blocked_apps
                        .retain(|b| !b.eq_ignore_ascii_case(&app_id));
                    save_config(&self.cfg);
                    if let Ok(mut f) = self.smtc_ctrl.filter.write() {
                        f.pinned_app = Some(app_id.clone());
                        f.blocked_apps = self.cfg.smtc_blocked_apps.clone();
                    }
                    self.smtc_ctrl.notify_filter_changed();
                    self.show_toast(format!("Đã ghim nguồn nhạc: {}", friendly_app_label(&app_id)));
                }
            }
            CMD_REFETCH_LYRICS => {
                if !self.track_title.is_empty() && !self.showcase_active {
                    clear_cached_entry(&self.track_sig);
                    self.ext_has_captions = false;
                    let title = self.track_title.clone();
                    let artist = self.track_artist.clone();
                    let dur = self.clock.duration;
                    self.trigger_async_lyrics_lookup(title, artist, String::new(), dur, true);
                    self.show_toast("Đang tìm lại lời (LRCLIB / NetEase / Kugou)...");
                }
            }
            CMD_CLEAR_OVERRIDE => {
                if !self.track_sig.is_empty() {
                    clear_manual_override(&self.track_sig);
                    self.has_manual_override = false;
                    let title = self.track_title.clone();
                    let artist = self.track_artist.clone();
                    let dur = self.clock.duration;
                    self.trigger_async_lyrics_lookup(title, artist, String::new(), dur, true);
                    self.show_toast("Đã xóa file .lrc tùy chỉnh của bài này");
                }
            }
            CMD_CLEAR_CACHE => {
                let dir = cache_dir();
                if let Ok(entries) = fs::read_dir(dir) {
                    for e in entries.flatten() {
                        let _ = fs::remove_file(e.path());
                    }
                }
                self.show_toast("Đã xóa bộ nhớ đệm lời bài hát");
            }
            CMD_OPEN_DATA_DIR => {
                let dir = app_data_dir();
                let path_w = HSTRING::from(dir.as_os_str());
                unsafe {
                    let _ = ShellExecuteW(
                        self.hwnd,
                        w!("open"),
                        &path_w,
                        PCWSTR::null(),
                        PCWSTR::null(),
                        SW_SHOWNORMAL,
                    );
                }
            }
            CMD_QUIT => unsafe {
                let _ = DestroyWindow(self.hwnd);
            },
            _ => {}
        }
    }

    fn set_scale(&mut self, s: f32) {
        self.cfg.bubble_scale = s;
        save_config(&self.cfg);
        self.renderer.clear_word_cache();
        self.show_toast(format!("Cỡ chữ: {}%", (s * 100.0).round() as i32));
    }

    fn show_context_menu(&mut self) {
        // Snapshot currently active SMTC apps so dynamic pin commands map stably
        self.menu_smtc_apps = self
            .smtc_ctrl
            .filter
            .read()
            .map(|f| f.available_apps.clone())
            .unwrap_or_default();
        if let Some(ref pinned) = self.cfg.smtc_pinned_app {
            if !self
                .menu_smtc_apps
                .iter()
                .any(|a| a.eq_ignore_ascii_case(pinned))
            {
                self.menu_smtc_apps.push(pinned.clone());
            }
        }
        self.menu_smtc_apps.truncate(CMD_SMTC_PIN_MAX - CMD_SMTC_PIN_BASE);

        unsafe {
            let Ok(menu) = CreatePopupMenu() else { return };

            let status_line = if self.track_title.is_empty() {
                "Float Lyric · Chưa phát nhạc".to_string()
            } else {
                format!(
                    "{} [{}]",
                    self.track_title.chars().take(30).collect::<String>(),
                    if self.source_badge.is_empty() { "SMTC" } else { &self.source_badge }
                )
            };
            let _ = AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, &HSTRING::from(status_line));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());

            let lock_flags = MF_STRING | if self.cfg.locked { MF_CHECKED } else { MF_UNCHECKED };
            let _ = AppendMenuW(
                menu,
                lock_flags,
                CMD_TOGGLE_LOCK,
                w!("Khóa xuyên chuột & Ẩn khung  (Ctrl+Alt+L)"),
            );

            let vis_flags = MF_STRING | if self.visible { MF_CHECKED } else { MF_UNCHECKED };
            let _ = AppendMenuW(menu, vis_flags, CMD_TOGGLE_VISIBLE, w!("Hiện khung lời nhạc  (Ctrl+Alt+H)"));

            let _ = AppendMenuW(menu, MF_STRING, CMD_TOGGLE_PLAY, w!("Phát / Tạm dừng nhạc"));

            let demo_flags = MF_STRING | if self.showcase_active { MF_CHECKED } else { MF_UNCHECKED };
            let _ = AppendMenuW(menu, demo_flags, CMD_TOGGLE_SHOWCASE, w!("Chạy thử hiệu ứng lời nhạc"));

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
                        | if self.cfg.display_mode == mode {
                            MF_CHECKED
                        } else {
                            MF_UNCHECKED
                        };
                    let _ = AppendMenuW(sub, f, id, label);
                }
                let _ = AppendMenuW(sub, MF_SEPARATOR, 0, PCWSTR::null());
                let fx_f = MF_STRING | if self.cfg.fx_enabled { MF_CHECKED } else { MF_UNCHECKED };
                let _ = AppendMenuW(sub, fx_f, CMD_TOGGLE_FX, w!("Hiệu ứng hạt sáng & tia lửa"));
                let tr_f = MF_STRING | if self.cfg.show_translation { MF_CHECKED } else { MF_UNCHECKED };
                let _ = AppendMenuW(sub, tr_f, CMD_TOGGLE_TRANSLATION, w!("Hiện dòng dịch / phiên âm (Song ngữ)"));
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
                    let f = MF_STRING | if self.cfg.corner == key { MF_CHECKED } else { MF_UNCHECKED };
                    let _ = AppendMenuW(sub, f, id, label);
                }
                let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, w!("Ghim góc màn hình"));
            }

            // Submenu: Theme
            if let Ok(sub) = CreatePopupMenu() {
                let items = [
                    (CMD_THEME_CLASSIC, ThemeId::AuroraClassic, w!("Bắc Cực Quang (Xanh ngọc)")),
                    (CMD_THEME_TEAL, ThemeId::DeepTeal, w!("Lam Ngọc Sâu (Xanh băng)")),
                    (CMD_THEME_TWILIGHT, ThemeId::TwilightPrism, w!("Hoàng Hôn Cực Quang (Tím)")),
                ];
                for (id, tid, label) in items {
                    let f = MF_STRING | if self.cfg.theme == tid { MF_CHECKED } else { MF_UNCHECKED };
                    let _ = AppendMenuW(sub, f, id, label);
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
                        | if (self.cfg.bubble_scale - val).abs() < 0.03 {
                            MF_CHECKED
                        } else {
                            MF_UNCHECKED
                        };
                    let _ = AppendMenuW(sub, f, id, label);
                }
                let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, w!("Cỡ chữ lời nhạc"));
            }

            // Submenu: Float Speed
            if let Ok(sub) = CreatePopupMenu() {
                let items = [
                    (CMD_SPEED_SLOW, 0.75f32, w!("Chậm (0.75x)")),
                    (CMD_SPEED_NORM, 1.00, w!("Vừa (1.0x)")),
                    (CMD_SPEED_FAST, 1.30, w!("Nhanh (1.3x)")),
                ];
                for (id, val, label) in items {
                    let f = MF_STRING
                        | if (self.cfg.float_speed - val).abs() < 0.05 {
                            MF_CHECKED
                        } else {
                            MF_UNCHECKED
                        };
                    let _ = AppendMenuW(sub, f, id, label);
                }
                let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, w!("Tốc độ bay lên"));
            }

            // Submenu: Backdrop
            if let Ok(sub) = CreatePopupMenu() {
                let items = [
                    (CMD_BG_0, 0.0f32, w!("Ẩn nền hoàn toàn (Chỉ hiện chữ)")),
                    (CMD_BG_20, 0.22, w!("Nền mờ nhẹ (20%)")),
                    (CMD_BG_40, 0.42, w!("Nền mờ vừa (40%)")),
                ];
                for (id, val, label) in items {
                    let f = MF_STRING
                        | if (self.cfg.backdrop_opacity - val).abs() < 0.05 {
                            MF_CHECKED
                        } else {
                            MF_UNCHECKED
                        };
                    let _ = AppendMenuW(sub, f, id, label);
                }
                let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, w!("Nền khung lời"));
            }

            // Submenu: Sync Offset
            if let Ok(sub) = CreatePopupMenu() {
                let cur_label = format!(
                    "Hiện tại: {}{:.2}s",
                    if self.current_offset_ms >= 0 { "+" } else { "" },
                    self.current_offset_ms as f64 / 1000.0
                );
                let _ = AppendMenuW(sub, MF_STRING | MF_GRAYED, 0, &HSTRING::from(cur_label));
                let _ = AppendMenuW(sub, MF_STRING, CMD_OFFSET_M250, w!("Lùi lời -0.25s"));
                let _ = AppendMenuW(sub, MF_STRING, CMD_OFFSET_M100, w!("Lùi lời -0.10s  (Ctrl+Alt+[)"));
                let _ = AppendMenuW(sub, MF_STRING, CMD_OFFSET_ZERO, w!("Đặt về 0.00s"));
                let _ = AppendMenuW(sub, MF_STRING, CMD_OFFSET_P100, w!("Sớm lời +0.10s  (Ctrl+Alt+])"));
                let _ = AppendMenuW(sub, MF_STRING, CMD_OFFSET_P250, w!("Sớm lời +0.25s"));
                let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, w!("Bù trễ lời bài này"));
            }

            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());

            // Submenu: SMTC Source Pin / Filter
            if let Ok(sub) = CreatePopupMenu() {
                let auto_f = MF_STRING
                    | if self.cfg.smtc_pinned_app.is_none() {
                        MF_CHECKED
                    } else {
                        MF_UNCHECKED
                    };
                let _ = AppendMenuW(sub, auto_f, CMD_SMTC_AUTO, w!("Tự động (Tất cả ứng dụng)"));
                if !self.menu_smtc_apps.is_empty() {
                    let _ = AppendMenuW(sub, MF_SEPARATOR, 0, PCWSTR::null());
                    for (i, app_id) in self.menu_smtc_apps.iter().enumerate() {
                        let is_pinned = self
                            .cfg
                            .smtc_pinned_app
                            .as_deref()
                            .is_some_and(|p| p.eq_ignore_ascii_case(app_id));
                        let is_blocked = self
                            .cfg
                            .smtc_blocked_apps
                            .iter()
                            .any(|b| b.eq_ignore_ascii_case(app_id));
                        let label = if is_blocked {
                            format!("Ghim: {} (đang bỏ qua)", friendly_app_label(app_id))
                        } else {
                            format!("Ghim: {}", friendly_app_label(app_id))
                        };
                        let f = MF_STRING | if is_pinned { MF_CHECKED } else { MF_UNCHECKED };
                        let _ = AppendMenuW(sub, f, CMD_SMTC_PIN_BASE + i, &HSTRING::from(label));
                    }
                }
                let _ = AppendMenuW(sub, MF_SEPARATOR, 0, PCWSTR::null());
                if !self.current_smtc_app_id.is_empty() {
                    let blk_label = format!(
                        "Bỏ qua nguồn hiện tại ({})",
                        friendly_app_label(&self.current_smtc_app_id)
                    );
                    let _ = AppendMenuW(sub, MF_STRING, CMD_SMTC_BLOCK_CURRENT, &HSTRING::from(blk_label));
                }
                if !self.cfg.smtc_blocked_apps.is_empty() {
                    let clr_label = format!(
                        "Xóa danh sách bỏ qua ({} nguồn)",
                        self.cfg.smtc_blocked_apps.len()
                    );
                    let _ = AppendMenuW(sub, MF_STRING, CMD_SMTC_CLEAR_BLOCKED, &HSTRING::from(clr_label));
                }
                let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, w!("Nguồn nhạc SMTC"));
            }

            // Submenu: Online Lyrics Providers
            if let Ok(sub) = CreatePopupMenu() {
                let items = [
                    (CMD_PROV_AMLL, self.cfg.enable_amll, w!("AMLL TTML (Karaoke từng chữ CC0)")),
                    (CMD_PROV_LRCLIB, self.cfg.enable_lrclib, w!("LRCLIB (Cộng đồng chuẩn)")),
                    (CMD_PROV_NETEASE, self.cfg.enable_netease, w!("NetEase (YRC từng chữ + Dịch/Romaji)")),
                    (CMD_PROV_KUGOU, self.cfg.enable_kugou, w!("Kugou (KRC từng chữ + Dịch)")),
                ];
                for (id, on, label) in items {
                    let f = MF_STRING | if on { MF_CHECKED } else { MF_UNCHECKED };
                    let _ = AppendMenuW(sub, f, id, label);
                }
                let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, w!("Nguồn lời trực tuyến"));
            }

            let ah_f = MF_STRING | if self.cfg.auto_hide_when_paused { MF_CHECKED } else { MF_UNCHECKED };
            let _ = AppendMenuW(menu, ah_f, CMD_TOGGLE_AUTOHIDE, w!("Tự mờ ẩn khi tạm dừng"));
            let hf_f = MF_STRING | if self.cfg.fade_on_hover_locked { MF_CHECKED } else { MF_UNCHECKED };
            let _ = AppendMenuW(menu, hf_f, CMD_TOGGLE_HOVER_FADE, w!("Làm mờ chữ khi rê chuột qua (lúc khóa)"));
            let hd_f = MF_STRING | if self.cfg.show_track_header { MF_CHECKED } else { MF_UNCHECKED };
            let _ = AppendMenuW(menu, hd_f, CMD_TOGGLE_HEADER, w!("Hiện tên bài hát mờ ở đáy"));
            let top_f = MF_STRING | if self.cfg.always_on_top { MF_CHECKED } else { MF_UNCHECKED };
            let _ = AppendMenuW(menu, top_f, CMD_TOGGLE_TOPMOST, w!("Luôn nổi trên cùng"));
            let fs_f = MF_STRING | if self.cfg.auto_hide_fullscreen { MF_CHECKED } else { MF_UNCHECKED };
            let _ = AppendMenuW(menu, fs_f, CMD_TOGGLE_FULLSCREEN_HIDE, w!("Tự ẩn khi chơi game Fullscreen"));
            let as_f = MF_STRING | if is_autostart_enabled() { MF_CHECKED } else { MF_UNCHECKED };
            let _ = AppendMenuW(menu, as_f, CMD_TOGGLE_AUTOSTART, w!("Khởi động cùng Windows"));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, CMD_REFETCH_LYRICS, w!("Tìm lại lời bài này (Bỏ qua cache)"));
            if self.has_manual_override || self.source_badge.starts_with("LRC Cục Bộ") {
                let _ = AppendMenuW(menu, MF_STRING, CMD_CLEAR_OVERRIDE, w!("Xóa file .lrc đã gán cho bài này"));
            }
            let _ = AppendMenuW(menu, MF_STRING, CMD_CLEAR_CACHE, w!("Xóa toàn bộ bộ nhớ đệm lời"));
            let _ = AppendMenuW(menu, MF_STRING, CMD_OPEN_DATA_DIR, w!("Mở thư mục dữ liệu & nhật ký lỗi"));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, CMD_QUIT, w!("Thoát Float Lyric"));

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(self.hwnd);
            let _ = TrackPopupMenu(menu, TPM_BOTTOMALIGN | TPM_RIGHTBUTTON, pt.x, pt.y, 0, self.hwnd, None);
            // MSDN tray menu spec: post WM_NULL so clicking outside dismisses cleanly on next open
            let _ = PostMessageW(self.hwnd, WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(menu);
        }
    }
}

fn compute_corner_pos(hwnd_opt: Option<HWND>, corner: &str, width: i32, height: i32) -> (i32, i32) {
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
                "top-right" => ((work.right - width - margin).max(work.left), work.top + margin),
                "bottom-left" => (work.left + margin, (work.bottom - height - margin).max(work.top)),
                _ => (
                    (work.right - width - margin).max(work.left),
                    (work.bottom - height - margin).max(work.top),
                ),
            };
        }
    }
    (margin, margin)
}

/// Clamps a dragged window rectangle strictly inside `work` (never overflows monitor edges or Taskbar)
/// and applies gentle magnetic snapping when near screen edges/corners.
fn clamp_moving_rect(rc: &mut RECT, work: RECT) {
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
fn clamp_sizing_rect(rc: &mut RECT, work: RECT) {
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

/// Ensures a saved window rect is visible on an active monitor (prevents lost windows
/// after unplugging a secondary monitor or changing display scaling/resolution).
fn clamp_to_visible_monitor(x: i32, y: i32, width: i32, height: i32) -> (i32, i32) {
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

unsafe fn add_tray_icon(hwnd: HWND, hinstance: HINSTANCE) {
    // MAKEINTRESOURCEW(1) refers to the icon embedded in app.rc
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

unsafe fn remove_tray_icon(hwnd: HWND) {
    let nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        ..Default::default()
    };
    let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let taskbar_created = TASKBAR_CREATED_MSG.load(Ordering::Relaxed);
    if taskbar_created != 0 && msg == taskbar_created {
        APP_STATE.with(|s| {
            if let Some(app) = s.borrow().as_ref() {
                add_tray_icon(hwnd, app.hinstance);
                logger::log_info("Restored system tray icon after TaskbarCreated");
            }
        });
        return LRESULT(0);
    }

    match msg {
        WM_NCHITTEST => {
            let locked = APP_STATE.with(|s| s.borrow().as_ref().map(|a| a.cfg.locked).unwrap_or(false));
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
                    APP_STATE.with(|s| {
                        if let Some(app) = s.borrow_mut().as_mut() {
                            if !app.cfg.locked {
                                app.apply_lock_style(true, true);
                            }
                        }
                    });
                }
            }
            LRESULT(0)
        }
        WM_CONTEXTMENU => {
            APP_STATE.with(|s| {
                if let Some(app) = s.borrow_mut().as_mut() {
                    app.show_context_menu();
                }
            });
            LRESULT(0)
        }
        WM_TRAY_ICON => {
            let ev = (lparam.0 & 0xFFFF) as u32;
            if ev == WM_RBUTTONUP || ev == WM_LBUTTONUP {
                APP_STATE.with(|s| {
                    if let Some(app) = s.borrow_mut().as_mut() {
                        app.show_context_menu();
                    }
                });
            }
            LRESULT(0)
        }
        WM_SHOW_EXISTING => {
            APP_STATE.with(|s| {
                if let Some(app) = s.borrow_mut().as_mut() {
                    if !app.visible {
                        app.visible = true;
                        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                    }
                    app.show_toast("Float Lyric đang chạy ở khay hệ thống!");
                }
            });
            LRESULT(0)
        }
        WM_COMMAND => {
            let cmd = wparam.0 & 0xFFFF;
            APP_STATE.with(|s| {
                if let Some(app) = s.borrow_mut().as_mut() {
                    app.handle_menu_command(cmd);
                }
            });
            LRESULT(0)
        }
        WM_HOTKEY => {
            let id = wparam.0 as i32;
            APP_STATE.with(|s| {
                if let Some(app) = s.borrow_mut().as_mut() {
                    match id {
                        HK_TOGGLE_LOCK => app.apply_lock_style(!app.cfg.locked, true),
                        HK_TOGGLE_VISIBLE => app.handle_menu_command(CMD_TOGGLE_VISIBLE),
                        HK_OFFSET_MINUS => app.adjust_offset(-100, false),
                        HK_OFFSET_PLUS => app.adjust_offset(100, false),
                        _ => {}
                    }
                }
            });
            LRESULT(0)
        }
        WM_TIMER | WM_WAKE_EVENT => {
            APP_STATE.with(|s| {
                if let Some(app) = s.borrow_mut().as_mut() {
                    app.tick_and_render();
                }
            });
            LRESULT(0)
        }
        WM_SIZE => {
            let w = (lparam.0 & 0xFFFF) as u32;
            let h = ((lparam.0 >> 16) & 0xFFFF) as u32;
            if w > 64 && h > 64 {
                let dpi = GetDpiForWindow(hwnd) as f32;
                APP_STATE.with(|s| {
                    if let Some(app) = s.borrow_mut().as_mut() {
                        app.renderer.resize(w, h, dpi);
                        app.ensure_timer();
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
                if let Some(app) = s.borrow_mut().as_mut() {
                    app.renderer.resize(w as u32, h as u32, dpi);
                    app.ensure_timer();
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
                    if let Some(app) = s.borrow_mut().as_mut() {
                        app.cfg.x = rc.left;
                        app.cfg.y = rc.top;
                        app.cfg.width = (rc.right - rc.left).clamp(MIN_WIN_W, MAX_WIN_W);
                        app.cfg.height = (rc.bottom - rc.top).clamp(MIN_WIN_H, MAX_WIN_H);
                        app.cfg.has_saved_pos = true;
                        save_config(&app.cfg);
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
                    if let Some(app) = s.borrow_mut().as_mut() {
                        app.apply_dropped_lrc_file(&path_str);
                    }
                });
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            let _ = UnregisterHotKey(hwnd, HK_TOGGLE_LOCK);
            let _ = UnregisterHotKey(hwnd, HK_TOGGLE_VISIBLE);
            let _ = UnregisterHotKey(hwnd, HK_OFFSET_MINUS);
            let _ = UnregisterHotKey(hwnd, HK_OFFSET_PLUS);
            remove_tray_icon(hwnd);
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn main() -> windows::core::Result<()> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);

        let class_name = w!("FloatLyricNativeD2DWindow");

        // Single-instance guard: prevent duplicate overlays, tray icons, and port 18973 conflicts
        let instance_mutex = CreateMutexW(None, false, w!("Local\\FloatLyricSingleInstanceMutex"));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if let Ok(existing) = FindWindowW(class_name, PCWSTR::null()) {
                let _ = PostMessageW(existing, WM_SHOW_EXISTING, WPARAM(0), LPARAM(0));
            }
            if let Ok(h) = instance_mutex {
                let _ = CloseHandle(h);
            }
            return Ok(());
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

        DragAcceptFiles(hwnd, true);
        add_tray_icon(hwnd, hinstance);

        // Register Global Hotkeys and log any conflicts
        let mods = HOT_KEY_MODIFIERS(MOD_CONTROL.0 | MOD_ALT.0 | MOD_NOREPEAT.0);
        let mut failed_hotkeys: Vec<&str> = Vec::new();
        for (id, vk, label) in [
            (HK_TOGGLE_LOCK, 'L' as u32, "Ctrl+Alt+L"),
            (HK_TOGGLE_VISIBLE, 'H' as u32, "Ctrl+Alt+H"),
            (HK_OFFSET_MINUS, 0xDB, "Ctrl+Alt+["),
            (HK_OFFSET_PLUS, 0xDD, "Ctrl+Alt+]"),
        ] {
            if RegisterHotKey(hwnd, id, mods, vk).is_err() {
                logger::log_warn(&format!("Failed to register global hotkey {label}"));
                failed_hotkeys.push(label);
            }
        }

        let dpi = GetDpiForWindow(hwnd) as f32;
        let renderer = Direct2DRenderer::new(hwnd, cfg.width as u32, cfg.height as u32, dpi)?;

        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("Failed to start Tokio runtime");

        // Background housekeeping: prune stale cache files (>30 days or >600 files)
        rt.spawn_blocking(|| prune_disk_cache(30, 600));

        let (smtc_tx, smtc_rx) = unbounded_channel::<SmtcSnapshot>();
        let (ext_tx, ext_rx) = unbounded_channel::<ExtensionMediaPacket>();
        let (lyrics_tx, lyrics_rx) = unbounded_channel::<LyricsReadyMsg>();
        let (notice_tx, notice_rx) = unbounded_channel::<String>();

        // Wake Win32 UI thread immediately whenever SMTC or YouTube Extension pushes an event!
        let hwnd_raw = hwnd.0 as isize;
        let (smtc_inner_tx, mut smtc_inner_rx) = unbounded_channel::<SmtcSnapshot>();
        let smtc_ctrl = smtc::spawn_smtc_watcher(
            smtc_inner_tx,
            cfg.smtc_pinned_app.clone(),
            cfg.smtc_blocked_apps.clone(),
        );
        rt.spawn(async move {
            while let Some(snap) = smtc_inner_rx.recv().await {
                let _ = smtc_tx.send(snap);
                let _ = PostMessageW(HWND(hwnd_raw as *mut _), WM_WAKE_EVENT, WPARAM(0), LPARAM(0));
            }
        });

        let (ext_inner_tx, mut ext_inner_rx) = unbounded_channel::<ExtensionMediaPacket>();
        let (bind_err_tx, mut bind_err_rx) = unbounded_channel::<String>();
        rt.spawn(bridge_http::run_http_bridge(ext_inner_tx, Some(bind_err_tx)));
        rt.spawn(async move {
            while let Some(pkt) = ext_inner_rx.recv().await {
                let _ = ext_tx.send(pkt);
                let _ = PostMessageW(HWND(hwnd_raw as *mut _), WM_WAKE_EVENT, WPARAM(0), LPARAM(0));
            }
        });
        let notice_tx_bridge = notice_tx.clone();
        rt.spawn(async move {
            while let Some(msg) = bind_err_rx.recv().await {
                let _ = notice_tx_bridge.send(msg);
                let _ = PostMessageW(HWND(hwnd_raw as *mut _), WM_WAKE_EVENT, WPARAM(0), LPARAM(0));
            }
        });

        let now = Instant::now();
        let locked_at_start = cfg.locked;
        let mut state = AppState {
            hwnd,
            hinstance,
            cfg,
            visible: true,
            renderer,
            clock: MediaClock::new(),
            start_instant: now,
            last_frame_instant: now,
            timer_active: false,
            track_title: String::new(),
            track_artist: String::new(),
            track_sig: String::new(),
            source_badge: String::new(),
            status_hint: "Đang chờ nhạc từ YouTube / Spotify...\nChuột phải để chạy thử hoặc tùy chỉnh".to_string(),
            bubbles: Vec::new(),
            lines: Vec::new(),
            is_live_wall_mode: false,
            live_seq: 0,
            last_live_caption: String::new(),
            current_offset_ms: 0,
            lookup_token: 0,
            showcase_active: false,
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
            chrome_alpha: if locked_at_start { 0.0 } else { 1.0 },
            last_fs_check: now,
            in_fullscreen_app: false,
            toast_text: String::new(),
            toast_until: None,
            rt,
            fetcher: Arc::new(LyricsFetcher::new()),
            smtc_ctrl,
            smtc_rx,
            ext_rx,
            lyrics_tx,
            lyrics_rx,
            notice_rx,
        };
        if !failed_hotkeys.is_empty() {
            state.show_toast(format!(
                "Phím tắt bị trùng với app khác: {}",
                failed_hotkeys.join(", ")
            ));
        }
        logger::log_info("Float Lyric started");
        state.ensure_timer();
        state.tick_and_render();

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

        if let Ok(h) = instance_mutex {
            let _ = CloseHandle(h);
        }
    }

    Ok(())
}

#[cfg(test)]
mod clock_tests {
    use super::*;

    #[test]
    fn test_media_clock_extrapolates_past_180s() {
        let mut clock = MediaClock::new();
        // 4-minute song (240s), playing from 0s
        clock.reset(0.0, true, 240.0);

        // Simulate Spotify Desktop SMTC whose LastUpdatedTime stayed frozen for 210s (3m30s)!
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        let stale_updated_ms = now_ms - 210_000;
        clock.sync_position(0.0, Some(stale_updated_ms), true);

        let cur = clock.current_time();
        assert!(
            (cur - 210.0).abs() < 1.0,
            "Clock should extrapolate past 180s to ~210s, got {cur}"
        );
    }

    #[test]
    fn test_media_clock_freezes_on_pause() {
        let mut clock = MediaClock::new();
        clock.reset(42.5, true, 180.0);
        clock.set_playing(false);
        let t1 = clock.current_time();
        std::thread::sleep(Duration::from_millis(30));
        let t2 = clock.current_time();
        assert!((t2 - t1).abs() < 0.001);
    }

    #[test]
    fn test_clamp_moving_rect_stays_in_screen_and_snaps() {
        let work = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        // Dragged way past bottom-right corner -> clamped strictly inside screen + magnetic snap!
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

        // Dragged off top-left -> clamped + snapped to (10, 10)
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

    #[test]
    fn test_three_zone_kinetic_fast_slow_fast_and_height_scaling() {
        let (lead_s, hold_s, exit_s) = Direct2DRenderer::kinetic_zone_timings(235.0, 1.0);
        let (lead_t, hold_t, exit_t) = Direct2DRenderer::kinetic_zone_timings(560.0, 1.0);

        // Lead-in stays crisp (<0.5s) so words launch ONE BY ONE without queuing in rows!
        assert!(lead_s <= 0.48 && lead_t <= 0.48);
        // Taller box gives proportionally longer middle linger & top exit
        assert!(hold_t + exit_t > (hold_s + exit_s) * 1.6);

        let lead = lead_s as f32;
        let hold = hold_s as f32;
        let exit = exit_s as f32;
        let wdur = 0.5f32;

        // 1. Bottom 1/4: upcoming word shoots up FAST right before its beat!
        let (p_b0, op_b0, _) =
            Direct2DRenderer::evaluate_three_zone_motion(-lead + 0.03, wdur, false, lead, hold, exit)
                .unwrap();
        let (p_b1, _, _) =
            Direct2DRenderer::evaluate_three_zone_motion(-lead + 0.08, wdur, false, lead, hold, exit)
                .unwrap();
        let v_bottom = (p_b1 - p_b0) / 0.05;
        assert!(p_b0 < 0.25 && op_b0 < 0.44);

        // 2. Middle 1/2: active & 1.2s post-sing linger are BRIGHTEST and SLOWEST!
        let (p_m0, op_act, _) =
            Direct2DRenderer::evaluate_three_zone_motion(0.10, wdur, true, lead, hold, exit)
                .unwrap();
        let (p_m1, _, _) =
            Direct2DRenderer::evaluate_three_zone_motion(0.20, wdur, true, lead, hold, exit)
                .unwrap();
        let v_mid = (p_m1 - p_m0) / 0.10;
        let (p_linger, op_linger, _) =
            Direct2DRenderer::evaluate_three_zone_motion(wdur + 1.1, wdur, false, lead, hold, exit)
                .unwrap();
        assert!((0.25..=0.75).contains(&p_m0) && op_act >= 0.99);
        assert!((0.25..=0.75).contains(&p_linger) && op_linger >= 0.85);
        assert!(v_bottom > v_mid * 2.0, "Bottom entry must be much faster than calm middle");

        // 3. Top 1/4: fades dimmer AND accelerates FASTER as it exits ("càng mờ càng nhanh")!
        let t_top_late = wdur + hold + exit * 0.80;
        let (p_t0, op_t0, _) =
            Direct2DRenderer::evaluate_three_zone_motion(t_top_late, wdur, false, lead, hold, exit)
                .unwrap();
        let (p_t1, op_t1, _) = Direct2DRenderer::evaluate_three_zone_motion(
            t_top_late + 0.10,
            wdur,
            false,
            lead,
            hold,
            exit,
        )
        .unwrap();
        let v_top_late = (p_t1 - p_t0) / 0.10;
        assert!(p_t0 > 0.75 && op_t1 < op_t0);
        assert!(v_top_late > v_mid * 2.0, "Dim top exit must accelerate faster than calm middle");
    }
}
