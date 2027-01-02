//! Verification runs on the final, executable clock mapping, not the fitted clusters.
use crate::clock::LyricTimeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlignmentQuality {
    Verified,
    Partial,
    Ambiguous,
    Rejected,
}

#[derive(Debug, Clone)]
pub struct AlignmentDiagnostics {
    pub quality: AlignmentQuality,
    pub coverage: f64,
    pub median: Option<f64>,
    pub p90: Option<f64>,
    pub max_error: Option<f64>,
    pub gap: f64,
    pub jump: f64,
    pub reason: &'static str,
}

#[derive(Clone, Copy)]
pub struct Evidence {
    pub media: f64,
    pub lyric: f64,
    /// Rank among distinctive source rows, not raw line index.
    pub index: usize,
}

pub fn validate(
    map: &LyricTimeMap,
    points: &[Evidence],
    distinctive: usize,
    bounds: (f64, f64),
    cuts: &[f64],
) -> AlignmentDiagnostics {
    use AlignmentQuality::*;
    let mut d = AlignmentDiagnostics {
        quality: Rejected,
        coverage: points.len() as f64 / distinctive.max(1) as f64,
        median: None,
        p90: None,
        max_error: None,
        gap: 0.,
        jump: 0.,
        reason: "invalid_geometry",
    };
    if !map.lyric_rate.is_finite()
        || !(0.55..=1.85).contains(&map.lyric_rate)
        || map.anchors.iter().any(|a| {
            !a.media_sec.is_finite()
                || !a.lyric_sec.is_finite()
                || !(0.0..=86400.).contains(&a.media_sec)
                || a.lyric_sec < 0.
        })
        || map
            .anchors
            .windows(2)
            .any(|w| w[0].media_sec >= w[1].media_sec || w[0].lyric_sec > w[1].lyric_sec)
    {
        return d;
    }
    let at = |t: f64| map.media_to_lyric_unclamped(t);
    let mut unsupported = 0f64;
    for a in &map.anchors {
        let t = a.media_sec;
        let left = at(t - 0.001);
        let right = at(t + 0.001);
        let natural = left - at(t - 0.002) + at(t + 0.002) - right;
        let jump = right - left - natural;
        if !jump.is_finite() || jump < -0.01 {
            return d;
        }
        d.jump = d.jump.max(jump);
        if !cuts.iter().any(|v| (v - t).abs() < 0.001) {
            unsupported = unsupported.max(jump);
        }
    }
    let mut hole = false;
    for w in points.windows(2) {
        let (a, b) = (w[0], w[1]);
        if b.media <= a.media || b.index <= a.index || b.lyric < a.lyric {
            return d;
        }
        let span = b.media - a.media;
        d.gap = d.gap.max(span);
        let at_supported_cut = map.lyric_to_media_near(b.lyric, b.media).is_some_and(|onset| {
            cuts.iter().any(|cut| (onset - cut).abs() < 0.001)
        });
        if span > 20. && b.index > a.index + 1 && !at_supported_cut {
            hole = true;
        }
    }
    if unsupported > 1.5 {
        d.reason = "unsupported_structural_jump";
        return d;
    }
    if points.is_empty() {
        d.quality = Ambiguous;
        d.reason = "no_evidence";
        return d;
    }
    let first = points[0];
    let last = points[points.len() - 1];
    if points
        .iter()
        .any(|p| !(0.0..=86400.).contains(&p.media) || !p.lyric.is_finite())
    {
        return d;
    }
    let mut t = first.media;
    while t < last.media {
        let next = at(t + 0.25);
        if !next.is_finite() || next + 0.001 < at(t) {
            return d;
        }
        t += 0.25;
    }
    let mut errors: Vec<_> = points
        .iter()
        .map(|p| {
            let slope = (at(p.media + 0.01) - at(p.media)) / 0.01;
            let rate = if (0.55..=1.85).contains(&slope) {
                slope
            } else {
                map.lyric_rate
            };
            let forward = (map.media_to_lyric(p.media) - p.lyric).abs() / rate;
            forward.max(map.lyric_to_media_near(p.lyric, p.media).map_or(f64::INFINITY, |m| (m - p.media).abs()))
        })
        .collect();
    errors.sort_unstable_by(f64::total_cmp);
    let n = errors.len();
    let median = (errors[(n - 1) / 2] + errors[n / 2]) * 0.5;
    let p90 = errors[(9 * n).div_ceil(10) - 1];
    d.median = Some(median);
    d.p90 = Some(p90);
    d.max_error = errors.last().copied();
    let duration = (bounds.1 - bounds.0).max(0.);
    let extreme = !(0.85..=1.20).contains(&map.lyric_rate);
    let short = (3..=4).contains(&distinctive)
        && n == distinctive
        && map.anchors.len() <= 1
        && map.lyric_rate == 1.
        && errors[n - 1] <= 0.60
        && median <= 0.25;
    let edge = (first.lyric - bounds.0).max(bounds.1 - last.lyric) / map.lyric_rate > 8.
        && (map.lyric_rate != 1. || map.anchors.len() > 1 || n + 1 < distinctive);
    let slow_support = extreme && (p90 > 0.65 || last.lyric - first.lyric < duration * 0.6);
    (d.quality, d.reason) = if n < 3 || d.coverage < 0.40 || median > 0.65 || p90 > 1.5 {
        (Rejected, "insufficient_fit")
    } else if hole || edge {
        (Partial, "unsupported_span")
    } else if slow_support {
        (Partial, "tempo_uncertain")
    } else if (short || n >= 5)
        && d.coverage >= 0.70
        && median <= 0.30
        && p90 <= 0.80
        && unsupported <= 0.35
        && errors[n - 1] <= 1.5
    {
        (Verified, "verified")
    } else {
        (Partial, "local_uncertainty")
    };
    d
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_real_remix_jump() {
        let m = crate::clock::remix_regression_map();
        let p: Vec<_> = m
            .anchors
            .iter()
            .enumerate()
            .map(|(index, a)| Evidence {
                index,
                media: a.media_sec,
                lyric: a.lyric_sec,
            })
            .collect();
        let d = validate(&m, &p, 57, (11.8, 339.), &[]);
        assert_eq!(d.quality, AlignmentQuality::Rejected);
        assert_eq!(d.reason, "unsupported_structural_jump");
        assert!((d.jump - 10.36).abs() < 0.01);
        assert!((d.gap - 78.632).abs() < 0.01);
    }
    #[test]
    fn uniform_tempos_and_sparse_evidence() {
        for rate in [0.8, 1., 1.15, 1.6, 1.694] {
            let map = LyricTimeMap {
                lyric_rate: rate,
                ..Default::default()
            };
            let mut p: Vec<_> = (0..7)
                .map(|index| Evidence {
                    index,
                    media: index as f64 * 5.,
                    lyric: index as f64 * 5. * rate,
                })
                .collect();
            let bounds = (0., 30. * rate);
            assert_eq!(
                validate(&map, &p, 7, bounds, &[]).quality,
                AlignmentQuality::Verified
            );
            assert_eq!(
                validate(&map, &p[..2], 7, bounds, &[]).quality,
                AlignmentQuality::Rejected
            );
            p[6].media += 4.;
            assert_ne!(
                validate(&map, &p, 7, bounds, &[]).quality,
                AlignmentQuality::Verified
            );
        }
    }
}
