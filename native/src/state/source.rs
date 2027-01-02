//! Playback-source arbitration, SMTC transitions, showcase and extension watchdog.

use super::*;

/// Generous watchdog timeout (5.2s) tolerates Chrome background-tab timer throttling
/// while still stopping quickly if a browser crashes without firing `tabs.onRemoved`.
pub(super) const EXT_WATCHDOG_MS: u64 = 5200;

/// Decides whether an incoming Windows SMTC snapshot should take ownership over an extension source.
/// - Active playing YouTube extension keeps priority while fresh.
/// - A paused YouTube tab NEVER blocks a DIFFERENT actively playing music track from SMTC!
pub(super) fn should_smtc_preempt_extension(
    ext_is_fresh: bool,
    ext_is_playing: bool,
    ext_track_sig: &str,
    snap_is_playing: bool,
    snap_is_stopped: bool,
    snap_track_sig: &str,
) -> bool {
    if !ext_is_fresh {
        return true;
    }
    if ext_is_playing {
        return false;
    }
    if snap_is_playing && !snap_is_stopped {
        return snap_track_sig != ext_track_sig;
    }
    false
}

/// A paused/ad heartbeat cannot take playback back from an active competing SMTC source.
pub(super) fn should_ignore_inactive_extension(
    source: &SourceArbitrationState,
    pkt: &ExtensionMediaPacket,
) -> bool {
    !source.ext_driving
        && (!pkt.is_playing || pkt.is_ad)
        && source.latest_smtc_snapshot.as_ref().is_some_and(|snap| {
            snap.is_playing && !snap.is_stopped
                && (!is_browser_smtc_app(&snap.source_app_id)
                    || track_signature(&snap.title, &snap.artist)
                        != track_signature(&pkt.title, &pkt.artist))
        })
}

/// Validates a client wall-clock timestamp so malformed/skewed browser timestamps never distort `MediaClock`.
pub(super) fn sanitize_client_timestamp_ms(ts_ms: Option<i64>) -> Option<i64> {
    let ts = ts_ms?;
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_millis() as i64;
    let delta = now_ms - ts;
    if (0..=2000).contains(&delta) {
        Some(ts)
    } else {
        None
    }
}

/// Returns true when SMTC snapshot position should be applied to `MediaClock`.
/// Timeline-less players (`last_updated_unix_ms == 0, position == 0.0`) must NOT snap the clock
/// back to `0:00` when paused, while valid non-zero paused positions or live timestamps still sync.
pub(crate) fn should_sync_smtc_position(
    last_updated_unix_ms: i64,
    is_playing: bool,
    position: f64,
) -> bool {
    last_updated_unix_ms > 0 || (!is_playing && position > 0.05)
}

/// Returns true when an expired extension session (> EXT_WATCHDOG_MS without keepalive) should
/// clear playback instead of leaving a dead paused tab frozen on screen.
pub(crate) fn should_clear_stale_ext_session(
    was_playing: bool,
    track_sig: &str,
    latest_smtc: Option<&SmtcSnapshot>,
) -> bool {
    if was_playing {
        return true;
    }
    let smtc_browser_paused = latest_smtc.is_some_and(|s| {
        !s.is_stopped && !s.is_playing && is_browser_smtc_app(&s.source_app_id)
            && !track_sig.is_empty() && track_signature(&s.title, &s.artist) == track_sig
    });
    !smtc_browser_paused
}

/// Checks whether a background-throttled browser YouTube session should still be protected
/// against a browser SMTC update (prevents Spotify Web / SoundCloud / Zing tabs from being swallowed!).
#[allow(clippy::too_many_arguments)]
pub(super) fn should_keep_browser_bg_protection(
    protected: bool,
    is_browser: bool,
    snap_playing: bool,
    snap_stopped: bool,
    is_yt_tracklist: bool,
    protected_sig: &str,
    protected_title: &str,
    snap_sig: &str,
    snap_title: &str,
) -> bool {
    if !protected || !is_browser || !snap_playing || snap_stopped {
        return false;
    }
    if snap_title.trim().is_empty() && snap_sig.is_empty() {
        return true;
    }
    if !protected_sig.is_empty() && snap_sig == protected_sig {
        return true;
    }
    if !protected_title.is_empty() && token_similarity(snap_title, protected_title) >= 0.55 {
        return true;
    }
    // For mix tracklists (`yttrk:`), the browser SMTC title is the parent compilation video title
    is_yt_tracklist && !protected_title.is_empty() && token_similarity(snap_title, protected_title) >= 0.35
}

