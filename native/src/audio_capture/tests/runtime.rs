use super::super::*;

#[test]
fn prosody_only_publishes_without_timing_events() {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<DspSyncEvent>();
    let wake = WakeSender::new(tx, windows::Win32::Foundation::HWND(std::ptr::null_mut()));
    let mut rt = ActiveDspRuntime::new(DspTrackSession {
        track_gen: 1,
        smtc_app_id: "chrome.exe".into(),
        ext_driving: true,
        mode: DspSessionMode::ProsodyOnly { is_speech: true },
        lyric_rate: 1.,
        anchors: vec![],
        words_per_line: vec![],
        monitor_spans: vec![],
        learned_confidences: HashMap::new(),
        duration_sec: 120.,
        initial_offset_sec: 0.,
        start_in_mid_mode: false,
        media_anchor_sec: 0.,
        playback_rate: 1.,
        lines: vec![],
    });
    assert!(rt.aligner.is_none() && rt.word_learner.is_none() && rt.plain_pacer.is_none());
    let slot = AtomicU64::new(0);
    let samples: Vec<_> = (0..9600)
        .flat_map(|i| {
            let x = 0.3
                * (i as f32 * std::f32::consts::TAU * 440. / CAPTURE_SAMPLE_RATE as f32).sin();
            [x, x]
        })
        .collect();
    rt.process_pcm_chunk(&samples, &slot, &wake);
    assert!(crate::prosody::load_prosody(&slot).speech_energy > 0.2);
    rt.sync_clock(40., 1., true, &wake);
    rt.process_pcm_chunk(&[0.; 4096], &slot, &wake);
    assert_eq!(crate::prosody::load_prosody(&slot), Default::default());
    assert!(rx.try_recv().is_err());
}
#[test]
fn test_word_learn_only_mode_never_emits_lock_updated_and_learns_lines() {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<DspSyncEvent>();
    let wake_tx = WakeSender::new(tx, windows::Win32::Foundation::HWND(std::ptr::null_mut()));

    let line = SyncedLine {
        start_time: 10.0,
        end_time: 12.4,
        text: "one two three four".to_string(),
        secondary: None,
        word_start_idx: 0,
        word_end_idx: 4,
    };
    let words_per_line = vec![vec![
        "one".to_string(),
        "two".to_string(),
        "three".to_string(),
        "four".to_string(),
    ]];
    let session = DspTrackSession {
        track_gen: 7,
        smtc_app_id: "chrome.exe".to_string(),
        ext_driving: true,
        mode: DspSessionMode::WordLearnOnly,
        lyric_rate: 1.0,
        anchors: Vec::new(),
        words_per_line,
        monitor_spans: vec![],
        learned_confidences: HashMap::new(),
        duration_sec: 120.0,
        initial_offset_sec: -3.0,
        start_in_mid_mode: false,
        media_anchor_sec: 0.0,
        playback_rate: 1.0,
        lines: vec![line],
    };

    let mut rt = ActiveDspRuntime::new(session);
    assert!(rt.aligner.is_none());
    assert!(rt.plain_pacer.is_none());
    assert!(rt.word_learner.is_some());

    // Stream 22.0s of 50 Hz frames (1100 hops). With offset = -3.0s, lyric [10.0, 12.4]
    // maps to media_t [13.0, 15.4], with four sharp onset peaks at 13.0, 13.6, 14.2, 14.8.
    let peak_times = [13.0f64, 13.6, 14.2, 14.8];
    for i in 0..1100 {
        let media_t = i as f64 * 0.02;
        let in_line = (12.8..=15.6).contains(&media_t);
        let is_peak = peak_times.iter().any(|&pt| (media_t - pt).abs() < 0.009);
        let frame = VocalFrame {
            raw_vocal_prob: 0.,
            vocal_rms: 0.,
            f0_hz: None,
            media_t,
            is_audible_audio: true,
            vocal_prob: if in_line { 0.88 } else { 0.65 },
            vocal_energy: if in_line { 0.7 } else { 0.3 },
            onset_flux: if is_peak { 0.8 } else { 0.02 },
        };
        rt.process_vocal_frame(frame, &wake_tx);
    }

    let mut learned = Vec::new();
    let mut audible_progress = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        match ev {
            DspSyncEvent::LockUpdated { .. } => {
                panic!("WordLearnOnly must never emit LockUpdated");
            }
            DspSyncEvent::PauseGate { .. } => {
                panic!("WordLearnOnly must never emit PauseGate");
            }
            DspSyncEvent::PlainPos { .. } => {
                panic!("WordLearnOnly must never emit PlainPos");
            }
            DspSyncEvent::LineWordsLearned {
                track_gen,
                seek_epoch: _,
                update,
                audible_sec,
            } => {
                learned.push((track_gen, update, audible_sec));
            }
            DspSyncEvent::AudibleProgress {
                track_gen,
                audible_sec,
            } => {
                audible_progress.push((track_gen, audible_sec));
            }
            DspSyncEvent::StateChanged { .. } | DspSyncEvent::DriftWarning { .. } => {}
        }
    }

    assert_eq!(learned.len(), 1, "expected 1 LineWordsLearned event");
    assert_eq!(learned[0].0, 7);
    assert_eq!(learned[0].1.line_idx, 0);
    assert_eq!(learned[0].1.timing.words.len(), 4);
    assert!(learned[0].1.timing.confidence >= 0.62);
    assert!(learned[0].2 >= 15.0);

    assert!(
        audible_progress.len() >= 10,
        "AudibleProgress must emit periodically (~2s) during 22s playback, got {}",
        audible_progress.len()
    );
    for pair in audible_progress.windows(2) {
        assert_eq!(pair[0].0, 7);
        assert!(pair[1].1 > pair[0].1, "AudibleProgress must be strictly increasing");
    }
    assert_eq!(audible_progress.last().unwrap().0, 7);
    assert!(audible_progress.last().unwrap().1 >= 20.0);
}

