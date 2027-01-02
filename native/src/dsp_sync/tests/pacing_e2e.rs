use super::*;

#[test]
fn test_learned_line_does_not_copy_repeated_chorus_and_preserves_monotonicity() {
    let lrc = "[00:10.00] Mình cùng đi qua bão giông\n\
               [00:15.00] Một đoạn verse khác hoàn toàn\n\
               [00:20.00] Mình cùng đi qua bão giông\n\
               [00:26.00] Mình cùng đi qua bão giông\n";
    let mut synced = crate::lrc::parse_lrc_full(lrc, 35.0);
    assert_eq!(synced.lines.len(), 4);
    synced.lines[0].start_time = 10.0;
    synced.lines[0].end_time = 14.0;
    synced.lines[1].start_time = 15.0;
    synced.lines[1].end_time = 19.0;
    synced.lines[2].start_time = 20.0;
    synced.lines[2].end_time = 24.2; // +5% -> MUST propagate
    synced.lines[3].start_time = 26.0;
    synced.lines[3].end_time = 34.0; // +100% -> MUST NOT propagate

    let line3_before: Vec<(f64, f64)> = synced.bubbles
        [synced.lines[3].word_start_idx..synced.lines[3].word_end_idx]
        .iter()
        .map(|b| (b.start_time, b.end_time))
        .collect();

    let update = LearnedLineUpdate {
        line_idx: 0,
        chorus_key: normalized_chorus_key(&synced.lines[0].text),
        timing: CachedLineWords {
            confidence: 0.88,
            words: vec![
                (50, 400),
                (400, 950),
                (950, 1800),
                (1800, 2500),
                (2500, 3200),
                (3200, 4000),
            ],
        },
    };

    let l2_before = synced.bubbles[synced.lines[2].word_start_idx + 2].start_time;
    let updated = apply_learned_line_to_lyrics(&synced.lines, &mut synced.bubbles, &update);
    assert_eq!(updated, vec![0]);

    // Verify strict monotonicity across ALL bubbles
    for i in 1..synced.bubbles.len() {
        assert!(
            synced.bubbles[i].start_time >= synced.bubbles[i - 1].start_time + 0.045,
            "Bubble {i} violated monotonicity: {} vs {}",
            synced.bubbles[i].start_time,
            synced.bubbles[i - 1].start_time
        );
    }

    // Line 0 applied verbatim
    let l0 = &synced.bubbles[synced.lines[0].word_start_idx..synced.lines[0].word_end_idx];
    assert!((l0[0].start_time - 10.05).abs() < 1e-6);
    assert!((l0[2].start_time - 10.95).abs() < 1e-6);

    // Repeated line retains its original schedule
    let l2 = &synced.bubbles[synced.lines[2].word_start_idx..synced.lines[2].word_end_idx];
    assert_eq!(l2[2].start_time, l2_before);

    // Line 3 untouched (>25% duration mismatch)
    let line3_after: Vec<(f64, f64)> = synced.bubbles
        [synced.lines[3].word_start_idx..synced.lines[3].word_end_idx]
        .iter()
        .map(|b| (b.start_time, b.end_time))
        .collect();
    assert_eq!(line3_after, line3_before);

    // export_warped_lrc serializes <mm:ss.xx> tags matching learned offsets
    let exported =
        crate::lrc::export_warped_lrc(&synced.lines, &synced.bubbles, &crate::clock::LyricTimeMap::default(), None).unwrap();
    let reparsed = crate::lrc::parse_lrc_full(&exported, 40.0);
    let l0_rt = &reparsed.bubbles[reparsed.lines[0].word_start_idx..reparsed.lines[0].word_end_idx];
    assert_eq!(reparsed.lines[0].text, synced.lines[0].text);
    assert_eq!(l0_rt.len(), l0.len());
    for (actual, expected) in l0_rt.iter().zip(l0) {
        assert_eq!(actual.text, expected.text);
        assert!((actual.start_time - expected.start_time).abs() <= 0.00501);
        assert!((actual.end_time - expected.end_time).abs() <= 0.00501);
    }
}

