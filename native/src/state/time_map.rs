//! Time-map mutation, persistence staging and duration-scoped restoration helpers.

use super::*;

pub(crate) fn reset_track_time_anchors(track: &mut TrackSessionState, reset_rate: bool) -> bool {
    track.current_time_map.anchors.clear();
    track.drift_warning = None;
    let mut restore_online = false;
    if reset_rate {
        let was_cc_map =
            track.current_time_map.effective_auto_sync_source() == AutoSyncSource::YoutubeCc;
        track.current_time_map.lyric_rate = 1.0;
        track.current_time_map.offset_ms = 0;
        track.current_offset_ms = 0;
        if !track.cc_sources.is_empty() || track.plain_upgraded_by_cc {
            track.cc_sources.clear();
            track.plain_upgraded_by_cc = false;
            track.last_auto_aligned_key.clear();
            track.sync_status_badge.clear();
            restore_online = track.has_online_lyrics;
        } else if was_cc_map {
            track.last_auto_aligned_key.clear();
            track.sync_status_badge.clear();
        }
    }
    track
        .current_time_map
        .set_auto_synced(AutoSyncSource::None);
    restore_online
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum TimeMapMutation {
    SetOffsetMs(i32),
    SetLyricRate(f64),
    AnchorLine { media_sec: f64, lyric_sec: f64 },
    ClearAnchors { reset_rate: bool },
    DisableAutoSync(AutoSyncSource),
}

#[derive(Debug, Default, PartialEq)]
pub(crate) struct TimeMapMutationResult {
    pub changed: bool,
    pub config_dirty: bool,
    pub restore_online_candidate: bool,
    pub word_timings_restored: bool,
    pub solved_rate: Option<f64>,
}

pub(crate) fn update_sync_badge_after_time_map_change(track: &mut TrackSessionState) {
    let stale_cc_badge = track.cc_sources.is_empty()
        && track.current_time_map.effective_auto_sync_source() != AutoSyncSource::YoutubeCc
        && (track.sync_status_badge.starts_with("🎯")
            || track.sync_status_badge.starts_with("CC chưa đủ tin cậy"));
    if track.sync_status_badge.starts_with("⚠")
        || track.sync_status_badge.starts_with("🎧 DSP:")
        || stale_cc_badge
    {
        track.sync_status_badge.clear();
    }
}

pub(crate) fn stage_time_map_in_config(
    cfg: &mut AppConfig,
    track: &TrackSessionState,
    video_id: &str,
    duration: f64,
    showcase_active: bool,
) -> bool {
    if (track.sig.is_empty() && video_id.trim().is_empty())
        || showcase_active
        || track.sig == "showcase"
    {
        return false;
    }
    // Hybrid CC / plain-upgraded lines are already shifted into video time.
    // Never persist video-domain offsets/anchors into studio `track_time_maps`
    // (which would double-shift or block CC on restart); Save .lrc exports them permanently.
    if !track.cc_sources.is_empty() || track.plain_upgraded_by_cc {
        return false;
    }
    if track.current_time_map.effective_auto_sync_source() == AutoSyncSource::YoutubeCc {
        if !track.last_auto_aligned_key.starts_with("cc2|") {
            return false;
        }
        return cfg.set_cc_v2_time_map(&track.last_auto_aligned_key, &track.current_time_map);
    }
    let vid = video_id.trim();
    let unchanged = if !vid.is_empty() && !vid.starts_with("ytm:") {
        let key = format!("vid:{vid}");
        if track.current_time_map.is_identity() {
            !cfg.track_time_maps.contains_key(&key)
        } else {
            cfg.track_time_maps.get(&key) == Some(&track.current_time_map)
        }
    } else {
        let scoped = crate::providers::track_offset_key(&track.sig, duration);
        if track.current_time_map.is_identity() {
            !cfg.track_time_maps.contains_key(&scoped) && !cfg.track_time_maps.contains_key(&track.sig)
        } else {
            cfg.track_time_maps.get(&scoped) == Some(&track.current_time_map)
        }
    };
    if unchanged {
        return false;
    }
    cfg.set_track_time_map_for(vid, &track.sig, duration, &track.current_time_map);
    true
}

/// Unified state transition for every time-map edit (offset slider/hotkey/tray, rate slider/preset,
/// Tap-Sync/anchor, reset, and toggling CC/DSP auto-sync OFF):
/// 1. Invalidates pending async CC alignment so stale replies cannot overwrite the edit.
/// 2. Flushes (or deletes on full reset) the DSP word cache on the OLD timeline BEFORE mutating the map,
///    then restores original word timings & resets word-cache state.
/// 3. Mutates `current_time_map` & keeps `current_offset_ms` in lockstep (preserving user manual edits
///    when toggling CC/DSP off).
/// 4. Clears `drift_warning` and updates `sync_status_badge` from the new map.
/// 5. Resets Audio DSP session (bumps `track_gen`, clears `session_time_map`, `pause_hold_sec`, etc.).
/// 6. Stages updated map in `AppConfig` without persisting ephemeral Hybrid video-domain offsets.
#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_time_map_mutation_core(
    track: &mut TrackSessionState,
    dsp: &mut DspSessionState,
    cfg: &mut AppConfig,
    alignment: &mut AlignmentWorker,
    video_id: &str,
    duration: f64,
    showcase_active: bool,
    word_cache_dir: &std::path::Path,
    fallback_word_cache_key: Option<String>,
    mutation: TimeMapMutation,
) -> TimeMapMutationResult {
    match mutation {
        TimeMapMutation::SetLyricRate(raw) => {
            let next = LyricTimeMap::sanitize_lyric_rate(raw);
            if (next - track.current_time_map.lyric_rate).abs() < 0.002
                && dsp.session_time_map.is_none()
                && track.drift_warning.is_none()
            {
                return TimeMapMutationResult::default();
            }
        }
        TimeMapMutation::DisableAutoSync(AutoSyncSource::YoutubeCc) => {
            alignment.invalidate();
            track.last_auto_aligned_key.clear();
            // Preserve user manual edits (including manual offset/anchors tweaked on top of Hybrid CC)
            if track.current_time_map.is_user_customized() {
                return TimeMapMutationResult::default();
            }
            let needs_reset = track.current_time_map.effective_auto_sync_source()
                == AutoSyncSource::YoutubeCc
                || !track.cc_sources.is_empty()
                || track.plain_upgraded_by_cc;
            if !needs_reset {
                return TimeMapMutationResult::default();
            }
        }
        TimeMapMutation::DisableAutoSync(AutoSyncSource::AudioDsp) => {}
        TimeMapMutation::DisableAutoSync(_) => return TimeMapMutationResult::default(),
        TimeMapMutation::SetOffsetMs(_)
        | TimeMapMutation::AnchorLine { .. }
        | TimeMapMutation::ClearAnchors { .. } => {}
    }

    alignment.invalidate();

    // Flush or delete word cache on the OLD timeline before mutating `current_time_map`
    if matches!(mutation, TimeMapMutation::ClearAnchors { reset_rate: true }) {
        let key_opt = if !dsp.word_cache_key.is_empty() {
            Some(dsp.word_cache_key.clone())
        } else {
            fallback_word_cache_key
        };
        if let Some(key) = key_opt {
            delete_dsp_word_cache_in(word_cache_dir, &key);
        }
    } else if track.drift_warning.is_none() {
        let total_audible = dsp.session_audible_sec + dsp.worker_audible_sec;
        let saved = flush_dsp_word_cache_in(
            word_cache_dir,
            &dsp.word_cache_key,
            &mut dsp.word_cache_complete,
            dsp.eligible_line_count,
            &mut dsp.session_learned_words,
            total_audible,
            &mut dsp.word_attempt_recorded,
        );
        if saved {
            logger::log_info(&format!(
                "DSP word cache flushed: key={} words={}/{} complete={}",
                dsp.word_cache_key,
                dsp.learned_confidences.len(),
                dsp.eligible_line_count,
                dsp.word_cache_complete
            ));
        }
    }
    let word_timings_restored = restore_word_timings(&mut track.bubbles, &mut dsp.source_word_timings);
    dsp.reset_word_cache_state();

    let mut restore_online_candidate = false;
    let mut solved_rate = None;

    match mutation {
        TimeMapMutation::SetOffsetMs(raw) => {
            let next = raw.clamp(MIN_OFFSET_MS, MAX_OFFSET_MS);
            track.current_time_map.set_offset_ms(next);
            track.current_offset_ms = track.current_time_map.offset_ms;
        }
        TimeMapMutation::SetLyricRate(raw) => {
            let next = LyricTimeMap::sanitize_lyric_rate(raw);
            track.current_time_map.set_lyric_rate(next);
            track.current_offset_ms = track.current_time_map.offset_ms;
        }
        TimeMapMutation::AnchorLine {
            media_sec,
            lyric_sec,
        } => {
            solved_rate = track
                .current_time_map
                .add_or_update_anchor(media_sec, lyric_sec);
            track.current_offset_ms = track.current_time_map.offset_ms;
        }
        TimeMapMutation::ClearAnchors { reset_rate } => {
            restore_online_candidate = reset_track_time_anchors(track, reset_rate);
        }
        TimeMapMutation::DisableAutoSync(AutoSyncSource::YoutubeCc) => {
            track.current_time_map = LyricTimeMap::default();
            track.current_offset_ms = 0;
            track.cc_sources.clear();
            track.plain_upgraded_by_cc = false;
            track.last_auto_aligned_key.clear();
            restore_online_candidate = track.has_online_lyrics;
        }
        TimeMapMutation::DisableAutoSync(AutoSyncSource::AudioDsp) => {
            if !track.current_time_map.is_user_customized()
                && reset_time_map_if_source_matches(
                    &mut track.current_time_map,
                    AutoSyncSource::AudioDsp,
                )
            {
                track.current_offset_ms = 0;
            }
        }
        TimeMapMutation::DisableAutoSync(_) => {}
    }

    track.drift_warning = None;
    update_sync_badge_after_time_map_change(track);
    dsp.reset_session();

    let config_dirty = stage_time_map_in_config(cfg, track, video_id, duration, showcase_active);
    TimeMapMutationResult {
        changed: true,
        config_dirty,
        restore_online_candidate,
        word_timings_restored,
        solved_rate,
    }
}

