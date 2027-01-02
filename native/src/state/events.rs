use super::*;

impl AppState {
    pub(super) fn process_incoming_events(&mut self) -> Vec<WindowAction> {
        let mut actions = Vec::new();
        self.drain_notices();

        self.drain_update_events();
        self.drain_diagnostics_requests();
        self.drain_control_requests(&mut actions);
        self.drain_lyrics_ready();
        self.drain_extension_packets();
        self.drain_smtc_events();
        self.drain_alignment(&mut actions);
        // Resolve queued transport/source changes before accepting background timing.
        self.drain_dsp_events();
        actions
    }

    fn drain_notices(&mut self) {
        while let Ok(notice) = self.notice_rx.try_recv() {
            self.show_toast(notice);
        }
    }

    fn drain_dsp_events(&mut self) {
        // Strictly guard by `track_gen` & active state; never wake pacer while hidden/paused
        while let Ok(ev) = self.dsp_rx.try_recv() {
            let has_active = !self.dsp.active_session_key.is_empty();
            match ev {
                DspSyncEvent::DriftWarning { track_gen, delta } => {
                    if !should_accept_dsp_event(self.cfg.auto_sync_with_audio, has_active, self.dsp.track_gen, track_gen)
                        || self.track.drift_warning.is_some() || self.track.current_time_map.is_user_customized() {
                        continue;
                    }
                    self.track.drift_warning = Some((Instant::now(), delta));
                    self.track.sync_status_badge = format!("⚠ Có thể lệch {:.1}s · Tạm dừng học từ", delta.abs());
                    self.reset_dsp_word_cache_state();
                    if self.cfg.auto_sync_with_cc && self.track.ref_cc.is_some() {
                        self.track.last_auto_aligned_key.clear();
                        self.reconcile_lyrics_and_cc(false);
                    }
                }
                DspSyncEvent::StateChanged { track_gen, state } => {
                    if state == AudioCaptureState::Idle {
                        if !has_active || track_gen == self.dsp.track_gen {
                            self.dsp.capture_state = AudioCaptureState::Idle;
                            self.update_dsp_status_badge();
                        }
                    } else if should_accept_dsp_event(
                        self.cfg.auto_sync_with_audio,
                        has_active,
                        self.dsp.track_gen,
                        track_gen,
                    ) {
                        self.dsp.capture_state = state;
                        self.update_dsp_status_badge();
                    }
                }
                DspSyncEvent::LockUpdated { track_gen, update } => {
                    if !should_accept_dsp_event(
                        self.cfg.auto_sync_with_audio,
                        has_active,
                        self.dsp.track_gen,
                        track_gen,
                    ) || self.track.has_manual_override
                        || self.track.current_time_map.is_user_customized()
                        || self.track.current_time_map.effective_auto_sync_source()
                            == AutoSyncSource::YoutubeCc
                    {
                        continue;
                    }
                    let old_off_sec = self.track.current_time_map.offset_ms as f64 / 1000.0;
                    let new_off_ms = (update.offset_sec * 1000.0)
                        .round()
                        .clamp(MIN_OFFSET_MS as f64, MAX_OFFSET_MS as f64)
                        as i32;
                    let new_off_sec = new_off_ms as f64 / 1000.0;
                    let delta_sec = new_off_sec - old_off_sec;

                    if delta_sec.abs() <= 1.2 && delta_sec.abs() > 0.01 {
                        self.dsp.visual_offset_bias_sec = -delta_sec;
                    } else {
                        self.dsp.visual_offset_bias_sec = 0.0;
                    }
                    apply_dsp_offset_preserving_session_drops(
                        &mut self.track.current_time_map,
                        &mut self.dsp.session_time_map,
                        new_off_ms,
                    );
                    self.track.current_offset_ms = new_off_ms;
                    self.track.drift_warning = None;
                    self.dsp.pause_hold_sec = None;
                    self.dsp.last_lock_kind = Some(update.kind);
                    self.persist_current_time_map();
                    self.update_dsp_status_badge();
                    logger::log_info(&format!(
                        "Audio DSP {:?}: offset={:+.2}s (conf={:.2})",
                        update.kind, new_off_sec, update.confidence
                    ));
                }
                DspSyncEvent::PauseGate { track_gen, event } => {
                    if !should_accept_dsp_event(
                        self.cfg.auto_sync_with_audio,
                        has_active,
                        self.dsp.track_gen,
                        track_gen,
                    ) || self.active_candidate_is_plain()
                    {
                        continue;
                    }
                    match event {
                        PauseGateEvent::HoldAt { lyric_sec } => {
                            self.dsp.pause_hold_sec = Some(lyric_sec);
                        }
                        PauseGateEvent::Release { drop_anchor } => {
                            self.dsp.pause_hold_sec = None;
                            if let Some((drop_start, drop_end, hold_lyric)) = drop_anchor {
                                let sess_map = self
                                    .dsp
                                    .session_time_map
                                    .get_or_insert_with(|| self.track.current_time_map.clone());
                                sess_map.add_session_drop_anchor_pair(
                                    drop_start, drop_end, hold_lyric,
                                );
                            }
                        }
                    }
                }
                DspSyncEvent::PlainPos {
                    track_gen,
                    lyric_sec,
                } => {
                    if should_accept_dsp_event(
                        self.cfg.auto_sync_with_audio,
                        has_active,
                        self.dsp.track_gen,
                        track_gen,
                    ) && self.active_candidate_is_plain()
                    {
                        self.dsp.plain_pos = Some(lyric_sec);
                    }
                }
                DspSyncEvent::LineWordsLearned {
                    track_gen,
                    seek_epoch,
                    update,
                    audible_sec,
                } => {
                    if !should_accept_word_event(
                        self.cfg.auto_sync_with_audio, has_active, self.dsp.track_gen, track_gen, self.dsp.seek_epoch, seek_epoch,
                    )
                        || self.dsp.word_cache_complete
                        || self.dsp.word_cache_key.is_empty()
                        || !self.active_candidate_can_learn_words()
                        || self.dsp.pause_hold_sec.is_some()
                        || !self.track.lines.get(update.line_idx).is_some_and(|line| eligible_word_line(line, &self.track.bubbles) && self.effective_lyric_time() >= line.end_time)
                    {
                        continue;
                    }
                    record_worker_audible_progress(&mut self.dsp.worker_audible_sec, audible_sec);
                    if !(0.62..=1.0).contains(&update.timing.confidence) || update.timing.words.is_empty() {
                        continue;
                    }
                    self.remember_source_word_timings(update.line_idx);
                    let updated_lines = apply_learned_line_to_lyrics(
                        &self.track.lines,
                        &mut self.track.bubbles,
                        &update,
                    );
                    if record_learned_line_update(
                        &updated_lines,
                        &update,
                        &mut self.dsp.applied_word_timings,
                        &mut self.dsp.learned_confidences,
                        &mut self.dsp.session_learned_words,
                    ) {
                        self.update_dsp_status_badge();
                    }
                }
                DspSyncEvent::AudibleProgress {
                    track_gen,
                    audible_sec,
                } => {
                    if should_accept_dsp_event(
                        self.cfg.auto_sync_with_audio,
                        has_active,
                        self.dsp.track_gen,
                        track_gen,
                    ) {
                        record_worker_audible_progress(
                            &mut self.dsp.worker_audible_sec,
                            audible_sec,
                        );
                    }
                }
            }
        }
    }

