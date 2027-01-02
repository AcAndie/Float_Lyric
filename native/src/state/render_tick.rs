//! Frame dispatch, idle rendering and visual clock easing.

use super::*;

/// Decays visual offset easing bias cleanly toward `0.0`:
/// - When `bias > 0.0` (from a negative offset update), clamps decay rate to `0.85 * dt` so
///   `media_t + bias` stays strictly monotonic forward (`d(eff)/dt >= 0.15`, never rewinds!).
/// - When `bias < 0.0` (catching forward), eases smoothly over ~0.6s.
pub(crate) fn advance_visual_offset_bias(bias: f64, dt: f64) -> f64 {
    if !bias.is_finite() || !dt.is_finite() || dt <= 0.0 {
        return 0.0;
    }
    let next = if bias > 0.0 {
        (bias - dt * 0.85).max(0.0)
    } else {
        let decay = (1.0 - dt * 4.5).clamp(0.0, 1.0);
        bias * decay
    };
    if next.abs() < 0.004 {
        0.0
    } else {
        next
    }
}

impl AppState {
    pub(super) fn is_cursor_inside_window(&self) -> bool {
        unsafe {
            let mut pt = POINT::default();
            let mut rc = RECT::default();
            if GetCursorPos(&mut pt).is_ok() && GetWindowRect(self.hwnd, &mut rc).is_ok() {
                return pt.x >= rc.left && pt.x <= rc.right && pt.y >= rc.top && pt.y <= rc.bottom;
            }
        }
        false
    }

