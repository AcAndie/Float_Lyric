use super::*;

impl AppState {
    pub fn build_diagnostics(&self) -> DiagnosticsResponse {
        let yt_url = if !self.source.last_ext_video_id.is_empty()
            && !self.source.last_ext_video_id.starts_with("ytm:")
        {
            let clean = self
                .source
                .last_ext_video_id
                .strip_prefix("yttrk:")
                .and_then(|r| r.split(':').next())
                .unwrap_or(&self.source.last_ext_video_id);
            format!("https://www.youtube.com/watch?v={clean}")
        } else {
            "(không phải YouTube / SMTC)".to_string()
        };

        let matching_cc =
            self.track.ref_cc.as_ref().filter(|cc| {
                !cc.video_id.is_empty() && cc.video_id == self.source.last_ext_video_id
            });
        let cc_desc = match matching_cc {
            Some(cc) => format!(
                "{} ({} dòng, lang={})",
                if cc.is_asr { "Auto-ASR" } else { "Manual CC" },
                cc.cues.len(),
                cc.lang.as_deref().unwrap_or("?")
            ),
            None => format!(
                "Chưa có (state={})",
                if self.track.cc_fetch_state.is_empty() {
                    "none"
                } else {
                    &self.track.cc_fetch_state
                }
            ),
        };

        let cands_summary = if self.track.candidate_pool.is_empty() {
            "Không có".to_string()
        } else {
            self.track
                .candidate_pool
                .iter()
                .enumerate()
                .map(|(i, c)| {
                    let cc_pct = self
                        .track
                        .candidate_cc_scores
                        .get(i)
                        .copied()
                        .flatten()
                        .map(|v| format!(" · CC {}%", (v * 100.0).round() as i32))
                        .unwrap_or_default();
                    let mark = if i == self.track.active_candidate_idx {
                        "*"
                    } else {
                        ""
                    };
                    format!(
                        "{mark}{} ({}, {:.0}s, đồng thuận {}{cc_pct}, score {:.0}, title {:.0}%, artist {:.0}%, ref={})",
                        provider_display_name(&c.provider),
                        format_label(c.format),
                        c.matched_duration.unwrap_or(c.duration),
                        c.consensus_count + 1,
                        c.match_score,
                        c.title_sim * 100.,
                        c.artist_sim * 100.,
                        c.is_reference_fallback
                    )
                })
                .collect::<Vec<_>>()
                .join(" | ")
        };

        // Read last 18 lines of log file and redact any URLs/keys/Bearer tokens before sharing
        let recent_logs = fs::read_to_string(logger::log_file_path())
            .ok()
            .map(|txt| {
                let all: Vec<&str> = txt.lines().collect();
                let start = all.len().saturating_sub(18);
                logger::redact_sensitive(&all[start..].join("\n"))
            })
            .unwrap_or_default();

        let report_text = logger::redact_sensitive(&format!(
            "=== Float Lyric Báo cáo Lỗi / Góp ý ===\n\
App: v{CURRENT_VERSION} | Mode: {:?} | LowRAM: {} | AutoSyncCC: {} | AutoSyncAudio: {}\n\
Bài đang phát: {} — {} ({:.1}s / {:.1}s)\n\
YouTube: {yt_url}\n\
Nhận diện: {} — {} [{}]\n\
Lời đang khớp: {} — {} [{}]\n\
Đồng bộ: offset={}{:.2}s | rate={:.2}x | anchors={} | auto={}\n\
Trạng thái Sync: {}\n\
Căn CC v2: {}\n\
Audio DSP: {}\n\
YouTube CC ref: {cc_desc}\n\
Ứng viên: {cands_summary}\n\
Góp ý của bạn: (nhập mô tả ngắn ở đây — VD: lời lệch nhanh/chậm mấy giây, sai lời bài gì...)\n\
--- Log gần nhất ---\n\
{recent_logs}",
            self.cfg.display_mode,
            self.cfg.low_ram_mode,
            self.cfg.auto_sync_with_cc,
            self.cfg.auto_sync_with_audio,
            self.track.title,
            self.track.artist,
            self.clock.current_time(),
            self.clock.duration,
            self.track.resolved_title,
            self.track.resolved_artist,
            self.track.resolved_source,
            self.track.matched_title,
            self.track.matched_artist,
            self.track.source_badge,
            if self.track.current_offset_ms >= 0 {
                "+"
            } else {
                ""
            },
            self.track.current_offset_ms as f64 / 1000.0,
            self.track.current_time_map.lyric_rate,
            self.track.current_time_map.anchors.len(),
            self.track.current_time_map.auto_synced,
            if self.track.sync_status_badge.is_empty() {
                "Bình thường"
            } else {
                &self.track.sync_status_badge
            },
            if self.track.cc_sources.is_empty() {
                format!("map={:?}", self.track.current_time_map.effective_auto_sync_source())
            } else {
                let fallback = self.track.cc_sources.iter().filter(|s| **s == crate::align::LineTimingSource::Fallback).count();
                format!("timeline video, {} câu online, {} câu CC", self.track.cc_sources.len() - fallback, fallback)
            },
            self.audio_dsp_diag_summary(),
        ));

        DiagnosticsResponse {
            ok: true,
            report_text,
        }
    }

