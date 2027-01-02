use super::*;

#[test]
fn test_estimate_word_syllables_vietnamese_cjk_english() {
    assert_eq!(estimate_word_syllables("thương", true), 1);
    assert_eq!(estimate_word_syllables("nghiêng", true), 1);
    assert_eq!(estimate_word_syllables("khúc", true), 1);

    assert_eq!(estimate_word_syllables("東京", false), 2);
    assert_eq!(estimate_word_syllables("ありがとう", false), 5);
    assert_eq!(estimate_word_syllables("사랑해", false), 3);

    assert_eq!(estimate_word_syllables("love", false), 1);
    assert_eq!(estimate_word_syllables("table", false), 2);
    assert_eq!(estimate_word_syllables("beautiful", false), 3);
    assert_eq!(estimate_word_syllables("forever", false), 3);
    assert_eq!(estimate_word_syllables("sky", false), 1);
    assert_eq!(estimate_word_syllables("make", false), 1);
}

#[test]
fn test_normalized_chorus_key_rejects_short_fillers() {
    assert_eq!(normalized_chorus_key("Oh yeah"), None);
    assert_eq!(normalized_chorus_key("[Music]"), None);
    assert_eq!(
        normalized_chorus_key("Mình cùng đi qua bão giông"),
        Some("minh cung di qua bao giong".to_string())
    );
}

