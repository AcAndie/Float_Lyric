use super::*;

#[test]
fn test_pause_gate_holds_audible_dj_drop_and_emits_paired_anchor() {
    let mut gate = VocalPauseGate::new();
    let mut held_events = 0usize;
    let mut drop_anchor: Option<(f64, f64, f64)> = None;

    // 0..10s singing
    for s in 0..500 {
        let t = s as f64 * 0.02;
        let f = VocalFrame {
            raw_vocal_prob: 0.,
            vocal_rms: 0.,
            f0_hz: None,
            media_t: t,
            is_audible_audio: true,
            vocal_prob: 0.80,
            vocal_energy: 0.6,
            onset_flux: 0.0,
        };
        assert!(gate.update(f, t, true, Some(t + 1.0)).is_none());
    }

    // 10..22s audible non-vocal DJ drop while lyrics expect singing (next line at 13.0)
    for s in 500..1100 {
        let t = s as f64 * 0.02;
        let f = VocalFrame {
            raw_vocal_prob: 0.,
            vocal_rms: 0.,
            f0_hz: None,
            media_t: t,
            is_audible_audio: true,
            vocal_prob: 0.10,
            vocal_energy: 0.0,
            onset_flux: 0.0,
        };
        if let Some(PauseGateEvent::HoldAt { .. }) = gate.update(f, t, true, Some(13.0)) {
            held_events += 1;
        }
    }
    assert!(held_events >= 1, "Expected PauseGate HoldAt after ~2.8s audible non-vocal drop");
    assert!(gate.active_hold_lyric_sec().is_some());

    // 22..24s vocals return
    for s in 1100..1200 {
        let t = s as f64 * 0.02;
        let f = VocalFrame {
            raw_vocal_prob: 0.,
            vocal_rms: 0.,
            f0_hz: None,
            media_t: t,
            is_audible_audio: true,
            vocal_prob: 0.78,
            vocal_energy: 0.6,
            onset_flux: 0.0,
        };
        if let Some(PauseGateEvent::Release { drop_anchor: da }) =
            gate.update(f, t, true, Some(13.0))
        {
            drop_anchor = da;
        }
    }
    let (ds, de, hl) = drop_anchor.expect("Expected paired drop anchor for >=4s audible break");
    assert!((de - ds) >= 4.0, "Drop span should be >= 4.0s, got {:.2}s", de - ds);
    assert!((12.5..=13.0).contains(&hl), "Hold lyric sec should be just before 13.0, got {hl:.2}");
    assert!(gate.active_hold_lyric_sec().is_none());
}

#[test]
fn test_pause_gate_bypasses_and_releases_on_digital_silence_mute() {
    let mut gate = VocalPauseGate::new();

    // 10s of digital silence (muted player) -> NEVER holds!
    for s in 0..500 {
        let t = s as f64 * 0.02;
        let f = VocalFrame {
            raw_vocal_prob: 0.,
            vocal_rms: 0.,
            f0_hz: None,
            media_t: t,
            is_audible_audio: false,
            vocal_prob: 0.0,
            vocal_energy: 0.0,
            onset_flux: 0.0,
        };
        assert!(gate.update(f, t, true, Some(t + 1.0)).is_none());
    }
    assert!(gate.active_hold_lyric_sec().is_none());

    // Enter audible hold for 5s, then user mutes -> must immediately release WITHOUT anchor!
    let mut got_hold = false;
    for s in 500..750 {
        let t = s as f64 * 0.02;
        let f = VocalFrame {
            raw_vocal_prob: 0.,
            vocal_rms: 0.,
            f0_hz: None,
            media_t: t,
            is_audible_audio: true,
            vocal_prob: 0.05,
            vocal_energy: 0.0,
            onset_flux: 0.0,
        };
        if matches!(gate.update(f, t, true, Some(14.0)), Some(PauseGateEvent::HoldAt { .. })) {
            got_hold = true;
        }
    }
    assert!(got_hold);

    let mute_ev = gate.update(
        VocalFrame {
            raw_vocal_prob: 0.,
            vocal_rms: 0.,
            f0_hz: None,
            media_t: 15.02,
            is_audible_audio: false,
            vocal_prob: 0.0,
            vocal_energy: 0.0,
            onset_flux: 0.0,
        },
        15.02,
        true,
        Some(14.0),
    );
    assert_eq!(mute_ev, Some(PauseGateEvent::Release { drop_anchor: None }));
    assert!(gate.active_hold_lyric_sec().is_none());
}

#[test]
fn test_pause_gate_caps_hold_at_45s() {
    let mut gate = VocalPauseGate::new();
    let mut released_no_anchor = false;
    for s in 0..2600 {
        let t = s as f64 * 0.02; // 0..52s continuous audible instrumental
        let f = VocalFrame {
            raw_vocal_prob: 0.,
            vocal_rms: 0.,
            f0_hz: None,
            media_t: t,
            is_audible_audio: true,
            vocal_prob: 0.05,
            vocal_energy: 0.0,
            onset_flux: 0.0,
        };
        if let Some(PauseGateEvent::Release { drop_anchor: None }) =
            gate.update(f, t, true, Some(5.0))
        {
            released_no_anchor = true;
            break;
        }
    }
    assert!(released_no_anchor, "PauseGate must release with no anchor at 45s cap");
    assert!(gate.active_hold_lyric_sec().is_none());
}