    fn drain_update_events(&mut self) {
        while let Ok(ev) = self.update_rx.try_recv() {
            match ev {
                UpdateEvent::CheckDone(res) => {
                    if let Some(toast) = self.updater.apply_check_done(res) {
                        self.show_toast(toast);
                    }
                }
            }
        }
    }

    fn drain_diagnostics_requests(&mut self) {
        while let Ok(reply) = self.diag_rx.try_recv() {
            let _ = reply.send(self.build_diagnostics());
        }
    }

    fn drain_control_requests(&mut self, actions: &mut Vec<WindowAction>) {
        while let Ok(req) = self.control_rx.try_recv() {
            if let Some(patch) = req.patch {
                actions.extend(self.apply_remote_control(patch));
            }
            let _ = req.reply.send(self.build_remote_state());
        }
    }

    fn drain_lyrics_ready(&mut self) {
        while let Ok(msg) = self.lyrics_rx.try_recv() {
            if msg.lookup_token != self.track.lookup_token || self.source.showcase_active {
                continue;
            }
            self.track.lookup_in_flight = false;
            self.track.active_lookup_handle = None;
            let outcome = msg.outcome;
            self.track.resolved_title = outcome.resolved_title;
            self.track.resolved_artist = outcome.resolved_artist;
            self.track.resolved_source = outcome.resolved_source;
            self.track.resolved_iso_lang = outcome.resolved_iso_lang;

            if !self.track.resolved_iso_lang.is_empty() && !self.source.last_ext_video_id.is_empty()
            {
                self.set_preferred_cc_lang(
                    &self.source.last_ext_video_id,
                    &self.track.resolved_iso_lang,
                );
            }

            if let Some(m) = outcome.matched {
                let fmt = if m.is_plain {
                    LyricFormat::Plain
                } else {
                    m.format
                };
                let dur_hint = if self.clock.duration > 5.0 {
                    self.clock.duration
                } else {
                    m.duration
                };
                let synced =
                    parse_any_lyrics(&m.raw_lrc, fmt, m.secondary_lrc.as_deref(), dur_hint);
                // Always replace YT CC / Live CC / empty display with real online lyrics;
                // if already displaying online lyrics, replace if new lyrics are synced or longer.
                let should_adopt = !self.track.has_online_lyrics
                    || self.source.ext_has_captions
                    || self.track.is_live_wall_mode
                    || self.track.bubbles.is_empty()
                    || !m.is_plain
                    || synced.lines.len() >= self.track.lines.len();

                if should_adopt && !synced.bubbles.is_empty() {
                    self.flush_dsp_word_cache();
                    self.reset_dsp_word_cache_state();
                    let pool = if outcome.candidates.is_empty() {
                        vec![m.clone()]
                    } else {
                        outcome.candidates
                    };
                    self.alignment.invalidate();
                    self.reset_audio_dsp_session();
                    if reset_time_map_if_source_matches(&mut self.track.current_time_map, AutoSyncSource::YoutubeCc) {
                        self.track.current_offset_ms = 0;
                        self.track.sync_status_badge.clear();
                    }
                    self.track.drift_warning = None;
                    self.track.cc_sources.clear();
                    self.track.plain_upgraded_by_cc = false;
                    self.track.candidate_pool = pool;
                    self.track.candidate_cc_scores = vec![None; self.track.candidate_pool.len()];
                    self.track.active_candidate_idx = 0;
                    self.track.user_picked_candidate = false;
                    self.track.pending_provider_sync_hint = outcome.auto_sync_hint;
                    self.track.last_auto_aligned_key.clear();

                    self.track.pending_fallback_cc = None;
                    self.source.ext_has_captions = false;
                    self.track.is_live_wall_mode = false;
                    self.track.has_online_lyrics = true;
                    // NOTE: Do NOT call `set_active_caption_video` here! Let content.js still deliver
                    // YouTube CC / Auto-ASR once per video so `reconcile_lyrics_and_cc` can verify text & align timing!
                    self.track.has_manual_override = m.provider == "override";
                    self.track.is_reference_fallback = m.is_reference_fallback;
                    self.track.reference_orig_duration =
                        m.matched_duration.or(outcome.studio_duration_hint);
                    self.track.matched_title = m.matched_title.clone();
                    self.track.matched_artist = m.matched_artist.clone();
                    self.track.bubbles = synced.bubbles;
                    self.track.lines = synced.lines;
                    self.renderer.clear_word_cache();
                    self.track.source_badge =
                        format_display_badge(&m, self.track.has_manual_override, false);
                    self.track.status_hint.clear();

                    let pending = self.reconcile_lyrics_and_cc(false);
                    if !pending {
                        self.apply_dsp_word_cache_if_eligible();
                    }
                }
            } else {
                // Online search found no synced/plain lyrics: release CC suppression so YouTube CC works immediately!
                self.track.suppress_cc_for_video.clear();
                self.track.matched_title.clear();
                self.track.matched_artist.clear();
                if !self.maybe_activate_user_cc_fallback() && !self.source.ext_has_captions {
                    self.track.status_hint = self.not_found_status_hint();
                }
            }
            self.ensure_pacer();
        }
    }

