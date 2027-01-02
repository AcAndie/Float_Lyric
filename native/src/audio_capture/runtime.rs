//! DSP session clock, vocal-frame processing and PCM dispatch.

use super::*;

pub(crate) fn scaled_hop_dt_sec(playback_rate: f64) -> f64 {
    let rate = if playback_rate.is_finite() && playback_rate > 0.05 {
        playback_rate.clamp(0.25, 4.0)
    } else {
        1.0
    };
    0.02 * rate
}

fn compute_drop_shift_at(map: &LyricTimeMap, media_t: f64) -> f64 {
    let rate = LyricTimeMap::sanitize_lyric_rate(map.lyric_rate);
    let base_off = map.offset_ms as f64 / 1000.0;
    let eff_off = map.media_to_lyric_unclamped(media_t) - media_t * rate;
    eff_off - base_off
}

pub(super) struct ActiveDspRuntime {
    pub(super) seek_epoch: u64,
    pub(super) session: DspTrackSession,
    pub(super) prosody: ProsodyTracker,
    frontend: VocalFrontEnd,
    pub(super) aligner: Option<LiveDspAligner>,
    pause_gate: VocalPauseGate,
    pub(super) plain_pacer: Option<PlainVocalPacer>,
    pub(super) word_learner: Option<SyllableWordLearner>,
    audible_progress_sent: bool,
    last_audible_progress_sec: f64,
    pub(super) monitor: crate::alignment_monitor::AlignmentMonitor,
    pub(super) session_time_map: LyricTimeMap,
    pub(super) drop_shift_sec: f64,
    pub(super) active_offset_sec: f64,
    clock_anchor_sec: f64,
    clock_anchor_instant: Instant,
    playback_rate: f64,
    last_plain_emit: Instant,
    frames_scratch: Vec<VocalFrame>,
    pub(super) silence_scratch: Vec<f32>,
}

impl ActiveDspRuntime {
    pub(super) fn new(session: DspTrackSession) -> Self {
        let now = Instant::now();
        let initial_offset_sec = if session.initial_offset_sec.is_finite() {
            session.initial_offset_sec
        } else {
            0.0
        };
        let playback_rate = if session.playback_rate.is_finite() && session.playback_rate > 0.05 {
            session.playback_rate.clamp(0.25, 4.0)
        } else {
            1.0
        };

        let lyric_rate = LyricTimeMap::sanitize_lyric_rate(session.lyric_rate);
        let mut session_time_map = LyricTimeMap {
            offset_ms: (initial_offset_sec * 1000.0).round() as i32,
            lyric_rate,
            anchors: session.anchors.clone(),
            ..Default::default()
        };
        session_time_map.auto_synced = true;
        let anchor_t = session.media_anchor_sec.max(0.0);
        let drop_shift_sec = compute_drop_shift_at(&session_time_map, anchor_t);
        let active_offset_sec = initial_offset_sec + drop_shift_sec;

        let aligner = match session.mode {
            DspSessionMode::LiveAlignOnly | DspSessionMode::LiveAlignAndLearn => {
                let tpl = VocalMaskTemplate::from_lines(&session.lines, session.duration_sec);
                let first_line_start = session
                    .lines
                    .first()
                    .map(|l| l.start_time)
                    .unwrap_or(0.0);
                Some(
                    LiveDspAligner::new(
                        tpl,
                        first_line_start,
                        active_offset_sec,
                        session.start_in_mid_mode,
                    )
                    .with_lyric_rate(lyric_rate),
                )
            }
            DspSessionMode::PlainPace
            | DspSessionMode::WordLearnOnly
            | DspSessionMode::ProsodyOnly { .. } => None,
        };

        let plain_pacer = match session.mode {
            DspSessionMode::PlainPace => {
                let lyric_span = session
                    .lines
                    .last()
                    .map(|l| l.end_time)
                    .unwrap_or(session.duration_sec)
                    .max(10.0);
                let mut pacer = PlainVocalPacer::new(lyric_span, session.duration_sec.max(10.0));
                if session.media_anchor_sec > 1.5 {
                    pacer.reset_for_seek(session.media_anchor_sec);
                }
                Some(pacer)
            }
            DspSessionMode::LiveAlignOnly
            | DspSessionMode::LiveAlignAndLearn
            | DspSessionMode::WordLearnOnly
            | DspSessionMode::ProsodyOnly { .. } => None,
        };

        let word_learner = match session.mode {
            DspSessionMode::LiveAlignAndLearn | DspSessionMode::WordLearnOnly => {
                Some(SyllableWordLearner::new(
                    session.lines.clone(),
                    session.words_per_line.clone(),
                    &session.learned_confidences,
                ))
            }
            DspSessionMode::LiveAlignOnly
            | DspSessionMode::PlainPace
            | DspSessionMode::ProsodyOnly { .. } => None,
        };

        let speech = matches!(
            session.mode,
            DspSessionMode::ProsodyOnly { is_speech: true }
        );
        Self {
            seek_epoch: 0,
            clock_anchor_sec: anchor_t,
            clock_anchor_instant: now,
            playback_rate,
            monitor: Default::default(),
            session_time_map,
            drop_shift_sec,
            active_offset_sec,
            session,
            prosody: ProsodyTracker::new(speech),
            frontend: if speech {
                VocalFrontEnd::new_with_mode(CAPTURE_SAMPLE_RATE, true)
            } else {
                VocalFrontEnd::new(CAPTURE_SAMPLE_RATE)
            },
            aligner,
            pause_gate: VocalPauseGate::new(),
            plain_pacer,
            word_learner,
            audible_progress_sent: false,
            last_audible_progress_sec: 0.0,
            last_plain_emit: now - Duration::from_secs(1),
            frames_scratch: Vec::with_capacity(32),
            silence_scratch: Vec::new(),
        }
    }

