use super::*;

#[test]
fn test_vocal_frontend_separates_centered_singing_from_stereo_drums_and_silence() {
    let sr = 48_000;
    let mut fe = VocalFrontEnd::new(sr);
    let mut frames = Vec::new();

    // 1. Stereo drums & sub-bass -> audible, low vocal_prob
    let drums = gen_stereo_drums_and_subbass(sr, 2.5);
    fe.push_stereo_interleaved(&drums, 2.5, &mut frames);
    assert!(
        frames.len() >= 100,
        "Expected ~125 20ms frames, got {}",
        frames.len()
    );
    let tail_drums = &frames[frames.len() / 2..];
    let mut tracker = crate::prosody::ProsodyTracker::new(false);
    let peak = tail_drums
        .iter()
        .map(|&f| tracker.update(f).stress)
        .fold(0f32, f32::max);
    assert!(peak < 0.25, "unexpected drum stress {peak}");
    let mean_drum_vp: f32 =
        tail_drums.iter().map(|f| f.vocal_prob).sum::<f32>() / tail_drums.len() as f32;
    assert!(
        tail_drums.iter().all(|f| f.is_audible_audio),
        "Audible drums should set is_audible_audio = true"
    );
    assert!(
        mean_drum_vp <= 0.25,
        "Stereo drums/sub-bass should have low vocal_prob <= 0.25, got {mean_drum_vp:.3}"
    );

    // 2. Centered harmonic singing with -12 dB stereo accompaniment -> high vocal_prob & energy
    frames.clear();
    let vocal = gen_centered_vocal_with_side_music(sr, 2.5, 260.0);
    fe.push_stereo_interleaved(&vocal, 5.0, &mut frames);
    let tail_vocal = &frames[frames.len() / 2..];
    let mean_vocal_vp: f32 =
        tail_vocal.iter().map(|f| f.vocal_prob).sum::<f32>() / tail_vocal.len() as f32;
    let mean_vocal_en: f32 =
        tail_vocal.iter().map(|f| f.vocal_energy).sum::<f32>() / tail_vocal.len() as f32;
    assert!(
        mean_vocal_vp >= 0.70,
        "Centered singing should yield vocal_prob >= 0.70, got {mean_vocal_vp:.3}"
    );
    assert!(
        mean_vocal_en >= 0.35,
        "Centered singing should yield vocal_energy >= 0.35, got {mean_vocal_en:.3}"
    );

    // 3. Digital silence -> is_audible_audio == false, vocal_prob == 0, vocal_energy == 0
    frames.clear();
    let silence = vec![0.0f32; sr as usize]; // 0.5s stereo
    fe.push_stereo_interleaved(&silence, 5.5, &mut frames);
    let last = frames.last().expect("Expected silence frames");
    assert!(!last.is_audible_audio);
    assert_eq!(last.vocal_prob, 0.0);
    assert_eq!(last.vocal_energy, 0.0);
}

#[test]
fn test_vocal_frontend_mono_track_bypass() {
    let sr = 48_000;
    let mut fe = VocalFrontEnd::new(sr);
    let mut frames = Vec::new();
    let mono = gen_mono_vocal(sr, 2.2, 310.0);
    fe.push_stereo_interleaved(&mono, 2.2, &mut frames);
    let tail = &frames[frames.len() / 2..];
    let mean_vp: f32 = tail.iter().map(|f| f.vocal_prob).sum::<f32>() / tail.len() as f32;
    assert!(
        mean_vp >= 0.70,
        "Mono singing must bypass Mid-Side cancellation cleanly, got {mean_vp:.3}"
    );
}

#[test]
fn test_vocal_frontend_sanitizes_nan_inf_and_odd_length() {
    let sr = 48_000;
    let mut fe = VocalFrontEnd::new(sr);
    let mut dirty = vec![0.1f32; 4097]; // odd length
    dirty[0] = f32::NAN;
    dirty[1] = f32::INFINITY;
    dirty[2] = f32::NEG_INFINITY;
    dirty[1000] = f32::NAN;
    let mut frames = Vec::new();
    fe.push_stereo_interleaved(&dirty, 0.1, &mut frames);
    assert!(!frames.is_empty());
    for f in &frames {
        assert!(f.vocal_prob.is_finite() && (0.0..=1.0).contains(&f.vocal_prob));
        assert!(f.vocal_energy.is_finite() && (0.0..=1.0).contains(&f.vocal_energy));
        assert!(f.onset_flux.is_finite() && f.onset_flux >= 0.0);
    }
}

