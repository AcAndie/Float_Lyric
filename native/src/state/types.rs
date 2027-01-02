use super::{commit_worker_audible_progress, ReferenceCc};
use crate::align::AlignmentResult;
use crate::audio_capture::AudioCaptureState;
use crate::clock::LyricTimeMap;
use crate::dsp_sync::{CachedLineWords, DspLockKind};
use crate::lrc::{LyricWordBubble, SyncedLine, YoutubeCaptionCue};
use crate::lyrics::MatchedLyrics;
use crate::providers::metadata::TrackContext;
use crate::providers::VersionKind;
use crate::smtc::SmtcSnapshot;
use crate::updater::{ReleaseInfo, UpdateStatus};
use std::collections::HashMap;
use std::time::Instant;

pub struct TrackSessionState {
    pub title: String,
    pub artist: String,
    pub sig: String,
    pub resolved_title: String,
    pub resolved_artist: String,
    pub resolved_source: String,
    pub resolved_iso_lang: String,
    pub matched_title: String,
    pub matched_artist: String,
    pub ctx: TrackContext,
    pub pending_fallback_cc: Option<(Vec<YoutubeCaptionCue>, Option<String>)>,
    /// Hidden YouTube CC / Auto-ASR reference retained for the current video (NEVER overwritten by online lyrics!)
    pub ref_cc: Option<ReferenceCc>,
    pub cc_fetch_state: String,
    /// Multi-provider candidate pool for CC text verification & 1-click candidate switching
    pub candidate_pool: Vec<MatchedLyrics>,
    pub candidate_cc_scores: Vec<Option<f64>>,
    pub active_candidate_idx: usize,
    pub user_picked_candidate: bool,
    pub pending_provider_sync_hint: Option<AlignmentResult>,
    pub sync_status_badge: String,
    pub drift_warning: Option<(Instant, f64)>,
    pub cc_sources: Vec<crate::align::LineTimingSource>,
    pub last_auto_aligned_key: String,
    /// True once online synced lyrics have loaded for the active track (blocks YT CC & Live DOM CC from overwriting!)
    pub has_online_lyrics: bool,
    /// Video ID for which the user explicitly requested online lyrics (blocks YT CC hijack)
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
    pub has_manual_override: bool,
    pub plain_upgraded_by_cc: bool,
    pub lookup_token: u64,
    pub active_lookup_handle: Option<tokio::task::JoinHandle<()>>,
    pub lookup_in_flight: bool,
}

impl TrackSessionState {
    pub fn new(initial_hint: String) -> Self {
        Self {
            title: String::new(),
            artist: String::new(),
            sig: String::new(),
            resolved_title: String::new(),
            resolved_artist: String::new(),
            resolved_source: String::new(),
            resolved_iso_lang: String::new(),
            matched_title: String::new(),
            matched_artist: String::new(),
            ctx: TrackContext::default(),
            pending_fallback_cc: None,
            ref_cc: None,
            cc_fetch_state: String::new(),
            candidate_pool: Vec::new(),
            candidate_cc_scores: Vec::new(),
            active_candidate_idx: 0,
            user_picked_candidate: false,
            pending_provider_sync_hint: None,
            sync_status_badge: String::new(),
            drift_warning: None,
            cc_sources: Vec::new(),
            last_auto_aligned_key: String::new(),
            has_online_lyrics: false,
            suppress_cc_for_video: String::new(),
            source_badge: String::new(),
            status_hint: initial_hint,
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
            has_manual_override: false,
            plain_upgraded_by_cc: false,
            lookup_token: 0,
            active_lookup_handle: None,
            lookup_in_flight: false,
        }
    }

    pub fn cancel_active_lookup(&mut self) {
        self.lookup_token += 1;
        self.lookup_in_flight = false;
        if let Some(handle) = self.active_lookup_handle.take() {
            handle.abort();
        }
    }

    /// Resets per-track lyric, candidate, and reconciliation state so no stale fields leak across transitions.
    pub fn reset_lyric_state(&mut self, clear_ref_cc: bool) {
        self.resolved_title.clear();
        self.resolved_artist.clear();
        self.resolved_source.clear();
        self.resolved_iso_lang.clear();
        self.matched_title.clear();
        self.matched_artist.clear();
        self.pending_fallback_cc = None;
        if clear_ref_cc {
            self.ref_cc = None;
            self.cc_fetch_state.clear();
        }
        self.candidate_pool.clear();
        self.candidate_cc_scores.clear();
        self.active_candidate_idx = 0;
        self.plain_upgraded_by_cc = false;
        self.user_picked_candidate = false;
        self.pending_provider_sync_hint = None;
        self.sync_status_badge.clear();
        self.drift_warning = None;
        self.cc_sources.clear();
        self.last_auto_aligned_key.clear();
        self.has_online_lyrics = false;
        self.suppress_cc_for_video.clear();
        self.is_reference_fallback = false;
        self.reference_orig_duration = None;
        self.is_live_wall_mode = false;
        self.last_live_caption.clear();
        self.bubbles.clear();
        self.lines.clear();
    }
}