    pub(super) fn current_media_t(&self) -> f64 {
        let elapsed = self.clock_anchor_instant.elapsed().as_secs_f64();
        let t = self.clock_anchor_sec + elapsed * self.playback_rate;
        if self.session.duration_sec > 5.0 {
            t.min(self.session.duration_sec)
        } else {
            t
        }
    }

    pub(super) fn sync_clock(
        &mut self,
        media_t: f64,
        playback_rate: f64,
        is_seek: bool,
        event_tx: &WakeSender<DspSyncEvent>,
    ) {
        if !media_t.is_finite() || media_t < 0.0 {
            return;
        }
        let est = self.current_media_t();
        if playback_rate.is_finite() && playback_rate > 0.05 {
            self.playback_rate = playback_rate.clamp(0.25, 4.0);
        }
        let large_jump = is_seek || (media_t - est).abs() > 0.75;
        if large_jump {
            self.monitor = Default::default();
            self.prosody.reset();
            self.frontend = VocalFrontEnd::new_with_mode(
                CAPTURE_SAMPLE_RATE,
                matches!(
                    self.session.mode,
                    DspSessionMode::ProsodyOnly { is_speech: true }
                ),
            );
            self.clock_anchor_sec = media_t;
            self.clock_anchor_instant = Instant::now();
            let base_off = self.session_time_map.offset_ms as f64 / 1000.0;
            self.drop_shift_sec = compute_drop_shift_at(&self.session_time_map, media_t);
            self.active_offset_sec = base_off + self.drop_shift_sec;
            if let Some(ref mut aln) = self.aligner {
                aln.reset_for_seek(self.active_offset_sec, media_t);
            }
            if let Some(ev) = self.pause_gate.reset_returning_release() {
                let _ = event_tx.send(DspSyncEvent::PauseGate {
                    track_gen: self.session.track_gen,
                    event: ev,
                });
            }
            if let Some(ref mut pacer) = self.plain_pacer {
                pacer.reset_for_seek(media_t);
            }
            if let Some(ref mut learner) = self.word_learner {
                learner.reset_active_line();
            }
        } else {
            // Suppress tiny <=120ms heartbeat jitter while correcting real stalls or small backward seeks
            self.clock_anchor_sec = if media_t < est && (est - media_t) <= 0.12 {
                est
            } else {
                media_t
            };
            self.clock_anchor_instant = Instant::now();
        }
    }

