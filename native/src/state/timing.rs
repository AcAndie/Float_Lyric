//! AppState timing commands and map transition orchestration.

use super::*;

impl AppState {
    pub(super) fn on_duration_became_known(&mut self, video_id: &str, duration: f64) -> bool {
        // As in Task 1.3, retire the old timeline before restoring a saved duration-scoped map.
        let restore_map = self.track.current_time_map.is_identity()
            && !self.cfg.get_track_time_map_for(video_id, &self.track.sig, duration).is_identity();
        if restore_map {
            self.flush_dsp_word_cache();
            self.reset_dsp_word_cache_state();
            self.alignment.invalidate();
            self.reset_audio_dsp_session();
            self.track.last_auto_aligned_key.clear();
            self.track.drift_warning = None;
        }
        let relookup = apply_duration_became_known(&mut self.track, &self.cfg, video_id, duration);
        if restore_map {
            update_sync_badge_after_time_map_change(&mut self.track);
        }
        relookup
    }

    pub fn flush_pending_config_save(&mut self) {
        if self.ui.config_save_pending {
            self.ui.config_save_pending = false;
            save_config(&self.cfg);
        }
    }

    pub fn effective_lyric_time(&self) -> f64 {
        let media_t = self.clock.current_time();
        if self.track.is_live_wall_mode || self.source.showcase_active {
            (media_t + (self.track.current_offset_ms as f64) / 1000.0).max(0.0)
        } else if self.active_candidate_is_plain() {
            if let Some(plain_t) = self.dsp.plain_pos {
                plain_t.max(0.0)
            } else {
                self.track.current_time_map.media_to_lyric(media_t)
            }
        } else {
            let tm = self
                .dsp
                .session_time_map
                .as_ref()
                .unwrap_or(&self.track.current_time_map);
            let mut eff = (tm.media_to_lyric(media_t) + self.dsp.visual_offset_bias_sec).max(0.0);
            if let Some(hold) = self.dsp.pause_hold_sec {
                eff = eff.min(hold);
            }
            eff
        }
    }

    pub(super) fn apply_time_map_edit(
        &mut self,
        mutation: TimeMapMutation,
        silent: bool,
    ) -> (TimeMapMutationResult, Vec<WindowAction>) {
        let mut actions = Vec::new();
        let fallback_key = if matches!(mutation, TimeMapMutation::ClearAnchors { reset_rate: true })
        {
            self.current_candidate_dsp_word_cache_key()
        } else {
            None
        };
        let word_cache_dir = dsp_word_cache_dir();
        let res = apply_time_map_mutation_core(
            &mut self.track,
            &mut self.dsp,
            &mut self.cfg,
            &mut self.alignment,
            &self.source.last_ext_video_id,
            self.clock.duration,
            self.source.showcase_active,
            &word_cache_dir,
            fallback_key,
            mutation,
        );
        if res.word_timings_restored {
            self.renderer.clear_word_cache();
        }
        if res.restore_online_candidate {
            self.apply_online_candidate(self.track.active_candidate_idx, false);
        }
        if res.changed
            && matches!(
                mutation,
                TimeMapMutation::ClearAnchors { reset_rate: true }
                    | TimeMapMutation::DisableAutoSync(AutoSyncSource::YoutubeCc)
            )
        {
            self.apply_dsp_word_cache_if_eligible();
        }
        if res.config_dirty {
            if silent {
                self.ui.config_save_pending = true;
                actions.push(WindowAction::ScheduleConfigSave);
            } else {
                self.ui.config_save_pending = false;
                save_config(&self.cfg);
            }
        }
        if res.changed {
            actions.extend(self.refresh_audio_dsp_state());
            self.ensure_pacer();
        }
        (res, actions)
    }

    pub(super) fn persist_current_time_map(&mut self) {
        if stage_time_map_in_config(
            &mut self.cfg,
            &self.track,
            &self.source.last_ext_video_id,
            self.clock.duration,
            self.source.showcase_active,
        ) {
            self.ui.config_save_pending = false;
            save_config(&self.cfg);
        }
    }

    pub fn set_offset_ms(&mut self, value_ms: i32, silent: bool) -> Vec<WindowAction> {
        let next = value_ms.clamp(MIN_OFFSET_MS, MAX_OFFSET_MS);
        let (_, actions) = self.apply_time_map_edit(TimeMapMutation::SetOffsetMs(next), silent);
        if !silent {
            self.show_toast(format!(
                "Bù trễ lời: {}{:.2}s",
                if next >= 0 { "+" } else { "" },
                next as f64 / 1000.0
            ));
        }
        actions
    }

    pub fn adjust_offset(&mut self, delta_ms: i32, reset: bool) -> Vec<WindowAction> {
        let next = if reset {
            0
        } else {
            self.track
                .current_offset_ms
                .saturating_add(delta_ms)
                .clamp(MIN_OFFSET_MS, MAX_OFFSET_MS)
        };
        self.set_offset_ms(next, false)
    }