    pub fn build_menu_snapshot(&mut self) -> MenuSnapshot {
        self.source.menu_smtc_apps = self
            .smtc_ctrl
            .filter
            .read()
            .map(|f| f.available_apps.clone())
            .unwrap_or_default();
        if let Some(ref pinned) = self.cfg.smtc_pinned_app {
            if !self
                .source
                .menu_smtc_apps
                .iter()
                .any(|a| a.eq_ignore_ascii_case(pinned))
            {
                self.source.menu_smtc_apps.push(pinned.clone());
            }
        }
        self.source
            .menu_smtc_apps
            .truncate(CMD_SMTC_PIN_MAX - CMD_SMTC_PIN_BASE);

        MenuSnapshot {
            locked: self.cfg.locked,
            display_mode: self.cfg.display_mode,
            show_translation: self.cfg.show_translation,
            corner: self.cfg.corner.clone(),
            smtc_pinned_app: self.cfg.smtc_pinned_app.clone(),
            smtc_blocked_apps: self.cfg.smtc_blocked_apps.clone(),
            visible: self.visible,
            showcase_active: self.source.showcase_active,
            track_title: self.track.title.clone(),
            source_badge: self.track.source_badge.clone(),
            current_offset_ms: self.track.current_offset_ms,
            lyric_rate: self.track.current_time_map.lyric_rate,
            anchors_count: self.track.current_time_map.anchors.len(),
            is_hybrid_cc: !self.track.cc_sources.is_empty() || self.track.plain_upgraded_by_cc,
            has_manual_override: self.track.has_manual_override,
            current_smtc_app_id: self.source.current_smtc_app_id.clone(),
            menu_smtc_apps: self.source.menu_smtc_apps.clone(),
            update_latest_version: self.updater.menu_update_version(),
        }
    }