    pub(super) fn process_vocal_frame(&mut self, frame: VocalFrame, event_tx: &WakeSender<DspSyncEvent>) {
        let track_gen = self.session.track_gen;
        let hop_dt = scaled_hop_dt_sec(self.playback_rate);
        if let Some(ref mut pacer) = self.plain_pacer {
            let pos = pacer.update(frame, hop_dt);
            let now = Instant::now();
            if now.duration_since(self.last_plain_emit) >= Duration::from_millis(100) {
                self.last_plain_emit = now;
                let _ = event_tx.send(DspSyncEvent::PlainPos {
                    track_gen,
                    lyric_sec: pos,
                });
            }
            return;
        }

        if self.aligner.is_some() {
            let pending_update = self.aligner.as_mut().and_then(|aln| aln.push_frame(frame));
            if let Some(update) = pending_update {
                self.apply_aligner_lock_update(update, frame.media_t, event_tx);
            }

            // C2: Only allow VocalPauseGate to hold or emit session drop anchors AFTER alignment is confirmed
            // so MV instrumental intros never hijack +-30s IntroLock!
            if self.aligner.as_ref().is_some_and(LiveDspAligner::is_aligned) {
                let mapped_lyric_t = self.session_time_map.media_to_lyric(frame.media_t);
                let lyric_expects = self
                    .aligner
                    .as_ref()
                    .is_some_and(|aln| aln.template().expects_vocal_at(mapped_lyric_t));
                let next_idx = self
                    .session
                    .lines
                    .partition_point(|l| l.start_time <= mapped_lyric_t);
                let next_start = self.session.lines.get(next_idx).map(|l| l.start_time);

                if let Some(ev) =
                    self.pause_gate
                        .update(frame, mapped_lyric_t, lyric_expects, next_start)
                {
                    if let PauseGateEvent::Release {
                        drop_anchor: Some((ds, de, hl)),
                    } = ev
                    {
                        self.apply_drop_anchor_release(ds, de, hl);
                    }
                    let _ = event_tx.send(DspSyncEvent::PauseGate {
                        track_gen,
                        event: ev,
                    });
                }
            }
        }

        let can_learn = self.session.mode == DspSessionMode::WordLearnOnly
            || self
                .aligner
                .as_ref()
                .is_some_and(LiveDspAligner::is_aligned);
        if can_learn && !self.monitor.blocked {
            if let Some(ref mut learner) = self.word_learner {
                let mapped_lyric_t = self.session_time_map.media_to_lyric(frame.media_t);
                let pause_holding = self.pause_gate.active_hold_lyric_sec().is_some();
                if let Some(update) = learner.push_frame(frame, mapped_lyric_t, pause_holding) {
                    let _ = event_tx.send(DspSyncEvent::LineWordsLearned {
                        track_gen,
                        seek_epoch: self.seek_epoch,
                        update,
                        audible_sec: learner.audible_sec(),
                    });
                }
                let cur_audible = learner.audible_sec();
                let crossed_min =
                    !self.audible_progress_sent && cur_audible >= DSP_WORD_CACHE_MIN_AUDIBLE_SEC;
                let periodic_due =
                    cur_audible - self.last_audible_progress_sec >= DSP_AUDIBLE_PROGRESS_INTERVAL_SEC;
                if crossed_min || periodic_due {
                    if cur_audible >= DSP_WORD_CACHE_MIN_AUDIBLE_SEC {
                        self.audible_progress_sent = true;
                    }
                    self.last_audible_progress_sec = cur_audible;
                    let _ = event_tx.send(DspSyncEvent::AudibleProgress {
                        track_gen,
                        audible_sec: cur_audible,
                    });
                }
            }
        }
    }

