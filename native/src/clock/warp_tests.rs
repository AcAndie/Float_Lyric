use super::*;

fn map(rate: f64, offset_ms: i32, anchors: &[(f64, f64)]) -> LyricTimeMap {
    LyricTimeMap {
        lyric_rate: rate,
        offset_ms,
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

fn near(actual: f64, expected: f64) {
    assert!((actual - expected).abs() < 1e-7, "{actual} vs {expected}");
}

#[test]
fn local_edges_are_exact_and_independent_of_global_rate() {
    for rate in [0.55, 0.58, 1.75, 1.85] {
        let m = map(
            1.0,
            2000,
            &[
                (10.0, 25.0),
                (30.0, 25.0 + 20.0 * rate),
                (50.0, 25.0 + 40.0 * rate),
            ],
        );
        for t in [0.0, 9.999, 10.0, 29.999, 30.0, 49.999, 50.0] {
            let lyric = 27.0 + (t - 10.0) * rate;
            near(m.media_to_lyric(t), lyric);
            near(m.lyric_to_media(lyric).unwrap(), t);
        }
        near(m.media_to_lyric(60.0), 37.0 + 40.0 * rate);
        let mut calibrated = LyricTimeMap::default();
        calibrated.add_or_update_anchor(10.0, 25.0);
        near(
            calibrated
                .add_or_update_anchor(30.0, 25.0 + 20.0 * rate)
                .unwrap(),
            rate,
        );
    }
}

#[test]
fn multiple_occurrences_use_context_and_cut_has_no_inverse() {
    let m = map(
        1.0,
        0,
        &[
            (10.0, 10.0),
            (50.0, 50.0),
            (60.0, 20.0),
            (90.0, 50.0),
            (95.0, 90.0),
        ],
    );
    near(m.lyric_to_media(25.0).unwrap(), 25.0);
    near(m.lyric_to_media_near(25.0, 66.0).unwrap(), 65.0);
    near(m.lyric_to_media_near(50.0, 88.0).unwrap(), 90.0);
    near(m.lyric_to_media(90.0).unwrap(), 95.0);
    assert_eq!(m.lyric_to_media(70.0), None);
    assert_eq!(m.lyric_to_media_near(70.0, 94.0), None);
    for t in [
        10.0, 25.0, 50.0, 55.0, 59.0, 60.0, 65.0, 90.0, 94.0, 95.0, 105.0,
    ] {
        near(m.lyric_to_media_near(m.media_to_lyric(t), t).unwrap(), t);
    }
}

#[test]
fn hold_is_not_a_vocal_occurrence_and_exact_resume_uses_next_run() {
    let m = map(1.0, 0, &[(10.0, 10.0), (40.0, 40.0), (75.0, 44.0)]);
    near(m.media_to_lyric(60.0), 43.92);
    assert_eq!(m.lyric_to_media(43.95), None);
    near(m.lyric_to_media(44.0).unwrap(), 75.0);

    let equal = map(1.0, 0, &[(40.0, 40.0), (50.0, 40.0)]);
    near(equal.media_to_lyric(45.0), 40.0);
    near(equal.lyric_to_media(40.0).unwrap(), 50.0);
}

#[test]
fn malformed_map_cannot_be_inverted_or_exported() {
    let m = map(1.0, 0, &[(10.0, 10.0), (10.0, 20.0)]);
    assert!(m.playback_runs().is_none());
    assert_eq!(m.lyric_to_media(10.0), None);
    assert_eq!(LyricTimeMap::default().lyric_to_media(f64::NAN), None);
    assert_eq!(map(1.0, 5000, &[]).lyric_to_media(1.0), None);
}
