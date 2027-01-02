mod alignment;
pub use alignment::AlignmentWorker;
mod events;
mod menu_actions;
mod remote;
mod types;

pub use types::*;

use crate::align::{
    align_synced_to_cc_prepared, score_candidate_against_cc_prepared,
    PreparedCcIndex,
};
use crate::audio_capture::{
    AudioCaptureController, AudioCaptureState, DspSessionMode, DspSyncEvent, DspTrackSession,
};
use crate::bridge_http::{
    AppRemoteState, BridgeControlRequest, CandidateChoiceInfo, DiagnosticsResponse,
    ExtensionMediaPacket, RemoteControlPatch, SyncPreviewLine,
};
use crate::clock::{AutoSyncSource, LyricTimeMap, MediaClock, MAX_OFFSET_MS, MIN_OFFSET_MS};
use crate::config::{
    app_data_dir, cache_dir, dsp_word_cache_dir, is_autostart_enabled, normalize_hex_color,
    resolve_cache_dir, save_config, set_autostart_enabled, AppConfig, DisplayMode, ThemeId,
};
use crate::dsp_sync::{
    delete_dsp_word_cache_in, dsp_word_cache_key, load_dsp_word_cache_in,
    apply_learned_line_to_lyrics, save_dsp_word_cache_in, CachedLineWords, DspLockKind,
    DspWordCacheEntry, LearnedLineUpdate, PauseGateEvent, DSP_WORD_CACHE_MIN_AUDIBLE_SEC,
};
use crate::logger;
use crate::lrc::{
    apply_line_relative_word_timings, compute_organic_flow_x, compute_word_emphasis,
    detect_lyric_format, export_warped_lrc, get_launch_seed, lrc_has_enhanced_word_tags,
    parse_any_lyrics, parse_lrc_full, parse_youtube_captions_full, split_line_into_words,
    stagger_flow_x, LyricFormat, LyricWordBubble, SyncedLine, YoutubeCaptionCue,
    SHOWCASE_ENHANCED_LRC,
};
use crate::lyrics::{
    clear_cached_entry_for_ctx, clear_manual_override_for, has_manual_override,
    has_manual_override_for, save_manual_override_for, track_signature, LyricsFetcher,
    MatchOutcome, MatchedLyrics,
};
use crate::menu::{
    MenuSnapshot, CMD_CHECK_UPDATE, CMD_CLEAR_OVERRIDE, CMD_CORNER_BL, CMD_CORNER_BR,
    CMD_CORNER_TL, CMD_CORNER_TR, CMD_MODE_KARAOKE, CMD_MODE_KINETIC, CMD_MODE_SCROLL,
    CMD_OFFSET_M100, CMD_OFFSET_M1000, CMD_OFFSET_P100, CMD_OFFSET_P1000, CMD_OFFSET_ZERO,
    CMD_OPEN_DATA_DIR, CMD_OPEN_RELEASE, CMD_QUIT, CMD_REFETCH_LYRICS, CMD_REMIX_CLEAR_ANCHORS,
    CMD_REMIX_TAP_SYNC, CMD_SMTC_AUTO, CMD_SMTC_BLOCK_CURRENT, CMD_SMTC_CLEAR_BLOCKED,
    CMD_SMTC_PIN_BASE, CMD_SMTC_PIN_MAX, CMD_TOGGLE_LOCK, CMD_TOGGLE_PLAY, CMD_TOGGLE_SHOWCASE,
    CMD_TOGGLE_TRANSLATION, CMD_TOGGLE_VISIBLE,
};
use crate::providers::kugou::decrypt_kugou_krc_bytes;
use crate::providers::metadata::TrackContext;
use crate::providers::{classify_version_kind, detect_version_tags, token_similarity, VersionKind};
use crate::renderer::{Direct2DRenderer, RenderSnapshot};
use crate::smtc::{friendly_app_label, SmtcController, SmtcSnapshot};
use crate::updater::{self, UpdateEvent, UpdateStage, CURRENT_VERSION, GITHUB_REPO};
use crate::window::{
    compute_corner_pos, is_fullscreen_app_active, VsyncPacer, WakeSender, WindowAction,
};
use std::collections::HashMap;
use std::fs;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedReceiver;
use windows::Win32::Foundation::{HINSTANCE, HWND, POINT, RECT};
use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetWindowRect};

/// Generous watchdog timeout (5.2s) tolerates Chrome background-tab timer throttling
/// while still stopping quickly if a browser crashes without firing `tabs.onRemoved`.
const EXT_WATCHDOG_MS: u64 = 5200;

/// Decides whether an incoming Windows SMTC snapshot should take ownership over an extension source.
/// - Active playing YouTube extension keeps priority while fresh.
/// - A paused YouTube tab NEVER blocks a DIFFERENT actively playing music track from SMTC!
fn should_smtc_preempt_extension(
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

/// Extracts only the newly appended trailing words from rolling 2-line YouTube DOM captions
/// by finding the longest case-insensitive suffix/prefix word overlap.
fn extract_new_live_caption_words(prev: &str, curr: &str) -> Vec<String> {
    let curr_words = split_line_into_words(curr);
    if curr_words.is_empty() {
        return Vec::new();
    }
    let prev_words = split_line_into_words(prev);
    if prev_words.is_empty() {
        return curr_words;
    }

    let max_overlap = prev_words.len().min(curr_words.len());
    for overlap in (1..=max_overlap).rev() {
        let matched = prev_words[prev_words.len() - overlap..]
            .iter()
            .zip(&curr_words[..overlap])
            .all(|(a, b)| a.eq_ignore_ascii_case(b));
        if matched {
            return curr_words[overlap..].to_vec();
        }
    }
    curr_words
}

pub struct LyricsReadyMsg {
    pub lookup_token: u64,
    pub outcome: MatchOutcome,
}

#[derive(Debug, Clone)]
pub struct ReferenceCc {
    pub video_id: String,
    pub cues: Vec<YoutubeCaptionCue>,
    pub lang: Option<String>,
    pub is_asr: bool,
}

fn provider_display_name(provider: &str) -> &'static str {
    let p = provider.strip_prefix("cache:").unwrap_or(provider);
    match p {
        "override" => "LRC Cục Bộ",
        "amll_ttml" => "AMLL TTML",
        "netease_yrc" => "NetEase YRC",
        "netease" => "NetEase",
        "qqmusic" => "QQ Music",
        "kugou_krc" => "Kugou KRC",
        "kugou" => "Kugou",
        "lrclib_exact" | "lrclib_cleaned" => "LRCLIB",
        "lrclib_plain" => "LRCLIB (Thuần)",
        _ => "Online",
    }
}

fn format_display_badge(m: &MatchedLyrics, is_manual_override: bool, forced_cc: bool) -> String {
    let mut badge = match m.provider.as_str() {
        "override" => "LRC Cục Bộ".to_string(),
        "amll_ttml" => "AMLL TTML".to_string(),
        "netease_yrc" => "NetEase YRC".to_string(),
        "kugou_krc" => "Kugou KRC".to_string(),
        "qqmusic" => {
            if m.secondary_lrc.is_some() {
                "QQ Music (+Dịch)".to_string()
            } else {
                "QQ Music".to_string()
            }
        }
        "cache:amll_ttml" => "Cache (AMLL)".to_string(),
        "cache:netease_yrc" => "Cache (NetEase YRC)".to_string(),
        "cache:netease" => "Cache (NetEase)".to_string(),
        "cache:qqmusic" => "Cache (QQ Music)".to_string(),
        "cache:kugou_krc" => "Cache (Kugou KRC)".to_string(),
        "cache:kugou" => "Cache (Kugou)".to_string(),
        "cache:lrclib_plain" => {
            if forced_cc {
                "LRCLIB + YT CC".to_string()
            } else {
                "Cache (Ước lượng)".to_string()
            }
        }
        p if p.starts_with("cache") => "Cache (LRCLIB)".to_string(),
        "netease" => {
            if m.secondary_lrc.is_some() {
                "NetEase (+Dịch)".to_string()
            } else {
                "NetEase".to_string()
            }
        }
        "kugou" => "Kugou".to_string(),
        "lrclib_plain" => {
            if forced_cc {
                "LRCLIB + YT CC".to_string()
            } else {
                "LRCLIB (Ước lượng)".to_string()
            }
        }
        _ => "LRCLIB".to_string(),
    };
    if m.is_reference_fallback && !is_manual_override {
        badge.push_str(" · Lời gốc");
    }
    badge
}

fn format_label(fmt: LyricFormat) -> &'static str {
    match fmt {
        LyricFormat::Ttml => "TTML",
        LyricFormat::Yrc => "YRC",
        LyricFormat::Krc => "KRC",
        LyricFormat::Lrc => "LRC",
        LyricFormat::Plain => "Thuần",
    }
}