    pub fn tick_and_render(&mut self) -> Vec<WindowAction> {
        self.pacer.mark_frame_started();
        let mut actions = self.process_incoming_events();

        if !self.visible {
            return actions;
        }

        let now = Instant::now();
        let dt = (now - self.last_frame_instant)
            .as_secs_f32()
            .clamp(0.001, 0.05);
        self.last_frame_instant = now;
        let now_sec = self.start_instant.elapsed().as_secs_f64();

        self.expire_extension_session_if_stale();

        // Loop showcase preview seamlessly
        if self.source.showcase_active && self.clock.is_playing && self.clock.current_time() >= 34.5
        {
            self.clock.reset(0.0, true, 35.0, 1.0);
            self.renderer.clear_word_cache();
        }

        // Expire toast
        if let Some(until) = self.ui.toast_until {
            if now >= until {
                self.ui.toast_text.clear();
                self.ui.toast_until = None;
            }
        }

        // Periodic Exclusive + Borderless Fullscreen detection (every 1.2s)
        if self.cfg.auto_hide_fullscreen && !self.ui.in_size_move {
            if self.ui.last_fs_check.elapsed() >= Duration::from_millis(1200) {
                self.ui.last_fs_check = now;
                self.ui.in_fullscreen_app = is_fullscreen_app_active(self.hwnd);
            }
        } else {
            self.ui.in_fullscreen_app = false;
        }

        // True HWND hide when a fullscreen game/video is active (even if unlocked!) so toasts
        // never paint over games and DComp stops presenting. Poll via TIMER_FS_POLL while hidden.
        let want_fs_hide =
            self.cfg.auto_hide_fullscreen && self.ui.in_fullscreen_app && !self.ui.in_size_move;
        if want_fs_hide != self.ui.fullscreen_hidden {
            self.ui.fullscreen_hidden = want_fs_hide;
            actions.push(WindowAction::SetFsPollTimer(want_fs_hide));
            if self.visible {
                actions.push(WindowAction::SetVisible(!want_fs_hide));
            }
            if want_fs_hide {
                actions.extend(self.refresh_audio_dsp_state());
                if self.ui.idle_poll_timer_armed {
                    self.ui.idle_poll_timer_armed = false;
                    actions.push(WindowAction::SetIdlePollTimer(false));
                }
                self.stop_pacer();
                if !self.ui.was_idle_trimmed {
                    self.renderer.trim_gpu_memory();
                    self.ui.was_idle_trimmed = true;
                }
                return actions;
            }
            self.ensure_pacer();
        } else if self.ui.fullscreen_hidden {
            actions.extend(self.refresh_audio_dsp_state());
            self.stop_pacer();
            return actions;
        }

        // Reconcile Audio DSP capture lifecycle & periodic clock sync
        actions.extend(self.refresh_audio_dsp_state());
        if !self.dsp.active_session_key.is_empty()
            && self.clock.is_playing
            && self.dsp.last_clock_sync.elapsed() >= Duration::from_secs(2)
        {
            self.dsp.last_clock_sync = now;
            self.audio_ctrl.sync_clock(
                self.dsp.track_gen,
                self.dsp.seek_epoch,
                self.clock.current_time(),
                self.clock.playback_rate(),
                false,
            );
        }

        // Smoothly decay visual offset easing bias without ever rewinding lyric time backward!
        if self.dsp.visual_offset_bias_sec.abs() > 0.001 {
            self.dsp.visual_offset_bias_sec =
                advance_visual_offset_bias(self.dsp.visual_offset_bias_sec, dt as f64);
        }

        // Smooth auto-hide fade when paused or stopped (arms a 1-shot Win32 timer for the 1.8s
        // pause delay so CPU stays 0% while waiting and still fades out reliably on SMTC players!)
        let paused_fade_target: f32;
        if self.source.playback_stopped {
            if self.ui.pause_fade_timer_armed {
                self.ui.pause_fade_timer_armed = false;
                actions.push(WindowAction::SetPauseFadeTimer(false));
            }
            paused_fade_target = 0.0;
            self.ui.paused_fade_alpha = (self.ui.paused_fade_alpha - dt * 4.2).max(0.0);
        } else if self.clock.is_playing {
            self.ui.paused_since = None;
            if self.ui.pause_fade_timer_armed {
                self.ui.pause_fade_timer_armed = false;
                actions.push(WindowAction::SetPauseFadeTimer(false));
            }
            paused_fade_target = 1.0;
            self.ui.paused_fade_alpha = (self.ui.paused_fade_alpha + dt * 4.5).min(1.0);
        } else {
            let ps = *self.ui.paused_since.get_or_insert(now);
            if self.cfg.auto_hide_when_paused {
                if ps.elapsed() > Duration::from_millis(1800) {
                    if self.ui.pause_fade_timer_armed {
                        self.ui.pause_fade_timer_armed = false;
                        actions.push(WindowAction::SetPauseFadeTimer(false));
                    }
                    paused_fade_target = 0.0;
                    self.ui.paused_fade_alpha = (self.ui.paused_fade_alpha - dt * 2.5).max(0.0);
                } else {
                    paused_fade_target = 1.0;
                    self.ui.paused_fade_alpha = 1.0;
                    if !self.ui.pause_fade_timer_armed {
                        self.ui.pause_fade_timer_armed = true;
                        actions.push(WindowAction::SetPauseFadeTimer(true));
                    }
                }
            } else {
                if self.ui.pause_fade_timer_armed {
                    self.ui.pause_fade_timer_armed = false;
                    actions.push(WindowAction::SetPauseFadeTimer(false));
                }
                paused_fade_target = 1.0;
                self.ui.paused_fade_alpha = 1.0;
            }
        }

        // Smooth Fade-on-Hover when locked click-through so user can read/click behind lyrics
        let hover_dim_target = if self.cfg.locked
            && self.cfg.fade_on_hover_locked
            && self.is_cursor_inside_window()
        {
            0.16
        } else {
            1.0
        };
        self.ui.hover_dim_alpha +=
            (hover_dim_target - self.ui.hover_dim_alpha) * (dt * 7.5).min(1.0);
        if (self.ui.hover_dim_alpha - hover_dim_target).abs() < 0.005 {
            self.ui.hover_dim_alpha = hover_dim_target;
        }

        let effective_time = self.effective_lyric_time();

        let prosody_active = self.cfg.prosody_enabled
            && self.cfg.auto_sync_with_audio
            && self.clock.is_playing
            && self.dsp.active_session_mode.is_some()
            && matches!(self.dsp.capture_state, AudioCaptureState::Listening { .. });
        let prosody = if prosody_active {
            crate::prosody::load_prosody(&self.shared_prosody)
        } else {
            Default::default()
        };

        let snap = RenderSnapshot {
            bubbles: &self.track.bubbles,
            lines: &self.track.lines,
            is_live_wall_mode: self.track.is_live_wall_mode,
            track_title: &self.track.title,
            track_artist: &self.track.artist,
            source_badge: &self.track.source_badge,
            status_hint: &self.track.status_hint,
            toast_text: &self.ui.toast_text,
            effective_time,
            now_sec,
            dt,
            is_playing: self.clock.is_playing,
            paused_fade_alpha: self.ui.paused_fade_alpha,
            paused_fade_target,
            hover_dim_alpha: self.ui.hover_dim_alpha,
            hover_dim_target,
            prosody,
            prosody_active,
            cfg: &self.cfg,
        };

        let needs_more = self.renderer.render(&snap);
        self.pacer.set_cap_60fps(self.renderer.is_using_warp());
        if !needs_more {
            self.stop_pacer();
            if !self.ui.was_idle_trimmed {
                self.renderer.trim_gpu_memory();
                self.ui.was_idle_trimmed = true;
            }
            // When paused with lyrics kept visible on screen, arm a lightweight 250ms Win32 timer
            // (0% GPU) solely to detect locked hover-dim or fullscreen game entry.
            let want_idle_poll = self.visible
                && !self.ui.fullscreen_hidden
                && self.ui.paused_fade_alpha > 0.005
                && ((self.cfg.locked && self.cfg.fade_on_hover_locked)
                    || self.cfg.auto_hide_fullscreen);
            if want_idle_poll != self.ui.idle_poll_timer_armed {
                self.ui.idle_poll_timer_armed = want_idle_poll;
                actions.push(WindowAction::SetIdlePollTimer(want_idle_poll));
            }
        } else {
            self.ui.was_idle_trimmed = false;
            if self.ui.idle_poll_timer_armed {
                self.ui.idle_poll_timer_armed = false;
                actions.push(WindowAction::SetIdlePollTimer(false));
            }
        }

        actions
    }

