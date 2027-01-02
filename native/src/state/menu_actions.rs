use super::*;

impl AppState {
    pub fn clear_all_caches(&mut self) {
        self.reset_dsp_word_cache_state();
        self.reset_audio_dsp_session();
        self.track.last_auto_aligned_key.clear();
        if !self.cfg.cc_v2_time_maps.is_empty() || !self.cfg.cc_v2_time_map_order.is_empty() {
            self.cfg.cc_v2_time_maps.clear();
            self.cfg.cc_v2_time_map_order.clear();
            save_config(&self.cfg);
        }
        self.update_dsp_status_badge();
        self.rt.spawn_blocking(|| {
            for dir in [cache_dir(), resolve_cache_dir(), dsp_word_cache_dir()] {
                if let Ok(entries) = fs::read_dir(dir) {
                    for e in entries.flatten() {
                        let _ = fs::remove_file(e.path());
                    }
                }
            }
        });
        self.show_toast("Đã xóa toàn bộ bộ nhớ đệm lời & nhận diện (Catalog/DSP/CC)");
    }

    pub fn resync_with_cc(&mut self) {
        if !self.track.has_online_lyrics || self.source.showcase_active {
            self.show_toast("Chưa có lời bài hát để căn giờ tự động");
            return;
        }
        if self.track.current_time_map.is_user_customized() || self.track.has_manual_override {
            self.show_toast("Đang giữ chỉnh tay · Đặt lại trước khi tự căn");
        } else if !self.reconcile_lyrics_and_cc(true) {
            self.show_toast("Chưa có phụ đề phù hợp · Hãy bật CC trên YouTube");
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
                let effective_vis = self.visible && !self.ui.fullscreen_hidden;
                if effective_vis {
                    self.ensure_pacer();
                } else {
                    self.stop_pacer();
                    self.renderer.trim_gpu_memory();
                    self.ui.was_idle_trimmed = true;
                }
                actions.extend(self.refresh_audio_dsp_state());
                actions.push(WindowAction::SetVisible(effective_vis));
            }
            CMD_TOGGLE_PLAY => {
                if self.source.showcase_active {
                    let next = !self.clock.is_playing;
                    self.clock.set_playing(next);
                    self.ensure_pacer();
                } else {
                    self.smtc_ctrl.toggle_play_pause();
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
            CMD_OFFSET_M1000 => actions.extend(self.adjust_offset(-1000, false)),
            CMD_OFFSET_M100 => actions.extend(self.adjust_offset(-100, false)),
            CMD_OFFSET_ZERO => actions.extend(self.adjust_offset(0, true)),
            CMD_OFFSET_P100 => actions.extend(self.adjust_offset(100, false)),
            CMD_OFFSET_P1000 => actions.extend(self.adjust_offset(1000, false)),
            CMD_REMIX_TAP_SYNC => actions.extend(self.tap_sync_hotkey()),
            CMD_REMIX_CLEAR_ANCHORS => actions.extend(self.clear_time_anchors(true)),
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
                if !self.source.current_smtc_app_id.is_empty() {
                    let app_id = self.source.current_smtc_app_id.clone();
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
                if let Some(app_id) = self.source.menu_smtc_apps.get(idx).cloned() {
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
                if !self.track.title.is_empty() && !self.source.showcase_active {
                    let dur = self.clock.duration;
                    let mut ctx = self.track.ctx.clone();
                    if ctx.title.is_empty() {
                        ctx.title = self.track.title.clone();
                        ctx.artist = self.track.artist.clone();
                        ctx.duration = dur;
                    }
                    let ov_key = self.current_query_override_key();
                    ctx.manual_override = self.cfg.get_track_query_override(&ov_key);
                    self.delete_current_dsp_word_cache();
                    self.reset_dsp_word_cache_state();
                    clear_cached_entry_for_ctx(&ctx, dur, self.cfg.provider_config());
                    self.reset_track_lyric_state(false);
                    if reset_auto_synced_time_map_for_new_lyrics(
                        &mut self.track,
                        &mut self.cfg,
                        &self.source.last_ext_video_id,
                        dur,
                        self.source.showcase_active,
                    ) {
                        save_config(&self.cfg);
                    }
                    self.source.ext_has_captions = false;
                    if !self.source.last_ext_video_id.is_empty() {
                        self.track.suppress_cc_for_video = self.source.last_ext_video_id.clone();
                    }
                    self.trigger_async_lyrics_lookup(ctx, true);
                    self.show_toast("Đang tìm lại lời (AMLL / LRCLIB / QQ / NetEase / Kugou)...");
                }
            }
            CMD_CLEAR_OVERRIDE => {
                if !self.track.sig.is_empty() || !self.source.last_ext_video_id.is_empty() {
                    let dur = self.clock.duration;
                    clear_manual_override_for(
                        &self.source.last_ext_video_id,
                        &self.track.sig,
                        dur,
                    );
                    self.reset_track_lyric_state(false);
                    let cfg_dirty = apply_cleared_override_state(
                        &mut self.track,
                        &mut self.source,
                        &mut self.cfg,
                        dur,
                    );
                    self.set_active_caption_video("");
                    if cfg_dirty {
                        save_config(&self.cfg);
                    }
                    let mut ctx = self.track.ctx.clone();
                    if ctx.title.is_empty() {
                        ctx.title = self.track.title.clone();
                        ctx.artist = self.track.artist.clone();
                        ctx.duration = dur;
                    }
                    self.trigger_async_lyrics_lookup(ctx, true);
                    self.show_toast("Đã xóa file .lrc tùy chỉnh của bài này");
                }
            }
            CMD_OPEN_DATA_DIR => {
                let dir = app_data_dir();
                actions.push(WindowAction::OpenShell(dir.to_string_lossy().into_owned()));
            }
            CMD_CHECK_UPDATE => {
                self.trigger_update_check(true);
            }
            CMD_OPEN_RELEASE => {
                actions.extend(self.open_release_page());
            }
            CMD_QUIT => {
                actions.push(WindowAction::DestroyWindow);
            }
            _ => {}
        }
        actions
    }
}
