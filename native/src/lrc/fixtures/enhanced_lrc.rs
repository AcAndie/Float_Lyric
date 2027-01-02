use super::*;

#[test]
fn prefix_and_explicit_end() {
    let s = parse_lrc_full("[00:10.00] Alpha <00:10.50>bravo <00:11.00>charlie<00:11.70>", 30.0);
    assert_eq!(words(&s), ["Alpha", "bravo", "charlie"]);
    assert!((s.bubbles[0].start_time - 10.0).abs() < 0.001);
    assert!((s.bubbles[2].end_time - 11.7).abs() < 0.001);
    assert!((s.lines[0].end_time - 11.7).abs() < 0.001);
    assert_roundtrip(&s);
}

#[test]
fn positive_offset_does_not_merge_unrelated_lines() {
    let raw = "[offset:+6000]\n[00:01.00] Alpha\n[00:01.02] First\n[00:03.00] Bravo\n[00:05.00] Charlie";
    let lines = parse_lrc_lines(raw);
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[0].secondary.as_deref(), Some("First"));
    assert!(lines.iter().all(|l| l.start_time == 0.0));
    assert_eq!(lines[2].primary, "Charlie");
    let s = parse_lrc_full(raw, 30.0);
    assert_roundtrip(&s);
}

#[test]
fn negative_offset_and_single_word_roundtrip() {
    let s = parse_lrc_full("[offset:-500]\n[00:01.00]<00:01.20>Alpha<00:01.90>", 30.0);
    assert_eq!(s.lines[0].start_time, 1.5);
    assert_eq!(s.bubbles[0].start_time, 1.7);
    assert_roundtrip(&s);
}

#[test]
fn cjk_and_punctuation_roundtrip() {
    let s = parse_lrc_full("[00:10.00] \u{9752}\u{8272}\u{98a8}\u{666f}\u{660e}\u{4eae}\u{661f}\n[00:20.00] \"Alpha\" bravo! <3", 30.0);
    assert_roundtrip(&s);
}

#[test]
fn rapid_authored_word_timestamps_roundtrip() {
    let s = parse_lrc_full("[00:01.00]<00:01.00>Alpha <00:01.02>bravo<00:01.04>", 30.0);
    assert!((s.bubbles[1].start_time - 1.02).abs() < 0.001);
    assert!((s.bubbles[1].end_time - 1.04).abs() < 0.001);
    assert_roundtrip(&s);
}

#[test]
fn instrumental_row_cannot_hide_vocal_row_at_same_time() {
    let s = parse_lrc_full("[00:01.00] \u{266a}\n[00:01.00] Alpha", 30.0);
    assert_eq!(words(&s), ["Alpha"]);
    assert_eq!(s.lines.len(), 1);
    assert_roundtrip(&s);
}