fn make_synthetic_lines(intervals: &[(f64, f64)]) -> Vec<crate::lrc::SyncedLine> {
    intervals
        .iter()
        .enumerate()
        .map(|(i, &(s, e))| crate::lrc::SyncedLine {
            start_time: s,
            end_time: e,
            text: format!("line {i}"),
            secondary: None,
            word_start_idx: 0,
            word_end_idx: 0,
        })
        .collect()
}

fn synth_vocal_prob_from_intervals(t: f64, intervals: &[(f64, f64)]) -> f32 {
    for &(s, e) in intervals {
        if t >= s && t <= e {
            return 0.86;
        }
    }
    0.08
}

#[test]
fn test_live_aligner_locks_long_mv_intro_within_250ms() {
    // Distinctive non-periodic phrase intervals starting at lyric_t = 4.0s
    let intervals = vec![
        (4.0, 6.8),
        (8.4, 11.9),
        (13.1, 15.6),
        (19.2, 23.0),
        (24.0, 26.4),
        (28.8, 33.5),
        (36.0, 39.2),
        (41.5, 45.0),
        (50.0, 54.0),
    ];
    let lines = make_synthetic_lines(&intervals);
    let tpl = VocalMaskTemplate::from_lines(&lines, 90.0);
    let mut aligner = LiveDspAligner::new(tpl, 4.0, 0.0, false);

    // Simulated MV with +14.2s extra intro => offset = lyric_t - media_t = -14.2s
    let true_offset = -14.2;
    let mut locked: Option<DspLockUpdate> = None;
    for step in 0..2200 {
        let media_t = step as f64 * 0.02; // 0..44s
        let lyric_t = media_t + true_offset;
        let vp = synth_vocal_prob_from_intervals(lyric_t, &intervals);
        let frame = VocalFrame {
            raw_vocal_prob: 0.,
            vocal_rms: 0.,
            f0_hz: None,
            media_t,
            is_audible_audio: true,
            vocal_prob: vp,
            vocal_energy: vp,
            onset_flux: 0.0,
        };
        if let Some(upd) = aligner.push_frame(frame) {
            if upd.kind == DspLockKind::IntroLock {
                locked = Some(upd);
                break;
            }
        }
    }
    let upd = locked.expect("Expected IntroLock on +14.2s MV intro");
    assert!(
        (upd.offset_sec - true_offset).abs() <= 0.25,
        "Expected intro lock near {true_offset:.2}s, got {:.3}s",
        upd.offset_sec
    );
}

#[test]
fn test_live_aligner_mid_song_never_jumps_beyond_4s_on_repeated_chorus() {
    // Identical chorus pattern at 20..40s and 60..80s
    let chorus = [(0.0, 2.5), (3.8, 7.2), (8.5, 11.0), (13.4, 17.5)];
    let mut intervals = Vec::new();
    for &(s, e) in &chorus {
        intervals.push((20.0 + s, 20.0 + e));
    }
    for &(s, e) in &chorus {
        intervals.push((60.0 + s, 60.0 + e));
    }
    let lines = make_synthetic_lines(&intervals);
    let tpl = VocalMaskTemplate::from_lines(&lines, 100.0);
    let mut aligner = LiveDspAligner::new(tpl, 20.0, 0.0, true);

    let true_offset = 1.1;
    let mut updates = Vec::new();
    for step in 0..1200 {
        let media_t = 58.0 + step as f64 * 0.02; // 58..82s
        let vp = synth_vocal_prob_from_intervals(media_t + true_offset, &intervals);
        if let Some(upd) = aligner.push_frame(VocalFrame {
            raw_vocal_prob: 0.,
            vocal_rms: 0.,
            f0_hz: None,
            media_t,
            is_audible_audio: true,
            vocal_prob: vp,
            vocal_energy: vp,
            onset_flux: 0.0,
        }) {
            assert!(
                upd.offset_sec.abs() <= 4.0,
                "Mid-song mode MUST NEVER jump beyond +-4.0s, got {:.2}s",
                upd.offset_sec
            );
            updates.push(upd);
        }
    }
    let last = updates.last().expect("Expected mid-song refinement update");
    assert!(
        (last.offset_sec - true_offset).abs() <= 0.25,
        "Expected mid-song refinement near +{true_offset:.2}s, got {:.3}s",
        last.offset_sec
    );
}