    pub fn build_remote_state(&self) -> AppRemoteState {
        let eff_t = self.effective_lyric_time();
        let active_line_idx = if self.track.lines.is_empty() {
            None
        } else {
            let next = self.track.lines.partition_point(|l| l.start_time <= eff_t);
            Some(next.saturating_sub(1))
        };
        let sync_preview_lines = if !self.track.is_live_wall_mode
            && !self.source.showcase_active
            && !self.track.lines.is_empty()
        {
            self.track
                .lines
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

        let candidate_choices: Vec<CandidateChoiceInfo> = if !self.source.showcase_active {
            self.track
                .candidate_pool
                .iter()
                .enumerate()
                .map(|(i, c)| {
                    let cc_pct = self
                        .track
                        .candidate_cc_scores
                        .get(i)
                        .copied()
                        .flatten()
                        .map(|v| (v * 100.0).round().clamp(0.0, 100.0) as u8);
                    CandidateChoiceInfo {
                        idx: i,
                        provider: provider_display_name(&c.provider).to_string(),
                        format: format_label(c.format).to_string(),
                        title: c.matched_title.clone(),
                        artist: c.matched_artist.clone(),
                        duration_sec: c.matched_duration,
                        consensus_count: c.consensus_count,
                        cc_match_pct: cc_pct,
                        is_active: i == self.track.active_candidate_idx
                            && self.track.has_online_lyrics,
                    }
                })
                .collect()
        } else {
            Vec::new()
        };
        AppRemoteState {
            ok: true,
            app_version: env!("CARGO_PKG_VERSION"),
            feedback_context: crate::bridge_http::FeedbackContext {
                build_label: "2027-01-02-feedback1",
                video_id: if self.source.ext_driving {
                    self.source.last_ext_video_id.clone()
                } else {
                    String::new()
                },
                tab_id: self.source.active_ext_tab_id.filter(|_| self.source.ext_driving),
                media_position_sec: self.clock.current_time(),
                media_duration_sec: self.clock.duration,
                lyric_position_sec: eff_t,
                dsp_summary: self.audio_dsp_diag_summary(),
                cc_summary: if self.track.cc_sources.is_empty() {
                    format!("fetch={} | map={:?}", self.track.cc_fetch_state, self.track.current_time_map.effective_auto_sync_source())
                } else {
                    let fallback = self.track.cc_sources.iter().filter(|s| **s == crate::align::LineTimingSource::Fallback).count();
                    format!("Hybrid: online={} | CC fallback={}", self.track.cc_sources.len() - fallback, fallback)
                },
            },
            track_title: self.track.title.clone(),
            track_artist: self.track.artist.clone(),
            source_badge: self.track.source_badge.clone(),
            status_hint: self.track.status_hint.clone(),
            bubbles_count: self.track.bubbles.len(),
            is_playing: self.clock.is_playing,
            showcase_active: self.source.showcase_active,
            has_manual_override: self.track.has_manual_override,
            current_offset_ms: self.track.current_offset_ms,
            lyric_rate: self.track.current_time_map.lyric_rate,
            version_kind: self.track.current_version_kind,
            is_reference_fallback: self.track.is_reference_fallback,
            is_hybrid_cc: !self.track.cc_sources.is_empty() || self.track.plain_upgraded_by_cc,
            anchors_count: self.track.current_time_map.anchors.len(),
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
            prosody_enabled: self.cfg.prosody_enabled,
            show_translation: self.cfg.show_translation,
            show_track_header: self.cfg.show_track_header,
            auto_hide_when_paused: self.cfg.auto_hide_when_paused,
            fade_on_hover_locked: self.cfg.fade_on_hover_locked,
            auto_hide_fullscreen: self.cfg.auto_hide_fullscreen,
            exclude_from_capture: self.cfg.exclude_from_capture,
            low_ram_mode: self.cfg.low_ram_mode,
            autostart: is_autostart_enabled(),
            auto_check_updates: self.cfg.auto_check_updates,
            enable_amll: self.cfg.enable_amll,
            enable_lrclib: self.cfg.enable_lrclib,
            enable_qqmusic: self.cfg.enable_qqmusic,
            enable_netease: self.cfg.enable_netease,
            enable_kugou: self.cfg.enable_kugou,
            auto_sync_with_cc: self.cfg.auto_sync_with_cc,
            auto_sync_with_audio: self.cfg.auto_sync_with_audio,
            sync_status_badge: self.track.sync_status_badge.clone(),
            candidate_choices,
            resolved_title: self.track.resolved_title.clone(),
            resolved_artist: self.track.resolved_artist.clone(),
            resolved_source: self.track.resolved_source.clone(),
            matched_title: self.track.matched_title.clone(),
            matched_artist: self.track.matched_artist.clone(),
            has_query_override: self
                .cfg
                .get_track_query_override(&self.current_query_override_key())
                .is_some(),
            update_status: self.updater.status.clone(),
        }
    }

    pub fn apply_remote_control(&mut self, patch: RemoteControlPatch) -> Vec<WindowAction> {
        let mut actions = Vec::new();
        let mut config_dirty = false;
        let silent = patch.silent.unwrap_or(false);

        if let Some(delta) = patch.adjust_offset_ms {
            actions.extend(self.adjust_offset(delta, false));
        } else if let Some(val) = patch.offset_ms {
            actions.extend(self.set_offset_ms(val, silent));
        }

        if let Some(rate) = patch.lyric_rate {
            if rate.is_finite() {
                actions.extend(self.set_lyric_rate(rate, silent));
            }
        }

        if let Some(line_idx) = patch.anchor_line_idx {
            actions.extend(self.anchor_line_at_current_time(line_idx));
        }

        if let Some(locked) = patch.locked {
            if locked != self.cfg.locked {
                actions.extend(self.apply_lock_style(locked, !silent));
            }
        }

        if let Some(vis) = patch.visible {
            if vis != self.visible {
                self.visible = vis;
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

        if let Some(v) = patch.prosody_enabled {
            if v != self.cfg.prosody_enabled {
                self.cfg.prosody_enabled = v;
                config_dirty = true;
                actions.extend(self.refresh_audio_dsp_state());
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
                self.renderer.set_low_ram_mode(v);
                self.pacer.set_cap_60fps(self.renderer.is_using_warp());
            }
        }
        if let Some(v) = patch.autostart {
            let live = is_autostart_enabled();
            if v != live {
                if let Err(e) = set_autostart_enabled(v) {
                    logger::log_warn(&format!("Remote autostart toggle failed: {e}"));
                }
            }
        }
        if let Some(v) = patch.auto_check_updates {
            if v != self.cfg.auto_check_updates {
                self.cfg.auto_check_updates = v;
                config_dirty = true;
                if !v {
                    if let Some(h) = self.updater.startup_abort.take() {
                        h.abort();
                    }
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
        if let Some(v) = patch.auto_sync_with_cc {
            if v != self.cfg.auto_sync_with_cc {
                actions.extend(self.set_auto_sync_with_cc(v));
            }
        }
        if let Some(v) = patch.auto_sync_with_audio {
            if v != self.cfg.auto_sync_with_audio {
                actions.extend(self.set_auto_sync_with_audio(v));
            }
        }
        if let Some(cand_idx) = patch.select_candidate_idx {
            self.select_candidate_by_index(cand_idx);
        }

        if let Some(ref ov_title) = patch.override_query_title {
            let trimmed_t = ov_title.trim().to_string();
            let trimmed_a = patch
                .override_query_artist
                .as_deref()
                .unwrap_or("")
                .trim()
                .to_string();
            if !trimmed_t.is_empty() && !self.source.showcase_active {
                let key = self.current_query_override_key();
                self.cfg
                    .set_track_query_override(&key, trimmed_t.clone(), trimmed_a.clone());
                config_dirty = true;
                self.delete_current_dsp_word_cache();
                self.reset_track_lyric_state(false);
                if reset_auto_synced_time_map_for_new_lyrics(
                    &mut self.track,
                    &mut self.cfg,
                    &self.source.last_ext_video_id,
                    self.clock.duration,
                    self.source.showcase_active,
                ) {
                    config_dirty = true;
                }
                self.source.ext_has_captions = false;
                if !self.source.last_ext_video_id.is_empty() {
                    self.track.suppress_cc_for_video = self.source.last_ext_video_id.clone();
                }
                let mut ctx = self.track.ctx.clone();
                if ctx.title.is_empty() {
                    ctx.title = self.track.title.clone();
                    ctx.artist = self.track.artist.clone();
                    ctx.duration = self.clock.duration;
                }
                ctx.manual_override = Some((trimmed_t.clone(), trimmed_a));
                self.track.ctx = ctx.clone();
                self.trigger_async_lyrics_lookup(ctx, true);
                self.show_toast(format!("Đang tìm lời theo tên đã sửa: {trimmed_t}"));
            }
        }

        // Execute imperative `patch.action` AFTER applying all config patches above!
        if let Some(ref action) = patch.action {
            match action.as_str() {
                "toggle_play" => actions.extend(self.handle_menu_command(CMD_TOGGLE_PLAY)),
                "toggle_showcase" => actions.extend(self.toggle_showcase()),
                "refetch_lyrics" => actions.extend(self.handle_menu_command(CMD_REFETCH_LYRICS)),
                "clear_override" => actions.extend(self.handle_menu_command(CMD_CLEAR_OVERRIDE)),
                "clear_cache" => self.clear_all_caches(),
                "open_data_dir" => actions.extend(self.handle_menu_command(CMD_OPEN_DATA_DIR)),
                "tap_sync_first" => actions.extend(self.anchor_line_at_current_time(0)),
                "reset_time_map" => actions.extend(self.clear_time_anchors(true)),
                "save_warped_override" => self.save_warped_override(),
                "resync_with_cc" => self.resync_with_cc(),
                "check_update" => self.trigger_update_check(true),
                "clear_query_override" => {
                    let key = self.current_query_override_key();
                    self.cfg.clear_track_query_override(&key);
                    config_dirty = true;
                    if !self.track.title.is_empty() && !self.source.showcase_active {
                        self.delete_current_dsp_word_cache();
                        self.reset_track_lyric_state(false);
                        if reset_auto_synced_time_map_for_new_lyrics(
                            &mut self.track,
                            &mut self.cfg,
                            &self.source.last_ext_video_id,
                            self.clock.duration,
                            self.source.showcase_active,
                        ) {
                            config_dirty = true;
                        }
                        self.source.ext_has_captions = false;
                        self.track.ctx.manual_override = None;
                        let ctx = self.track.ctx.clone();
                        self.trigger_async_lyrics_lookup(ctx, true);
                        self.show_toast("Đã xóa tên bài sửa tay · Tự nhận diện lại");
                    }
                }
                _ => {}
            }
        }

        if config_dirty {
            if silent {
                // Debounce rapid slider/color-picker drags (300ms) instead of blocking UI thread every 65ms
                self.ui.config_save_pending = true;
                actions.push(WindowAction::ScheduleConfigSave);
            } else {
                self.ui.config_save_pending = false;
                save_config(&self.cfg);
            }
        }
        self.ensure_pacer();
        actions
    }
}
