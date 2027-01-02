use super::*;

#[test]
fn cc_instrumental_and_timed_segments() {
    let s = parse_youtube_captions_full(&[
        YoutubeCaptionCue { start_ms: 1000., duration_ms: 1000., text: "\u{266a}".into(), segs: vec![YoutubeCaptionSeg {text:"\u{266a}".into(), offset_ms:0.}, YoutubeCaptionSeg {text:"\u{266b}".into(), offset_ms:300.}] },
        YoutubeCaptionCue { start_ms:3000.,duration_ms:2000.,text:"Alpha bravo".into(),segs:vec![YoutubeCaptionSeg{text:"Alpha".into(),offset_ms:0.},YoutubeCaptionSeg{text:"bravo".into(),offset_ms:1000.}] },
    ]);
    assert_no_orphan(&s);
}
