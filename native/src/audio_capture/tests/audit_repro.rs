use super::super::*;

#[test]
fn repro_dsp1_pause_gate_hijacks_mv_intro_before_intro_lock_and_corrupts_offset() {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<DspSyncEvent>();
    let wake_tx = WakeSender::new(tx, windows::Win32::Foundation::HWND(std::ptr::null_mut()));

    // LRC starts at 2.0s with normal 3.6s lines; MV has +18s extra instrumental intro (true_offset = -18.0s)
    let lines: Vec<SyncedLine> = (0..12)
        .map(|i| SyncedLine {
            start_time: 2.0 + i as f64 * 5.0,
            end_time: 5.6 + i as f64 * 5.0,
            text: format!("line {i}"),
            secondary: None,
            word_start_idx: 0,
            word_end_idx: 0,
        })
        .collect();
    let session = DspTrackSession {
        track_gen: 91,
        smtc_app_id: "chrome.exe".to_string(),
        ext_driving: false,
        mode: DspSessionMode::LiveAlignOnly,
        duration_sec: 120.0,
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
    let mut saw_premature_drop = false;
    let mut locks = Vec::new();

    // Stream 40s of 50Hz frames: 0..20s instrumental intro, 20..40s singing shifted by -18.0s
    for i in 0..2000 {
        let t = i as f64 * 0.02;
        let singing = t >= 20.0
            && lines
                .iter()
                .any(|l| t - 18.0 >= l.start_time && t - 18.0 <= l.end_time);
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
                DspSyncEvent::PauseGate {
                    event: PauseGateEvent::Release { drop_anchor: Some(_) },
                    ..
                } => {
                    saw_premature_drop = true;
                }
                DspSyncEvent::LockUpdated { update, .. } => {
                    locks.push(update);
                }
                _ => {}
            }
        }
    }

    println!(
        "[REPRO DSP-1] premature_drop={saw_premature_drop} locks={locks:?} persisted_offset_ms={}",
        rt.session_time_map.offset_ms
    );
    // BUG: PauseGate fires during MV intro before IntroLock, kills +/-30s IntroLock,
    // and emits a corrupted base offset (~-2.8s instead of -18.0s)!
    assert!(saw_premature_drop);
    assert!(
        !locks.iter().any(|u| (u.offset_sec - (-18.0)).abs() < 1.0),
        "Expected IntroLock(-18.0) to be hijacked, got locks={locks:?}"
    );
}

#[test]
fn repro_dsp2_speedup_lyric_rate_corrupts_offset_via_compute_drop_shift() {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<DspSyncEvent>();
    let wake_tx = WakeSender::new(tx, windows::Win32::Foundation::HWND(std::ptr::null_mut()));
    let session = DspTrackSession {
        track_gen: 92,
        smtc_app_id: "chrome.exe".to_string(),
        ext_driving: false,
        mode: DspSessionMode::LiveAlignOnly,
        duration_sec: 180.0,
        initial_offset_sec: 0.0,
        lyric_rate: 1.25, // Speed Up 1.25x (allowed with AutoSyncSource::CrossProvider)
        anchors: Vec::new(),
        start_in_mid_mode: false,
        media_anchor_sec: 0.0,
        playback_rate: 1.0,
        lines: vec![SyncedLine {
            start_time: 10.0,
            end_time: 14.0,
            text: "test".to_string(),
            secondary: None,
            word_start_idx: 0,
            word_end_idx: 0,
        }],
        words_per_line: Vec::new(),
        monitor_spans: vec![],
        learned_confidences: HashMap::new(),
    };

    let mut rt = ActiveDspRuntime::new(session);
    // Even a 0.0s Verified lock at t=20s subtracts compute_drop_shift_at = (1.25-1.0)*20 = +5.0s!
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
    println!(
        "[REPRO DSP-2] 1.25x Verified(0.0s) at t=20s -> drop_shift={:.2}s session_offset_ms={} ev={ev:?}",
        rt.drop_shift_sec, rt.session_time_map.offset_ms
    );
    assert!((rt.drop_shift_sec - 5.0).abs() < 1e-6);
    assert_eq!(rt.session_time_map.offset_ms, -5000);
}

#[test]
fn repro_dsp5_sync_clock_permanently_latches_ahead_on_small_backward_seek() {
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel::<DspSyncEvent>();
    let wake_tx = WakeSender::new(tx, windows::Win32::Foundation::HWND(std::ptr::null_mut()));
    let session = DspTrackSession {
        track_gen: 93,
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
    // Rebuffer stall or 0.6s backward seek without is_seek=true (|delta| <= 0.75s)
    rt.sync_clock(19.4, 1.0, false, &wake_tx);
    let after = rt.current_media_t();
    println!("[REPRO DSP-5] synced to 19.40s -> worker current_media_t={after:.3}s (latched +0.60s ahead)");
    assert!(after >= 19.99);
}