/// Resets auto-synced (`AudioDsp` / `YoutubeCc` / `CrossProvider`) time maps when refetching
/// or changing query override so stale offsets never stick to newly fetched lyrics, while
/// preserving user-customized manual edits.
pub(crate) fn reset_auto_synced_time_map_for_new_lyrics(
    track: &mut TrackSessionState,
    cfg: &mut AppConfig,
    video_id: &str,
    duration: f64,
    showcase_active: bool,
) -> bool {
    if track.current_time_map.is_user_customized()
        || track.current_time_map.effective_auto_sync_source() == AutoSyncSource::None
    {
        return false;
    }
    track.current_time_map = LyricTimeMap::default();
    track.current_offset_ms = 0;
    stage_time_map_in_config(cfg, track, video_id, duration, showcase_active)
}

/// Clears manual override state on `CMD_CLEAR_OVERRIDE`, resetting timing map & caption state.
pub(crate) fn apply_cleared_override_state(
    track: &mut TrackSessionState,
    source: &mut SourceArbitrationState,
    cfg: &mut AppConfig,
    duration: f64,
) -> bool {
    track.has_manual_override = false;
    source.ext_has_captions = false;
    track.current_time_map = LyricTimeMap::default();
    track.current_offset_ms = 0;
    stage_time_map_in_config(cfg, track, &source.last_ext_video_id, duration, source.showcase_active)
}