#[test]
fn test_live_aligner_seek_flushes_buffer_and_hysteresis_blocks_micro_jitter() {
    let intervals = vec![
        (5.0, 8.0),
        (9.5, 13.0),
        (15.2, 18.0),
        (20.5, 24.0),
        (26.0, 29.0),
        (72.0, 75.5),
        (77.2, 81.0),
        (83.5, 87.0),
        (89.0, 93.0),
    ];
    let lines = make_synthetic_lines(&intervals);
    let tpl = VocalMaskTemplate::from_lines(&lines, 110.0);
    let mut aligner = LiveDspAligner::new(tpl, 5.0, 0.0, true);

    // Feed 0..30s with tiny 0.10s drift (< 0.18s hysteresis) -> must never shift offset
    for step in 0..1500 {
        let media_t = step as f64 * 0.02;
        let vp = synth_vocal_prob_from_intervals(media_t + 0.10, &intervals);
        if let Some(upd) = aligner.push_frame(VocalFrame {
            raw_vocal_prob: 0.,
            vocal_rms: 0.,
            f0_hz: None,
            media_t,
            is_audible_audio: true,
            vocal_prob: vp,
            vocal_energy: vp,
            onset_flux: 0.0,
        }) {
            assert_ne!(
                upd.kind,
                DspLockKind::MidRefinement,
                "0.10s drift below 0.18s hysteresis must not emit MidRefinement (got {:?})",
                upd
            );
        }
    }

    // Abrupt forward seek 30.0 -> 71.0 must flush history cleanly without bogus jump
    let mut after_seek_updates = Vec::new();
    for step in 0..1100 {
        let media_t = 71.0 + step as f64 * 0.02;
        let vp = synth_vocal_prob_from_intervals(media_t, &intervals);
        if let Some(upd) = aligner.push_frame(VocalFrame {
            raw_vocal_prob: 0.,
            vocal_rms: 0.,
            f0_hz: None,
            media_t,
            is_audible_audio: true,
            vocal_prob: vp,
            vocal_energy: vp,
            onset_flux: 0.0,
        }) {
            assert!(upd.offset_sec.abs() <= 0.25);
            after_seek_updates.push(upd);
        }
    }
    let _ = after_seek_updates;
}

#[test]
fn test_live_aligner_warm_starts_persisted_dsp_offset_in_mid_mode() {
    let intervals = vec![
        (4.0, 7.2),
        (8.8, 12.0),
        (14.0, 17.5),
        (21.0, 24.8),
        (26.2, 29.5),
    ];
    let lines = make_synthetic_lines(&intervals);
    let tpl = VocalMaskTemplate::from_lines(&lines, 70.0);
    // Play #2 warm-start with persisted AudioDsp offset = -12.0s in mid mode
    let mut aligner = LiveDspAligner::new(tpl, 4.0, -12.0, true);

    for step in 0..2100 {
        let media_t = step as f64 * 0.02; // 0..42s
        let vp = synth_vocal_prob_from_intervals(media_t - 12.0, &intervals);
        if let Some(upd) = aligner.push_frame(VocalFrame {
            raw_vocal_prob: 0.,
            vocal_rms: 0.,
            f0_hz: None,
            media_t,
            is_audible_audio: true,
            vocal_prob: vp,
            vocal_energy: vp,
            onset_flux: 0.0,
        }) {
            assert_ne!(upd.kind, DspLockKind::IntroLock);
            assert!(
                (upd.offset_sec - (-12.0)).abs() <= 4.0,
                "Warm-started persisted offset must stay bounded within +-4s of -12.0s, got {:.2}s",
                upd.offset_sec
            );
        }
    }
}


