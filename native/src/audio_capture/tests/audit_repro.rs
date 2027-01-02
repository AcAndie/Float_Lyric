use super::super::*;

fn make_lines(start: f64, count: usize, step: f64, dur: f64) -> Vec<SyncedLine> {
    (0..count)
        .map(|i| SyncedLine {
            start_time: start + i as f64 * step,
            end_time: start + i as f64 * step + dur,
            text: format!("line {i}"),
            secondary: None,
            word_start_idx: 0,
            word_end_idx: 0,
        })
        .collect()
}

#[test]
fn test_c2_intro_0_18_30s_no_false_drop_real_drop_after_lock_and_replay_persistence() {
    // 1. Test MV intros of 0s, 18s, and 26s (within +-30s IntroLock window) — PauseGate must NOT fire
    //    before IntroLock, and persisted config in isolated temp AppData must replay accurately!
    for intro_shift in [0.0f64, 18.0, 30.0] {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<DspSyncEvent>();
        let wake_tx = WakeSender::new(tx, windows::Win32::Foundation::HWND(std::ptr::null_mut()));
        let lines = make_lines(2.0, 14, 5.0, 3.6);
        let session = DspTrackSession {
            track_gen: 91,
            smtc_app_id: "chrome.exe".to_string(),
            ext_driving: false,
            mode: DspSessionMode::LiveAlignOnly,
            duration_sec: 160.0,
            initial_offset_sec: 0.0,
            lyric_rate: 1.0,
            anchors: Vec::new(),
            start_in_mid_mode: false,
            media_anchor_sec: 0.0,
            playback_rate: 1.0,
            lines: lines.clone(),
            words_per_line: Vec::new(),
            monitor_spans: vec![],
            learned_confidences: HashMap::new(),
        };

        let mut rt = ActiveDspRuntime::new(session);
        let mut premature_drop = false;
        let mut locked_offset = None;

        // Stream 0..(intro_shift + 24s) of 50Hz frames
        let total_steps = ((intro_shift + 26.0) * 50.0) as usize;
        for i in 0..total_steps {
            let t = i as f64 * 0.02;
            let singing = t >= intro_shift + 2.0
                && lines
                    .iter()
                    .any(|l| t - intro_shift >= l.start_time && t - intro_shift <= l.end_time);
            let frame = VocalFrame {
                media_t: t,
                is_audible_audio: true,
                vocal_prob: if singing { 0.92 } else { 0.08 },
                vocal_energy: if singing { 0.8 } else { 0.1 },
                ..Default::default()
            };
            rt.process_vocal_frame(frame, &wake_tx);
            while let Ok(ev) = rx.try_recv() {
                match ev {
                    DspSyncEvent::PauseGate { .. } if locked_offset.is_none() => {
                        premature_drop = true;
                    }
                    DspSyncEvent::LockUpdated { update, .. } => {
                        locked_offset = Some(update.offset_sec);
                    }
                    _ => {}
                }
            }
        }

        assert!(
            !premature_drop,
            "PauseGate must NOT engage before IntroLock for intro_shift={intro_shift}s"
        );
        let got = locked_offset.expect("IntroLock must succeed");
        assert!(
            (got - (-intro_shift)).abs() <= 0.35,
            "Expected lock ~-{intro_shift:.1}s, got {got:.2}s"
        );
        assert!(
            (rt.session_time_map.offset_ms as f64 / 1000.0 - (-intro_shift)).abs() <= 0.35,
            "session_time_map.offset_ms must match locked intro offset"
        );

        // Verify persistence through isolated temp config.json + Play #2 warm-start in mid mode
        if intro_shift == 18.0 {
            crate::config::with_temp_app_data_dir("dsp_c2_replay", |_| {
                let mut cfg = crate::config::AppConfig::default();
                let mut tm = crate::clock::LyricTimeMap {
                    offset_ms: (got * 1000.0).round() as i32,
                    ..Default::default()
                };
                tm.set_auto_synced(crate::clock::AutoSyncSource::AudioDsp);
                cfg.set_track_time_map("artist|mv", 160.0, &tm);
                crate::config::save_config(&cfg);

                let reloaded = crate::config::load_config();
                let loaded_tm = reloaded.get_track_time_map("artist|mv", 160.0);
                assert!(
                    (loaded_tm.offset_ms as f64 / 1000.0 - (-18.0)).abs() <= 0.35,
                    "Reloaded config lost intro offset: {}ms",
                    loaded_tm.offset_ms
                );

                // Play #2 starts in mid mode with loaded_tm -> must NOT drift or lose lock!
                let (tx2, mut rx2) = tokio::sync::mpsc::unbounded_channel::<DspSyncEvent>();
                let wake2 = WakeSender::new(tx2, windows::Win32::Foundation::HWND(std::ptr::null_mut()));
                let mut rt2 = ActiveDspRuntime::new(DspTrackSession {
                    track_gen: 92,
                    smtc_app_id: "chrome.exe".to_string(),
                    ext_driving: false,
                    mode: DspSessionMode::LiveAlignOnly,
                    duration_sec: 160.0,
                    initial_offset_sec: loaded_tm.offset_ms as f64 / 1000.0,
                    lyric_rate: 1.0,
                    anchors: Vec::new(),
                    start_in_mid_mode: true,
                    media_anchor_sec: 0.0,
                    playback_rate: 1.0,
                    lines: lines.clone(),
                    words_per_line: Vec::new(),
                    monitor_spans: vec![],
                    learned_confidences: HashMap::new(),
                });
                let mut saw_real_drop = false;
                // Stream 0..55s: 0..20s intro (mapped_lyric <= 2.0 -> no vocal expected -> no false drop),
                // 20..35s normal singing, then a REAL 8s DJ drop at 35..43s during expected vocals,
                // then singing resumes shifted by -26s at 43..55s!
                for i in 0..2750 {
                    let t = i as f64 * 0.02;
                    let singing = if t < 35.0 {
                        t >= 20.0
                            && lines
                                .iter()
                                .any(|l| t - 18.0 >= l.start_time && t - 18.0 <= l.end_time)
                    } else if t < 43.0 {
                        false // real 8s DJ drop after lock
                    } else {
                        lines
                            .iter()
                            .any(|l| t - 26.0 >= l.start_time && t - 26.0 <= l.end_time)
                    };
                    rt2.process_vocal_frame(
                        VocalFrame {
                            media_t: t,
                            is_audible_audio: true,
                            vocal_prob: if singing { 0.92 } else { 0.08 },
                            vocal_energy: if singing { 0.8 } else { 0.1 },
                            ..Default::default()
                        },
                        &wake2,
                    );
                    while let Ok(ev) = rx2.try_recv() {
                        if let DspSyncEvent::PauseGate {
                            event: PauseGateEvent::Release { drop_anchor: Some((ds, de, _)) },
                            ..
                        } = ev
                        {
                            assert!(ds >= 34.0 && de >= 42.0, "Unexpected drop range ({ds}..{de})");
                            saw_real_drop = true;
                        }
                    }
                }
                assert!(saw_real_drop, "Real DJ drop after lock must still be detected and anchored");
                // Base offset_ms must remain ~-18000 (not corrupted by the session drop!)
                assert!(
                    (rt2.session_time_map.offset_ms as f64 / 1000.0 - (-18.0)).abs() <= 0.50,
                    "Replay base offset drifted to {}ms",
                    rt2.session_time_map.offset_ms
                );
            });
        }
    }
}