pub(super) fn is_browser_smtc_app(app_id: &str) -> bool {
    let label = friendly_app_label(app_id);
    if matches!(
        label.as_str(),
        "Google Chrome" | "Microsoft Edge" | "Firefox" | "Brave" | "Opera" | "Vivaldi"
    ) {
        return true;
    }
    let low = app_id.to_ascii_lowercase();
    low.contains("chrome")
        || low.contains("msedge")
        || low.contains("firefox")
        || low.contains("brave")
        || low.contains("opera")
        || low.contains("vivaldi")
}

impl AppState {
    pub fn clear_stopped_playback(&mut self) {
        self.cancel_active_lookup();
        self.clock.reset(0.0, false, 0.0, 1.0);
        self.reset_track_lyric_state(true);
        self.track.title.clear();
        self.track.artist.clear();
        self.track.sig.clear();
        self.track.ctx = TrackContext::default();
        self.track.source_badge.clear();
        self.source.last_ext_video_id.clear();
        self.set_active_caption_video("");
        self.source.last_ext_update = None;
        self.source.ext_driving = false;
        self.source.browser_bg_protected = false;
        self.source.browser_bg_protected_sig.clear();
        self.source.browser_bg_protected_title.clear();
        self.source.active_ext_tab_id = None;
        self.source.active_ext_playing_at = None;
        self.audio_ctrl.stop_capture();
        self.dsp.worker_active = false;
        self.dsp.capture_state = AudioCaptureState::Idle;
        self.source.ext_has_captions = false;
        self.source.ext_cc_user_enabled = false;
        self.source.was_in_ad = false;
        self.track.has_manual_override = false;
        self.track.current_offset_ms = 0;
        self.track.current_time_map = LyricTimeMap::default();
        self.track.current_version_kind = VersionKind::Original;
        self.source.playback_stopped = true;
        self.track.status_hint =
            "Đang chờ nhạc từ YouTube / Spotify...\nChuột phải để chạy thử hoặc tùy chỉnh"
                .to_string();
        self.ensure_pacer();
    }

