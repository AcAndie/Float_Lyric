use super::*;

impl AppState {
    pub(super) fn process_incoming_events(&mut self) -> Vec<WindowAction> {
        let mut actions = Vec::new();

        // 0. Drain startup/background warning notices (e.g. port bind conflict)
        while let Ok(notice) = self.notice_rx.try_recv() {
            self.show_toast(notice);
        }

        // 0.1. Drain Audio DSP events from `fl-audio` (strictly guard by `track_gen` & active state; never wake pacer while hidden/paused)
        while let Ok(ev) = self.dsp_rx.try_recv() {
            let has_active = !self.dsp_active_session_key.is_empty();
            match ev {
                DspSyncEvent::StateChanged { track_gen, state } => {
                    if state == AudioCaptureState::Idle {
                        if !has_active || track_gen == self.dsp_track_gen {
                            self.dsp_capture_state = AudioCaptureState::Idle;
                            self.update_dsp_status_badge();
                        }
                    } else if should_accept_dsp_event(
                        self.cfg.auto_sync_with_audio,
                        has_active,
                        self.dsp_track_gen,
                        track_gen,
                    ) {
                        self.dsp_capture_state = state;
                        self.update_dsp_status_badge();
                    }
                }
                DspSyncEvent::LockUpdated { track_gen, update } => {
                    if !should_accept_dsp_event(
                        self.cfg.auto_sync_with_audio,
                        has_active,
                        self.dsp_track_gen,
                        track_gen,
                    ) || self.has_manual_override
                        || self.current_time_map.is_user_customized()
                        || self.current_time_map.effective_auto_sync_source()
                            == AutoSyncSource::YoutubeCc
                    {
                        continue;
                    }
                    let old_off_sec = self.current_time_map.offset_ms as f64 / 1000.0;
                    let new_off_ms = (update.offset_sec * 1000.0)
                        .round()
                        .clamp(MIN_OFFSET_MS as f64, MAX_OFFSET_MS as f64)
                        as i32;
                    let new_off_sec = new_off_ms as f64 / 1000.0;
                    let delta_sec = new_off_sec - old_off_sec;

                    if delta_sec.abs() <= 1.2 && delta_sec.abs() > 0.01 {
                        self.dsp_visual_offset_bias_sec = -delta_sec;
                    } else {
                        self.dsp_visual_offset_bias_sec = 0.0;
                    }
                    apply_dsp_offset_preserving_session_drops(
                        &mut self.current_time_map,
                        &mut self.dsp_session_time_map,
                        new_off_ms,
                    );
                    self.current_offset_ms = new_off_ms;
                    self.dsp_pause_hold_sec = None;
                    self.dsp_last_lock_kind = Some(update.kind);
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
                        self.dsp_track_gen,
                        track_gen,
                    ) || self.active_candidate_is_plain()
                    {
                        continue;
                    }
                    match event {
                        PauseGateEvent::HoldAt { lyric_sec } => {
                            self.dsp_pause_hold_sec = Some(lyric_sec);
                        }
                        PauseGateEvent::Release { drop_anchor } => {
                            self.dsp_pause_hold_sec = None;
                            if let Some((drop_start, drop_end, hold_lyric)) = drop_anchor {
                                let sess_map = self
                                    .dsp_session_time_map
                                    .get_or_insert_with(|| self.current_time_map.clone());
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
                        self.dsp_track_gen,
                        track_gen,
                    ) && self.active_candidate_is_plain()
                    {
                        self.dsp_plain_pos = Some(lyric_sec);
                    }
                }
                DspSyncEvent::LineWordsLearned {
                    track_gen,
                    update,
                    audible_sec,
                } => {
                    if !should_accept_dsp_event(
                        self.cfg.auto_sync_with_audio,
                        has_active,
                        self.dsp_track_gen,
                        track_gen,
                    ) || self.dsp_word_cache_complete
                        || self.dsp_word_cache_key.is_empty()
                        || !self.active_candidate_can_learn_words()
                    {
                        continue;
                    }
                    if audible_sec.is_finite() && audible_sec > self.dsp_session_audible_sec {
                        self.dsp_session_audible_sec = audible_sec;
                    }
                    if !update.timing.confidence.is_finite() || update.timing.words.is_empty() {
                        continue;
                    }
                    let updated_lines =
                        propagate_learned_line_to_lyrics(&self.lines, &mut self.bubbles, &update);
                    if !updated_lines.is_empty() {
                        self.dsp_applied_word_timings = true;
                        self.renderer.clear_word_cache();
                        let should_update_conf = self
                            .dsp_learned_confidences
                            .get(&update.line_idx)
                            .is_none_or(|&prev| update.timing.confidence > prev);
                        if should_update_conf {
                            self.dsp_learned_confidences
                                .insert(update.line_idx, update.timing.confidence);
                        }
                        let should_buffer = self
                            .dsp_session_learned_words
                            .get(&update.line_idx)
                            .is_none_or(|(_, prev)| update.timing.confidence > prev.confidence);
                        if should_buffer {
                            self.dsp_session_learned_words.insert(
                                update.line_idx,
                                (update.chorus_key.clone(), update.timing.clone()),
                            );
                        }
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
                        self.dsp_track_gen,
                        track_gen,
                    ) && audible_sec.is_finite()
                        && audible_sec > self.dsp_session_audible_sec
                    {
                        self.dsp_session_audible_sec = audible_sec;
                    }
                }
            }
        }

        // 0.25. Drain background self-updater check / install completions
        while let Ok(ev) = self.update_rx.try_recv() {
            match ev {
                UpdateEvent::CheckDone(res) => {
                    self.startup_update_abort = None;
                    // Never clobber an active download or pending restart with a delayed check!
                    if !should_apply_update_check_result(&self.update_status.stage) {
                        continue;
                    }
                    match res {
                        Ok(Some(rel)) => {
                            let ver = rel.version.clone();
                            self.update_status.stage = UpdateStage::Available;
                            self.update_status.latest_version = Some(ver.clone());
                            self.update_status.release_url = Some(rel.html_url.clone());
                            self.update_status.release_notes = rel.notes.clone();
                            self.update_status.can_self_update =
                                updater::is_current_exe_dir_writable();
                            self.update_status.message = format!("Có bản mới v{ver}");
                            self.pending_release = Some(rel);
                            self.show_toast(format!(
                                "⬆ Có bản Float Lyric mới v{ver} · Mở Popup hoặc chuột phải để cập nhật"
                            ));
                        }
                        Ok(None) => {
                            self.update_status.stage = UpdateStage::UpToDate;
                            self.update_status.latest_version = Some(CURRENT_VERSION.to_string());
                            self.update_status.message =
                                format!("Đang dùng bản mới nhất (v{CURRENT_VERSION})");
                            if self.update_check_user_initiated {
                                self.show_toast(format!(
                                    "✓ Đang ở bản mới nhất (v{CURRENT_VERSION})"
                                ));
                            }
                        }
                        Err(e) => {
                            if self.update_check_user_initiated {
                                self.update_status.stage = UpdateStage::Error;
                                self.update_status.message = e.clone();
                                self.show_toast(e);
                            } else {
                                self.update_status.stage = UpdateStage::Idle;
                                self.update_status.message.clear();
                            }
                        }
                    }
                }
                UpdateEvent::InstallDone(Ok(outcome)) => {
                    self.update_status.stage = UpdateStage::ReadyToRestart;
                    self.update_status.latest_version = Some(outcome.new_version.clone());
                    self.update_status.extension_updated = outcome.extension_updated;
                    self.update_status.message = format!(
                        "Đã cài v{} · Đang khởi động lại...",
                        outcome.new_version
                    );
                    if outcome.relaunched {
                        actions.push(WindowAction::DestroyWindow);
                    } else {
                        self.show_toast(format!(
                            "Đã cài v{} — hãy mở lại float-lyric.exe!",
                            outcome.new_version
                        ));
                    }
                }
                UpdateEvent::InstallDone(Err(e)) => {
                    self.update_status.stage = UpdateStage::Error;
                    self.update_status.message = e.clone();
                    self.show_toast(format!("Cập nhật thất bại: {e}"));
                }
            }
        }

        // 0.4. Drain GET /diagnostics requests for 1-click Feedback / Bug Reports
        while let Ok(reply) = self.diag_rx.try_recv() {
            let _ = reply.send(self.build_diagnostics());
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
            self.lookup_in_flight = false;
            self.lookup_started_at = None;
            self.active_lookup_handle = None;
            let outcome = msg.outcome;
            self.resolved_title = outcome.resolved_title;
            self.resolved_artist = outcome.resolved_artist;
            self.resolved_source = outcome.resolved_source;
            self.resolved_providers = outcome.resolved_providers;
            self.resolved_keywords = outcome.resolved_keywords;
            self.resolved_iso_lang = outcome.resolved_iso_lang;
            self.ai_reason = outcome.ai_reason;
            self.ai_ocr_text = outcome.ai_ocr_text;

            if !self.resolved_iso_lang.is_empty() && !self.last_ext_video_id.is_empty() {
                self.set_preferred_cc_lang(&self.last_ext_video_id, &self.resolved_iso_lang);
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
                // Always replace YT CC / Live CC / empty display with real online/AI lyrics!
                // If already displaying online lyrics, replace if new lyrics are synced or longer/more complete!
                let should_adopt = !self.has_online_lyrics
                    || self.ext_has_captions
                    || self.is_live_wall_mode
                    || self.bubbles.is_empty()
                    || !m.is_plain
                    || synced.lines.len() >= self.lines.len();

                if should_adopt && !synced.bubbles.is_empty() {
                    self.flush_dsp_word_cache();
                    self.reset_dsp_word_cache_state();
                    let pool = if outcome.candidates.is_empty() {
                        vec![m.clone()]
                    } else {
                        outcome.candidates
                    };
                    self.candidate_pool = pool;
                    self.candidate_cc_scores = vec![None; self.candidate_pool.len()];
                    self.active_candidate_idx = 0;
                    self.user_picked_candidate = false;
                    self.pending_provider_sync_hint = outcome.auto_sync_hint;
                    self.last_auto_aligned_key.clear();

                    self.pending_fallback_cc = None;
                    self.ext_has_captions = false;
                    self.is_live_wall_mode = false;
                    self.has_online_lyrics = true;
                    // NOTE: Do NOT call `set_active_caption_video` here! Let content.js still deliver
                    // YouTube CC / Auto-ASR once per video so `reconcile_lyrics_and_cc` can verify text & align timing!
                    self.has_manual_override = m.provider == "override";
                    self.is_reference_fallback = m.is_reference_fallback;
                    self.reference_orig_duration =
                        m.matched_duration.or(outcome.studio_duration_hint);
                    self.matched_title = m.matched_title.clone();
                    self.matched_artist = m.matched_artist.clone();
                    self.bubbles = synced.bubbles;
                    self.lines = synced.lines;
                    self.renderer.clear_word_cache();
                    self.source_badge =
                        format_display_badge(&m, self.has_manual_override, false);
                    self.status_hint.clear();

                    // Run immediate CC verification / forced alignment (if CC already arrived) or cross-provider calibration!
                    self.reconcile_lyrics_and_cc(false);
                    // Warm-start passive DSP word cache (no-op if Step A in reconcile switched candidates & already warm-started)
                    self.apply_dsp_word_cache_if_eligible();

                    // Only fall back to heuristic duration-ratio tempo estimate if CC didn't already align the track!
                    if m.is_reference_fallback
                        && !self.has_manual_override
                        && self.current_time_map.is_identity()
                    {
                        if self.current_version_kind == VersionKind::LinearTempoShift {
                            if let Some(auto_rate) = self
                                .reference_orig_duration
                                .and_then(|od| {
                                    LyricTimeMap::estimate_linear_tempo_rate(
                                        od,
                                        self.clock.duration,
                                    )
                                })
                            {
                                self.current_time_map.lyric_rate =
                                    LyricTimeMap::sanitize_lyric_rate(auto_rate);
                                self.current_time_map
                                    .set_auto_synced(AutoSyncSource::CrossProvider);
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
                }
            } else {
                // Online search found no synced/plain lyrics: release CC suppression so YouTube CC works immediately!
                self.suppress_cc_for_video.clear();
                self.matched_title.clear();
                self.matched_artist.clear();
                if !self.maybe_activate_user_cc_fallback() && !self.ext_has_captions {
                    self.status_hint = self.not_found_status_hint(outcome.is_non_music);
                }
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
                // Auto-exit Showcase cleanly whenever:
                // 1) User starts TTS web reader, OR
                // 2) User switches to a NEW YouTube song / starts playing music after entering Showcase while idle!
                let is_fresh_tts = pkt.video_id.starts_with("tts:")
                    && pkt.captions.as_ref().is_some_and(|c| !c.is_empty());
                let is_new_real_play = !pkt.is_stopped
                    && !pkt.is_ad
                    && pkt.is_playing
                    && !pkt.video_id.is_empty()
                    && !pkt.video_id.starts_with("tts:")
                    && (self.showcase_prev_video_id.is_empty()
                        || pkt.video_id != self.showcase_prev_video_id);
                if is_fresh_tts || is_new_real_play {
                    self.showcase_active = false;
                    self.showcase_prev_video_id.clear();
                    self.showcase_prev_sig.clear();
                    self.last_ext_video_id.clear();
                    self.track_sig.clear();
                    if is_new_real_play {
                        self.show_toast("Đã tự tắt Chạy thử · Đang bắt nhạc thật");
                    }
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

            // Honor Vision OCR opt-in strictly on `/update` packets too (never store or re-trigger on video frames when OFF)
            let mut pkt = pkt;
            if !self.cfg.ai_send_images {
                pkt.video_frame_jpeg = None;
            }

            let video_changed = !pkt.video_id.is_empty() && pkt.video_id != self.last_ext_video_id;
            self.browser_bg_protected = false;
            self.browser_bg_protected_sig.clear();
            self.browser_bg_protected_title.clear();
            let lookup_in_debounce = self.lookup_in_flight
                && self
                    .lookup_started_at
                    .is_some_and(|t| t.elapsed() < Duration::from_millis(720));
            // Always run identity check even if the stale previous title had a manual `.lrc` override!
            let meta_upgrade = if !video_changed {
                let up = classify_ext_meta_upgrade(
                    &self.track_title,
                    &self.current_track_ctx,
                    &pkt,
                    self.has_online_lyrics,
                    &self.resolved_source,
                    lookup_in_debounce,
                );
                if self.has_manual_override && up != ExtMetaUpgrade::IdentityChanged {
                    ExtMetaUpgrade::None
                } else {
                    up
                }
            } else {
                ExtMetaUpgrade::None
            };

            if video_changed {
                // ALWAYS cancel previous video's in-flight lookup upfront so Song A can never overwrite Song B
                // even when Song B's initial packet has an empty title or is a TTS session!
                self.cancel_active_lookup();
                self.reset_track_lyric_state(true);
                self.last_ext_video_id = pkt.video_id.clone();
                self.set_active_caption_video("");
                self.ext_has_captions = false;
                self.ext_cc_user_enabled = !pkt.video_id.starts_with("tts:") && pkt.cc_user_enabled;
                self.cc_fetch_state = pkt.cc_fetch_state.clone().unwrap_or_default();
                self.last_live_caption.clear();
                self.is_live_wall_mode = false;
                self.track_title = pkt.title.clone();
                self.track_artist = pkt.artist.clone();
                self.track_sig = track_signature(&pkt.title, &pkt.artist);
                self.current_version_kind = if pkt.video_id.starts_with("tts:") {
                    VersionKind::Original
                } else {
                    classify_version_kind(&detect_version_tags(&format!(
                        "{} {}",
                        pkt.title, pkt.artist
                    )))
                };
                self.has_manual_override =
                    has_manual_override_for(&pkt.video_id, &self.track_sig, pkt.duration);
                if self.has_manual_override && !pkt.video_id.starts_with("tts:") {
                    self.set_active_caption_video(&pkt.video_id);
                }
                self.current_time_map =
                    self.cfg
                        .get_track_time_map_for(&pkt.video_id, &self.track_sig, pkt.duration);
                self.current_offset_ms = self.current_time_map.offset_ms;
                if let Some(ref site) = pkt.source_site {
                    if !site.is_empty() {
                        self.source_badge = site.clone();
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
                    source_site: pkt.source_site.clone().unwrap_or_default(),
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
                    thumbnail_url: pkt.thumbnail_url.clone(),
                    video_frame_jpeg: pkt.video_frame_jpeg.clone(),
                    caption_excerpt: Vec::new(),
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
                if let Some(ref st) = pkt.cc_fetch_state {
                    if !st.is_empty() && *st != self.cc_fetch_state {
                        self.cc_fetch_state = st.clone();
                        if self.has_online_lyrics && self.ref_cc.is_none() {
                            self.last_auto_aligned_key.clear();
                            self.reconcile_lyrics_and_cc(false);
                        }
                    }
                }
                self.clock.set_playback_rate(pkt.playback_rate);
                self.clock.set_playing(pkt.is_playing);
                let prev_clock_t = self.clock.current_time();
                self.clock.sync_position(
                    pkt.position,
                    sanitize_client_timestamp_ms(pkt.captured_at_ms),
                    exited_ad || pkt.force_snap,
                );
                if (exited_ad || pkt.force_snap || (self.clock.current_time() - prev_clock_t).abs() > 1.0)
                    && !self.dsp_active_session_key.is_empty()
                {
                    self.dsp_pause_hold_sec = None;
                    self.audio_ctrl.sync_clock(
                        self.dsp_track_gen,
                        self.clock.current_time(),
                        self.clock.playback_rate(),
                        true,
                    );
                }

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
                if pkt.thumbnail_url.as_ref().is_some_and(|u| !u.trim().is_empty()) {
                    self.current_track_ctx.thumbnail_url = pkt.thumbnail_url.clone();
                }
                if pkt
                    .video_frame_jpeg
                    .as_ref()
                    .is_some_and(|f| !f.trim().is_empty())
                {
                    self.current_track_ctx.video_frame_jpeg = pkt.video_frame_jpeg.clone();
                }
                if pkt
                    .preferred_language
                    .as_ref()
                    .is_some_and(|l| !l.trim().is_empty())
                {
                    self.current_track_ctx.preferred_iso_lang = pkt.preferred_language.clone();
                    self.current_track_ctx.preferred_language = pkt
                        .preferred_language
                        .as_deref()
                        .map(ScriptLang::from_iso_code)
                        .filter(|&l| l != ScriptLang::MixedOrUnknown);
                }
                if !pkt.preferred_providers.is_empty() {
                    self.current_track_ctx.preferred_providers = pkt
                        .preferred_providers
                        .iter()
                        .filter_map(|p| ProviderId::from_str_loose(p))
                        .collect();
                }
                if !pkt.search_keywords.is_empty() {
                    self.current_track_ctx.search_keywords = pkt.search_keywords.clone();
                }
                if pkt.duration > 5.0 {
                    self.current_track_ctx.duration = pkt.duration;
                }
                self.current_track_ctx.current_position = pkt.position;
                if meta_upgrade != ExtMetaUpgrade::None && !self.current_track_ctx.title.is_empty()
                {
                    if meta_upgrade == ExtMetaUpgrade::IdentityChanged {
                        self.reset_track_lyric_state(false);
                        self.ext_has_captions = false;
                        self.has_manual_override = has_manual_override_for(
                            &self.last_ext_video_id,
                            &self.track_sig,
                            self.clock.duration,
                        );
                        self.current_time_map = self.cfg.get_track_time_map_for(
                            &self.last_ext_video_id,
                            &self.track_sig,
                            self.clock.duration,
                        );
                        self.current_offset_ms = self.current_time_map.offset_ms;
                    }
                    let ctx = self.current_track_ctx.clone();
                    // When upgrading during debounce with frame/meta already present, use a short 220ms wait
                    // so we fire a single AI call with the complete bundle; otherwise run immediately!
                    let up_debounce = if lookup_in_debounce { 220 } else { 0 };
                    self.trigger_async_lyrics_lookup_with_debounce(
                        ctx,
                        !lookup_in_debounce,
                        false,
                        up_debounce,
                    );
                }
            }

            let is_tts_pkt = pkt.video_id.starts_with("tts:");
            let prev_cc_user = self.ext_cc_user_enabled;
            if !is_tts_pkt {
                self.ext_cc_user_enabled = pkt.cc_user_enabled;
            }

            if !self.has_manual_override {
                if let Some(ref cues) = pkt.captions {
                    if !cues.is_empty() {
                        let is_tts = is_tts_pkt;
                        // 1. ALWAYS store non-TTS YouTube CC (both Manual CC & Auto-ASR) as hidden timing/verification
                        //    reference — even if online lyrics already loaded first from disk cache!
                        if !is_tts {
                            let upgraded = should_upgrade_ref_cc(
                                self.ref_cc.as_ref(),
                                &pkt.video_id,
                                pkt.cc_is_asr,
                                cues.len(),
                            );
                            if upgraded {
                                self.ref_cc = Some(ReferenceCc {
                                    video_id: pkt.video_id.clone(),
                                    cues: cues.clone(),
                                    lang: pkt.captions_lang.clone(),
                                    is_asr: pkt.cc_is_asr,
                                });
                                self.cc_fetch_state = "ok".to_string();
                                self.set_active_caption_video(&pkt.video_id);
                                self.last_auto_aligned_key.clear();
                                // Clear prior ASR-derived candidate scores so Step A re-scores & auto-switches against upgraded Manual CC!
                                self.candidate_cc_scores.clear();
                                if self.has_online_lyrics {
                                    self.reconcile_lyrics_and_cc(false);
                                }
                            }
                        }

                        // 2. Display policy: online lyrics ALWAYS win if loaded; user-enabled CC (manual or ASR)
                        //    displays cleanly whenever no online lyrics were found!
                        let is_music = looks_like_music_video(&pkt, &self.current_track_ctx);
                        let cc_suppressed = !is_tts
                            && (self.has_online_lyrics
                                || self.suppress_cc_for_video == pkt.video_id);
                        if !cc_suppressed {
                            let lang_ok = is_tts
                                || pkt.cc_user_enabled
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
                                    // Keep CC buffered while online lookup is still running so real synced lyrics win;
                                    // if lookup already finished with no match, display YouTube CC immediately!
                                    if self.bubbles.is_empty() && !self.lookup_in_flight {
                                        if self.apply_youtube_captions(
                                            &pkt.video_id,
                                            cues,
                                            pkt.captions_lang.as_deref(),
                                            pkt.source_site.as_deref(),
                                            false,
                                        ) && pkt.cc_is_asr
                                        {
                                            self.source_badge = match pkt.captions_lang.as_deref() {
                                                Some(l) if !l.is_empty() => {
                                                    format!("YouTube CC (Auto · {l})")
                                                }
                                                _ => "YouTube CC (Auto)".to_string(),
                                            };
                                        }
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

                // 3. Live YouTube [CC] button toggle synchronization:
                //    - Turning [CC] ON after online lookup failed immediately activates stored `ref_cc` (0ms)!
                //    - Turning [CC] OFF while viewing YouTube CC fallback clears it back to honest status hint!
                if !is_tts_pkt && !self.has_online_lyrics {
                    if pkt.cc_user_enabled
                        && !self.lookup_in_flight
                        && !self.ext_has_captions
                        && self.suppress_cc_for_video != pkt.video_id
                    {
                        self.maybe_activate_user_cc_fallback();
                    } else if !pkt.cc_user_enabled
                        && prev_cc_user
                        && (self.ext_has_captions || self.is_live_wall_mode)
                    {
                        self.ext_has_captions = false;
                        self.is_live_wall_mode = false;
                        self.bubbles.clear();
                        self.lines.clear();
                        self.last_live_caption.clear();
                        self.renderer.clear_word_cache();
                        self.source_badge = pkt
                            .source_site
                            .clone()
                            .unwrap_or_else(|| "YouTube".to_string());
                        self.status_hint = self.not_found_status_hint(false);
                    }
                }
            }

            // Live DOM CC fallback ONLY when we have NO online lyrics, NO full timed captions,
            // NO manual override, NOT suppressed, and either non-music OR lookup finished while user has [CC] ON!
            let allow_live_dom_cc = !self.has_online_lyrics
                && !self.ext_has_captions
                && !self.has_manual_override
                && self.suppress_cc_for_video != pkt.video_id
                && (!looks_like_music_video(&pkt, &self.current_track_ctx)
                    || (!self.lookup_in_flight && pkt.cc_user_enabled));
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
            let snap_sig = track_signature(&snap.title, &snap.artist);
            if self.showcase_active {
                let is_new_smtc_play = snap.is_playing
                    && !snap.is_stopped
                    && !snap_sig.is_empty()
                    && (self.showcase_prev_sig.is_empty() || snap_sig != self.showcase_prev_sig);
                if is_new_smtc_play {
                    self.showcase_active = false;
                    self.showcase_prev_video_id.clear();
                    self.showcase_prev_sig.clear();
                    self.track_sig.clear();
                    self.last_ext_video_id.clear();
                    self.show_toast("Đã tự tắt Chạy thử · Đang bắt nhạc thật");
                } else {
                    continue;
                }
            }
            let ext_is_fresh = self
                .last_ext_update
                .is_some_and(|t| t.elapsed() < Duration::from_millis(EXT_WATCHDOG_MS));
            // Keep background-throttled browser tracklist (`yttrk:`) & AI/ContentID lyrics protected
            // ONLY while SMTC is still playing the SAME track (never swallow Spotify Web / SoundCloud / Zing!).
            if self.browser_bg_protected {
                if should_keep_browser_bg_protection(
                    self.browser_bg_protected,
                    is_browser_smtc_app(&snap.source_app_id),
                    snap.is_playing,
                    snap.is_stopped,
                    self.last_ext_video_id.starts_with("yttrk:"),
                    &self.browser_bg_protected_sig,
                    &self.browser_bg_protected_title,
                    &snap_sig,
                    &snap.title,
                ) {
                    self.clock.set_playing(true);
                    self.clock.set_playback_rate(snap.playback_rate);
                    if !self.last_ext_video_id.starts_with("yttrk:")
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
                    self.browser_bg_protected = false;
                    self.browser_bg_protected_sig.clear();
                    self.browser_bg_protected_title.clear();
                }
            }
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
            self.browser_bg_protected = false;
            self.ext_driving = false;
            self.last_ext_update = None;
            self.active_ext_tab_id = None;
            self.active_ext_playing_at = None;
            self.apply_smtc_snapshot(snap);
        }

        actions
    }

}