pub struct DspSessionState {
    pub capture_state: AudioCaptureState,
    pub worker_active: bool,
    pub track_gen: u64,
    pub seek_epoch: u64,
    pub active_session_mode: Option<crate::audio_capture::DspSessionMode>,
    pub active_session_key: String,
    pub cc_grace_started_at: Option<Instant>,
    pub grace_timer_armed: bool,
    pub session_time_map: Option<LyricTimeMap>,
    pub pause_hold_sec: Option<f64>,
    pub plain_pos: Option<f64>,
    pub visual_offset_bias_sec: f64,
    pub last_lock_kind: Option<DspLockKind>,
    pub last_clock_sync: Instant,
    pub word_cache_key: String,
    pub word_cache_complete: bool,
    pub learned_from_cache: bool,
    pub applied_word_timings: bool,
    pub source_word_timings: HashMap<usize, (f64, f64, f32)>,
    pub eligible_line_count: usize,
    pub learned_confidences: HashMap<usize, f32>,
    pub session_learned_words: HashMap<usize, (Option<String>, CachedLineWords)>,
    pub session_audible_sec: f64,
    pub worker_audible_sec: f64,
    pub word_attempt_recorded: bool,
}

impl DspSessionState {
    pub fn new(now: Instant) -> Self {
        Self {
            capture_state: AudioCaptureState::Idle,
            worker_active: false,
            track_gen: 0,
            seek_epoch: 0,
            active_session_key: String::new(),
            active_session_mode: None,
            cc_grace_started_at: None,
            grace_timer_armed: false,
            session_time_map: None,
            pause_hold_sec: None,
            plain_pos: None,
            visual_offset_bias_sec: 0.0,
            last_lock_kind: None,
            last_clock_sync: now,
            word_cache_key: String::new(),
            word_cache_complete: false,
            learned_from_cache: false,
            applied_word_timings: false,
            source_word_timings: HashMap::new(),
            eligible_line_count: 0,
            learned_confidences: HashMap::new(),
            session_learned_words: HashMap::new(),
            session_audible_sec: 0.0,
            worker_audible_sec: 0.0,
            word_attempt_recorded: false,
        }
    }

    pub fn reset_session(&mut self) {
        commit_worker_audible_progress(&mut self.session_audible_sec, &mut self.worker_audible_sec);
        self.track_gen = self.track_gen.wrapping_add(1);
        self.seek_epoch = 0;
        self.session_time_map = None;
        self.pause_hold_sec = None;
        self.plain_pos = None;
        self.visual_offset_bias_sec = 0.0;
        self.last_lock_kind = None;
        self.active_session_key.clear();
        self.active_session_mode = None;
        self.cc_grace_started_at = None;
    }

    pub fn reset_word_cache_state(&mut self) {
        self.word_cache_key.clear();
        self.word_cache_complete = false;
        self.learned_from_cache = false;
        self.applied_word_timings = false;
        self.source_word_timings.clear();
        self.eligible_line_count = 0;
        self.learned_confidences.clear();
        self.session_learned_words.clear();
        self.session_audible_sec = 0.0;
        self.worker_audible_sec = 0.0;
        self.word_attempt_recorded = false;
    }
}

pub struct SourceArbitrationState {
    pub last_ext_update: Option<Instant>,
    pub last_ext_video_id: String,
    pub ext_driving: bool,
    pub browser_bg_protected: bool,
    pub browser_bg_protected_sig: String,
    pub browser_bg_protected_title: String,
    pub active_ext_tab_id: Option<i64>,
    pub active_ext_playing_at: Option<Instant>,
    pub ext_has_captions: bool,
    pub ext_cc_user_enabled: bool,
    pub was_in_ad: bool,
    pub latest_smtc_snapshot: Option<SmtcSnapshot>,
    pub current_smtc_app_id: String,
    pub menu_smtc_apps: Vec<String>,
    pub playback_stopped: bool,
    pub showcase_active: bool,
    pub showcase_prev_video_id: String,
    pub showcase_prev_sig: String,
}