#[test]
fn test_h3_lyric_rates_08_10_125_do_not_corrupt_offset_and_handle_drops() {
    for rate in [0.80f64, 1.00, 1.25] {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<DspSyncEvent>();
        let wake_tx = WakeSender::new(tx, windows::Win32::Foundation::HWND(std::ptr::null_mut()));
        let lines = make_lines(10.0, 16, 4.5, 2.8);
        let session = DspTrackSession {
            track_gen: 93,
            smtc_app_id: "chrome.exe".to_string(),
            ext_driving: false,
            mode: DspSessionMode::LiveAlignOnly,
            duration_sec: 180.0,
            initial_offset_sec: 0.0,
            lyric_rate: rate,
            anchors: Vec::new(),
            start_in_mid_mode: false,
            media_anchor_sec: 0.0,
            playback_rate: 1.0,
            lines: lines.clone(),
            words_per_line: Vec::new(),
            monitor_spans: vec![],
            learned_confidences: HashMap::new(),
        };

        let mut rt = ActiveDspRuntime::new(session);
        // Verified 0.0s lock at t=20s must NOT subtract (rate - 1.0) * 20s!
        rt.apply_aligner_lock_update(
            DspLockUpdate {
                offset_sec: 0.0,
                confidence: 0.90,
                kind: crate::dsp_sync::DspLockKind::Verified,
            },
            20.0,
            &wake_tx,
        );
        let ev = rx.try_recv().expect("expected LockUpdated");
        assert!(
            rt.drop_shift_sec.abs() < 1e-6,
            "rate={rate}: compute_drop_shift_at must be 0 without drops, got {}",
            rt.drop_shift_sec
        );
        assert_eq!(
            rt.session_time_map.offset_ms, 0,
            "rate={rate}: Verified 0.0s lock corrupted offset_ms to {}",
            rt.session_time_map.offset_ms
        );
        match ev {
            DspSyncEvent::LockUpdated { update, .. } => {
                assert!(update.offset_sec.abs() < 1e-6);
            }
            other => panic!("unexpected event: {other:?}"),
        }

        // Now test a real post-lock drop [40..50] holding lyric = 40*rate on this lyric_rate:
        // Post-drop lyric at t=60s should be 40*rate + 10*rate = 50*rate; a +0.20s micro-refinement
        // on post-drop eff_off should update base offset_ms to +200ms (NOT corrupt by rate)!
        let hl = 40.0 * rate;
        rt.apply_drop_anchor_release(40.0, 50.0, hl);
        let expected_post_eff = hl - 50.0 * rate;
        assert!(
            (rt.active_offset_sec - expected_post_eff).abs() < 1e-6,
            "rate={rate}: expected post-drop eff {expected_post_eff}, got {}",
            rt.active_offset_sec
        );
        rt.apply_aligner_lock_update(
            DspLockUpdate {
                offset_sec: expected_post_eff + 0.20,
                confidence: 0.88,
                kind: crate::dsp_sync::DspLockKind::MidRefinement,
            },
            60.0,
            &wake_tx,
        );
        assert_eq!(
            rt.session_time_map.offset_ms, 200,
            "rate={rate}: post-drop +0.20s refinement must produce offset_ms=200, got {}",
            rt.session_time_map.offset_ms
        );

        // Also test actual LiveDspAligner correlation on shifted Speed Up / Slowed frames (-3.0s lyric shift)
        let mut rt_align = ActiveDspRuntime::new(DspTrackSession {
            track_gen: 94,
            smtc_app_id: "chrome.exe".to_string(),
            ext_driving: false,
            mode: DspSessionMode::LiveAlignOnly,
            duration_sec: 180.0,
            initial_offset_sec: 0.0,
            lyric_rate: rate,
            anchors: Vec::new(),
            start_in_mid_mode: false,
            media_anchor_sec: 0.0,
            playback_rate: 1.0,
            lines: lines.clone(),
            words_per_line: Vec::new(),
            monitor_spans: vec![],
            learned_confidences: HashMap::new(),
        });
        let (tx_a, mut rx_a) = tokio::sync::mpsc::unbounded_channel::<DspSyncEvent>();
        let wake_a = WakeSender::new(tx_a, windows::Win32::Foundation::HWND(std::ptr::null_mut()));
        let true_lyric_off = -3.0;
        let mut got_off = None;
        for i in 0..1600 {
            let t = i as f64 * 0.02;
            let lyric_t = t * rate + true_lyric_off;
            let singing = lines.iter().any(|l| lyric_t >= l.start_time && lyric_t <= l.end_time);
            rt_align.process_vocal_frame(
                VocalFrame {
                    media_t: t,
                    is_audible_audio: true,
                    vocal_prob: if singing { 0.92 } else { 0.08 },
                    vocal_energy: if singing { 0.8 } else { 0.1 },
                    ..Default::default()
                },
                &wake_a,
            );
            while let Ok(ev) = rx_a.try_recv() {
                if let DspSyncEvent::LockUpdated { update, .. } = ev {
                    got_off = Some(update.offset_sec);
                }
            }
        }
        let locked = got_off.unwrap_or_else(|| panic!("rate={rate}: aligner failed to lock"));
        assert!(
            (locked - true_lyric_off).abs() <= 0.35,
            "rate={rate}: expected offset ~{true_lyric_off}, got {locked:.2}"
        );
    }
}

