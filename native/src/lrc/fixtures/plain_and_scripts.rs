use super::*;

#[test]
fn dense_plain_fits_duration_and_roundtrips() {
    let s = parse_plain_lyrics_full(&"word ".repeat(300), 20.0);
    assert_eq!(s.bubbles.len(), 300);
    assert!(s.bubbles.windows(2).all(|w| w[0].start_time < w[1].start_time && w[0].end_time <= w[1].start_time + 1e-8));
    assert!(s.bubbles.last().unwrap().end_time <= 20.0);
    assert_roundtrip(&s);
}

#[test]
fn script_marks_preserve_display_and_match() {
    use crate::align::align_tokens;
    let thai = "\u{0e44}\u{0e21}\u{0e48}\u{0e43}\u{0e0a}\u{0e48}";
    let hebrew = "\u{05e9}\u{05b8}\u{05dc}\u{05d5}\u{05b9}\u{05dd}";
    let arabic = "\u{0633}\u{064e}\u{0644}\u{064e}\u{0627}\u{0645}\u{064c}";
    assert_eq!(align_tokens(thai).len(), 1);
    assert_eq!(align_tokens(hebrew), align_tokens("\u{05e9}\u{05dc}\u{05d5}\u{05dd}"));
    assert_eq!(align_tokens(arabic), align_tokens("\u{0633}\u{0644}\u{0627}\u{0645}"));
    let s = parse_lrc_full(&format!("[00:01.00] {thai}\n[00:05.00] {hebrew}\n[00:10.00] {arabic}"), 30.0);
    assert_eq!(s.lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(), [thai, hebrew, arabic]);
    assert_roundtrip(&s);
}

#[test]
fn very_dense_plain_does_not_exceed_duration() {
    let s = parse_plain_lyrics_full(&"token ".repeat(600), 20.0);
    assert_eq!(s.bubbles.len(), 600);
    assert!(s.bubbles.windows(2).all(|w| w[0].start_time < w[1].start_time && w[0].end_time <= w[1].start_time + 1e-8));
    assert!(s.bubbles.last().unwrap().end_time <= 20.0);
    assert_roundtrip(&s);
}
