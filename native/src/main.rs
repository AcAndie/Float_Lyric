#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod bridge_http;
mod config;
mod lrc;
mod lyrics;
mod renderer;
mod smtc;

use bridge_http::ExtensionMediaPacket;
use config::{cache_dir, load_config, save_config, AppConfig, ThemeId};
use lrc::{
    get_launch_seed, has_lrc_timestamps, parse_lrc_to_bubbles, parse_plain_lyrics_to_bubbles,
    parse_youtube_captions_to_bubbles, split_line_into_words, LyricWordBubble,
    SHOWCASE_ENHANCED_LRC,
};
use lyrics::{
    clear_cached_entry, clear_manual_override, save_manual_override, track_signature,
    LyricsFetcher, MatchedLyrics,
};
use renderer::{Direct2DRenderer, RenderSnapshot};
use smtc::SmtcSnapshot;
use std::cell::RefCell;
use std::fs;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    GetDpiForWindow, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
};
use windows::Win32::UI::Shell::{
    DragAcceptFiles, DragFinish, DragQueryFileW, Shell_NotifyIconW, HDROP, NIF_ICON, NIF_MESSAGE,
    NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, GetCursorPos, GetMessageW, GetWindowLongPtrW, GetWindowRect, KillTimer,
    LoadCursorW, LoadIconW, PostMessageW, PostQuitMessage, RegisterClassExW, SetForegroundWindow,
    SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, TrackPopupMenu, TranslateMessage,
    CS_HREDRAW, CS_VREDRAW, GWL_EXSTYLE, HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCAPTION, HTLEFT,
    HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT, HTTRANSPARENT, IDC_ARROW, IDI_APPLICATION, MF_CHECKED,
    MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, MSG, SWP_FRAMECHANGED,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SW_HIDE, SW_SHOWNOACTIVATE,
    TPM_BOTTOMALIGN, TPM_RIGHTBUTTON, WM_APP, WM_COMMAND, WM_CONTEXTMENU, WM_DESTROY, WM_DPICHANGED,
    WM_DROPFILES, WM_EXITSIZEMOVE, WM_HOTKEY, WM_LBUTTONUP, WM_NCHITTEST, WM_RBUTTONUP, WM_SIZE,
    WM_TIMER, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP, WS_VISIBLE,
};