#[test]
fn test_vocal_frontend_superflux_suppresses_vibrato_ripple_on_sustained_tone() {
    let sr = 48_000u32;
    let mut fe = VocalFrontEnd::new(sr);
    let total_samples = (sr as f64 * 1.15) as usize;
    let mut stereo = Vec::with_capacity(total_samples * 2);
    let mut phase = 0.0f64;

    for n in 0..total_samples {
        let t = n as f64 / sr as f64;
        let sample = if t < 0.80 {
            // Sustained vibrato vocal note (320 Hz +/- 5 Hz @ 5.5 Hz) after 40ms fade-in
            let env = (t / 0.04).min(1.0) * 0.28;
            let freq = 320.0 + 5.0 * (2.0 * std::f64::consts::PI * 5.5 * t).sin();
            phase += 2.0 * std::f64::consts::PI * freq / sr as f64;
            let sig = phase.sin() + 0.65 * (2.0 * phase).sin() + 0.45 * (3.0 * phase).sin();
            (env * sig) as f32
        } else if t < 0.84 {
            // Brief 40ms inter-syllable dip
            0.01f32
        } else {
            // Crisp new syllable onset at 0.84s with bright upper formants
            let dt = t - 0.84;
            let env = (dt / 0.015).min(1.0) * 0.34;
            let w = 2.0 * std::f64::consts::PI * 440.0 * dt;
            let sig = w.sin()
                + 0.75 * (2.0 * w).sin()
                + 0.65 * (3.0 * w).sin()
                + 0.50 * (5.0 * w).sin();
            (env * sig) as f32
        };
        stereo.push(sample);
        stereo.push(sample);
    }

    let mut frames = Vec::new();
    fe.push_stereo_interleaved(&stereo, total_samples as f64 / sr as f64, &mut frames);

    let vibrato_max = frames
        .iter()
        .filter(|f| f.media_t >= 0.25 && f.media_t <= 0.76)
        .map(|f| f.onset_flux)
        .fold(0.0f32, f32::max);
    let attack_max = frames
        .iter()
        .filter(|f| f.media_t >= 0.84 && f.media_t <= 0.96)
        .map(|f| f.onset_flux)
        .fold(0.0f32, f32::max);

    assert!(
        vibrato_max < 0.12,
        "3-bin SuperFlux should suppress vibrato ripples on sustained note, got max={vibrato_max:.4}"
    );
    assert!(
        attack_max > vibrato_max * 2.5 && attack_max > 0.15,
        "New syllable attack must stand out clearly above vibrato floor (attack={attack_max:.4}, vibrato={vibrato_max:.4})"
    );
}