#[test]
fn test_post_drop_lock_update_does_not_double_apply_drop_offset() {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<DspSyncEvent>();
    let wake_tx = WakeSender::new(tx, windows::Win32::Foundation::HWND(std::ptr::null_mut()));
    let session = DspTrackSession {
        track_gen: 11,
        smtc_app_id: "chrome.exe".to_string(),
        ext_driving: true,
        mode: DspSessionMode::LiveAlignOnly,
        duration_sec: 180.0,
        initial_offset_sec: 0.0,
        lyric_rate: 1.0,
        anchors: Vec::new(),
        start_in_mid_mode: false,
        media_anchor_sec: 50.0,
        playback_rate: 1.0,
        lines: vec![SyncedLine {
            start_time: 10.0,
            end_time: 14.0,
            text: "test line".to_string(),
            secondary: None,
            word_start_idx: 0,
            word_end_idx: 0,
        }],
        words_per_line: Vec::new(),
        monitor_spans: vec![],
        learned_confidences: HashMap::new(),
    };

    let mut rt = ActiveDspRuntime::new(session);
    // 12s DJ drop: media [50.0, 62.0] holds lyric at 50.0 (post-drop effective offset = -12.0s)
    rt.apply_drop_anchor_release(50.0, 62.0, 50.0);
    // Aligner emits +0.25s micro-refinement relative to -12.0s => -11.75s
    rt.apply_aligner_lock_update(
        DspLockUpdate {
            offset_sec: -11.75,
            confidence: 0.85,
            kind: crate::dsp_sync::DspLockKind::MidRefinement,
        },
        80.0,
        &wake_tx,
    );

    assert_eq!(rt.session_time_map.offset_ms, 250);
    assert!(
        (rt.session_time_map.media_to_lyric(80.0) - 68.25).abs() < 1e-6,
        "expected media_to_lyric(80.0) == 68.25, got {}",
        rt.session_time_map.media_to_lyric(80.0)
    );
    match rx.try_recv().expect("expected LockUpdated event") {
        DspSyncEvent::LockUpdated { track_gen, update } => {
            assert_eq!(track_gen, 11);
            assert!(
                (update.offset_sec - 0.25).abs() < 1e-6,
                "expected LockUpdated.offset_sec == 0.25, got {}",
                update.offset_sec
            );
        }
        other => panic!("unexpected event: {other:?}"),
    }
}