    pub(super) fn apply_aligner_lock_update(
        &mut self,
        mut update: DspLockUpdate,
        at_media_t: f64,
        event_tx: &WakeSender<DspSyncEvent>,
    ) {
        let prev_eff = self.active_offset_sec;
        let delta = (update.offset_sec - prev_eff).abs();
        self.drop_shift_sec = compute_drop_shift_at(&self.session_time_map, at_media_t);
        let new_base_offset_sec = (update.offset_sec - self.drop_shift_sec).clamp(-60.0, 60.0);
        self.active_offset_sec = new_base_offset_sec + self.drop_shift_sec;
        self.session_time_map.offset_ms = (new_base_offset_sec * 1000.0).round() as i32;
        update.offset_sec = new_base_offset_sec;
        if delta > 0.15 {
            if let Some(ev) = self.pause_gate.reset_returning_release() {
                let _ = event_tx.send(DspSyncEvent::PauseGate {
                    track_gen: self.session.track_gen,
                    event: ev,
                });
            }
            if let Some(ref mut learner) = self.word_learner {
                learner.reset_active_line();
            }
        }
        self.monitor = Default::default();
        let _ = event_tx.send(DspSyncEvent::LockUpdated {
            track_gen: self.session.track_gen,
            update,
        });
    }

    pub(super) fn apply_drop_anchor_release(&mut self, ds: f64, de: f64, hl: f64) {
        self.session_time_map.add_session_drop_anchor_pair(ds, de, hl);
        let rate = LyricTimeMap::sanitize_lyric_rate(self.session_time_map.lyric_rate);
        let base_off = self.session_time_map.offset_ms as f64 / 1000.0;
        let post_drop_eff = hl - de * rate;
        self.drop_shift_sec = post_drop_eff - base_off;
        self.active_offset_sec = post_drop_eff;
        if let Some(ref mut aln) = self.aligner {
            aln.reset_for_seek(self.active_offset_sec, de);
        }
        if let Some(ref mut learner) = self.word_learner {
            learner.reset_active_line();
        }
        self.monitor = Default::default();
    }

    pub(super) fn step_frame(&mut self, frame: VocalFrame, event_tx: &WakeSender<DspSyncEvent>) {
        if self.aligner.as_ref().is_none_or(LiveDspAligner::is_aligned) {
            if let Some(delta) =
                self.monitor
                    .push(frame, &self.session_time_map, &self.session.monitor_spans)
            {
                let _ = event_tx.send(DspSyncEvent::DriftWarning {
                    track_gen: self.session.track_gen,
                    delta,
                });
            }
        }
        if !matches!(self.session.mode, DspSessionMode::ProsodyOnly { .. }) {
            self.process_vocal_frame(frame, event_tx);
        }
    }

    pub(super) fn process_pcm_chunk(
        &mut self,
        interleaved: &[f32],
        prosody_slot: &AtomicU64,
        event_tx: &WakeSender<DspSyncEvent>,
    ) {
        // Subtract ~30ms capture latency to align features cleanly with playback clock
        let end_media_t = (self.current_media_t() - 0.03).max(0.0);
        let mut frames = std::mem::take(&mut self.frames_scratch);
        frames.clear();
        self.frontend
            .push_stereo_interleaved(interleaved, end_media_t, &mut frames);

        let mut latest = None;
        for &frame in &frames {
            latest = Some(self.prosody.update(frame));
            self.step_frame(frame, event_tx);
        }
        if let Some(p) = latest {
            store_prosody(prosody_slot, p);
        }
        self.frames_scratch = frames;
    }
}
