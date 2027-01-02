use super::super::*;
use crate::align::LineTimingSource;
use crate::state::alignment::can_use_cc_v2_cache;

fn sample_track_and_dsp() -> (TrackSessionState, DspSessionState) {
    let synced = parse_lrc_full(
        "[00:10.00] First line here\n[00:15.00] Second line here\n[00:20.00] Third line here",
        180.0,
    );
    let mut track = TrackSessionState::new(String::new());
    track.title = "Sample Song".into();
    track.artist = "Sample Artist".into();
    track.sig = "sample artist|sample song".into();
    track.has_online_lyrics = true;
    track.bubbles = synced.bubbles;
    track.lines = synced.lines;
    let dsp = DspSessionState::new(Instant::now());
    (track, dsp)
}

#[test]
fn test_unified_offset_slider_flushes_old_cache_clears_session_map_and_invalidates_stale_events() {
    crate::config::with_temp_app_data_dir("t13_slider", |tmp| {
        let word_dir = tmp.join("dsp_words");
        let (mut track, mut dsp) = sample_track_and_dsp();
        let mut cfg = AppConfig::default();
        let mut alignment = AlignmentWorker::new(HWND::default());

        // Seed DSP session with active DJ drop session_time_map, learned words on old timeline,
        // drift warning, and pending alignment generation.
        dsp.track_gen = 11;
        dsp.active_session_key = "active-dsp".into();
        let mut sess_map = LyricTimeMap {
            offset_ms: -2000,
            ..Default::default()
        };
        sess_map.set_auto_synced(AutoSyncSource::AudioDsp);
        sess_map.add_session_drop_anchor_pair(30.0, 42.0, 28.0);
        dsp.session_time_map = Some(sess_map);
        dsp.pause_hold_sec = Some(28.0);
        dsp.visual_offset_bias_sec = 0.4;
        dsp.word_cache_key = "old_timeline_key".into();
        dsp.eligible_line_count = 3;
        dsp.session_audible_sec = 25.0;
        dsp.source_word_timings.insert(0, (10.0, 10.5, 1.0));
        track.bubbles[0].start_time = 10.25;
        dsp.session_learned_words.insert(
            0,
            (
                None,
                CachedLineWords {
                    confidence: 0.85,
                    words: vec![(250, 750), (750, 1200), (1200, 1700)],
                },
            ),
        );
        track.sync_status_badge = "🎧 DSP: khóa -2.00s".into();
        track.current_time_map.offset_ms = -2000;
        track.current_time_map.set_auto_synced(AutoSyncSource::AudioDsp);
        track.current_offset_ms = -2000;

        // Simulate slider moving to +500ms (H2)
        let res = apply_time_map_mutation_core(
            &mut track,
            &mut dsp,
            &mut cfg,
            &mut alignment,
            "vidSlider11",
            180.0,
            false,
            &word_dir,
            None,
            TimeMapMutation::SetOffsetMs(500),
        );

        assert!(res.changed);
        assert!(res.config_dirty);
        assert!(res.word_timings_restored);
        assert_eq!(track.current_offset_ms, 500);
        assert_eq!(track.current_time_map.offset_ms, 500);
        assert!(track.current_time_map.is_user_customized());
        // Old word cache was flushed under the OLD timeline key before mutating map
        let saved_wc = load_dsp_word_cache_in(&word_dir, "old_timeline_key")
            .expect("old timeline word cache must be flushed before mutation");
        assert_eq!(saved_wc.lines.len(), 1);
        // Source word timing restored on track bubbles
        assert!((track.bubbles[0].start_time - 10.0).abs() < 1e-6);
        assert!(dsp.word_cache_key.is_empty());
        // Stale DSP session_time_map & pause hold cleared; track_gen incremented so old events drop
        assert!(dsp.session_time_map.is_none());
        assert!(dsp.pause_hold_sec.is_none());
        assert_eq!(dsp.visual_offset_bias_sec, 0.0);
        assert_eq!(dsp.track_gen, 12);
        assert!(!should_accept_dsp_event(true, true, dsp.track_gen, 11));
        // Badge updated from new map
        assert!(track.sync_status_badge.is_empty());
        // Config staged under vid key
        assert_eq!(
            cfg.get_track_time_map_for("vidSlider11", &track.sig, 180.0).offset_ms,
            500
        );

        // Clicking 0.00s reset via SetOffsetMs(0) clears offset and removes entry from config
        let res0 = apply_time_map_mutation_core(
            &mut track,
            &mut dsp,
            &mut cfg,
            &mut alignment,
            "vidSlider11",
            180.0,
            false,
            &word_dir,
            None,
            TimeMapMutation::SetOffsetMs(0),
        );
        assert!(res0.changed);
        assert!(res0.config_dirty);
        assert_eq!(track.current_offset_ms, 0);
        assert!(track.current_time_map.is_identity());
        assert!(cfg.get_track_time_map_for("vidSlider11", &track.sig, 180.0).is_identity());
    });
}