/// Validates a client wall-clock timestamp so malformed/skewed browser timestamps never distort `MediaClock`.
fn sanitize_client_timestamp_ms(ts_ms: Option<i64>) -> Option<i64> {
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

/// Pure helper deciding whether incoming CC should replace an existing `ReferenceCc` for the same video.
fn should_upgrade_ref_cc(
    existing: Option<&ReferenceCc>,
    video_id: &str,
    incoming_is_asr: bool,
    incoming_len: usize,
) -> bool {
    if incoming_len == 0 || video_id.is_empty() {
        return false;
    }
    match existing {
        None => true,
        Some(cur) if cur.video_id != video_id => true,
        // Manual CC ALWAYS upgrades Auto-ASR!
        Some(cur) if cur.is_asr && !incoming_is_asr => true,
        // Never downgrade Manual CC back to Auto-ASR
        Some(cur) if !cur.is_asr && incoming_is_asr => false,
        // Same tier: upgrade if substantially more cues arrived
        Some(cur) => incoming_len > cur.cues.len() + 3,
    }
}

pub(super) fn should_replace_ref_cc(
    existing: Option<&ReferenceCc>,
    video_id: &str,
    incoming_is_asr: bool,
    incoming_lang: Option<&str>,
    incoming_cues: &[YoutubeCaptionCue],
) -> bool {
    should_upgrade_ref_cc(existing, video_id, incoming_is_asr, incoming_cues.len())
        || existing.is_some_and(|old| {
            old.video_id == video_id
                && old.is_asr == incoming_is_asr
                && (old.lang.as_deref() != incoming_lang || incoming_cues.len() >= old.cues.len())
                && alignment::fingerprint(&old.cues, old.lang.as_deref(), old.is_asr)
                    != alignment::fingerprint(incoming_cues, incoming_lang, incoming_is_asr)
        })
}

pub(super) fn reset_track_time_anchors(track: &mut TrackSessionState, reset_rate: bool) -> bool {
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

/// Returns true when incoming YouTube CC fallback cues should immediately replace displayed fallback captions.
pub(crate) fn should_apply_fallback_cc_immediately(
    bubbles_empty: bool,
    ext_has_captions: bool,
    has_online_lyrics: bool,
    lookup_in_flight: bool,
) -> bool {
    !has_online_lyrics && !lookup_in_flight && (bubbles_empty || ext_has_captions)
}

pub(super) fn apply_worker_none_fallbacks(
    track: &mut TrackSessionState,
    duration: f64,
    last_ext_video_id: &str,
    auto_sync_with_cc: bool,
    force: bool,
) -> Option<String> {
    if force
        || !track.has_online_lyrics
        || track.candidate_pool.is_empty()
        || track.has_manual_override
        || track.current_time_map.is_user_customized()
        || track.drift_warning.is_some()
    {
        return None;
    }
    let active_cand = &track.candidate_pool[track.active_candidate_idx];
    if active_cand.is_plain {
        track.sync_status_badge = "Lời thuần (ước lượng thời gian)".into();
        return None;
    }
    let source = track.current_time_map.effective_auto_sync_source();
    // A verified media-domain map may be identity (e.g. Hybrid). Never apply a
    // studio-to-studio offset or a duration ratio on top of a CC or DSP lock.
    if matches!(source, AutoSyncSource::YoutubeCc | AutoSyncSource::AudioDsp) {
        return None;
    }
    let estimated_rate = if track.is_reference_fallback
        && track.current_version_kind == VersionKind::LinearTempoShift
    {
        track.reference_orig_duration
            .and_then(|od| LyricTimeMap::estimate_linear_tempo_rate(od, duration))
    } else {
        None
    };
    // Peer offsets describe the reference studio clock, not the speed-shifted video.
    // An explicit linear edit with known reference duration takes precedence.
    if let Some(hint) = track.pending_provider_sync_hint.clone().filter(|_| estimated_rate.is_none()) {
        track.current_time_map = hint.time_map;
        track.current_offset_ms = track.current_time_map.offset_ms;
        track.sync_status_badge = hint.summary_label;
        return None;
    }
    if active_cand.consensus_count >= 1 {
        track.sync_status_badge =
            format!("✓ Đồng thuận {} nguồn", active_cand.consensus_count + 1);
    } else if !last_ext_video_id.is_empty()
        && auto_sync_with_cc
        && track.cc_fetch_state == "pot_gated"
        && track.ref_cc.is_none()
    {
        track.sync_status_badge = "⚠ Bật nút CC trên YouTube 1s để tự căn giờ".to_string();
    } else if !track.sync_status_badge.starts_with("CC chưa đủ tin cậy") {
        track.sync_status_badge.clear();
    }
    if track.is_reference_fallback && track.current_time_map.is_identity() {
        if track.current_version_kind == VersionKind::LinearTempoShift {
            if let Some(auto_rate) = estimated_rate {
                track.current_time_map.lyric_rate = LyricTimeMap::sanitize_lyric_rate(auto_rate);
                track
                    .current_time_map
                    .set_auto_synced(AutoSyncSource::CrossProvider);
                return Some(format!(
                    "Tự chỉnh nhịp Speed Up/Slowed: {:.2}x (Ctrl+Alt+T để neo)",
                    auto_rate
                ));
            }
        } else if track.current_time_map.anchors.is_empty()
            && (track.current_time_map.lyric_rate - 1.0).abs() < 0.01
        {
            return Some(
                "Đang dùng lời gốc cho Remix · Bấm Ctrl+Alt+T hoặc Popup để neo nhịp".to_string(),
            );
        }
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CcPolicyDecision {
    ApplyImmediately,
    BufferAsFallback,
    Ignore,
}

fn has_ascii_word(haystack_lower: &str, word: &str) -> bool {
    let mut start = 0;
    while let Some(rel) = haystack_lower[start..].find(word) {
        let pos = start + rel;
        let end = pos + word.len();
        let left_ok = pos == 0
            || !haystack_lower[..pos]
                .chars()
                .next_back()
                .is_some_and(char::is_alphanumeric);
        let right_ok = end == haystack_lower.len()
            || !haystack_lower[end..]
                .chars()
                .next()
                .is_some_and(char::is_alphanumeric);
        if left_ok && right_ok {
            return true;
        }
        start = pos + 1;
    }
    false
}

fn looks_like_music_video(pkt: &ExtensionMediaPacket, ctx: &TrackContext) -> bool {
    if pkt.video_id.starts_with("ytm:") || pkt.video_id.starts_with("yttrk:") {
        return true;
    }
    if ctx.music_attribution.is_some() || !ctx.music_attributions.is_empty() {
        return true;
    }
    let cat_lower = ctx
        .video_category
        .as_deref()
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_default();
    if cat_lower == "music" {
        return true;
    }
    // Explicitly non-music YouTube categories (talks, tutorials, news, gaming, tech...)
    if matches!(
        cat_lower.as_str(),
        "education"
            | "science & technology"
            | "news & politics"
            | "howto & style"
            | "gaming"
            | "sports"
            | "autos & vehicles"
            | "pets & animals"
            | "nonprofits & activism"
    ) {
        return false;
    }
    if pkt
        .source_site
        .as_deref()
        .is_some_and(|s| s.contains("music.youtube"))
    {
        return true;
    }
    // If VIDEO_META hasn't delivered category yet on a song-length video (<= 9 min),
    // treat as potential music so YouTube CC never preempts online lyric lookup prematurely!
    if ctx.video_category.is_none() && ctx.duration > 30.0 && ctx.duration <= 540.0 {
        return true;
    }
    let lower = ctx.title.to_lowercase();
    let has_explicit_music_cue = has_ascii_word(&lower, "mv")
        || has_ascii_word(&lower, "lyric")
        || has_ascii_word(&lower, "lyrics")
        || has_ascii_word(&lower, "vietsub")
        || has_ascii_word(&lower, "remix")
        || has_ascii_word(&lower, "cover")
        || has_ascii_word(&lower, "ost")
        || has_ascii_word(&lower, "karaoke")
        || has_ascii_word(&lower, "acoustic")
        || has_ascii_word(&lower, "lofi")
        || has_ascii_word(&lower, "nightcore")
        || has_ascii_word(&lower, "vinahouse")
        || has_ascii_word(&lower, "official audio")
        || has_ascii_word(&lower, "official video")
        || lower.contains("nhạc")
        || ctx.title.contains('「')
        || ctx.title.contains('『')
        || ctx.title.contains('《');
    if has_explicit_music_cue {
        return true;
    }
    // Generic separators (" - " / " | ") only imply a song when the category isn't a talk/vlog/entertainment category
    // and duration is song-like (<= 9 min), so podcasts like "How to host a podcast | Ep. 42" stay non-music!
    let is_ambiguous_non_music_cat = matches!(
        cat_lower.as_str(),
        "people & blogs" | "entertainment" | "comedy" | "film & animation"
    );
    !is_ambiguous_non_music_cat
        && ctx.duration <= 540.0
        && (lower.contains(" - ") || lower.contains(" | "))
}

/// Decides how incoming YouTube captions should interact with online synced lyrics:
/// - Music videos -> NEVER cancel/overwrite online synced lyrics!
///   * Background proactive ASR (`!cc_user_enabled`) -> keep hidden in `ref_cc` for auto-sync only (`Ignore`).
///   * Manual CC OR user-enabled CC (`cc_user_enabled`) -> buffer as fallback (`BufferAsFallback`) so
///     online lyrics ALWAYS win if found, and if no online lyrics exist, YouTube CC displays immediately!
/// - Non-music spoken videos (talks/podcasts/tutorials) -> apply immediately in Tier 1 (both Manual CC & Auto-ASR).
fn decide_cc_policy(cc_user_enabled: bool, cc_is_asr: bool, is_music: bool) -> CcPolicyDecision {
    if is_music {
        if cc_is_asr && !cc_user_enabled {
            CcPolicyDecision::Ignore
        } else {
            CcPolicyDecision::BufferAsFallback
        }
    } else {
        CcPolicyDecision::ApplyImmediately
    }
}

/// Checks whether a background-throttled browser YouTube session should still be protected
/// against a browser SMTC update (prevents Spotify Web / SoundCloud / Zing tabs from being swallowed!).
#[allow(clippy::too_many_arguments)]
fn should_keep_browser_bg_protection(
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

/// Checks whether a YouTube CC language code (e.g. `"en"`, `"en-US"`) conflicts with the
/// expected song language (e.g. `"fr"` from resolved metadata). Returns `false` if they conflict!
fn cc_lang_matches_expected(cc_lang: Option<&str>, expected_iso_lang: &str) -> bool {
    let exp = expected_iso_lang.trim().to_ascii_lowercase();
    if exp.is_empty() {
        return true;
    }
    let Some(raw_cc) = cc_lang.map(str::trim).filter(|s| !s.is_empty()) else {
        return true;
    };
    let cc_prefix = raw_cc
        .to_ascii_lowercase()
        .split(['-', '_'])
        .next()
        .unwrap_or("")
        .to_string();
    if cc_prefix.is_empty() {
        return true;
    }
    cc_prefix == exp
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExtMetaUpgrade {
    None,
    /// Stale SPA title updated or YouTube Content ID arrived -> MUST replace even cached online lyrics!
    IdentityChanged,
    /// Delayed description / keywords arrived -> re-lookup (bypassing earlier NegativeHit) if still unresolved or title-only.
    RichMetaAdded,
}

/// Classifies whether a follow-up packet for the SAME `video_id` carries upgraded metadata
/// (e.g. SPA title caught up after navigation, or delayed Content ID / description / keywords arrived).
fn classify_ext_meta_upgrade(
    prev_title: &str,
    prev_ctx: &TrackContext,
    pkt: &ExtensionMediaPacket,
    has_online_lyrics: bool,
    resolved_source: &str,
) -> ExtMetaUpgrade {
    if !pkt.title.trim().is_empty() && pkt.title.trim() != prev_title.trim() {
        return ExtMetaUpgrade::IdentityChanged;
    }
    if pkt.music_attribution.is_some() && prev_ctx.music_attribution != pkt.music_attribution {
        return ExtMetaUpgrade::IdentityChanged;
    }
    let got_new_desc = pkt.description.as_ref().is_some_and(|d| !d.trim().is_empty())
        && prev_ctx.description.is_none();
    let got_new_kws = !pkt.keywords.is_empty() && prev_ctx.keywords.is_empty();

    if got_new_desc || got_new_kws {
        let is_authoritative = matches!(resolved_source, "YouTube Music ID" | "Sửa tay");
        if !has_online_lyrics || !is_authoritative {
            return ExtMetaUpgrade::RichMetaAdded;
        }
    }
    ExtMetaUpgrade::None
}

fn is_browser_smtc_app(app_id: &str) -> bool {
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

pub struct AppState {
    pub alignment: AlignmentWorker,
    pub hwnd: HWND,
    pub hinstance: HINSTANCE,
    pub cfg: AppConfig,
    pub visible: bool,
    pub renderer: Direct2DRenderer,
    pub pacer: Arc<VsyncPacer>,
    pub clock: MediaClock,
    pub start_instant: Instant,
    pub last_frame_instant: Instant,

    pub track: TrackSessionState,
    pub dsp: DspSessionState,
    pub source: SourceArbitrationState,
    pub ui: OverlayUiState,
    pub updater: UpdateCheckState,

    // Async background channels (single-threaded Tokio Handle + graceful shutdown trigger)
    pub rt: tokio::runtime::Handle,
    pub _rt_shutdown: Option<tokio::sync::oneshot::Sender<()>>,
    pub fetcher: Arc<LyricsFetcher>,
    pub smtc_ctrl: SmtcController,
    pub smtc_rx: UnboundedReceiver<SmtcSnapshot>,
    pub audio_ctrl: AudioCaptureController,
    pub dsp_rx: UnboundedReceiver<DspSyncEvent>,
    pub shared_prosody: Arc<AtomicU64>,
    pub ext_rx: UnboundedReceiver<ExtensionMediaPacket>,
    pub control_rx: UnboundedReceiver<BridgeControlRequest>,
    pub diag_rx: UnboundedReceiver<tokio::sync::oneshot::Sender<DiagnosticsResponse>>,
    pub active_caption_video: Arc<Mutex<String>>,
    pub preferred_cc_lang: Arc<Mutex<(String, String)>>,
    pub lyrics_tx: WakeSender<LyricsReadyMsg>,
    pub lyrics_rx: UnboundedReceiver<LyricsReadyMsg>,
    pub notice_rx: UnboundedReceiver<String>,
    pub update_tx: WakeSender<UpdateEvent>,
    pub update_rx: UnboundedReceiver<UpdateEvent>,
}

impl AppState {
    fn set_active_caption_video(&self, video_id: &str) {
        if let Ok(mut guard) = self.active_caption_video.lock() {
            guard.clear();
            guard.push_str(video_id);
        }
    }

    fn set_preferred_cc_lang(&self, video_id: &str, iso_lang: &str) {
        if let Ok(mut guard) = self.preferred_cc_lang.lock() {
            guard.0.clear();
            guard.0.push_str(video_id);
            guard.1.clear();
            guard.1.push_str(iso_lang);
        }
    }

    pub fn show_toast(&mut self, msg: impl Into<String>) {
        self.ui.toast_text = msg.into();
        self.ui.toast_until = Some(Instant::now() + Duration::from_millis(2300));
        self.ensure_pacer();
    }

    pub fn ensure_pacer(&mut self) {
        if self.visible {
            self.ui.was_idle_trimmed = false;
            self.pacer.set_active(true);
        }
    }

    pub fn stop_pacer(&mut self) {
        self.pacer.set_active(false);
    }

    pub fn flush_pending_config_save(&mut self) {
        if self.ui.config_save_pending {
            self.ui.config_save_pending = false;
            save_config(&self.cfg);
        }
    }

    pub fn apply_lock_style(&mut self, locked: bool, notify: bool) -> Vec<WindowAction> {
        self.cfg.locked = locked;
        save_config(&self.cfg);
        if notify {
            self.show_toast(if locked {
                "Đã khóa xuyên chuột & ẩn khung · Ctrl+Alt+L để mở"
            } else {
                "Đã mở khóa — Kéo khung đặt góc hoặc chuột phải để chỉnh"
            });
        }
        self.ensure_pacer();
        vec![WindowAction::ApplyLockAndTopmost {
            locked,
            always_on_top: self.cfg.always_on_top,
        }]
    }

    fn cancel_active_lookup(&mut self) {
        self.track.cancel_active_lookup();
    }

    /// Shared track-identity & lyric-candidate reset called across every track transition
    /// (stop, SMTC change, video change, SPA identity upgrade, showcase enter, manual drop)
    /// so no stale metadata, candidate pool, or lookup state leaks across tracks.
    fn reset_track_lyric_state(&mut self, clear_ref_cc: bool) {
        self.flush_dsp_word_cache();
        self.dsp.reset_word_cache_state();
        self.alignment.invalidate();
        self.track.reset_lyric_state(clear_ref_cc);
        self.reset_audio_dsp_session();
        self.renderer.clear_word_cache();
        self.set_preferred_cc_lang("", "");
    }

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
            if snap.duration > 5.0 {
                self.clock.duration = snap.duration;
            }
            let prev_rate = self.clock.playback_rate();
            self.clock.set_playback_rate(snap.playback_rate);
            let rate_changed = (self.clock.playback_rate() - prev_rate).abs() > 0.01;
            self.clock.set_playing(snap.is_playing);
            let mut synced_dsp = false;
            if snap.last_updated_unix_ms > 0 || !snap.is_playing {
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

    pub fn snap_to_corner(&mut self, corner: &str) -> Vec<WindowAction> {
        self.cfg.corner = corner.to_string();
        let (x, y) = compute_corner_pos(Some(self.hwnd), corner, self.cfg.width, self.cfg.height);
        self.cfg.x = x;
        self.cfg.y = y;
        self.cfg.has_saved_pos = true;
        save_config(&self.cfg);
        self.ensure_pacer();
        vec![WindowAction::MoveWindow {
            x,
            y,
            width: self.cfg.width,
            height: self.cfg.height,
        }]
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

    pub(crate) fn active_candidate_is_plain(&self) -> bool {
        let cand_is_plain = self
            .track
            .candidate_pool
            .get(self.track.active_candidate_idx)
            .is_some_and(|c| c.is_plain);
        is_effective_plain(
            cand_is_plain,
            self.track.plain_upgraded_by_cc,
            self.track.current_time_map.effective_auto_sync_source(),
        )
    }

    pub(crate) fn active_candidate_can_learn_words(&self) -> bool {
        let Some(cand) = self
            .track
            .candidate_pool
            .get(self.track.active_candidate_idx)
        else {
            return false;
        };
        self.track.drift_warning.is_none()
            && self.track.cc_sources.is_empty()
            && !self.track.current_time_map.is_user_customized()
            && !self.source.ext_has_captions
            && cand.format == LyricFormat::Lrc
            && !cand.is_plain
            && cand.provider != "override"
            && !self.track.has_manual_override
            && !lrc_has_enhanced_word_tags(&cand.raw_lrc)
            && count_eligible_word_lines(&self.track.lines, &self.track.bubbles) > 0
    }

    fn current_candidate_dsp_word_cache_key(&self) -> Option<String> {
        let cand = self
            .track
            .candidate_pool
            .get(self.track.active_candidate_idx)?;
        Some(dsp_word_cache_key(
            &self.source.last_ext_video_id,
            &self.track.sig,
            self.clock.duration,
            &cand.provider,
            &word_cache_timeline_identity(&self.track.lines, &self.track.last_auto_aligned_key, &self.track.current_time_map, &cand.raw_lrc),
        ))
    }

    pub(crate) fn reset_dsp_word_cache_state(&mut self) {
        self.restore_source_word_timings();
        self.dsp.reset_word_cache_state();
    }

    fn remember_source_word_timings(&mut self, line_idx: usize) {
        if let Some(line) = self.track.lines.get(line_idx) {
            remember_word_timings(line, &self.track.bubbles, &mut self.dsp.source_word_timings);
        }
    }
    fn restore_source_word_timings(&mut self) {
        if restore_word_timings(&mut self.track.bubbles, &mut self.dsp.source_word_timings) {
            self.renderer.clear_word_cache();
        }
        self.dsp.applied_word_timings = false;
    }
    pub(crate) fn apply_dsp_word_cache_if_eligible(&mut self) {
        if !self.cfg.auto_sync_with_audio
            || !self.track.has_online_lyrics
            || self.source.showcase_active
            || self.track.is_live_wall_mode
            || !self.active_candidate_can_learn_words()
        {
            return;
        }
        let Some(key) = self.current_candidate_dsp_word_cache_key() else {
            return;
        };
        if key == self.dsp.word_cache_key {
            return;
        }
        self.reset_dsp_word_cache_state();
        self.dsp.word_cache_key = key.clone();
        self.dsp.eligible_line_count =
            count_eligible_word_lines(&self.track.lines, &self.track.bubbles);

        if let Some(entry) = load_dsp_word_cache_in(&dsp_word_cache_dir(), &key) {

            let (confs, applied) = apply_dsp_word_cache_entry(
                &self.track.lines,
                &mut self.track.bubbles,
                &entry,
                &mut self.dsp.source_word_timings,
            );
            self.dsp.word_cache_complete = entry.complete && applied == entry.lines.len();
            self.dsp.learned_from_cache = !entry.lines.is_empty() && applied > 0;
            self.dsp.applied_word_timings = applied > 0;
            self.dsp.learned_confidences = confs;
            if applied > 0 {
                self.renderer.clear_word_cache();
            }
            logger::log_info(&format!(
                "DSP word cache warm-start: applied={} cached_lines={} complete={}",
                applied,
                entry.lines.len(),
                entry.complete
            ));
        }
        self.update_dsp_status_badge();
    }

    pub fn flush_dsp_word_cache(&mut self) {
        if self.track.drift_warning.is_some() { return; }
        let dir = dsp_word_cache_dir();
        let total_audible_sec = self.dsp.session_audible_sec + self.dsp.worker_audible_sec;
        let saved = flush_dsp_word_cache_in(
            &dir,
            &self.dsp.word_cache_key,
            &mut self.dsp.word_cache_complete,
            self.dsp.eligible_line_count,
            &mut self.dsp.session_learned_words,
            total_audible_sec,
            &mut self.dsp.word_attempt_recorded,
        );
        if saved {
            logger::log_info(&format!(
                "DSP word cache flushed: key={} words={}/{} complete={}",
                self.dsp.word_cache_key,
                self.dsp.learned_confidences.len(),
                self.dsp.eligible_line_count,
                self.dsp.word_cache_complete
            ));
        }
    }

    fn delete_current_dsp_word_cache(&self) {
        let key_opt = if !self.dsp.word_cache_key.is_empty() {
            Some(self.dsp.word_cache_key.clone())
        } else {
            self.current_candidate_dsp_word_cache_key()
        };
        if let Some(key) = key_opt {
            delete_dsp_word_cache_in(&dsp_word_cache_dir(), &key);
        }
    }

    pub fn reset_audio_dsp_session(&mut self) {
        self.dsp.reset_session();
        if self.track.sync_status_badge.starts_with("🎧 DSP:") {
            self.track.sync_status_badge.clear();
        }
    }

    pub(crate) fn should_run_audio_dsp(&self, now: Instant) -> DspRunDecision {
        let grace_elapsed_ms = self
            .dsp
            .cc_grace_started_at
            .map(|t| now.saturating_duration_since(t).as_millis() as u64)
            .unwrap_or(0);
        let input = DspRunInput {
            prosody_enabled: self.cfg.prosody_enabled,
            auto_sync_with_audio: self.cfg.auto_sync_with_audio,
            auto_sync_with_cc: self.cfg.auto_sync_with_cc,
            is_playing: self.clock.is_playing,
            playback_stopped: self.source.playback_stopped,
            visible: self.visible,
            fullscreen_hidden: self.ui.fullscreen_hidden,
            showcase_active: self.source.showcase_active,
            is_live_wall_mode: self.track.is_live_wall_mode,
            has_online_lyrics: self.track.has_online_lyrics,
            ext_has_captions: self.source.ext_has_captions,
            has_lines: !self.track.lines.is_empty(),
            has_manual_override: self.track.has_manual_override,
            user_customized_map: self.track.current_time_map.is_user_customized(),
            auto_sync_source: self.track.current_time_map.effective_auto_sync_source(),
            is_plain: self.active_candidate_is_plain(),
            can_learn_words: self.active_candidate_can_learn_words(),
            word_cache_complete: self.dsp.word_cache_complete,
            ext_driving: self.source.ext_driving,
            cc_fetch_state: self.track.cc_fetch_state.as_str(),
            grace_elapsed_ms,
            media_pos_sec: self.clock.current_time(),
        };
        evaluate_audio_dsp_decision(&input)
    }

    pub(crate) fn update_dsp_status_badge(&mut self) {
        let is_word_learn_only = self.track.current_time_map.effective_auto_sync_source()
            == AutoSyncSource::YoutubeCc
            && !self.dsp.active_session_key.is_empty();
        if matches!(
            self.dsp.active_session_mode,
            Some(DspSessionMode::ProsodyOnly { .. })
        ) {
            if let Some(badge) = prosody_badge(
                &self.track.sync_status_badge,
                self.dsp.word_cache_complete && self.dsp.applied_word_timings,
            ) {
                self.track.sync_status_badge = badge.into();
            }
            return;
        }
        if let Some(next_badge) = compute_dsp_status_badge(
            &self.track.sync_status_badge,
            self.cfg.auto_sync_with_audio,
            self.active_candidate_is_plain(),
            &self.dsp.capture_state,
            self.dsp.last_lock_kind,
            self.track.current_offset_ms,
            is_word_learn_only,
            self.dsp.learned_confidences.len(),
            self.dsp.eligible_line_count,
            self.dsp.word_cache_complete,
            self.dsp.applied_word_timings,
            self.dsp.learned_from_cache,
        ) {
            self.track.sync_status_badge = next_badge;
        }
    }

    pub fn refresh_audio_dsp_state(&mut self) -> Vec<WindowAction> {
        let mut actions = Vec::new();
        let now = Instant::now();
        if self.source.ext_driving
            && self.cfg.auto_sync_with_cc
            && self.track.cc_fetch_state.is_empty()
            && self.track.has_online_lyrics
            && self.dsp.cc_grace_started_at.is_none()
        {
            self.dsp.cc_grace_started_at = Some(now);
        }

        match self.should_run_audio_dsp(now) {
            DspRunDecision::Stop => {
                if self.dsp.grace_timer_armed {
                    self.dsp.grace_timer_armed = false;
                    actions.push(WindowAction::SetDspGraceTimer(false));
                }
                if self.dsp.worker_active
                    || !self.dsp.active_session_key.is_empty()
                    || self.dsp.capture_state != AudioCaptureState::Idle
                    || self.dsp.plain_pos.is_some()
                    || self.dsp.pause_hold_sec.is_some()
                    || self.dsp.session_time_map.is_some()
                {
                    self.flush_dsp_word_cache();
                    commit_worker_audible_progress(
                        &mut self.dsp.session_audible_sec,
                        &mut self.dsp.worker_audible_sec,
                    );
                    self.dsp.track_gen = self.dsp.track_gen.wrapping_add(1);
                    self.dsp.seek_epoch = 0;
                    self.audio_ctrl.stop_capture();
                    self.dsp.worker_active = false;
                    self.dsp.capture_state = AudioCaptureState::Idle;
                    self.dsp.active_session_key.clear();
                    self.dsp.active_session_mode = None;
                    self.dsp.session_time_map = None;
                    self.dsp.pause_hold_sec = None;
                    self.dsp.plain_pos = None;
                    self.update_dsp_status_badge();
                } else if self.cfg.auto_sync_with_audio
                    && self.dsp.word_cache_complete
                    && self.dsp.applied_word_timings
                {
                    self.update_dsp_status_badge();
                }
            }
            DspRunDecision::DeferForCcGrace => {
                if self.dsp.worker_active
                    || !self.dsp.active_session_key.is_empty()
                    || self.dsp.capture_state != AudioCaptureState::Idle
                    || self.dsp.session_time_map.is_some()
                {
                    self.flush_dsp_word_cache();
                    commit_worker_audible_progress(
                        &mut self.dsp.session_audible_sec,
                        &mut self.dsp.worker_audible_sec,
                    );
                    self.dsp.track_gen = self.dsp.track_gen.wrapping_add(1);
                    self.dsp.seek_epoch = 0;
                    self.audio_ctrl.stop_capture();
                    self.dsp.worker_active = false;
                    self.dsp.capture_state = AudioCaptureState::Idle;
                    self.dsp.active_session_key.clear();
                    self.dsp.active_session_mode = None;
                    self.dsp.session_time_map = None;
                }
                if !self.dsp.grace_timer_armed {
                    self.dsp.grace_timer_armed = true;
                    actions.push(WindowAction::SetDspGraceTimer(true));
                }
            }
            DspRunDecision::Run {
                mode,
                start_in_mid_mode,
            } => {
                if self.dsp.grace_timer_armed {
                    self.dsp.grace_timer_armed = false;
                    actions.push(WindowAction::SetDspGraceTimer(false));
                }
                self.dsp.active_session_mode = Some(mode);
                let session_key = if let DspSessionMode::ProsodyOnly { is_speech } = mode {
                    format!(
                        "prosody|{}|{}|{}|{}|{}",
                        self.track.sig,
                        self.source.last_ext_video_id,
                        is_speech,
                        self.source.ext_driving,
                        self.source.current_smtc_app_id
                    )
                } else if mode == DspSessionMode::WordLearnOnly {
                    format!(
                        "{}|{}|{}|{:?}|{:?}|{}|{}|{:.3}|{}|{}",
                        self.track.sig,
                        self.source.last_ext_video_id,
                        self.track.active_candidate_idx,
                        mode,
                        self.track.current_time_map.effective_auto_sync_source(),
                        self.track.current_offset_ms,
                        self.track.last_auto_aligned_key,
                        self.track.current_time_map.lyric_rate,
                        self.source.ext_driving,
                        self.source.current_smtc_app_id
                    )
                } else {
                    format!(
                        "{}|{}|{}|{:?}|{}|{}",
                        self.track.sig,
                        self.source.last_ext_video_id,
                        self.track.active_candidate_idx,
                        mode,
                        self.source.ext_driving,
                        self.source.current_smtc_app_id
                    )
                };
                if session_key != self.dsp.active_session_key {
                    commit_worker_audible_progress(
                        &mut self.dsp.session_audible_sec,
                        &mut self.dsp.worker_audible_sec,
                    );
                    self.dsp.track_gen = self.dsp.track_gen.wrapping_add(1);
                    self.dsp.seek_epoch = 0;
                    self.dsp.active_session_key = session_key;
                    self.renderer.reset_prosody();
                    self.dsp.capture_state = AudioCaptureState::Idle;
                    self.dsp.session_time_map = None;
                    self.dsp.pause_hold_sec = None;
                    self.dsp.plain_pos = None;
                    self.dsp.last_clock_sync = now;
                    let learns_words = matches!(
                        mode,
                        DspSessionMode::LiveAlignAndLearn | DspSessionMode::WordLearnOnly
                    );
                    let (words_per_line, learned_confidences) = if learns_words {
                        if self.dsp.word_cache_key.is_empty() {
                            if let Some(key) = self.current_candidate_dsp_word_cache_key() {
                                self.dsp.reset_word_cache_state();
                                self.dsp.word_cache_key = key;
                            }
                        }
                        self.dsp.eligible_line_count =
                            count_eligible_word_lines(&self.track.lines, &self.track.bubbles);
                        (
                            build_words_per_line(&self.track.lines, &self.track.bubbles),
                            self.dsp.learned_confidences.clone(),
                        )
                    } else {
                        (Vec::new(), HashMap::new())
                    };
                    let sess = DspTrackSession {
                        track_gen: self.dsp.track_gen,
                        smtc_app_id: self.source.current_smtc_app_id.clone(),
                        ext_driving: self.source.ext_driving,
                        mode,
                        duration_sec: self.clock.duration,
                        initial_offset_sec: self.track.current_time_map.offset_ms as f64 / 1000.0,
                        lyric_rate: self.track.current_time_map.lyric_rate,
                        anchors: self.track.current_time_map.anchors.clone(),
                        start_in_mid_mode,
                        media_anchor_sec: self.clock.current_time(),
                        playback_rate: self.clock.playback_rate(),
                        lines: if matches!(mode, DspSessionMode::ProsodyOnly { .. }) {
                            vec![]
                        } else {
                            self.track.lines.clone()
                        },
                        monitor_spans: if self.track.has_online_lyrics && !self.track.has_manual_override
                            && !self.track.current_time_map.is_user_customized() && !self.active_candidate_is_plain()
                            && self.track.drift_warning.is_none() && !matches!(mode, DspSessionMode::ProsodyOnly { is_speech: true }) {
                            self.track.lines.iter().map(|l| (l.start_time, l.end_time)).collect()
                        } else { Vec::new() },
                        words_per_line,
                        learned_confidences,
                    };
                    self.dsp.worker_active = true;
                    self.audio_ctrl.start_session(sess);
                    self.update_dsp_status_badge();
                }
            }
        }
        actions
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

    pub fn set_auto_sync_with_audio(&mut self, enabled: bool) -> Vec<WindowAction> {
        if enabled == self.cfg.auto_sync_with_audio {
            return Vec::new();
        }
        let mut actions = Vec::new();
        self.cfg.auto_sync_with_audio = enabled;
        if !enabled {
            let (_, edit_actions) = self.apply_time_map_edit(
                TimeMapMutation::DisableAutoSync(AutoSyncSource::AudioDsp),
                false,
            );
            actions.extend(edit_actions);
            self.audio_ctrl.stop_capture();
            self.dsp.worker_active = false;
            self.dsp.capture_state = AudioCaptureState::Idle;
            save_config(&self.cfg);
        } else {
            self.track.drift_warning = None;
            update_sync_badge_after_time_map_change(&mut self.track);
            save_config(&self.cfg);
            self.apply_dsp_word_cache_if_eligible();
        }
        actions.extend(self.refresh_audio_dsp_state());
        self.ensure_pacer();
        actions
    }

    pub fn set_auto_sync_with_cc(&mut self, enabled: bool) -> Vec<WindowAction> {
        if enabled == self.cfg.auto_sync_with_cc {
            return Vec::new();
        }
        let mut actions = Vec::new();
        self.cfg.auto_sync_with_cc = enabled;
        if enabled {
            self.alignment.invalidate();
            self.track.last_auto_aligned_key.clear();
            save_config(&self.cfg);
            self.reconcile_lyrics_and_cc(false);
        } else {
            let (_, edit_actions) = self.apply_time_map_edit(
                TimeMapMutation::DisableAutoSync(AutoSyncSource::YoutubeCc),
                false,
            );
            actions.extend(edit_actions);
            save_config(&self.cfg);
        }
        actions.extend(self.refresh_audio_dsp_state());
        self.ensure_pacer();
        actions
    }

    pub fn audio_dsp_diag_summary(&self) -> String {
        let state_str = match &self.dsp.capture_state {
            AudioCaptureState::Idle => "Idle".to_string(),
            AudioCaptureState::Listening { app_label } => format!("Listening({app_label})"),
            AudioCaptureState::StandbyNoTarget => "StandbyNoTarget".to_string(),
            AudioCaptureState::StandbyUnsupportedOs => "StandbyUnsupportedOs".to_string(),
        };
        format!(
            "prosody={} mode={:?} enabled={} | state={} | source={:?} | lock={:?} | words={}/{} | cache_complete={}",
            self.cfg.prosody_enabled,
            self.dsp.active_session_mode,
            self.cfg.auto_sync_with_audio,
            state_str,
            self.track.current_time_map.effective_auto_sync_source(),
            self.dsp.last_lock_kind,
            self.dsp.learned_confidences.len(),
            self.dsp.eligible_line_count,
            self.dsp.word_cache_complete
        )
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
        let warped_lrc = export_warped_lrc(
            &self.track.lines,
            &self.track.bubbles,
            &self.track.current_time_map,
        );
        if warped_lrc.trim().is_empty() {
            return;
        }
        let dur = self.clock.duration;
        self.alignment.invalidate();
        self.flush_dsp_word_cache();
        self.reset_dsp_word_cache_state();
        save_manual_override_for(
            &self.source.last_ext_video_id,
            &self.track.sig,
            dur,
            &warped_lrc,
        );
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

    fn current_query_override_key(&self) -> String {
        if !self.source.last_ext_video_id.is_empty() {
            format!("vid:{}", self.source.last_ext_video_id)
        } else {
            self.track.sig.clone()
        }
    }

    pub fn trigger_async_lyrics_lookup(&mut self, ctx: TrackContext, bypass_cache: bool) {
        self.cancel_active_lookup();
        let token = self.track.lookup_token;
        let fetcher = self.fetcher.clone();
        let pcfg = self.cfg.provider_config();
        let tx = self.lyrics_tx.clone();
        self.track.status_hint = format!("Đang tìm lời: {}...", ctx.title);

        self.track.lookup_in_flight = true;
        let handle = self.rt.spawn(async move {
            let outcome = fetcher
                .match_track_with_context(ctx, bypass_cache, pcfg)
                .await;
            let _ = tx.send(LyricsReadyMsg {
                lookup_token: token,
                outcome,
            });
        });
        self.track.active_lookup_handle = Some(handle);
    }

    fn not_found_status_hint(&self) -> String {
        if self.track.cc_fetch_state == "none" {
            "Chưa tìm thấy lời (video không có CC) · Sửa tên bài hoặc kéo thả .lrc".to_string()
        } else {
            "Chưa tìm thấy lời · Bật nút CC trên YouTube để hiện phụ đề, sửa tên bài hoặc kéo thả .lrc"
                .to_string()
        }
    }

    /// Activates YouTube CC fallback when online lyrics are unavailable:
    /// 1) Buffered manual CC (matching expected language, or any language if user explicitly turned CC ON)
    /// 2) Full `self.track.ref_cc` cues (Manual or Auto-ASR) whenever user explicitly turned YouTube `[CC]` ON!
    fn maybe_activate_user_cc_fallback(&mut self) -> bool {
        if self.track.has_online_lyrics
            || self.track.has_manual_override
            || self.source.ext_has_captions
            || self.source.showcase_active
            || self.source.last_ext_video_id.is_empty()
        {
            return false;
        }
        let vid = self.source.last_ext_video_id.clone();

        if let Some((fallback_cues, fallback_lang)) = self.track.pending_fallback_cc.take() {
            if self.source.ext_cc_user_enabled
                || cc_lang_matches_expected(
                    fallback_lang.as_deref(),
                    &self.track.resolved_iso_lang,
                )
            {
                return self.apply_youtube_captions(
                    &vid,
                    &fallback_cues,
                    fallback_lang.as_deref(),
                    false,
                );
            }
        }

        if self.source.ext_cc_user_enabled {
            if let Some((cues, lang, is_asr)) = self
                .track
                .ref_cc
                .as_ref()
                .filter(|r| r.video_id == vid && !r.cues.is_empty())
                .map(|r| (r.cues.clone(), r.lang.clone(), r.is_asr))
            {
                if self.apply_youtube_captions(&vid, &cues, lang.as_deref(), false) {
                    if is_asr {
                        self.track.source_badge = match lang.as_deref() {
                            Some(l) if !l.is_empty() => format!("YouTube CC (Auto · {l})"),
                            _ => "YouTube CC (Auto)".to_string(),
                        };
                    }
                    return true;
                }
            }
        }

        false
    }

    fn apply_youtube_captions(
        &mut self,
        video_id: &str,
        cues: &[YoutubeCaptionCue],
        captions_lang: Option<&str>,
        cancel_online_lookup: bool,
    ) -> bool {
        if cues.is_empty() {
            return false;
        }
        let parsed = parse_youtube_captions_full(cues);
        if parsed.bubbles.is_empty() {
            return false;
        }
        if cancel_online_lookup {
            self.cancel_active_lookup();
        }
        self.flush_dsp_word_cache();
        self.reset_dsp_word_cache_state();
        self.reset_audio_dsp_session();
        self.track.is_live_wall_mode = false;
        self.source.ext_has_captions = true;
        self.set_active_caption_video(video_id);
        self.track.bubbles = parsed.bubbles;
        self.track.lines = parsed.lines;
        self.renderer.clear_word_cache();
        self.track.source_badge = match captions_lang {
            Some(lang) if !lang.is_empty() => format!("YouTube CC ({lang})"),
            _ => "YouTube CC".to_string(),
        };
        self.track.status_hint.clear();
        true
    }

    pub fn apply_dropped_lrc_file(&mut self, path_str: &str) {
        let lower = path_str.to_lowercase();
        if !lower.ends_with(".lrc")
            && !lower.ends_with(".txt")
            && !lower.ends_with(".ttml")
            && !lower.ends_with(".yrc")
            && !lower.ends_with(".krc")
        {
            self.show_toast("Hỗ trợ kéo thả tệp .lrc, .ttml, .yrc, .krc hoặc .txt");
            return;
        }
        // Read via File::open + Read::take(MAX+1) to eliminate metadata/read TOCTOU races
        const MAX_DROP_BYTES: u64 = 2 * 1024 * 1024;
        let Ok(file) = fs::File::open(path_str) else {
            self.show_toast("Không đọc được tệp lời nhạc");
            return;
        };
        let mut raw_bytes = Vec::new();
        if std::io::Read::read_to_end(
            &mut std::io::Read::take(file, MAX_DROP_BYTES + 1),
            &mut raw_bytes,
        )
        .is_err()
        {
            self.show_toast("Không đọc được tệp lời nhạc");
            return;
        }
        if raw_bytes.len() as u64 > MAX_DROP_BYTES {
            self.show_toast("Tệp lời nhạc quá lớn (tối đa 2 MB)");
            return;
        }

        let decoded_str = if raw_bytes.starts_with(b"krc1") {
            match decrypt_kugou_krc_bytes(&raw_bytes) {
                Some(s) => s,
                None => {
                    self.show_toast("Không giải mã được tệp .krc");
                    return;
                }
            }
        } else {
            match String::from_utf8(raw_bytes) {
                Ok(s) => s,
                Err(_) => {
                    self.show_toast("Tệp lời nhạc phải dùng mã hóa UTF-8");
                    return;
                }
            }
        };

        let cleaned = decoded_str.trim_start_matches('\u{feff}').trim();
        if cleaned.is_empty() {
            return;
        }

        let fmt = detect_lyric_format(cleaned);
        let dur = if self.clock.duration > 5.0 {
            self.clock.duration
        } else {
            180.0
        };
        let parsed = parse_any_lyrics(cleaned, fmt, None, dur);
        if parsed.bubbles.is_empty() {
            self.show_toast("Tệp không có dòng lời hợp lệ");
            return;
        }

        let saved_permanently = !self.track.sig.is_empty()
            && !self.source.showcase_active
            && self.track.sig != "showcase";
        if saved_permanently {
            save_manual_override_for(
                &self.source.last_ext_video_id,
                &self.track.sig,
                self.clock.duration,
                cleaned,
            );
        }
        self.cancel_active_lookup();
        self.source.showcase_active = false;
        self.source.showcase_prev_video_id.clear();
        self.source.showcase_prev_sig.clear();
        self.reset_track_lyric_state(false);
        self.track.is_live_wall_mode = false;
        self.source.ext_has_captions = false;
        self.track.resolved_source = "Tệp .lrc cục bộ".to_string();
        self.track.has_manual_override = saved_permanently;
        self.track.current_time_map = LyricTimeMap::default();
        self.track.current_offset_ms = 0;
        self.persist_current_time_map();
        if self.source.playback_stopped {
            self.source.playback_stopped = false;
            self.ui.paused_fade_alpha = 1.0;
            self.ui.paused_since = Some(Instant::now());
        }
        if !self.source.last_ext_video_id.is_empty() {
            self.set_active_caption_video(&self.source.last_ext_video_id);
        }
        self.track.bubbles = parsed.bubbles;
        self.track.lines = parsed.lines;
        self.renderer.clear_word_cache();
        self.track.source_badge = match fmt {
            LyricFormat::Ttml => "TTML Cục Bộ".to_string(),
            LyricFormat::Yrc => "YRC Cục Bộ".to_string(),
            LyricFormat::Krc => "KRC Cục Bộ".to_string(),
            LyricFormat::Lrc => "LRC Cục Bộ".to_string(),
            LyricFormat::Plain => "Lời Cục Bộ (Ước lượng)".to_string(),
        };
        self.track.status_hint.clear();
        self.show_toast(if saved_permanently {
            "Đã gán & lưu tệp lời cho bài này!"
        } else {
            "Đã nạp tạm tệp lời (chưa có bài đang phát để lưu vĩnh viễn)"
        });
    }

    fn apply_online_candidate(&mut self, idx: usize, forced_cc_aligned: bool) -> bool {
        let Some(m) = self.track.candidate_pool.get(idx).cloned() else {
            return false;
        };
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
        let synced = parse_any_lyrics(&m.raw_lrc, fmt, m.secondary_lrc.as_deref(), dur_hint);
        if synced.bubbles.is_empty() {
            return false;
        }
        self.flush_dsp_word_cache();
        self.reset_dsp_word_cache_state();
        self.track.drift_warning = None;
        self.track.cc_sources.clear();
        self.track.plain_upgraded_by_cc = forced_cc_aligned;
        self.track.active_candidate_idx = idx;
        self.track.pending_fallback_cc = None;
        self.source.ext_has_captions = false;
        self.track.is_live_wall_mode = false;
        self.track.has_online_lyrics = true;
        self.track.has_manual_override = m.provider == "override";
        self.track.is_reference_fallback = m.is_reference_fallback;
        self.track.reference_orig_duration = m.matched_duration;
        self.track.matched_title = m.matched_title.clone();
        self.track.matched_artist = m.matched_artist.clone();
        self.track.bubbles = synced.bubbles;
        self.track.lines = synced.lines;
        self.renderer.clear_word_cache();
        self.track.source_badge =
            format_display_badge(&m, self.track.has_manual_override, forced_cc_aligned);
        self.track.status_hint.clear();
        true
    }

    /// Queue caption work, retaining the current presentation until a complete decision arrives.
    pub fn reconcile_lyrics_and_cc(&mut self, force_resync: bool) -> bool {
        if self.source.showcase_active
            || self.track.is_live_wall_mode
            || self.track.has_manual_override
            || !self.track.has_online_lyrics
            || self.track.candidate_pool.is_empty()
        {
            return false;
        }

        let matching_cc = self
            .track
            .ref_cc
            .as_ref()
            .filter(|cc| {
                !cc.video_id.is_empty()
                    && cc.video_id == self.source.last_ext_video_id
                    && cc_lang_matches_expected(cc.lang.as_deref(), &self.track.resolved_iso_lang)
            })
            .cloned();

        let user_customized = self.track.current_time_map.is_user_customized();
        if user_customized { return false; }
        if force_resync || self.cfg.auto_sync_with_cc {
            if let Some(cc) = matching_cc {
                return self.enqueue_alignment(cc, force_resync);
            }
        }
        if force_resync { return false; }
        let had_identity = self.track.current_time_map.is_identity();
        let toast = apply_worker_none_fallbacks(
            &mut self.track,
            self.clock.duration,
            &self.source.last_ext_video_id,
            self.cfg.auto_sync_with_cc,
            false,
        );
        self.track.last_auto_aligned_key.clear();
        if had_identity && !self.track.current_time_map.is_identity() {
            self.persist_current_time_map();
        }
        if let Some(msg) = toast {
            self.show_toast(msg);
        }
        self.ensure_pacer();
        false
    }

    pub fn select_candidate_by_index(&mut self, idx: usize) {
        if idx >= self.track.candidate_pool.len() || self.source.showcase_active {
            return;
        }
        self.track.user_picked_candidate = true;
        if self.apply_online_candidate(idx, false) {
            self.track.plain_upgraded_by_cc = false;
            self.reset_audio_dsp_session();
            if !self.track.current_time_map.is_user_customized() {
                self.track.current_time_map = LyricTimeMap::default();
                self.track.current_offset_ms = 0;
            }
            self.track.last_auto_aligned_key.clear();
            self.track.pending_provider_sync_hint = None;
            if !self.reconcile_lyrics_and_cc(false) {
                self.apply_dsp_word_cache_if_eligible();
            }
            let prov = provider_display_name(&self.track.candidate_pool[idx].provider);
            self.show_toast(format!("Đã chuyển sang bản lời: {prov}"));
            self.ensure_pacer();
        }
    }

    pub fn trigger_update_check(&mut self, user_initiated: bool) {
        if self.updater.status.stage == UpdateStage::Checking {
            return;
        }
        // Cancel any pending 4s startup check so we never run duplicate concurrent checks
        if let Some(h) = self.updater.startup_abort.take() {
            h.abort();
        }
        self.updater.user_initiated = user_initiated;
        self.updater.status.stage = UpdateStage::Checking;
        self.updater.status.message = "Đang kiểm tra bản mới trên GitHub...".to_string();
        if user_initiated {
            self.show_toast("Đang kiểm tra cập nhật mới...");
        }
        let tx = self.update_tx.clone();
        self.rt.spawn(async move {
            let res = updater::check_latest_release().await;
            let _ = tx.send(UpdateEvent::CheckDone(res));
        });
    }

    pub fn open_release_page(&mut self) -> Vec<WindowAction> {
        let mut actions = Vec::new();
        let fallback = format!("https://github.com/{GITHUB_REPO}/releases/latest");
        let candidate = self
            .updater
            .pending_release
            .as_ref()
            .map(|r| r.html_url.as_str())
            .or(self.updater.status.release_url.as_deref())
            .unwrap_or(&fallback);
        let url = if updater::is_allowed_release_page_url(candidate) {
            candidate.trim().to_string()
        } else {
            fallback
        };
        actions.push(WindowAction::OpenShell(url));
        self.show_toast("Đã mở trang tải bản mới trên GitHub");
        actions
    }

    fn is_cursor_inside_window(&self) -> bool {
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
                } else if was_playing {
                    self.clear_stopped_playback();
                }
            }
        }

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

const DSP_CC_GRACE_MS: u64 = 2_500;
const DSP_LEARNER_MIN_WORDS: usize = 2;
const DSP_LEARNER_MAX_WORDS: usize = 32;
const DSP_LEARNER_MIN_LINE_SPAN_SEC: f64 = 0.15;

pub(crate) fn build_words_per_line(
    lines: &[SyncedLine],
    bubbles: &[LyricWordBubble],
) -> Vec<Vec<String>> {
    lines
        .iter()
        .map(|line| {
            if eligible_word_line(line, bubbles) {
                bubbles[line.word_start_idx..line.word_end_idx]
                    .iter()
                    .map(|b| b.text.clone())
                    .collect()
            } else {
                Vec::new()
            }
        })
        .collect()
}

fn word_cache_timeline_identity(lines: &[SyncedLine], alignment_key: &str, map: &LyricTimeMap, raw: &str) -> String {
    let mut normalized = map.clone();
    // A cold DSP lock updates only the learned global offset; line-relative timing
    // is still in the same source timeline. Verified CC/provider maps keep identity.
    if matches!(map.effective_auto_sync_source(), AutoSyncSource::None | AutoSyncSource::AudioDsp)
        && !map.is_user_customized()
    {
        normalized.offset_ms = 0;
        normalized.set_auto_synced(AutoSyncSource::None);
    }
    let bounds: Vec<_> = lines.iter().map(|l| (l.start_time.to_bits(), l.end_time.to_bits(), l.word_start_idx, l.word_end_idx)).collect();
    format!("v3|{alignment_key}|{normalized:?}|{bounds:?}|{raw}")
}
pub(crate) fn count_eligible_word_lines(lines: &[SyncedLine], bubbles: &[LyricWordBubble]) -> usize {
    lines.iter().filter(|line| eligible_word_line(line, bubbles)).count()
}

fn eligible_word_line(line: &SyncedLine, bubbles: &[LyricWordBubble]) -> bool {
    line.start_time.is_finite()
        && line.end_time.is_finite()
        && line.end_time > line.start_time + DSP_LEARNER_MIN_LINE_SPAN_SEC
        && line.word_end_idx <= bubbles.len()
        && (DSP_LEARNER_MIN_WORDS..=DSP_LEARNER_MAX_WORDS)
            .contains(&line.word_end_idx.saturating_sub(line.word_start_idx))
}

fn remember_word_timings(line: &SyncedLine, bubbles: &[LyricWordBubble], snapshot: &mut HashMap<usize, (f64, f64, f32)>) {
    if let Some(words) = bubbles.get(line.word_start_idx..line.word_end_idx) {
        for (i, b) in words.iter().enumerate() {
            snapshot.entry(line.word_start_idx + i).or_insert((b.start_time, b.end_time, b.emphasis));
        }
    }
}

fn restore_word_timings(bubbles: &mut [LyricWordBubble], snapshot: &mut HashMap<usize, (f64, f64, f32)>) -> bool {
    let saved = std::mem::take(snapshot);
    if saved.is_empty() || saved.keys().any(|&idx| idx >= bubbles.len()) {
        return false;
    }
    for (idx, (start, end, emphasis)) in saved {
        let b = &mut bubbles[idx];
        b.start_time = start;
        b.end_time = end;
        b.emphasis = emphasis;
    }
    true
}
pub(crate) fn apply_dsp_word_cache_entry(
    lines: &[SyncedLine],
    bubbles: &mut [LyricWordBubble],
    entry: &DspWordCacheEntry,
    snapshot: &mut HashMap<usize, (f64, f64, f32)>,
) -> (HashMap<usize, f32>, usize) {
    let mut learned_confidences = HashMap::new();
    let mut applied_count = 0usize;

    for (&line_idx, cached) in &entry.lines {
        if !lines.get(line_idx).is_some_and(|line| eligible_word_line(line, bubbles)) || !cached.confidence.is_finite() || !(0.62..=1.0).contains(&cached.confidence) { continue; }
        remember_word_timings(&lines[line_idx], bubbles, snapshot);
        if apply_line_relative_word_timings(lines, bubbles, line_idx, &cached.words) {
            learned_confidences.insert(line_idx, cached.confidence);
            applied_count += 1;
        }
    }

    (learned_confidences, applied_count)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn flush_dsp_word_cache_in(
    dir: &std::path::Path,
    key: &str,
    complete: &mut bool,
    eligible_lines: usize,
    session_learned: &mut HashMap<usize, (Option<String>, CachedLineWords)>,
    session_audible_sec: f64,
    attempt_recorded: &mut bool,
) -> bool {
    if key.is_empty() || *complete || eligible_lines == 0 {
        return false;
    }
    let count_attempt =
        session_audible_sec >= DSP_WORD_CACHE_MIN_AUDIBLE_SEC && !*attempt_recorded;
    if session_learned.is_empty() && !count_attempt {
        return false;
    }
    let mut entry = load_dsp_word_cache_in(dir, key).unwrap_or_default();
    let batch: Vec<(usize, Option<String>, CachedLineWords)> = session_learned
        .iter()
        .map(|(&idx, (ck, cw))| (idx, ck.clone(), cw.clone()))
        .collect();
    let effective_audible = if count_attempt {
        session_audible_sec
    } else {
        0.0
    };
    let should_save = entry.merge_session(&batch, effective_audible, eligible_lines);
    if count_attempt {
        *attempt_recorded = true;
    }
    *complete = entry.complete;
    if should_save || *complete {
        session_learned.clear();
    }
    if should_save {
        save_dsp_word_cache_in(dir, key, &entry);
        true
    } else {
        false
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn compute_dsp_status_badge(
    current_badge: &str,
    auto_sync_with_audio: bool,
    is_plain: bool,
    capture_state: &AudioCaptureState,
    last_lock_kind: Option<DspLockKind>,
    current_offset_ms: i32,
    is_word_learn_only: bool,
    learned_count: usize,
    eligible_count: usize,
    word_cache_complete: bool,
    applied_word_timings: bool,
    learned_from_cache: bool,
) -> Option<String> {
    if !dsp_can_own_status_badge(current_badge) {
        return None;
    }
    let is_listening = matches!(capture_state, AudioCaptureState::Listening { .. });
    if is_plain && is_listening {
        return Some("🎧 DSP: hãm nhịp lời thuần".to_string());
    }
    if is_listening
        && eligible_count > 0
        && !word_cache_complete
        && (is_word_learn_only || learned_count > 0)
    {
        return Some(format!(
            "🎧 DSP: học từng từ ({learned_count}/{eligible_count} câu)"
        ));
    }
    if let Some(kind) = last_lock_kind {
        if is_listening {
            return if kind == DspLockKind::Verified || current_offset_ms.abs() <= 140 {
                Some("🎧 DSP: chuẩn nhịp".to_string())
            } else {
                let off_sec = current_offset_ms as f64 / 1000.0;
                Some(format!(
                    "🎧 DSP: khóa {}{:.2}s",
                    if off_sec >= 0.0 { "+" } else { "" },
                    off_sec
                ))
            };
        }
    }
    if is_listening {
        return Some("🎧 DSP: đang lắng nghe...".to_string());
    }
    match capture_state {
        AudioCaptureState::StandbyNoTarget => Some("🎧 DSP: chờ tách tiến trình phát".to_string()),
        AudioCaptureState::StandbyUnsupportedOs | AudioCaptureState::Idle => {
            if auto_sync_with_audio
                && applied_word_timings
                && (word_cache_complete || learned_from_cache)
            {
                Some("🎧 DSP: từng từ (cache)".to_string())
            } else if current_badge.starts_with("🎧 DSP:") {
                Some(String::new())
            } else {
                None
            }
        }
        AudioCaptureState::Listening { .. } => None,
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct DspRunInput<'a> {
    pub auto_sync_with_audio: bool,
    pub prosody_enabled: bool,
    pub auto_sync_with_cc: bool,
    pub is_playing: bool,
    pub playback_stopped: bool,
    pub visible: bool,
    pub fullscreen_hidden: bool,
    pub showcase_active: bool,
    pub is_live_wall_mode: bool,
    pub has_online_lyrics: bool,
    pub ext_has_captions: bool,
    pub has_lines: bool,
    pub has_manual_override: bool,
    pub user_customized_map: bool,
    pub auto_sync_source: AutoSyncSource,
    pub is_plain: bool,
    pub can_learn_words: bool,
    pub word_cache_complete: bool,
    pub ext_driving: bool,
    pub cc_fetch_state: &'a str,
    pub grace_elapsed_ms: u64,
    pub media_pos_sec: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DspRunDecision {
    Run {
        mode: DspSessionMode,
        start_in_mid_mode: bool,
    },
    DeferForCcGrace,
    Stop,
}

fn prosody_badge(current: &str, cached: bool) -> Option<&'static str> {
    if cached {
        Some("🎧 DSP: từng từ (cache)")
    } else if current.starts_with("🎧 DSP:") {
        Some("")
    } else {
        None
    }
}
#[test]
fn prosody_badge_keeps_existing_sync_source() {
    for text in ["", "🎯 Tự căn YT CC", "✓ Đồng thuận", "Lời thuần"] {
        assert_eq!(prosody_badge(text, false), None)
    }
    assert_eq!(prosody_badge("🎧 DSP: listening", false), Some(""));
    assert_eq!(prosody_badge("", true), Some("🎧 DSP: từng từ (cache)"));
}
pub(crate) fn evaluate_audio_dsp_decision(inp: &DspRunInput<'_>) -> DspRunDecision {
    if !inp.auto_sync_with_audio
        || !inp.is_playing
        || inp.playback_stopped
        || !inp.visible
        || inp.fullscreen_hidden
        || inp.showcase_active
        || (!inp.has_lines && !inp.is_live_wall_mode)
    {
        return DspRunDecision::Stop;
    }
    let fallback = if inp.prosody_enabled {
        DspRunDecision::Run {
            mode: DspSessionMode::ProsodyOnly {
                is_speech: inp.ext_has_captions || inp.is_live_wall_mode,
            },
            start_in_mid_mode: false,
        }
    } else {
        DspRunDecision::Stop
    };
    if inp.is_live_wall_mode
        || !inp.has_online_lyrics
        || inp.ext_has_captions
        || inp.has_manual_override
        || inp.user_customized_map
    {
        return fallback;
    }

    // YouTube CC startup grace window (2.5s): avoid WASAPI churn and let YT CC settle first
    if inp.ext_driving
        && inp.auto_sync_with_cc
        && inp.cc_fetch_state.is_empty()
        && inp.grace_elapsed_ms < DSP_CC_GRACE_MS
    {
        return DspRunDecision::DeferForCcGrace;
    }

    // Confirmed YouTube CC alignment always owns live timing; run WordLearnOnly iff eligible & incomplete
    if inp.auto_sync_source == AutoSyncSource::YoutubeCc {
        return if !inp.is_plain && inp.can_learn_words && !inp.word_cache_complete {
            DspRunDecision::Run {
                mode: DspSessionMode::WordLearnOnly,
                start_in_mid_mode: true,
            }
        } else {
            fallback
        };
    }

    if inp.is_plain {
        return DspRunDecision::Run {
            mode: DspSessionMode::PlainPace,
            start_in_mid_mode: false,
        };
    }

    let mode = if inp.can_learn_words && !inp.word_cache_complete {
        DspSessionMode::LiveAlignAndLearn
    } else {
        DspSessionMode::LiveAlignOnly
    };
    let start_in_mid_mode =
        inp.auto_sync_source == AutoSyncSource::AudioDsp || inp.media_pos_sec > 5.0;
    DspRunDecision::Run {
        mode,
        start_in_mid_mode,
    }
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

pub(crate) fn should_accept_dsp_event(
    auto_sync_with_audio: bool,
    has_active_session: bool,
    current_gen: u64,
    event_gen: u64,
) -> bool {
    auto_sync_with_audio && has_active_session && current_gen == event_gen
}

fn should_accept_word_event(auto: bool, active: bool, current_gen: u64, event_gen: u64, current_epoch: u64, event_epoch: u64) -> bool {
    should_accept_dsp_event(auto, active, current_gen, event_gen) && current_epoch == event_epoch
}
pub(crate) fn record_worker_audible_progress(current_worker: &mut f64, reported: f64) {
    if reported.is_finite() && reported > *current_worker {
        *current_worker = reported;
    }
}

pub(crate) fn commit_worker_audible_progress(committed: &mut f64, current_worker: &mut f64) {
    if current_worker.is_finite() && *current_worker > 0.0 {
        *committed += *current_worker;
    }
    *current_worker = 0.0;
}

pub(crate) fn record_learned_line_update(
    updated_lines: &[usize],
    update: &LearnedLineUpdate,
    applied_word_timings: &mut bool,
    learned_confidences: &mut HashMap<usize, f32>,
    session_learned_words: &mut HashMap<usize, (Option<String>, CachedLineWords)>,
) -> bool {
    if updated_lines.is_empty() {
        return false;
    }
    *applied_word_timings = true;
    if !updated_lines.contains(&update.line_idx) {
        return true;
    }
    let should_update_conf = learned_confidences
        .get(&update.line_idx)
        .is_none_or(|&prev| update.timing.confidence > prev);
    if should_update_conf {
        learned_confidences.insert(update.line_idx, update.timing.confidence);
    }
    let should_buffer = session_learned_words
        .get(&update.line_idx)
        .is_none_or(|(_, prev)| update.timing.confidence > prev.confidence);
    if should_buffer {
        session_learned_words.insert(
            update.line_idx,
            (update.chorus_key.clone(), update.timing.clone()),
        );
    }
    true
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

pub(crate) fn is_effective_plain(
    cand_is_plain: bool,
    plain_upgraded_by_cc: bool,
    auto_sync_source: AutoSyncSource,
) -> bool {
    cand_is_plain && !plain_upgraded_by_cc && auto_sync_source != AutoSyncSource::YoutubeCc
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

pub(crate) fn dsp_can_own_status_badge(badge: &str) -> bool {
    badge.is_empty()
        || badge.starts_with("🎧 DSP:")
        || badge.starts_with("Lời thuần")
        || badge.starts_with("✓ Đồng thuận")
}

#[cfg(test)]
mod tests;