#[test]
fn test_h8_sync_clock_corrects_small_backward_seek_without_latching() {
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel::<DspSyncEvent>();
    let wake_tx = WakeSender::new(tx, windows::Win32::Foundation::HWND(std::ptr::null_mut()));
    let session = DspTrackSession {
        track_gen: 95,
        smtc_app_id: "Spotify.exe".to_string(),
        ext_driving: false,
        mode: DspSessionMode::LiveAlignOnly,
        duration_sec: 180.0,
        initial_offset_sec: 0.0,
        lyric_rate: 1.0,
        anchors: Vec::new(),
        start_in_mid_mode: true,
        media_anchor_sec: 20.0,
        playback_rate: 1.0,
        lines: Vec::new(),
        words_per_line: Vec::new(),
        monitor_spans: vec![],
        learned_confidences: HashMap::new(),
    };

    let mut rt = ActiveDspRuntime::new(session);
    // Tiny < 100ms jitter stays monotonic (no jittery rewind)
    rt.sync_clock(19.95, 1.0, false, &wake_tx);
    assert!(rt.current_media_t() >= 19.99, "tiny 50ms jitter should remain monotonic");

    // Real 0.6s stall / small backward seek MUST correct back to ~19.4s (never latch +0.6s ahead!)
    rt.sync_clock(19.4, 1.0, false, &wake_tx);
    let after = rt.current_media_t();
    assert!(
        (after - 19.4).abs() < 0.08,
        "0.6s backward sync must correct clock to ~19.4s, got {after:.3}s"
    );
}