#[test]
fn test_lyric_rate_slider_coalesces_noop_and_clears_session_map() {
    crate::config::with_temp_app_data_dir("t13_rate", |tmp| {
        let word_dir = tmp.join("dsp_words");
        let (mut track, mut dsp) = sample_track_and_dsp();
        let mut cfg = AppConfig::default();
        let mut alignment = AlignmentWorker::new(HWND::default());
        dsp.session_time_map = Some(LyricTimeMap::default());
        track.drift_warning = Some((Instant::now(), 1.8));
        track.sync_status_badge = "⚠ Có thể lệch 1.8s · Tạm dừng học từ".into();

        let r1 = apply_time_map_mutation_core(
            &mut track,
            &mut dsp,
            &mut cfg,
            &mut alignment,
            "vidRate1111",
            180.0,
            false,
            &word_dir,
            None,
            TimeMapMutation::SetLyricRate(1.15),
        );
        assert!(r1.changed);
        assert!(r1.config_dirty);
        assert!((track.current_time_map.lyric_rate - 1.15).abs() < 1e-6);
        assert!(dsp.session_time_map.is_none());
        assert!(track.drift_warning.is_none());
        assert!(track.sync_status_badge.is_empty());

        // Same rate again with clean session is a no-op (no spurious config dirty / disk save)
        let r2 = apply_time_map_mutation_core(
            &mut track,
            &mut dsp,
            &mut cfg,
            &mut alignment,
            "vidRate1111",
            180.0,
            false,
            &word_dir,
            None,
            TimeMapMutation::SetLyricRate(1.15),
        );
        assert!(!r2.changed);
        assert!(!r2.config_dirty);
    });
}

