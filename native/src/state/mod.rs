mod alignment;
pub use alignment::AlignmentWorker;
mod events;
mod menu_actions;
mod remote;
mod types;

pub use types::*;

mod source;
use source::{
    EXT_WATCHDOG_MS, should_smtc_preempt_extension, should_ignore_inactive_extension,
    sanitize_client_timestamp_ms, should_keep_browser_bg_protection, is_browser_smtc_app,
};
#[cfg(test)]
pub(crate) use source::{should_sync_smtc_position, should_clear_stale_ext_session};

mod cc_policy;
pub(crate) use cc_policy::should_apply_fallback_cc_immediately;
pub(super) use cc_policy::{should_replace_ref_cc, apply_worker_none_fallbacks};
use cc_policy::{
    extract_new_live_caption_words, CcPolicyDecision, looks_like_music_video, decide_cc_policy,
    cc_lang_matches_expected,
};
#[cfg(test)]
use cc_policy::should_upgrade_ref_cc;

mod selection;
use selection::{
    provider_display_name, format_display_badge, format_label, ExtMetaUpgrade,
    classify_ext_meta_upgrade,
};
#[cfg(test)]
pub(crate) use selection::is_effective_plain;

mod time_map;
pub(crate) use time_map::{
    TimeMapMutation, TimeMapMutationResult, update_sync_badge_after_time_map_change,
    stage_time_map_in_config, apply_time_map_mutation_core,
    reset_auto_synced_time_map_for_new_lyrics, apply_cleared_override_state,
    did_duration_become_known, apply_duration_became_known, reset_time_map_if_source_matches,
    apply_dsp_offset_preserving_session_drops, apply_saved_warped_override_reset,
};
#[cfg(test)]
pub(super) use time_map::reset_track_time_anchors;

mod timing;

mod word_cache;
pub(crate) use word_cache::{
    build_words_per_line, count_eligible_word_lines, flush_dsp_word_cache_in,
    record_worker_audible_progress, commit_worker_audible_progress, record_learned_line_update,
};
use word_cache::{eligible_word_line, restore_word_timings};
#[cfg(test)]
use word_cache::{word_cache_timeline_identity, remember_word_timings};
#[cfg(test)]
pub(crate) use word_cache::apply_dsp_word_cache_entry;

mod dsp;
pub(crate) use dsp::should_accept_dsp_event;
use dsp::should_accept_word_event;
#[cfg(test)]
pub(crate) use dsp::{
    compute_dsp_status_badge, DspRunInput, DspRunDecision, evaluate_audio_dsp_decision,
    dsp_can_own_status_badge,
};

mod render_tick;
#[cfg(test)]
pub(crate) use render_tick::advance_visual_offset_bias;

use crate::align::{
    align_synced_to_cc_prepared, score_candidate_against_cc_prepared,
    PreparedCcIndex,
};
use crate::audio_capture::{
    AudioCaptureController, AudioCaptureState, DspSessionMode, DspSyncEvent, DspTrackSession,
};
use crate::bridge_http::{
    AppRemoteState, BridgeControlRequest, BridgeUpdateRequest, CandidateChoiceInfo, DiagnosticsResponse,
    ExtensionMediaPacket, RemoteControlPatch, SyncPreviewLine,
};
use crate::clock::{AutoSyncSource, LyricTimeMap, MediaClock, MAX_OFFSET_MS, MIN_OFFSET_MS};
use crate::config::{
    app_data_dir, cache_dir, dsp_word_cache_dir, is_autostart_enabled, normalize_hex_color,
    resolve_cache_dir, save_config, set_autostart_enabled, AppConfig, DisplayMode, ThemeId,
};
use crate::dsp_sync::{
    delete_dsp_word_cache_in, dsp_word_cache_key, load_dsp_word_cache_in,
    apply_learned_line_to_lyrics, save_dsp_word_cache_in, CachedLineWords, DspLockKind,
    DspWordCacheEntry, LearnedLineUpdate, PauseGateEvent, DSP_WORD_CACHE_MIN_AUDIBLE_SEC,
};
use crate::logger;
use crate::lrc::{
    apply_line_relative_word_timings, compute_organic_flow_x, compute_word_emphasis,
    detect_lyric_format, get_launch_seed, lrc_has_enhanced_word_tags,
    parse_any_lyrics, parse_lrc_full, parse_youtube_captions_full, split_line_into_words,
    stagger_flow_x, LyricFormat, LyricWordBubble, SyncedLine, YoutubeCaptionCue,
    SHOWCASE_ENHANCED_LRC,
};
use crate::lyrics::{
    clear_cached_entry_for_ctx, clear_manual_override_for, has_manual_override,
    has_manual_override_for, save_manual_override_for, save_warped_override_for, track_signature, LyricsFetcher,
    MatchOutcome, MatchedLyrics,
};
use crate::menu::{
    MenuSnapshot, CMD_CHECK_UPDATE, CMD_CLEAR_OVERRIDE, CMD_CORNER_BL, CMD_CORNER_BR,
    CMD_CORNER_TL, CMD_CORNER_TR, CMD_MODE_KARAOKE, CMD_MODE_KINETIC, CMD_MODE_SCROLL,
    CMD_OFFSET_M100, CMD_OFFSET_M1000, CMD_OFFSET_P100, CMD_OFFSET_P1000, CMD_OFFSET_ZERO,
    CMD_OPEN_DATA_DIR, CMD_OPEN_RELEASE, CMD_QUIT, CMD_REFETCH_LYRICS, CMD_REMIX_CLEAR_ANCHORS,
    CMD_REMIX_TAP_SYNC, CMD_SMTC_AUTO, CMD_SMTC_BLOCK_CURRENT, CMD_SMTC_CLEAR_BLOCKED,
    CMD_SMTC_PIN_BASE, CMD_SMTC_PIN_MAX, CMD_TOGGLE_LOCK, CMD_TOGGLE_PLAY, CMD_TOGGLE_SHOWCASE,
    CMD_TOGGLE_TRANSLATION, CMD_TOGGLE_VISIBLE,
};
use crate::providers::kugou::decrypt_kugou_krc_bytes;
use crate::providers::metadata::TrackContext;
use crate::providers::{classify_version_kind, detect_version_tags, token_similarity, VersionKind};
use crate::renderer::{Direct2DRenderer, RenderSnapshot};
use crate::smtc::{friendly_app_label, SmtcController, SmtcSnapshot};
use crate::updater::{self, UpdateEvent, UpdateStage, CURRENT_VERSION, GITHUB_REPO};
use crate::window::{
    compute_corner_pos, is_fullscreen_app_active, VsyncPacer, WakeSender, WindowAction,
};
use std::collections::HashMap;
use std::fs;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedReceiver;
use windows::Win32::Foundation::{HINSTANCE, HWND, POINT, RECT};
use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetWindowRect};