#[test]
fn test_vocal_frontend_extracts_accurate_yin_f0_for_male_formants_and_rejects_noise() {
    // 1. Harmonic-dominant deep male voices (100 Hz, 120 Hz where 2nd/3rd harmonics are stronger than F0!)
    for &target_hz in &[100.0f32, 120.0f32] {
        let mut fe = VocalFrontEnd::new_with_mode(48_000, true);
        let mut frames = Vec::new();
        let total = 16_800usize;
        let mut pcm = vec![0.0f32; total * 2];
        for i in 0..total {
            let t = i as f32 / 48_000.0;
            let s = 0.10 * (std::f32::consts::TAU * target_hz * t).sin()
                + 0.24 * (std::f32::consts::TAU * 2.0 * target_hz * t).sin()
                + 0.18 * (std::f32::consts::TAU * 3.0 * target_hz * t).sin();
            pcm[i * 2] = s;
            pcm[i * 2 + 1] = s;
        }
        fe.push_stereo_interleaved(&pcm, 0.35, &mut frames);
        let last = frames.last().expect("frames produced");
        let f0 = last.f0_hz.expect("male voiced tone must yield Some(f0_hz)");
        let rel_err = (f0 - target_hz).abs() / target_hz;
        assert!(
            rel_err < 0.03,
            "Expected male F0 near {target_hz} Hz (±3%, no octave-up!), got {f0:.2} Hz"
        );
        assert!(last.vocal_rms > 0.01);
        assert!(last.raw_vocal_prob > 0.40);
    }

    // 2. Female speech (220 Hz) & singing (440 Hz)
    for &target_hz in &[220.0f32, 440.0f32] {
        let mut fe = VocalFrontEnd::new_with_mode(48_000, true);
        let mut frames = Vec::new();
        let total = 14_400usize;
        let mut pcm = vec![0.0f32; total * 2];
        for i in 0..total {
            let t = i as f32 / 48_000.0;
            let s = 0.24 * (std::f32::consts::TAU * target_hz * t).sin()
                + 0.14 * (std::f32::consts::TAU * 2.0 * target_hz * t).sin();
            pcm[i * 2] = s;
            pcm[i * 2 + 1] = s;
        }
        fe.push_stereo_interleaved(&pcm, 0.30, &mut frames);
        let f0 = frames.last().and_then(|f| f.f0_hz).expect("voiced F0");
        assert!(
            (f0 - target_hz).abs() / target_hz < 0.03,
            "target={target_hz}, got={f0}"
        );
    }

    // 3. Unpitched broadband noise -> f0_hz == None
    let mut fe_noise = VocalFrontEnd::new_with_mode(48_000, true);
    let mut frames = Vec::new();
    let mut rng = 0x1234_5678u32;
    let total = 9_600usize;
    let mut pcm = vec![0.0f32; total * 2];
    for i in 0..total {
        rng ^= rng << 13;
        rng ^= rng >> 17;
        rng ^= rng << 5;
        let n = ((rng as f32 / u32::MAX as f32) * 2.0 - 1.0) * 0.25;
        pcm[i * 2] = n;
        pcm[i * 2 + 1] = n;
    }
    fe_noise.push_stereo_interleaved(&pcm, 0.20, &mut frames);
    assert!(frames.last().and_then(|f| f.f0_hz).is_none());
}

#[test]
fn near_mono_music_retains_side_power() {
    for ratio in [0., 0.01, 0.049, 0.051] {
        let mut fe = VocalFrontEnd::new(48000);
        let samples: Vec<_> = (0..9600)
            .flat_map(|i| {
                let a = i as f32 * std::f32::consts::TAU / 48000.;
                let mid = 0.25 * ((540. * a).sin() + (180. * a).sin());
                let side = ratio * mid;
                [mid + side, mid - side]
            })
            .collect();
        let mut frames = vec![];
        fe.push_stereo_interleaved(&samples, 0.2, &mut frames);
        let power = |x: &[(f32, f32)]| x.iter().map(|(a, b)| a * a + b * b).sum::<f32>();
        assert!((power(&fe.fft_side) / power(&fe.fft_mid) - ratio * ratio).abs() < 1e-6);
    }
}
#[test]
fn test_vocal_frontend_speech_mode_preserves_offcenter_speaker() {
    let mut fe_music = VocalFrontEnd::new_with_mode(48_000, false);
    let mut fe_speech = VocalFrontEnd::new_with_mode(48_000, true);
    let total = 14_400usize;
    let mut pcm = vec![0.0f32; total * 2];
    for i in 0..total {
        let t = i as f32 / 48_000.0;
        let env = 0.65 + 0.35 * (std::f32::consts::TAU * 4.5 * t).sin();
        let voice = env
            * (0.24 * (std::f32::consts::TAU * 180.0 * t).sin()
                + 0.16 * (std::f32::consts::TAU * 540.0 * t).sin()
                + 0.10 * (std::f32::consts::TAU * 1260.0 * t).sin());
        pcm[i * 2] = voice;
        pcm[i * 2 + 1] = voice * 0.28;
    }
    let mut f_m = Vec::new();
    let mut f_s = Vec::new();
    fe_music.push_stereo_interleaved(&pcm, 0.30, &mut f_m);
    fe_speech.push_stereo_interleaved(&pcm, 0.30, &mut f_s);
    let speech_last = f_s.last().unwrap();
    let music_last = f_m.last().unwrap();
    assert!(speech_last.vocal_rms > music_last.vocal_rms * 1.25);
    assert!(speech_last.vocal_prob > 0.50);
}