    pub fn apply_smtc_snapshot(&mut self, snap: SmtcSnapshot) {
        self.source.current_smtc_app_id = snap.source_app_id.clone();

        if snap.is_stopped {
            if !self.track.sig.is_empty() || !self.track.bubbles.is_empty() {
                self.clear_stopped_playback();
            }
            return;
        }

        self.source.playback_stopped = false;
        let sig = track_signature(&snap.title, &snap.artist);
        let dur_jumped = self.clock.duration > 5.0
            && snap.duration > 5.0
            && (snap.duration - self.clock.duration).abs() > 12.0;
        let changed = sig != self.track.sig || dur_jumped;

        if changed {
            self.cancel_active_lookup();
            self.reset_track_lyric_state(true);
            self.track.title = snap.title.clone();
            self.track.artist = snap.artist.clone();
            self.track.sig = sig.clone();
            self.track.current_version_kind = classify_version_kind(&detect_version_tags(
                &format!("{} {}", snap.title, snap.artist),
            ));
            self.source.ext_has_captions = false;
            self.source.ext_cc_user_enabled = false;
            self.track.has_manual_override = has_manual_override(&sig, snap.duration);
            self.source.last_ext_video_id.clear();
            self.set_active_caption_video("");
            self.track.current_time_map = self.cfg.get_track_time_map(&sig, snap.duration);
            self.track.current_offset_ms = self.track.current_time_map.offset_ms;
            self.track.source_badge = friendly_app_label(&snap.source_app_id);
            self.clock
                .reset(snap.position, snap.is_playing, snap.duration, snap.playback_rate);
            if snap.is_playing {
                let ts_opt = (snap.last_updated_unix_ms > 0).then_some(snap.last_updated_unix_ms);
                self.clock.sync_position(snap.position, ts_opt, true);
            }
            let ctx = TrackContext {
                title: snap.title,
                artist: snap.artist,
                album: snap.album,
                duration: snap.duration,
                manual_override: self.cfg.get_track_query_override(&sig),
                ..Default::default()
            };
            self.track.ctx = ctx.clone();
            self.trigger_async_lyrics_lookup(ctx, false);
        } else {
            let prev_dur = self.clock.duration;
            if snap.duration > 5.0 {
                self.clock.duration = snap.duration;
                if did_duration_become_known(prev_dur, snap.duration)
                    && self.on_duration_became_known("", snap.duration)
                {
                    let ctx = self.track.ctx.clone();
                    self.trigger_async_lyrics_lookup(ctx, false);
                }
            }
            let prev_rate = self.clock.playback_rate();
            self.clock.set_playback_rate(snap.playback_rate);
            let rate_changed = (self.clock.playback_rate() - prev_rate).abs() > 0.01;
            self.clock.set_playing(snap.is_playing);
            let mut synced_dsp = false;
            if should_sync_smtc_position(snap.last_updated_unix_ms, snap.is_playing, snap.position) {
                let prev_t = self.clock.current_time();
                let ts_opt = (snap.last_updated_unix_ms > 0).then_some(snap.last_updated_unix_ms);
                self.clock.sync_position(snap.position, ts_opt, false);
                if (self.clock.current_time() - prev_t).abs() > 1.0
                    && !self.dsp.active_session_key.is_empty()
                {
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
                    synced_dsp = true;
                }
            }
            if rate_changed && !synced_dsp && !self.dsp.active_session_key.is_empty() {
                self.dsp.last_clock_sync = Instant::now();
                self.audio_ctrl.sync_clock(
                    self.dsp.track_gen,
                    self.dsp.seek_epoch,
                    self.clock.current_time(),
                    self.clock.playback_rate(),
                    false,
                );
            }
        }

        self.ensure_pacer();
    }

    pub fn toggle_showcase(&mut self) -> Vec<WindowAction> {
        let mut actions = Vec::new();
        if self.source.showcase_active {
            self.source.showcase_active = false;
            self.source.showcase_prev_video_id.clear();
            self.source.showcase_prev_sig.clear();
            self.reset_track_lyric_state(true);
            self.set_active_caption_video("");
            self.track.sig.clear();
            self.source.last_ext_video_id.clear();
            if let Some(smtc_snap) = self
                .source
                .latest_smtc_snapshot
                .clone()
                .filter(|s| s.is_playing && !s.is_stopped)
            {
                self.source.ext_driving = false;
                self.source.last_ext_update = None;
                self.apply_smtc_snapshot(smtc_snap);
            } else {
                self.clear_stopped_playback();
            }
            self.show_toast("Đã tắt chạy thử · Quay lại tự bắt nhạc");
        } else {
            self.source.showcase_prev_video_id = self.source.last_ext_video_id.clone();
            self.source.showcase_prev_sig = self.track.sig.clone();
            self.source.showcase_active = true;
            self.cancel_active_lookup();
            self.reset_track_lyric_state(true);
            self.track.ctx = TrackContext::default();
            self.track.has_manual_override = false;
            self.set_active_caption_video("");
            if !self.visible {
                self.visible = true;
                if !self.ui.fullscreen_hidden {
                    actions.push(WindowAction::SetVisible(true));
                }
            }
            self.source.playback_stopped = false;
            self.track.is_live_wall_mode = false;
            self.track.title = "Đêm Cực Quang".to_string();
            self.track.artist = "Chế độ chạy thử · Enhanced LRC".to_string();
            self.track.sig = "showcase".to_string();
            self.track.source_badge = "Chạy thử".to_string();
            self.track.current_offset_ms = 0;
            self.track.current_time_map = LyricTimeMap::default();
            self.track.current_version_kind = VersionKind::Original;
            let synced = parse_lrc_full(SHOWCASE_ENHANCED_LRC, 35.0);
            self.track.bubbles = synced.bubbles;
            self.track.lines = synced.lines;
            self.renderer.clear_word_cache();
            self.clock.reset(0.0, true, 35.0, 1.0);
            self.ui.paused_since = None;
            self.ui.paused_fade_alpha = 1.0;
            self.show_toast("Đang chạy thử hiệu ứng lời nhạc (Enhanced LRC)");
        }
        self.ensure_pacer();
        actions
    }
}