pub struct LyricsReadyMsg {
    pub lookup_token: u64,
    pub outcome: MatchOutcome,
}

#[derive(Debug, Clone)]
pub struct ReferenceCc {
    pub video_id: String,
    pub cues: Vec<YoutubeCaptionCue>,
    pub lang: Option<String>,
    pub is_asr: bool,
}

pub struct AppState {
    pub alignment: AlignmentWorker,
    pub hwnd: HWND,
    pub hinstance: HINSTANCE,
    pub cfg: AppConfig,
    pub visible: bool,
    pub renderer: Direct2DRenderer,
    pub pacer: Arc<VsyncPacer>,
    pub clock: MediaClock,
    pub start_instant: Instant,
    pub last_frame_instant: Instant,

    pub track: TrackSessionState,
    pub dsp: DspSessionState,
    pub source: SourceArbitrationState,
    pub ui: OverlayUiState,
    pub updater: UpdateCheckState,

    // Async background channels (single-threaded Tokio Handle + graceful shutdown trigger)
    pub rt: tokio::runtime::Handle,
    pub _rt_shutdown: Option<tokio::sync::oneshot::Sender<()>>,
    pub fetcher: Arc<LyricsFetcher>,
    pub smtc_ctrl: SmtcController,
    pub smtc_rx: UnboundedReceiver<SmtcSnapshot>,
    pub audio_ctrl: AudioCaptureController,
    pub dsp_rx: UnboundedReceiver<DspSyncEvent>,
    pub shared_prosody: Arc<AtomicU64>,
    pub ext_rx: UnboundedReceiver<BridgeUpdateRequest>,
    pub control_rx: UnboundedReceiver<BridgeControlRequest>,
    pub diag_rx: UnboundedReceiver<tokio::sync::oneshot::Sender<DiagnosticsResponse>>,
    pub active_caption_video: Arc<Mutex<String>>,
    pub preferred_cc_lang: Arc<Mutex<(String, String)>>,
    pub lyrics_tx: WakeSender<LyricsReadyMsg>,
    pub lyrics_rx: UnboundedReceiver<LyricsReadyMsg>,
    pub notice_rx: UnboundedReceiver<String>,
    pub update_tx: WakeSender<UpdateEvent>,
    pub update_rx: UnboundedReceiver<UpdateEvent>,
}

impl AppState {
    pub fn show_toast(&mut self, msg: impl Into<String>) {
        self.ui.toast_text = msg.into();
        self.ui.toast_until = Some(Instant::now() + Duration::from_millis(2300));
        self.ensure_pacer();
    }

    pub fn ensure_pacer(&mut self) {
        if self.visible {
            self.ui.was_idle_trimmed = false;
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

    pub fn trigger_update_check(&mut self, user_initiated: bool) {
        if self.updater.status.stage == UpdateStage::Checking {
            return;
        }
        // Cancel any pending 4s startup check so we never run duplicate concurrent checks
        if let Some(h) = self.updater.startup_abort.take() {
            h.abort();
        }
        self.updater.user_initiated = user_initiated;
        self.updater.status.stage = UpdateStage::Checking;
        self.updater.status.message = "Đang kiểm tra bản mới trên GitHub...".to_string();
        if user_initiated {
            self.show_toast("Đang kiểm tra cập nhật mới...");
        }
        let tx = self.update_tx.clone();
        self.rt.spawn(async move {
            let res = updater::check_latest_release().await;
            let _ = tx.send(UpdateEvent::CheckDone(res));
        });
    }

    pub fn open_release_page(&mut self) -> Vec<WindowAction> {
        let mut actions = Vec::new();
        let fallback = format!("https://github.com/{GITHUB_REPO}/releases/latest");
        let candidate = self
            .updater
            .pending_release
            .as_ref()
            .map(|r| r.html_url.as_str())
            .or(self.updater.status.release_url.as_deref())
            .unwrap_or(&fallback);
        let url = if updater::is_allowed_release_page_url(candidate) {
            candidate.trim().to_string()
        } else {
            fallback
        };
        actions.push(WindowAction::OpenShell(url));
        self.show_toast("Đã mở trang tải bản mới trên GitHub");
        actions
    }

}

#[cfg(test)]
mod tests;