#[test]
fn test_syllable_word_learner_rejects_nan_vocal_prob_without_poisoning_best_confidences() {
    let make_line = || SyncedLine {
        start_time: 10.0,
        end_time: 14.0,
        text: "Em đi qua phố cũ".to_string(),
        secondary: None,
        word_start_idx: 0,
        word_end_idx: 5,
    };
    let make_words = || {
        vec!["Em", "đi", "qua", "phố", "cũ"]
            .into_iter()
            .map(String::from)
            .collect()
    };
    let true_onsets = [10.06, 10.42, 11.18, 12.40, 13.10];
    let flux_at = |t: f64| -> f32 {
        true_onsets
            .iter()
            .map(|&on| {
                let dt = (t - on).abs();
                if dt <= 0.011 {
                    0.90
                } else if dt <= 0.031 {
                    0.28
                } else {
                    0.0
                }
            })
            .fold(0.01f32, f32::max)
    };

    // 1. Single NaN vocal_prob frame MUST NOT emit a NaN LearnedLineUpdate
    let mut learner = SyllableWordLearner::new(vec![make_line()], vec![make_words()], &HashMap::new());
    let mut nan_emitted: Option<LearnedLineUpdate> = None;
    for step in 0..=250 {
        let t = 9.5 + step as f64 * 0.02;
        let vp = if (t - 11.5).abs() < 0.005 {
            f32::NAN
        } else {
            0.82
        };
        if let Some(upd) = learner.push_frame(
            VocalFrame {
                raw_vocal_prob: 0.,
                vocal_rms: 0.,
                f0_hz: None,
                media_t: t,
                is_audible_audio: true,
                vocal_prob: vp,
                vocal_energy: 0.65,
                onset_flux: flux_at(t),
            },
            t,
            false,
        ) {
            nan_emitted = Some(upd);
        }
    }
    assert!(
        nan_emitted.is_none(),
        "NaN vocal_prob frame must not emit update, got {:?}",
        nan_emitted
    );

    // 2. Replaying clean frames on the same learner MUST succeed (best_confidences not poisoned)
    learner.reset_active_line();
    let mut clean_emitted: Option<LearnedLineUpdate> = None;
    for step in 0..=250 {
        let t = 9.5 + step as f64 * 0.02;
        if let Some(upd) = learner.push_frame(
            VocalFrame {
                raw_vocal_prob: 0.,
                vocal_rms: 0.,
                f0_hz: None,
                media_t: t,
                is_audible_audio: true,
                vocal_prob: 0.82,
                vocal_energy: 0.65,
                onset_flux: flux_at(t),
            },
            t,
            false,
        ) {
            clean_emitted = Some(upd);
        }
    }
    let upd = clean_emitted.expect("Clean replay after NaN frame must still emit");
    assert!(upd.timing.confidence.is_finite() && upd.timing.confidence >= 0.62);

    // 3. Non-finite entry in already_learned must be sanitized so it cannot block learning
    let mut poisoned_cache = HashMap::new();
    poisoned_cache.insert(0, f32::NAN);
    let mut learner2 = SyllableWordLearner::new(vec![make_line()], vec![make_words()], &poisoned_cache);
    let mut emitted2: Option<LearnedLineUpdate> = None;
    for step in 0..=250 {
        let t = 9.5 + step as f64 * 0.02;
        if let Some(upd) = learner2.push_frame(
            VocalFrame {
                raw_vocal_prob: 0.,
                vocal_rms: 0.,
                f0_hz: None,
                media_t: t,
                is_audible_audio: true,
                vocal_prob: 0.82,
                vocal_energy: 0.65,
                onset_flux: flux_at(t),
            },
            t,
            false,
        ) {
            emitted2 = Some(upd);
        }
    }
    let upd2 = emitted2.expect("NaN already_learned entry must be sanitized away");
    assert!(upd2.timing.confidence.is_finite() && upd2.timing.confidence >= 0.62);
}