    fn drain_extension_packets(&mut self) {
        let mut ext_packets = Vec::new();
        while let Ok(pkt) = self.ext_rx.try_recv() {
            ext_packets.push(pkt);
        }
        for request in ext_packets {
            // Do not apply transport changes from already timed-out HTTP requests.
            if request.reply.is_closed() {
                continue;
            }
            let accepted = self.apply_extension_packet(request.packet);
            let _ = request.reply.send(accepted);
        }
    }

    fn apply_extension_packet(&mut self, pkt: ExtensionMediaPacket) -> Option<bool> {
        if self.source.showcase_active {
            let is_new_real_play = !pkt.is_stopped
                && !pkt.is_ad
                && pkt.is_playing
                && !pkt.video_id.is_empty()
                && (self.source.showcase_prev_video_id.is_empty()
                    || pkt.video_id != self.source.showcase_prev_video_id);
            if is_new_real_play {
                self.source.showcase_active = false;
                self.source.showcase_prev_video_id.clear();
                self.source.showcase_prev_sig.clear();
                self.source.last_ext_video_id.clear();
                self.track.sig.clear();
                self.show_toast("Đã tự tắt Chạy thử · Đang bắt nhạc thật");
            } else {
                return None;
            }
        }

        if pkt.is_stopped {
            if !self.source.ext_driving {
                return None;
            }
            let matches_active = pkt.tab_id.is_none()
                || self.source.active_ext_tab_id.is_none()
                || pkt.tab_id == self.source.active_ext_tab_id;
            if matches_active {
                self.source.active_ext_tab_id = None;
                self.source.active_ext_playing_at = None;
                self.source.ext_driving = false;
                self.source.last_ext_update = None;
                if let Some(smtc_snap) = self
                    .source
                    .latest_smtc_snapshot
                    .clone()
                    .filter(|s| s.is_playing && !s.is_stopped)
                {
                    self.apply_smtc_snapshot(smtc_snap);
                } else {
                    self.clear_stopped_playback();
                }
            }
            return None;
        }

        if pkt.video_id.is_empty() || should_ignore_inactive_extension(&self.source, &pkt) {
            return None;
        }
        if let Some(tid) = pkt.tab_id {
            if pkt.is_playing && !pkt.is_ad {
                self.source.active_ext_tab_id = Some(tid);
                self.source.active_ext_playing_at = Some(Instant::now());
            } else if self.source.active_ext_tab_id.is_some_and(|active| active != tid)
                && (self
                    .source
                    .active_ext_playing_at
                    .is_some_and(|t| t.elapsed() < Duration::from_millis(3000))
                    || self
                        .source
                        .last_ext_update
                        .is_some_and(|t| t.elapsed() < Duration::from_millis(EXT_WATCHDOG_MS)))
            {
                return None;
            }
        }
        self.source.active_ext_tab_id = pkt.tab_id;
        self.source.last_ext_update = Some(Instant::now());
        self.source.ext_driving = true;
        self.source.playback_stopped = false;

        let Some(exited_ad) = self.handle_ext_ad_state(&pkt) else {
            return Some(false);
        };
        let need_meta = self.source.last_ext_video_id != pkt.video_id
            && pkt.description.is_none() && pkt.music_attribution.is_none()
            && pkt.music_attributions.is_empty() && pkt.keywords.is_empty()
            && pkt.video_category.is_none();
        self.handle_ext_track_or_meta_change(&pkt, exited_ad);
        let prev_cc_user = self.source.ext_cc_user_enabled;
        self.source.ext_cc_user_enabled = pkt.cc_user_enabled;
        self.handle_ext_captions(&pkt, prev_cc_user);
        self.ensure_pacer();
        Some(need_meta)
    }

