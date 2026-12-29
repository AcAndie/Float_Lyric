use super::*;

impl AppState {
    pub fn handle_menu_command(&mut self, cmd: usize) -> Vec<WindowAction> {
        let mut actions = Vec::new();
        match cmd {
            CMD_TOGGLE_LOCK => {
                actions.extend(self.apply_lock_style(!self.cfg.locked, true));
            }
            CMD_TOGGLE_VISIBLE => {
                self.visible = !self.visible;
                let effective_vis = self.visible && !self.fullscreen_hidden;
                if effective_vis {
                    self.ensure_pacer();
                } else {
                    self.stop_pacer();
                    self.renderer.trim_gpu_memory();
                    self.was_idle_trimmed = true;
                }
                actions.extend(self.refresh_audio_dsp_state());
                actions.push(WindowAction::SetVisible(effective_vis));
            }
            CMD_TOGGLE_PLAY => {
                if self.showcase_active {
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
                self.cfg.backdrop_opacity = 0.20;
                save_config(&self.cfg);
                self.show_toast("Nền: Mờ nhẹ 20%");
            }
            CMD_BG_40 => {
                self.cfg.backdrop_opacity = 0.40;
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
            CMD_TOGGLE_AUTO_SYNC_CC => {
                let next = !self.cfg.auto_sync_with_cc;
                actions.extend(self.set_auto_sync_with_cc(next));
                self.show_toast(if next {
                    "Đã bật tự đồng bộ nhịp bằng YouTube CC"
                } else {
                    "Đã tắt tự đồng bộ nhịp bằng YouTube CC"
                });
            }
            CMD_TOGGLE_AUTO_SYNC_AUDIO => {
                let next = !self.cfg.auto_sync_with_audio;
                actions.extend(self.set_auto_sync_with_audio(next));
                self.show_toast(if next {
                    "Đã bật tự đồng bộ nhịp bằng giọng hát (Audio DSP)"
                } else {
                    "Đã tắt tự đồng bộ nhịp bằng giọng hát (Audio DSP)"
                });
            }
            CMD_RESYNC_CC => {
                if !self.has_online_lyrics || self.showcase_active {
                    self.show_toast("Chưa có lời bài hát để căn giờ tự động");
                } else {
                    let prev_auto = self.cfg.auto_sync_with_cc;
                    let prev_map = self.current_time_map.clone();
                    let prev_offset = self.current_offset_ms;
                    self.cfg.auto_sync_with_cc = true;
                    self.last_auto_aligned_key.clear();
                    self.current_time_map = LyricTimeMap::default();
                    self.current_offset_ms = 0;
                    let matched_cc = self.reconcile_lyrics_and_cc(true);
                    self.cfg.auto_sync_with_cc = prev_auto;
                    if !matched_cc {
                        // Restore user's previous offset/time-map whenever YT CC could not match
                        // (even if multi-provider consensus badge is shown!)
                        self.current_time_map = prev_map;
                        self.current_offset_ms = prev_offset;
                        self.show_toast(
                            "Chưa có phụ đề YouTube CC khớp ngôn ngữ · Hãy bật nút CC trên YouTube 1s",
                        );
                    }
                }
            }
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
                    Ok(()) => {
                        self.autostart_enabled = next;
                        self.show_toast(if next {
                            "Đã bật Khởi động cùng Windows"
                        } else {
                            "Đã tắt Khởi động cùng Windows"
                        });
                    }
                    Err(e) => {
                        logger::log_warn(&format!("Autostart toggle failed: {e}"));
                        self.show_toast("Không thay đổi được mục khởi động cùng Windows");
                    }
                }
            }
            CMD_TOGGLE_AUTO_CHECK_UPDATES => {
                let next = !self.cfg.auto_check_updates;
                self.cfg.auto_check_updates = next;
                save_config(&self.cfg);
                if !next {
                    if let Some(h) = self.startup_update_abort.take() {
                        h.abort();
                    }
                }
                self.show_toast(if next {
                    "Đã bật tự kiểm tra cập nhật khi mở app"
                } else {
                    "Đã tắt tự kiểm tra cập nhật khi mở app"
                });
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
                self.renderer.set_low_ram_mode(next);
                self.pacer.set_cap_60fps(self.renderer.is_using_warp());
                self.show_toast(if next {
                    "Đã chuyển WARP (~60 FPS) · Mở lại app để giải phóng hẳn RAM driver GPU"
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
                    self.delete_current_dsp_word_cache();
                    self.reset_dsp_word_cache_state();
                    clear_cached_entry_for_ctx(&ctx, dur, self.cfg.provider_config());
                    self.ext_has_captions = false;
                    self.has_online_lyrics = false;
                    self.is_live_wall_mode = false;
                    self.pending_fallback_cc = None;
                    if !self.last_ext_video_id.is_empty() {
                        self.suppress_cc_for_video = self.last_ext_video_id.clone();
                    }
                    self.trigger_async_lyrics_lookup(ctx, true, false);
                    self.show_toast("Đang tìm lại lời (AMLL / LRCLIB / QQ / NetEase / Kugou)...");
                }
            }
            CMD_CLEAR_OVERRIDE => {
                if !self.track_sig.is_empty() {
                    let dur = self.clock.duration;
                    clear_manual_override_for(&self.last_ext_video_id, &self.track_sig, dur);
                    self.has_manual_override = false;
                    self.has_online_lyrics = false;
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
                if self.dsp_applied_word_timings {
                    self.restore_active_candidate_lrc_bubbles();
                }
                self.reset_dsp_word_cache_state();
                self.reset_audio_dsp_session();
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
                self.show_toast("Đã xóa toàn bộ bộ nhớ đệm lời & nhận diện (AI/Catalog)");
            }
            CMD_OPEN_DATA_DIR => {
                let dir = app_data_dir();
                actions.push(WindowAction::OpenShell(dir.to_string_lossy().into_owned()));
            }
            CMD_CHECK_UPDATE => {
                self.trigger_update_check(true);
            }
            CMD_INSTALL_UPDATE => {
                actions.extend(self.trigger_update_install());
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
