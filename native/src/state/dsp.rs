//! DSP session lifecycle, run policy, status and generation guards.

use super::*;

const DSP_CC_GRACE_MS: u64 = 2_500;

#[allow(clippy::too_many_arguments)]
pub(crate) fn compute_dsp_status_badge(
    current_badge: &str,
    auto_sync_with_audio: bool,
    is_plain: bool,
    capture_state: &AudioCaptureState,
    last_lock_kind: Option<DspLockKind>,
    current_offset_ms: i32,
    is_word_learn_only: bool,
    learned_count: usize,
    eligible_count: usize,
    word_cache_complete: bool,
    applied_word_timings: bool,
    learned_from_cache: bool,
) -> Option<String> {
    if !dsp_can_own_status_badge(current_badge) {
        return None;
    }
    let is_listening = matches!(capture_state, AudioCaptureState::Listening { .. });
    if is_plain && is_listening {
        return Some("🎧 DSP: hãm nhịp lời thuần".to_string());
    }
    if is_listening
        && eligible_count > 0
        && !word_cache_complete
        && (is_word_learn_only || learned_count > 0)
    {
        return Some(format!(
            "🎧 DSP: học từng từ ({learned_count}/{eligible_count} câu)"
        ));
    }
    if let Some(kind) = last_lock_kind {
        if is_listening {
            return if kind == DspLockKind::Verified || current_offset_ms.abs() <= 140 {
                Some("🎧 DSP: chuẩn nhịp".to_string())
            } else {
                let off_sec = current_offset_ms as f64 / 1000.0;
                Some(format!(
                    "🎧 DSP: khóa {}{:.2}s",
                    if off_sec >= 0.0 { "+" } else { "" },
                    off_sec
                ))
            };
        }
    }
    if is_listening {
        return Some("🎧 DSP: đang lắng nghe...".to_string());
    }
    match capture_state {
        AudioCaptureState::StandbyNoTarget => Some("🎧 DSP: chờ tách tiến trình phát".to_string()),
        AudioCaptureState::StandbyUnsupportedOs | AudioCaptureState::Idle => {
            if auto_sync_with_audio
                && applied_word_timings
                && (word_cache_complete || learned_from_cache)
            {
                Some("🎧 DSP: từng từ (cache)".to_string())
            } else if current_badge.starts_with("🎧 DSP:") {
                Some(String::new())
            } else {
                None
            }
        }
        AudioCaptureState::Listening { .. } => None,
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct DspRunInput<'a> {
    pub auto_sync_with_audio: bool,
    pub prosody_enabled: bool,
    pub auto_sync_with_cc: bool,
    pub is_playing: bool,
    pub playback_stopped: bool,
    pub visible: bool,
    pub fullscreen_hidden: bool,
    pub showcase_active: bool,
    pub is_live_wall_mode: bool,
    pub has_online_lyrics: bool,
    pub ext_has_captions: bool,
    pub has_lines: bool,
    pub has_manual_override: bool,
    pub user_customized_map: bool,
    pub auto_sync_source: AutoSyncSource,
    pub is_plain: bool,
    pub can_learn_words: bool,
    pub word_cache_complete: bool,
    pub ext_driving: bool,
    pub cc_fetch_state: &'a str,
    pub grace_elapsed_ms: u64,
    pub media_pos_sec: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DspRunDecision {
    Run {
        mode: DspSessionMode,
        start_in_mid_mode: bool,
    },
    DeferForCcGrace,
    Stop,
}

fn prosody_badge(current: &str, cached: bool) -> Option<&'static str> {
    if cached {
        Some("🎧 DSP: từng từ (cache)")
    } else if current.starts_with("🎧 DSP:") {
        Some("")
    } else {
        None
    }
}
#[test]
fn prosody_badge_keeps_existing_sync_source() {
    for text in ["", "🎯 Tự căn YT CC", "✓ Đồng thuận", "Lời thuần"] {
        assert_eq!(prosody_badge(text, false), None)
    }
    assert_eq!(prosody_badge("🎧 DSP: listening", false), Some(""));
    assert_eq!(prosody_badge("", true), Some("🎧 DSP: từng từ (cache)"));
}
pub(crate) fn evaluate_audio_dsp_decision(inp: &DspRunInput<'_>) -> DspRunDecision {
    if !inp.auto_sync_with_audio
        || !inp.is_playing
        || inp.playback_stopped
        || !inp.visible
        || inp.fullscreen_hidden
        || inp.showcase_active
        || (!inp.has_lines && !inp.is_live_wall_mode)
    {
        return DspRunDecision::Stop;
    }
    let fallback = if inp.prosody_enabled {
        DspRunDecision::Run {
            mode: DspSessionMode::ProsodyOnly {
                is_speech: inp.ext_has_captions || inp.is_live_wall_mode,
            },
            start_in_mid_mode: false,
        }
    } else {
        DspRunDecision::Stop
    };
    if inp.is_live_wall_mode
        || !inp.has_online_lyrics
        || inp.ext_has_captions
        || inp.has_manual_override
        || inp.user_customized_map
    {
        return fallback;
    }

    // YouTube CC startup grace window (2.5s): avoid WASAPI churn and let YT CC settle first
    if inp.ext_driving
        && inp.auto_sync_with_cc
        && inp.cc_fetch_state.is_empty()
        && inp.grace_elapsed_ms < DSP_CC_GRACE_MS
    {
        return DspRunDecision::DeferForCcGrace;
    }

    // Confirmed YouTube CC alignment always owns live timing; run WordLearnOnly iff eligible & incomplete
    if inp.auto_sync_source == AutoSyncSource::YoutubeCc {
        return if !inp.is_plain && inp.can_learn_words && !inp.word_cache_complete {
            DspRunDecision::Run {
                mode: DspSessionMode::WordLearnOnly,
                start_in_mid_mode: true,
            }
        } else {
            fallback
        };
    }

    if inp.is_plain {
        return DspRunDecision::Run {
            mode: DspSessionMode::PlainPace,
            start_in_mid_mode: false,
        };
    }

    let mode = if inp.can_learn_words && !inp.word_cache_complete {
        DspSessionMode::LiveAlignAndLearn
    } else {
        DspSessionMode::LiveAlignOnly
    };
    let start_in_mid_mode =
        inp.auto_sync_source == AutoSyncSource::AudioDsp || inp.media_pos_sec > 5.0;
    DspRunDecision::Run {
        mode,
        start_in_mid_mode,
    }
}

pub(crate) fn should_accept_dsp_event(
    auto_sync_with_audio: bool,
    has_active_session: bool,
    current_gen: u64,
    event_gen: u64,
) -> bool {
    auto_sync_with_audio && has_active_session && current_gen == event_gen
}

pub(super) fn should_accept_word_event(auto: bool, active: bool, current_gen: u64, event_gen: u64, current_epoch: u64, event_epoch: u64) -> bool {
    should_accept_dsp_event(auto, active, current_gen, event_gen) && current_epoch == event_epoch
}

pub(crate) fn dsp_can_own_status_badge(badge: &str) -> bool {
    badge.is_empty()
        || badge.starts_with("🎧 DSP:")
        || badge.starts_with("Lời thuần")
        || badge.starts_with("✓ Đồng thuận")
}

impl AppState {
    pub fn reset_audio_dsp_session(&mut self) {
        self.dsp.reset_session();
        if self.track.sync_status_badge.starts_with("🎧 DSP:") {
            self.track.sync_status_badge.clear();
        }
    }

    pub(crate) fn should_run_audio_dsp(&self, now: Instant) -> DspRunDecision {
        let grace_elapsed_ms = self
            .dsp
            .cc_grace_started_at
            .map(|t| now.saturating_duration_since(t).as_millis() as u64)
            .unwrap_or(0);
        let input = DspRunInput {
            prosody_enabled: self.cfg.prosody_enabled,
            auto_sync_with_audio: self.cfg.auto_sync_with_audio,
            auto_sync_with_cc: self.cfg.auto_sync_with_cc,
            is_playing: self.clock.is_playing,
            playback_stopped: self.source.playback_stopped,
            visible: self.visible,
            fullscreen_hidden: self.ui.fullscreen_hidden,
            showcase_active: self.source.showcase_active,
            is_live_wall_mode: self.track.is_live_wall_mode,
            has_online_lyrics: self.track.has_online_lyrics,
            ext_has_captions: self.source.ext_has_captions,
            has_lines: !self.track.lines.is_empty(),
            has_manual_override: self.track.has_manual_override,
            user_customized_map: self.track.current_time_map.is_user_customized(),
            auto_sync_source: self.track.current_time_map.effective_auto_sync_source(),
            is_plain: self.active_candidate_is_plain(),
            can_learn_words: self.active_candidate_can_learn_words(),
            word_cache_complete: self.dsp.word_cache_complete,
            ext_driving: self.source.ext_driving,
            cc_fetch_state: self.track.cc_fetch_state.as_str(),
            grace_elapsed_ms,
            media_pos_sec: self.clock.current_time(),
        };
        evaluate_audio_dsp_decision(&input)
    }

    pub(crate) fn update_dsp_status_badge(&mut self) {
        let is_word_learn_only = self.track.current_time_map.effective_auto_sync_source()
            == AutoSyncSource::YoutubeCc
            && !self.dsp.active_session_key.is_empty();
        if matches!(
            self.dsp.active_session_mode,
            Some(DspSessionMode::ProsodyOnly { .. })
        ) {
            if let Some(badge) = prosody_badge(
                &self.track.sync_status_badge,
                self.dsp.word_cache_complete && self.dsp.applied_word_timings,
            ) {
                self.track.sync_status_badge = badge.into();
            }
            return;
        }
        if let Some(next_badge) = compute_dsp_status_badge(
            &self.track.sync_status_badge,
            self.cfg.auto_sync_with_audio,
            self.active_candidate_is_plain(),
            &self.dsp.capture_state,
            self.dsp.last_lock_kind,
            self.track.current_offset_ms,
            is_word_learn_only,
            self.dsp.learned_confidences.len(),
            self.dsp.eligible_line_count,
            self.dsp.word_cache_complete,
            self.dsp.applied_word_timings,
            self.dsp.learned_from_cache,
        ) {
            self.track.sync_status_badge = next_badge;
        }
    }

    pub fn refresh_audio_dsp_state(&mut self) -> Vec<WindowAction> {
        let mut actions = Vec::new();
        let now = Instant::now();
        if self.source.ext_driving
            && self.cfg.auto_sync_with_cc
            && self.track.cc_fetch_state.is_empty()
            && self.track.has_online_lyrics
            && self.dsp.cc_grace_started_at.is_none()
        {
            self.dsp.cc_grace_started_at = Some(now);
        }

        match self.should_run_audio_dsp(now) {
            DspRunDecision::Stop => {
                if self.dsp.grace_timer_armed {
                    self.dsp.grace_timer_armed = false;
                    actions.push(WindowAction::SetDspGraceTimer(false));
                }
                if self.dsp.worker_active
                    || !self.dsp.active_session_key.is_empty()
                    || self.dsp.capture_state != AudioCaptureState::Idle
                    || self.dsp.plain_pos.is_some()
                    || self.dsp.pause_hold_sec.is_some()
                    || self.dsp.session_time_map.is_some()
                {
                    self.flush_dsp_word_cache();
                    commit_worker_audible_progress(
                        &mut self.dsp.session_audible_sec,
                        &mut self.dsp.worker_audible_sec,
                    );
                    self.dsp.track_gen = self.dsp.track_gen.wrapping_add(1);
                    self.dsp.seek_epoch = 0;
                    self.audio_ctrl.stop_capture();
                    self.dsp.worker_active = false;
                    self.dsp.capture_state = AudioCaptureState::Idle;
                    self.dsp.active_session_key.clear();
                    self.dsp.active_session_mode = None;
                    self.dsp.session_time_map = None;
                    self.dsp.pause_hold_sec = None;
                    self.dsp.plain_pos = None;
                    self.update_dsp_status_badge();
                } else if self.cfg.auto_sync_with_audio
                    && self.dsp.word_cache_complete
                    && self.dsp.applied_word_timings
                {
                    self.update_dsp_status_badge();
                }
            }
            DspRunDecision::DeferForCcGrace => {
                if self.dsp.worker_active
                    || !self.dsp.active_session_key.is_empty()
                    || self.dsp.capture_state != AudioCaptureState::Idle
                    || self.dsp.session_time_map.is_some()
                {
                    self.flush_dsp_word_cache();
                    commit_worker_audible_progress(
                        &mut self.dsp.session_audible_sec,
                        &mut self.dsp.worker_audible_sec,
                    );
                    self.dsp.track_gen = self.dsp.track_gen.wrapping_add(1);
                    self.dsp.seek_epoch = 0;
                    self.audio_ctrl.stop_capture();
                    self.dsp.worker_active = false;
                    self.dsp.capture_state = AudioCaptureState::Idle;
                    self.dsp.active_session_key.clear();
                    self.dsp.active_session_mode = None;
                    self.dsp.session_time_map = None;
                }
                if !self.dsp.grace_timer_armed {
                    self.dsp.grace_timer_armed = true;
                    actions.push(WindowAction::SetDspGraceTimer(true));
                }
            }
            DspRunDecision::Run {
                mode,
                start_in_mid_mode,
            } => {
                if self.dsp.grace_timer_armed {
                    self.dsp.grace_timer_armed = false;
                    actions.push(WindowAction::SetDspGraceTimer(false));
                }
                self.dsp.active_session_mode = Some(mode);
                let session_key = if let DspSessionMode::ProsodyOnly { is_speech } = mode {
                    format!(
                        "prosody|{}|{}|{}|{}|{}",
                        self.track.sig,
                        self.source.last_ext_video_id,
                        is_speech,
                        self.source.ext_driving,
                        self.source.current_smtc_app_id
                    )
                } else if mode == DspSessionMode::WordLearnOnly {
                    format!(
                        "{}|{}|{}|{:?}|{:?}|{}|{}|{:.3}|{}|{}",
                        self.track.sig,
                        self.source.last_ext_video_id,
                        self.track.active_candidate_idx,
                        mode,
                        self.track.current_time_map.effective_auto_sync_source(),
                        self.track.current_offset_ms,
                        self.track.last_auto_aligned_key,
                        self.track.current_time_map.lyric_rate,
                        self.source.ext_driving,
                        self.source.current_smtc_app_id
                    )
                } else {
                    format!(
                        "{}|{}|{}|{:?}|{}|{}",
                        self.track.sig,
                        self.source.last_ext_video_id,
                        self.track.active_candidate_idx,
                        mode,
                        self.source.ext_driving,
                        self.source.current_smtc_app_id
                    )
                };
                if session_key != self.dsp.active_session_key {
                    commit_worker_audible_progress(
                        &mut self.dsp.session_audible_sec,
                        &mut self.dsp.worker_audible_sec,
                    );
                    self.dsp.track_gen = self.dsp.track_gen.wrapping_add(1);
                    self.dsp.seek_epoch = 0;
                    self.dsp.active_session_key = session_key;
                    self.renderer.reset_prosody();
                    self.dsp.capture_state = AudioCaptureState::Idle;
                    self.dsp.session_time_map = None;
                    self.dsp.pause_hold_sec = None;
                    self.dsp.plain_pos = None;
                    self.dsp.last_clock_sync = now;
                    let learns_words = matches!(
                        mode,
                        DspSessionMode::LiveAlignAndLearn | DspSessionMode::WordLearnOnly
                    );
                    let (words_per_line, learned_confidences) = if learns_words {
                        if self.dsp.word_cache_key.is_empty() {
                            if let Some(key) = self.current_candidate_dsp_word_cache_key() {
                                self.dsp.reset_word_cache_state();
                                self.dsp.word_cache_key = key;
                            }
                        }
                        self.dsp.eligible_line_count =
                            count_eligible_word_lines(&self.track.lines, &self.track.bubbles);
                        (
                            build_words_per_line(&self.track.lines, &self.track.bubbles),
                            self.dsp.learned_confidences.clone(),
                        )
                    } else {
                        (Vec::new(), HashMap::new())
                    };
                    let sess = DspTrackSession {
                        track_gen: self.dsp.track_gen,
                        smtc_app_id: self.source.current_smtc_app_id.clone(),
                        ext_driving: self.source.ext_driving,
                        mode,
                        duration_sec: self.clock.duration,
                        initial_offset_sec: self.track.current_time_map.offset_ms as f64 / 1000.0,
                        lyric_rate: self.track.current_time_map.lyric_rate,
                        anchors: self.track.current_time_map.anchors.clone(),
                        start_in_mid_mode,
                        media_anchor_sec: self.clock.current_time(),
                        playback_rate: self.clock.playback_rate(),
                        lines: if matches!(mode, DspSessionMode::ProsodyOnly { .. }) {
                            vec![]
                        } else {
                            self.track.lines.clone()
                        },
                        monitor_spans: if self.track.has_online_lyrics && !self.track.has_manual_override
                            && !self.track.current_time_map.is_user_customized() && !self.active_candidate_is_plain()
                            && self.track.drift_warning.is_none() && !matches!(mode, DspSessionMode::ProsodyOnly { is_speech: true }) {
                            self.track.lines.iter().map(|l| (l.start_time, l.end_time)).collect()
                        } else { Vec::new() },
                        words_per_line,
                        learned_confidences,
                    };
                    self.dsp.worker_active = true;
                    self.audio_ctrl.start_session(sess);
                    self.update_dsp_status_badge();
                }
            }
        }
        actions
    }

    pub fn set_auto_sync_with_audio(&mut self, enabled: bool) -> Vec<WindowAction> {
        if enabled == self.cfg.auto_sync_with_audio {
            return Vec::new();
        }
        let mut actions = Vec::new();
        self.cfg.auto_sync_with_audio = enabled;
        if !enabled {
            let (_, edit_actions) = self.apply_time_map_edit(
                TimeMapMutation::DisableAutoSync(AutoSyncSource::AudioDsp),
                false,
            );
            actions.extend(edit_actions);
            self.audio_ctrl.stop_capture();
            self.dsp.worker_active = false;
            self.dsp.capture_state = AudioCaptureState::Idle;
            save_config(&self.cfg);
        } else {
            self.track.drift_warning = None;
            update_sync_badge_after_time_map_change(&mut self.track);
            save_config(&self.cfg);
            self.apply_dsp_word_cache_if_eligible();
        }
        actions.extend(self.refresh_audio_dsp_state());
        self.ensure_pacer();
        actions
    }

    pub fn audio_dsp_diag_summary(&self) -> String {
        let state_str = match &self.dsp.capture_state {
            AudioCaptureState::Idle => "Idle".to_string(),
            AudioCaptureState::Listening { app_label } => format!("Listening({app_label})"),
            AudioCaptureState::StandbyNoTarget => "StandbyNoTarget".to_string(),
            AudioCaptureState::StandbyUnsupportedOs => "StandbyUnsupportedOs".to_string(),
        };
        format!(
            "prosody={} mode={:?} enabled={} | state={} | source={:?} | lock={:?} | words={}/{} | cache_complete={}",
            self.cfg.prosody_enabled,
            self.dsp.active_session_mode,
            self.cfg.auto_sync_with_audio,
            state_str,
            self.track.current_time_map.effective_auto_sync_source(),
            self.dsp.last_lock_kind,
            self.dsp.learned_confidences.len(),
            self.dsp.eligible_line_count,
            self.dsp.word_cache_complete
        )
    }
}
