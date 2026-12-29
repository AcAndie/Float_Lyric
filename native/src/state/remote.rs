use super::*;

impl AppState {
    pub fn build_diagnostics(&self) -> DiagnosticsResponse {
        let yt_url = if !self.last_ext_video_id.is_empty()
            && !self.last_ext_video_id.starts_with("tts:")
            && !self.last_ext_video_id.starts_with("ytm:")
        {
            let clean = self
                .last_ext_video_id
                .strip_prefix("yttrk:")
                .and_then(|r| r.split(':').next())
                .unwrap_or(&self.last_ext_video_id);
            format!("https://www.youtube.com/watch?v={clean}")
        } else {
            "(không phải YouTube / SMTC)".to_string()
        };

        let matching_cc = self
            .ref_cc
            .as_ref()
            .filter(|cc| !cc.video_id.is_empty() && cc.video_id == self.last_ext_video_id);
        let cc_desc = match matching_cc {
            Some(cc) => format!(
                "{} ({} dòng, lang={})",
                if cc.is_asr { "Auto-ASR" } else { "Manual CC" },
                cc.cues.len(),
                cc.lang.as_deref().unwrap_or("?")
            ),
            None => format!(
                "Chưa có (state={})",
                if self.cc_fetch_state.is_empty() {
                    "none"
                } else {
                    &self.cc_fetch_state
                }
            ),
        };

        let cands_summary = if self.candidate_pool.is_empty() {
            "Không có".to_string()
        } else {
            self.candidate_pool
                .iter()
                .enumerate()
                .map(|(i, c)| {
                    let cc_pct = self
                        .candidate_cc_scores
                        .get(i)
                        .copied()
                        .flatten()
                        .map(|v| format!(" · CC {}%", (v * 100.0).round() as i32))
                        .unwrap_or_default();
                    let mark = if i == self.active_candidate_idx { "*" } else { "" };
                    format!(
                        "{mark}{} ({}, {:.0}s, đồng thuận {}{cc_pct})",
                        provider_display_name(&c.provider),
                        format_label(c.format),
                        c.matched_duration.unwrap_or(c.duration),
                        c.consensus_count + 1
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
App: v{CURRENT_VERSION} | Mode: {:?} | LowRAM: {} | AutoSyncCC: {}\n\
Bài đang phát: {} — {} ({:.1}s / {:.1}s)\n\
YouTube: {yt_url}\n\
Nhận diện: {} — {} [{}]\n\
Lời đang khớp: {} — {} [{}]\n\
Đồng bộ: offset={}{:.2}s | rate={:.2}x | anchors={} | auto={}\n\
Trạng thái Sync: {}\n\
YouTube CC ref: {cc_desc}\n\
Ứng viên: {cands_summary}\n\
Góp ý của bạn: (nhập mô tả ngắn ở đây — VD: lời lệch nhanh/chậm mấy giây, sai lời bài gì...)\n\
--- Log gần nhất ---\n\
{recent_logs}",
            self.cfg.display_mode,
            self.cfg.low_ram_mode,
            self.cfg.auto_sync_with_cc,
            self.track_title,
            self.track_artist,
            self.clock.current_time(),
            self.clock.duration,
            self.resolved_title,
            self.resolved_artist,
            self.resolved_source,
            self.matched_title,
            self.matched_artist,
            self.source_badge,
            if self.current_offset_ms >= 0 { "+" } else { "" },
            self.current_offset_ms as f64 / 1000.0,
            self.current_time_map.lyric_rate,
            self.current_time_map.anchors.len(),
            self.current_time_map.auto_synced,
            if self.sync_status_badge.is_empty() {
                "Bình thường"
            } else {
                &self.sync_status_badge
            },
        ));

        DiagnosticsResponse {
            ok: true,
            report_text,
        }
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

        self.autostart_enabled = is_autostart_enabled();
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
            // Keep retryable install item visible both when Available AND after a transient Error
            update_latest_version: if matches!(
                self.update_status.stage,
                UpdateStage::Available | UpdateStage::Error
            ) && self.pending_release.is_some()
            {
                self.update_status.latest_version.clone()
            } else {
                None
            },
        }
    }

    pub fn build_remote_state(&self) -> AppRemoteState {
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

        let candidate_choices: Vec<CandidateChoiceInfo> = if !self.showcase_active && !is_tts {
            self.candidate_pool
                .iter()
                .enumerate()
                .map(|(i, c)| {
                    let cc_pct = self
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
                        is_active: i == self.active_candidate_idx && self.has_online_lyrics,
                    }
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
            is_playing: self.clock.is_playing,
            showcase_active: self.showcase_active,
            has_manual_override: self.has_manual_override,
            current_offset_ms: self.current_offset_ms,
            lyric_rate: self.current_time_map.lyric_rate,
            version_kind: self.current_version_kind,
            is_reference_fallback: self.is_reference_fallback,
            anchors_count: self.current_time_map.anchors.len(),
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
            auto_check_updates: self.cfg.auto_check_updates,
            enable_amll: self.cfg.enable_amll,
            enable_lrclib: self.cfg.enable_lrclib,
            enable_qqmusic: self.cfg.enable_qqmusic,
            enable_netease: self.cfg.enable_netease,
            enable_kugou: self.cfg.enable_kugou,
            auto_sync_with_cc: self.cfg.auto_sync_with_cc,
            sync_status_badge: self.sync_status_badge.clone(),
            candidate_choices,
            resolved_title: self.resolved_title.clone(),
            resolved_artist: self.resolved_artist.clone(),
            resolved_source: self.resolved_source.clone(),
            resolved_providers: self.resolved_providers.clone(),
            resolved_keywords: self.resolved_keywords.clone(),
            ai_reason: self.ai_reason.clone(),
            ai_ocr_text: self.ai_ocr_text.clone(),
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
            ai_auto_verify: self.cfg.ai_auto_verify,
            ai_send_images: self.cfg.ai_send_images,
            update_status: self.update_status.clone(),
        }
    }

    pub fn apply_remote_control(&mut self, patch: RemoteControlPatch) -> Vec<WindowAction> {
        let mut actions = Vec::new();
        let mut config_dirty = false;
        let silent = patch.silent.unwrap_or(false);

        // Apply configuration / setting patches FIRST so any accompanying `patch.action`
        // (e.g. `{ aiProvider, aiApiKey, action: "trigger_ai_identify" }` or `{ enableAmll, action: "refetch_lyrics" }`)
        // immediately observes the updated configuration!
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
                self.cfg.set_track_time_map_for(
                    &self.last_ext_video_id,
                    &self.track_sig,
                    self.clock.duration,
                    &self.current_time_map,
                );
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

        if let Some(rate) = patch.lyric_rate {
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
                let effective_vis = self.visible && !self.fullscreen_hidden;
                if effective_vis {
                    self.ensure_pacer();
                } else {
                    self.stop_pacer();
                    self.renderer.trim_gpu_memory();
                    self.was_idle_trimmed = true;
                }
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
                match set_autostart_enabled(v) {
                    Ok(()) => self.autostart_enabled = v,
                    Err(e) => logger::log_warn(&format!("Remote autostart toggle failed: {e}")),
                }
            } else {
                self.autostart_enabled = live;
            }
        }
        if let Some(v) = patch.auto_check_updates {
            if v != self.cfg.auto_check_updates {
                self.cfg.auto_check_updates = v;
                config_dirty = true;
                if !v {
                    if let Some(h) = self.startup_update_abort.take() {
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
                self.cfg.auto_sync_with_cc = v;
                config_dirty = true;
                self.last_auto_aligned_key.clear();
                if v {
                    self.reconcile_lyrics_and_cc(false);
                } else if self.current_time_map.auto_synced {
                    self.current_time_map = LyricTimeMap::default();
                    self.current_offset_ms = 0;
                    self.persist_current_time_map();
                    self.sync_status_badge.clear();
                }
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

        // Execute imperative `patch.action` AFTER applying all config patches above!
        if let Some(ref action) = patch.action {
            match action.as_str() {
                "toggle_play" => actions.extend(self.handle_menu_command(CMD_TOGGLE_PLAY)),
                "toggle_showcase" => actions.extend(self.toggle_showcase()),
                "refetch_lyrics" => actions.extend(self.handle_menu_command(CMD_REFETCH_LYRICS)),
                "clear_override" => actions.extend(self.handle_menu_command(CMD_CLEAR_OVERRIDE)),
                "clear_cache" => actions.extend(self.handle_menu_command(CMD_CLEAR_CACHE)),
                "open_data_dir" => actions.extend(self.handle_menu_command(CMD_OPEN_DATA_DIR)),
                "tap_sync_first" => self.anchor_line_at_current_time(0),
                "reset_time_map" => self.clear_time_anchors(true),
                "save_warped_override" => self.save_warped_override(),
                "resync_with_cc" => {
                    actions.extend(self.handle_menu_command(CMD_RESYNC_CC));
                }
                "check_update" => self.trigger_update_check(true),
                "install_update" => actions.extend(self.trigger_update_install()),
                "open_release_page" => {
                    let url = self
                        .update_status
                        .release_url
                        .clone()
                        .unwrap_or_else(|| format!("https://github.com/{GITHUB_REPO}/releases"));
                    if let Some(act) = self.open_github_url_action(&url) {
                        actions.push(act);
                    }
                }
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
                        apply_manual_ai_video_frame(
                            &mut ctx,
                            &mut self.current_track_ctx,
                            self.cfg.ai_send_images,
                            patch.video_frame_jpeg.as_deref(),
                        );
                        ctx.caption_excerpt = self.extract_caption_excerpt(&ctx.video_id);
                        self.ext_has_captions = false;
                        self.has_online_lyrics = false;
                        self.is_live_wall_mode = false;
                        self.pending_fallback_cc = None;
                        if !self.last_ext_video_id.is_empty() {
                            self.suppress_cc_for_video = self.last_ext_video_id.clone();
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

        if config_dirty {
            if silent {
                // Debounce rapid slider/color-picker drags (300ms) instead of blocking UI thread every 65ms
                self.config_save_pending = true;
                actions.push(WindowAction::ScheduleConfigSave);
            } else {
                self.config_save_pending = false;
                save_config(&self.cfg);
            }
        }
        self.ensure_pacer();
        actions
    }

}
