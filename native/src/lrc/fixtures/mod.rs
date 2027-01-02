mod enhanced_lrc;
mod yrc;
mod krc;
mod ttml;
mod youtube_cc;
mod plain_and_scripts;

use super::*;
use crate::clock::LyricTimeMap;

fn words(s: &SyncedLyrics) -> Vec<&str> {
    s.bubbles.iter().map(|b| b.text.as_str()).collect()
}

fn assert_roundtrip(s: &SyncedLyrics) {
    let exported = export_warped_lrc(&s.lines, &s.bubbles, &LyricTimeMap::default(), None).unwrap();
    let rt = parse_lrc_full(&exported, 60.0);
    assert_eq!(rt.lines.len(), s.lines.len());
    for (a, b) in s.lines.iter().zip(&rt.lines) {
        assert_eq!(a.text, b.text);
        assert_eq!(a.secondary, b.secondary);
        assert!((a.start_time - b.start_time).abs() <= 0.00501);
        assert!((a.end_time - b.end_time).abs() <= 0.00501, "line end {} vs {}", a.end_time, b.end_time);
    }
    assert_eq!(words(s), words(&rt));
    for (a, b) in s.bubbles.iter().zip(&rt.bubbles) {
        assert!((a.start_time - b.start_time).abs() <= 0.00501, "word start {} vs {}", a.start_time, b.start_time);
        assert!((a.end_time - b.end_time).abs() <= 0.00501, "word end {} vs {}", a.end_time, b.end_time);
    }
}

fn assert_no_orphan(s: &SyncedLyrics) {
    assert_eq!(s.lines.len(), 1);
    assert_eq!(words(s), ["Alpha", "bravo"]);
    assert_eq!(s.lines[0].word_start_idx, 0);
    assert_eq!(s.lines[0].word_end_idx, 2);
    assert_roundtrip(s);
}

mod warp_export;