#[test]
fn test_hybrid_cc_manual_edit_preserved_on_cc_off_and_never_persisted_across_restart() {
    crate::config::with_temp_app_data_dir("t13_hybrid", |tmp| {
        let word_dir = tmp.join("dsp_words");
        let (mut track, mut dsp) = sample_track_and_dsp();
        let mut cfg = AppConfig::default();
        let mut alignment = AlignmentWorker::new(HWND::default());

        // Active Hybrid CC (video-domain lines, 0 anchors, 1.0x, 0ms)
        track.cc_sources = vec![
            LineTimingSource::WordOffsets,
            LineTimingSource::Cue,
            LineTimingSource::Fallback,
        ];
        track.sync_status_badge = "🎯 Hybrid CC (2/3 câu)".into();

        // 1. User tweaks offset +300ms on top of Hybrid CC
        let r_edit = apply_time_map_mutation_core(
            &mut track,
            &mut dsp,
            &mut cfg,
            &mut alignment,
            "vidHybrid11",
            180.0,
            false,
            &word_dir,
            None,
            TimeMapMutation::SetOffsetMs(300),
        );
        assert!(r_edit.changed);
        assert_eq!(track.current_offset_ms, 300);
        assert_eq!(track.current_time_map.offset_ms, 300);
        // MUST NOT persist video-domain offset into studio `track_time_maps` (prevents restart double-shift!)
        assert!(!r_edit.config_dirty);
        assert!(
            cfg.get_track_time_map_for("vidHybrid11", &track.sig, 180.0).is_identity(),
            "Hybrid CC manual offset must not pollute studio track_time_maps across restart"
        );

        // 2. Toggling Auto-Sync CC OFF MUST preserve user manual edit & Hybrid lines (no offset desync!)
        let r_cc_off = apply_time_map_mutation_core(
            &mut track,
            &mut dsp,
            &mut cfg,
            &mut alignment,
            "vidHybrid11",
            180.0,
            false,
            &word_dir,
            None,
            TimeMapMutation::DisableAutoSync(AutoSyncSource::YoutubeCc),
        );
        assert!(!r_cc_off.changed);
        assert!(!r_cc_off.restore_online_candidate);
        assert_eq!(track.current_offset_ms, 300);
        assert_eq!(track.current_time_map.offset_ms, 300);
        assert_eq!(track.cc_sources.len(), 3);

        // 3. Clicking Reset (ClearAnchors { reset_rate: true }) cleanly exits Hybrid CC & restores studio candidate
        let r_reset = apply_time_map_mutation_core(
            &mut track,
            &mut dsp,
            &mut cfg,
            &mut alignment,
            "vidHybrid11",
            180.0,
            false,
            &word_dir,
            None,
            TimeMapMutation::ClearAnchors { reset_rate: true },
        );
        assert!(r_reset.changed);
        assert!(r_reset.restore_online_candidate);
        assert!(track.cc_sources.is_empty());
        assert_eq!(track.current_offset_ms, 0);
        assert!(track.current_time_map.is_identity());
        assert!(track.sync_status_badge.is_empty());

        // 4. Hybrid CC with ZERO anchors / 1.0x / 0ms (no manual edit) -> disabling CC restores studio cleanly
        track.cc_sources = vec![LineTimingSource::Cue; 3];
        track.sync_status_badge = "🎯 Hybrid CC".into();
        let r_clean_off = apply_time_map_mutation_core(
            &mut track,
            &mut dsp,
            &mut cfg,
            &mut alignment,
            "vidHybrid11",
            180.0,
            false,
            &word_dir,
            None,
            TimeMapMutation::DisableAutoSync(AutoSyncSource::YoutubeCc),
        );
        assert!(r_clean_off.changed);
        assert!(r_clean_off.restore_online_candidate);
        assert!(track.cc_sources.is_empty());
        assert!(track.sync_status_badge.is_empty());
    });
}

#[test]
fn test_cc_v2_cache_bypassed_on_drift_warning_and_none_fallback_keeps_warning() {
    let mut cached = LyricTimeMap {
        offset_ms: 4200,
        ..Default::default()
    };
    cached.set_auto_synced(AutoSyncSource::YoutubeCc);

    assert!(can_use_cc_v2_cache(false, false, &cached));
    assert!(
        !can_use_cc_v2_cache(false, true, &cached),
        "DriftWarning must bypass CC v2 cache instead of overwriting warning badge"
    );
    assert!(!can_use_cc_v2_cache(true, false, &cached));
    assert!(!can_use_cc_v2_cache(false, false, &LyricTimeMap::default()));

    // apply_worker_none_fallbacks must never erase an active DriftWarning badge
    let (mut track, _) = sample_track_and_dsp();
    track.candidate_pool.push(MatchedLyrics {
        provider: "lrclib".into(),
        raw_lrc: "[00:10.00] First line here".into(),
        secondary_lrc: None,
        format: LyricFormat::Lrc,
        duration: 180.0,
        is_plain: false,
        match_score: 100.0,
        title_sim: 1.0,
        artist_sim: 1.0,
        matched_title: "Sample Song".into(),
        matched_artist: "Sample Artist".into(),
        matched_duration: Some(180.0),
        is_reference_fallback: false,
        consensus_count: 2,
        resolved_title: "Sample Song".into(),
        resolved_artist: "Sample Artist".into(),
        resolved_source: "Tiêu đề".into(),
        resolved_iso_lang: "en".into(),
    });
    track.drift_warning = Some((Instant::now(), 1.9));
    track.sync_status_badge = "⚠ Có thể lệch 1.9s · Tạm dừng học từ".into();

    let toast = apply_worker_none_fallbacks(&mut track, 180.0, "vidDrift111", true, false);
    assert!(toast.is_none());
    assert!(
        track.sync_status_badge.starts_with("⚠ Có thể lệch 1.9s"),
        "DriftWarning badge must survive worker-none fallback, got '{}'",
        track.sync_status_badge
    );
}

