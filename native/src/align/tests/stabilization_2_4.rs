use super::*;

fn source_for_long_loop() -> Vec<SyncedLine> {
    let lines = [
        "amber opening sequence sample",
        "copper lantern garden sample",
        "silver mountain beacon sample",
        "chorus amber rhythm sequence",
        "chorus copper river sequence",
        "chorus silver valley sequence",
        "chorus violet harbor sequence",
        "chorus indigo forest sequence",
        "chorus golden ocean sequence",
        "chorus crimson meadow sequence",
        "middle bridge emerald pattern",
        "middle bridge winter pattern",
        "middle bridge marble pattern",
        "chorus amber rhythm sequence",
        "chorus copper river sequence",
        "chorus silver valley sequence",
        "chorus violet harbor sequence",
        "chorus indigo forest sequence",
        "chorus golden ocean sequence",
        "chorus crimson meadow sequence",
        "final closing velvet signal",
        "final closing crystal signal",
        "final closing cedar signal",
    ];
    let raw = lines
        .iter()
        .enumerate()
        .map(|(i, t)| format!("[{:02}:{:02}.00] {t}", i * 4 / 60, i * 4 % 60))
        .collect::<Vec<_>>()
        .join("\n");
    let mut parsed = parse_lrc_full(&raw, 96.0).lines;
    for (i, line) in parsed.iter_mut().enumerate() {
        line.secondary = Some(format!("translation occurrence {i}"));
    }
    parsed
}

#[test]
fn long_loop_recovers_all_observed_cycles_and_ambiguous_internal_chorus() {
    let lines = source_for_long_loop();
    let cycles = 8;
    let period = 100.0; // independent of source duration
    let phase = 7.0;
    let mut cues = vec![make_cue(0.0, 3.0, "unrelated introductory speech sample")];
    for cycle in 0..cycles {
        for l in &lines {
            cues.push(make_cue(
                phase + cycle as f64 * period + l.start_time,
                3.0,
                &l.text,
            ));
        }
    }
    cues.push(make_cue(
        phase + cycles as f64 * period + 27.0,
        3.0,
        &lines[6].text,
    ));
    let prep = PreparedCcIndex::build(&cues).unwrap();
    assert!(align_synced_to_cc_prepared(&lines, &cues, &prep, false).is_none());
    let h = hybrid_cc(&lines, &cues, &prep, false).unwrap();
    assert_eq!(h.synced.lines.len(), cues.len());
    for (i, l) in h.synced.lines[1..1 + cycles * lines.len()]
        .iter()
        .enumerate()
    {
        let expected = &lines[i % lines.len()];
        assert_eq!(l.text, expected.text, "cycle line {i}");
        assert_eq!(l.secondary, expected.secondary, "cycle line {i}");
        assert_eq!(h.sources[i + 1], LineTimingSource::Cue, "cycle line {i}");
        assert!((l.start_time - cues[i + 1].start_ms / 1000.).abs() < 0.00501);
    }
    assert_eq!(h.sources[0], LineTimingSource::Fallback);
    assert_eq!(*h.sources.last().unwrap(), LineTimingSource::Fallback);
    assert!(h.info.time_map.is_identity());
    let end = cues.last().unwrap().start_ms / 1000. + 4.;
    let exported = crate::lrc::export_warped_lrc(
        &h.synced.lines,
        &h.synced.bubbles,
        &h.info.time_map,
        Some(end),
    )
    .unwrap();
    let rt = parse_lrc_full(&exported, end);
    assert_eq!(rt.lines.len(), h.synced.lines.len());
    for (actual, expected) in rt.lines.iter().zip(&h.synced.lines) {
        assert_eq!(actual.text, expected.text);
        assert_eq!(actual.secondary, expected.secondary);
        assert!((actual.start_time - expected.start_time).abs() <= 0.011);
    }
    // Rebuilding from the same observed CC after restart does not reset phase or invent a cycle.
    let restarted = hybrid_cc(
        &lines,
        &cues,
        &PreparedCcIndex::build(&cues).unwrap(),
        false,
    )
    .unwrap();
    assert_eq!(restarted.sources, h.sources);
    assert_eq!(
        restarted
            .synced
            .lines
            .iter()
            .map(|l| l.start_time)
            .collect::<Vec<_>>(),
        h.synced
            .lines
            .iter()
            .map(|l| l.start_time)
            .collect::<Vec<_>>()
    );
}

#[test]
fn long_gap_with_missing_distinctive_line_still_cannot_verify() {
    let raw = "[00:10.00] golden river flows quietly tonight\n[00:16.00] silver lantern hanging above roof\n[00:22.00] crystal raindrop falling over stone\n[00:30.00] missing distinctive verse amber valley\n[00:48.00] autumn breeze carries distant voice\n[00:54.00] morning sunlight wakes sleepy street\n[01:00.00] velvet shadows walking beside bridge";
    let lines = parse_lrc_full(raw, 70.0).lines;
    let cues = lines
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != 3)
        .map(|(_, l)| make_cue(l.start_time, 3.0, &l.text))
        .collect::<Vec<_>>();
    assert!(align_synced_to_cc(&lines, &cues, false).is_none());
}

#[test]
fn repeat_guard_counts_disjoint_occurrences_and_keeps_meaningful_words() {
    let lines = source_for_long_loop();
    let mut cues: Vec<_> = lines
        .iter()
        .map(|l| make_cue(l.start_time, 3.0, &l.text))
        .collect();
    let extra = |cues: &[YoutubeCaptionCue]| {
        let prep = PreparedCcIndex::build(cues).unwrap();
        let bounds = cue_token_bounds(&prep.tokens, cues.len());
        repeats::has_extra_occurrence(&lines, &prep.tokens, &bounds)
    };
    assert!(!extra(&cues));
    // Two existing chorus occurrences are legitimate. An extra three-line
    // block differing in an actual word must not be counted as the same block.
    for (i, l) in lines[3..6].iter().enumerate() {
        cues.push(make_cue(
            100. + i as f64 * 4.,
            3.,
            &format!("{} winter", l.text),
        ));
    }
    assert!(!extra(&cues));
    // The same three lines with a harmless vocal interjection really do prove
    // an extra occurrence; the single-pass map must not be verified.
    for (i, l) in lines[3..6].iter().enumerate() {
        cues[lines.len() + i].text = format!("{} yeah", l.text);
    }
    assert!(extra(&cues));
    assert!(align_synced_to_cc(&lines, &cues, false).is_none());
}
