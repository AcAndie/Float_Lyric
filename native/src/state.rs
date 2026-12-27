use crate::bridge_http::ExtensionMediaPacket;
use crate::clock::MediaClock;
use crate::config::{
    app_data_dir, cache_dir, is_autostart_enabled, save_config, set_autostart_enabled, AppConfig,
    DisplayMode, ThemeId,
};
use crate::logger;
use crate::lrc::{
    compute_organic_flow_x, compute_word_emphasis, detect_lyric_format, get_launch_seed,
    parse_any_lyrics, parse_lrc_full, parse_youtube_captions_full, split_line_into_words,
    stagger_flow_x, LyricFormat, LyricWordBubble, SyncedLine, SHOWCASE_ENHANCED_LRC,
};
use crate::lyrics::{
    clear_cached_entry, clear_manual_override, has_manual_override, save_manual_override,
    track_signature, LyricsFetcher, MatchedLyrics,
};
use crate::menu::{
    MenuSnapshot, CMD_BG_0, CMD_BG_20, CMD_BG_40, CMD_CLEAR_CACHE, CMD_CLEAR_OVERRIDE,
    CMD_CORNER_BL, CMD_CORNER_BR, CMD_CORNER_TL, CMD_CORNER_TR, CMD_MODE_KARAOKE,
    CMD_MODE_KINETIC, CMD_MODE_SCROLL, CMD_OFFSET_M100, CMD_OFFSET_M250, CMD_OFFSET_P100,
    CMD_OFFSET_P250, CMD_OFFSET_ZERO, CMD_OPEN_DATA_DIR, CMD_PROV_AMLL, CMD_PROV_KUGOU,
    CMD_PROV_LRCLIB, CMD_PROV_NETEASE, CMD_PROV_QQMUSIC, CMD_QUIT, CMD_REFETCH_LYRICS,
    CMD_SCALE_100, CMD_SCALE_115, CMD_SCALE_130, CMD_SCALE_80, CMD_SCALE_90, CMD_SMTC_AUTO,
    CMD_SMTC_BLOCK_CURRENT, CMD_SMTC_CLEAR_BLOCKED, CMD_SMTC_PIN_BASE, CMD_SMTC_PIN_MAX,
    CMD_SPEED_FAST, CMD_SPEED_NORM, CMD_SPEED_SLOW, CMD_THEME_CLASSIC, CMD_THEME_TEAL,
    CMD_THEME_TWILIGHT, CMD_TOGGLE_AUTOHIDE, CMD_TOGGLE_AUTOSTART, CMD_TOGGLE_EXCLUDE_CAPTURE,
    CMD_TOGGLE_FULLSCREEN_HIDE, CMD_TOGGLE_FX, CMD_TOGGLE_HEADER, CMD_TOGGLE_HOVER_FADE,
    CMD_TOGGLE_LOCK, CMD_TOGGLE_LOW_RAM, CMD_TOGGLE_PLAY, CMD_TOGGLE_SHOWCASE, CMD_TOGGLE_TOPMOST,
    CMD_TOGGLE_TRANSLATION, CMD_TOGGLE_VISIBLE,
};
use crate::providers::kugou::decrypt_kugou_krc_bytes;
use crate::renderer::{Direct2DRenderer, RenderSnapshot};
use crate::smtc::{friendly_app_label, SmtcController, SmtcSnapshot};
use crate::window::{
    compute_corner_pos, is_fullscreen_app_active, VsyncPacer, WakeSender, WindowAction,
};
use std::fs;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedReceiver;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, POINT, RECT};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetWindowRect, SW_SHOWNORMAL};

/// Generous watchdog timeout (5.2s) tolerates Chrome background-tab timer throttling
/// while still stopping quickly if a browser crashes without firing `tabs.onRemoved`.
const EXT_WATCHDOG_MS: u64 = 5200;

