use super::*;

#[test]
fn ttml_nested_break_punctuation_and_gap() {
    let s = parse_ttml_full(
        r#"<tt><body><div><p begin="1s" end="2s">&#x266a;</p><p begin="3s" end="5s"><span><span begin="3s" end="3.5s">Alpha</span>,<br/><span begin="4s" end="4.6s">bravo</span>!</span></p></div></body></tt>"#,
    );
    assert_eq!(s.lines.len(), 1);
    assert_eq!(s.lines[0].text, "Alpha, bravo!");
    assert_eq!(s.bubbles.len(), 2);
    assert_eq!(s.bubbles[1].start_time, 4.0);
    assert_roundtrip(&s);
}

#[test]
fn milestone2_review_timed_ttml_wrapper_preserves_child_onsets() {
    let s = parse_ttml_full(
        r#"<tt><body><div><p begin="3s" end="6s"><span begin="3s" end="6s"><span begin="3s" end="3.5s">Alpha </span><span begin="5s" end="5.5s">bravo</span></span></p></div></body></tt>"#,
    );
    assert_eq!(words(&s), ["Alpha", "bravo"]);
    assert!(
        (s.bubbles[1].start_time - 5.0).abs() < 0.00501,
        "authored inner onset 5.0, parsed {}",
        s.bubbles[1].start_time
    );
    assert!((s.bubbles[0].end_time - 3.5).abs() < 0.00501);
    assert!((s.bubbles[1].end_time - 5.5).abs() < 0.00501);
    assert_roundtrip(&s);
}

#[test]
fn milestone2_review_ttml_timed_wrapper_nested_roles_and_punctuation() {
    let raw = r#"<tt xmlns:ttm="http://www.w3.org/ns/ttml#metadata"><body><div><p begin="3s" end="6s"><span begin="3s" end="6s"><span><span begin="3s" end="3.5s">Alpha<span ttm:role="x-translation" xml:lang="en">Synthetic translation</span></span>,<br/><span ttm:role="x-bg"><span begin="4s" end="4.5s">Hidden background</span></span><span begin="5s" end="5.5s">bravo</span>!</span></span></p></div></body></tt>"#;
    let s = parse_ttml_full(raw);
    assert_eq!(s.lines.len(), 1);
    assert_eq!(s.lines[0].text, "Alpha, bravo!");
    assert_eq!(
        s.lines[0].secondary.as_deref(),
        Some("Synthetic translation")
    );
    assert_eq!(
        extract_ttml_primary_lines(raw).unwrap(),
        vec!["Alpha, bravo!"]
    );
    assert_eq!(s.bubbles.len(), 2);
    assert_eq!(s.bubbles[1].start_time, 5.0);
    assert_roundtrip(&s);
}

#[test]
fn milestone2_review_ttml_parent_timing_survives_secondary_only_timed_children() {
    let s = parse_ttml_full(
        r#"<tt xmlns:ttm="http://www.w3.org/ns/ttml#metadata"><body><div><p begin="2s" end="4s"><span begin="2.3s" end="3.6s"><span>Alpha</span><span ttm:role="x-bg" begin="2.5s" end="3s">Background</span><span ttm:role="x-roman" begin="2s" end="4s">Synthetic secondary</span></span></p></div></body></tt>"#,
    );
    assert_eq!(words(&s), ["Alpha"]);
    assert_eq!(s.lines[0].text, "Alpha");
    assert_eq!(s.lines[0].secondary.as_deref(), Some("Synthetic secondary"));
    assert_eq!(s.bubbles[0].start_time, 2.3);
    assert_eq!(s.bubbles[0].end_time, 3.6);
    assert_roundtrip(&s);
}
