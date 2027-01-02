//! Advisory comparison only. Never feeds a correction to MediaClock or the lyric map.
use crate::clock::LyricTimeMap;
use crate::dsp_sync::VocalFrame;
const N: usize = 600;
const R: usize = 75;
pub struct AlignmentMonitor {
    data: [f32; N],
    cursor: usize,
    next: Option<f64>,
    last: f64,
    count: u8,
    pub blocked: bool,
}
impl Default for AlignmentMonitor {
    fn default() -> Self {
        Self {
            data: [0.; N],
            cursor: 0,
            next: None,
            last: 0.,
            count: 0,
            blocked: false,
        }
    }
}
impl AlignmentMonitor {
    pub fn push(&mut self, f: VocalFrame, map: &LyricTimeMap, spans: &[(f64, f64)]) -> Option<f64> {
        if self.blocked || spans.is_empty() || !f.media_t.is_finite() || !f.vocal_prob.is_finite() {
            return None;
        }
        // Ignore muted/silent capture frames without advancing the ring buffer.
        // Leaving `self.next` at the last audible timestamp ensures a mute gap > 0.5s
        // cleanly resets the ring buffer on unmute rather than stitching discontinuous audio.
        if !f.is_audible_audio {
            return None;
        }
        if self.next.is_some_and(|t| (t - f.media_t).abs() > 0.5) {
            *self = Self::default();
        }
        let mut next = self.next.unwrap_or(f.media_t);
        let mut warning = None;
        while next <= f.media_t + 0.0001 {
            self.data[self.cursor % N] = f.vocal_prob.clamp(0., 1.);
            self.cursor += 1;
            if self.cursor >= N && self.cursor.is_multiple_of(100) {
                let offset = self.estimate(next, map, spans);
                if let Some(delta) = offset.filter(|x| x.abs() >= 0.8) {
                    self.count = if (delta - self.last).abs() <= 0.201 {
                        self.count + 1
                    } else {
                        1
                    };
                    self.last = delta;
                    if self.count >= 3 {
                        self.blocked = true;
                        warning = Some(delta);
                    }
                } else {
                    self.count = 0;
                }
            }
            next += 0.02;
        }
        self.next = Some(next);
        warning
    }
    fn estimate(&self, t: f64, map: &LyricTimeMap, spans: &[(f64, f64)]) -> Option<f64> {
        if self.data.iter().filter(|x| **x >= 0.5).count() < 100 {
            return None;
        }
        let mean = self.data.iter().sum::<f32>() / N as f32;
        let signal: [f32; N] = std::array::from_fn(|i| self.data[(self.cursor + i) % N] - mean);
        let var = signal.iter().map(|x| x * x).sum::<f32>();
        if var < 3. {
            return None;
        }
        // Prefix-max end times handle arbitrary overlapping duet / backing-vocal spans in O(log M).
        let mut ordered: Vec<(f64, f64)> = spans
            .iter()
            .copied()
            .filter(|(a, b)| a.is_finite() && b.is_finite() && b > a)
            .collect();
        if ordered.is_empty() {
            return None;
        }
        ordered.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut prefix_max_end = Vec::with_capacity(ordered.len());
        let mut running_end = f64::NEG_INFINITY;
        for &(_, end) in &ordered {
            running_end = running_end.max(end);
            prefix_max_end.push(running_end);
        }
        let mask: [bool; N + 4 * R] = std::array::from_fn(|i| {
            let media = t + (i as f64 - (N - 1 + 2 * R) as f64) * 0.02;
            let lyric = map.media_to_lyric_unclamped(media);
            let j = ordered.partition_point(|s| s.0 <= lyric);
            j > 0 && lyric < prefix_max_end[j - 1]
        });
        let mut scores = [0f32; 2 * R + 1];
        for (i, score) in scores.iter_mut().enumerate() {
            let mut dot = 0.;
            let mut count = 0.;
            for (v, on) in signal.iter().zip(&mask[2 * i..]) {
                if *on {
                    dot += v;
                    count += 1.;
                }
            }
            let scale = count * (1. - count / N as f32);
            if scale > 5. {
                *score = dot / (scale * var).sqrt();
            }
        }
        let (p, best) = scores
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))?;
        // Adjacent samples describe the same peak. Compare against independent alternatives.
        let other = scores
            .iter()
            .enumerate()
            .filter(|(i, _)| p.abs_diff(*i) > 10)
            .map(|(_, s)| *s)
            .fold(0., f32::max);
        (*best >= 0.55 && *best - other >= 0.10).then_some((p as f64 - R as f64) * 0.04)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn requires_three_consistent_windows_and_never_changes_map() {
        let spans = [
            (1., 2.1),
            (3., 4.7),
            (6., 7.2),
            (8., 9.4),
            (11., 11.9),
            (13., 15.),
            (16., 16.6),
        ];
        let map = LyricTimeMap::default();
        for delay in [0., 1.6, -1.2] {
            let mut m = AlignmentMonitor::default();
            let mut result = None;
            for i in 0..900 {
                let t = i as f64 / 50.;
                let on = spans.iter().any(|(a, b)| *a <= t - delay && t - delay < *b);
                let f = VocalFrame {
                    media_t: t,
                    vocal_prob: if on { 0.95 } else { 0.05 },
                    is_audible_audio: true,
                    ..Default::default()
                };
                if let Some(w) = m.push(f, &map, &spans) {
                    assert!(i >= 799);
                    result = Some(w);
                }
            }
            if delay == 0. {
                assert_eq!(result, None);
            } else {
                assert!((result.unwrap() + delay).abs() < 0.06);
            }
            assert!(map.is_identity());
        }
    }
    #[test]
    fn silence_constant_vocal_and_seek_are_inconclusive() {
        let mut m = AlignmentMonitor::default();
        for i in 0..2200 {
            let f = VocalFrame {
                media_t: i as f64 / 50. + if i >= 1800 { 30. } else { 0. },
                vocal_prob: 1.,
                is_audible_audio: i > 900,
                ..Default::default()
            };
            assert!(m.push(f, &LyricTimeMap::default(), &[(0., 5.)]).is_none());
        }
        assert!(m.cursor < N);
    }
}