/// Returns true when a track's duration transitioned from unknown (`<= 5s`) to a real length (`> 5s`).
pub(crate) fn did_duration_become_known(prev_dur: f64, next_dur: f64) -> bool {
    prev_dur <= 5.0 && next_dur > 5.0
}

/// Reloads duration-bucketed override & time map when duration transitions `0 -> real`.
/// Preserves any user-customized map already applied; returns `true` when lyrics lookup should re-run.
pub(crate) fn apply_duration_became_known(
    track: &mut TrackSessionState,
    cfg: &AppConfig,
    video_id: &str,
    new_dur: f64,
) -> bool {
    track.ctx.duration = new_dur;
    let mut should_relookup = false;
    if !track.has_manual_override && has_manual_override_for(video_id, &track.sig, new_dur) {
        track.has_manual_override = true;
        should_relookup = true;
    }
    if track.current_time_map.is_identity() {
        let loaded = cfg.get_track_time_map_for(video_id, &track.sig, new_dur);
        if !loaded.is_identity() {
            track.current_time_map = loaded;
            track.current_offset_ms = track.current_time_map.offset_ms;
            should_relookup = !track.ctx.title.is_empty();
        }
    }
    if (!track.has_online_lyrics || track.lookup_in_flight) && !track.ctx.title.is_empty() {
        should_relookup = true;
    }
    should_relookup
}

/// Resets `map` back to identity iff its effective auto-sync provenance matches `target`.
/// Guarantees toggling YT CC OFF never wipes an Audio DSP lock and vice versa.
pub(crate) fn reset_time_map_if_source_matches(
    map: &mut LyricTimeMap,
    target: AutoSyncSource,
) -> bool {
    if map.effective_auto_sync_source() == target {
        *map = LyricTimeMap::default();
        true
    } else {
        false
    }
}

pub(crate) fn apply_dsp_offset_preserving_session_drops(
    persisted: &mut LyricTimeMap,
    session: &mut Option<LyricTimeMap>,
    new_offset_ms: i32,
) {
    persisted.offset_ms = new_offset_ms;
    persisted.set_auto_synced(AutoSyncSource::AudioDsp);
    if let Some(ref mut sess) = session {
        sess.offset_ms = new_offset_ms;
        sess.set_auto_synced(AutoSyncSource::AudioDsp);
    }
}

pub(crate) fn apply_saved_warped_override_reset(
    track: &mut TrackSessionState,
    dsp: &mut DspSessionState,
) {
    dsp.reset_session();
    track.candidate_pool.clear();
    track.candidate_cc_scores.clear();
    track.active_candidate_idx = 0;
    track.user_picked_candidate = false;
    track.plain_upgraded_by_cc = false;
    track.pending_provider_sync_hint = None;
    track.sync_status_badge.clear();
    track.drift_warning = None;
    track.cc_sources.clear();
    track.last_auto_aligned_key.clear();
    track.current_time_map = LyricTimeMap::default();
    track.current_offset_ms = 0;
    track.has_manual_override = true;
    track.has_online_lyrics = false;
    track.is_reference_fallback = false;
    track.reference_orig_duration = None;
}
