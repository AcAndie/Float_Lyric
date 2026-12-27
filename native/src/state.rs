use crate::bridge_http::{
    AppRemoteState, BridgeControlRequest, ExtensionMediaPacket, RemoteControlPatch,
    SyncPreviewLine,
};
use crate::clock::{LyricTimeMap, MediaClock, MAX_OFFSET_MS, MIN_OFFSET_MS};
use crate::config::{
    app_data_dir, cache_dir, is_autostart_enabled, normalize_hex_color, resolve_cache_dir,
    save_config, set_autostart_enabled, AiConfig, AiProvider, AppConfig, DisplayMode, ThemeId,
};
use crate::logger;
use crate::lrc::{
    compute_organic_flow_x, compute_word_emphasis, detect_lyric_format, export_warped_lrc,
    get_launch_seed, parse_any_lyrics, parse_lrc_full, parse_youtube_captions_full,
    split_line_into_words, stagger_flow_x, LyricFormat, LyricWordBubble, SyncedLine,
    YoutubeCaptionCue, SHOWCASE_ENHANCED_LRC,
};
use crate::lyrics::{
    clear_cached_entry_for_ctx, clear_manual_override, has_manual_override, save_manual_override,
    track_signature, LyricsFetcher, MatchOutcome,
};
use crate::menu::{
    MenuSnapshot, CMD_BG_0, CMD_BG_20, CMD_BG_40, CMD_CLEAR_CACHE, CMD_CLEAR_OVERRIDE,
    CMD_CORNER_BL, CMD_CORNER_BR, CMD_CORNER_TL, CMD_CORNER_TR, CMD_MODE_KARAOKE,
    CMD_MODE_KINETIC, CMD_MODE_SCROLL, CMD_OFFSET_M100, CMD_OFFSET_M1000, CMD_OFFSET_M250,
    CMD_OFFSET_M5000, CMD_OFFSET_P100, CMD_OFFSET_P1000, CMD_OFFSET_P250, CMD_OFFSET_P5000,
    CMD_OFFSET_ZERO, CMD_OPEN_DATA_DIR, CMD_PROV_AMLL, CMD_PROV_KUGOU, CMD_PROV_LRCLIB,
    CMD_PROV_NETEASE, CMD_PROV_QQMUSIC, CMD_QUIT, CMD_REFETCH_LYRICS, CMD_REMIX_CLEAR_ANCHORS,
    CMD_REMIX_RATE_085, CMD_REMIX_RATE_100, CMD_REMIX_RATE_120, CMD_REMIX_RATE_125,
    CMD_REMIX_SAVE_LRC, CMD_REMIX_TAP_SYNC, CMD_SCALE_100, CMD_SCALE_115, CMD_SCALE_130,
    CMD_SCALE_80, CMD_SCALE_90, CMD_SMTC_AUTO, CMD_SMTC_BLOCK_CURRENT, CMD_SMTC_CLEAR_BLOCKED,
    CMD_SMTC_PIN_BASE, CMD_SMTC_PIN_MAX, CMD_SPEED_FAST, CMD_SPEED_NORM, CMD_SPEED_SLOW,
    CMD_THEME_CLASSIC, CMD_THEME_TEAL, CMD_THEME_TWILIGHT, CMD_TOGGLE_AUTOHIDE,
    CMD_TOGGLE_AUTOSTART, CMD_TOGGLE_EXCLUDE_CAPTURE, CMD_TOGGLE_FULLSCREEN_HIDE, CMD_TOGGLE_FX,
    CMD_TOGGLE_HEADER, CMD_TOGGLE_HOVER_FADE, CMD_TOGGLE_LOCK, CMD_TOGGLE_LOW_RAM,
    CMD_TOGGLE_PLAY, CMD_TOGGLE_SHOWCASE, CMD_TOGGLE_TOPMOST, CMD_TOGGLE_TRANSLATION,
    CMD_TOGGLE_VISIBLE,
};
use crate::providers::kugou::decrypt_kugou_krc_bytes;
use crate::providers::metadata::{ProviderId, ScriptLang, TrackContext};
use crate::providers::{classify_version_kind, detect_version_tags, token_similarity, VersionKind};
use crate::renderer::{Direct2DRenderer, RenderSnapshot};
use crate::smtc::{friendly_app_label, SmtcController, SmtcSnapshot};
use crate::window::{
    compute_corner_pos, is_fullscreen_app_active, VsyncPacer, WakeSender, WindowAction,
};
use std::fs;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedReceiver;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, POINT, RECT};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetWindowRect, SW_SHOWNORMAL};

/// Generous watchdog timeout (5.2s) tolerates Chrome background-tab timer throttling
/// while still stopping quickly if a browser crashes without firing `tabs.onRemoved`.
const EXT_WATCHDOG_MS: u64 = 5200;

/// Decides whether an incoming Windows SMTC snapshot should take ownership over an extension source.
/// - Active playing extension (YouTube CC or active TTS) keeps priority while fresh.
/// - Paused TTS or a paused YouTube tab NEVER blocks an actively playing music track from SMTC!
fn should_smtc_preempt_extension(
    ext_is_fresh: bool,
    ext_is_playing: bool,
    ext_is_tts: bool,
    ext_track_sig: &str,
    snap_is_playing: bool,
    snap_is_stopped: bool,
    snap_track_sig: &str,
) -> bool {
    if !ext_is_fresh {
        return true;
    }
    if ext_is_playing {
        return false;
    }
    if snap_is_playing && !snap_is_stopped {
        return ext_is_tts || snap_track_sig != ext_track_sig;
    }
    false
}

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
    pub outcome: MatchOutcome,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CcPolicyDecision {
    ApplyImmediately,
    BufferAsFallback,
    Ignore,
}

fn looks_like_music_video(pkt: &ExtensionMediaPacket, ctx: &TrackContext) -> bool {
    if pkt.video_id.starts_with("ytm:") || pkt.video_id.starts_with("yttrk:") {
        return true;
    }
    if ctx.music_attribution.is_some() || !ctx.music_attributions.is_empty() {
        return true;
    }
    if let Some(ref cat) = ctx.video_category {
        let c = cat.trim().to_ascii_lowercase();
        if c == "music" {
            return true;
        }
        // Explicitly non-music YouTube categories (talks, tutorials, news, gaming, tech...)
        if matches!(
            c.as_str(),
            "education"
                | "science & technology"
                | "news & politics"
                | "howto & style"
                | "gaming"
                | "sports"
                | "autos & vehicles"
                | "pets & animals"
                | "nonprofits & activism"
        ) {
            return false;
        }
    }
    if pkt
        .source_site
        .as_deref()
        .is_some_and(|s| s.contains("music.youtube"))
    {
        return true;
    }
    // If VIDEO_META hasn't delivered category yet on a song-length video (<= 9 min),
    // treat as potential music so YouTube CC never preempts online lyric lookup prematurely!
    if ctx.video_category.is_none() && ctx.duration > 30.0 && ctx.duration <= 540.0 {
        return true;
    }
    let lower = ctx.title.to_lowercase();
    lower.contains(" - ")
        || lower.contains(" | ")
        || lower.contains("mv")
        || lower.contains("official")
        || lower.contains("lyric")
        || lower.contains("vietsub")
        || lower.contains("remix")
        || lower.contains("cover")
        || lower.contains("audio")
        || lower.contains("nhạc")
        || lower.contains("ost")
        || ctx.title.contains('「')
        || ctx.title.contains('『')
        || ctx.title.contains('《')
}

/// Decides how incoming YouTube captions should interact with online synced lyrics:
/// - TTS -> always apply immediately
/// - Music videos -> NEVER cancel/overwrite online synced lyrics! Ignore ASR; buffer manual CC as fallback ONLY!
/// - Non-music spoken videos (talks/tutorials) -> apply immediately if user enabled or manual CC.
fn decide_cc_policy(
    is_tts: bool,
    cc_user_enabled: bool,
    cc_is_asr: bool,
    is_music: bool,
) -> CcPolicyDecision {
    if is_tts {
        return CcPolicyDecision::ApplyImmediately;
    }
    if is_music {
        if cc_is_asr {
            CcPolicyDecision::Ignore
        } else {
            // Even when YouTube's CC toggle happened to be left ON in Chrome (intercepted timedtext),
            // buffer it as fallback so real online/AI synced lyrics ALWAYS take priority over YT CC!
            CcPolicyDecision::BufferAsFallback
        }
    } else if cc_user_enabled || !cc_is_asr {
        CcPolicyDecision::ApplyImmediately
    } else {
        CcPolicyDecision::BufferAsFallback
    }
}

