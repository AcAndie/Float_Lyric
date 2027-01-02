//! Sampled lyric vocal-mask template.

use super::*;

pub(super) const TEMPLATE_BIN_SEC: f64 = 0.02; // 50 Hz
const TEMPLATE_RAMP_BINS: usize = 5; // 100ms soft edge ramp

#[derive(Debug, Clone)]
pub struct VocalMaskTemplate {
    bins: Vec<f32>,
    bin_sec: f64,
}

impl VocalMaskTemplate {
    pub fn from_lines(lines: &[SyncedLine], duration_sec: f64) -> Self {
        let max_end = lines
            .iter()
            .map(|l| l.end_time)
            .fold(0.0f64, f64::max)
            .max(if duration_sec.is_finite() {
                duration_sec.max(0.0)
            } else {
                0.0
            });
        let total_bins = (((max_end + 2.0) / TEMPLATE_BIN_SEC).ceil() as usize).clamp(1, 300_000);
        let mut bins = vec![0.0f32; total_bins];

        for line in lines {
            if !line.start_time.is_finite() || !line.end_time.is_finite() {
                continue;
            }
            let s = line.start_time.max(0.0);
            let e = line.end_time.max(s + 0.15);
            let s_bin = ((s / TEMPLATE_BIN_SEC).round() as usize).min(total_bins.saturating_sub(1));
            let e_bin = ((e / TEMPLATE_BIN_SEC).round() as usize).min(total_bins.saturating_sub(1));
            for (idx, slot) in bins.iter_mut().enumerate().take(e_bin + 1).skip(s_bin) {
                let from_start = idx - s_bin;
                let from_end = e_bin - idx;
                let ramp = if from_start < TEMPLATE_RAMP_BINS {
                    (from_start as f32 + 1.0) / (TEMPLATE_RAMP_BINS as f32)
                } else if from_end < TEMPLATE_RAMP_BINS {
                    (from_end as f32 + 1.0) / (TEMPLATE_RAMP_BINS as f32)
                } else {
                    1.0
                };
                if ramp > *slot {
                    *slot = ramp;
                }
            }
        }

        Self {
            bins,
            bin_sec: TEMPLATE_BIN_SEC,
        }
    }

    #[inline]
    pub fn sample_at(&self, lyric_t: f64) -> f32 {
        if !lyric_t.is_finite() || lyric_t < 0.0 || self.bins.is_empty() {
            return 0.0;
        }
        let f_idx = lyric_t / self.bin_sec;
        let idx = f_idx as usize;
        if idx >= self.bins.len() {
            return 0.0;
        }
        let frac = (f_idx - idx as f64) as f32;
        let v0 = self.bins[idx];
        let v1 = self.bins.get(idx + 1).copied().unwrap_or(0.0);
        v0 + (v1 - v0) * frac
    }

    #[inline]
    pub fn expects_vocal_at(&self, lyric_t: f64) -> bool {
        self.sample_at(lyric_t) >= 0.45
    }
}
