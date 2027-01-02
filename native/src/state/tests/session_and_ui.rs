use super::super::*;

#[test]
fn test_dsp_word_cache_flush_guards_noop_and_prevents_double_count_attempts() {
    let dir = std::env::temp_dir().join(format!(
        "float_lyric_state_flush_test_{}_{}",
        std::process::id(),
        crate::config::now_unix_secs()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let key = "test_track_key_01";
    let mut complete = false;
    let mut attempt_recorded = false;
    let mut learned: HashMap<usize, (Option<String>, CachedLineWords)> = HashMap::new();

    // 1. Brief < 20s skip with 0 lines -> NO disk write
    assert!(!flush_dsp_word_cache_in(
        &dir,
        key,
        &mut complete,
        20,
        &mut learned,
        12.0,
        &mut attempt_recorded
    ));
    assert!(!dir.join(format!("{key}.json")).exists());
    assert!(!attempt_recorded);

    // 2. Brief < 20s with 2 lines (< 6 min and < 35%) -> NO disk write, keeps buffered lines
    learned.insert(
        0,
        (
            Some("hello world again".into()),
            CachedLineWords {
                confidence: 0.78,
                words: vec![(0, 400), (400, 900), (900, 1400)],
            },
        ),
    );
    learned.insert(
        1,
        (
            None,
            CachedLineWords {
                confidence: 0.80,
                words: vec![(0, 500), (500, 1100)],
            },
        ),
    );
    assert!(!flush_dsp_word_cache_in(
        &dir,
        key,
        &mut complete,
        20,
        &mut learned,
        15.0,
        &mut attempt_recorded
    ));
    assert!(!dir.join(format!("{key}.json")).exists());
    assert_eq!(learned.len(), 2, "Sub-threshold buffer must be retained");

    // 3. Crossing 20s audible -> saves once, increments attempts to 1, clears buffer
    assert!(flush_dsp_word_cache_in(
        &dir,
        key,
        &mut complete,
        20,
        &mut learned,
        24.0,
        &mut attempt_recorded
    ));
    assert!(attempt_recorded);
    assert!(learned.is_empty());
    let saved = load_dsp_word_cache_in(&dir, key).expect("entry saved");
    assert_eq!(saved.attempts, 1);
    assert_eq!(saved.lines.len(), 2);

    // 4. Subsequent flush on pause/exit with no new lines -> NO-OP, attempts stays 1
    assert!(!flush_dsp_word_cache_in(
        &dir,
        key,
        &mut complete,
        20,
        &mut learned,
        28.0,
        &mut attempt_recorded
    ));
    let saved2 = load_dsp_word_cache_in(&dir, key).expect("entry still present");
    assert_eq!(saved2.attempts, 1, "Repeated flushes must NEVER double-count attempts");

    // 5. Subsequent flush with 1 new line -> updates disk, attempts STILL 1
    learned.insert(
        2,
        (
            None,
            CachedLineWords {
                confidence: 0.85,
                words: vec![(0, 350), (350, 900)],
            },
        ),
    );
    assert!(flush_dsp_word_cache_in(
        &dir,
        key,
        &mut complete,
        20,
        &mut learned,
        35.0,
        &mut attempt_recorded
    ));
    let saved3 = load_dsp_word_cache_in(&dir, key).expect("entry updated");
    assert_eq!(saved3.attempts, 1);
    assert_eq!(saved3.lines.len(), 3);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_worker_audible_progress_accumulates_across_restarts() {
    let dir = std::env::temp_dir().join(format!(
        "float_lyric_state_accum_test_{}_{}",
        std::process::id(),
        crate::config::now_unix_secs()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let key = "test_accum_key_01";
    let mut committed = 0.0f64;
    let mut worker = 0.0f64;
    let mut complete = false;
    let mut attempt_recorded = false;
    let mut learned: HashMap<usize, (Option<String>, CachedLineWords)> = HashMap::new();

    // Worker 1 plays 12s -> below 20s threshold
    record_worker_audible_progress(&mut worker, 6.0);
    record_worker_audible_progress(&mut worker, 12.0);
    assert!(!flush_dsp_word_cache_in(
        &dir,
        key,
        &mut complete,
        20,
        &mut learned,
        committed + worker,
        &mut attempt_recorded
    ));
    commit_worker_audible_progress(&mut committed, &mut worker);
    assert!((committed - 12.0).abs() < 1e-6);
    assert_eq!(worker, 0.0);

    // Worker 2 restarts and plays another 12s -> total 24s >= 20s!
    record_worker_audible_progress(&mut worker, 6.0);
    record_worker_audible_progress(&mut worker, 12.0);
    assert!(flush_dsp_word_cache_in(
        &dir,
        key,
        &mut complete,
        20,
        &mut learned,
        committed + worker,
        &mut attempt_recorded
    ));
    let saved = load_dsp_word_cache_in(&dir, key).expect("entry saved after 12s + 12s = 24s");
    assert_eq!(saved.attempts, 1);

    // Repeated flush while worker 2 keeps running must NOT double-count attempts
    record_worker_audible_progress(&mut worker, 14.0);
    assert!(!flush_dsp_word_cache_in(
        &dir,
        key,
        &mut complete,
        20,
        &mut learned,
        committed + worker,
        &mut attempt_recorded
    ));
    commit_worker_audible_progress(&mut committed, &mut worker);
    assert!((committed - 26.0).abs() < 1e-6);
    assert_eq!(worker, 0.0);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_record_learned_line_update_only_persists_applied_line_idx() {
    let mut applied = false;
    let mut confs: HashMap<usize, f32> = HashMap::new();
    let mut buffered: HashMap<usize, (Option<String>, CachedLineWords)> = HashMap::new();
    let update = LearnedLineUpdate {
        line_idx: 0,
        chorus_key: Some("shine bright".to_string()),
        timing: CachedLineWords {
            confidence: 0.88,
            words: vec![(0, 400), (400, 900)],
        },
    };

    // Propagated chorus line 2 updated, but source line 0 was rejected
    assert!(record_learned_line_update(
        &[2],
        &update,
        &mut applied,
        &mut confs,
        &mut buffered
    ));
    assert!(applied, "propagated line update must mark applied_word_timings");
    assert!(
        !confs.contains_key(&0),
        "rejected line_idx 0 must NOT be inserted into dsp_learned_confidences"
    );
    assert!(
        !buffered.contains_key(&0),
        "rejected line_idx 0 must NOT be inserted into dsp_session_learned_words"
    );

    // When source line 0 IS in updated_lines, it must be recorded
    assert!(record_learned_line_update(
        &[0, 2],
        &update,
        &mut applied,
        &mut confs,
        &mut buffered
    ));
    assert_eq!(confs.get(&0).copied(), Some(0.88));
    assert!(buffered.contains_key(&0));
}

#[test]
fn project3_word_event_rejects_prior_seek_even_in_same_track() {
    let mut dsp = DspSessionState::new(Instant::now());
    let gen = dsp.track_gen;
    let old_epoch = dsp.seek_epoch;
    assert!(should_accept_dsp_event(true, true, gen, gen));
    dsp.seek_epoch = dsp.seek_epoch.wrapping_add(1);
    assert!(!should_accept_word_event(true, true, gen, gen, dsp.seek_epoch, old_epoch));
    assert!(should_accept_word_event(true, true, gen, gen, dsp.seek_epoch, dsp.seek_epoch));
    dsp.reset_session();
    assert!(!should_accept_dsp_event(true, true, dsp.track_gen, gen));
}
#[test]
fn project3_source_timing_snapshot_rollback_is_exact() {
    let mut synced = parse_lrc_full("[00:01.00] aa bb cc\n[00:05.00] dd ee", 9.0);
    let timing = |b: &[LyricWordBubble]| b.iter().map(|w| (w.start_time, w.end_time, w.emphasis)).collect::<Vec<_>>();
    let original = timing(&synced.bubbles);
    let mut snapshot = HashMap::new();
    remember_word_timings(&synced.lines[0], &synced.bubbles, &mut snapshot);
    assert!(apply_line_relative_word_timings(&synced.lines, &mut synced.bubbles, 0, &[(0, 250), (250, 900), (900, 1800)]));
    assert_ne!(timing(&synced.bubbles), original);
    remember_word_timings(&synced.lines[0], &synced.bubbles, &mut snapshot);
    assert_eq!(snapshot.len(), 3);
    assert!(restore_word_timings(&mut synced.bubbles, &mut snapshot));
    assert_eq!(timing(&synced.bubbles), original);
    assert!(snapshot.is_empty());
    assert!(!restore_word_timings(&mut synced.bubbles, &mut snapshot));
}

#[test]
fn project3_timeline_cache_identity_survives_cold_lock_but_not_source_changes() {
    let raw = "[00:01.00] aa bb cc\n[00:05.00] dd ee";
    let mut synced = parse_lrc_full(raw, 9.0);
    let mut map = LyricTimeMap::default();
    let identity = word_cache_timeline_identity(&synced.lines, "", &map, raw);
    map.offset_ms = 1200;
    map.set_auto_synced(AutoSyncSource::AudioDsp);
    assert_eq!(identity, word_cache_timeline_identity(&synced.lines, "", &map, raw));
    let key_before = dsp_word_cache_key("synthetic-video", "sample", 9.0, "fixture", &identity);
    let key_after = dsp_word_cache_key("synthetic-video", "sample", 9.0, "fixture", &word_cache_timeline_identity(&synced.lines, "", &map, raw));
    let mut entry = DspWordCacheEntry::default();
    let observed = CachedLineWords { confidence: 0.88, words: vec![(0,250),(250,900),(900,1800)] };
    assert!(entry.merge_session(&[(0, None, observed.clone())], 25.0, 2));
    let dir = std::env::temp_dir().join(format!("float_lyric_p3_identity_{}", std::process::id()));
    save_dsp_word_cache_in(&dir, &key_before, &entry);
    let loaded = load_dsp_word_cache_in(&dir, &key_after).expect("cold lock result must reopen");
    assert_eq!(loaded.lines.get(&0), Some(&observed));
    let mut snapshot = HashMap::new();
    let (conf, count) = apply_dsp_word_cache_entry(&synced.lines, &mut synced.bubbles, &loaded, &mut snapshot);
    assert_eq!(count, 1);
    assert_eq!(conf.get(&0), Some(&0.88));
    assert!(restore_word_timings(&mut synced.bubbles, &mut snapshot));
    let _ = std::fs::remove_file(dir.join(format!("{key_before}.json")));
    map.set_auto_synced(AutoSyncSource::YoutubeCc);
    assert_ne!(identity, word_cache_timeline_identity(&synced.lines, "", &map, raw));
    map = LyricTimeMap::default();
    assert_ne!(identity, word_cache_timeline_identity(&synced.lines, "different-cc", &map, raw));
    synced.lines[0].end_time -= 0.1;
    assert_ne!(identity, word_cache_timeline_identity(&synced.lines, "", &map, raw));
}
#[test]
fn test_apply_dsp_word_cache_entry_warm_starts_exact_only() {
    let raw = "[00:01.00] shine bright like diamonds\n\
               [00:03.00] walking through the rain\n\
               [00:07.00] shine bright like diamonds\n\
               [00:09.00] shine bright like diamonds\n\
               [00:14.00] ending line here\n";
    let mut synced = parse_lrc_full(raw, 20.0);
    assert_eq!(synced.lines.len(), 5);
    // Line 0 span = 2.0s; line 2 span = 2.0s (ratio 1.0, valid); line 3 span = 5.0s (ratio 2.5, rejected)
    let words_per_line = build_words_per_line(&synced.lines, &synced.bubbles);
    assert_eq!(words_per_line[0].len(), 4);
    assert_eq!(count_eligible_word_lines(&synced.lines, &synced.bubbles), 5);

    let orig_line2_w1_start = synced.bubbles[synced.lines[2].word_start_idx + 1].start_time;
    let orig_line3_w1_start = synced.bubbles[synced.lines[3].word_start_idx + 1].start_time;

    let mut entry = DspWordCacheEntry::default();
    let line0_words = vec![(0, 300), (300, 750), (750, 1200), (1200, 1840)];
    entry.lines.insert(
        0,
        CachedLineWords {
            confidence: 0.88,
            words: line0_words.clone(),
        },
    );
    entry.chorus_templates.insert(
        crate::dsp_sync::normalized_chorus_key(&synced.lines[0].text).unwrap(),
        CachedLineWords {
            confidence: 0.88,
            words: line0_words,
        },
    );

    let (confs, applied) =
        apply_dsp_word_cache_entry(&synced.lines, &mut synced.bubbles, &entry, &mut HashMap::new());
    assert_eq!(applied, 1, "only the exact line may change");
    assert_eq!(confs.len(), 1);
    assert_eq!(confs.get(&0).copied(), Some(0.88));
    assert!(!confs.contains_key(&2), "chorus fallback must stay learnable");
    let expected_line2_w1 = orig_line2_w1_start;
    assert!((synced.bubbles[synced.lines[0].word_start_idx + 1].start_time - 1.30).abs() < 0.01);
    assert!(
        (synced.bubbles[synced.lines[2].word_start_idx + 1].start_time - expected_line2_w1)
            .abs()
            < 0.01
    );
    assert!(
        (synced.bubbles[synced.lines[3].word_start_idx + 1].start_time - orig_line3_w1_start)
            .abs()
            < 1e-6
    );
}

#[test]
fn test_compute_dsp_status_badge_learning_cache_and_yt_cc_protection() {
    let listening = AudioCaptureState::Listening {
        app_label: "Chrome".into(),
    };
    // YT CC badge must never be overwritten
    assert_eq!(
        compute_dsp_status_badge(
            "🎯 Tự căn YT CC (+1.20s · 18 câu)",
            true,
            false,
            &listening,
            None,
            0,
            true,
            3,
            20,
            false,
            true,
            false
        ),
        None
    );

    // WordLearnOnly shows progress
    assert_eq!(
        compute_dsp_status_badge(
            "",
            true,
            false,
            &listening,
            None,
            0,
            true,
            3,
            20,
            false,
            true,
            false
        ),
        Some("🎧 DSP: học từng từ (3/20 câu)".to_string())
    );

    // LiveAlignAndLearn shows lock badge before first learned line, then switches to progress
    assert_eq!(
        compute_dsp_status_badge(
            "",
            true,
            false,
            &listening,
            Some(DspLockKind::Verified),
            0,
            false,
            0,
            20,
            false,
            false,
            false
        ),
        Some("🎧 DSP: chuẩn nhịp".to_string())
    );
    assert_eq!(
        compute_dsp_status_badge(
            "🎧 DSP: chuẩn nhịp",
            true,
            false,
            &listening,
            Some(DspLockKind::Verified),
            0,
            false,
            2,
            20,
            false,
            true,
            false
        ),
        Some("🎧 DSP: học từng từ (2/20 câu)".to_string())
    );

    // Complete cache while Idle (0% CPU) keeps cache badge
    assert_eq!(
        compute_dsp_status_badge(
            "",
            true,
            false,
            &AudioCaptureState::Idle,
            None,
            0,
            false,
            16,
            20,
            true,
            true,
            true
        ),
        Some("🎧 DSP: từng từ (cache)".to_string())
    );

    // Toggled off clears DSP badge
    assert_eq!(
        compute_dsp_status_badge(
            "🎧 DSP: từng từ (cache)",
            false,
            false,
            &AudioCaptureState::Idle,
            None,
            0,
            false,
            0,
            0,
            false,
            false,
            false
        ),
        Some(String::new())
    );
}

#[test]
fn test_track_and_dsp_substruct_resets_leave_no_stale_state() {
    let mut track = TrackSessionState::new(String::new());
    track.has_online_lyrics = true;
    track.user_picked_candidate = true;
    track.plain_upgraded_by_cc = true;
    track.is_live_wall_mode = true;
    track.last_live_caption = "stale live caption".to_string();
    track.sync_status_badge = "🎧 DSP: Lock".to_string();
    track.ref_cc = Some(ReferenceCc {
        video_id: "vid1".to_string(),
        cues: Vec::new(),
        lang: Some("en".to_string()),
        is_asr: false,
    });
    track.reset_lyric_state(false);
    assert!(!track.has_online_lyrics);
    assert!(!track.user_picked_candidate);
    assert!(!track.plain_upgraded_by_cc);
    assert!(!track.is_live_wall_mode);
    assert!(track.last_live_caption.is_empty());
    assert!(track.ref_cc.is_some());
    track.reset_lyric_state(true);
    assert!(track.ref_cc.is_none());

    let mut dsp = DspSessionState::new(Instant::now());
    dsp.track_gen = 3;
    dsp.active_session_key = "k".to_string();
    dsp.pause_hold_sec = Some(12.0);
    dsp.plain_pos = Some(5.0);
    dsp.visual_offset_bias_sec = -0.3;
    dsp.worker_audible_sec = 4.5;
    dsp.reset_session();
    assert_eq!(dsp.track_gen, 4);
    assert!(dsp.active_session_key.is_empty());
    assert!(dsp.pause_hold_sec.is_none());
    assert!(dsp.plain_pos.is_none());
    assert_eq!(dsp.visual_offset_bias_sec, 0.0);
    assert!((dsp.session_audible_sec - 4.5).abs() < 1e-6);
    assert_eq!(dsp.worker_audible_sec, 0.0);

    dsp.word_cache_key = "wc".to_string();
    dsp.word_cache_complete = true;
    dsp.applied_word_timings = true;
    dsp.reset_word_cache_state();
    assert!(dsp.word_cache_key.is_empty());
    assert!(!dsp.word_cache_complete);
    assert!(!dsp.applied_word_timings);
}

#[test]
fn test_saved_warped_override_clears_dsp_session_time_map_and_candidate_flags() {
    let mut track = TrackSessionState::new(String::new());
    track.title = "Song".to_string();
    track.sig = "artist|song".to_string();
    track.has_online_lyrics = true;
    track.is_reference_fallback = true;
    track.user_picked_candidate = true;
    track.plain_upgraded_by_cc = true;
    track.active_candidate_idx = 2;
    track.sync_status_badge = "🎧 DSP: khóa -2.00s".to_string();
    track.last_auto_aligned_key = "k".to_string();
    track.current_offset_ms = -2000;
    track.current_time_map.set_offset_ms(-2000);
    track.ref_cc = Some(ReferenceCc {
        video_id: "vid1".to_string(),
        cues: Vec::new(),
        lang: Some("en".to_string()),
        is_asr: false,
    });

    let mut dsp = DspSessionState::new(Instant::now());
    dsp.track_gen = 7;
    dsp.active_session_key = "active-sess".to_string();
    dsp.visual_offset_bias_sec = 0.45;
    dsp.last_lock_kind = Some(DspLockKind::IntroLock);
    let mut sess_map = LyricTimeMap::default();
    sess_map.add_session_drop_anchor_pair(30.0, 42.0, 30.0);
    dsp.session_time_map = Some(sess_map);

    apply_saved_warped_override_reset(&mut track, &mut dsp);

    assert!(track.has_manual_override);
    assert!(!track.has_online_lyrics);
    assert!(!track.is_reference_fallback);
    assert!(!track.user_picked_candidate);
    assert!(!track.plain_upgraded_by_cc);
    assert_eq!(track.active_candidate_idx, 0);
    assert!(track.candidate_pool.is_empty());
    assert!(track.current_time_map.is_identity());
    assert_eq!(track.current_offset_ms, 0);
    assert!(track.sync_status_badge.is_empty());
    assert!(track.ref_cc.is_some());
    // Critical regression guard: stale DSP session_time_map MUST NOT double-warp saved .lrc!
    assert!(dsp.session_time_map.is_none());
    assert_eq!(dsp.visual_offset_bias_sec, 0.0);
    assert!(dsp.active_session_key.is_empty());
    assert!(dsp.last_lock_kind.is_none());
    assert_eq!(dsp.track_gen, 8);
}

#[test]
fn test_updater_state_clears_pending_release_on_up_to_date_and_hides_menu_on_error() {
    let mut up = UpdateCheckState::new(None);
    let rel = updater::ReleaseInfo {
        version: "0.6.0".to_string(),
        tag_name: "v0.6.0".to_string(),
        html_url: "https://github.com/AcAndie/Float_Lyric/releases/tag/v0.6.0".to_string(),
        notes: "Changelog".to_string(),
    };

    let toast = up.apply_check_done(Ok(Some(rel.clone())));
    assert!(toast.is_some());
    assert_eq!(up.status.stage, UpdateStage::Available);
    assert_eq!(up.menu_update_version().as_deref(), Some("0.6.0"));

    // A subsequent failed manual check MUST NOT leave Tray Menu claiming Available while Popup shows Error!
    up.user_initiated = true;
    let err_toast = up.apply_check_done(Err("Network down".to_string()));
    assert_eq!(err_toast.as_deref(), Some("Network down"));
    assert_eq!(up.status.stage, UpdateStage::Error);
    assert_eq!(up.menu_update_version(), None);

    // Re-seed Available then transition to UpToDate -> pending_release & release_url MUST clear!
    up.apply_check_done(Ok(Some(rel)));
    assert_eq!(up.menu_update_version().as_deref(), Some("0.6.0"));
    up.user_initiated = true;
    let ok_toast = up.apply_check_done(Ok(None));
    assert!(ok_toast.is_some());
    assert_eq!(up.status.stage, UpdateStage::UpToDate);
    assert!(up.pending_release.is_none());
    assert!(up.status.release_url.is_none());
    assert!(up.status.release_notes.is_empty());
    assert_eq!(up.menu_update_version(), None);
}