impl Default for SourceArbitrationState {
    fn default() -> Self {
        Self::new()
    }
}

impl SourceArbitrationState {
    pub fn new() -> Self {
        Self {
            last_ext_update: None,
            last_ext_video_id: String::new(),
            ext_driving: false,
            browser_bg_protected: false,
            browser_bg_protected_sig: String::new(),
            browser_bg_protected_title: String::new(),
            active_ext_tab_id: None,
            active_ext_playing_at: None,
            ext_has_captions: false,
            ext_cc_user_enabled: false,
            was_in_ad: false,
            latest_smtc_snapshot: None,
            current_smtc_app_id: String::new(),
            menu_smtc_apps: Vec::new(),
            playback_stopped: true,
            showcase_active: false,
            showcase_prev_video_id: String::new(),
            showcase_prev_sig: String::new(),
        }
    }
}

pub struct OverlayUiState {
    pub paused_since: Option<Instant>,
    pub pause_fade_timer_armed: bool,
    pub idle_poll_timer_armed: bool,
    pub config_save_pending: bool,
    pub paused_fade_alpha: f32,
    pub hover_dim_alpha: f32,
    pub last_fs_check: Instant,
    pub in_fullscreen_app: bool,
    pub fullscreen_hidden: bool,
    pub in_size_move: bool,
    pub was_idle_trimmed: bool,
    pub toast_text: String,
    pub toast_until: Option<Instant>,
}

impl OverlayUiState {
    pub fn new(now: Instant) -> Self {
        Self {
            paused_since: None,
            pause_fade_timer_armed: false,
            idle_poll_timer_armed: false,
            config_save_pending: false,
            paused_fade_alpha: 1.0,
            hover_dim_alpha: 1.0,
            last_fs_check: now,
            in_fullscreen_app: false,
            fullscreen_hidden: false,
            in_size_move: false,
            was_idle_trimmed: false,
            toast_text: String::new(),
            toast_until: None,
        }
    }
}

pub struct UpdateCheckState {
    pub status: UpdateStatus,
    pub pending_release: Option<ReleaseInfo>,
    pub user_initiated: bool,
    pub startup_abort: Option<tokio::task::AbortHandle>,
}

impl UpdateCheckState {
    pub fn new(startup_abort: Option<tokio::task::AbortHandle>) -> Self {
        Self {
            status: UpdateStatus::initial(),
            pending_release: None,
            user_initiated: false,
            startup_abort,
        }
    }

    /// Applies the result of a GitHub Releases check, returning an optional user-facing toast message.
    pub fn apply_check_done(&mut self, res: Result<Option<ReleaseInfo>, String>) -> Option<String> {
        self.startup_abort = None;
        match res {
            Ok(Some(rel)) => {
                let ver = rel.version.clone();
                self.status.stage = crate::updater::UpdateStage::Available;
                self.status.latest_version = Some(ver.clone());
                self.status.release_url = Some(rel.html_url.clone());
                self.status.release_notes = rel.notes.clone();
                self.status.message = format!("Có bản mới v{ver}");
                self.pending_release = Some(rel);
                Some(format!(
                    "⬆ Có bản Float Lyric mới v{ver} · Mở Popup hoặc chuột phải để tải"
                ))
            }
            Ok(None) => {
                self.status.stage = crate::updater::UpdateStage::UpToDate;
                self.status.latest_version = Some(crate::updater::CURRENT_VERSION.to_string());
                self.status.release_url = None;
                self.status.release_notes.clear();
                self.status.message = format!(
                    "Đang dùng bản mới nhất (v{})",
                    crate::updater::CURRENT_VERSION
                );
                self.pending_release = None;
                if self.user_initiated {
                    Some(format!(
                        "✓ Đang ở bản mới nhất (v{})",
                        crate::updater::CURRENT_VERSION
                    ))
                } else {
                    None
                }
            }
            Err(e) => {
                if self.user_initiated {
                    self.status.stage = crate::updater::UpdateStage::Error;
                    self.status.message = e.clone();
                    Some(e)
                } else {
                    self.status.stage = crate::updater::UpdateStage::Idle;
                    self.status.message.clear();
                    None
                }
            }
        }
    }

    /// Version label to display in the Tray Menu update item (matches Popup's `stage === "available"`).
    pub fn menu_update_version(&self) -> Option<String> {
        if self.status.stage == crate::updater::UpdateStage::Available
            && self.pending_release.is_some()
        {
            self.status.latest_version.clone()
        } else {
            None
        }
    }
}