#[test]
fn test_milestone2_e2e_learn_propagate_cache_and_export_enhanced_lrc() {
    let raw_lrc = "[00:10.00] Mình cùng đi qua bão giông\n\
                   [00:14.20] Một đêm mưa rơi thật khẽ bên hiên nhà\n\
                   [00:19.00] Mình cùng đi qua bão giông\n\
                   [00:23.40] Chờ ánh nắng mai về\n";
    assert!(
        !crate::lrc::lrc_has_enhanced_word_tags(raw_lrc),
        "Input standard line-level LRC must not contain enhanced word tags"
    );

    let mut synced = crate::lrc::parse_lrc_full(raw_lrc, 30.0);
    assert_eq!(synced.lines.len(), 4);
    let c1_start = synced.lines[0].start_time;
    let c1_end = synced.lines[0].end_time;
    let c1_span = c1_end - c1_start;
    let c2_span = synced.lines[2].end_time - synced.lines[2].start_time;
    assert!(
        (0.75..=1.25).contains(&(c2_span / c1_span)),
        "Chorus 2 span ({c2_span:.2}s) must be compatible with Chorus 1 span ({c1_span:.2}s)"
    );

    let words_per_line: Vec<Vec<String>> = synced
        .lines
        .iter()
        .map(|l| {
            synced.bubbles[l.word_start_idx..l.word_end_idx]
                .iter()
                .map(|b| b.text.clone())
                .collect()
        })
        .collect();
    let initial_c1_starts: Vec<f64> = synced.bubbles
        [synced.lines[0].word_start_idx..synced.lines[0].word_end_idx]
        .iter()
        .map(|b| b.start_time)
        .collect();

    let mut learner =
        SyllableWordLearner::new(synced.lines.clone(), words_per_line, &HashMap::new());
    let eligible_lines = learner.eligible_line_count();
    assert_eq!(eligible_lines, 4);

    // Non-uniform syllable onset bursts across Chorus 1
    let onset_fracs = [0.04, 0.13, 0.26, 0.54, 0.72, 0.86];
    let true_onsets: Vec<f64> = onset_fracs
        .iter()
        .map(|&f| c1_start + f * c1_span)
        .collect();

    let mut emitted: Option<LearnedLineUpdate> = None;
    let t_start = c1_start - 0.5;
    let t_end = c1_end + 0.5;
    let total_steps = ((t_end - t_start) / 0.02).ceil() as usize;
    for step in 0..=total_steps {
        let t = t_start + step as f64 * 0.02;
        let flux = true_onsets
            .iter()
            .map(|&on| {
                let dt = (t - on).abs();
                if dt <= 0.011 {
                    0.92
                } else if dt <= 0.031 {
                    0.30
                } else {
                    0.0
                }
            })
            .fold(0.01f32, f32::max);
        let frame = VocalFrame {
            raw_vocal_prob: 0.,
            vocal_rms: 0.,
            f0_hz: None,
            media_t: t,
            is_audible_audio: true,
            vocal_prob: 0.84,
            vocal_energy: 0.68,
            onset_flux: flux,
        };
        if let Some(upd) = learner.push_frame(frame, t, false) {
            emitted = Some(upd);
        }
    }

    let update = emitted.expect("SyllableWordLearner must emit update for Chorus 1");
    assert_eq!(update.line_idx, 0);
    assert!(
        update.timing.confidence >= 0.62,
        "Expected confidence >= 0.62, got {:.3}",
        update.timing.confidence
    );
    let _chorus_key = update
        .chorus_key
        .clone()
        .expect("Chorus 1 must produce a normalized chorus key");

    // Apply to observed line only and verify global bubble monotonicity (>= 0.045s)
    let updated =
        apply_learned_line_to_lyrics(&synced.lines, &mut synced.bubbles, &update);
    assert_eq!(updated, vec![0]);
    for i in 1..synced.bubbles.len() {
        assert!(
            synced.bubbles[i].start_time >= synced.bubbles[i - 1].start_time + 0.045,
            "Bubble {i} violated monotonicity: {} vs {}",
            synced.bubbles[i].start_time,
            synced.bubbles[i - 1].start_time
        );
    }

    let learned_c1_starts: Vec<f64> = synced.bubbles
        [synced.lines[0].word_start_idx..synced.lines[0].word_end_idx]
        .iter()
        .map(|b| b.start_time)
        .collect();
    let learned_c2_starts: Vec<f64> = synced.bubbles
        [synced.lines[2].word_start_idx..synced.lines[2].word_end_idx]
        .iter()
        .map(|b| b.start_time)
        .collect();
    assert!(
        learned_c1_starts
            .iter()
            .zip(initial_c1_starts.iter())
            .any(|(a, b)| (a - b).abs() > 0.10),
        "Learned timings should differ meaningfully from uniform line-level split"
    );

    // Exercise dsp_word_cache merge + save + load roundtrip in a temporary directory
    let cache_key =
        dsp_word_cache_key("e2e_vid", "artist|song", 30.0, "lrclib", raw_lrc);
    let mut entry = DspWordCacheEntry::default();
    let batch = vec![(
        update.line_idx,
        update.chorus_key.clone(),
        update.timing.clone(),
    )];
    assert!(entry.merge_session(&batch, 25.0, eligible_lines));

    let temp_dir = std::env::temp_dir().join(format!(
        "float_lyric_m2_e2e_cache_{}_{}",
        std::process::id(),
        crate::config::now_unix_secs()
    ));
    let _ = std::fs::remove_dir_all(&temp_dir);
    save_dsp_word_cache_in(&temp_dir, &cache_key, &entry);
    let loaded = load_dsp_word_cache_in(&temp_dir, &cache_key);
    let _ = std::fs::remove_dir_all(&temp_dir);

    let loaded = loaded.expect("Saved dsp_word_cache entry must deserialize cleanly");
    assert_eq!(loaded.version, entry.version);
    assert_eq!(loaded.cached_at_unix, entry.cached_at_unix);
    assert_eq!(loaded.complete, entry.complete);
    assert_eq!(loaded.attempts, entry.attempts);
    assert_eq!(loaded.eligible_lines, entry.eligible_lines);
    assert_eq!(loaded.lines, entry.lines);
    assert_eq!(loaded.chorus_templates, entry.chorus_templates);
    assert_eq!(loaded.lines.get(&0), Some(&update.timing));
    assert!(loaded.chorus_templates.is_empty());

    // Export Enhanced LRC, verify tag presence, re-parse, and verify exact centisecond roundtrip
    let exported = crate::lrc::export_warped_lrc(
        &synced.lines,
        &synced.bubbles,
        &crate::clock::LyricTimeMap::default(),
        None,
    ).unwrap();
    assert!(
        crate::lrc::lrc_has_enhanced_word_tags(&exported),
        "Exported LRC must contain enhanced word tags:\n{exported}"
    );

    let reparsed = crate::lrc::parse_lrc_full(&exported, 30.0);
    assert_eq!(reparsed.lines.len(), 4);
    let reparsed_c1_starts: Vec<f64> = reparsed.bubbles
        [reparsed.lines[0].word_start_idx..reparsed.lines[0].word_end_idx]
        .iter()
        .map(|b| b.start_time)
        .collect();
    let reparsed_c2_starts: Vec<f64> = reparsed.bubbles
        [reparsed.lines[2].word_start_idx..reparsed.lines[2].word_end_idx]
        .iter()
        .map(|b| b.start_time)
        .collect();

    assert_eq!(reparsed_c1_starts.len(), learned_c1_starts.len());
    for (i, (&got, &expected)) in reparsed_c1_starts
        .iter()
        .zip(learned_c1_starts.iter())
        .enumerate()
    {
        assert!(
            (got - expected).abs() <= 0.015,
            "Chorus 1 word {i} roundtrip mismatch: got {got:.3}s, expected {expected:.3}s"
        );
    }
    assert_eq!(reparsed_c2_starts.len(), learned_c2_starts.len());
    for (i, (&got, &expected)) in reparsed_c2_starts
        .iter()
        .zip(learned_c2_starts.iter())
        .enumerate()
    {
        assert!(
            (got - expected).abs() <= 0.015,
            "Chorus 2 word {i} roundtrip mismatch: got {got:.3}s, expected {expected:.3}s"
        );
    }
}


