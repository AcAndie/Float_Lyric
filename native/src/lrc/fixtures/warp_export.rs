use super::*;
use crate::clock::TimeAnchor;

fn map(anchors: &[(f64, f64)]) -> LyricTimeMap {
    LyricTimeMap {
        anchors: anchors
            .iter()
            .map(|&(media_sec, lyric_sec)| TimeAnchor {
                media_sec,
                lyric_sec,
            })
            .collect(),
        ..Default::default()
    }
}

fn export(
    raw: &str,
    m: &LyricTimeMap,
    duration: Option<f64>,
) -> Result<SyncedLyrics, WarpExportError> {
    let s = parse_lrc_full(raw, 120.0);
    let out = export_warped_lrc(&s.lines, &s.bubbles, m, duration)?;
    Ok(parse_lrc_full(&out, 120.0))
}

#[test]
fn repeated_lines_keep_secondary_word_offsets_and_playback_order() {
    let m = map(&[
        (0.0, 0.0),
        (20.0, 20.0),
        (25.0, 10.0),
        (35.0, 20.0),
        (40.0, 40.0),
    ]);
    let raw = "[00:05.00]<00:05.00>Intro<00:06.00>\n\
        [00:10.00]<00:10.00>Chorus <00:10.50>first<00:11.00>\n\
        [00:10.00] Translation\n\
        [00:15.00]<00:15.00>Chorus second<00:16.00>\n\
        [00:20.00]<00:20.00>Bridge<00:21.00>\n\
        [00:30.00]<00:30.00>Skipped<00:31.00>\n\
        [00:40.00]<00:40.00>Outro<00:41.00>\n\
        [00:50.00]<00:50.00>Beyond duration<00:51.00>";
    let s = export(raw, &m, Some(43.0)).unwrap();
    assert_eq!(
        s.lines
            .iter()
            .map(|l| (l.text.as_str(), l.start_time))
            .collect::<Vec<_>>(),
        [
            ("Intro", 5.0),
            ("Chorus first", 10.0),
            ("Chorus second", 15.0),
            ("Bridge", 20.0),
            ("Chorus first", 25.0),
            ("Chorus second", 30.0),
            ("Bridge", 35.0),
            ("Outro", 40.0)
        ]
    );
    assert_eq!(s.lines[1].secondary.as_deref(), Some("Translation"));
    assert_eq!(s.lines[4].secondary.as_deref(), Some("Translation"));
    let a = &s.bubbles[s.lines[1].word_start_idx..s.lines[1].word_end_idx];
    let b = &s.bubbles[s.lines[4].word_start_idx..s.lines[4].word_end_idx];
    for (a, b) in a.iter().zip(b) {
        assert_eq!(a.text, b.text);
        assert!((b.start_time - a.start_time - 15.0).abs() < 0.00501);
        assert!((b.end_time - a.end_time - 15.0).abs() < 0.00501);
    }
}

#[test]
fn continuous_tempo_boundary_keeps_word_onsets_and_ends() {
    let m = map(&[(0.0, 0.0), (10.0, 10.0), (20.0, 25.0)]);
    let raw = "[00:08.00]<00:08.00>Alpha <00:09.50>bravo<00:13.00>";
    let s = export(raw, &m, None).unwrap();
    assert_eq!(words(&s), ["Alpha", "bravo"]);
    assert!((s.bubbles[1].start_time - 9.5).abs() < 0.00501);
    assert!((s.bubbles[1].end_time - 12.0).abs() < 0.00501);
}

#[test]
fn cut_boundary_is_half_open_and_unrepresentable_partial_line_is_refused() {
    let m = map(&[(40.0, 40.0), (50.0, 80.0)]);
    let raw = "[00:49.00]<00:49.00>Before<00:50.00>\n\
        [00:55.00]<00:55.00>Skipped<00:56.00>\n\
        [01:20.00]<01:20.00>After<01:21.00>";
    let s = export(raw, &m, None).unwrap();
    assert_eq!(
        s.lines
            .iter()
            .map(|l| (l.text.as_str(), l.start_time))
            .collect::<Vec<_>>(),
        [("Before", 49.0), ("After", 50.0)]
    );
    assert_eq!(s.bubbles[0].end_time, 50.0);
    assert_eq!(
        export(
            "[00:49.00]<00:49.00>Alpha <00:50.10>bravo<00:51.00>",
            &m,
            None
        )
        .unwrap_err(),
        WarpExportError::Boundary
    );
    assert_eq!(
        export(
            "[01:19.00]<01:19.00>Alpha <01:20.20>bravo<01:21.00>",
            &m,
            None
        )
        .unwrap_err(),
        WarpExportError::Boundary
    );
    assert_eq!(
        export("[00:55.00]<00:55.00>Skipped<00:56.00>", &m, None).unwrap_err(),
        WarpExportError::NoPlayableLines
    );
}

#[test]
fn drop_and_equal_anchor_hold_do_not_duplicate_the_resumed_line() {
    let raw = "[00:42.00]<00:42.00>Before<00:43.00>\n[00:44.00]<00:44.00>After<00:45.00>";
    let m = map(&[(10.0, 10.0), (40.0, 40.0), (75.0, 44.0)]);
    let s = export(raw, &m, None).unwrap();
    assert_eq!(
        s.lines.iter().map(|l| l.start_time).collect::<Vec<_>>(),
        [42.0, 75.0]
    );
    let mut equal = map(&[(44.0, 44.0), (75.0, 44.0)]);
    assert_eq!(
        export(raw, &equal, None).unwrap_err(),
        WarpExportError::AmbiguousHold
    );
    equal.set_auto_synced(crate::clock::AutoSyncSource::AudioDsp);
    let s = export(raw, &equal, None).unwrap();
    assert_eq!(
        s.lines.iter().map(|l| l.start_time).collect::<Vec<_>>(),
        [42.0, 75.0]
    );
}

#[test]
fn invalid_map_and_duration_boundary_fail_without_output() {
    let raw = "[00:08.00]<00:08.00>Alpha <00:09.50>bravo<00:11.00>";
    assert_eq!(
        export(raw, &map(&[(10.0, 10.0), (10.0, 20.0)]), None).unwrap_err(),
        WarpExportError::InvalidMap
    );
    assert_eq!(
        export(raw, &LyricTimeMap::default(), Some(10.0)).unwrap_err(),
        WarpExportError::Boundary
    );
}