impl AppState {
    pub(super) fn expire_extension_session_if_stale(&mut self) {
        // Smart Extension Watchdog:
        // If Chrome throttles a background YouTube tab past 5.2s while SMTC STILL shows Playing,
        // hand off smoothly to SMTC instead of leaving lyrics blank/stuck!
        if !self.source.showcase_active && self.source.ext_driving {
            let stale = self
                .source
                .last_ext_update
                .is_none_or(|t| t.elapsed() > Duration::from_millis(EXT_WATCHDOG_MS));
            if stale {
                let was_playing = self.clock.is_playing;
                let was_yt_tracklist = self.source.last_ext_video_id.starts_with("yttrk:");
                self.source.ext_driving = false;
                self.source.last_ext_update = None;
                self.source.active_ext_tab_id = None;
                self.source.active_ext_playing_at = None;
                if let Some(smtc_snap) = self
                    .source
                    .latest_smtc_snapshot
                    .clone()
                    .filter(|s| s.is_playing && !s.is_stopped)
                {
                    let smtc_sig = track_signature(&smtc_snap.title, &smtc_snap.artist);
                    let from_browser = is_browser_smtc_app(&smtc_snap.source_app_id);
                    let same_browser_tracklist =
                        was_yt_tracklist && !self.track.bubbles.is_empty() && from_browser;
                    let same_browser_online_lyrics = self.track.has_online_lyrics
                        && !self.track.bubbles.is_empty()
                        && from_browser
                        && (smtc_sig == self.track.sig
                            || token_similarity(&smtc_snap.title, &self.track.title) >= 0.60
                            || (!self.track.resolved_title.is_empty()
                                && token_similarity(&smtc_snap.title, &self.track.resolved_title)
                                    >= 0.60));
                    if same_browser_tracklist {
                        // Throttled background YouTube mix tab: preserve active tracklist song & block SMTC clobber!
                        self.source.browser_bg_protected = true;
                        self.source.browser_bg_protected_sig = smtc_sig.clone();
                        self.source.browser_bg_protected_title = smtc_snap.title.clone();
                        self.clock.set_playing(true);
                        self.clock.set_playback_rate(smtc_snap.playback_rate);
                    } else if same_browser_online_lyrics
                        || (smtc_sig == self.track.sig && !self.track.bubbles.is_empty())
                    {
                        // Same song still playing in throttled browser tab -> keep ContentID lyrics & sync from SMTC!
                        self.source.browser_bg_protected = from_browser;
                        self.source.browser_bg_protected_sig = smtc_sig.clone();
                        self.source.browser_bg_protected_title = smtc_snap.title.clone();
                        self.clock.set_playing(true);
                        self.clock.set_playback_rate(smtc_snap.playback_rate);
                        if smtc_snap.last_updated_unix_ms > 0 {
                            self.clock.sync_position(
                                smtc_snap.position,
                                Some(smtc_snap.last_updated_unix_ms),
                                false,
                            );
                        }
                    } else {
                        self.source.browser_bg_protected = false;
                        self.source.browser_bg_protected_sig.clear();
                        self.source.browser_bg_protected_title.clear();
                        self.apply_smtc_snapshot(smtc_snap);
                    }
                } else if should_clear_stale_ext_session(
                    was_playing,
                    &self.track.sig,
                    self.source.latest_smtc_snapshot.as_ref(),
                ) {
                    self.clear_stopped_playback();
                }
            }
        }
    }
}