/// Checks whether a YouTube CC language code (e.g. `"en"`, `"en-US"`) conflicts with the
/// expected song language (e.g. `"fr"` from AI). Returns `false` if they conflict!
fn cc_lang_matches_expected(cc_lang: Option<&str>, expected_iso_lang: &str) -> bool {
    let exp = expected_iso_lang.trim().to_ascii_lowercase();
    if exp.is_empty() {
        return true;
    }
    let Some(raw_cc) = cc_lang.map(str::trim).filter(|s| !s.is_empty()) else {
        return true;
    };
    let cc_prefix = raw_cc
        .to_ascii_lowercase()
        .split(['-', '_'])
        .next()
        .unwrap_or("")
        .to_string();
    if cc_prefix.is_empty() {
        return true;
    }
    cc_prefix == exp
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExtMetaUpgrade {
    None,
    /// Stale SPA title updated or YouTube Content ID arrived -> MUST replace even cached online lyrics!
    IdentityChanged,
    /// Delayed description / keywords arrived -> re-lookup (bypassing earlier NegativeHit) if still unresolved or title-only.
    RichMetaAdded,
}

/// Classifies whether a follow-up packet for the SAME `video_id` carries upgraded metadata
/// (e.g. SPA title caught up after navigation, or delayed Content ID / description / keywords arrived).
fn classify_ext_meta_upgrade(
    prev_title: &str,
    prev_ctx: &TrackContext,
    pkt: &ExtensionMediaPacket,
    has_online_lyrics: bool,
    resolved_source: &str,
) -> ExtMetaUpgrade {
    if pkt.video_id.starts_with("tts:") {
        return ExtMetaUpgrade::None;
    }
    // 1. Stale title updated to real new title for this video_id (even if stale title hit cache in 1ms!)
    if !pkt.title.trim().is_empty() && pkt.title.trim() != prev_title.trim() {
        return ExtMetaUpgrade::IdentityChanged;
    }
    // 2. YouTube Content ID ("Music in this video") arrived asynchronously (audio-fingerprinted truth!)
    if pkt.music_attribution.is_some() && prev_ctx.music_attribution != pkt.music_attribution {
        return ExtMetaUpgrade::IdentityChanged;
    }
    // 3. Description / keywords arrived after initial lookup while we still have no lyrics or low-signal title-only match
    let got_new_desc = pkt.description.as_ref().is_some_and(|d| !d.trim().is_empty())
        && prev_ctx.description.is_none();
    let got_new_kws = !pkt.keywords.is_empty() && prev_ctx.keywords.is_empty();
    if (got_new_desc || got_new_kws) && (!has_online_lyrics || resolved_source == "Tiêu đề") {
        return ExtMetaUpgrade::RichMetaAdded;
    }
    ExtMetaUpgrade::None
}

fn extract_url_host(url: &str) -> String {
    let trimmed = url.trim().to_ascii_lowercase();
    let rest = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        .unwrap_or(&trimmed);
    rest.split('/').next().unwrap_or("").to_string()
}

fn is_browser_smtc_app(app_id: &str) -> bool {
    let label = friendly_app_label(app_id);
    if matches!(
        label.as_str(),
        "Google Chrome" | "Microsoft Edge" | "Firefox" | "Brave" | "Opera" | "Vivaldi"
    ) {
        return true;
    }
    let low = app_id.to_ascii_lowercase();
    low.contains("chrome")
        || low.contains("msedge")
        || low.contains("firefox")
        || low.contains("brave")
        || low.contains("opera")
        || low.contains("vivaldi")
}

/// Applies AI provider / endpoint / model / key changes safely:
/// automatically wipes the previous vendor's API key if the user switches to a different
/// AI provider or OpenAI-compatible host without supplying a new key (prevents cross-vendor key leak!).
fn apply_ai_config_patch(cfg: &mut AppConfig, patch: &RemoteControlPatch) -> bool {
    let prev_provider = cfg.ai_provider;
    let prev_host = extract_url_host(&cfg.ai_base_url);
    let mut changed = false;

    if let Some(p) = patch.ai_provider {
        if p != cfg.ai_provider {
            cfg.ai_provider = p;
            changed = true;
        }
    }
    if let Some(ref m) = patch.ai_model {
        let trimmed = m.trim().to_string();
        if trimmed != cfg.ai_model {
            cfg.ai_model = trimmed;
            changed = true;
        }
    }
    if let Some(ref u) = patch.ai_base_url {
        let trimmed = u.trim().to_string();
        if trimmed != cfg.ai_base_url {
            cfg.ai_base_url = trimmed;
            changed = true;
        }
    }

    if let Some(ref k) = patch.ai_api_key {
        let trimmed = k.trim().to_string();
        if trimmed != cfg.ai_api_key {
            cfg.ai_api_key = trimmed;
            changed = true;
        }
    } else {
        let new_host = extract_url_host(&cfg.ai_base_url);
        let switched_active_provider =
            cfg.ai_provider != AiProvider::Disabled && cfg.ai_provider != prev_provider;
        let switched_endpoint_host =
            cfg.ai_provider == AiProvider::OpenAiCompatible && !new_host.is_empty() && new_host != prev_host;
        if (switched_active_provider || switched_endpoint_host) && !cfg.ai_api_key.is_empty() {
            cfg.ai_api_key.clear();
            changed = true;
        }
    }

    changed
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
    pub resolved_title: String,
    pub resolved_artist: String,
    pub resolved_source: String,
    pub resolved_providers: Vec<String>,
    pub resolved_keywords: Vec<String>,
    pub resolved_iso_lang: String,
    pub ai_reason: String,
    pub matched_title: String,
    pub matched_artist: String,
    pub current_track_ctx: TrackContext,
    pub pending_fallback_cc: Option<(Vec<YoutubeCaptionCue>, Option<String>)>,
    /// True once online/AI synced lyrics have loaded for the active track (blocks YT CC & Live DOM CC from overwriting!)
    pub has_online_lyrics: bool,
    /// Video ID for which the user explicitly requested online/AI lyrics (blocks YT CC hijack)
    pub suppress_cc_for_video: String,
    pub source_badge: String,
    pub status_hint: String,
    pub bubbles: Vec<LyricWordBubble>,
    pub lines: Vec<SyncedLine>,
    pub is_live_wall_mode: bool,
    pub live_seq: u64,
    pub last_live_caption: String,
    pub current_offset_ms: i32,
    pub current_time_map: LyricTimeMap,
    pub current_version_kind: VersionKind,
    pub is_reference_fallback: bool,
    pub reference_orig_duration: Option<f64>,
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
    pub shared_ai_config: Arc<RwLock<AiConfig>>,
    pub smtc_ctrl: SmtcController,
    pub smtc_rx: UnboundedReceiver<SmtcSnapshot>,
    pub ext_rx: UnboundedReceiver<ExtensionMediaPacket>,
    pub control_rx: UnboundedReceiver<BridgeControlRequest>,
    pub active_caption_video: Arc<Mutex<String>>,
    pub preferred_cc_lang: Arc<Mutex<(String, String)>>,
    pub lyrics_tx: WakeSender<LyricsReadyMsg>,
    pub lyrics_rx: UnboundedReceiver<LyricsReadyMsg>,
    pub notice_rx: UnboundedReceiver<String>,
}

impl AppState {
    fn set_active_caption_video(&self, video_id: &str) {
        if let Ok(mut guard) = self.active_caption_video.lock() {
            guard.clear();
            guard.push_str(video_id);
        }
    }

    fn set_preferred_cc_lang(&self, video_id: &str, iso_lang: &str) {
        if let Ok(mut guard) = self.preferred_cc_lang.lock() {
            guard.0.clear();
            guard.0.push_str(video_id);
            guard.1.clear();
            guard.1.push_str(iso_lang);
        }
    }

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
        self.resolved_title.clear();
        self.resolved_artist.clear();
        self.resolved_source.clear();
        self.resolved_providers.clear();
        self.resolved_keywords.clear();
        self.resolved_iso_lang.clear();
        self.ai_reason.clear();
        self.matched_title.clear();
        self.matched_artist.clear();
        self.current_track_ctx = TrackContext::default();
        self.pending_fallback_cc = None;
        self.has_online_lyrics = false;
        self.suppress_cc_for_video.clear();
        self.source_badge.clear();
        self.last_ext_video_id.clear();
        self.set_active_caption_video("");
        self.set_preferred_cc_lang("", "");
        self.last_ext_update = None;
        self.ext_driving = false;
        self.ext_has_captions = false;
        self.was_in_ad = false;
        self.has_manual_override = false;
        self.is_live_wall_mode = false;
        self.current_offset_ms = 0;
        self.current_time_map = LyricTimeMap::default();
        self.current_version_kind = VersionKind::Original;
        self.is_reference_fallback = false;
        self.reference_orig_duration = None;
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
        let dur_jumped = self.clock.duration > 5.0
            && snap.duration > 5.0
            && (snap.duration - self.clock.duration).abs() > 12.0;
        let changed = sig != self.track_sig || dur_jumped;

        if changed {
            self.track_title = snap.title.clone();
            self.track_artist = snap.artist.clone();
            self.track_sig = sig.clone();
            self.resolved_title.clear();
            self.resolved_artist.clear();
            self.resolved_source.clear();
            self.resolved_providers.clear();
            self.resolved_keywords.clear();
            self.resolved_iso_lang.clear();
            self.ai_reason.clear();
            self.matched_title.clear();
            self.matched_artist.clear();
            self.pending_fallback_cc = None;
            self.has_online_lyrics = false;
            self.suppress_cc_for_video.clear();
            self.set_preferred_cc_lang("", "");
            self.current_version_kind =
                classify_version_kind(&detect_version_tags(&format!("{} {}", snap.title, snap.artist)));
            self.is_reference_fallback = false;
            self.reference_orig_duration = None;
            self.is_live_wall_mode = false;
            self.ext_has_captions = false;
            self.has_manual_override = has_manual_override(&sig, snap.duration);
            self.last_ext_video_id.clear();
            self.set_active_caption_video("");
            self.current_time_map = self.cfg.get_track_time_map(&sig, snap.duration);
            self.current_offset_ms = self.current_time_map.offset_ms;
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
            let ctx = TrackContext {
                title: snap.title,
                artist: snap.artist,
                album: snap.album,
                duration: snap.duration,
                manual_override: self.cfg.get_track_query_override(&sig),
                ..Default::default()
            };
            self.current_track_ctx = ctx.clone();
            self.trigger_async_lyrics_lookup(ctx, false, false);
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

    pub fn effective_lyric_time(&self) -> f64 {
        let media_t = self.clock.current_time();
        if self.is_live_wall_mode || self.showcase_active {
            (media_t + (self.current_offset_ms as f64) / 1000.0).max(0.0)
        } else {
            self.current_time_map.media_to_lyric(media_t)
        }
    }

    fn persist_current_time_map(&mut self) {
        if !self.track_sig.is_empty() && !self.showcase_active && self.track_sig != "showcase" {
            self.cfg
                .set_track_time_map(&self.track_sig, self.clock.duration, &self.current_time_map);
            save_config(&self.cfg);
        }
    }

    pub fn adjust_offset(&mut self, delta_ms: i32, reset: bool) {
        let next = if reset {
            0
        } else {
            (self.current_offset_ms + delta_ms).clamp(MIN_OFFSET_MS, MAX_OFFSET_MS)
        };
        self.current_offset_ms = next;
        self.current_time_map.set_offset_ms(next);
        self.persist_current_time_map();
        self.show_toast(format!(
            "Bù trễ lời: {}{:.2}s",
            if next >= 0 { "+" } else { "" },
            next as f64 / 1000.0
        ));
    }

    pub fn set_lyric_rate(&mut self, rate: f64, silent: bool) {
        let next = LyricTimeMap::sanitize_lyric_rate(rate);
        if (next - self.current_time_map.lyric_rate).abs() < 0.002 {
            return;
        }
        self.current_time_map.set_lyric_rate(next);
        self.persist_current_time_map();
        if !silent {
            self.show_toast(format!("Nhịp lời (Remix / Speed Up): {:.2}x", next));
        }
        self.ensure_pacer();
    }

    pub fn anchor_line_at_current_time(&mut self, line_idx: usize) {
        if self.showcase_active || self.is_live_wall_mode || self.lines.is_empty() {
            self.show_toast("Chưa có lời bài hát để neo nhịp");
            return;
        }
        let clamped_idx = line_idx.min(self.lines.len() - 1);
        let lyric_sec = self.lines[clamped_idx].start_time;
        let media_sec = self.clock.current_time();
        let solved_rate = self
            .current_time_map
            .add_or_update_anchor(media_sec, lyric_sec);
        self.current_offset_ms = self.current_time_map.offset_ms;
        self.persist_current_time_map();
        let count = self.current_time_map.anchors.len();
        if let Some(r) = solved_rate {
            self.show_toast(format!(
                "Neo câu #{} · Tự khóa nhịp {:.2}x ({} điểm neo)",
                clamped_idx + 1,
                r,
                count
            ));
        } else {
            self.show_toast(format!(
                "Đã neo câu #{} tại {:.1}s ({} điểm neo)",
                clamped_idx + 1,
                media_sec,
                count
            ));
        }
        self.ensure_pacer();
    }

    /// Global hotkey `Ctrl+Alt+T`:
    /// - First tap anchors Line #1 (instant DJ-intro / MV-intro sync!)
    /// - Subsequent taps snap the nearest/current lyric line to lock tempo drift or skip a DJ drop.
    pub fn tap_sync_hotkey(&mut self) {
        if self.showcase_active || self.is_live_wall_mode || self.lines.is_empty() {
            self.show_toast("Chưa có lời bài hát để neo nhịp");
            return;
        }
        if self.current_time_map.anchors.is_empty() {
            self.anchor_line_at_current_time(0);
            return;
        }
        let eff_t = self.effective_lyric_time();
        let next_pos = self.lines.partition_point(|l| l.start_time <= eff_t);
        let chosen = if next_pos == 0 {
            0
        } else if next_pos >= self.lines.len() {
            self.lines.len() - 1
        } else {
            let prev = next_pos - 1;
            let dist_prev = (eff_t - self.lines[prev].start_time).abs();
            let dist_next = (self.lines[next_pos].start_time - eff_t).abs();
            if dist_next <= dist_prev {
                next_pos
            } else {
                prev
            }
        };
        self.anchor_line_at_current_time(chosen);
    }

    pub fn clear_time_anchors(&mut self, reset_rate: bool) {
        self.current_time_map.anchors.clear();
        if reset_rate {
            self.current_time_map.lyric_rate = 1.0;
            self.current_time_map.offset_ms = 0;
            self.current_offset_ms = 0;
        }
        self.persist_current_time_map();
        self.show_toast(if reset_rate {
            "Đã đặt lại toàn bộ đồng bộ Remix (1.00x · 0.00s)"
        } else {
            "Đã xóa các điểm neo Remix"
        });
        self.ensure_pacer();
    }

    pub fn save_warped_override(&mut self) {
        if self.track_sig.is_empty()
            || self.showcase_active
            || self.is_live_wall_mode
            || self.lines.is_empty()
        {
            self.show_toast("Chưa có lời bài hát hợp lệ để lưu .lrc");
            return;
        }
        let warped_lrc = export_warped_lrc(&self.lines, &self.bubbles, &self.current_time_map);
        if warped_lrc.trim().is_empty() {
            return;
        }
        let dur = self.clock.duration;
        save_manual_override(&self.track_sig, dur, &warped_lrc);
        self.current_time_map = LyricTimeMap::default();
        self.current_offset_ms = 0;
        self.persist_current_time_map();
        let parsed = parse_lrc_full(&warped_lrc, if dur > 5.0 { dur } else { 180.0 });
        self.bubbles = parsed.bubbles;
        self.lines = parsed.lines;
        self.has_manual_override = true;
        self.is_reference_fallback = false;
        self.source_badge = "LRC Remix Đã Lưu".to_string();
        self.renderer.clear_word_cache();
        self.show_toast("Đã lưu bản lời Remix cố định (.lrc) cho bài này!");
        self.ensure_pacer();
    }

    pub fn toggle_showcase(&mut self) -> Vec<WindowAction> {
        let mut actions = Vec::new();
        if self.showcase_active {
            self.showcase_active = false;
            self.has_online_lyrics = false;
            self.pending_fallback_cc = None;
            self.suppress_cc_for_video.clear();
            self.resolved_iso_lang.clear();
            self.ai_reason.clear();
            self.set_active_caption_video("");
            self.set_preferred_cc_lang("", "");
            if let Some(smtc_snap) = self
                .latest_smtc_snapshot
                .clone()
                .filter(|s| s.is_playing && !s.is_stopped)
            {
                self.track_sig.clear();
                self.last_ext_video_id.clear();
                self.ext_driving = false;
                self.last_ext_update = None;
                self.apply_smtc_snapshot(smtc_snap);
            } else {
                self.clear_stopped_playback();
            }
            self.show_toast("Đã tắt chạy thử · Quay lại tự bắt nhạc");
        } else {
            self.showcase_active = true;
            self.has_online_lyrics = false;
            self.pending_fallback_cc = None;
            self.suppress_cc_for_video.clear();
            self.resolved_title.clear();
            self.resolved_artist.clear();
            self.resolved_source.clear();
            self.resolved_providers.clear();
            self.resolved_keywords.clear();
            self.resolved_iso_lang.clear();
            self.ai_reason.clear();
            self.matched_title.clear();
            self.matched_artist.clear();
            self.set_active_caption_video("");
            self.set_preferred_cc_lang("", "");
            if !self.visible {
                self.visible = true;
                actions.push(WindowAction::SetVisible(true));
            }
            self.playback_stopped = false;
            self.is_live_wall_mode = false;
            self.track_title = "Đêm Cực Quang".to_string();
            self.track_artist = "Chế độ chạy thử · Enhanced LRC".to_string();
            self.track_sig = "showcase".to_string();
            self.source_badge = "Chạy thử".to_string();
            self.current_offset_ms = 0;
            self.current_time_map = LyricTimeMap::default();
            self.current_version_kind = VersionKind::Original;
            self.is_reference_fallback = false;
            self.reference_orig_duration = None;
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
        actions
    }

    fn current_query_override_key(&self) -> String {
        if !self.last_ext_video_id.is_empty() && !self.last_ext_video_id.starts_with("tts:") {
            format!("vid:{}", self.last_ext_video_id)
        } else {
            self.track_sig.clone()
        }
    }

    pub fn trigger_async_lyrics_lookup(
        &mut self,
        ctx: TrackContext,
        bypass_cache: bool,
        force_ai: bool,
    ) {
        self.lookup_token += 1;
        let token = self.lookup_token;
        let fetcher = self.fetcher.clone();
        let pcfg = self.cfg.provider_config();
        let ai_cfg = self.cfg.ai_config();
        let tx = self.lyrics_tx.clone();
        self.status_hint = if force_ai {
            format!("🤖 AI đang nhận diện bài: {}...", ctx.title)
        } else {
            format!("Đang tìm lời: {}...", ctx.title)
        };

        self.rt.spawn(async move {
            let outcome = fetcher
                .match_track_with_context(ctx, bypass_cache, force_ai, pcfg, ai_cfg)
                .await;
            let _ = tx.send(LyricsReadyMsg {
                lookup_token: token,
                outcome,
            });
        });
    }

    fn apply_youtube_captions(
        &mut self,
        video_id: &str,
        cues: &[YoutubeCaptionCue],
        captions_lang: Option<&str>,
        source_site: Option<&str>,
        cancel_online_lookup: bool,
    ) -> bool {
        if cues.is_empty() {
            return false;
        }
        let parsed = parse_youtube_captions_full(cues);
        if parsed.bubbles.is_empty() {
            return false;
        }
        if cancel_online_lookup {
            self.lookup_token += 1;
        }
        self.is_live_wall_mode = false;
        self.ext_has_captions = true;
        if !video_id.starts_with("tts:") {
            self.set_active_caption_video(video_id);
        }
        self.bubbles = parsed.bubbles;
        self.lines = parsed.lines;
        self.renderer.clear_word_cache();
        self.source_badge = match captions_lang {
            Some("tts") => match source_site {
                Some(site) if !site.is_empty() => format!("TTS · {site}"),
                _ => "TTS Đọc Trang".to_string(),
            },
            Some(lang) if !lang.is_empty() => format!("YouTube CC ({lang})"),
            _ => "YouTube CC".to_string(),
        };
        self.status_hint.clear();
        true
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
        self.has_online_lyrics = false;
        self.pending_fallback_cc = None;
        self.suppress_cc_for_video.clear();
        self.resolved_title.clear();
        self.resolved_artist.clear();
        self.resolved_source = "Tệp .lrc cục bộ".to_string();
        self.resolved_providers.clear();
        self.resolved_keywords.clear();
        self.resolved_iso_lang.clear();
        self.ai_reason.clear();
        self.matched_title.clear();
        self.matched_artist.clear();
        self.set_preferred_cc_lang("", "");
        self.has_manual_override = true;
        self.is_reference_fallback = false;
        self.current_time_map = LyricTimeMap::default();
        self.current_offset_ms = 0;
        self.persist_current_time_map();
        if !self.last_ext_video_id.is_empty() && !self.last_ext_video_id.starts_with("tts:") {
            self.set_active_caption_video(&self.last_ext_video_id);
        }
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
            lyric_rate: self.current_time_map.lyric_rate,
            anchors_count: self.current_time_map.anchors.len(),
            has_manual_override: self.has_manual_override,
            current_smtc_app_id: self.current_smtc_app_id.clone(),
            menu_smtc_apps: self.menu_smtc_apps.clone(),
        }
    }

    pub fn build_remote_state(&self) -> AppRemoteState {
        let media_position = self.clock.current_time();
        let eff_t = self.effective_lyric_time();
        let active_line_idx = if self.lines.is_empty() {
            None
        } else {
            let next = self.lines.partition_point(|l| l.start_time <= eff_t);
            Some(next.saturating_sub(1))
        };
        let is_tts = self.last_ext_video_id.starts_with("tts:");
        let sync_preview_lines = if !self.is_live_wall_mode
            && !self.showcase_active
            && !is_tts
            && !self.lines.is_empty()
        {
            self.lines
                .iter()
                .enumerate()
                .take(140)
                .map(|(idx, l)| SyncPreviewLine {
                    idx,
                    start_sec: (l.start_time * 100.0).round() / 100.0,
                    text: l.text.chars().take(72).collect(),
                })
                .collect()
        } else {
            Vec::new()
        };

        AppRemoteState {
            ok: true,
            app_version: env!("CARGO_PKG_VERSION"),
            track_title: self.track_title.clone(),
            track_artist: self.track_artist.clone(),
            source_badge: self.source_badge.clone(),
            status_hint: self.status_hint.clone(),
            bubbles_count: self.bubbles.len(),
            lines_count: self.lines.len(),
            is_playing: self.clock.is_playing,
            playback_stopped: self.playback_stopped,
            showcase_active: self.showcase_active,
            has_manual_override: self.has_manual_override,
            current_offset_ms: self.current_offset_ms,
            lyric_rate: self.current_time_map.lyric_rate,
            version_kind: self.current_version_kind,
            is_reference_fallback: self.is_reference_fallback,
            anchors_count: self.current_time_map.anchors.len(),
            media_position: (media_position * 100.0).round() / 100.0,
            active_line_idx,
            sync_preview_lines,
            visible: self.visible,
            locked: self.cfg.locked,
            always_on_top: self.cfg.always_on_top,
            corner: self.cfg.corner.clone(),
            display_mode: self.cfg.display_mode,
            theme: self.cfg.theme,
            custom_accent_color: self.cfg.custom_accent_color.clone(),
            effective_accent_hex: self.cfg.effective_accent_hex(),
            bubble_scale: self.cfg.bubble_scale,
            float_speed: self.cfg.float_speed,
            backdrop_opacity: self.cfg.backdrop_opacity,
            fx_enabled: self.cfg.fx_enabled,
            show_translation: self.cfg.show_translation,
            show_track_header: self.cfg.show_track_header,
            auto_hide_when_paused: self.cfg.auto_hide_when_paused,
            fade_on_hover_locked: self.cfg.fade_on_hover_locked,
            auto_hide_fullscreen: self.cfg.auto_hide_fullscreen,
            exclude_from_capture: self.cfg.exclude_from_capture,
            low_ram_mode: self.cfg.low_ram_mode,
            autostart: is_autostart_enabled(),
            enable_amll: self.cfg.enable_amll,
            enable_lrclib: self.cfg.enable_lrclib,
            enable_qqmusic: self.cfg.enable_qqmusic,
            enable_netease: self.cfg.enable_netease,
            enable_kugou: self.cfg.enable_kugou,
            resolved_title: self.resolved_title.clone(),
            resolved_artist: self.resolved_artist.clone(),
            resolved_source: self.resolved_source.clone(),
            resolved_providers: self.resolved_providers.clone(),
            resolved_keywords: self.resolved_keywords.clone(),
            ai_reason: self.ai_reason.clone(),
            matched_title: self.matched_title.clone(),
            matched_artist: self.matched_artist.clone(),
            has_query_override: self
                .cfg
                .get_track_query_override(&self.current_query_override_key())
                .is_some(),
            ai_provider: self.cfg.ai_provider,
            ai_model: self.cfg.ai_model.clone(),
            ai_base_url: self.cfg.ai_base_url.clone(),
            ai_has_api_key: !self.cfg.ai_api_key.trim().is_empty(),
        }
    }

    pub fn apply_remote_control(&mut self, patch: RemoteControlPatch) -> Vec<WindowAction> {
        let mut actions = Vec::new();
        let mut config_dirty = false;
        let silent = patch.silent.unwrap_or(false);

        if let Some(ref action) = patch.action {
            match action.as_str() {
                "toggle_play" => actions.extend(self.handle_menu_command(CMD_TOGGLE_PLAY)),
                "toggle_showcase" => actions.extend(self.toggle_showcase()),
                "refetch_lyrics" => actions.extend(self.handle_menu_command(CMD_REFETCH_LYRICS)),
                "clear_override" => actions.extend(self.handle_menu_command(CMD_CLEAR_OVERRIDE)),
                "clear_cache" => actions.extend(self.handle_menu_command(CMD_CLEAR_CACHE)),
                "open_data_dir" => actions.extend(self.handle_menu_command(CMD_OPEN_DATA_DIR)),
                "tap_sync_first" => self.anchor_line_at_current_time(0),
                "tap_sync_hotkey" => self.tap_sync_hotkey(),
                "clear_anchors" => self.clear_time_anchors(false),
                "reset_time_map" => self.clear_time_anchors(true),
                "save_warped_override" => self.save_warped_override(),
                "trigger_ai_identify" => {
                    if !self.cfg.ai_config().is_ready() {
                        self.show_toast("Chưa bật AI hoặc thiếu API key (Cài đặt AI trong Popup)");
                    } else if !self.track_title.is_empty()
                        && !self.showcase_active
                        && !self.last_ext_video_id.starts_with("tts:")
                    {
                        let mut ctx = self.current_track_ctx.clone();
                        if ctx.title.is_empty() {
                            ctx.title = self.track_title.clone();
                            ctx.artist = self.track_artist.clone();
                            ctx.duration = self.clock.duration;
                        }
                        ctx.current_position = self.clock.current_time();
                        ctx.manual_override = None;
                        self.ext_has_captions = false;
                        self.has_online_lyrics = false;
                        self.is_live_wall_mode = false;
                        self.pending_fallback_cc = None;
                        if !self.last_ext_video_id.is_empty() {
                            self.suppress_cc_for_video = self.last_ext_video_id.clone();
                            self.set_active_caption_video(&self.last_ext_video_id);
                        }
                        self.trigger_async_lyrics_lookup(ctx, true, true);
                        self.show_toast("🤖 AI đang phân tích tên bài & chọn nguồn lời...");
                    }
                }
                "clear_query_override" => {
                    let key = self.current_query_override_key();
                    self.cfg.clear_track_query_override(&key);
                    config_dirty = true;
                    if !self.track_title.is_empty() && !self.showcase_active {
                        self.current_track_ctx.manual_override = None;
                        let ctx = self.current_track_ctx.clone();
                        self.trigger_async_lyrics_lookup(ctx, true, false);
                        self.show_toast("Đã xóa tên bài sửa tay · Tự nhận diện lại");
                    }
                }
                _ => {}
            }
        }

        if let Some(ref ov_title) = patch.override_query_title {
            let trimmed_t = ov_title.trim().to_string();
            let trimmed_a = patch
                .override_query_artist
                .as_deref()
                .unwrap_or("")
                .trim()
                .to_string();
            if !trimmed_t.is_empty()
                && !self.showcase_active
                && !self.last_ext_video_id.starts_with("tts:")
            {
                let key = self.current_query_override_key();
                self.cfg
                    .set_track_query_override(&key, trimmed_t.clone(), trimmed_a.clone());
                config_dirty = true;
                self.ext_has_captions = false;
                self.has_online_lyrics = false;
                self.is_live_wall_mode = false;
                self.pending_fallback_cc = None;
                if !self.last_ext_video_id.is_empty() {
                    self.suppress_cc_for_video = self.last_ext_video_id.clone();
                    self.set_active_caption_video(&self.last_ext_video_id);
                }
                let mut ctx = self.current_track_ctx.clone();
                if ctx.title.is_empty() {
                    ctx.title = self.track_title.clone();
                    ctx.artist = self.track_artist.clone();
                    ctx.duration = self.clock.duration;
                }
                ctx.manual_override = Some((trimmed_t.clone(), trimmed_a));
                self.current_track_ctx = ctx.clone();
                self.trigger_async_lyrics_lookup(ctx, true, false);
                self.show_toast(format!("Đang tìm lời theo tên đã sửa: {trimmed_t}"));
            }
        }

        let ai_changed = apply_ai_config_patch(&mut self.cfg, &patch);
        if ai_changed {
            config_dirty = true;
            if let Ok(mut guard) = self.shared_ai_config.write() {
                *guard = self.cfg.ai_config();
            }
            if !silent {
                self.show_toast("Đã lưu cài đặt AI nhận diện bài hát");
            }
        }

        if let Some(delta) = patch.adjust_offset_ms {
            self.adjust_offset(delta, false);
        } else if let Some(val) = patch.offset_ms {
            let next = val.clamp(MIN_OFFSET_MS, MAX_OFFSET_MS);
            self.current_offset_ms = next;
            self.current_time_map.set_offset_ms(next);
            if !self.track_sig.is_empty() && !self.showcase_active && self.track_sig != "showcase" {
                self.cfg
                    .set_track_time_map(&self.track_sig, self.clock.duration, &self.current_time_map);
                config_dirty = true;
            }
            if !silent {
                self.show_toast(format!(
                    "Bù trễ lời: {}{:.2}s",
                    if next >= 0 { "+" } else { "" },
                    next as f64 / 1000.0
                ));
            }
        }

        if let Some(delta_r) = patch.adjust_lyric_rate {
            if delta_r.is_finite() {
                self.set_lyric_rate(self.current_time_map.lyric_rate + delta_r, silent);
            }
        } else if let Some(rate) = patch.lyric_rate {
            if rate.is_finite() {
                self.set_lyric_rate(rate, silent);
            }
        }

        if let Some(line_idx) = patch.anchor_line_idx {
            self.anchor_line_at_current_time(line_idx);
        }

        if let Some(locked) = patch.locked {
            if locked != self.cfg.locked {
                actions.extend(self.apply_lock_style(locked, !silent));
            }
        }

        if let Some(vis) = patch.visible {
            if vis != self.visible {
                self.visible = vis;
                if self.visible {
                    self.ensure_pacer();
                } else {
                    self.stop_pacer();
                    self.renderer.trim_gpu_memory();
                    self.was_idle_trimmed = true;
                }
                actions.push(WindowAction::SetVisible(self.visible));
            }
        }

        if let Some(top) = patch.always_on_top {
            if top != self.cfg.always_on_top {
                self.cfg.always_on_top = top;
                config_dirty = true;
                actions.push(WindowAction::SetTopmost(top));
            }
        }

        if let Some(ref corner) = patch.corner {
            if matches!(
                corner.as_str(),
                "top-left" | "top-right" | "bottom-left" | "bottom-right"
            ) {
                actions.extend(self.snap_to_corner(corner));
            }
        }

        if let Some(mode) = patch.display_mode {
            if mode != self.cfg.display_mode {
                self.cfg.display_mode = mode;
                config_dirty = true;
                self.renderer.clear_word_cache();
                if !silent {
                    self.show_toast(match mode {
                        DisplayMode::KineticBurst => "Kiểu lời: Bắn chữ nghệ thuật",
                        DisplayMode::SoftScroll => "Kiểu lời: Cuộn câu êm (3 dòng)",
                        DisplayMode::KaraokeLine => "Kiểu lời: Karaoke 2 dòng gọn",
                    });
                }
            }
        }

        if let Some(theme) = patch.theme {
            self.cfg.theme = theme;
            if patch.custom_accent_color.is_none() {
                self.cfg.custom_accent_color = None;
            }
            config_dirty = true;
            if !silent {
                self.show_toast(match theme {
                    ThemeId::AuroraClassic => "Màu: Bắc Cực Quang",
                    ThemeId::DeepTeal => "Màu: Lam Ngọc Sâu",
                    ThemeId::TwilightPrism => "Màu: Hoàng Hôn Cực Quang",
                });
            }
        }

        if let Some(ref raw_hex) = patch.custom_accent_color {
            if raw_hex.trim().is_empty() {
                self.cfg.custom_accent_color = None;
                config_dirty = true;
            } else if let Some(norm) = normalize_hex_color(raw_hex) {
                self.cfg.custom_accent_color = Some(norm.clone());
                config_dirty = true;
                if !silent {
                    self.show_toast(format!("Màu tùy chỉnh: {norm}"));
                }
            }
        }

        if let Some(scale) = patch.bubble_scale {
            if scale.is_finite() {
                let clamped = scale.clamp(0.70, 1.50);
                if (clamped - self.cfg.bubble_scale).abs() > 0.005 {
                    self.cfg.bubble_scale = clamped;
                    config_dirty = true;
                    self.renderer.clear_word_cache();
                    if !silent {
                        self.show_toast(format!("Cỡ chữ: {}%", (clamped * 100.0).round() as i32));
                    }
                }
            }
        }

        if let Some(speed) = patch.float_speed {
            if speed.is_finite() {
                let clamped = speed.clamp(0.55, 1.80);
                if (clamped - self.cfg.float_speed).abs() > 0.005 {
                    self.cfg.float_speed = clamped;
                    config_dirty = true;
                    if !silent {
                        self.show_toast(format!("Tốc độ bay: {:.2}x", clamped));
                    }
                }
            }
        }

        if let Some(bg) = patch.backdrop_opacity {
            if bg.is_finite() {
                let clamped = bg.clamp(0.0, 0.75);
                if (clamped - self.cfg.backdrop_opacity).abs() > 0.005 {
                    self.cfg.backdrop_opacity = clamped;
                    config_dirty = true;
                }
            }
        }

        if let Some(v) = patch.fx_enabled {
            if v != self.cfg.fx_enabled {
                self.cfg.fx_enabled = v;
                config_dirty = true;
            }
        }
        if let Some(v) = patch.show_translation {
            if v != self.cfg.show_translation {
                self.cfg.show_translation = v;
                config_dirty = true;
            }
        }
        if let Some(v) = patch.show_track_header {
            if v != self.cfg.show_track_header {
                self.cfg.show_track_header = v;
                config_dirty = true;
            }
        }
        if let Some(v) = patch.auto_hide_when_paused {
            if v != self.cfg.auto_hide_when_paused {
                self.cfg.auto_hide_when_paused = v;
                config_dirty = true;
            }
        }
        if let Some(v) = patch.fade_on_hover_locked {
            if v != self.cfg.fade_on_hover_locked {
                self.cfg.fade_on_hover_locked = v;
                config_dirty = true;
            }
        }
        if let Some(v) = patch.auto_hide_fullscreen {
            if v != self.cfg.auto_hide_fullscreen {
                self.cfg.auto_hide_fullscreen = v;
                config_dirty = true;
            }
        }
        if let Some(v) = patch.exclude_from_capture {
            if v != self.cfg.exclude_from_capture {
                self.cfg.exclude_from_capture = v;
                config_dirty = true;
                actions.push(WindowAction::SetDisplayAffinity(v));
            }
        }
        if let Some(v) = patch.low_ram_mode {
            if v != self.cfg.low_ram_mode {
                self.cfg.low_ram_mode = v;
                config_dirty = true;
                self.pacer.set_cap_60fps(v);
                self.renderer.set_low_ram_mode(v);
            }
        }
        if let Some(v) = patch.autostart {
            if v != is_autostart_enabled() {
                if let Err(e) = set_autostart_enabled(v) {
                    logger::log_warn(&format!("Remote autostart toggle failed: {e}"));
                }
            }
        }
        if let Some(v) = patch.enable_amll {
            if v != self.cfg.enable_amll {
                self.cfg.enable_amll = v;
                config_dirty = true;
                if v {
                    let _guard = self.rt.enter();
                    self.fetcher.warmup_background(self.cfg.provider_config());
                }
            }
        }
        if let Some(v) = patch.enable_lrclib {
            if v != self.cfg.enable_lrclib {
                self.cfg.enable_lrclib = v;
                config_dirty = true;
            }
        }
        if let Some(v) = patch.enable_qqmusic {
            if v != self.cfg.enable_qqmusic {
                self.cfg.enable_qqmusic = v;
                config_dirty = true;
            }
        }
        if let Some(v) = patch.enable_netease {
            if v != self.cfg.enable_netease {
                self.cfg.enable_netease = v;
                config_dirty = true;
            }
        }
        if let Some(v) = patch.enable_kugou {
            if v != self.cfg.enable_kugou {
                self.cfg.enable_kugou = v;
                config_dirty = true;
            }
        }

        if config_dirty {
            save_config(&self.cfg);
        }
        self.ensure_pacer();
        actions
    }

    fn process_incoming_events(&mut self) -> Vec<WindowAction> {
        let mut actions = Vec::new();

        // 0. Drain startup/background warning notices (e.g. port bind conflict)
        while let Ok(notice) = self.notice_rx.try_recv() {
            self.show_toast(notice);
        }

        // 0.5. Drain remote GET /state and POST /control requests from the companion extension
        while let Ok(req) = self.control_rx.try_recv() {
            if let Some(patch) = req.patch {
                actions.extend(self.apply_remote_control(patch));
            }
            let _ = req.reply.send(self.build_remote_state());
        }

        // 1. Drain completed async lyric lookups
        while let Ok(msg) = self.lyrics_rx.try_recv() {
            if msg.lookup_token != self.lookup_token || self.showcase_active {
                continue;
            }
            let outcome = msg.outcome;
            self.resolved_title = outcome.resolved_title;
            self.resolved_artist = outcome.resolved_artist;
            self.resolved_source = outcome.resolved_source;
            self.resolved_providers = outcome.resolved_providers;
            self.resolved_keywords = outcome.resolved_keywords;
            self.resolved_iso_lang = outcome.resolved_iso_lang;
            self.ai_reason = outcome.ai_reason;

            if !self.resolved_iso_lang.is_empty() && !self.last_ext_video_id.is_empty() {
                self.set_preferred_cc_lang(&self.last_ext_video_id, &self.resolved_iso_lang);
            }

            if let Some(m) = outcome.matched {
                let fmt = if m.is_plain {
                    LyricFormat::Plain
                } else {
                    m.format
                };
                let synced =
                    parse_any_lyrics(&m.raw_lrc, fmt, m.secondary_lrc.as_deref(), m.duration);
                // Always replace YT CC / Live CC / empty display with real online/AI lyrics!
                // If already displaying online lyrics, replace if new lyrics are synced or longer/more complete!
                let should_adopt = !self.has_online_lyrics
                    || self.ext_has_captions
                    || self.is_live_wall_mode
                    || self.bubbles.is_empty()
                    || !m.is_plain
                    || synced.lines.len() >= self.lines.len();

                if should_adopt && !synced.bubbles.is_empty() {
                    self.pending_fallback_cc = None;
                    self.ext_has_captions = false;
                    self.is_live_wall_mode = false;
                    self.has_online_lyrics = true;
                    // CRITICAL: mark this video as handled so bridge_http returns `needCaptions: false`
                    // and content.js NEVER re-posts cached YT CC to overwrite these lyrics!
                    if !self.last_ext_video_id.is_empty() && !self.last_ext_video_id.starts_with("tts:") {
                        self.set_active_caption_video(&self.last_ext_video_id);
                    }
                    self.has_manual_override = m.provider == "override";
                    self.is_reference_fallback = m.is_reference_fallback;
                    self.reference_orig_duration = m.matched_duration;
                    self.matched_title = m.matched_title.clone();
                    self.matched_artist = m.matched_artist.clone();
                    self.bubbles = synced.bubbles;
                    self.lines = synced.lines;
                    self.renderer.clear_word_cache();
                    let mut badge = match m.provider.as_str() {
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
                    if m.is_reference_fallback && !self.has_manual_override {
                        badge.push_str(" · Lời gốc");
                        if self.current_version_kind == VersionKind::LinearTempoShift
                            && self.current_time_map.is_identity()
                        {
                            if let Some(auto_rate) = m
                                .matched_duration
                                .and_then(|od| LyricTimeMap::estimate_linear_tempo_rate(od, self.clock.duration))
                            {
                                self.current_time_map.set_lyric_rate(auto_rate);
                                self.persist_current_time_map();
                                self.show_toast(format!(
                                    "Tự chỉnh nhịp Speed Up/Slowed: {:.2}x (Ctrl+Alt+T để neo)",
                                    auto_rate
                                ));
                            }
                        } else if self.current_time_map.anchors.is_empty()
                            && (self.current_time_map.lyric_rate - 1.0).abs() < 0.01
                        {
                            self.show_toast(
                                "Đang dùng lời gốc cho Remix · Bấm Ctrl+Alt+T hoặc Popup để neo nhịp",
                            );
                        }
                    }
                    self.source_badge = badge;
                    self.status_hint.clear();
                }
            } else if let Some((fallback_cues, fallback_lang)) = self.pending_fallback_cc.take() {
                // Only fall back to YT CC if its language matches the song's expected language (never show English CC on a French song!)
                if cc_lang_matches_expected(fallback_lang.as_deref(), &self.resolved_iso_lang) {
                    let vid = self.last_ext_video_id.clone();
                    self.apply_youtube_captions(
                        &vid,
                        &fallback_cues,
                        fallback_lang.as_deref(),
                        None,
                        false,
                    );
                } else {
                    self.matched_title.clear();
                    self.matched_artist.clear();
                    self.status_hint = format!(
                        "Chưa tìm thấy lời gốc ({}) · Đã bỏ qua YT CC ({}) sai ngôn ngữ",
                        self.resolved_iso_lang.to_uppercase(),
                        fallback_lang.as_deref().unwrap_or("?").to_uppercase()
                    );
                }
            } else if !self.ext_has_captions {
                self.matched_title.clear();
                self.matched_artist.clear();
                self.status_hint = if outcome.is_non_music {
                    "Video nói chuyện / không phải nhạc · Bật CC YouTube để hiện phụ đề".to_string()
                } else {
                    "Chưa tìm thấy lời · Bật CC YouTube, sửa tên bài trên Popup, hoặc kéo thả .lrc"
                        .to_string()
                };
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
                // If user explicitly starts a fresh TTS chapter while Showcase was left on, exit Showcase cleanly
                let is_fresh_tts = pkt.video_id.starts_with("tts:")
                    && pkt.captions.as_ref().is_some_and(|c| !c.is_empty());
                if is_fresh_tts {
                    self.showcase_active = false;
                } else {
                    continue;
                }
            }

            if pkt.is_stopped {
                // Ignore late tab-close/TTS-stop signals when SMTC (not the extension) is driving playback
                if !self.ext_driving {
                    continue;
                }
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
            let meta_upgrade = if !video_changed && !self.has_manual_override {
                classify_ext_meta_upgrade(
                    &self.track_title,
                    &self.current_track_ctx,
                    &pkt,
                    self.has_online_lyrics,
                    &self.resolved_source,
                )
            } else {
                ExtMetaUpgrade::None
            };

            if video_changed {
                self.last_ext_video_id = pkt.video_id.clone();
                self.set_active_caption_video("");
                self.set_preferred_cc_lang("", "");
                self.ext_has_captions = false;
                self.has_online_lyrics = false;
                self.suppress_cc_for_video.clear();
                self.pending_fallback_cc = None;
                self.last_live_caption.clear();
                self.is_live_wall_mode = false;
                self.track_title = pkt.title.clone();
                self.track_artist = pkt.artist.clone();
                self.track_sig = track_signature(&pkt.title, &pkt.artist);
                self.resolved_title.clear();
                self.resolved_artist.clear();
                self.resolved_source.clear();
                self.resolved_providers.clear();
                self.resolved_keywords.clear();
                self.resolved_iso_lang.clear();
                self.ai_reason.clear();
                self.matched_title.clear();
                self.matched_artist.clear();
                self.current_version_kind = if pkt.video_id.starts_with("tts:") {
                    VersionKind::Original
                } else {
                    classify_version_kind(&detect_version_tags(&format!(
                        "{} {}",
                        pkt.title, pkt.artist
                    )))
                };
                self.is_reference_fallback = false;
                self.reference_orig_duration = None;
                self.has_manual_override = has_manual_override(&self.track_sig, pkt.duration);
                if self.has_manual_override && !pkt.video_id.starts_with("tts:") {
                    self.set_active_caption_video(&pkt.video_id);
                }
                self.current_time_map = self.cfg.get_track_time_map(&self.track_sig, pkt.duration);
                self.current_offset_ms = self.current_time_map.offset_ms;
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

                let ov_key = self.current_query_override_key();
                let ctx = TrackContext {
                    video_id: pkt.video_id.clone(),
                    title: pkt.title.clone(),
                    artist: pkt.artist.clone(),
                    album: String::new(),
                    duration: pkt.duration,
                    current_position: pkt.position,
                    description: pkt.description.clone(),
                    keywords: pkt.keywords.clone(),
                    music_attribution: pkt.music_attribution.clone(),
                    music_attributions: pkt.music_attributions.clone(),
                    chapters: pkt
                        .chapters
                        .iter()
                        .map(|c| (c.start_sec, c.raw_text.clone()))
                        .collect(),
                    local_tracklist: pkt
                        .local_tracklist
                        .iter()
                        .map(|t| (t.start_sec, t.label.clone()))
                        .collect(),
                    video_category: pkt.video_category.clone(),
                    manual_override: self.cfg.get_track_query_override(&ov_key),
                    preferred_language: pkt
                        .preferred_language
                        .as_deref()
                        .map(ScriptLang::from_iso_code)
                        .filter(|&l| l != ScriptLang::MixedOrUnknown),
                    preferred_iso_lang: pkt.preferred_language.clone(),
                    preferred_providers: pkt
                        .preferred_providers
                        .iter()
                        .filter_map(|p| ProviderId::from_str_loose(p))
                        .collect(),
                    search_keywords: pkt.search_keywords.clone(),
                };
                self.current_track_ctx = ctx.clone();

                let will_use_cc_immediately = !self.has_manual_override
                    && pkt.captions.as_ref().is_some_and(|c| !c.is_empty())
                    && decide_cc_policy(
                        pkt.video_id.starts_with("tts:"),
                        pkt.cc_user_enabled,
                        pkt.cc_is_asr,
                        looks_like_music_video(&pkt, &ctx),
                    ) == CcPolicyDecision::ApplyImmediately;

                if !pkt.video_id.starts_with("tts:")
                    && (self.has_manual_override || !will_use_cc_immediately)
                    && !pkt.title.is_empty()
                {
                    self.trigger_async_lyrics_lookup(ctx, false, false);
                }
            } else {
                if pkt.duration > 5.0 {
                    self.clock.duration = pkt.duration;
                }
                self.clock.set_playback_rate(pkt.playback_rate);
                self.clock.set_playing(pkt.is_playing);
                self.clock
                    .sync_position(pkt.position, None, exited_ad || pkt.force_snap);

                // Merge delayed rich metadata (SPA title refresh / Content ID / description / keywords)
                if !pkt.title.trim().is_empty() && pkt.title != self.track_title {
                    self.track_title = pkt.title.clone();
                    self.track_artist = pkt.artist.clone();
                    self.track_sig = track_signature(&pkt.title, &pkt.artist);
                    self.current_track_ctx.title = pkt.title.clone();
                    self.current_track_ctx.artist = pkt.artist.clone();
                    self.current_version_kind = classify_version_kind(&detect_version_tags(
                        &format!("{} {}", pkt.title, pkt.artist),
                    ));
                }
                if pkt.description.as_ref().is_some_and(|d| !d.trim().is_empty()) {
                    self.current_track_ctx.description = pkt.description.clone();
                }
                if !pkt.keywords.is_empty() {
                    self.current_track_ctx.keywords = pkt.keywords.clone();
                }
                if pkt.music_attribution.is_some() {
                    self.current_track_ctx.music_attribution = pkt.music_attribution.clone();
                }
                if !pkt.music_attributions.is_empty() {
                    self.current_track_ctx.music_attributions = pkt.music_attributions.clone();
                }
                if !pkt.chapters.is_empty() {
                    self.current_track_ctx.chapters = pkt
                        .chapters
                        .iter()
                        .map(|c| (c.start_sec, c.raw_text.clone()))
                        .collect();
                }
                if !pkt.local_tracklist.is_empty() {
                    self.current_track_ctx.local_tracklist = pkt
                        .local_tracklist
                        .iter()
                        .map(|t| (t.start_sec, t.label.clone()))
                        .collect();
                }
                if pkt.video_category.is_some() {
                    self.current_track_ctx.video_category = pkt.video_category.clone();
                }
                if pkt.duration > 5.0 {
                    self.current_track_ctx.duration = pkt.duration;
                }
                self.current_track_ctx.current_position = pkt.position;
                if meta_upgrade != ExtMetaUpgrade::None && !self.current_track_ctx.title.is_empty()
                {
                    if meta_upgrade == ExtMetaUpgrade::IdentityChanged {
                        self.has_online_lyrics = false;
                        self.ext_has_captions = false;
                        self.pending_fallback_cc = None;
                        self.resolved_title.clear();
                        self.resolved_artist.clear();
                        self.resolved_source.clear();
                        self.resolved_providers.clear();
                        self.resolved_keywords.clear();
                        self.resolved_iso_lang.clear();
                        self.ai_reason.clear();
                        self.set_preferred_cc_lang("", "");
                        self.has_manual_override =
                            has_manual_override(&self.track_sig, self.clock.duration);
                    }
                    let ctx = self.current_track_ctx.clone();
                    // Bypass cache so an earlier pre-meta NegativeHit never blocks description/ContentID/AI lookup!
                    self.trigger_async_lyrics_lookup(ctx, true, false);
                }
            }

            if !self.has_manual_override {
                if let Some(ref cues) = pkt.captions {
                    if !cues.is_empty() {
                        let is_tts = pkt.video_id.starts_with("tts:");
                        let is_music = looks_like_music_video(&pkt, &self.current_track_ctx);
                        let cc_suppressed = !is_tts
                            && (self.has_online_lyrics
                                || self.suppress_cc_for_video == pkt.video_id);
                        if !cc_suppressed {
                            let lang_ok = is_tts
                                || cc_lang_matches_expected(
                                    pkt.captions_lang.as_deref(),
                                    &self.resolved_iso_lang,
                                );
                            match decide_cc_policy(
                                is_tts,
                                pkt.cc_user_enabled,
                                pkt.cc_is_asr,
                                is_music,
                            ) {
                                CcPolicyDecision::ApplyImmediately if lang_ok => {
                                    self.pending_fallback_cc = None;
                                    self.apply_youtube_captions(
                                        &pkt.video_id,
                                        cues,
                                        pkt.captions_lang.as_deref(),
                                        pkt.source_site.as_deref(),
                                        true,
                                    );
                                }
                                CcPolicyDecision::BufferAsFallback if lang_ok => {
                                    // Keep manual CC buffered ONLY as fallback so it NEVER overrides real synced lyrics!
                                    if self.bubbles.is_empty()
                                        && self.status_hint.contains("Chưa tìm thấy")
                                    {
                                        self.apply_youtube_captions(
                                            &pkt.video_id,
                                            cues,
                                            pkt.captions_lang.as_deref(),
                                            pkt.source_site.as_deref(),
                                            false,
                                        );
                                    } else {
                                        self.pending_fallback_cc =
                                            Some((cues.clone(), pkt.captions_lang.clone()));
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                }
            }

            // Live DOM CC fallback ONLY when we have NO online lyrics, NO manual override,
            // NOT suppressed by user refetch/AI, and NOT a music video!
            let allow_live_dom_cc = !self.has_online_lyrics
                && !self.ext_has_captions
                && !self.has_manual_override
                && self.suppress_cc_for_video != pkt.video_id
                && (!looks_like_music_video(&pkt, &self.current_track_ctx)
                    || self.status_hint.contains("Chưa tìm thấy"));
            if allow_live_dom_cc {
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
        let mut smtc_packets = Vec::new();
        while let Ok(s) = self.smtc_rx.try_recv() {
            smtc_packets.push(s);
        }
        for snap in smtc_packets {
            self.latest_smtc_snapshot = Some(snap.clone());
            if self.showcase_active {
                continue;
            }
            let ext_is_fresh = self
                .last_ext_update
                .is_some_and(|t| t.elapsed() < Duration::from_millis(EXT_WATCHDOG_MS));
            let snap_sig = track_signature(&snap.title, &snap.artist);
            let allow_smtc = should_smtc_preempt_extension(
                ext_is_fresh,
                self.clock.is_playing,
                self.last_ext_video_id.starts_with("tts:"),
                &self.track_sig,
                snap.is_playing,
                snap.is_stopped,
                &snap_sig,
            );
            if !allow_smtc {
                continue;
            }
            self.ext_driving = false;
            self.last_ext_update = None;
            self.active_ext_tab_id = None;
            self.active_ext_playing_at = None;
            self.apply_smtc_snapshot(snap);
        }

        actions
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

    pub fn tick_and_render(&mut self) -> Vec<WindowAction> {
        self.pacer.mark_frame_started();
        let actions = self.process_incoming_events();

        if !self.visible {
            return actions;
        }

        let now = Instant::now();
        let dt = (now - self.last_frame_instant)
            .as_secs_f32()
            .clamp(0.001, 0.05);
        self.last_frame_instant = now;
        let now_sec = self.start_instant.elapsed().as_secs_f64();

        // Smart Extension Watchdog:
        // If Chrome throttles a background YouTube tab or TTS stays paused past 5.2s while SMTC
        // STILL shows Playing, hand off smoothly to SMTC instead of leaving lyrics blank/stuck!
        if !self.showcase_active && self.ext_driving {
            let stale = self
                .last_ext_update
                .is_none_or(|t| t.elapsed() > Duration::from_millis(EXT_WATCHDOG_MS));
            if stale {
                let was_playing = self.clock.is_playing;
                let was_tts = self.last_ext_video_id.starts_with("tts:");
                let was_yt_tracklist = self.last_ext_video_id.starts_with("yttrk:");
                self.ext_driving = false;
                self.last_ext_update = None;
                self.active_ext_tab_id = None;
                self.active_ext_playing_at = None;
                if let Some(smtc_snap) = self
                    .latest_smtc_snapshot
                    .clone()
                    .filter(|s| s.is_playing && !s.is_stopped)
                {
                    let smtc_sig = track_signature(&smtc_snap.title, &smtc_snap.artist);
                    let from_browser = is_browser_smtc_app(&smtc_snap.source_app_id);
                    let same_browser_tracklist =
                        was_yt_tracklist && !self.bubbles.is_empty() && from_browser;
                    let same_browser_online_lyrics = !was_tts
                        && self.has_online_lyrics
                        && !self.bubbles.is_empty()
                        && from_browser
                        && (smtc_sig == self.track_sig
                            || token_similarity(&smtc_snap.title, &self.track_title) >= 0.60
                            || (!self.resolved_title.is_empty()
                                && token_similarity(&smtc_snap.title, &self.resolved_title)
                                    >= 0.60));
                    if same_browser_tracklist {
                        // Throttled background YouTube mix tab: preserve active tracklist song & keep flowing!
                        self.clock.set_playing(true);
                        self.clock.set_playback_rate(smtc_snap.playback_rate);
                    } else if same_browser_online_lyrics
                        || (!was_tts && smtc_sig == self.track_sig && !self.bubbles.is_empty())
                    {
                        // Same song still playing in throttled browser tab -> keep AI/ContentID lyrics & sync from SMTC!
                        self.clock.set_playing(true);
                        self.clock.set_playback_rate(smtc_snap.playback_rate);
                        self.clock.sync_position(
                            smtc_snap.position,
                            Some(smtc_snap.last_updated_unix_ms),
                            false,
                        );
                    } else {
                        self.apply_smtc_snapshot(smtc_snap);
                    }
                } else if was_playing {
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

        let effective_time = self.effective_lyric_time();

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

        actions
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
            CMD_TOGGLE_SHOWCASE => actions.extend(self.toggle_showcase()),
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
                self.cfg.custom_accent_color = None;
                save_config(&self.cfg);
                self.show_toast("Màu: Bắc Cực Quang");
            }
            CMD_THEME_TEAL => {
                self.cfg.theme = ThemeId::DeepTeal;
                self.cfg.custom_accent_color = None;
                save_config(&self.cfg);
                self.show_toast("Màu: Lam Ngọc Sâu");
            }
            CMD_THEME_TWILIGHT => {
                self.cfg.theme = ThemeId::TwilightPrism;
                self.cfg.custom_accent_color = None;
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
            CMD_OFFSET_M5000 => self.adjust_offset(-5000, false),
            CMD_OFFSET_M1000 => self.adjust_offset(-1000, false),
            CMD_OFFSET_M250 => self.adjust_offset(-250, false),
            CMD_OFFSET_M100 => self.adjust_offset(-100, false),
            CMD_OFFSET_ZERO => self.adjust_offset(0, true),
            CMD_OFFSET_P100 => self.adjust_offset(100, false),
            CMD_OFFSET_P250 => self.adjust_offset(250, false),
            CMD_OFFSET_P1000 => self.adjust_offset(1000, false),
            CMD_OFFSET_P5000 => self.adjust_offset(5000, false),
            CMD_REMIX_RATE_085 => self.set_lyric_rate(0.85, false),
            CMD_REMIX_RATE_100 => self.set_lyric_rate(1.00, false),
            CMD_REMIX_RATE_120 => self.set_lyric_rate(1.20, false),
            CMD_REMIX_RATE_125 => self.set_lyric_rate(1.25, false),
            CMD_REMIX_TAP_SYNC => self.tap_sync_hotkey(),
            CMD_REMIX_CLEAR_ANCHORS => self.clear_time_anchors(true),
            CMD_REMIX_SAVE_LRC => self.save_warped_override(),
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
                if !self.track_title.is_empty()
                    && !self.showcase_active
                    && !self.last_ext_video_id.starts_with("tts:")
                {
                    let dur = self.clock.duration;
                    let mut ctx = self.current_track_ctx.clone();
                    if ctx.title.is_empty() {
                        ctx.title = self.track_title.clone();
                        ctx.artist = self.track_artist.clone();
                        ctx.duration = dur;
                    }
                    let ov_key = self.current_query_override_key();
                    ctx.manual_override = self.cfg.get_track_query_override(&ov_key);
                    clear_cached_entry_for_ctx(&ctx, dur, self.cfg.provider_config());
                    self.ext_has_captions = false;
                    self.has_online_lyrics = false;
                    self.is_live_wall_mode = false;
                    self.pending_fallback_cc = None;
                    if !self.last_ext_video_id.is_empty() {
                        self.suppress_cc_for_video = self.last_ext_video_id.clone();
                        self.set_active_caption_video(&self.last_ext_video_id);
                    }
                    self.trigger_async_lyrics_lookup(ctx, true, false);
                    self.show_toast("Đang tìm lại lời (AMLL / LRCLIB / QQ / NetEase / Kugou)...");
                }
            }
            CMD_CLEAR_OVERRIDE => {
                if !self.track_sig.is_empty() {
                    let dur = self.clock.duration;
                    clear_manual_override(&self.track_sig, dur);
                    self.has_manual_override = false;
                    let mut ctx = self.current_track_ctx.clone();
                    if ctx.title.is_empty() {
                        ctx.title = self.track_title.clone();
                        ctx.artist = self.track_artist.clone();
                        ctx.duration = dur;
                    }
                    self.trigger_async_lyrics_lookup(ctx, true, false);
                    self.show_toast("Đã xóa file .lrc tùy chỉnh của bài này");
                }
            }
            CMD_CLEAR_CACHE => {
                for dir in [cache_dir(), resolve_cache_dir()] {
                    if let Ok(entries) = fs::read_dir(dir) {
                        for e in entries.flatten() {
                            let _ = fs::remove_file(e.path());
                        }
                    }
                }
                self.show_toast("Đã xóa toàn bộ bộ nhớ đệm lời & nhận diện (AI/Catalog)");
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

    #[test]
    fn test_smtc_preempts_paused_tts_but_respects_active_extension() {
        // Active playing YouTube CC / TTS keeps priority over SMTC while fresh
        assert!(!should_smtc_preempt_extension(
            true,
            true,
            false,
            "imagine dragons|sharks",
            true,
            false,
            "imagine dragons|sharks"
        ));
        assert!(!should_smtc_preempt_extension(
            true,
            true,
            true,
            "royalroad|chapter 1",
            true,
            false,
            "imagine dragons|sharks"
        ));

        // Paused TTS MUST immediately yield to actively playing music from SMTC!
        assert!(should_smtc_preempt_extension(
            true,
            false,
            true,
            "royalroad|chapter 1",
            true,
            false,
            "imagine dragons|sharks"
        ));

        // Paused YouTube tab yields to a DIFFERENT actively playing SMTC track (e.g. Spotify)
        assert!(should_smtc_preempt_extension(
            true,
            false,
            false,
            "youtube|paused song",
            true,
            false,
            "imagine dragons|sharks"
        ));

        // Stale extension (>5.2s) always lets SMTC take over
        assert!(should_smtc_preempt_extension(
            false,
            true,
            false,
            "youtube|song",
            true,
            false,
            "youtube|song"
        ));
    }

    #[test]
    fn test_cc_policy_blocks_background_asr_and_buffers_manual_on_music() {
        // TTS always applies immediately
        assert_eq!(
            decide_cc_policy(true, false, false, false),
            CcPolicyDecision::ApplyImmediately
        );
        // Music video: EVEN IF YouTube player had CC toggle left ON, buffer manual CC as fallback
        // so real online/AI synced lyrics ALWAYS win!
        assert_eq!(
            decide_cc_policy(false, true, false, true),
            CcPolicyDecision::BufferAsFallback
        );
        // Music video ASR -> IGNORE completely!
        assert_eq!(
            decide_cc_policy(false, true, true, true),
            CcPolicyDecision::Ignore
        );
        assert_eq!(
            decide_cc_policy(false, false, true, true),
            CcPolicyDecision::Ignore
        );
        // Non-music talk/tutorial -> apply immediately
        assert_eq!(
            decide_cc_policy(false, false, false, false),
            CcPolicyDecision::ApplyImmediately
        );
        // Language mismatch check: French song must REJECT English YT CC fallback!
        assert!(!cc_lang_matches_expected(Some("en"), "fr"));
        assert!(!cc_lang_matches_expected(Some("en-US"), "fr"));
        assert!(cc_lang_matches_expected(Some("fr"), "fr"));
        assert!(cc_lang_matches_expected(Some("fr-FR"), "fr"));
        assert!(cc_lang_matches_expected(Some("en"), ""));
    }

    #[test]
    fn test_spa_stale_title_update_retriggers_even_when_cached_lyrics_loaded() {
        let prev_ctx = TrackContext {
            video_id: "newVid123".into(),
            title: "Old Stale Song".into(),
            ..Default::default()
        };
        let pkt_title_fixed = ExtensionMediaPacket {
            video_id: "newVid123".into(),
            title: "Real New Song - Artist".into(),
            artist: "Channel".into(),
            position: 2.0,
            duration: 210.0,
            playback_rate: 1.0,
            is_playing: true,
            is_stopped: false,
            is_ad: false,
            force_snap: false,
            captions: None,
            captions_lang: None,
            live_caption_text: None,
            tab_id: None,
            source_site: None,
            description: None,
            keywords: Vec::new(),
            music_attribution: None,
            music_attributions: Vec::new(),
            chapters: Vec::new(),
            local_tracklist: Vec::new(),
            video_category: None,
            cc_user_enabled: false,
            cc_is_asr: false,
            preferred_language: None,
            preferred_providers: Vec::new(),
            search_keywords: Vec::new(),
        };
        // Even if the stale title already hit disk cache (`has_online_lyrics == true`), real title MUST retrigger!
        assert_eq!(
            classify_ext_meta_upgrade("Old Stale Song", &prev_ctx, &pkt_title_fixed, true, "Cache"),
            ExtMetaUpgrade::IdentityChanged
        );

        let mut pkt_cid = pkt_title_fixed.clone();
        pkt_cid.title = "Old Stale Song".into();
        pkt_cid.music_attribution = Some(crate::providers::metadata::MusicAttribution {
            track: "你的答案".into(),
            artist: "阿冗".into(),
            album: String::new(),
        });
        assert_eq!(
            classify_ext_meta_upgrade("Old Stale Song", &prev_ctx, &pkt_cid, true, "Tiêu đề"),
            ExtMetaUpgrade::IdentityChanged
        );

        let mut pkt_desc = pkt_title_fixed;
        pkt_desc.title = "Old Stale Song".into();
        pkt_desc.description = Some("Bài hát: 你的答案\nNguyên xướng: 阿冗".into());
        assert_eq!(
            classify_ext_meta_upgrade("Old Stale Song", &prev_ctx, &pkt_desc, false, "Tiêu đề"),
            ExtMetaUpgrade::RichMetaAdded
        );
    }

    #[test]
    fn test_ai_config_patch_clears_old_key_on_vendor_or_host_change() {
        let mut cfg = AppConfig {
            ai_provider: AiProvider::OpenAiCompatible,
            ai_base_url: "https://api.openai.com/v1".into(),
            ai_api_key: "sk-openai-secret".into(),
            ai_model: "gpt-4o-mini".into(),
            ..Default::default()
        };

        // Changing model on the SAME host keeps the saved API key
        let same_host_patch = RemoteControlPatch {
            ai_provider: Some(AiProvider::OpenAiCompatible),
            ai_base_url: Some("https://api.openai.com/v1".into()),
            ai_model: Some("gpt-4.1-mini".into()),
            ..Default::default()
        };
        assert!(apply_ai_config_patch(&mut cfg, &same_host_patch));
        assert_eq!(cfg.ai_api_key, "sk-openai-secret");

        // Switching OpenAI -> Groq WITHOUT supplying a new key MUST wipe the old OpenAI key!
        let switch_to_groq = RemoteControlPatch {
            ai_provider: Some(AiProvider::OpenAiCompatible),
            ai_base_url: Some("https://api.groq.com/openai/v1".into()),
            ai_model: Some("llama-3.3-70b-versatile".into()),
            ..Default::default()
        };
        assert!(apply_ai_config_patch(&mut cfg, &switch_to_groq));
        assert!(
            cfg.ai_api_key.is_empty(),
            "Switching vendor host must clear previous vendor's API key"
        );
    }
}