#[test]
fn test_refetch_rename_clear_override_and_fallback_cc_lang_switch() {
    let (mut track, _) = sample_track_and_dsp();
    let mut cfg = AppConfig::default();

    // 1. Refetch / rename resets AudioDsp offset & clears persisted entry
    let mut dsp_map = LyricTimeMap {
        offset_ms: -3500,
        ..Default::default()
    };
    dsp_map.set_auto_synced(AutoSyncSource::AudioDsp);
    track.current_time_map = dsp_map.clone();
    track.current_offset_ms = -3500;
    cfg.set_track_time_map_for("vidRefetch1", &track.sig, 180.0, &dsp_map);

    assert!(reset_auto_synced_time_map_for_new_lyrics(
        &mut track,
        &mut cfg,
        "vidRefetch1",
        180.0,
        false
    ));
    assert!(track.current_time_map.is_identity());
    assert_eq!(track.current_offset_ms, 0);
    assert!(cfg.get_track_time_map_for("vidRefetch1", &track.sig, 180.0).is_identity());

    // Manual offset IS preserved on refetch / rename
    track.current_time_map.set_offset_ms(900);
    track.current_offset_ms = 900;
    assert!(!reset_auto_synced_time_map_for_new_lyrics(
        &mut track,
        &mut cfg,
        "vidRefetch1",
        180.0,
        false
    ));
    assert_eq!(track.current_offset_ms, 900);

    // 2. CMD_CLEAR_OVERRIDE clears override & timing even when sig is empty (symbol-only title)
    let mut source = SourceArbitrationState::new();
    source.last_ext_video_id = "vidSymOnly1".into();
    source.ext_has_captions = true;
    track.sig.clear();
    track.has_manual_override = true;
    track.current_time_map.set_offset_ms(1400);
    track.current_offset_ms = 1400;
    cfg.set_track_time_map_for("vidSymOnly1", "", 180.0, &track.current_time_map);

    let _ = apply_cleared_override_state(&mut track, &mut source, &mut cfg, 180.0);
    assert!(!track.has_manual_override);
    assert!(!source.ext_has_captions);
    assert!(track.current_time_map.is_identity());
    assert_eq!(track.current_offset_ms, 0);
    assert!(
        cfg.get_track_time_map_for("vidSymOnly1", "", 180.0).is_identity(),
        "Cleared override on symbol-only YouTube title must also clear persisted vid time map"
    );

    // 3. Switching CC subtitle language while viewing fallback CC applies immediately
    assert!(should_apply_fallback_cc_immediately(false, true, false, false));
    assert!(should_apply_fallback_cc_immediately(true, false, false, false));
    assert!(!should_apply_fallback_cc_immediately(false, true, true, false));
    assert!(!should_apply_fallback_cc_immediately(false, true, false, true));
}