    fn handle_ext_ad_state(&mut self, pkt: &ExtensionMediaPacket) -> Option<bool> {
        if pkt.is_ad {
            self.source.was_in_ad = true;
            self.clock.set_playing(false);
            self.track.status_hint = "Đang phát quảng cáo YouTube...".to_string();
            self.ensure_pacer();
            return None;
        }
        let exited_ad = self.source.was_in_ad;
        if exited_ad {
            self.source.was_in_ad = false;
            if self.track.status_hint.contains("quảng cáo") {
                self.track.status_hint.clear();
            }
        }
        Some(exited_ad)
    }

    fn handle_ext_track_or_meta_change(&mut self, pkt: &ExtensionMediaPacket, exited_ad: bool) {
        let video_changed =
            !pkt.video_id.is_empty() && pkt.video_id != self.source.last_ext_video_id;
        self.source.browser_bg_protected = false;
        self.source.browser_bg_protected_sig.clear();
        self.source.browser_bg_protected_title.clear();

        // Always run identity check even if the stale previous title had a manual `.lrc` override!
        let meta_upgrade = if !video_changed {
            let up = classify_ext_meta_upgrade(
                &self.track.title,
                &self.track.ctx,
                pkt,
                self.track.has_online_lyrics,
                &self.track.resolved_source,
            );
            if self.track.has_manual_override && up != ExtMetaUpgrade::IdentityChanged {
                ExtMetaUpgrade::None
            } else {
                up
            }
        } else {
            ExtMetaUpgrade::None
        };

        if video_changed {
            self.cancel_active_lookup();
            self.reset_track_lyric_state(true);
            self.source.last_ext_video_id = pkt.video_id.clone();
            self.set_active_caption_video("");
            self.source.ext_has_captions = false;
            self.source.ext_cc_user_enabled = pkt.cc_user_enabled;
            self.track.cc_fetch_state = pkt.cc_fetch_state.clone().unwrap_or_default();
            self.track.title = pkt.title.clone();
            self.track.artist = pkt.artist.clone();
            self.track.sig = track_signature(&pkt.title, &pkt.artist);
            self.track.current_version_kind = classify_version_kind(&detect_version_tags(
                &format!("{} {}", pkt.title, pkt.artist),
            ));
            self.track.has_manual_override =
                has_manual_override_for(&pkt.video_id, &self.track.sig, pkt.duration);
            if self.track.has_manual_override {
                self.set_active_caption_video(&pkt.video_id);
            }
            self.track.current_time_map =
                self.cfg
                    .get_track_time_map_for(&pkt.video_id, &self.track.sig, pkt.duration);
            self.track.current_offset_ms = self.track.current_time_map.offset_ms;
            if let Some(ref site) = pkt.source_site {
                if !site.is_empty() {
                    self.track.source_badge = site.clone();
                }
            }
            self.clock
                .reset(pkt.position, pkt.is_playing, pkt.duration, pkt.playback_rate);
            if pkt.is_playing {
                if let Some(ts) = sanitize_client_timestamp_ms(pkt.captured_at_ms) {
                    self.clock.sync_position(pkt.position, Some(ts), true);
                }
            }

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
                video_category: pkt.video_category.clone(),
                manual_override: self.cfg.get_track_query_override(&ov_key),
            };
            self.track.ctx = ctx.clone();

            let will_use_cc_immediately = !self.track.has_manual_override
                && pkt.captions.as_ref().is_some_and(|c| !c.is_empty())
                && decide_cc_policy(
                    pkt.cc_user_enabled,
                    pkt.cc_is_asr,
                    looks_like_music_video(pkt, &ctx),
                ) == CcPolicyDecision::ApplyImmediately;

            if (self.track.has_manual_override || !will_use_cc_immediately)
                && !pkt.title.is_empty()
            {
                self.trigger_async_lyrics_lookup(ctx, false);
            }
        } else {
            let prev_dur = self.clock.duration;
            let mut dur_triggered_lookup = false;
            if pkt.duration > 5.0 {
                self.clock.duration = pkt.duration;
                let video_id = self.source.last_ext_video_id.clone();
                if did_duration_become_known(prev_dur, pkt.duration)
                    && self.on_duration_became_known(&video_id, pkt.duration)
                {
                    if self.track.has_manual_override && !self.source.last_ext_video_id.is_empty() {
                        self.set_active_caption_video(&self.source.last_ext_video_id);
                    }
                    dur_triggered_lookup = true;
                }
            }
            if let Some(ref st) = pkt.cc_fetch_state {
                if !st.is_empty() && *st != self.track.cc_fetch_state {
                    self.track.cc_fetch_state = st.clone();
                    if self.track.has_online_lyrics && self.track.ref_cc.is_none() {
                        self.track.last_auto_aligned_key.clear();
                        self.reconcile_lyrics_and_cc(false);
                    }
                }
            }
            let prev_rate = self.clock.playback_rate();
            self.clock.set_playback_rate(pkt.playback_rate);
            let rate_changed = (self.clock.playback_rate() - prev_rate).abs() > 0.01;
            self.clock.set_playing(pkt.is_playing);
            let prev_clock_t = self.clock.current_time();
            self.clock.sync_position(
                pkt.position,
                sanitize_client_timestamp_ms(pkt.captured_at_ms),
                exited_ad || pkt.force_snap,
            );
            let jumped = exited_ad
                || pkt.force_snap
                || (self.clock.current_time() - prev_clock_t).abs() > 1.0;
            if jumped && !self.dsp.active_session_key.is_empty() {
                self.dsp.pause_hold_sec = None;
                self.renderer.reset_prosody();
                self.dsp.seek_epoch = self.dsp.seek_epoch.wrapping_add(1);
                self.audio_ctrl.sync_clock(
                    self.dsp.track_gen,
                    self.dsp.seek_epoch,
                    self.clock.current_time(),
                    self.clock.playback_rate(),
                    true,
                );
            } else if rate_changed && !self.dsp.active_session_key.is_empty() {
                self.dsp.last_clock_sync = Instant::now();
                self.audio_ctrl.sync_clock(
                    self.dsp.track_gen,
                    self.dsp.seek_epoch,
                    self.clock.current_time(),
                    self.clock.playback_rate(),
                    false,
                );
            }

            if !pkt.title.trim().is_empty() && pkt.title != self.track.title {
                self.track.title = pkt.title.clone();
                self.track.artist = pkt.artist.clone();
                self.track.sig = track_signature(&pkt.title, &pkt.artist);
                self.track.ctx.title = pkt.title.clone();
                self.track.ctx.artist = pkt.artist.clone();
                self.track.current_version_kind = classify_version_kind(&detect_version_tags(
                    &format!("{} {}", pkt.title, pkt.artist),
                ));
            }
            if pkt.description.as_ref().is_some_and(|d| !d.trim().is_empty()) {
                self.track.ctx.description = pkt.description.clone();
            }
            if !pkt.keywords.is_empty() {
                self.track.ctx.keywords = pkt.keywords.clone();
            }
            if pkt.music_attribution.is_some() {
                self.track.ctx.music_attribution = pkt.music_attribution.clone();
            }
            if !pkt.music_attributions.is_empty() {
                self.track.ctx.music_attributions = pkt.music_attributions.clone();
            }
            if pkt.video_category.is_some() {
                self.track.ctx.video_category = pkt.video_category.clone();
            }
            if pkt.duration > 5.0 {
                self.track.ctx.duration = pkt.duration;
            }
            self.track.ctx.current_position = pkt.position;
            if meta_upgrade != ExtMetaUpgrade::None && !self.track.ctx.title.is_empty() {
                if meta_upgrade == ExtMetaUpgrade::IdentityChanged {
                    self.reset_track_lyric_state(false);
                    self.source.ext_has_captions = false;
                    self.track.has_manual_override = has_manual_override_for(
                        &self.source.last_ext_video_id,
                        &self.track.sig,
                        self.clock.duration,
                    );
                    self.track.current_time_map = self.cfg.get_track_time_map_for(
                        &self.source.last_ext_video_id,
                        &self.track.sig,
                        self.clock.duration,
                    );
                    self.track.current_offset_ms = self.track.current_time_map.offset_ms;
                }
                let ctx = self.track.ctx.clone();
                self.trigger_async_lyrics_lookup(ctx, true);
            } else if dur_triggered_lookup && !self.track.ctx.title.is_empty() {
                let ctx = self.track.ctx.clone();
                self.trigger_async_lyrics_lookup(ctx, false);
            }
        }
    }

    fn handle_ext_captions(&mut self, pkt: &ExtensionMediaPacket, prev_cc_user: bool) {
        if !self.track.has_manual_override {
            if let Some(ref cues) = pkt.captions {
                if !cues.is_empty() {
                    // 1. ALWAYS store YouTube CC (Manual CC & Auto-ASR) as hidden timing/verification reference
                    let upgraded = should_replace_ref_cc(
                        self.track.ref_cc.as_ref(),
                        &pkt.video_id,
                        pkt.cc_is_asr,
                        pkt.captions_lang.as_deref(),
                        cues,
                    );
                    if upgraded {
                        self.track.drift_warning = None;
                        self.track.ref_cc = Some(ReferenceCc {
                            video_id: pkt.video_id.clone(),
                            cues: cues.clone(),
                            lang: pkt.captions_lang.clone(),
                            is_asr: pkt.cc_is_asr,
                        });
                        self.track.cc_fetch_state = "ok".to_string();
                        self.set_active_caption_video(&pkt.video_id);
                        self.track.last_auto_aligned_key.clear();
                        self.track.candidate_cc_scores.clear();
                        if self.track.has_online_lyrics {
                            self.reconcile_lyrics_and_cc(false);
                        }
                    }

                    // 2. Display policy: online lyrics win if loaded; user-enabled CC displays cleanly as fallback
                    let is_music = looks_like_music_video(pkt, &self.track.ctx);
                    let cc_suppressed = self.track.has_online_lyrics
                        || self.track.suppress_cc_for_video == pkt.video_id;
                    if !cc_suppressed {
                        let lang_ok = pkt.cc_user_enabled
                            || cc_lang_matches_expected(
                                pkt.captions_lang.as_deref(),
                                &self.track.resolved_iso_lang,
                            );
                        match decide_cc_policy(pkt.cc_user_enabled, pkt.cc_is_asr, is_music) {
                            CcPolicyDecision::ApplyImmediately if lang_ok => {
                                self.track.pending_fallback_cc = None;
                                self.apply_youtube_captions(
                                    &pkt.video_id,
                                    cues,
                                    pkt.captions_lang.as_deref(),
                                    true,
                                );
                            }
                            CcPolicyDecision::BufferAsFallback if lang_ok => {
                                if should_apply_fallback_cc_immediately(
                                    self.track.bubbles.is_empty(),
                                    self.source.ext_has_captions,
                                    self.track.has_online_lyrics,
                                    self.track.lookup_in_flight,
                                ) {
                                    self.track.pending_fallback_cc = None;
                                    if self.apply_youtube_captions(
                                        &pkt.video_id,
                                        cues,
                                        pkt.captions_lang.as_deref(),
                                        false,
                                    ) && pkt.cc_is_asr
                                    {
                                        self.track.source_badge = match pkt.captions_lang.as_deref()
                                        {
                                            Some(l) if !l.is_empty() => {
                                                format!("YouTube CC (Auto · {l})")
                                            }
                                            _ => "YouTube CC (Auto)".to_string(),
                                        };
                                    }
                                } else {
                                    self.track.pending_fallback_cc =
                                        Some((cues.clone(), pkt.captions_lang.clone()));
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }

            if self.track.has_online_lyrics && pkt.cc_user_enabled && !prev_cc_user
                && self.track.ref_cc.is_some() && self.track.current_time_map.effective_auto_sync_source()!=AutoSyncSource::YoutubeCc {
                self.track.last_auto_aligned_key.clear();
                self.reconcile_lyrics_and_cc(false);
            }

            // 3. Live YouTube [CC] button toggle synchronization
            if !self.track.has_online_lyrics {
                if pkt.cc_user_enabled
                    && !self.track.lookup_in_flight
                    && !self.source.ext_has_captions
                    && self.track.suppress_cc_for_video != pkt.video_id
                {
                    self.maybe_activate_user_cc_fallback();
                } else if !pkt.cc_user_enabled
                    && prev_cc_user
                    && (self.source.ext_has_captions || self.track.is_live_wall_mode)
                {
                    self.source.ext_has_captions = false;
                    self.track.is_live_wall_mode = false;
                    self.track.bubbles.clear();
                    self.track.lines.clear();
                    self.track.last_live_caption.clear();
                    self.renderer.clear_word_cache();
                    self.track.source_badge = pkt
                        .source_site
                        .clone()
                        .unwrap_or_else(|| "YouTube".to_string());
                    self.track.status_hint = self.not_found_status_hint();
                }
            }
        }

        // Live DOM CC fallback ONLY when we have NO online lyrics, NO full timed captions,
        // NO manual override, NOT suppressed, and either non-music OR lookup finished while user has [CC] ON!
        let allow_live_dom_cc = !self.track.has_online_lyrics
            && !self.source.ext_has_captions
            && !self.track.has_manual_override
            && self.track.suppress_cc_for_video != pkt.video_id
            && (!looks_like_music_video(pkt, &self.track.ctx)
                || (!self.track.lookup_in_flight && pkt.cc_user_enabled));
        if allow_live_dom_cc {
            if let Some(ref live_txt) = pkt.live_caption_text {
                let clean = live_txt.trim();
                if !clean.is_empty() && clean != self.track.last_live_caption {
                    let words =
                        extract_new_live_caption_words(&self.track.last_live_caption, clean);
                    self.track.last_live_caption = clean.to_string();
                    if !words.is_empty() {
                        if !self.track.is_live_wall_mode {
                            self.track.bubbles.clear();
                            self.track.lines.clear();
                            self.renderer.clear_word_cache();
                            self.track.is_live_wall_mode = true;
                            self.track.source_badge = "YouTube CC Live".to_string();
                            self.track.status_hint.clear();
                        }
                        let now_sec = self.start_instant.elapsed().as_secs_f64();
                        let w_count = words.len();
                        let line_idx = self.track.live_seq as usize;
                        let last_spawn = self
                            .track
                            .bubbles
                            .last()
                            .and_then(|b| b.spawn_wall_sec)
                            .unwrap_or(now_sec - 0.20);
                        let base_spawn = (last_spawn + 0.18).clamp(now_sec, now_sec + 0.75);
                        let step = if w_count > 6 { 0.16 } else { 0.19 };
                        for (i, w_text) in words.into_iter().enumerate() {
                            self.track.live_seq += 1;
                            let seq = self.track.live_seq;
                            let emphasis =
                                compute_word_emphasis(&w_text, 0.45, 0.45, i + 1 == w_count);
                            let raw_x = compute_organic_flow_x(seq as usize, emphasis);
                            let prev1 = self.track.bubbles.last().map(|b| b.flow_x);
                            let prev2 = self
                                .track
                                .bubbles
                                .len()
                                .checked_sub(2)
                                .map(|k| self.track.bubbles[k].flow_x);
                            let flow_x = stagger_flow_x(raw_x, prev1, prev2);
                            let spawn_t = base_spawn + i as f64 * step;
                            self.track.bubbles.push(LyricWordBubble {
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
                        if self.track.bubbles.len() > 48 {
                            let drop_n = self.track.bubbles.len() - 48;
                            self.track.bubbles.drain(0..drop_n);
                        }
                    }
                }
            }
        }
    }

    fn drain_smtc_events(&mut self) {
        // ALWAYS cache latest_smtc_snapshot so Stop/Playing state stays fresh!
        let mut smtc_packets = Vec::new();
        while let Ok(s) = self.smtc_rx.try_recv() {
            smtc_packets.push(s);
        }
        for snap in smtc_packets {
            self.source.latest_smtc_snapshot = Some(snap.clone());
            let snap_sig = track_signature(&snap.title, &snap.artist);
            if self.source.showcase_active {
                let is_new_smtc_play = snap.is_playing
                    && !snap.is_stopped
                    && !snap_sig.is_empty()
                    && (self.source.showcase_prev_sig.is_empty()
                        || snap_sig != self.source.showcase_prev_sig);
                if is_new_smtc_play {
                    self.source.showcase_active = false;
                    self.source.showcase_prev_video_id.clear();
                    self.source.showcase_prev_sig.clear();
                    self.track.sig.clear();
                    self.source.last_ext_video_id.clear();
                    self.show_toast("Đã tự tắt Chạy thử · Đang bắt nhạc thật");
                } else {
                    continue;
                }
            }
            let ext_is_fresh = self
                .source
                .last_ext_update
                .is_some_and(|t| t.elapsed() < Duration::from_millis(EXT_WATCHDOG_MS));
            // Browser SMTC may advertise the ad's own title as playing. While the extension
            // is keeping the real song alive, that snapshot must not replace its identity.
            if ext_is_fresh && self.source.was_in_ad && is_browser_smtc_app(&snap.source_app_id) {
                continue;
            }
            // Keep background-throttled browser tracklist (`yttrk:`) & ContentID lyrics protected
            // ONLY while SMTC is still playing the SAME track (never swallow Spotify Web / SoundCloud / Zing!).
            if self.source.browser_bg_protected {
                if should_keep_browser_bg_protection(
                    self.source.browser_bg_protected,
                    is_browser_smtc_app(&snap.source_app_id),
                    snap.is_playing,
                    snap.is_stopped,
                    self.source.last_ext_video_id.starts_with("yttrk:"),
                    &self.source.browser_bg_protected_sig,
                    &self.source.browser_bg_protected_title,
                    &snap_sig,
                    &snap.title,
                ) {
                    self.clock.set_playing(true);
                    self.clock.set_playback_rate(snap.playback_rate);
                    if !self.source.last_ext_video_id.starts_with("yttrk:")
                        && snap.last_updated_unix_ms > 0
                    {
                        self.clock.sync_position(
                            snap.position,
                            Some(snap.last_updated_unix_ms),
                            false,
                        );
                    }
                    continue;
                } else {
                    self.source.browser_bg_protected = false;
                    self.source.browser_bg_protected_sig.clear();
                    self.source.browser_bg_protected_title.clear();
                }
            }
            let allow_smtc = should_smtc_preempt_extension(
                ext_is_fresh,
                self.clock.is_playing,
                &self.track.sig,
                snap.is_playing,
                snap.is_stopped,
                &snap_sig,
            );
            if !allow_smtc {
                continue;
            }
            self.source.browser_bg_protected = false;
            self.source.ext_driving = false;
            self.source.last_ext_update = None;
            self.source.active_ext_tab_id = None;
            self.source.active_ext_playing_at = None;
            self.source.was_in_ad = false;
            self.apply_smtc_snapshot(snap);
        }
    }
}