const TIMER_FRAME: usize = 1;
const WM_TRAY_ICON: u32 = WM_APP + 1;
const WM_WAKE_EVENT: u32 = WM_APP + 2;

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
const CMD_REFETCH_LYRICS: usize = 1078;
const CMD_CLEAR_OVERRIDE: usize = 1079;
const CMD_CLEAR_CACHE: usize = 1080;
const CMD_QUIT: usize = 1099;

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
                if lag > 0.0 && lag < 180.0 {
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
    is_live_wall_mode: bool,
    live_seq: u64,
    last_live_caption: String,
    current_offset_ms: i32,
    lookup_token: u64,
    showcase_active: bool,

    // Source arbitration (YouTube Extension takes priority while fresh)
    last_ext_update: Option<Instant>,
    last_ext_video_id: String,
    ext_has_captions: bool,

    // Smooth pause fade & toast
    paused_since: Option<Instant>,
    paused_fade_alpha: f32,
    toast_text: String,
    toast_until: Option<Instant>,

    // Async background channels
    rt: tokio::runtime::Runtime,
    fetcher: Arc<LyricsFetcher>,
    smtc_rx: UnboundedReceiver<SmtcSnapshot>,
    ext_rx: UnboundedReceiver<ExtensionMediaPacket>,
    lyrics_tx: UnboundedSender<LyricsReadyMsg>,
    lyrics_rx: UnboundedReceiver<LyricsReadyMsg>,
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
                ex |= (WS_EX_TRANSPARENT.0 | WS_EX_LAYERED.0) as isize;
            } else {
                ex &= !(WS_EX_TRANSPARENT.0 | WS_EX_LAYERED.0) as isize;
            }
            SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, ex);
            let _ = SetWindowPos(
                self.hwnd,
                if self.cfg.always_on_top {
                    windows::Win32::UI::WindowsAndMessaging::HWND_TOPMOST
                } else {
                    windows::Win32::UI::WindowsAndMessaging::HWND_NOTOPMOST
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
                "Đã khóa xuyên chuột · Ctrl+Alt+L để mở"
            } else {
                "Đã mở khóa — Kéo khung hoặc chuột phải để chỉnh"
            });
        }
        self.ensure_timer();
    }

    fn snap_to_corner(&mut self, corner: &str) {
        self.cfg.corner = corner.to_string();
        let (x, y) = compute_corner_pos(corner, self.cfg.width, self.cfg.height);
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
            self.bubbles.clear();
            self.renderer.clear_word_cache();
            self.track_title.clear();
            self.track_artist.clear();
            self.track_sig.clear();
            self.source_badge.clear();
            self.status_hint = "Đang chờ nhạc từ YouTube / Spotify...".to_string();
            self.clock.reset(0.0, false, 0.0);
            self.show_toast("Đã tắt chạy thử · Quay lại tự bắt nhạc");
        } else {
            self.showcase_active = true;
            self.is_live_wall_mode = false;
            self.track_title = "Đêm Cực Quang".to_string();
            self.track_artist = "Chế độ chạy thử · Enhanced LRC".to_string();
            self.track_sig = "showcase".to_string();
            self.source_badge = "Chạy thử".to_string();
            self.current_offset_ms = 0;
            self.bubbles = parse_lrc_to_bubbles(SHOWCASE_ENHANCED_LRC, 35.0);
            self.renderer.clear_word_cache();
            self.clock.reset(0.0, true, 35.0);
            self.paused_since = None;
            self.paused_fade_alpha = 1.0;
            self.show_toast("Đang chạy thử bắn chữ (Enhanced LRC)");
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
        let tx = self.lyrics_tx.clone();
        let hwnd_raw = self.hwnd.0 as isize;
        self.status_hint = format!("Đang tìm lời: {title}...");

        self.rt.spawn(async move {
            let matched = fetcher
                .match_track(&title, &artist, &album, duration, bypass_cache)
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
        if !lower.ends_with(".lrc") && !lower.ends_with(".txt") {
            self.show_toast("Chỉ hỗ trợ kéo thả tệp .lrc hoặc .txt");
            return;
        }
        let Ok(raw) = fs::read_to_string(path_str) else {
            self.show_toast("Không đọc được tệp .lrc");
            return;
        };
        let cleaned = raw.trim_start_matches('\u{feff}').trim();
        if cleaned.is_empty() {
            return;
        }

        let is_timed = has_lrc_timestamps(cleaned);
        let dur = if self.clock.duration > 5.0 { self.clock.duration } else { 180.0 };
        let parsed = if is_timed {
            parse_lrc_to_bubbles(cleaned, dur)
        } else {
            parse_plain_lyrics_to_bubbles(cleaned, dur)
        };
        if parsed.is_empty() {
            self.show_toast("Tệp .lrc không có dòng lời hợp lệ");
            return;
        }

        if !self.track_sig.is_empty() {
            save_manual_override(&self.track_sig, cleaned);
        }
        self.lookup_token += 1;
        self.showcase_active = false;
        self.is_live_wall_mode = false;
        self.ext_has_captions = false;
        self.bubbles = parsed;
        self.renderer.clear_word_cache();
        self.source_badge = if is_timed {
            "LRC Cục Bộ".to_string()
        } else {
            "LRC Cục Bộ (Ước lượng)".to_string()
        };
        self.status_hint.clear();
        self.show_toast("Đã gán & lưu file .lrc cho bài này!");
    }

    fn process_incoming_events(&mut self) {
        // 1. Drain completed async lyric lookups
        while let Ok(msg) = self.lyrics_rx.try_recv() {
            if msg.lookup_token != self.lookup_token || self.showcase_active {
                continue;
            }
            if let Some(m) = msg.matched {
                self.is_live_wall_mode = false;
                self.bubbles = if m.is_plain {
                    parse_plain_lyrics_to_bubbles(&m.raw_lrc, m.duration)
                } else {
                    parse_lrc_to_bubbles(&m.raw_lrc, m.duration)
                };
                self.renderer.clear_word_cache();
                self.source_badge = match m.provider.as_str() {
                    "override" => "LRC Cục Bộ".to_string(),
                    "cache" => "Cache".to_string(),
                    "netease" => "NetEase".to_string(),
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

        // 2. Drain YouTube CC Extension packets (HIGHEST PRIORITY while watching YouTube!)
        let mut ext_packets = Vec::new();
        while let Ok(pkt) = self.ext_rx.try_recv() {
            ext_packets.push(pkt);
        }
        for pkt in ext_packets {
            if self.showcase_active {
                continue;
            }
            self.last_ext_update = Some(Instant::now());

            // Skip YouTube ads cleanly
            if pkt.is_ad {
                self.clock.set_playing(false);
                self.status_hint = "Đang phát quảng cáo YouTube...".to_string();
                self.ensure_timer();
                continue;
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
                self.current_offset_ms = *self.cfg.track_offsets.get(&self.track_sig).unwrap_or(&0);
                self.bubbles.clear();
                self.renderer.clear_word_cache();
                self.clock.reset(pkt.position, pkt.is_playing, pkt.duration);

                // If extension didn't attach captions yet, start LRCLIB + NetEase + Kugou lookup in parallel
                if pkt.captions.as_ref().is_none_or(|c| c.is_empty()) && !pkt.title.is_empty() {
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
                self.clock.sync_position(pkt.position, None, false);
            }

            // Full YouTube CC captions array arrived! Overrides LRCLIB with exact MV-synced CC!
            if let Some(ref cues) = pkt.captions {
                if !cues.is_empty() {
                    let parsed = parse_youtube_captions_to_bubbles(cues);
                    if !parsed.is_empty() {
                        self.lookup_token += 1; // Cancel any pending LRCLIB overwrite
                        self.is_live_wall_mode = false;
                        self.ext_has_captions = true;
                        self.bubbles = parsed;
                        self.renderer.clear_word_cache();
                        self.source_badge = match pkt.captions_lang.as_deref() {
                            Some(lang) if !lang.is_empty() => format!("YouTube CC ({lang})"),
                            _ => "YouTube CC".to_string(),
                        };
                        self.status_hint.clear();
                    }
                }
            }

            // Live CC DOM fallback (when YouTube pot token blocked json3 but user turned CC on!)
            if !self.ext_has_captions {
                if let Some(ref live_txt) = pkt.live_caption_text {
                    let clean = live_txt.trim();
                    if !clean.is_empty() && clean != self.last_live_caption {
                        // Emit only newly appended words if caption grew incrementally
                        let new_part = if let Some(rest) = clean.strip_prefix(&self.last_live_caption) {
                            rest.trim()
                        } else {
                            clean
                        };
                        self.last_live_caption = clean.to_string();
                        let words = split_line_into_words(new_part);
                        if !words.is_empty() {
                            if !self.is_live_wall_mode {
                                self.bubbles.clear();
                                self.renderer.clear_word_cache();
                                self.is_live_wall_mode = true;
                                self.source_badge = "YouTube CC Live".to_string();
                                self.status_hint.clear();
                            }
                            let now_sec = self.start_instant.elapsed().as_secs_f64();
                            for (i, w_text) in words.into_iter().enumerate() {
                                self.live_seq += 1;
                                let seq = self.live_seq;
                                self.bubbles.push(LyricWordBubble {
                                    id: 1_000_000 + seq,
                                    text: w_text,
                                    start_time: now_sec + i as f64 * 0.16,
                                    end_time: now_sec + 3.0,
                                    line_index: seq as usize,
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

        // 3. Drain Windows SMTC packets (active whenever YouTube Extension isn't currently driving playback)
        let ext_is_fresh = self
            .last_ext_update
            .is_some_and(|t| t.elapsed() < Duration::from_secs(3));

        let mut smtc_packets = Vec::new();
        while let Ok(s) = self.smtc_rx.try_recv() {
            smtc_packets.push(s);
        }
        for snap in smtc_packets {
            if self.showcase_active || ext_is_fresh {
                continue;
            }
            let sig = track_signature(&snap.title, &snap.artist);
            let changed = sig != self.track_sig;

            if changed {
                self.track_title = snap.title.clone();
                self.track_artist = snap.artist.clone();
                self.track_sig = sig.clone();
                self.is_live_wall_mode = false;
                self.ext_has_captions = false;
                self.last_ext_video_id.clear();
                self.current_offset_ms = *self.cfg.track_offsets.get(&sig).unwrap_or(&0);
                self.bubbles.clear();
                self.renderer.clear_word_cache();
                self.source_badge = "SMTC".to_string();
                self.clock.reset(snap.position, snap.is_playing, snap.duration);
                if snap.is_playing {
                    self.clock
                        .sync_position(snap.position, Some(snap.last_updated_unix_ms), true);
                }
                self.trigger_async_lyrics_lookup(snap.title, snap.artist, snap.album, snap.duration, false);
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
    }

    fn tick_and_render(&mut self) {
        self.process_incoming_events();

        let now = Instant::now();
        let dt = (now - self.last_frame_instant).as_secs_f32().clamp(0.001, 0.05);
        self.last_frame_instant = now;
        let now_sec = self.start_instant.elapsed().as_secs_f64();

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

        // Smooth auto-hide fade when paused (while locked)
        if self.clock.is_playing {
            self.paused_since = None;
            self.paused_fade_alpha = (self.paused_fade_alpha + dt * 4.5).min(1.0);
        } else {
            let ps = *self.paused_since.get_or_insert(now);
            if self.cfg.auto_hide_when_paused && ps.elapsed() > Duration::from_millis(2000) {
                self.paused_fade_alpha = (self.paused_fade_alpha - dt * 2.2).max(0.0);
            } else {
                self.paused_fade_alpha = 1.0;
            }
        }

        let effective_time = self.clock.current_time() + (self.current_offset_ms as f64) / 1000.0;

        let snap = RenderSnapshot {
            bubbles: &self.bubbles,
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
            cfg: &self.cfg,
        };

        let needs_more = self.renderer.render(&snap);
        if !needs_more {
            // True 0% CPU idle sleep until next SMTC / YouTube / Hotkey event arrives!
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
                    smtc::toggle_play_pause();
                }
            }
            CMD_TOGGLE_SHOWCASE => self.toggle_showcase(),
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
                self.show_toast("Nền: Trong suốt 100%");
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

    fn show_context_menu(&self) {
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
            let _ = AppendMenuW(menu, lock_flags, CMD_TOGGLE_LOCK, w!("Khóa xuyên chuột  (Ctrl+Alt+L)"));

            let vis_flags = MF_STRING | if self.visible { MF_CHECKED } else { MF_UNCHECKED };
            let _ = AppendMenuW(menu, vis_flags, CMD_TOGGLE_VISIBLE, w!("Hiện khung lời nhạc  (Ctrl+Alt+H)"));

            let _ = AppendMenuW(menu, MF_STRING, CMD_TOGGLE_PLAY, w!("Phát / Tạm dừng nhạc"));

            let demo_flags = MF_STRING | if self.showcase_active { MF_CHECKED } else { MF_UNCHECKED };
            let _ = AppendMenuW(menu, demo_flags, CMD_TOGGLE_SHOWCASE, w!("Chạy thử hiệu ứng bắn chữ"));

            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());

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
                    (CMD_BG_0, 0.0f32, w!("Trong suốt 100%")),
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
                let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, w!("Độ mờ nền khung"));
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
            let ah_f = MF_STRING | if self.cfg.auto_hide_when_paused { MF_CHECKED } else { MF_UNCHECKED };
            let _ = AppendMenuW(menu, ah_f, CMD_TOGGLE_AUTOHIDE, w!("Tự mờ ẩn khi tạm dừng"));
            let hd_f = MF_STRING | if self.cfg.show_track_header { MF_CHECKED } else { MF_UNCHECKED };
            let _ = AppendMenuW(menu, hd_f, CMD_TOGGLE_HEADER, w!("Hiện tên bài hát mờ ở đáy"));
            let _ = AppendMenuW(menu, MF_STRING, CMD_REFETCH_LYRICS, w!("Tìm lại lời bài này (Bỏ qua cache)"));
            if self.source_badge.starts_with("LRC Cục Bộ") {
                let _ = AppendMenuW(menu, MF_STRING, CMD_CLEAR_OVERRIDE, w!("Xóa file .lrc đã gán cho bài này"));
            }
            let _ = AppendMenuW(menu, MF_STRING, CMD_CLEAR_CACHE, w!("Xóa toàn bộ bộ nhớ đệm lời"));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, CMD_QUIT, w!("Thoát Float Lyric"));

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(self.hwnd);
            let _ = TrackPopupMenu(menu, TPM_BOTTOMALIGN | TPM_RIGHTBUTTON, pt.x, pt.y, 0, self.hwnd, None);
            let _ = DestroyMenu(menu);
        }
    }
}

fn compute_corner_pos(corner: &str, width: i32, height: i32) -> (i32, i32) {
    let margin = 18;
    unsafe {
        let mon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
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

unsafe fn add_tray_icon(hwnd: HWND, hinstance: HINSTANCE) {
    let icon = LoadIconW(hinstance, PCWSTR(1 as *const u16))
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
                let border = 8;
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
            return LRESULT(HTCAPTION as isize);
        }
        WM_CONTEXTMENU | WM_RBUTTONUP => {
            APP_STATE.with(|s| {
                if let Some(app) = s.borrow().as_ref() {
                    app.show_context_menu();
                }
            });
            LRESULT(0)
        }
        WM_TRAY_ICON => {
            let ev = (lparam.0 & 0xFFFF) as u32;
            if ev == WM_RBUTTONUP || ev == WM_LBUTTONUP {
                APP_STATE.with(|s| {
                    if let Some(app) = s.borrow().as_ref() {
                        app.show_context_menu();
                    }
                });
            }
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
        WM_EXITSIZEMOVE => {
            let mut rc = RECT::default();
            if GetWindowRect(hwnd, &mut rc).is_ok() {
                APP_STATE.with(|s| {
                    if let Some(app) = s.borrow_mut().as_mut() {
                        app.cfg.x = rc.left;
                        app.cfg.y = rc.top;
                        app.cfg.width = (rc.right - rc.left).clamp(220, 1200);
                        app.cfg.height = (rc.bottom - rc.top).clamp(130, 800);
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

        let hinstance: HINSTANCE = GetModuleHandleW(None)?.into();
        let class_name = w!("FloatLyricNativeD2DWindow");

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
        cfg.width = cfg.width.clamp(220, 1200);
        cfg.height = cfg.height.clamp(130, 800);
        if !cfg.has_saved_pos {
            let (x, y) = compute_corner_pos(&cfg.corner, cfg.width, cfg.height);
            cfg.x = x;
            cfg.y = y;
        }

        let mut ex_style = WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP;
        if cfg.always_on_top {
            ex_style |= WS_EX_TOPMOST;
        }
        if cfg.locked {
            ex_style |= WS_EX_TRANSPARENT | WS_EX_LAYERED;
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

        // Register Global Hotkeys
        let mods = HOT_KEY_MODIFIERS(MOD_CONTROL.0 | MOD_ALT.0 | MOD_NOREPEAT.0);
        let _ = RegisterHotKey(hwnd, HK_TOGGLE_LOCK, mods, 'L' as u32);
        let _ = RegisterHotKey(hwnd, HK_TOGGLE_VISIBLE, mods, 'H' as u32);
        let _ = RegisterHotKey(hwnd, HK_OFFSET_MINUS, mods, 0xDB); // VK_OEM_4 '['
        let _ = RegisterHotKey(hwnd, HK_OFFSET_PLUS, mods, 0xDD);  // VK_OEM_6 ']'

        let dpi = GetDpiForWindow(hwnd) as f32;
        let renderer = Direct2DRenderer::new(hwnd, cfg.width as u32, cfg.height as u32, dpi)?;

        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("Failed to start Tokio runtime");

        let (smtc_tx, smtc_rx) = unbounded_channel::<SmtcSnapshot>();
        let (ext_tx, ext_rx) = unbounded_channel::<ExtensionMediaPacket>();
        let (lyrics_tx, lyrics_rx) = unbounded_channel::<LyricsReadyMsg>();

        // Wake Win32 UI thread immediately whenever SMTC or YouTube Extension pushes an event!
        let hwnd_raw = hwnd.0 as isize;
        let (smtc_inner_tx, mut smtc_inner_rx) = unbounded_channel::<SmtcSnapshot>();
        smtc::spawn_smtc_watcher(smtc_inner_tx);
        rt.spawn(async move {
            while let Some(snap) = smtc_inner_rx.recv().await {
                let _ = smtc_tx.send(snap);
                let _ = PostMessageW(HWND(hwnd_raw as *mut _), WM_WAKE_EVENT, WPARAM(0), LPARAM(0));
            }
        });

        let (ext_inner_tx, mut ext_inner_rx) = unbounded_channel::<ExtensionMediaPacket>();
        rt.spawn(bridge_http::run_http_bridge(ext_inner_tx));
        rt.spawn(async move {
            while let Some(pkt) = ext_inner_rx.recv().await {
                let _ = ext_tx.send(pkt);
                let _ = PostMessageW(HWND(hwnd_raw as *mut _), WM_WAKE_EVENT, WPARAM(0), LPARAM(0));
            }
        });

        let now = Instant::now();
        let mut state = AppState {
            hwnd,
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
            is_live_wall_mode: false,
            live_seq: 0,
            last_live_caption: String::new(),
            current_offset_ms: 0,
            lookup_token: 0,
            showcase_active: false,
            last_ext_update: None,
            last_ext_video_id: String::new(),
            ext_has_captions: false,
            paused_since: None,
            paused_fade_alpha: 1.0,
            toast_text: String::new(),
            toast_until: None,
            rt,
            fetcher: Arc::new(LyricsFetcher::new()),
            smtc_rx,
            ext_rx,
            lyrics_tx,
            lyrics_rx,
        };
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
    }

    Ok(())
}