#[test]
fn test_syllable_word_learner_back_to_back_lines_preserve_pre_ring_and_anchor_word0() {
    let lines = vec![
        SyncedLine {
            start_time: 10.0,
            end_time: 12.0,
            text: "One two three four".to_string(),
            secondary: None,
            word_start_idx: 0,
            word_end_idx: 4,
        },
        SyncedLine {
            start_time: 12.0,
            end_time: 14.0,
            text: "Five six seven eight".to_string(),
            secondary: None,
            word_start_idx: 4,
            word_end_idx: 8,
        },
    ];
    let words_per_line = vec![
        vec!["One", "two", "three", "four"]
            .into_iter()
            .map(String::from)
            .collect(),
        vec!["Five", "six", "seven", "eight"]
            .into_iter()
            .map(String::from)
            .collect(),
    ];
    let mut learner = SyllableWordLearner::new(lines, words_per_line, &HashMap::new());

    // Line 0 intentionally has a late false burst at 10.18s (beyond word[0] 60ms clamp)
    // while Line 1 starts immediately at 12.00s right as Line 0 finishes its +0.10s pad.
    let onsets = [10.18, 10.58, 11.06, 11.54, 12.04, 12.52, 13.02, 13.52];
    let mut updates = Vec::new();
    for step in 0..=240 {
        let t = 9.7 + step as f64 * 0.02;
        let flux = onsets
            .iter()
            .map(|&on| {
                let dt = (t - on).abs();
                if dt <= 0.011 {
                    0.92
                } else if dt <= 0.031 {
                    0.25
                } else {
                    0.0
                }
            })
            .fold(0.01f32, f32::max);
        let frame = VocalFrame {
            raw_vocal_prob: 0.,
            vocal_rms: 0.,
            f0_hz: None,
            media_t: t,
            is_audible_audio: true,
            vocal_prob: 0.84,
            vocal_energy: 0.65,
            onset_flux: flux,
        };
        if let Some(upd) = learner.push_frame(frame, t, false) {
            updates.push(upd);
        }
    }

    assert_eq!(
        updates.len(),
        2,
        "Both back-to-back lines must emit updates via pre_ring arming"
    );
    assert_eq!(updates[0].line_idx, 0);
    assert_eq!(updates[1].line_idx, 1);
    assert!(
        updates[0].timing.words[0].0 <= 60,
        "Line 0 word[0] must stay anchored within 60ms of line_start, got {}ms",
        updates[0].timing.words[0].0
    );
    assert!(
        updates[1].timing.words[0].0 <= 60,
        "Line 1 word[0] must stay anchored within 60ms of line_start, got {}ms",
        updates[1].timing.words[0].0
    );
}