    /// Lightweight idle-only check triggered every 250ms while paused & visible.
    /// Does ZERO Direct2D rendering unless hover state or fullscreen state actually changes.
    pub fn poll_idle_state(&mut self) -> Vec<WindowAction> {
        if !self.visible || self.ui.fullscreen_hidden || self.clock.is_playing {
            if self.ui.idle_poll_timer_armed {
                self.ui.idle_poll_timer_armed = false;
                return vec![WindowAction::SetIdlePollTimer(false)];
            }
            return Vec::new();
        }
        let hover_target = if self.cfg.locked
            && self.cfg.fade_on_hover_locked
            && self.is_cursor_inside_window()
        {
            0.16
        } else {
            1.0
        };
        let hover_changed = (hover_target - self.ui.hover_dim_alpha).abs() > 0.005;
        let fs_changed = if self.cfg.auto_hide_fullscreen
            && !self.ui.in_size_move
            && self.ui.last_fs_check.elapsed() >= Duration::from_millis(1200)
        {
            self.ui.last_fs_check = Instant::now();
            let now_fs = is_fullscreen_app_active(self.hwnd);
            if now_fs != self.ui.in_fullscreen_app {
                self.ui.in_fullscreen_app = now_fs;
                true
            } else {
                false
            }
        } else {
            false
        };
        if hover_changed || fs_changed {
            self.ensure_pacer();
            self.tick_and_render()
        } else {
            Vec::new()
        }
    }
}