#[test]
fn test_post_drop_seek_near_zero_and_mid_drop_does_not_corrupt_offset() {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<DspSyncEvent>();
    let wake_tx = WakeSender::new(tx, windows::Win32::Foundation::HWND(std::ptr::null_mut()));
    let make_session = |initial_offset_sec: f64| DspTrackSession {
        track_gen: 12,
        smtc_app_id: "chrome.exe".to_string(),
        ext_driving: true,
        mode: DspSessionMode::LiveAlignOnly,
        duration_sec: 180.0,
        initial_offset_sec,
        lyric_rate: 1.0,
        anchors: Vec::new(),
        start_in_mid_mode: true,
        media_anchor_sec: 50.0,
        playback_rate: 1.0,
        lines: vec![SyncedLine {
            start_time: 10.0,
            end_time: 14.0,
            text: "test line".to_string(),
            secondary: None,
            word_start_idx: 0,
            word_end_idx: 0,
        }],
        words_per_line: Vec::new(),
        monitor_spans: vec![],
        learned_confidences: HashMap::new(),
    };

    // Case 1: negative offset (-5.0s) + session drop [50..62] holding 45.0, then seek back to t=0.0.
    // media_to_lyric(0.0) clamps -5.0 to 0.0, which MUST NOT corrupt drop_shift_sec to +5.0!
    let mut rt = ActiveDspRuntime::new(make_session(-5.0));
    rt.apply_drop_anchor_release(50.0, 62.0, 45.0);
    rt.sync_clock(0.0, 1.0, true, &wake_tx);
    assert!(
        rt.drop_shift_sec.abs() < 1e-6,
        "seek near t=0 with negative offset must have 0.0 drop_shift_sec, got {}",
        rt.drop_shift_sec
    );
    assert!(
        (rt.active_offset_sec - (-5.0)).abs() < 1e-6,
        "seek near t=0 must keep active_offset_sec == -5.0, got {}",
        rt.active_offset_sec
    );
    rt.apply_aligner_lock_update(
        DspLockUpdate {
            offset_sec: -5.0,
            confidence: 0.85,
            kind: crate::dsp_sync::DspLockKind::MidRefinement,
        },
        15.0,
        &wake_tx,
    );
    assert_eq!(rt.session_time_map.offset_ms, -5000);

    // Case 2: seek into the interior of a session drop [50..62] at t=55.0, then lock post-drop at t=80.0.
    let mut rt2 = ActiveDspRuntime::new(make_session(0.0));
    rt2.apply_drop_anchor_release(50.0, 62.0, 50.0);
    rt2.sync_clock(55.0, 1.0, true, &wake_tx);
    rt2.apply_aligner_lock_update(
        DspLockUpdate {
            offset_sec: -12.0,
            confidence: 0.85,
            kind: crate::dsp_sync::DspLockKind::MidRefinement,
        },
        80.0,
        &wake_tx,
    );
    assert_eq!(
        rt2.session_time_map.offset_ms, 0,
        "post-drop lock after mid-drop seek must NOT bake partial drop shift into offset_ms"
    );
    assert!((rt2.session_time_map.media_to_lyric(80.0) - 68.0).abs() < 1e-6);
    let _ = rx.try_recv();
}