    pub fn set_lyric_rate(&mut self, rate: f64, silent: bool) -> Vec<WindowAction> {
        let next = LyricTimeMap::sanitize_lyric_rate(rate);
        let (res, actions) = self.apply_time_map_edit(TimeMapMutation::SetLyricRate(next), silent);
        if res.changed && !silent {
            self.show_toast(format!("Nhịp lời (Remix / Speed Up): {:.2}x", next));
        }
        actions
    }

    pub fn anchor_line_at_current_time(&mut self, line_idx: usize) -> Vec<WindowAction> {
        if self.source.showcase_active || self.track.is_live_wall_mode || self.track.lines.is_empty()
        {
            self.show_toast("Chưa có lời bài hát để neo nhịp");
            return Vec::new();
        }
        let clamped_idx = line_idx.min(self.track.lines.len() - 1);
        let lyric_sec = self.track.lines[clamped_idx].start_time;
        let media_sec = self.clock.current_time();
        let (res, actions) = self.apply_time_map_edit(
            TimeMapMutation::AnchorLine {
                media_sec,
                lyric_sec,
            },
            false,
        );
        let count = self.track.current_time_map.anchors.len();
        if let Some(r) = res.solved_rate {
            self.show_toast(format!(
                "Neo câu #{} · Tự khóa nhịp {:.2}x ({} điểm neo)",
                clamped_idx + 1,
                r,
                count
            ));
        } else {
            self.show_toast(format!(
                "Đã neo câu #{} tại {:.1}s ({} điểm neo)",
                clamped_idx + 1,
                media_sec,
                count
            ));
        }
        actions
    }

    /// Global hotkey `Ctrl+Alt+T`:
    /// - First tap anchors Line #1 (instant DJ-intro / MV-intro sync!)
    /// - Subsequent taps lock tempo drift: if lyrics just passed `prev` (<=2.5s, slowed/late audio)
    ///   anchor `prev`; otherwise pull `next_pos` forward (speed-up/early audio).
    ///   For big DJ drops or repeated choruses, click the exact line in the Extension Popup.
    pub fn tap_sync_hotkey(&mut self) -> Vec<WindowAction> {
        if self.source.showcase_active || self.track.is_live_wall_mode || self.track.lines.is_empty()
        {
            self.show_toast("Chưa có lời bài hát để neo nhịp");
            return Vec::new();
        }
        if self.track.current_time_map.anchors.is_empty() {
            return self.anchor_line_at_current_time(0);
        }
        let eff_t = self.effective_lyric_time();
        let next_pos = self.track.lines.partition_point(|l| l.start_time <= eff_t);
        let chosen = if next_pos == 0 {
            0
        } else if next_pos >= self.track.lines.len() {
            self.track.lines.len() - 1
        } else {
            let prev = next_pos - 1;
            let elapsed_in_prev = (eff_t - self.track.lines[prev].start_time).max(0.0);
            let line_span =
                (self.track.lines[next_pos].start_time - self.track.lines[prev].start_time).max(0.5);
            if elapsed_in_prev <= (line_span * 0.42).min(2.2) {
                prev
            } else {
                next_pos
            }
        };
        self.anchor_line_at_current_time(chosen)
    }

    pub fn clear_time_anchors(&mut self, reset_rate: bool) -> Vec<WindowAction> {
        let (_, actions) =
            self.apply_time_map_edit(TimeMapMutation::ClearAnchors { reset_rate }, false);
        self.show_toast(if reset_rate {
            "Đã đặt lại toàn bộ đồng bộ Remix (1.00x · 0.00s)"
        } else {
            "Đã xóa các điểm neo Remix"
        });
        actions
    }

    pub fn save_warped_override(&mut self) {
        let has_key = !self.track.sig.is_empty() || !self.source.last_ext_video_id.is_empty();
        if !has_key
            || self.source.showcase_active
            || self.track.is_live_wall_mode
            || self.track.lines.is_empty()
        {
            self.show_toast("Chưa có lời bài hát hợp lệ để lưu .lrc");
            return;
        }
        let dur = self.clock.duration;
        let warped_lrc = match save_warped_override_for(
            &self.source.last_ext_video_id,
            &self.track.sig,
            dur,
            &self.track.lines,
            &self.track.bubbles,
            &self.track.current_time_map,
        ) {
            Ok(lrc) => lrc,
            Err(err) => {
                self.show_toast(format!("Không thể lưu .lrc: {err}"));
                return;
            }
        };
        self.alignment.invalidate();
        self.flush_dsp_word_cache();
        self.reset_dsp_word_cache_state();
        apply_saved_warped_override_reset(&mut self.track, &mut self.dsp);
        self.source.ext_has_captions = false;
        self.persist_current_time_map();
        let parsed = parse_lrc_full(&warped_lrc, if dur > 5.0 { dur } else { 180.0 });
        self.track.bubbles = parsed.bubbles;
        self.track.lines = parsed.lines;
        if !self.source.last_ext_video_id.is_empty() {
            self.set_active_caption_video(&self.source.last_ext_video_id);
        }
        self.track.source_badge = "LRC Remix Đã Lưu".to_string();
        self.renderer.clear_word_cache();
        self.show_toast("Đã lưu bản lời Remix cố định (.lrc) cho bài này!");
        self.ensure_pacer();
    }
}