/// Extracts only the newly appended trailing words from rolling 2-line YouTube DOM captions
/// by finding the longest case-insensitive suffix/prefix word overlap.
fn extract_new_live_caption_words(prev: &str, curr: &str) -> Vec<String> {
    let curr_words = split_line_into_words(curr);
    if curr_words.is_empty() {
        return Vec::new();
    }
    let prev_words = split_line_into_words(prev);
    if prev_words.is_empty() {
        return curr_words;
    }

    let max_overlap = prev_words.len().min(curr_words.len());
    for overlap in (1..=max_overlap).rev() {
        let matched = prev_words[prev_words.len() - overlap..]
            .iter()
            .zip(&curr_words[..overlap])
            .all(|(a, b)| a.eq_ignore_ascii_case(b));
        if matched {
            return curr_words[overlap..].to_vec();
        }
    }
    curr_words
}

pub struct LyricsReadyMsg {
    pub lookup_token: u64,
    pub matched: Option<MatchedLyrics>,
}

pub struct AppState {
    pub hwnd: HWND,
    pub hinstance: HINSTANCE,
    pub cfg: AppConfig,
    pub visible: bool,
    pub renderer: Direct2DRenderer,
    pub pacer: Arc<VsyncPacer>,
    pub clock: MediaClock,
    pub start_instant: Instant,
    pub last_frame_instant: Instant,

    // Current track & lyrics
    pub track_title: String,
    pub track_artist: String,
    pub track_sig: String,
    pub source_badge: String,
    pub status_hint: String,
    pub bubbles: Vec<LyricWordBubble>,
    pub lines: Vec<SyncedLine>,
    pub is_live_wall_mode: bool,
    pub live_seq: u64,
    pub last_live_caption: String,
    pub current_offset_ms: i32,
    pub lookup_token: u64,
    pub showcase_active: bool,
    pub has_manual_override: bool,
    pub playback_stopped: bool,

    // Source arbitration (YouTube Extension takes priority while active)
    pub last_ext_update: Option<Instant>,
    pub last_ext_video_id: String,
    pub ext_driving: bool,
    pub active_ext_tab_id: Option<i64>,
    pub active_ext_playing_at: Option<Instant>,
    pub ext_has_captions: bool,
    pub was_in_ad: bool,
    pub latest_smtc_snapshot: Option<SmtcSnapshot>,
    pub current_smtc_app_id: String,
    pub menu_smtc_apps: Vec<String>,

    // Smooth pause fade, locked hover-dim, fullscreen auto-hide & toast
    pub paused_since: Option<Instant>,
    pub paused_fade_alpha: f32,
    pub hover_dim_alpha: f32,
    pub last_fs_check: Instant,
    pub in_fullscreen_app: bool,
    pub was_idle_trimmed: bool,
    pub toast_text: String,
    pub toast_until: Option<Instant>,

    // Async background channels (single-threaded Tokio Handle + graceful shutdown trigger)
    pub rt: tokio::runtime::Handle,
    pub _rt_shutdown: Option<tokio::sync::oneshot::Sender<()>>,
    pub fetcher: Arc<LyricsFetcher>,
    pub smtc_ctrl: SmtcController,
    pub smtc_rx: UnboundedReceiver<SmtcSnapshot>,
    pub ext_rx: UnboundedReceiver<ExtensionMediaPacket>,
    pub lyrics_tx: WakeSender<LyricsReadyMsg>,
    pub lyrics_rx: UnboundedReceiver<LyricsReadyMsg>,
    pub notice_rx: UnboundedReceiver<String>,
}

impl AppState {
    pub fn show_toast(&mut self, msg: impl Into<String>) {
        self.toast_text = msg.into();
        self.toast_until = Some(Instant::now() + Duration::from_millis(2300));
        self.ensure_pacer();
    }

    pub fn ensure_pacer(&mut self) {
        if self.visible {
            self.was_idle_trimmed = false;
            self.pacer.set_active(true);
        }
    }