#[test]
fn test_audible_progress_emits_periodically_for_fragmented_12s_segment() {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<DspSyncEvent>();
    let wake_tx = WakeSender::new(tx, windows::Win32::Foundation::HWND(std::ptr::null_mut()));
    let session = DspTrackSession {
        track_gen: 12,
        smtc_app_id: "chrome.exe".to_string(),
        ext_driving: true,
        mode: DspSessionMode::WordLearnOnly,
        duration_sec: 120.0,
        initial_offset_sec: 0.0,
        lyric_rate: 1.0,
        anchors: Vec::new(),
        start_in_mid_mode: false,
        media_anchor_sec: 0.0,
        playback_rate: 1.0,
        lines: Vec::new(),
        words_per_line: Vec::new(),
        monitor_spans: vec![],
        learned_confidences: HashMap::new(),
    };

    let mut rt = ActiveDspRuntime::new(session);
    // 12.2s of 50Hz audible frames (610 hops)
    for i in 0..610 {
        let frame = VocalFrame {
            raw_vocal_prob: 0.,
            vocal_rms: 0.,
            f0_hz: None,
            media_t: i as f64 * 0.02,
            is_audible_audio: true,
            vocal_prob: 0.65,
            vocal_energy: 0.4,
            onset_flux: 0.02,
        };
        rt.process_vocal_frame(frame, &wake_tx);
    }

    let mut progress = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        if let DspSyncEvent::AudibleProgress {
            track_gen,
            audible_sec,
        } = ev
        {
            assert_eq!(track_gen, 12);
            progress.push(audible_sec);
        }
    }
    assert!(
        !progress.is_empty(),
        "expected periodic AudibleProgress events during 12s segment"
    );
    let max_reported = progress.iter().copied().fold(0.0f64, f64::max);
    assert!(
        max_reported >= 12.0,
        "expected max reported audible_sec >= 12.0, got {max_reported}"
    );
}

#[test]
fn monitor_waits_for_aligner_lock_and_resets_on_lock_update() {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<DspSyncEvent>();
    let wake_tx = WakeSender::new(tx, windows::Win32::Foundation::HWND(std::ptr::null_mut()));
    let spans = vec![
        (1., 2.1),
        (3., 4.7),
        (6., 7.2),
        (8., 9.4),
        (11., 11.9),
        (13., 15.),
        (16., 16.6),
    ];
    let lines = spans
        .iter()
        .enumerate()
        .map(|(i, &(s, e))| SyncedLine {
            start_time: s,
            end_time: e,
            text: format!("line {i}"),
            secondary: None,
            word_start_idx: 0,
            word_end_idx: 0,
        })
        .collect();
    let session = DspTrackSession {
        track_gen: 21,
        smtc_app_id: "Spotify.exe".into(),
        ext_driving: false,
        mode: DspSessionMode::LiveAlignAndLearn,
        duration_sec: 120.0,
        initial_offset_sec: 0.0,
        lyric_rate: 1.0,
        anchors: Vec::new(),
        start_in_mid_mode: false,
        media_anchor_sec: 0.0,
        playback_rate: 1.0,
        lines,
        words_per_line: Vec::new(),
        monitor_spans: spans.clone(),
        learned_confidences: HashMap::new(),
    };
    let mut rt = ActiveDspRuntime::new(session);
    // Feed 17s of shifted vocal frames BEFORE the aligner has locked
    for i in 0..850 {
        let t = i as f64 / 50.0;
        let on = spans.iter().any(|(a, b)| *a <= t - 1.6 && t - 1.6 < *b);
        let frame = VocalFrame {
            media_t: t,
            vocal_prob: if on { 0.95 } else { 0.05 },
            is_audible_audio: true,
            ..Default::default()
        };
        if rt.aligner.as_ref().is_some_and(LiveDspAligner::is_aligned) {
            break;
        }
        rt.step_frame(frame, &wake_tx);
    }
    let mut saw_premature_drift = false;
    while let Ok(ev) = rx.try_recv() {
        if matches!(ev, DspSyncEvent::DriftWarning { .. }) {
            saw_premature_drift = true;
        }
    }
    assert!(
        !saw_premature_drift && !rt.monitor.blocked,
        "monitor must not emit DriftWarning or block word learning before LiveDspAligner locks"
    );

    // Even if monitor had previously tripped, applying a fresh lock update must reset it
    rt.monitor.blocked = true;
    rt.apply_aligner_lock_update(
        DspLockUpdate {
            offset_sec: -1.6,
            confidence: 0.9,
            kind: crate::dsp_sync::DspLockKind::IntroLock,
        },
        18.0,
        &wake_tx,
    );
    assert!(
        !rt.monitor.blocked,
        "apply_aligner_lock_update must reset AlignmentMonitor"
    );
}