#[test]
fn test_plain_vocal_pacer_waits_for_intro_freezes_on_audible_break_and_ignores_mute() {
    let mut pacer = PlainVocalPacer::new(150.0, 180.0);

    // 1. 8s audible non-vocal intro -> stays at 0.0
    for s in 0..400 {
        let t = s as f64 * 0.02;
        pacer.update(
            VocalFrame {
                raw_vocal_prob: 0.,
                vocal_rms: 0.,
                f0_hz: None,
                media_t: t,
                is_audible_audio: true,
                vocal_prob: 0.08,
                vocal_energy: 0.0,
                onset_flux: 0.0,
            },
            0.02,
        );
    }
    assert_eq!(pacer.current_pos(), 0.0);

    // 2. 5s singing -> advances cleanly (> 3.0s)
    for s in 400..650 {
        let t = s as f64 * 0.02;
        pacer.update(
            VocalFrame {
                raw_vocal_prob: 0.,
                vocal_rms: 0.,
                f0_hz: None,
                media_t: t,
                is_audible_audio: true,
                vocal_prob: 0.78,
                vocal_energy: 0.5,
                onset_flux: 0.0,
            },
            0.02,
        );
    }
    let after_sing = pacer.current_pos();
    assert!(after_sing > 3.0, "Expected plain pacer to advance >3s while singing, got {after_sing:.2}");

    // 3. 6s audible instrumental break -> freezes after 2.5s
    let mut pos_at_3s = 0.0;
    for s in 650..950 {
        let t = s as f64 * 0.02;
        let p = pacer.update(
            VocalFrame {
                raw_vocal_prob: 0.,
                vocal_rms: 0.,
                f0_hz: None,
                media_t: t,
                is_audible_audio: true,
                vocal_prob: 0.10,
                vocal_energy: 0.0,
                onset_flux: 0.0,
            },
            0.02,
        );
        if s == 800 {
            pos_at_3s = p;
        }
    }
    let after_break = pacer.current_pos();
    assert!(
        (after_break - pos_at_3s).abs() < 0.05,
        "Plain pacer must freeze after 2.5s audible break: at_3s={pos_at_3s:.2}, end={after_break:.2}"
    );

    // 4. 6s muted digital silence -> advances normally (mute bypass!)
    for s in 950..1250 {
        let t = s as f64 * 0.02;
        pacer.update(
            VocalFrame {
                raw_vocal_prob: 0.,
                vocal_rms: 0.,
                f0_hz: None,
                media_t: t,
                is_audible_audio: false,
                vocal_prob: 0.0,
                vocal_energy: 0.0,
                onset_flux: 0.0,
            },
            0.02,
        );
    }
    assert!(
        pacer.current_pos() > after_break + 3.5,
        "Plain pacer must bypass freezing when muted: before={after_break:.2}, after={:.2}",
        pacer.current_pos()
    );

    // 5. Seek to 90s / 180s re-anchors proportionally near 50% of 150s span (= 75s)
    pacer.reset_for_seek(90.0);
    assert!((pacer.current_pos() - 75.0).abs() < 1.0);
}

#[test]
fn test_pause_gate_tolerates_minor_jitter_and_emits_release_on_seek() {
    let mut gate = VocalPauseGate::new();
    // Engage audible hold at t = 12.8s
    let mut engaged = false;
    for s in 500..660 {
        let t = s as f64 * 0.02;
        let f = VocalFrame {
            raw_vocal_prob: 0.,
            vocal_rms: 0.,
            f0_hz: None,
            media_t: t,
            is_audible_audio: true,
            vocal_prob: 0.08,
            vocal_energy: 0.0,
            onset_flux: 0.0,
        };
        if matches!(gate.update(f, t, true, Some(13.0)), Some(PauseGateEvent::HoldAt { .. })) {
            engaged = true;
        }
    }
    assert!(engaged);
    assert!(gate.active_hold_lyric_sec().is_some());

    // Minor -40ms backward clock jitter from periodic sync_clock MUST NOT silently drop active_hold!
    let jitter_ev = gate.update(
        VocalFrame {
            raw_vocal_prob: 0.,
            vocal_rms: 0.,
            f0_hz: None,
            media_t: 13.14,
            is_audible_audio: true,
            vocal_prob: 0.08,
            vocal_energy: 0.0,
            onset_flux: 0.0,
        },
        13.14,
        true,
        Some(13.0),
    );
    assert!(jitter_ev.is_none());
    assert!(
        gate.active_hold_lyric_sec().is_some(),
        "Small clock jitter must NOT drop active_hold"
    );

    // Genuine +5.0s seek discontinuity MUST emit explicit Release { drop_anchor: None }!
    let seek_ev = gate.update(
        VocalFrame {
            raw_vocal_prob: 0.,
            vocal_rms: 0.,
            f0_hz: None,
            media_t: 18.50,
            is_audible_audio: true,
            vocal_prob: 0.08,
            vocal_energy: 0.0,
            onset_flux: 0.0,
        },
        18.50,
        true,
        Some(20.0),
    );
    assert_eq!(
        seek_ev,
        Some(PauseGateEvent::Release { drop_anchor: None }),
        "Discontinuity reset while holding must emit explicit Release"
    );
    assert!(gate.active_hold_lyric_sec().is_none());
}