    pub fn stop_pacer(&mut self) {
        self.pacer.set_active(false);
    }

    pub fn apply_lock_style(&mut self, locked: bool, notify: bool) -> Vec<WindowAction> {
        self.cfg.locked = locked;
        save_config(&self.cfg);
        if notify {
            self.show_toast(if locked {
                "Đã khóa xuyên chuột & ẩn khung · Ctrl+Alt+L để mở"
            } else {
                "Đã mở khóa — Kéo khung đặt góc hoặc chuột phải để chỉnh"
            });
        }
        self.ensure_pacer();
        vec![WindowAction::ApplyLockAndTopmost {
            locked,
            always_on_top: self.cfg.always_on_top,
        }]
    }

    pub fn clear_stopped_playback(&mut self) {
        self.lookup_token += 1;
        self.clock.reset(0.0, false, 0.0, 1.0);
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
        self.ensure_pacer();
    }

    pub fn apply_smtc_snapshot(&mut self, snap: SmtcSnapshot) {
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
            self.has_manual_override = has_manual_override(&sig, snap.duration);
            self.last_ext_video_id.clear();
            self.current_offset_ms = self.cfg.get_track_offset(&sig, snap.duration);
            self.bubbles.clear();
            self.lines.clear();
            self.renderer.clear_word_cache();
            self.source_badge = friendly_app_label(&snap.source_app_id);
            self.clock
                .reset(snap.position, snap.is_playing, snap.duration, snap.playback_rate);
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
            self.clock.set_playback_rate(snap.playback_rate);
            self.clock.set_playing(snap.is_playing);
            self.clock
                .sync_position(snap.position, Some(snap.last_updated_unix_ms), false);
        }