#[test]
fn test_dsp_word_cache_key_invalidates_on_candidate_switch_and_incremental_completion() {
    let k1 = dsp_word_cache_key("abc123", "artist|song", 210.0, "lrclib", "[00:01.00] hello world");
    let k2 = dsp_word_cache_key("abc123", "artist|song", 210.0, "netease", "[00:01.00] hello world");
    let k3 = dsp_word_cache_key("abc123", "artist|song", 210.0, "lrclib", "[00:01.00] hello there");
    let k_spotify = dsp_word_cache_key("", "artist|song", 210.0, "lrclib", "[00:01.00] hello world");
    let k_ytm = dsp_word_cache_key("ytm:bar", "artist|song", 210.0, "lrclib", "[00:01.00] hello world");
    assert_ne!(k1, k2);
    assert_ne!(k1, k3);
    assert_ne!(k1, k_spotify);
    assert_eq!(k_spotify, k_ytm);

    let batch10: Vec<(usize, Option<String>, CachedLineWords)> = (0..10)
        .map(|i| {
            let ck = if i == 0 {
                Some("minh cung di qua bao giong".to_string())
            } else {
                None
            };
            (
                i,
                ck,
                CachedLineWords {
                    confidence: 0.70,
                    words: vec![(0, 300), (300, 700)],
                },
            )
        })
        .collect();

    let mut entry = DspWordCacheEntry::default();
    assert!(entry.merge_session(&batch10, 45.0, 32));
    assert_eq!(entry.version, DSP_WORD_CACHE_VERSION);
    assert_eq!(entry.attempts, 1);
    assert_eq!(entry.eligible_lines, 32);
    assert!(!entry.complete);
    assert_eq!(entry.lines.len(), 10);
    assert!(entry.cached_at_unix > 0);
    assert!(entry.chorus_templates.is_empty());

    // Brief skip (8s < 20s, 0 new lines) must NOT increment attempts
    entry.merge_session(&[], 8.0, 32);
    assert_eq!(entry.attempts, 1);
    assert!(!entry.complete);

    // +0.03 confidence keeps old words; +0.10 replaces old words & chorus template
    let minor = vec![(
        0,
        Some("minh cung di qua bao giong".to_string()),
        CachedLineWords {
            confidence: 0.73,
            words: vec![(10, 310), (310, 710)],
        },
    )];
    entry.merge_session(&minor, 5.0, 32);
    assert_eq!(entry.lines[&0].words, vec![(0, 300), (300, 700)]);
    assert!(entry.chorus_templates.is_empty());

    let major = vec![(
        0,
        Some("minh cung di qua bao giong".to_string()),
        CachedLineWords {
            confidence: 0.80,
            words: vec![(20, 320), (320, 720)],
        },
    )];
    entry.merge_session(&major, 5.0, 32);
    assert_eq!(entry.lines[&0].words, vec![(20, 320), (320, 720)]);
    assert!(entry.chorus_templates.is_empty());

    // Reaching 26/32 lines (>= 80%) sets complete = true, and subsequent calls return false without mutating
    let more16: Vec<(usize, Option<String>, CachedLineWords)> = (10..26)
        .map(|i| {
            (
                i,
                None,
                CachedLineWords {
                    confidence: 0.75,
                    words: vec![(0, 400), (400, 800)],
                },
            )
        })
        .collect();
    assert!(entry.merge_session(&more16, 10.0, 32));
    assert!(entry.complete);
    let saved_attempts = entry.attempts;
    assert!(!entry.merge_session(&[], 40.0, 32));
    assert_eq!(entry.attempts, saved_attempts);

    // Eligible lines == 0 returns false without mutating
    let mut empty_eligible = DspWordCacheEntry::default();
    assert!(!empty_eligible.merge_session(&[], 45.0, 0));
    assert_eq!(empty_eligible.attempts, 0);

    // Short song >= 35% (4/10 = 40%, < 6 lines) persists even with audible_sec < 20s
    let mut short_song = DspWordCacheEntry::default();
    let four_lines: Vec<(usize, Option<String>, CachedLineWords)> = (0..4)
        .map(|i| {
            (
                i,
                None,
                CachedLineWords {
                    confidence: 0.72,
                    words: vec![(0, 500), (500, 1000)],
                },
            )
        })
        .collect();
    assert!(short_song.merge_session(&four_lines, 12.0, 10));
    assert_eq!(short_song.attempts, 0);
    assert!(!short_song.complete);

    // 0-line noisy track persists on audible_sec >= 20s and completes after 3 attempts
    let mut noisy = DspWordCacheEntry::default();
    assert!(noisy.merge_session(&[], 25.0, 20));
    assert_eq!(noisy.attempts, 1);
    assert!(!noisy.complete);
    assert!(noisy.merge_session(&[], 25.0, 20));
    assert_eq!(noisy.attempts, 2);
    assert!(!noisy.complete);
    assert!(noisy.merge_session(&[], 25.0, 20));
    assert_eq!(noisy.attempts, 3);
    assert!(noisy.complete);

    // Disk round-trip, TTL expiration, invalid version rejection, and delete in temp dir
    let dir = std::env::temp_dir().join(format!(
        "float_lyric_dsp_cache_test_{}_{}",
        std::process::id(),
        crate::config::now_unix_secs()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    save_dsp_word_cache_in(&dir, &k1, &entry);
    let loaded = load_dsp_word_cache_in(&dir, &k1).expect("saved entry should load");
    assert_eq!(loaded.version, DSP_WORD_CACHE_VERSION);
    assert_eq!(loaded.lines.len(), 26);
    assert!(loaded.complete);
    assert!(loaded.chorus_templates.is_empty());

    // Expired TTL rejected
    let mut expired = entry.clone();
    expired.cached_at_unix = crate::config::now_unix_secs() - DSP_WORD_CACHE_TTL_SECS - 10;
    save_dsp_word_cache_in(&dir, &k2, &expired);
    assert!(load_dsp_word_cache_in(&dir, &k2).is_none());

    // Invalid version rejected
    let mut bad_ver = entry.clone();
    bad_ver.version = 2;
    save_dsp_word_cache_in(&dir, &k3, &bad_ver);
    assert!(load_dsp_word_cache_in(&dir, &k3).is_none());

    delete_dsp_word_cache_in(&dir, &k1);
    assert!(load_dsp_word_cache_in(&dir, &k1).is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn project3_a_plus_vietnamese_prior_reduces_length_bias() {
    // Independent synthetic labels: roughly even syllables, very different spelling lengths.
    let cases = [
        ("chúng mình đi chậm nhé", [0.0, 0.68, 1.43, 2.13, 2.85]),
        ("ở ngoài đường có nắng", [0.0, 0.70, 1.39, 2.10, 2.82]),
        ("nghiêng vai nghe gió nhẹ", [0.0, 0.76, 1.48, 2.18, 2.89]),
    ];
    let mut old_errors = Vec::new();
    let mut new_errors = Vec::new();
    for (text, marks) in cases {
        let parsed = crate::lrc::parse_lrc_full(&format!("[00:00.00] {text}\n[00:04.00] aa bb"), 8.0);
        let line = &parsed.lines[0];
        let words = &parsed.bubbles[line.word_start_idx..line.word_end_idx];
        assert_eq!(words.len(), marks.len());
        let old_weights: Vec<_> = words.iter().map(|w| (w.text.chars().count() as f64 * 0.85 + 1.5).max(2.2)).collect();
        let old = pause_warped_prior(line.start_time, line.end_time, &old_weights, &[]);
        let learner = SyllableWordLearner::new(vec![line.clone()], vec![words.iter().map(|w| w.text.clone()).collect()], &HashMap::new());
        let learned_prior = pause_warped_prior(line.start_time, line.end_time, &learner.word_weights_per_line[0], &[]);
        for (i, mark) in marks.iter().enumerate() {
            assert!((learned_prior[i] - words[i].start_time).abs() < 1e-9);
            old_errors.push((old[i]-mark).abs()*1000.0);
            new_errors.push((words[i].start_time-mark).abs()*1000.0);
        }
    }
    old_errors.sort_by(f64::total_cmp);
    new_errors.sort_by(f64::total_cmp);
    let stats = |e: &[f64]| (e[e.len()/2].round(), e[(e.len()*9).div_ceil(10)-1].round());
    println!("Vietnamese 15 marks: old={:?}, A+={:?}", stats(&old_errors), stats(&new_errors));
    assert!(stats(&new_errors).0 < stats(&old_errors).0);
    assert!(stats(&new_errors).1 < stats(&old_errors).1);
}

#[test]
fn project3_a_plus_internal_pause_and_abstention() {
    let marks = [0.0, 0.55, 2.10, 2.65, 3.20];
    let frames: Vec<_> = (0..=184).map(|i| {
        let t = i as f64*0.02;
        let quiet = (1.10..2.0).contains(&t);
        (t, VocalFrame { vocal_prob: if quiet { 0.10 } else { 0.85 }, vocal_energy: if quiet { 0.02 } else { 0.65 }, ..Default::default() })
    }).collect();
    let pauses = internal_vocal_pauses(&frames, 0.0, 3.68);
    assert_eq!(pauses.len(), 1);
    let weights = [1.0; 5];
    let baseline = pause_warped_prior(0.0, 3.68, &weights, &[]);
    let warped = pause_warped_prior(0.0, 3.68, &weights, &pauses);
    let peaks: Vec<_> = marks.iter().enumerate().map(|(i, &t)| OnsetPeak { frame_idx: i, lyric_t: t, flux: 0.8 }).collect();
    let aligned = align_line_words_dp((0.0, 3.68), &[1; 5], &weights, &[false; 5], &peaks, 0.75, &pauses).unwrap();
    let stats = |times: &[f64]| {
        let mut err: Vec<_> = times.iter().zip(marks).map(|(t,m)| (t-m).abs()*1000.0).collect();
        err.sort_by(f64::total_cmp);
        (err[2].round(), err[4].round())
    };
    let replay: Vec<_> = aligned.words.iter().map(|(s,_)| *s as f64/1000.0).collect();
    println!("internal pause: unwarped={:?}, warped={:?}, replay={:?}", stats(&baseline), stats(&warped), stats(&replay));
    assert!(stats(&warped).1 < stats(&baseline).1);
    assert!(stats(&replay).1 <= 100.0);
    assert_eq!(aligned.words.last().unwrap().1, 3680);
    // A burst of extra peaks cannot be used as evidence of individual words.
    let dense: Vec<_> = (0..10).map(|i| OnsetPeak { frame_idx: i, lyric_t: i as f64*0.35, flux: 0.8 }).collect();
    assert!(align_line_words_dp((0.0, 3.68), &[1; 5], &weights, &[false; 5], &dense, 0.85, &[]).is_none());
    assert!(align_line_words_dp((0.0, 3.68), &[1; 5], &weights, &[false; 5], &peaks[..2], 0.85, &[]).is_none());
    // A gap in capture, not actually observed silence, is not a pause.
    let missing: Vec<_> = frames.iter().copied().filter(|(t,_)| !(1.4..1.6).contains(t)).collect();
    assert!(internal_vocal_pauses(&missing, 0.0, 3.68).is_empty());
    let weak: Vec<_> = frames.iter().map(|(t,f)| (*t, VocalFrame { vocal_prob: 0.15, ..*f })).collect();
    assert!(internal_vocal_pauses(&weak, 0.0, 3.68).is_empty());
    let dropout: Vec<_> = frames.iter().map(|(t,_)| (*t, VocalFrame { vocal_prob: if (1.1..1.18).contains(t) { 0.1 } else { 0.8 }, vocal_energy: if (1.1..1.18).contains(t) { 0.02 } else { 0.65 }, ..Default::default() })).collect();
    assert!(internal_vocal_pauses(&dropout, 0.0, 3.68).is_empty());
}

#[test]
fn project3_compare_parser_and_learner_weights() {
    // Marked hypothetical timings are independent of either weight formula.
    for (group, sample, marks) in [
        ("vietnamese", "mây qua trời xanh nhé", &[0.0, 0.70, 1.40, 2.10, 2.80][..]),
        ("english", "a blue little mountain", &[0.0, 0.32, 1.04, 2.10][..]),
        ("cjk", "山水风雨花云", &[0.0, 0.90, 1.90][..]),
    ] {
        let synced = crate::lrc::parse_lrc_full(&format!("[00:00.00] {sample}\n[00:04.00] aa bb"), 8.0);
        let line = &synced.lines[0];
        let words = &synced.bubbles[line.word_start_idx..line.word_end_idx];
        assert_eq!(words.len(), marks.len());
        let learner = SyllableWordLearner::new(
            vec![line.clone()], vec![words.iter().map(|b| b.text.clone()).collect()], &HashMap::new(),
        );
        let weights = &learner.word_weights_per_line[0];
        let total: f64 = weights.iter().sum();
        let mut cursor = line.start_time;
        let weighted: Vec<_> = weights.iter().map(|w| {
            let start = cursor;
            cursor += w / total * (line.end_time-line.start_time);
            start
        }).collect();
        let errors = |times: Vec<f64>| {
            let mut err: Vec<_> = times.iter().zip(marks).map(|(got,expected)| ((got-expected)*1000.0).abs()).collect();
            err.sort_by(f64::total_cmp);
            (((err[(err.len()-1)/2] + err[err.len()/2])*0.5).round(), err[err.len()-1].round())
        };
        println!("{group}: parser={:?}, learner weights={:?}", errors(words.iter().map(|b| b.start_time).collect()), errors(weighted));
        assert!((cursor-line.end_time).abs() < 1e-6);
    }
}
#[test]
fn project3_synthetic_pacing_baseline() {
    // Independent synthetic onset marks; no recordings or lyrics from external sources.
    for (group, marks) in [
        ("fast_to_slow", [0.00, 0.24, 0.48, 1.40, 2.46]),
        ("slow_to_fast", [0.00, 1.20, 2.14, 2.38, 2.62]),
        ("steady", [0.00, 0.70, 1.40, 2.10, 2.80]),
    ] {
        let synced = crate::lrc::parse_lrc_full("[00:00.00] aa bb cc dd ee\n[00:04.00] ff gg", 8.0);
        let line = &synced.lines[0];
        let mut learner = SyllableWordLearner::new(
            vec![line.clone()], vec![vec!["aa", "bb", "cc", "dd", "ee"].into_iter().map(String::from).collect()], &HashMap::new(),
        );
        let mut update = None;
        for i in 0..=230 {
            let t = i as f64 * 0.02;
            let flux = if marks.iter().any(|m| (t-m).abs() < 0.011) { 0.9 } else { 0.01 };
            let frame = VocalFrame {
                media_t: t, raw_vocal_prob: 0.82, vocal_rms: 0.1, f0_hz: None,
                is_audible_audio: true, vocal_prob: 0.82, vocal_energy: 0.65, onset_flux: flux,
            };
            if let Some(result) = learner.push_frame(frame, t, false) { update = Some(result); }
        }
        let errors = |onsets: Vec<f64>| {
            let mut e: Vec<f64> = onsets.iter().zip(marks).map(|(actual, expected)| ((actual-expected)*1000.0).abs()).collect();
            e.sort_by(f64::total_cmp);
            (e[e.len()/2].round(), e[e.len()-1].round())
        };
        let baseline = errors(synced.bubbles[..5].iter().map(|b| b.start_time).collect());
        let replay = update.as_ref().map(|u| errors(u.timing.words.iter().map(|(s,_)| *s as f64 / 1000.0).collect()));
        println!("{group}: first median/P90={baseline:?}, DP candidate median/P90={replay:?}, effective replay={:?}", replay.unwrap_or(baseline));
        if group == "steady" {
            assert!(replay.is_some_and(|r| r.1 < baseline.1));
        } else {
            assert!(replay.is_none(), "ambiguous acceleration should not poison replay cache");
        }
        assert_eq!(synced.bubbles[..5].len(), marks.len());
    }
}
#[test]
fn test_syllable_word_learner_aligns_vietnamese_word_bursts_via_dp() {
    let line = SyncedLine {
        start_time: 10.0,
        end_time: 14.0,
        text: "Em đi qua phố cũ".to_string(),
        secondary: None,
        word_start_idx: 0,
        word_end_idx: 5,
    };
    let words = vec!["Em", "đi", "qua", "phố", "cũ"]
        .into_iter()
        .map(String::from)
        .collect();
    let already = HashMap::new();
    let mut learner = SyllableWordLearner::new(vec![line], vec![words], &already);
    assert_eq!(learner.eligible_line_count(), 1);

    let true_onsets = [10.06, 10.42, 11.18, 12.40, 13.10];
    let mut emitted: Option<LearnedLineUpdate> = None;

    // Feed 50 Hz frames from 9.5..14.5s
    let mut step = 0usize;
    while step <= 250 {
        let t = 9.5 + step as f64 * 0.02;
        let flux = true_onsets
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
            .fold(0.01f32, f32::max);
        let frame = VocalFrame {
            raw_vocal_prob: 0.,
            vocal_rms: 0.,
            f0_hz: None,
            media_t: t,
            is_audible_audio: true,
            vocal_prob: 0.82,
            vocal_energy: 0.65,
            onset_flux: flux,
        };
        if let Some(upd) = learner.push_frame(frame, t, false) {
            emitted = Some(upd);
        }
        step += 1;
    }

    let upd = emitted.expect("Expected SyllableWordLearner to emit aligned line");
    assert_eq!(upd.line_idx, 0);
    assert_eq!(
        upd.chorus_key.as_deref(),
        Some("em di qua pho cu")
    );
    assert!(
        upd.timing.confidence >= 0.62,
        "Expected confidence >= 0.62, got {:.3}",
        upd.timing.confidence
    );
    assert_eq!(upd.timing.words.len(), 5);
    let expected_rel = [0.06, 0.42, 1.18, 2.40, 3.10];
    for (i, (&(rs, _), &exp)) in upd.timing.words.iter().zip(expected_rel.iter()).enumerate() {
        let got = rs as f64 * 0.001;
        assert!(
            (got - exp).abs() <= 0.12,
            "Word {i} expected near {exp:.2}s, got {got:.3}s"
        );
    }
    // Final word rel_end_ms must carry the full source line span (4000ms) per Ruling #1
    assert_eq!(upd.timing.words[4].1, 4000);
    assert!(learner.audible_sec() >= 4.9);
}

#[test]
fn test_syllable_word_learner_rejects_noisy_low_vocal_line_and_handles_zero_onsets() {
    let make_learner = || {
        let line = SyncedLine {
            start_time: 10.0,
            end_time: 14.0,
            text: "Em đi qua phố cũ".to_string(),
            secondary: None,
            word_start_idx: 0,
            word_end_idx: 5,
        };
        let words = vec!["Em", "đi", "qua", "phố", "cũ"]
            .into_iter()
            .map(String::from)
            .collect();
        SyllableWordLearner::new(vec![line], vec![words], &HashMap::new())
    };

    let true_onsets = [10.06, 10.42, 11.18, 12.40, 13.10];

    // 1. Low vocal_prob = 0.15 (instrumental bleed) -> None
    let mut l1 = make_learner();
    for step in 0..=250 {
        let t = 9.5 + step as f64 * 0.02;
        let flux = if true_onsets.iter().any(|&on| (t - on).abs() <= 0.011) {
            0.90
        } else {
            0.01
        };
        assert!(l1
            .push_frame(
                VocalFrame {
                    raw_vocal_prob: 0.,
                    vocal_rms: 0.,
                    f0_hz: None,
                    media_t: t,
                    is_audible_audio: true,
                    vocal_prob: 0.15,
                    vocal_energy: 0.1,
                    onset_flux: flux,
                },
                t,
                false
            )
            .is_none());
    }

    // 2. High vocal_prob = 0.75 with flat onset_flux = 0.0 -> no panic, returns None
    let mut l2 = make_learner();
    for step in 0..=250 {
        let t = 9.5 + step as f64 * 0.02;
        assert!(l2
            .push_frame(
                VocalFrame {
                    raw_vocal_prob: 0.,
                    vocal_rms: 0.,
                    f0_hz: None,
                    media_t: t,
                    is_audible_audio: true,
                    vocal_prob: 0.75,
                    vocal_energy: 0.5,
                    onset_flux: 0.0,
                },
                t,
                false
            )
            .is_none());
    }

    // 3. Interrupted mid-way by pause_gate_holding = true -> aborts cleanly, returns None
    let mut l3 = make_learner();
    for step in 0..=250 {
        let t = 9.5 + step as f64 * 0.02;
        let flux = if true_onsets.iter().any(|&on| (t - on).abs() <= 0.011) {
            0.90
        } else {
            0.01
        };
        let holding = (11.5..=11.6).contains(&t);
        assert!(l3
            .push_frame(
                VocalFrame {
                    raw_vocal_prob: 0.,
                    vocal_rms: 0.,
                    f0_hz: None,
                    media_t: t,
                    is_audible_audio: true,
                    vocal_prob: 0.82,
                    vocal_energy: 0.65,
                    onset_flux: flux,
                },
                t,
                holding
            )
            .is_none());
    }

    // 4. Interrupted mid-way by !is_audible_audio -> aborts cleanly, returns None
    let mut l4 = make_learner();
    for step in 0..=250 {
        let t = 9.5 + step as f64 * 0.02;
        let flux = if true_onsets.iter().any(|&on| (t - on).abs() <= 0.011) {
            0.90
        } else {
            0.01
        };
        let audible = !(12.0..=12.1).contains(&t);
        assert!(l4
            .push_frame(
                VocalFrame {
                    raw_vocal_prob: 0.,
                    vocal_rms: 0.,
                    f0_hz: None,
                    media_t: t,
                    is_audible_audio: audible,
                    vocal_prob: 0.82,
                    vocal_energy: 0.65,
                    onset_flux: flux,
                },
                t,
                false
            )
            .is_none());
    }
}