#[test]
fn test_disable_audio_dsp_keeps_manual_clears_dsp_and_reset_deletes_word_cache() {
    crate::config::with_temp_app_data_dir("t13_dsp_toggle", |tmp| {
        let word_dir = tmp.join("dsp_words");
        let (mut track, mut dsp) = sample_track_and_dsp();
        let mut cfg = AppConfig::default();
        let mut alignment = AlignmentWorker::new(HWND::default());

        // 1. Disabling Audio DSP clears AudioDsp offset + drift_warning + persisted config entry
        let mut dsp_map = LyricTimeMap {
            offset_ms: -2200,
            ..Default::default()
        };
        dsp_map.set_auto_synced(AutoSyncSource::AudioDsp);
        track.current_time_map = dsp_map.clone();
        track.current_offset_ms = -2200;
        track.drift_warning = Some((Instant::now(), 1.5));
        track.sync_status_badge = "⚠ Có thể lệch 1.5s · Tạm dừng học từ".into();
        cfg.set_track_time_map_for("vidDspOff11", &track.sig, 180.0, &dsp_map);
        dsp.session_time_map = Some(dsp_map);

        let r_off = apply_time_map_mutation_core(
            &mut track,
            &mut dsp,
            &mut cfg,
            &mut alignment,
            "vidDspOff11",
            180.0,
            false,
            &word_dir,
            None,
            TimeMapMutation::DisableAutoSync(AutoSyncSource::AudioDsp),
        );
        assert!(r_off.changed);
        assert!(r_off.config_dirty);
        assert!(track.current_time_map.is_identity());
        assert_eq!(track.current_offset_ms, 0);
        assert!(track.drift_warning.is_none());
        assert!(track.sync_status_badge.is_empty());
        assert!(dsp.session_time_map.is_none());
        assert!(cfg.get_track_time_map_for("vidDspOff11", &track.sig, 180.0).is_identity());

        // 2. Disabling Audio DSP preserves manual user offset
        track.current_time_map.set_offset_ms(750);
        track.current_offset_ms = 750;
        let _ = apply_time_map_mutation_core(
            &mut track,
            &mut dsp,
            &mut cfg,
            &mut alignment,
            "vidDspOff11",
            180.0,
            false,
            &word_dir,
            None,
            TimeMapMutation::DisableAutoSync(AutoSyncSource::AudioDsp),
        );
        assert_eq!(track.current_offset_ms, 750);
        assert_eq!(track.current_time_map.offset_ms, 750);

        // 3. Full Reset (ClearAnchors { reset_rate: true }) deletes existing word cache file & clears YoutubeCc badge
        let mut entry = DspWordCacheEntry {
            version: crate::dsp_sync::DSP_WORD_CACHE_VERSION,
            cached_at_unix: crate::config::now_unix_secs(),
            eligible_lines: 3,
            ..Default::default()
        };
        entry.lines.insert(
            0,
            CachedLineWords {
                confidence: 0.9,
                words: vec![(0, 400), (400, 800)],
            },
        );
        save_dsp_word_cache_in(&word_dir, "reset_del_key", &entry);
        assert!(load_dsp_word_cache_in(&word_dir, "reset_del_key").is_some());

        dsp.word_cache_key = "reset_del_key".into();
        let mut yt_map = LyricTimeMap {
            offset_ms: 3000,
            ..Default::default()
        };
        yt_map.set_auto_synced(AutoSyncSource::YoutubeCc);
        track.current_time_map = yt_map;
        track.current_offset_ms = 3000;
        track.last_auto_aligned_key = "cc2|r1|vid|0|abc|def".into();
        track.sync_status_badge = "🎯 Tự căn YT CC (cache v2)".into();

        let _ = apply_time_map_mutation_core(
            &mut track,
            &mut dsp,
            &mut cfg,
            &mut alignment,
            "vidDspOff11",
            180.0,
            false,
            &word_dir,
            None,
            TimeMapMutation::ClearAnchors { reset_rate: true },
        );
        assert!(
            load_dsp_word_cache_in(&word_dir, "reset_del_key").is_none(),
            "Full reset must delete existing DSP word cache file"
        );
        assert!(track.last_auto_aligned_key.is_empty());
        assert!(track.sync_status_badge.is_empty());
    });
}