        self.ensure_pacer();
    }

    pub fn snap_to_corner(&mut self, corner: &str) -> Vec<WindowAction> {
        self.cfg.corner = corner.to_string();
        let (x, y) = compute_corner_pos(Some(self.hwnd), corner, self.cfg.width, self.cfg.height);
        self.cfg.x = x;
        self.cfg.y = y;
        self.cfg.has_saved_pos = true;
        save_config(&self.cfg);
        self.ensure_pacer();
        vec![WindowAction::MoveWindow {
            x,
            y,
            width: self.cfg.width,
            height: self.cfg.height,
        }]
    }

    pub fn adjust_offset(&mut self, delta_ms: i32, reset: bool) {
        let next = if reset {
            0
        } else {
            (self.current_offset_ms + delta_ms).clamp(-5000, 5000)
        };
        self.current_offset_ms = next;
        if !self.track_sig.is_empty() {
            self.cfg
                .set_track_offset(&self.track_sig, self.clock.duration, next);
            save_config(&self.cfg);
        }
        self.show_toast(format!(
            "Bù trễ lời: {}{:.2}s",
            if next >= 0 { "+" } else { "" },
            next as f64 / 1000.0
        ));
    }

    pub fn toggle_showcase(&mut self) {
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
            self.clock.reset(0.0, true, 35.0, 1.0);
            self.paused_since = None;
            self.paused_fade_alpha = 1.0;
            self.show_toast("Đang chạy thử hiệu ứng lời nhạc (Enhanced LRC)");
        }
        self.ensure_pacer();
    }

    pub fn trigger_async_lyrics_lookup(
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
        self.status_hint = format!("Đang tìm lời: {title}...");

        self.rt.spawn(async move {
            let matched = fetcher
                .match_track(&title, &artist, &album, duration, bypass_cache, pcfg)
                .await;
            let _ = tx.send(LyricsReadyMsg {
                lookup_token: token,
                matched,
            });
        });
    }

    pub fn apply_dropped_lrc_file(&mut self, path_str: &str) {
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

        let decoded_str = if raw_bytes.starts_with(b"krc1") {
            match decrypt_kugou_krc_bytes(&raw_bytes) {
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
        let dur = if self.clock.duration > 5.0 {
            self.clock.duration
        } else {
            180.0
        };
        let parsed = parse_any_lyrics(cleaned, fmt, None, dur);
        if parsed.bubbles.is_empty() {
            self.show_toast("Tệp không có dòng lời hợp lệ");
            return;
        }

        if !self.track_sig.is_empty() {
            save_manual_override(&self.track_sig, self.clock.duration, cleaned);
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

    pub fn build_menu_snapshot(&mut self) -> MenuSnapshot {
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
        self.menu_smtc_apps
            .truncate(CMD_SMTC_PIN_MAX - CMD_SMTC_PIN_BASE);

        MenuSnapshot {
            cfg: self.cfg.clone(),
            visible: self.visible,
            showcase_active: self.showcase_active,
            track_title: self.track_title.clone(),
            source_badge: self.source_badge.clone(),
            current_offset_ms: self.current_offset_ms,
            has_manual_override: self.has_manual_override,
            current_smtc_app_id: self.current_smtc_app_id.clone(),
            menu_smtc_apps: self.menu_smtc_apps.clone(),
        }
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
                let fmt = if m.is_plain {
                    LyricFormat::Plain
                } else {
                    m.format
                };
                let synced =
                    parse_any_lyrics(&m.raw_lrc, fmt, m.secondary_lrc.as_deref(), m.duration);
                self.bubbles = synced.bubbles;
                self.lines = synced.lines;
                self.renderer.clear_word_cache();
                self.source_badge = match m.provider.as_str() {
                    "override" => "LRC Cục Bộ".to_string(),
                    "amll_ttml" => "AMLL TTML".to_string(),
                    "netease_yrc" => "NetEase YRC".to_string(),
                    "kugou_krc" => "Kugou KRC".to_string(),
                    "qqmusic" => {
                        if m.secondary_lrc.is_some() {
                            "QQ Music (+Dịch)".to_string()
                        } else {
                            "QQ Music".to_string()
                        }
                    }
                    "cache:amll_ttml" => "Cache (AMLL)".to_string(),
                    "cache:netease_yrc" => "Cache (NetEase YRC)".to_string(),
                    "cache:netease" => "Cache (NetEase)".to_string(),
                    "cache:qqmusic" => "Cache (QQ Music)".to_string(),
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
                    "lrclib_plain" => "LRCLIB (Ước lượng)".to_string(),
                    _ => "LRCLIB".to_string(),
                };
                self.status_hint.clear();
            } else if !self.ext_has_captions {
                self.status_hint =
                    "Chưa tìm thấy lời · Bật CC YouTube hoặc kéo thả file .lrc vào đây".to_string();
            }
            self.ensure_pacer();
        }

        // 2. Drain YouTube CC Extension packets (HIGHEST PRIORITY while active)
        let mut ext_packets = Vec::new();
        while let Ok(pkt) = self.ext_rx.try_recv() {
            ext_packets.push(pkt);
        }
        for pkt in ext_packets {
            if self.showcase_active {
                continue;
            }

            if pkt.is_stopped {
                let matches_active = pkt.tab_id.is_none()
                    || self.active_ext_tab_id.is_none()
                    || pkt.tab_id == self.active_ext_tab_id;
                if matches_active {
                    self.active_ext_tab_id = None;
                    self.active_ext_playing_at = None;
                    self.ext_driving = false;
                    self.last_ext_update = None;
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

            if let Some(tid) = pkt.tab_id {
                if pkt.is_playing && !pkt.is_ad {
                    self.active_ext_tab_id = Some(tid);
                    self.active_ext_playing_at = Some(Instant::now());
                } else if self.active_ext_tab_id.is_some_and(|active| active != tid)
                    && self
                        .active_ext_playing_at
                        .is_some_and(|t| t.elapsed() < Duration::from_millis(3000))
                {
                    continue;
                }
            }
            self.last_ext_update = Some(Instant::now());
            self.ext_driving = true;
            self.playback_stopped = false;

            if pkt.is_ad {
                self.was_in_ad = true;
                self.clock.set_playing(false);
                self.status_hint = "Đang phát quảng cáo YouTube...".to_string();
                self.ensure_pacer();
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
                self.has_manual_override = has_manual_override(&self.track_sig, pkt.duration);
                self.current_offset_ms = self.cfg.get_track_offset(&self.track_sig, pkt.duration);
                if let Some(ref site) = pkt.source_site {
                    if !site.is_empty() {
                        self.source_badge = site.clone();
                    }
                }
                self.bubbles.clear();
                self.lines.clear();
                self.renderer.clear_word_cache();
                self.clock
                    .reset(pkt.position, pkt.is_playing, pkt.duration, pkt.playback_rate);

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
                self.clock.set_playback_rate(pkt.playback_rate);
                self.clock.set_playing(pkt.is_playing);
                self.clock.sync_position(pkt.position, None, exited_ad);
            }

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

            if !self.ext_has_captions && !self.has_manual_override {
                if let Some(ref live_txt) = pkt.live_caption_text {
                    let clean = live_txt.trim();
                    if !clean.is_empty() && clean != self.last_live_caption {
                        let words = extract_new_live_caption_words(&self.last_live_caption, clean);
                        self.last_live_caption = clean.to_string();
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
                            let last_spawn = self
                                .bubbles
                                .last()
                                .and_then(|b| b.spawn_wall_sec)
                                .unwrap_or(now_sec - 0.20);
                            let base_spawn = (last_spawn + 0.18).clamp(now_sec, now_sec + 0.75);
                            let step = if w_count > 6 { 0.16 } else { 0.19 };
                            for (i, w_text) in words.into_iter().enumerate() {
                                self.live_seq += 1;
                                let seq = self.live_seq;
                                let emphasis =
                                    compute_word_emphasis(&w_text, 0.45, 0.45, i + 1 == w_count);
                                let raw_x = compute_organic_flow_x(seq as usize, emphasis);
                                let prev1 = self.bubbles.last().map(|b| b.flow_x);
                                let prev2 = self
                                    .bubbles
                                    .len()
                                    .checked_sub(2)
                                    .map(|k| self.bubbles[k].flow_x);
                                let flow_x = stagger_flow_x(raw_x, prev1, prev2);
                                let spawn_t = base_spawn + i as f64 * step;
                                self.bubbles.push(LyricWordBubble {
                                    id: 1_000_000 + seq,
                                    text: w_text,
                                    start_time: spawn_t,
                                    end_time: spawn_t + step,
                                    line_index: line_idx,
                                    emphasis,
                                    flow_x,
                                    seed: get_launch_seed(seq as usize),
                                    spawn_wall_sec: Some(spawn_t),
                                });
                            }
                            if self.bubbles.len() > 48 {
                                let drop_n = self.bubbles.len() - 48;
                                self.bubbles.drain(0..drop_n);
                            }
                        }
                    }
                }
            }

            self.ensure_pacer();
        }

        // 3. Drain Windows SMTC packets — ALWAYS cache latest_smtc_snapshot so Stop/Playing state stays fresh!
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

    pub fn tick_and_render(&mut self) {
        self.pacer.mark_frame_started();
        self.process_incoming_events();

        let now = Instant::now();
        let dt = (now - self.last_frame_instant)
            .as_secs_f32()
            .clamp(0.001, 0.05);
        self.last_frame_instant = now;
        let now_sec = self.start_instant.elapsed().as_secs_f64();

        // Smart Extension Watchdog:
        // If Chrome throttles a background YouTube tab past 5.2s while SMTC STILL shows Playing,
        // hand off smoothly to SMTC (preserving captions if same song!) instead of killing lyrics!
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
                    let smtc_sig = track_signature(&smtc_snap.title, &smtc_snap.artist);
                    if smtc_sig == self.track_sig {
                        // Same song still playing in throttled browser tab -> keep lyrics & sync from SMTC!
                        self.clock.set_playback_rate(smtc_snap.playback_rate);
                        self.clock.sync_position(
                            smtc_snap.position,
                            Some(smtc_snap.last_updated_unix_ms),
                            false,
                        );
                    } else {
                        self.apply_smtc_snapshot(smtc_snap);
                    }
                } else {
                    self.clear_stopped_playback();
                }
            }
        }

        // Loop showcase preview seamlessly
        if self.showcase_active && self.clock.is_playing && self.clock.current_time() >= 34.5 {
            self.clock.reset(0.0, true, 35.0, 1.0);
            self.renderer.clear_word_cache();
        }

        // Expire toast
        if let Some(until) = self.toast_until {
            if now >= until {
                self.toast_text.clear();
                self.toast_until = None;
            }
        }

        // Periodic Exclusive + Borderless Fullscreen detection (every 1.2s)
        if self.cfg.auto_hide_fullscreen
            && self.last_fs_check.elapsed() >= Duration::from_millis(1200)
        {
            self.last_fs_check = now;
            self.in_fullscreen_app = is_fullscreen_app_active(self.hwnd);
        } else if !self.cfg.auto_hide_fullscreen {
            self.in_fullscreen_app = false;
        }

        // Smooth auto-hide fade when paused, stopped, or in fullscreen game/video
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

        // Smooth Fade-on-Hover when locked click-through so user can read/click behind lyrics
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
            cfg: &self.cfg,
        };

        let needs_more = self.renderer.render(&snap);
        if !needs_more {
            self.stop_pacer();
            if !self.was_idle_trimmed {
                self.renderer.trim_gpu_memory();
                self.was_idle_trimmed = true;
            }
        } else {
            self.was_idle_trimmed = false;
        }
    }

    pub fn handle_menu_command(&mut self, cmd: usize) -> Vec<WindowAction> {
        let mut actions = Vec::new();
        match cmd {
            CMD_TOGGLE_LOCK => {
                actions.extend(self.apply_lock_style(!self.cfg.locked, true));
            }
            CMD_TOGGLE_VISIBLE => {
                self.visible = !self.visible;
                if self.visible {
                    self.ensure_pacer();
                } else {
                    self.stop_pacer();
                    self.renderer.trim_gpu_memory();
                    self.was_idle_trimmed = true;
                }
                actions.push(WindowAction::SetVisible(self.visible));
            }
            CMD_TOGGLE_PLAY => {
                if self.showcase_active {
                    let next = !self.clock.is_playing;
                    self.clock.set_playing(next);
                    self.ensure_pacer();
                } else {
                    crate::smtc::toggle_play_pause(self.smtc_ctrl.filter.clone());
                }
            }
            CMD_TOGGLE_SHOWCASE => self.toggle_showcase(),
            CMD_MODE_KINETIC => {
                self.cfg.display_mode = DisplayMode::KineticBurst;
                save_config(&self.cfg);
                self.show_toast("Kiểu lời: Bắn chữ nghệ thuật (3-Zone)");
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
            CMD_CORNER_BR => actions.extend(self.snap_to_corner("bottom-right")),
            CMD_CORNER_BL => actions.extend(self.snap_to_corner("bottom-left")),
            CMD_CORNER_TR => actions.extend(self.snap_to_corner("top-right")),
            CMD_CORNER_TL => actions.extend(self.snap_to_corner("top-left")),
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
                self.ensure_pacer();
            }
            CMD_TOGGLE_HEADER => {
                self.cfg.show_track_header = !self.cfg.show_track_header;
                save_config(&self.cfg);
                self.ensure_pacer();
            }
            CMD_TOGGLE_TOPMOST => {
                let next = !self.cfg.always_on_top;
                self.cfg.always_on_top = next;
                save_config(&self.cfg);
                self.show_toast(if next {
                    "Đã bật Luôn nổi trên cùng"
                } else {
                    "Đã tắt Luôn nổi trên cùng"
                });
                actions.push(WindowAction::SetTopmost(next));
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
                    "Đã bật tự ẩn khi Fullscreen (Game / Video)"
                } else {
                    "Đã tắt tự ẩn khi Fullscreen"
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
            CMD_TOGGLE_EXCLUDE_CAPTURE => {
                let next = !self.cfg.exclude_from_capture;
                self.cfg.exclude_from_capture = next;
                save_config(&self.cfg);
                self.show_toast(if next {
                    "Đã ẩn lời khỏi chia sẻ / quay màn hình (OBS/Zoom)"
                } else {
                    "Đã cho phép hiện lời khi quay màn hình"
                });
                actions.push(WindowAction::SetDisplayAffinity(next));
            }
            CMD_TOGGLE_LOW_RAM => {
                let next = !self.cfg.low_ram_mode;
                self.cfg.low_ram_mode = next;
                save_config(&self.cfg);
                self.pacer.set_cap_60fps(next);
                self.renderer.set_low_ram_mode(next);
                self.show_toast(if next {
                    "Đã bật tiết kiệm RAM (Render CPU/WARP · ~60 FPS)"
                } else {
                    "Đã chuyển sang GPU phần cứng (Mượt tối đa · 0.3% CPU)"
                });
            }
            CMD_PROV_AMLL => {
                self.cfg.enable_amll = !self.cfg.enable_amll;
                save_config(&self.cfg);
                if self.cfg.enable_amll {
                    let _guard = self.rt.enter();
                    self.fetcher.warmup_background(self.cfg.provider_config());
                }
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
            CMD_PROV_QQMUSIC => {
                self.cfg.enable_qqmusic = !self.cfg.enable_qqmusic;
                save_config(&self.cfg);
                self.show_toast(if self.cfg.enable_qqmusic {
                    "Đã bật nguồn QQ Music (LRC + Dịch)"
                } else {
                    "Đã tắt nguồn QQ Music"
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
                    let dur = self.clock.duration;
                    clear_cached_entry(&self.track_sig, dur, self.cfg.provider_config());
                    self.ext_has_captions = false;
                    let title = self.track_title.clone();
                    let artist = self.track_artist.clone();
                    self.trigger_async_lyrics_lookup(title, artist, String::new(), dur, true);
                    self.show_toast("Đang tìm lại lời (AMLL / LRCLIB / QQ / NetEase / Kugou)...");
                }
            }
            CMD_CLEAR_OVERRIDE => {
                if !self.track_sig.is_empty() {
                    let dur = self.clock.duration;
                    clear_manual_override(&self.track_sig, dur);
                    self.has_manual_override = false;
                    let title = self.track_title.clone();
                    let artist = self.track_artist.clone();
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
            CMD_QUIT => {
                actions.push(WindowAction::DestroyWindow);
            }
            _ => {}
        }
        actions
    }

    fn set_scale(&mut self, s: f32) {
        self.cfg.bubble_scale = s;
        save_config(&self.cfg);
        self.renderer.clear_word_cache();
        self.show_toast(format!("Cỡ chữ: {}%", (s * 100.0).round() as i32));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_new_live_caption_words_deduplicates_rolling_lines() {
        let prev = "Indifference is one of the silent";
        let curr = "of the silent killers of success";
        let added = extract_new_live_caption_words(prev, curr);
        assert_eq!(added, vec!["killers", "of", "success"]);

        let same = extract_new_live_caption_words(curr, curr);
        assert!(same.is_empty());

        let fresh = extract_new_live_caption_words(curr, "Completely new sentence");
        assert_eq!(fresh, vec!["Completely", "new", "sentence"]);
    }
}
