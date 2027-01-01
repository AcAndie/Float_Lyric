//! 100% pure-Rust, zero-AI Audio DSP Singing Voice Detection, Live Alignment & Pacing Engine.
//! Platform-independent (Win32-free) so every DSP component is deterministically unit-testable.

use crate::lrc::{LyricWordBubble, SyncedLine};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::f32::consts::TAU;
use std::path::{Path, PathBuf};

pub const DSP_FRAME_SIZE: usize = 2048;
pub const DSP_TARGET_HOP_HZ: f64 = 50.0;
pub const AUDIBLE_SILENCE_DBFS: f32 = -55.0;

const MOD_WINDOW_FRAMES: usize = 50; // 1.0s @ 50 Hz
const YIN_DECIM: usize = 4;
const YIN_BUF_LEN: usize = DSP_FRAME_SIZE / YIN_DECIM; // 512

#[derive(Debug, Clone, Copy, Default)]
pub struct VocalFrame {
    pub media_t: f64,
    pub is_audible_audio: bool,
    pub vocal_prob: f32,
    pub vocal_energy: f32,
    pub raw_vocal_prob: f32,
    pub vocal_rms: f32,
    pub f0_hz: Option<f32>,
    pub onset_flux: f32,
}

/// Pure-Rust in-place iterative radix-2 Cooley-Tukey FFT (`n` must be a power of two).
fn fft_in_place(buf: &mut [(f32, f32)]) {
    let n = buf.len();
    debug_assert!(n.is_power_of_two());

    // Bit-reversal permutation
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while (j & bit) != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            buf.swap(i, j);
        }
    }

    // Butterfly stages
    let mut len = 2usize;
    while len <= n {
        let half = len >> 1;
        let angle = -TAU / (len as f32);
        let (w_sin, w_cos) = angle.sin_cos();
        let mut i = 0usize;
        while i < n {
            let mut wr = 1.0f32;
            let mut wi = 0.0f32;
            for k in 0..half {
                let (ur, ui) = buf[i + k];
                let (vr, vi) = buf[i + k + half];
                let tr = vr * wr - vi * wi;
                let ti = vr * wi + vi * wr;
                buf[i + k] = (ur + tr, ui + ti);
                buf[i + k + half] = (ur - tr, ui - ti);
                let next_wr = wr * w_cos - wi * w_sin;
                wi = wr * w_sin + wi * w_cos;
                wr = next_wr;
            }
            i += len;
        }
        len <<= 1;
    }
}

pub struct VocalFrontEnd {
    speech_mode: bool,
    cmndf: [f32; YIN_BUF_LEN / 2 + 2],
    sample_rate: u32,
    hop_size: usize,
    silence_linear_rms: f32,
    hann: Vec<f32>,
    mid_ring: Vec<f32>,
    side_ring: Vec<f32>,
    ring_pos: usize,
    samples_since_hop: usize,
    total_samples_pushed: usize,
    fft_mid: Vec<(f32, f32)>,
    fft_side: Vec<(f32, f32)>,
    prev_masked_mag: Vec<f32>,
    cur_log_mag: Vec<f32>,
    yin_buf: Vec<f32>,
    mod_ring: [f32; MOD_WINDOW_FRAMES],
    mod_pos: usize,
    mod_filled: usize,
    noise_floor_rms: f32,
    peak_vocal_rms: f32,
    smoothed_prob: f32,
    smoothed_energy: f32,
}

impl VocalFrontEnd {
    pub fn new(sample_rate: u32) -> Self {
        Self::new_with_mode(sample_rate, false)
    }
    pub fn new_with_mode(sample_rate: u32, speech_mode: bool) -> Self {
        let sr = sample_rate.clamp(8_000, 192_000);
        let hop_size = ((sr as f64) / DSP_TARGET_HOP_HZ)
            .round()
            .clamp(64.0, DSP_FRAME_SIZE as f64) as usize;
        let silence_linear_rms = 10.0f32.powf(AUDIBLE_SILENCE_DBFS / 20.0);
        let hann: Vec<f32> = (0..DSP_FRAME_SIZE)
            .map(|i| 0.5 * (1.0 - (TAU * (i as f32) / (DSP_FRAME_SIZE as f32)).cos()))
            .collect();
        Self {
            speech_mode,
            cmndf: [1.; YIN_BUF_LEN / 2 + 2],
            sample_rate: sr,
            hop_size,
            silence_linear_rms,
            hann,
            mid_ring: vec![0.0; DSP_FRAME_SIZE],
            side_ring: vec![0.0; DSP_FRAME_SIZE],
            ring_pos: 0,
            samples_since_hop: 0,
            total_samples_pushed: 0,
            fft_mid: vec![(0.0, 0.0); DSP_FRAME_SIZE],
            fft_side: vec![(0.0, 0.0); DSP_FRAME_SIZE],
            prev_masked_mag: vec![0.0; DSP_FRAME_SIZE / 2 + 1],
            cur_log_mag: vec![0.0; DSP_FRAME_SIZE / 2 + 1],
            yin_buf: vec![0.0; YIN_BUF_LEN],
            mod_ring: [0.0; MOD_WINDOW_FRAMES],
            mod_pos: 0,
            mod_filled: 0,
            noise_floor_rms: silence_linear_rms,
            peak_vocal_rms: 0.05,
            smoothed_prob: 0.0,
            smoothed_energy: 0.0,
        }
    }

    pub fn push_stereo_interleaved(
        &mut self,
        samples: &[f32],
        end_media_t: f64,
        out: &mut Vec<VocalFrame>,
    ) {
        let n_frames = samples.len() / 2;
        if n_frames == 0 {
            return;
        }
        let sr_f = self.sample_rate as f64;
        let safe_end_t = if end_media_t.is_finite() {
            end_media_t.max(0.0)
        } else {
            0.0
        };

        for i in 0..n_frames {
            let raw_l = samples[i * 2];
            let raw_r = samples[i * 2 + 1];
            let l = if raw_l.is_finite() {
                raw_l.clamp(-4.0, 4.0)
            } else {
                0.0
            };
            let r = if raw_r.is_finite() {
                raw_r.clamp(-4.0, 4.0)
            } else {
                0.0
            };

            self.mid_ring[self.ring_pos] = 0.5 * (l + r);
            self.side_ring[self.ring_pos] = 0.5 * (l - r);
            self.ring_pos = (self.ring_pos + 1) & (DSP_FRAME_SIZE - 1);
            self.total_samples_pushed = self.total_samples_pushed.saturating_add(1);
            self.samples_since_hop += 1;

            let ready_first = self.total_samples_pushed == DSP_FRAME_SIZE;
            let ready_hop =
                self.total_samples_pushed > DSP_FRAME_SIZE && self.samples_since_hop >= self.hop_size;
            if ready_first || ready_hop {
                self.samples_since_hop = 0;
                let samples_before_end = (n_frames - 1 - i) as f64;
                let media_t = (safe_end_t - samples_before_end / sr_f).max(0.0);
                let frame = self.analyze_current_window(media_t);
                out.push(frame);
            }
        }
    }

    fn analyze_current_window(&mut self, media_t: f64) -> VocalFrame {
        let mut mid_sq = 0.0f32;
        let mut side_sq = 0.0f32;

        // Unroll circular ring chronologically into FFT scratch buffers
        let start = self.ring_pos;
        for i in 0..DSP_FRAME_SIZE {
            let idx = (start + i) & (DSP_FRAME_SIZE - 1);
            let m = self.mid_ring[idx];
            let s = self.side_ring[idx];
            mid_sq += m * m;
            side_sq += s * s;
            let w = self.hann[i];
            self.fft_mid[i] = (m * w, 0.0);
            self.fft_side[i] = (s * w, 0.0);
        }

        let inv_n = 1.0 / (DSP_FRAME_SIZE as f32);
        let rms_mid = (mid_sq * inv_n).sqrt();
        let rms_side = (side_sq * inv_n).sqrt();
        // Exact broadband stereo RMS: mid^2 + side^2 == 0.5 * (L^2 + R^2)
        let broadband_rms = ((mid_sq + side_sq) * inv_n).sqrt();

        if !broadband_rms.is_finite() || broadband_rms < self.silence_linear_rms {
            self.prev_masked_mag.fill(0.0);
            self.smoothed_prob = 0.0;
            self.smoothed_energy = 0.0;
            self.push_mod_sample(-11.5);
            return VocalFrame {
                raw_vocal_prob: 0.,
                vocal_rms: 0.,
                f0_hz: None,
                media_t,
                is_audible_audio: false,
                vocal_prob: 0.0,
                vocal_energy: 0.0,
                onset_flux: 0.0,
            };
        }

        fft_in_place(&mut self.fft_mid);
        // Preserve side power for near-mono music.
        let skip_side = rms_side == 0. || (self.speech_mode && rms_side < 0.05 * rms_mid);
        if !skip_side {
            fft_in_place(&mut self.fft_side);
        }

        let mono_bypass = rms_side < 0.05 * rms_mid;
        let bin_hz = (self.sample_rate as f32) / (DSP_FRAME_SIZE as f32);
        let half_n = DSP_FRAME_SIZE / 2;

        let mut total_power = 0.0f32;
        let mut core_masked_power = 0.0f32;
        let mut core_log_sum = 0.0f32;
        let mut core_bins = 0usize;
        let mut core_lo = half_n;
        let mut core_hi = 0usize;
        self.cur_log_mag.fill(0.0);
        let mag_scale = 10.0 / (DSP_FRAME_SIZE as f32 * 0.02);

        for k in 1..=half_n {
            let freq = k as f32 * bin_hz;
            let (mr, mi) = self.fft_mid[k];
            let (sr, si) = if skip_side {
                (0., 0.)
            } else {
                self.fft_side[k]
            };
            let m_pow = mr * mr + mi * mi;
            let s_pow = sr * sr + si * si;
            total_power += m_pow + s_pow;

            let m_mag = m_pow.sqrt();
            let s_mag = s_pow.sqrt();
            let w_center = if mono_bypass {
                1.0
            } else {
                ((m_mag - (if self.speech_mode { 0.45 } else { 0.85 }) * s_mag) / (m_mag + 1e-6))
                    .clamp(0.0, 1.0)
            };

            if (180.0..=3800.0).contains(&freq) {
                let masked_mag = m_mag * w_center;
                if (300.0..=3400.0).contains(&freq) {
                    let masked_pow = masked_mag * masked_mag;
                    core_masked_power += masked_pow;
                    core_log_sum += (masked_pow + 1e-12).ln();
                    core_bins += 1;
                    if k < core_lo {
                        core_lo = k;
                    }
                    if k > core_hi {
                        core_hi = k;
                    }
                    self.cur_log_mag[k] = (1.0 + masked_mag * mag_scale).ln();
                }
            }
        }

        // Log-compressed 3-bin SuperFlux (Böck & Widmer): suppresses ±1-bin vocal vibrato
        // ripples while balancing upper-formant syllable attacks against low-mid percussion.
        let mut onset_flux = 0.0f32;
        if core_bins > 0 && core_lo <= core_hi {
            for k in core_lo..=core_hi {
                let prev_lo = self.prev_masked_mag[k.saturating_sub(1)];
                let prev_mid = self.prev_masked_mag[k];
                let prev_hi = if k < half_n {
                    self.prev_masked_mag[k + 1]
                } else {
                    0.0
                };
                let diff = self.cur_log_mag[k] - prev_lo.max(prev_mid).max(prev_hi);
                if diff > 0.0 {
                    onset_flux += diff;
                }
            }
        }
        std::mem::swap(&mut self.prev_masked_mag, &mut self.cur_log_mag);

        // 1. Center vocal band energy ratio & adaptive loudness normalization
        let raw_ratio = (core_masked_power / (total_power + 1e-9)).clamp(0.0, 1.0);
        let vocal_rms = (core_masked_power.sqrt() / (DSP_FRAME_SIZE as f32 * 0.25)).max(0.0);
        // Slow asymmetric noise floor & peak loudness envelope
        if vocal_rms < self.noise_floor_rms {
            self.noise_floor_rms = self.noise_floor_rms * 0.90 + vocal_rms * 0.10;
        } else {
            self.noise_floor_rms = self.noise_floor_rms * 0.996 + vocal_rms * 0.004;
        }
        if vocal_rms > self.peak_vocal_rms {
            self.peak_vocal_rms = self.peak_vocal_rms * 0.70 + vocal_rms * 0.30;
        } else {
            self.peak_vocal_rms = (self.peak_vocal_rms * 0.995 + vocal_rms * 0.005).max(0.02);
        }
        let e_ratio = (raw_ratio * 2.2).clamp(0.0, 1.0);

        // 2. Pitch periodicity / harmonicity (YIN CMNDF over F0 in 85..900 Hz on 4x-decimated mid)
        let (harm, f0_hz) = self.compute_vocal_pitch_and_harmonicity();

        // 3. Spectral tonality (1 - spectral flatness in 300..3400 Hz)
        let tonal = if core_bins > 0 && core_masked_power > 1e-6 {
            let arith = core_masked_power / (core_bins as f32);
            let geom = (core_log_sum / (core_bins as f32)).exp();
            let sfm = (geom / (arith + 1e-12)).clamp(0.0, 1.0);
            (1.0 - sfm).clamp(0.0, 1.0)
        } else {
            0.0
        };

        // 4. Syllable-rate envelope modulation (2.5..7.5 Hz over 1.0s rolling window)
        self.push_mod_sample((vocal_rms + 1e-5).ln());
        let mod_score = self.compute_syllable_modulation();

        let mut raw_prob = (0.38 * e_ratio + 0.30 * harm + 0.18 * tonal + 0.14 * mod_score)
            .clamp(0.0, 1.0);
        // Gate strongly when center vocal band energy is negligible (sub-bass / wide stereo drums)
        if raw_ratio < 0.08 {
            raw_prob *= raw_ratio / 0.08;
        }

        // Asymmetric smoothing: ~60ms attack (3 hops), ~180ms release (9 hops)
        let prob_alpha = if raw_prob > self.smoothed_prob {
            0.34
        } else {
            0.12
        };
        self.smoothed_prob = (self.smoothed_prob + prob_alpha * (raw_prob - self.smoothed_prob))
            .clamp(0.0, 1.0);

        let floor = self.noise_floor_rms.max(self.silence_linear_rms);
        let span = (self.peak_vocal_rms - floor).max(0.015);
        let norm_loudness = ((vocal_rms - floor * 0.5) / span).clamp(0.0, 1.0);
        let raw_energy = (self.smoothed_prob * (0.25 + 0.75 * norm_loudness)).clamp(0.0, 1.0);
        let en_alpha = if raw_energy > self.smoothed_energy {
            0.36
        } else {
            0.16
        };
        self.smoothed_energy = (self.smoothed_energy + en_alpha * (raw_energy - self.smoothed_energy))
            .clamp(0.0, 1.0);

        // Normalize SuperFlux into a clean sample-rate/frame-size invariant scale
        let norm_flux = if core_bins > 0 {
            (onset_flux / (core_bins as f32)).max(0.0)
        } else {
            0.0
        };

        VocalFrame {
            raw_vocal_prob: raw_prob,
            vocal_rms,
            f0_hz,
            media_t,
            is_audible_audio: true,
            vocal_prob: self.smoothed_prob,
            vocal_energy: self.smoothed_energy,
            onset_flux: if norm_flux.is_finite() {
                norm_flux
            } else {
                0.0
            },
        }
    }

    fn compute_vocal_pitch_and_harmonicity(&mut self) -> (f32, Option<f32>) {
        let ds_sr = (self.sample_rate as f32) / (YIN_DECIM as f32);
        // Simple 1-pole HPF (~150 Hz) + LPF (~1800 Hz) on 4x-decimated mid signal
        let hp_rc = 1.0 / (TAU * if self.speech_mode { 75. } else { 150. });
        let dt = 1.0 / ds_sr;
        let hp_alpha = hp_rc / (hp_rc + dt);
        let lp_rc = 1.0 / (TAU * 1800.0);
        let lp_alpha = dt / (lp_rc + dt);

        let start = self.ring_pos;
        let mut prev_x = 0.0f32;
        let mut hp_y = 0.0f32;
        let mut lp_y = 0.0f32;
        let mut energy = 0.0f32;

        for d in 0..YIN_BUF_LEN {
            let base = d * YIN_DECIM;
            let mut acc = 0.0f32;
            for k in 0..YIN_DECIM {
                acc += self.mid_ring[(start + base + k) & (DSP_FRAME_SIZE - 1)];
            }
            let x = acc * (1.0 / YIN_DECIM as f32);
            hp_y = hp_alpha * (hp_y + x - prev_x);
            prev_x = x;
            lp_y += lp_alpha * (hp_y - lp_y);
            self.yin_buf[d] = lp_y;
            energy += lp_y * lp_y;
        }

        if energy < 1e-6 {
            return (0., None);
        }

        let tau_min = (ds_sr / 900.0).floor().max(4.0) as usize;
        let tau_max = (ds_sr / 85.0).ceil().min((YIN_BUF_LEN / 2 - 2) as f32) as usize;
        if tau_max <= tau_min {
            return (0., None);
        }
        let win = YIN_BUF_LEN / 2;

        let mut running_sum = 0.0f32;
        let mut best = tau_min;
        let mut min_cmndf = 1.0f32;

        for tau in 1..=tau_max {
            let mut diff_sum = 0.0f32;
            for j in 0..win {
                let d = self.yin_buf[j] - self.yin_buf[j + tau];
                diff_sum += d * d;
            }
            running_sum += diff_sum;
            let cmndf = if running_sum > 1e-12 {
                diff_sum * (tau as f32) / running_sum
            } else {
                1.0
            };
            self.cmndf[tau] = cmndf;
            if tau >= tau_min && cmndf < min_cmndf {
                best = tau;
                min_cmndf = cmndf;
            }
        }

        // Typical singing pitch CMNDF dips below 0.15; unpitched drums/noise stay > 0.55
        let harm = ((0.60 - min_cmndf) / 0.48).clamp(0.0, 1.0);
        let y = &self.cmndf;
        let t = (tau_min..tau_max)
            .find(|&i| y[i] < 0.25 && y[i] <= y[i + 1])
            .unwrap_or(best);
        let offset = if t > tau_min && t < tau_max {
            (0.5 * (y[t - 1] - y[t + 1]) / (y[t - 1] + y[t + 1] - 2. * y[t]).max(1e-9))
                .clamp(-0.5, 0.5)
        } else {
            0.
        };
        let hz = ds_sr / (t as f32 + offset);
        (
            harm,
            (min_cmndf < 0.35 && (85.0..=900.).contains(&hz)).then_some(hz),
        )
    }

    fn push_mod_sample(&mut self, val: f32) {
        self.mod_ring[self.mod_pos] = if val.is_finite() { val } else { -11.5 };
        self.mod_pos = (self.mod_pos + 1) % MOD_WINDOW_FRAMES;
        if self.mod_filled < MOD_WINDOW_FRAMES {
            self.mod_filled += 1;
        }
    }

    fn compute_syllable_modulation(&self) -> f32 {
        let n = self.mod_filled;
        if n < 15 {
            return 0.5;
        }
        let start = if n < MOD_WINDOW_FRAMES {
            0
        } else {
            self.mod_pos
        };

        let mut mean = 0.0f32;
        for i in 0..n {
            mean += self.mod_ring[(start + i) % MOD_WINDOW_FRAMES];
        }
        mean /= n as f32;

        let mut total_var = 0.0f32;
        for i in 0..n {
            let v = self.mod_ring[(start + i) % MOD_WINDOW_FRAMES] - mean;
            total_var += v * v;
        }
        // Flat sustained drone/pad has tiny AC envelope variance -> low syllable modulation
        if total_var < 0.04 {
            return 0.15;
        }

        // Measure DFT power across human syllable/vibrato modulation frequencies (3..7 Hz @ 50 Hz)
        let mut band_pow = 0.0f32;
        for &hz in &[3.0f32, 4.0, 5.0, 6.0, 7.0] {
            let mut re = 0.0f32;
            let mut im = 0.0f32;
            let w = TAU * hz / (DSP_TARGET_HOP_HZ as f32);
            for i in 0..n {
                let v = self.mod_ring[(start + i) % MOD_WINDOW_FRAMES] - mean;
                let (s, c) = (w * i as f32).sin_cos();
                re += v * c;
                im -= v * s;
            }
            // Parseval scale: 2 * |X|^2 / N
            band_pow += 2.0 * (re * re + im * im) / (n as f32);
        }

        ((band_pow / total_var) * 1.4).clamp(0.0, 1.0)
    }
}

// ================================================================
// 2. Lyric Vocal-Mask Template & Context-Aware LiveDspAligner
// ================================================================

const TEMPLATE_BIN_SEC: f64 = 0.02; // 50 Hz
const TEMPLATE_RAMP_BINS: usize = 5; // 100ms soft edge ramp
const INTRO_SEARCH_BOUND_SEC: f64 = 30.0;
const MID_SEARCH_BOUND_SEC: f64 = 4.0;
const MID_HYSTERESIS_SEC: f64 = 0.18;
const SEEK_DISCONTINUITY_SEC: f64 = 0.60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DspLockKind {
    IntroLock,
    MidRefinement,
    Verified,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DspLockUpdate {
    pub offset_sec: f64,
    pub confidence: f32,
    pub kind: DspLockKind,
}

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

pub struct LiveDspAligner {
    template: VocalMaskTemplate,
    first_line_start: f64,
    current_offset_sec: f64,
    started_near_beginning: bool,
    start_in_mid_mode: bool,
    has_locked: bool,
    reported_verified: bool,
    prev_media_t: Option<f64>,
    samples: VecDeque<(f64, f32)>,
    pre_vocal_quiet_sec: f64,
    sustained_vocal_sec: f64,
    first_vocal_media_t: Option<f64>,
    in_vocal_state: bool,
    phrase_transitions: usize,
    total_audible_sec: f64,
    total_vocal_sec: f64,
    last_eval_media_t: f64,
}

impl LiveDspAligner {
    pub fn new(
        template: VocalMaskTemplate,
        first_line_start: f64,
        initial_offset_sec: f64,
        start_in_mid_mode: bool,
    ) -> Self {
        let safe_off = if initial_offset_sec.is_finite() {
            initial_offset_sec.clamp(-60.0, 60.0)
        } else {
            0.0
        };
        Self {
            template,
            first_line_start: first_line_start.max(0.0),
            current_offset_sec: safe_off,
            started_near_beginning: !start_in_mid_mode,
            start_in_mid_mode,
            has_locked: start_in_mid_mode,
            reported_verified: false,
            prev_media_t: None,
            samples: VecDeque::with_capacity(2048),
            pre_vocal_quiet_sec: 0.0,
            sustained_vocal_sec: 0.0,
            first_vocal_media_t: None,
            in_vocal_state: false,
            phrase_transitions: 0,
            total_audible_sec: 0.0,
            total_vocal_sec: 0.0,
            last_eval_media_t: -10.0,
        }
    }

    pub fn is_aligned(&self) -> bool {
        self.has_locked
    }

    pub fn template(&self) -> &VocalMaskTemplate {
        &self.template
    }

    pub fn reset_for_seek(&mut self, current_offset_sec: f64, new_media_t: f64) {
        if current_offset_sec.is_finite() {
            self.current_offset_sec = current_offset_sec.clamp(-60.0, 60.0);
        }
        self.samples.clear();
        self.prev_media_t = None;
        self.pre_vocal_quiet_sec = 0.0;
        self.sustained_vocal_sec = 0.0;
        self.first_vocal_media_t = None;
        self.in_vocal_state = false;
        self.phrase_transitions = 0;
        self.total_audible_sec = 0.0;
        self.total_vocal_sec = 0.0;
        self.last_eval_media_t = new_media_t - 1.0;
        if new_media_t > 5.0 || self.start_in_mid_mode {
            self.started_near_beginning = false;
        }
    }

    pub fn push_frame(&mut self, frame: VocalFrame) -> Option<DspLockUpdate> {
        if !frame.media_t.is_finite() || frame.media_t < 0.0 {
            return None;
        }

        if let Some(prev) = self.prev_media_t {
            let step = frame.media_t - prev;
            if (step - TEMPLATE_BIN_SEC).abs() > SEEK_DISCONTINUITY_SEC || step < -0.05 {
                let off = self.current_offset_sec;
                self.reset_for_seek(off, frame.media_t);
            }
        } else if frame.media_t > 5.0 {
            self.started_near_beginning = false;
        }
        self.prev_media_t = Some(frame.media_t);

        // Ignore muted digital silence frames so muting never corrupts correlation statistics
        if !frame.is_audible_audio {
            return None;
        }

        let vp = frame.vocal_prob.clamp(0.0, 1.0);
        self.samples.push_back((frame.media_t, vp));
        self.total_audible_sec += TEMPLATE_BIN_SEC;
        if vp >= 0.45 {
            self.total_vocal_sec += TEMPLATE_BIN_SEC;
        }

        // Trim rolling history: keep up to 44s during Intro Lock, 20s during Mid-Song refinement
        let max_win_sec = if self.started_near_beginning && !self.has_locked {
            44.0
        } else {
            20.0
        };
        while let Some(&(t0, _)) = self.samples.front() {
            if frame.media_t - t0 > max_win_sec {
                self.samples.pop_front();
            } else {
                break;
            }
        }

        // Track first sustained vocal entry & phrase transitions for Intro Lock readiness
        if self.first_vocal_media_t.is_none() {
            if vp >= 0.55 {
                self.sustained_vocal_sec += TEMPLATE_BIN_SEC;
                if self.sustained_vocal_sec >= 0.45 {
                    self.first_vocal_media_t = Some((frame.media_t - 0.45).max(0.0));
                    self.in_vocal_state = true;
                    self.phrase_transitions = 1;
                }
            } else {
                if self.sustained_vocal_sec == 0.0 && vp < 0.25 {
                    self.pre_vocal_quiet_sec += TEMPLATE_BIN_SEC;
                }
                self.sustained_vocal_sec = 0.0;
            }
        } else if self.in_vocal_state && vp <= 0.25 {
            self.in_vocal_state = false;
            self.phrase_transitions += 1;
        } else if !self.in_vocal_state && vp >= 0.52 {
            self.in_vocal_state = true;
            self.phrase_transitions += 1;
        }

        // Mode 1: Intro / Early Lock (+-30.0s)
        if self.started_near_beginning && !self.has_locked {
            let ready_after_onset = self
                .first_vocal_media_t
                .is_some_and(|fv| (frame.media_t - fv) >= 10.0 && self.phrase_transitions >= 2);
            let ready_fallback = self.total_audible_sec >= 18.0 && self.total_vocal_sec >= 3.0;
            if (ready_after_onset || ready_fallback)
                && (frame.media_t - self.last_eval_media_t) >= 1.0
            {
                self.last_eval_media_t = frame.media_t;
                return self.evaluate_intro_lock();
            }
            return None;
        }

        // Mode 2: Mid-Song Micro-Refinement (+-4.0s)
        if (frame.media_t - self.last_eval_media_t) >= 2.0 && self.samples.len() >= 600 {
            self.last_eval_media_t = frame.media_t;
            return self.evaluate_mid_refinement();
        }

        None
    }

    fn score_candidate(&self, delta: f64, stride: usize, use_onset_bonus: bool) -> f32 {
        let mut count = 0usize;
        let mut sum_v = 0.0f64;
        let mut sum_l = 0.0f64;
        for &(t, v) in self.samples.iter().step_by(stride.max(1)) {
            let l = self.template.sample_at(t + delta) as f64;
            sum_v += v as f64;
            sum_l += l;
            count += 1;
        }
        if count < 40 {
            return 0.0;
        }
        let n = count as f64;
        let mean_v = sum_v / n;
        let mean_l = sum_l / n;

        let mut cov = 0.0f64;
        let mut var_v = 0.0f64;
        let mut var_l = 0.0f64;
        let mut abs_err = 0.0f64;
        for &(t, v) in self.samples.iter().step_by(stride.max(1)) {
            let vf = v as f64;
            let lf = self.template.sample_at(t + delta) as f64;
            let dv = vf - mean_v;
            let dl = lf - mean_l;
            cov += dv * dl;
            var_v += dv * dv;
            var_l += dl * dl;
            abs_err += (vf - lf).abs();
        }
        if var_v < 1e-4 || var_l < 1e-4 {
            return 0.0;
        }
        let pearson = (cov / (var_v * var_l).sqrt()).clamp(-1.0, 1.0);
        let l1_sim = (1.0 - (abs_err / n)).clamp(0.0, 1.0);
        let mut score = (0.85 * pearson + 0.15 * l1_sim) as f32;

        if use_onset_bonus {
            if let Some(fv) = self.first_vocal_media_t {
                if self.pre_vocal_quiet_sec >= 1.0 {
                    let err = ((fv + delta) - self.first_line_start).abs();
                    if err <= 0.50 {
                        score += 0.12 * (1.0 - (err / 0.50) as f32);
                    }
                }
            }
        }
        score.clamp(-1.0, 1.0)
    }

    fn search_window(
        &self,
        min_delta: f64,
        max_delta: f64,
        coarse_step: f64,
        use_onset_bonus: bool,
    ) -> Option<(f64, f32, f32)> {
        let mut coarse_scores: Vec<(f64, f32)> = Vec::new();
        let mut d = min_delta;
        let mut best_coarse_d = min_delta;
        let mut best_coarse_s = f32::NEG_INFINITY;

        while d <= max_delta + 1e-6 {
            let sc = self.score_candidate(d, 2, use_onset_bonus);
            coarse_scores.push((d, sc));
            if sc > best_coarse_s {
                best_coarse_s = sc;
                best_coarse_d = d;
            }
            d += coarse_step;
        }
        if !best_coarse_s.is_finite() {
            return None;
        }

        // Fine refinement around coarse peak at 0.02s step using full sample resolution
        let fine_lo = (best_coarse_d - coarse_step * 2.0).max(min_delta);
        let fine_hi = (best_coarse_d + coarse_step * 2.0).min(max_delta);
        let mut best_d = best_coarse_d;
        let mut best_s = f32::NEG_INFINITY;
        let mut fd = fine_lo;
        while fd <= fine_hi + 1e-6 {
            let sc = self.score_candidate(fd, 1, use_onset_bonus);
            if sc > best_s {
                best_s = sc;
                best_d = fd;
            }
            fd += 0.02;
        }

        // Second-best distinct peak separated by >= 1.5s
        let mut second_best = 0.0f32;
        for &(cd, cs) in &coarse_scores {
            if (cd - best_d).abs() >= 1.50 && cs > second_best {
                second_best = cs;
            }
        }
        let margin = best_s - second_best;
        Some((best_d, best_s, margin))
    }

    fn evaluate_intro_lock(&mut self) -> Option<DspLockUpdate> {
        let (best_d, best_s, margin) =
            self.search_window(-INTRO_SEARCH_BOUND_SEC, INTRO_SEARCH_BOUND_SEC, 0.08, true)?;
        if best_s < 0.48 || margin < 0.08 {
            return None;
        }
        let rounded = (best_d * 50.0).round() / 50.0;
        self.has_locked = true;
        self.reported_verified = true;
        if rounded.abs() <= 0.14 {
            self.current_offset_sec = 0.0;
            Some(DspLockUpdate {
                offset_sec: 0.0,
                confidence: best_s,
                kind: DspLockKind::Verified,
            })
        } else {
            self.current_offset_sec = rounded;
            Some(DspLockUpdate {
                offset_sec: rounded,
                confidence: best_s,
                kind: DspLockKind::IntroLock,
            })
        }
    }

    fn evaluate_mid_refinement(&mut self) -> Option<DspLockUpdate> {
        // Require non-trivial singing & pause contrast inside rolling buffer
        let vocal_cnt = self.samples.iter().filter(|&&(_, v)| v >= 0.45).count();
        let quiet_cnt = self.samples.iter().filter(|&&(_, v)| v <= 0.25).count();
        if vocal_cnt < 100 || quiet_cnt < 75 {
            return None;
        }

        let lo = (self.current_offset_sec - MID_SEARCH_BOUND_SEC).max(-60.0);
        let hi = (self.current_offset_sec + MID_SEARCH_BOUND_SEC).min(60.0);
        let (best_d, best_s, margin) = self.search_window(lo, hi, 0.04, false)?;
        if best_s < 0.52 || margin < 0.07 {
            return None;
        }

        let delta = (best_d - self.current_offset_sec).abs();
        if delta >= MID_HYSTERESIS_SEC {
            let rounded = (best_d * 50.0).round() / 50.0;
            self.current_offset_sec = rounded;
            self.has_locked = true;
            self.reported_verified = true;
            Some(DspLockUpdate {
                offset_sec: rounded,
                confidence: best_s,
                kind: DspLockKind::MidRefinement,
            })
        } else if !self.reported_verified && delta <= 0.14 {
            self.reported_verified = true;
            Some(DspLockUpdate {
                offset_sec: self.current_offset_sec,
                confidence: best_s,
                kind: DspLockKind::Verified,
            })
        } else {
            None
        }
    }
}

// ================================================================
// 3. Mute-Safe Instrumental Pause Gate & Plain Vocal-Gated Pacing
// ================================================================

const PAUSE_GATE_ENGAGE_SEC: f64 = 2.8;
const PAUSE_GATE_RESUME_SEC: f64 = 0.20;
const PAUSE_GATE_MAX_HOLD_SEC: f64 = 45.0;
const PAUSE_GATE_ANCHOR_MIN_DROP_SEC: f64 = 4.0;

const PLAIN_INTRO_VOCAL_SEC: f64 = 0.35;
const PLAIN_BREAK_ENGAGE_SEC: f64 = 2.5;
const PLAIN_BREAK_RESUME_SEC: f64 = 0.20;
const PLAIN_MAX_HOLD_SEC: f64 = 45.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PauseGateEvent {
    HoldAt {
        lyric_sec: f64,
    },
    Release {
        /// Session-only paired anchor `(drop_start_media, drop_end_media, hold_lyric_sec)` emitted
        /// iff the audible non-vocal instrumental break lasted >= 4.0s and ended on vocal return.
        drop_anchor: Option<(f64, f64, f64)>,
    },
}

#[derive(Debug, Clone, Copy)]
struct ActiveHold {
    drop_start_media: f64,
    lyric_sec: f64,
}

pub struct VocalPauseGate {
    prev_media_t: Option<f64>,
    non_vocal_sec: f64,
    vocal_return_sec: f64,
    active_hold: Option<ActiveHold>,
    suppressed_until_vocal: bool,
}

impl VocalPauseGate {
    pub fn new() -> Self {
        Self {
            prev_media_t: None,
            non_vocal_sec: 0.0,
            vocal_return_sec: 0.0,
            active_hold: None,
            suppressed_until_vocal: false,
        }
    }

    pub fn reset(&mut self) {
        self.prev_media_t = None;
        self.non_vocal_sec = 0.0;
        self.vocal_return_sec = 0.0;
        self.active_hold = None;
        self.suppressed_until_vocal = false;
    }

    pub fn reset_returning_release(&mut self) -> Option<PauseGateEvent> {
        let was_holding = self.active_hold.is_some();
        self.reset();
        if was_holding {
            Some(PauseGateEvent::Release { drop_anchor: None })
        } else {
            None
        }
    }

    pub fn active_hold_lyric_sec(&self) -> Option<f64> {
        self.active_hold.map(|h| h.lyric_sec)
    }

    pub fn update(
        &mut self,
        frame: VocalFrame,
        mapped_lyric_t: f64,
        lyric_expects_vocal: bool,
        next_line_start: Option<f64>,
    ) -> Option<PauseGateEvent> {
        if !frame.media_t.is_finite() || !mapped_lyric_t.is_finite() {
            return None;
        }
        let dt = match self.prev_media_t {
            Some(prev) => {
                let d = frame.media_t - prev;
                if (-0.10..0.0).contains(&d) {
                    // Minor clock-sync jitter: keep hold & accumulators intact without jumping backward
                    self.prev_media_t = Some(prev);
                    TEMPLATE_BIN_SEC
                } else if !(0.0..=0.60).contains(&d) {
                    let release = self.reset_returning_release();
                    self.prev_media_t = Some(frame.media_t);
                    return release;
                } else {
                    self.prev_media_t = Some(frame.media_t);
                    d.max(0.005)
                }
            }
            None => {
                self.prev_media_t = Some(frame.media_t);
                TEMPLATE_BIN_SEC
            }
        };

        // Digital silence / mute bypass: never hold or emit an anchor when player is muted!
        if !frame.is_audible_audio {
            self.non_vocal_sec = 0.0;
            self.vocal_return_sec = 0.0;
            self.suppressed_until_vocal = false;
            if self.active_hold.take().is_some() {
                return Some(PauseGateEvent::Release { drop_anchor: None });
            }
            return None;
        }

        if let Some(hold) = self.active_hold {
            if frame.vocal_prob >= 0.48 {
                self.vocal_return_sec += dt;
                if self.vocal_return_sec >= PAUSE_GATE_RESUME_SEC {
                    self.active_hold = None;
                    self.non_vocal_sec = 0.0;
                    self.vocal_return_sec = 0.0;
                    let drop_end = (frame.media_t - PAUSE_GATE_RESUME_SEC).max(hold.drop_start_media);
                    let drop_anchor = if (drop_end - hold.drop_start_media)
                        >= PAUSE_GATE_ANCHOR_MIN_DROP_SEC
                    {
                        Some((hold.drop_start_media, drop_end, hold.lyric_sec))
                    } else {
                        None
                    };
                    return Some(PauseGateEvent::Release { drop_anchor });
                }
            } else {
                self.vocal_return_sec = 0.0;
                if (frame.media_t - hold.drop_start_media) >= PAUSE_GATE_MAX_HOLD_SEC {
                    self.active_hold = None;
                    self.non_vocal_sec = 0.0;
                    self.suppressed_until_vocal = true;
                    return Some(PauseGateEvent::Release { drop_anchor: None });
                }
            }
            return None;
        }

        if self.suppressed_until_vocal {
            if frame.vocal_prob >= 0.48 {
                self.vocal_return_sec += dt;
                if self.vocal_return_sec >= PAUSE_GATE_RESUME_SEC {
                    self.suppressed_until_vocal = false;
                    self.vocal_return_sec = 0.0;
                }
            } else {
                self.vocal_return_sec = 0.0;
            }
            return None;
        }

        if frame.vocal_prob < 0.22 && lyric_expects_vocal {
            self.non_vocal_sec += dt;
            if self.non_vocal_sec >= PAUSE_GATE_ENGAGE_SEC {
                let safe_mapped = mapped_lyric_t.max(0.0);
                let hold_lyric = match next_line_start {
                    Some(ns) if ns > safe_mapped && (ns - safe_mapped) <= 2.5 => {
                        (ns - 0.08).max(safe_mapped)
                    }
                    _ => safe_mapped,
                };
                self.active_hold = Some(ActiveHold {
                    drop_start_media: frame.media_t,
                    lyric_sec: hold_lyric,
                });
                self.vocal_return_sec = 0.0;
                return Some(PauseGateEvent::HoldAt {
                    lyric_sec: hold_lyric,
                });
            }
        } else {
            self.non_vocal_sec = 0.0;
        }

        None
    }
}

pub struct PlainVocalPacer {
    total_lyric_span: f64,
    track_duration: f64,
    pace_rate: f64,
    pos: f64,
    waiting_for_intro: bool,
    intro_wait_sec: f64,
    intro_vocal_sec: f64,
    frozen_in_break: bool,
    break_non_vocal_sec: f64,
    break_hold_sec: f64,
    break_resume_sec: f64,
    suppressed_break_until_vocal: bool,
}

impl PlainVocalPacer {
    pub fn new(total_lyric_span: f64, track_duration: f64) -> Self {
        let span = if total_lyric_span.is_finite() {
            total_lyric_span.max(5.0)
        } else {
            120.0
        };
        let dur = if track_duration.is_finite() {
            track_duration.max(10.0)
        } else {
            span
        };
        let pace_rate = (span / (dur * 0.80).max(10.0)).clamp(0.65, 1.35);
        Self {
            total_lyric_span: span,
            track_duration: dur,
            pace_rate,
            pos: 0.0,
            waiting_for_intro: true,
            intro_wait_sec: 0.0,
            intro_vocal_sec: 0.0,
            frozen_in_break: false,
            break_non_vocal_sec: 0.0,
            break_hold_sec: 0.0,
            break_resume_sec: 0.0,
            suppressed_break_until_vocal: false,
        }
    }

    #[cfg(test)]
    pub fn current_pos(&self) -> f64 {
        self.pos
    }

    pub fn reset_for_seek(&mut self, new_media_t: f64) {
        let safe_t = if new_media_t.is_finite() {
            new_media_t.max(0.0)
        } else {
            0.0
        };
        let ratio = (safe_t / self.track_duration).clamp(0.0, 1.0);
        self.pos = ratio * self.total_lyric_span;
        self.waiting_for_intro = safe_t <= 1.0;
        self.intro_wait_sec = 0.0;
        self.intro_vocal_sec = 0.0;
        self.frozen_in_break = false;
        self.break_non_vocal_sec = 0.0;
        self.break_hold_sec = 0.0;
        self.break_resume_sec = 0.0;
        self.suppressed_break_until_vocal = false;
    }

    pub fn update(&mut self, frame: VocalFrame, dt_sec: f64) -> f64 {
        let dt = if dt_sec.is_finite() {
            dt_sec.clamp(0.0, 0.25)
        } else {
            0.0
        };
        if dt <= 0.0 {
            return self.pos;
        }

        // Mute bypass: never stall intro or mid-song pacing during digital silence
        if !frame.is_audible_audio {
            self.waiting_for_intro = false;
            self.frozen_in_break = false;
            self.break_non_vocal_sec = 0.0;
            self.break_hold_sec = 0.0;
            self.break_resume_sec = 0.0;
            self.suppressed_break_until_vocal = false;
            self.pos = (self.pos + dt * self.pace_rate).min(self.total_lyric_span);
            return self.pos;
        }

        if self.waiting_for_intro {
            if frame.vocal_prob >= 0.50 {
                self.intro_vocal_sec += dt;
                if self.intro_vocal_sec >= PLAIN_INTRO_VOCAL_SEC {
                    self.waiting_for_intro = false;
                    self.pos = (self.pos + dt * self.pace_rate).min(self.total_lyric_span);
                }
            } else {
                self.intro_vocal_sec = 0.0;
                self.intro_wait_sec += dt;
                if self.intro_wait_sec >= PLAIN_MAX_HOLD_SEC {
                    self.waiting_for_intro = false;
                }
            }
            return self.pos;
        }

        if self.frozen_in_break {
            if frame.vocal_prob >= 0.48 {
                self.break_resume_sec += dt;
                if self.break_resume_sec >= PLAIN_BREAK_RESUME_SEC {
                    self.frozen_in_break = false;
                    self.break_non_vocal_sec = 0.0;
                    self.break_hold_sec = 0.0;
                    self.break_resume_sec = 0.0;
                    self.pos = (self.pos + dt * self.pace_rate).min(self.total_lyric_span);
                }
            } else {
                self.break_resume_sec = 0.0;
                self.break_hold_sec += dt;
                if self.break_hold_sec >= PLAIN_MAX_HOLD_SEC {
                    self.frozen_in_break = false;
                    self.break_non_vocal_sec = 0.0;
                    self.break_hold_sec = 0.0;
                    self.suppressed_break_until_vocal = true;
                }
            }
            return self.pos;
        }

        self.pos = (self.pos + dt * self.pace_rate).min(self.total_lyric_span);

        if self.suppressed_break_until_vocal {
            if frame.vocal_prob >= 0.48 {
                self.break_resume_sec += dt;
                if self.break_resume_sec >= PLAIN_BREAK_RESUME_SEC {
                    self.suppressed_break_until_vocal = false;
                    self.break_resume_sec = 0.0;
                }
            } else {
                self.break_resume_sec = 0.0;
            }
            return self.pos;
        }

        if frame.vocal_prob < 0.22 {
            self.break_non_vocal_sec += dt;
            if self.break_non_vocal_sec >= PLAIN_BREAK_ENGAGE_SEC {
                self.frozen_in_break = true;
                self.break_hold_sec = 0.0;
                self.break_resume_sec = 0.0;
            }
        } else {
            self.break_non_vocal_sec = 0.0;
        }

        self.pos
    }
}

// ================================================================
// 4. Syllable Estimator, Chorus Key & Independent dsp_word_cache
// ================================================================

pub const DSP_WORD_CACHE_VERSION: u8 = 3;
pub const DSP_WORD_CACHE_TTL_SECS: i64 = 90 * 24 * 3600;
pub const DSP_WORD_CACHE_MAX_ATTEMPTS: u8 = 3;
pub const DSP_WORD_CACHE_COMPLETE_PCT: usize = 80;
pub const DSP_WORD_CACHE_MIN_LINES: usize = 6;
pub const DSP_WORD_CACHE_SHORT_PCT: usize = 35;
pub const DSP_WORD_CACHE_MIN_AUDIBLE_SEC: f64 = 20.0;
pub const DSP_WORD_CACHE_UPGRADE_MARGIN: f32 = 0.08;

/// Estimates syllable count for a word token across Vietnamese, CJK/Kana/Hangul, and Latin scripts.
pub fn estimate_word_syllables(word: &str, line_is_vietnamese: bool) -> usize {
    let cjk_count = word
        .chars()
        .filter(|&c| crate::lrc::is_cjk_char(c))
        .count();
    if cjk_count > 0 {
        return cjk_count;
    }
    if line_is_vietnamese {
        return 1;
    }
    let folded = crate::providers::strip_vietnamese_diacritics(word);
    let letters: Vec<char> = folded.chars().filter(|c| c.is_ascii_alphabetic()).collect();
    if letters.is_empty() {
        return 1;
    }

    let mut groups = 0usize;
    let mut in_vowel = false;
    for &ch in &letters {
        let is_vowel = matches!(ch, 'a' | 'e' | 'i' | 'o' | 'u' | 'y');
        if is_vowel {
            if !in_vowel {
                groups += 1;
                in_vowel = true;
            }
        } else {
            in_vowel = false;
        }
    }

    let len = letters.len();
    if groups > 1 && letters[len - 1] == 'e' && (len < 2 || letters[len - 2] != 'l') {
        groups -= 1;
    }
    groups.clamp(1, 6)
}

/// Returns a normalized chorus matching key built from `align_tokens`, rejecting short lines (`< 3` tokens).
pub fn normalized_chorus_key(line_text: &str) -> Option<String> {
    let tokens = crate::align::align_tokens(line_text);
    if tokens.len() < 3 {
        return None;
    }
    Some(tokens.join(" "))
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CachedLineWords {
    pub confidence: f32,
    pub words: Vec<(u32, u32)>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DspWordCacheEntry {
    pub version: u8,
    pub cached_at_unix: i64,
    pub complete: bool,
    pub attempts: u8,
    pub eligible_lines: usize,
    pub lines: HashMap<usize, CachedLineWords>,
    #[serde(default, skip_serializing)]
    pub chorus_templates: HashMap<String, CachedLineWords>,
}

/// Computes a cache key scoped identically to `AppConfig::get_track_time_map_for`,
/// including provider and raw LRC hash so candidate switches invalidate automatically.
pub fn dsp_word_cache_key(
    video_id: &str,
    track_sig: &str,
    duration: f64,
    provider: &str,
    raw_lrc: &str,
) -> String {
    let vid = video_id.trim();
    let scope = if !vid.is_empty() && !vid.starts_with("ytm:") {
        format!("vid:{vid}")
    } else {
        crate::providers::track_offset_key(track_sig, duration)
    };
    let lrc_hash = crate::config::fnv1a_hex(raw_lrc);
    // A+ changes learned timings; old v3 entries remain on disk but must not
    // bypass the new confidence gate or mix with freshly learned lines.
    crate::config::fnv1a_hex(&format!("pacing-a1|{scope}|{provider}|{lrc_hash}"))
}

impl DspWordCacheEntry {
    /// Merges newly learned line word timings into this cache entry and returns whether it should be persisted.
    pub fn merge_session(
        &mut self,
        newly_learned: &[(usize, Option<String>, CachedLineWords)],
        audible_sec: f64,
        eligible_lines: usize,
    ) -> bool {
        if self.complete || eligible_lines == 0 {
            return false;
        }

        let had_existing = !self.lines.is_empty() || self.attempts > 0 || self.cached_at_unix > 0;
        let mut lines_updated = false;

        for (line_idx, _chorus_key, candidate) in newly_learned {
            if !candidate.confidence.is_finite() || candidate.words.is_empty() {
                continue;
            }
            let should_replace_line = match self.lines.get(line_idx) {
                None => true,
                Some(existing) => {
                    candidate.confidence - existing.confidence
                        >= DSP_WORD_CACHE_UPGRADE_MARGIN - 1e-5
                }
            };
            if should_replace_line {
                self.lines.insert(*line_idx, candidate.clone());
                lines_updated = true;
            }
        }

        let safe_audible = if audible_sec.is_finite() {
            audible_sec.max(0.0)
        } else {
            0.0
        };
        let attempts_incremented = safe_audible >= DSP_WORD_CACHE_MIN_AUDIBLE_SEC;
        if attempts_incremented {
            self.attempts = self.attempts.saturating_add(1);
        }

        let covered_complete = self.lines.len().saturating_mul(100)
            >= eligible_lines.saturating_mul(DSP_WORD_CACHE_COMPLETE_PCT);
        if covered_complete || self.attempts >= DSP_WORD_CACHE_MAX_ATTEMPTS {
            self.complete = true;
        }

        let meets_min_lines = self.lines.len() >= DSP_WORD_CACHE_MIN_LINES;
        let meets_short_pct = self.lines.len().saturating_mul(100)
            >= eligible_lines.saturating_mul(DSP_WORD_CACHE_SHORT_PCT);
        let should_persist = meets_min_lines
            || meets_short_pct
            || (had_existing && lines_updated)
            || attempts_incremented;

        if should_persist {
            self.version = DSP_WORD_CACHE_VERSION;
            self.eligible_lines = eligible_lines;
            self.cached_at_unix = crate::config::now_unix_secs();
        }
        should_persist
    }
}

fn is_valid_dsp_cache_key(key: &str) -> bool {
    !key.is_empty()
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn dsp_word_cache_path(dir: &Path, key: &str) -> PathBuf {
    dir.join(format!("{key}.json"))
}

pub fn load_dsp_word_cache_in(dir: &Path, key: &str) -> Option<DspWordCacheEntry> {
    if !is_valid_dsp_cache_key(key) {
        return None;
    }
    let raw = std::fs::read_to_string(dsp_word_cache_path(dir, key)).ok()?;
    let entry: DspWordCacheEntry = serde_json::from_str(&raw).ok()?;
    if entry.version != DSP_WORD_CACHE_VERSION || !entry.chorus_templates.is_empty() {
        return None;
    }
    let now = crate::config::now_unix_secs();
    if entry.cached_at_unix <= 0
        || now.saturating_sub(entry.cached_at_unix) > DSP_WORD_CACHE_TTL_SECS
    {
        return None;
    }
    Some(entry)
}

pub fn save_dsp_word_cache_in(dir: &Path, key: &str, entry: &DspWordCacheEntry) {
    if !is_valid_dsp_cache_key(key) {
        return;
    }
    let _ = std::fs::create_dir_all(dir);
    if let Ok(json) = serde_json::to_vec(entry) {
        crate::config::write_file_atomic(&dsp_word_cache_path(dir, key), &json);
    }
}

pub fn delete_dsp_word_cache_in(dir: &Path, key: &str) {
    if !is_valid_dsp_cache_key(key) {
        return;
    }
    let _ = std::fs::remove_file(dsp_word_cache_path(dir, key));
}

// ================================================================
// 5. Onset Peak Picker, Monotonic DP Word Aligner & Chorus Propagator
// ================================================================

const LEARNER_MIN_WORDS: usize = 2;
const LEARNER_MAX_WORDS: usize = 32;
const LEARNER_PAD_SEC: f64 = 0.10;
const LEARNER_ENTRY_GRACE_SEC: f64 = 0.25;
const LEARNER_MIN_LINE_SPAN_SEC: f64 = 0.15;
const LEARNER_MAX_ACTIVE_FRAMES: usize = 1024;
const LEARNER_PRE_RING_LEN: usize = 12;
const LEARNER_MIN_MEAN_VOCAL_PROB: f32 = 0.40;
const LEARNER_PEAK_MIN_VOCAL_PROB: f32 = 0.30;
const LEARNER_PEAK_MAD_MULT: f32 = 1.25;
const LEARNER_PEAK_MIN_FLUX: f32 = 0.014;
const LEARNER_PEAK_NMS_HOPS: usize = 5; // 90ms @ 50 Hz (keep peaks separated by >= 5 hops)
// Half of the 2048-sample Hann window (21.3ms @ 48 kHz) plus ~15ms syllable-attack rise to flux peak.
const LEARNER_ONSET_LATENCY_SEC: f64 = 0.036;
const LEARNER_WORD0_LATE_MAX_SEC: f64 = 0.06;
const LEARNER_DP_MAX_WORD_GAP_SEC: f64 = 2.6;
const LEARNER_MIN_CONFIDENCE: f32 = 0.62;
const LEARNER_MAX_PEAKS_PER_WORD: f64 = 1.65;

#[derive(Debug, Clone)]
pub struct LearnedLineUpdate {
    pub line_idx: usize,
    pub chorus_key: Option<String>,
    pub timing: CachedLineWords,
}

#[derive(Debug, Clone, Copy)]
struct OnsetPeak {
    frame_idx: usize,
    lyric_t: f64,
    flux: f32,
}

#[derive(Debug, Clone, Copy)]
struct DpCandidate {
    lyric_t: f64,
    is_peak: bool,
    norm_flux: f64,
}

fn median_f32(vals: &mut [f32]) -> f32 {
    if vals.is_empty() {
        return 0.0;
    }
    vals.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let mid = vals.len() / 2;
    if vals.len() % 2 == 1 {
        vals[mid]
    } else {
        0.5 * (vals[mid - 1] + vals[mid])
    }
}

fn pick_onset_peaks(frames: &[(f64, VocalFrame)]) -> Vec<OnsetPeak> {
    if frames.len() < 3 {
        return Vec::new();
    }
    // Weight spectral onset flux by vocal probability so low-vocal drum/snare transients
    // are attenuated while true sung syllable attacks stand out cleanly.
    let fluxes: Vec<f32> = frames
        .iter()
        .map(|(_, f)| {
            if f.onset_flux.is_finite() && f.vocal_prob.is_finite() {
                f.onset_flux.max(0.0) * f.vocal_prob.clamp(0.0, 1.0)
            } else {
                0.0
            }
        })
        .collect();
    let mut scratch = fluxes.clone();
    let median = median_f32(&mut scratch);
    for (dst, &fx) in scratch.iter_mut().zip(fluxes.iter()) {
        *dst = (fx - median).abs();
    }
    let mad = median_f32(&mut scratch);
    let threshold = (median + LEARNER_PEAK_MAD_MULT * mad).max(LEARNER_PEAK_MIN_FLUX);

    let mut raw_peaks: Vec<OnsetPeak> = Vec::new();
    for i in 1..(frames.len() - 1) {
        let vp = frames[i].1.vocal_prob.clamp(0.0, 1.0);
        let fx = fluxes[i];
        if vp >= LEARNER_PEAK_MIN_VOCAL_PROB
            && fx > threshold
            && fx >= fluxes[i - 1]
            && fx > fluxes[i + 1]
        {
            raw_peaks.push(OnsetPeak {
                frame_idx: i,
                lyric_t: (frames[i].0 - LEARNER_ONSET_LATENCY_SEC).max(0.0),
                flux: fx,
            });
        }
    }

    // Greedy non-maximum suppression within 90ms (5 hops), keeping the stronger peak.
    raw_peaks.sort_by(|a, b| {
        b.flux
            .partial_cmp(&a.flux)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.frame_idx.cmp(&b.frame_idx))
    });
    let mut kept: Vec<OnsetPeak> = Vec::new();
    for cand in raw_peaks {
        if kept
            .iter()
            .all(|k| k.frame_idx.abs_diff(cand.frame_idx) >= LEARNER_PEAK_NMS_HOPS)
        {
            kept.push(cand);
        }
    }
    kept.sort_by(|a, b| {
        a.lyric_t
            .partial_cmp(&b.lyric_t)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    kept
}

/// Trims unmistakable post-line silence/dead-air inside `[line_start, default_end]` without ever
/// extending past `default_end` into melodic guitar/sax fills (Bolero/Ballad).
fn detect_vocal_active_end(
    frames: &[(f64, VocalFrame)],
    line_start: f64,
    default_end: f64,
    total_syll: usize,
) -> f64 {
    let in_line: Vec<(f64, VocalFrame)> = frames
        .iter()
        .copied()
        .filter(|&(t, _)| t >= line_start && t <= default_end)
        .collect();
    if in_line.len() < 12 {
        return default_end;
    }

    let mut e_vals: Vec<f32> = in_line
        .iter()
        .map(|(_, f)| {
            if f.vocal_energy.is_finite() {
                f.vocal_energy.clamp(0.0, 1.0)
            } else {
                0.0
            }
        })
        .collect();
    e_vals.sort_by(|a, b| a.total_cmp(b));
    let p90_idx = ((e_vals.len() - 1) as f64 * 0.90).round() as usize;
    let peak_e = e_vals[p90_idx];
    if peak_e < 0.02 {
        return default_end;
    }

    let min_span = (0.14 * total_syll.max(2) as f64)
        .max(0.55)
        .min((default_end - line_start).max(0.55));

    // Scan backward from `default_end`: trim ONLY if the tail has >= 0.55s of unmistakable
    // non-vocal quiet (`vocal_prob < 0.28` AND `vocal_energy < 0.14 * peak_e`).
    let mut quiet_tail_frames = 0usize;
    let mut last_vocal_t = default_end;
    for &(t, f) in in_line.iter().rev() {
        let vp = f.vocal_prob.clamp(0.0, 1.0);
        let ve = if f.vocal_energy.is_finite() {
            f.vocal_energy.clamp(0.0, 1.0)
        } else {
            0.0
        };
        if vp < 0.28 && ve < (0.14 * peak_e).max(0.02) {
            quiet_tail_frames += 1;
        } else {
            last_vocal_t = t;
            break;
        }
    }
    if quiet_tail_frames >= 28 {
        (last_vocal_t + 0.16).clamp(line_start + min_span, default_end)
    } else {
        default_end
    }
}

/// Only confirmed, bounded *internal* quiet stretches affect the retrospective
/// prior. Relative energy and vocal probability must both be low; isolated
/// dropouts, missing samples, intro/outro and off-center weak voice do not count.
fn internal_vocal_pauses(frames: &[(f64, VocalFrame)], start: f64, end: f64) -> Vec<(f64, f64)> {
    let in_line: Vec<_> = frames.iter().filter(|(t, _)| *t >= start && *t <= end).collect();
    let mut energies: Vec<_> = in_line.iter().map(|(_, f)| f.vocal_energy)
        .filter(|e| e.is_finite() && *e >= 0.0).collect();
    if energies.len() < 20 { return Vec::new(); }
    energies.sort_by(f32::total_cmp);
    let reference = energies[(energies.len() - 1) * 9 / 10];
    if reference < 0.05 { return Vec::new(); }
    let quiet = |f: &VocalFrame| (0.0..0.28).contains(&f.vocal_prob)
        && (0.0..reference * 0.14).contains(&f.vocal_energy);
    let active = |f: &VocalFrame| (0.55..=1.0).contains(&f.vocal_prob)
        && (reference * 0.30..=1.0).contains(&f.vocal_energy);
    let mut pauses = Vec::new();
    let mut i = 0;
    while i < in_line.len() {
        if !quiet(&in_line[i].1) { i += 1; continue; }
        let first = i;
        while i < in_line.len() && quiet(&in_line[i].1) { i += 1; }
        // Require vocal evidence on both sides and continuous frame coverage.
        if first < 8 || i + 8 > in_line.len() || i - first < 12 { continue; }
        let neighborhood = &in_line[first-8..i+8];
        if !neighborhood.windows(2).all(|w| { let dt = w[1].0-w[0].0; dt > 0.0 && dt <= 0.045 })
            || !in_line[first-8..first].iter().all(|(_, f)| active(f))
            || !in_line[i..i+8].iter().all(|(_, f)| active(f)) { continue; }
        let (a, b) = (in_line[first].0, in_line[i].0);
        if b-a >= 0.20 { pauses.push((a,b)); }
    }
    if pauses.iter().map(|(a,b)| b-a).sum::<f64>() > (end-start)*0.45 {
        pauses.clear();
    }
    pauses
}

fn pause_warped_prior(start: f64, end: f64, weights: &[f64], pauses: &[(f64, f64)]) -> Vec<f64> {
    let active_span = end-start-pauses.iter().map(|(a,b)| b-a).sum::<f64>();
    let total: f64 = weights.iter().map(|w| w.max(0.5)).sum();
    let mut acc = 0.0;
    weights.iter().map(|w| {
        let mut t = start + acc/total*active_span;
        acc += w.max(0.5);
        for &(a,b) in pauses {
            if t >= a { t += b-a; }
        }
        t
    }).collect()
}

fn align_line_words_dp(
    bounds: (f64, f64),
    sylls: &[usize],
    word_weights: &[f64],
    word_has_pause: &[bool],
    peaks: &[OnsetPeak],
    mean_vocal_prob: f32,
    pauses: &[(f64, f64)],
) -> Option<CachedLineWords> {
    let (line_start, line_end) = bounds;
    let m = sylls.len();
    let line_span = line_end - line_start;
    if !(LEARNER_MIN_WORDS..=LEARNER_MAX_WORDS).contains(&m)
        || word_weights.len() != m
        || word_has_pause.len() != m
        || word_weights.iter().any(|w| !w.is_finite() || *w <= 0.0)
        || !line_span.is_finite()
        || line_span <= LEARNER_MIN_LINE_SPAN_SEC
    {
        return None;
    }

    // Dense peaks do not establish a word count: abstain rather than cache
    // a potentially shifted sequence (multi-syllable words or percussion).
    if peaks.len() as f64 > m as f64 * LEARNER_MAX_PEAKS_PER_WORD { return None; }
    let exp_t = pause_warped_prior(line_start, line_end, word_weights, pauses);
    let avg_step = (line_span / m as f64).clamp(0.14, 0.80);

    let max_flux = peaks.iter().map(|p| p.flux).fold(0.0f32, f32::max);
    let mut cands_per_word: Vec<Vec<DpCandidate>> = Vec::with_capacity(m);
    for (i, &et) in exp_t.iter().enumerate() {
        let local_step = if i + 1 < m {
            (exp_t[i + 1] - et).clamp(0.14, 0.85)
        } else {
            (line_end - et).clamp(0.14, 0.85)
        };
        let win_sec = if i == 0 {
            LEARNER_WORD0_LATE_MAX_SEC
        } else {
            // Allow wider search when preceding word had a comma/pause or on slow phrases,
            // while keeping rapid rap/pop syllables tight enough to avoid stealing neighbors.
            let mult = if word_has_pause[i - 1] { 1.65 } else { 1.15 };
            (local_step * mult).clamp(0.22, 0.75).min(line_span * 0.35)
        };
        let mut cands = Vec::new();
        for p in peaks {
            let in_window = if i == 0 {
                p.lyric_t >= line_start - 0.04 && p.lyric_t <= line_start + LEARNER_WORD0_LATE_MAX_SEC
            } else {
                p.lyric_t <= line_end - 0.02 && (p.lyric_t - et).abs() <= win_sec
            };
            if in_window {
                let norm_flux = if max_flux > 0.0 {
                    (p.flux / max_flux).clamp(0.0, 1.0) as f64
                } else {
                    0.0
                };
                cands.push(DpCandidate {
                    lyric_t: p.lyric_t,
                    is_peak: true,
                    norm_flux,
                });
            }
        }
        cands.push(DpCandidate {
            lyric_t: et,
            is_peak: false,
            norm_flux: 0.0,
        });
        cands_per_word.push(cands);
    }

    // Scale position residual by local word step (not total line span!) so an unstressed word
    // in a fast 14-word rap line never steals the next stressed word's onset peak.
    let node_cost = |i: usize, c: DpCandidate| -> f64 {
        let local_step = if i + 1 < m {
            (exp_t[i + 1] - exp_t[i]).clamp(0.14, 0.85)
        } else {
            avg_step
        };
        let resid = ((c.lyric_t - exp_t[i]).abs() / local_step).min(3.0);
        let fallback = if c.is_peak {
            0.0
        } else if i == 0 {
            0.03
        } else {
            0.14
        };
        let bonus = if c.is_peak { 0.34 * c.norm_flux } else { 0.0 };
        let pos_w = if i == 0 { 0.58 } else { 0.44 };
        pos_w * resid + fallback - bonus
    };

    let mut dp: Vec<Vec<f64>> = Vec::with_capacity(m);
    let mut back: Vec<Vec<usize>> = Vec::with_capacity(m);

    dp.push(
        cands_per_word[0]
            .iter()
            .map(|&c| node_cost(0, c))
            .collect(),
    );
    back.push(vec![0; cands_per_word[0].len()]);

    for i in 1..m {
        let min_gap = (0.08 * sylls[i - 1].max(1) as f64).max(0.07);
        let max_gap = if i + 1 == m {
            f64::INFINITY
        } else if word_has_pause[i - 1] {
            3.2
        } else {
            LEARNER_DP_MAX_WORD_GAP_SEC
        };
        let exp_gap = (exp_t[i] - exp_t[i - 1]).max(0.08);
        let prev_has_pause = word_has_pause[i - 1];

        let mut cur_dp = vec![f64::INFINITY; cands_per_word[i].len()];
        let mut cur_back = vec![0usize; cands_per_word[i].len()];

        for (ci, &cc) in cands_per_word[i].iter().enumerate() {
            let mut best_prev_cost = f64::INFINITY;
            let mut best_pi = 0usize;
            for (pi, &pc) in cands_per_word[i - 1].iter().enumerate() {
                let prev_cost = dp[i - 1][pi];
                if !prev_cost.is_finite() {
                    continue;
                }
                let gap = cc.lyric_t - pc.lyric_t;
                if gap >= min_gap && gap <= max_gap {
                    let x = (gap / exp_gap).ln().abs().min(1.6);
                    // Huber (delta 0.35), linear for large outliers. Preserve
                    // modest local deviations instead of spreading error.
                    let dur_ratio_err = if x <= 0.35 { x*x/0.70 } else { x-0.175 };
                    let dur_w = if prev_has_pause && gap > exp_gap {
                        0.08
                    } else {
                        0.36
                    };
                    let trans_cost = prev_cost + dur_w * dur_ratio_err;
                    if trans_cost < best_prev_cost {
                        best_prev_cost = trans_cost;
                        best_pi = pi;
                    }
                }
            }
            if best_prev_cost.is_finite() {
                cur_dp[ci] = best_prev_cost + node_cost(i, cc);
                cur_back[ci] = best_pi;
            }
        }
        dp.push(cur_dp);
        back.push(cur_back);
    }

    let (mut best_idx, &best_cost) = dp[m - 1]
        .iter()
        .enumerate()
        .min_by(|a, b| a.1.partial_cmp(b.1).unwrap_or(std::cmp::Ordering::Equal))?;
    if !best_cost.is_finite() {
        return None;
    }

    let mut chosen = vec![cands_per_word[m - 1][best_idx]; m];
    for i in (1..m).rev() {
        best_idx = back[i][best_idx];
        chosen[i - 1] = cands_per_word[i - 1][best_idx];
    }

    let peak_hits = chosen.iter().filter(|c| c.is_peak).count() as f32;
    let peak_hit_ratio = peak_hits / (m as f32);
    // Word zero is already anchored by the source line, and need not have a
    // distinct detected attack. Demand evidence for the inferred interior.
    let interior_hits = chosen[1..].iter().filter(|c| c.is_peak).count();
    if interior_hits as f64 / ((m - 1) as f64) < 0.80 { return None; }
    let mean_norm_residual = ((chosen
        .iter()
        .enumerate()
        .map(|(i, c)| (c.lyric_t - exp_t[i]).abs() / line_span)
        .sum::<f64>()
        / (m as f64)) as f32)
        .clamp(0.0, 1.0);
    let confidence =
        (0.45 * peak_hit_ratio + 0.35 * mean_vocal_prob + 0.20 * (1.0 - mean_norm_residual))
            .clamp(0.0, 1.0);
    if !confidence.is_finite()
        || confidence
            .partial_cmp(&LEARNER_MIN_CONFIDENCE)
            .is_none_or(std::cmp::Ordering::is_lt)
    {
        return None;
    }

    let mut rel_starts: Vec<u32> = Vec::with_capacity(m);
    for (i, c) in chosen.iter().enumerate() {
        let mut rel_s = ((c.lyric_t - line_start).max(0.0) * 1000.0).round() as u32;
        if i > 0 {
            let min_s = rel_starts[i - 1].saturating_add(45);
            if rel_s < min_s {
                rel_s = min_s;
            }
        }
        rel_starts.push(rel_s);
    }

    // Ruling #1: final word rel_end_ms carries the source line's full vocal span.
    let span_ms = (line_span.max(0.0) * 1000.0).round() as u32;
    if rel_starts.last()?.saturating_add(60) > span_ms { return None; }
    let mut words: Vec<(u32, u32)> = Vec::with_capacity(m);
    for (i, &rel_s) in rel_starts.iter().enumerate() {
        let rel_e = if i + 1 < m {
            rel_starts[i + 1]
        } else {
            span_ms
        };
        words.push((rel_s, rel_e));
    }

    Some(CachedLineWords { confidence, words })
}

pub struct SyllableWordLearner {
    lines: Vec<SyncedLine>,
    syllables_per_line: Vec<Vec<usize>>,
    word_weights_per_line: Vec<Vec<f64>>,
    word_pauses_per_line: Vec<Vec<bool>>,
    chorus_keys: Vec<Option<String>>,
    eligible: Vec<bool>,
    best_confidences: HashMap<usize, f32>,
    active_line_idx: Option<usize>,
    active_frames: Vec<(f64, VocalFrame)>,
    pre_ring: VecDeque<(f64, VocalFrame)>,
    prev_media_t: Option<f64>,
    prev_lyric_t: Option<f64>,
    audible_sec: f64,
}

impl SyllableWordLearner {
    pub fn new(
        lines: Vec<SyncedLine>,
        words_per_line: Vec<Vec<String>>,
        already_learned: &HashMap<usize, f32>,
    ) -> Self {
        let mut syllables_per_line = Vec::with_capacity(lines.len());
        let mut word_weights_per_line = Vec::with_capacity(lines.len());
        let mut word_pauses_per_line = Vec::with_capacity(lines.len());
        let mut chorus_keys = Vec::with_capacity(lines.len());
        let mut eligible = Vec::with_capacity(lines.len());

        for (i, line) in lines.iter().enumerate() {
            let words = words_per_line.get(i).map(Vec::as_slice).unwrap_or(&[]);
            let line_is_vn = crate::align::text_looks_vietnamese(&line.text)
                && !line.text.chars().any(crate::lrc::is_cjk_char);
            let sylls: Vec<usize> = words
                .iter()
                .map(|w| estimate_word_syllables(w, line_is_vn))
                .collect();
            let pauses: Vec<bool> = words
                .iter()
                .map(|w| w.ends_with([',', ';', ':', '.', '!', '?', '—', '–', '…', '，', '。']))
                .collect();
            // Blend syllable count with character length + punctuation pause bonus so short
            // English function words ("I", "a", "to") don't crowd multi-syllable content words,
            // while Vietnamese monosyllables retain balanced rhythmic spacing.
            let weights: Vec<f64> = words
                .iter()
                .zip(sylls.iter().zip(pauses.iter()))
                .map(|(w, (&s, &p))| {
                    let pause_bonus = if p { 2.2 } else { 0.0 };
                    let char_w = (w.chars().count() as f64 * 0.85 + 1.5 + pause_bonus).max(2.2);
                    let syll_w = (s.max(1) as f64 * 2.4 + 1.0 + pause_bonus).max(2.2);
                    if line_is_vn {
                        crate::lrc::vietnamese_duration_weight(w, if p { 2.4 } else { 0.0 })
                    } else {
                        0.5 * char_w + 0.5 * syll_w
                    }
                })
                .collect();

            let valid_span = line.start_time.is_finite()
                && line.end_time.is_finite()
                && line.end_time > line.start_time + LEARNER_MIN_LINE_SPAN_SEC;
            let is_eligible = valid_span
                && (LEARNER_MIN_WORDS..=LEARNER_MAX_WORDS).contains(&words.len());

            syllables_per_line.push(sylls);
            word_weights_per_line.push(weights);
            word_pauses_per_line.push(pauses);
            chorus_keys.push(normalized_chorus_key(&line.text));
            eligible.push(is_eligible);
        }

        Self {
            lines,
            syllables_per_line,
            word_weights_per_line,
            word_pauses_per_line,
            chorus_keys,
            eligible,
            best_confidences: already_learned
                .iter()
                .filter(|(_, &c)| c.is_finite())
                .map(|(&k, &v)| (k, v))
                .collect(),
            active_line_idx: None,
            active_frames: Vec::with_capacity(256),
            pre_ring: VecDeque::with_capacity(LEARNER_PRE_RING_LEN + 2),
            prev_media_t: None,
            prev_lyric_t: None,
            audible_sec: 0.0,
        }
    }

    pub fn reset_active_line(&mut self) {
        self.active_line_idx = None;
        self.active_frames.clear();
        self.pre_ring.clear();
        self.prev_media_t = None;
        self.prev_lyric_t = None;
    }

    #[cfg(test)]
    pub fn eligible_line_count(&self) -> usize {
        self.eligible.iter().filter(|&&e| e).count()
    }

    pub fn audible_sec(&self) -> f64 {
        self.audible_sec
    }

    fn try_arm_line(&mut self, start_from: usize, mapped_lyric_t: f64) {
        let first = if start_from < self.lines.len() {
            start_from
        } else {
            return;
        };
        for idx in first..self.lines.len() {
            let line = &self.lines[idx];
            if line.start_time - LEARNER_PAD_SEC > mapped_lyric_t {
                break;
            }
            if !self.eligible[idx] {
                continue;
            }
            if self
                .best_confidences
                .get(&idx)
                .is_some_and(|&prev| prev + DSP_WORD_CACHE_UPGRADE_MARGIN > 1.0 + 1e-5)
            {
                continue;
            }
            let entry_lo = line.start_time - LEARNER_PAD_SEC;
            let entry_hi = (line.start_time + LEARNER_ENTRY_GRACE_SEC).min(line.end_time);
            if mapped_lyric_t >= entry_lo && mapped_lyric_t <= entry_hi {
                self.active_line_idx = Some(idx);
                self.active_frames.clear();
                for &(pt, pf) in &self.pre_ring {
                    if pt >= entry_lo && pt <= mapped_lyric_t {
                        self.active_frames.push((pt, pf));
                    }
                }
                break;
            }
        }
    }

    pub fn push_frame(
        &mut self,
        frame: VocalFrame,
        mapped_lyric_t: f64,
        pause_gate_holding: bool,
    ) -> Option<LearnedLineUpdate> {
        if !frame.media_t.is_finite()
            || !mapped_lyric_t.is_finite()
            || !frame.vocal_prob.is_finite()
        {
            self.reset_active_line();
            return None;
        }
        if frame.is_audible_audio {
            self.audible_sec += TEMPLATE_BIN_SEC;
        }

        let mut jumped = false;
        if let Some(pm) = self.prev_media_t {
            let step = frame.media_t - pm;
            if (step - TEMPLATE_BIN_SEC).abs() > SEEK_DISCONTINUITY_SEC || step < -0.05 {
                jumped = true;
            }
        }
        if let Some(pl) = self.prev_lyric_t {
            let step = mapped_lyric_t - pl;
            if step.abs() > SEEK_DISCONTINUITY_SEC || step < -0.05 {
                jumped = true;
            }
        }
        if jumped {
            self.active_line_idx = None;
            self.active_frames.clear();
            self.pre_ring.clear();
        }
        self.prev_media_t = Some(frame.media_t);
        self.prev_lyric_t = Some(mapped_lyric_t);

        if !frame.is_audible_audio || pause_gate_holding {
            self.active_line_idx = None;
            self.active_frames.clear();
            self.pre_ring.clear();
            return None;
        }

        if self.pre_ring.len() >= LEARNER_PRE_RING_LEN {
            self.pre_ring.pop_front();
        }
        self.pre_ring.push_back((mapped_lyric_t, frame));

        if let Some(idx) = self.active_line_idx {
            let line_start = self.lines[idx].start_time;
            let line_end = self.lines[idx].end_time;
            if mapped_lyric_t < line_start - LEARNER_PAD_SEC {
                self.active_line_idx = None;
                self.active_frames.clear();
                return None;
            }
            if mapped_lyric_t <= line_end + LEARNER_PAD_SEC + 0.025
                && self.active_frames.len() < LEARNER_MAX_ACTIVE_FRAMES
            {
                self.active_frames.push((mapped_lyric_t, frame));
            }
            if mapped_lyric_t >= line_end + LEARNER_PAD_SEC {
                let frames = std::mem::take(&mut self.active_frames);
                self.active_line_idx = None;
                let res = self.finalize_line(idx, &frames);
                self.try_arm_line(idx + 1, mapped_lyric_t);
                return res;
            }
            return None;
        }

        // Only begin harvesting when entering near the start of an eligible line.
        let first = self
            .lines
            .partition_point(|l| l.end_time + LEARNER_PAD_SEC < mapped_lyric_t);
        self.try_arm_line(first, mapped_lyric_t);

        None
    }

    fn finalize_line(
        &mut self,
        line_idx: usize,
        frames: &[(f64, VocalFrame)],
    ) -> Option<LearnedLineUpdate> {
        let line = &self.lines[line_idx];
        let total_syll: usize = self.syllables_per_line[line_idx].iter().sum();
        let eff_end = detect_vocal_active_end(frames, line.start_time, line.end_time, total_syll);
        let eff_span = eff_end - line.start_time;
        let active_slice: Vec<(f64, VocalFrame)> = frames
            .iter()
            .copied()
            .filter(|&(t, _)| t >= line.start_time - 0.04 && t <= eff_end + 0.04)
            .collect();
        let min_frames = (eff_span * 25.0).max(3.0) as usize;
        if active_slice.len() < min_frames {
            return None;
        }

        let mean_vocal_prob = active_slice
            .iter()
            .map(|(_, f)| f.vocal_prob.clamp(0.0, 1.0))
            .sum::<f32>()
            / (active_slice.len() as f32);
        if !mean_vocal_prob.is_finite()
            || mean_vocal_prob
                .partial_cmp(&LEARNER_MIN_MEAN_VOCAL_PROB)
                .is_none_or(std::cmp::Ordering::is_lt)
        {
            return None;
        }

        let peaks = pick_onset_peaks(&active_slice);
        let pauses = internal_vocal_pauses(&active_slice, line.start_time, eff_end);
        let timing = align_line_words_dp(
            (line.start_time, eff_end),
            &self.syllables_per_line[line_idx],
            &self.word_weights_per_line[line_idx],
            &self.word_pauses_per_line[line_idx],
            &peaks,
            mean_vocal_prob,
            &pauses,
        )?;

        if !timing.confidence.is_finite() {
            return None;
        }
        if let Some(&prev_best) = self.best_confidences.get(&line_idx) {
            if prev_best.is_finite()
                && (timing.confidence - prev_best)
                    .partial_cmp(&(DSP_WORD_CACHE_UPGRADE_MARGIN - 1e-5))
                    .is_none_or(std::cmp::Ordering::is_lt)
            {
                return None;
            }
        }

        self.best_confidences.insert(line_idx, timing.confidence);
        Some(LearnedLineUpdate {
            line_idx,
            chorus_key: self.chorus_keys[line_idx].clone(),
            timing,
        })
    }
}

/// Apply only the observed line. Identical text is not evidence of identical phrasing.
pub fn apply_learned_line_to_lyrics(
    lines: &[SyncedLine],
    bubbles: &mut [LyricWordBubble],
    update: &LearnedLineUpdate,
) -> Vec<usize> {
    if crate::lrc::apply_line_relative_word_timings(lines, bubbles, update.line_idx, &update.timing.words) {
        vec![update.line_idx]
    } else {
        Vec::new()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;

    fn gen_centered_vocal_with_side_music(sr: u32, dur_sec: f32, f0: f32) -> Vec<f32> {
        let n = (sr as f32 * dur_sec) as usize;
        let mut out = Vec::with_capacity(n * 2);
        let mut rng: u32 = 0x1234_5678;
        for i in 0..n {
            let t = i as f32 / sr as f32;
            // 4 Hz syllable modulation + harmonic vocal stack (F0..5*F0)
            let syll = 0.55 + 0.45 * (TAU * 4.0 * t).sin();
            let vib = 1.0 + 0.012 * (TAU * 5.5 * t).sin();
            let ph = TAU * f0 * vib * t;
            let vocal = syll
                * (0.42 * ph.sin()
                    + 0.30 * (2.0 * ph).sin()
                    + 0.22 * (3.0 * ph).sin()
                    + 0.14 * (4.0 * ph).sin()
                    + 0.08 * (5.0 * ph).sin())
                * 0.32;
            // -12 dB stereo side accompaniment
            rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
            let noise = ((rng >> 9) as f32 / (1u32 << 23) as f32) * 2.0 - 1.0;
            let side = noise * 0.05;
            out.push((vocal + side).clamp(-1.0, 1.0));
            out.push((vocal - side).clamp(-1.0, 1.0));
        }
        out
    }

    fn gen_stereo_drums_and_subbass(sr: u32, dur_sec: f32) -> Vec<f32> {
        let n = (sr as f32 * dur_sec) as usize;
        let mut out = Vec::with_capacity(n * 2);
        let mut rng: u32 = 0x9E37_79B9;
        for i in 0..n {
            let t = i as f32 / sr as f32;
            // Sub-bass kick (70 Hz)
            let sub = 0.35 * (TAU * 70.0 * t).sin();
            // Wide side-panned broadband snare/percussion
            rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
            let noise = ((rng >> 9) as f32 / (1u32 << 23) as f32) * 2.0 - 1.0;
            let hit = if (t * 2.0).fract() < 0.12 { 0.35 } else { 0.14 };
            let side = noise * hit;
            out.push((sub + side).clamp(-1.0, 1.0));
            out.push((sub - side).clamp(-1.0, 1.0));
        }
        out
    }

    fn gen_mono_vocal(sr: u32, dur_sec: f32, f0: f32) -> Vec<f32> {
        let n = (sr as f32 * dur_sec) as usize;
        let mut out = Vec::with_capacity(n * 2);
        for i in 0..n {
            let t = i as f32 / sr as f32;
            let syll = 0.55 + 0.45 * (TAU * 4.2 * t).sin();
            let ph = TAU * f0 * t;
            let v = syll
                * (0.45 * ph.sin()
                    + 0.30 * (2.0 * ph).sin()
                    + 0.20 * (3.0 * ph).sin()
                    + 0.12 * (4.0 * ph).sin())
                * 0.35;
            out.push(v);
            out.push(v);
        }
        out
    }

    #[test]
    fn test_vocal_frontend_separates_centered_singing_from_stereo_drums_and_silence() {
        let sr = 48_000;
        let mut fe = VocalFrontEnd::new(sr);
        let mut frames = Vec::new();

        // 1. Stereo drums & sub-bass -> audible, low vocal_prob
        let drums = gen_stereo_drums_and_subbass(sr, 2.5);
        fe.push_stereo_interleaved(&drums, 2.5, &mut frames);
        assert!(
            frames.len() >= 100,
            "Expected ~125 20ms frames, got {}",
            frames.len()
        );
        let tail_drums = &frames[frames.len() / 2..];
        let mut tracker = crate::prosody::ProsodyTracker::new(false);
        let peak = tail_drums
            .iter()
            .map(|&f| tracker.update(f).stress)
            .fold(0f32, f32::max);
        assert!(peak < 0.25, "unexpected drum stress {peak}");
        let mean_drum_vp: f32 =
            tail_drums.iter().map(|f| f.vocal_prob).sum::<f32>() / tail_drums.len() as f32;
        assert!(
            tail_drums.iter().all(|f| f.is_audible_audio),
            "Audible drums should set is_audible_audio = true"
        );
        assert!(
            mean_drum_vp <= 0.25,
            "Stereo drums/sub-bass should have low vocal_prob <= 0.25, got {mean_drum_vp:.3}"
        );

        // 2. Centered harmonic singing with -12 dB stereo accompaniment -> high vocal_prob & energy
        frames.clear();
        let vocal = gen_centered_vocal_with_side_music(sr, 2.5, 260.0);
        fe.push_stereo_interleaved(&vocal, 5.0, &mut frames);
        let tail_vocal = &frames[frames.len() / 2..];
        let mean_vocal_vp: f32 =
            tail_vocal.iter().map(|f| f.vocal_prob).sum::<f32>() / tail_vocal.len() as f32;
        let mean_vocal_en: f32 =
            tail_vocal.iter().map(|f| f.vocal_energy).sum::<f32>() / tail_vocal.len() as f32;
        assert!(
            mean_vocal_vp >= 0.70,
            "Centered singing should yield vocal_prob >= 0.70, got {mean_vocal_vp:.3}"
        );
        assert!(
            mean_vocal_en >= 0.35,
            "Centered singing should yield vocal_energy >= 0.35, got {mean_vocal_en:.3}"
        );

        // 3. Digital silence -> is_audible_audio == false, vocal_prob == 0, vocal_energy == 0
        frames.clear();
        let silence = vec![0.0f32; sr as usize]; // 0.5s stereo
        fe.push_stereo_interleaved(&silence, 5.5, &mut frames);
        let last = frames.last().expect("Expected silence frames");
        assert!(!last.is_audible_audio);
        assert_eq!(last.vocal_prob, 0.0);
        assert_eq!(last.vocal_energy, 0.0);
    }

    #[test]
    fn test_vocal_frontend_mono_track_bypass() {
        let sr = 48_000;
        let mut fe = VocalFrontEnd::new(sr);
        let mut frames = Vec::new();
        let mono = gen_mono_vocal(sr, 2.2, 310.0);
        fe.push_stereo_interleaved(&mono, 2.2, &mut frames);
        let tail = &frames[frames.len() / 2..];
        let mean_vp: f32 = tail.iter().map(|f| f.vocal_prob).sum::<f32>() / tail.len() as f32;
        assert!(
            mean_vp >= 0.70,
            "Mono singing must bypass Mid-Side cancellation cleanly, got {mean_vp:.3}"
        );
    }

    #[test]
    fn test_vocal_frontend_sanitizes_nan_inf_and_odd_length() {
        let sr = 48_000;
        let mut fe = VocalFrontEnd::new(sr);
        let mut dirty = vec![0.1f32; 4097]; // odd length
        dirty[0] = f32::NAN;
        dirty[1] = f32::INFINITY;
        dirty[2] = f32::NEG_INFINITY;
        dirty[1000] = f32::NAN;
        let mut frames = Vec::new();
        fe.push_stereo_interleaved(&dirty, 0.1, &mut frames);
        assert!(!frames.is_empty());
        for f in &frames {
            assert!(f.vocal_prob.is_finite() && (0.0..=1.0).contains(&f.vocal_prob));
            assert!(f.vocal_energy.is_finite() && (0.0..=1.0).contains(&f.vocal_energy));
            assert!(f.onset_flux.is_finite() && f.onset_flux >= 0.0);
        }
    }

    fn make_synthetic_lines(intervals: &[(f64, f64)]) -> Vec<crate::lrc::SyncedLine> {
        intervals
            .iter()
            .enumerate()
            .map(|(i, &(s, e))| crate::lrc::SyncedLine {
                start_time: s,
                end_time: e,
                text: format!("line {i}"),
                secondary: None,
                word_start_idx: 0,
                word_end_idx: 0,
            })
            .collect()
    }

    fn synth_vocal_prob_from_intervals(t: f64, intervals: &[(f64, f64)]) -> f32 {
        for &(s, e) in intervals {
            if t >= s && t <= e {
                return 0.86;
            }
        }
        0.08
    }

    #[test]
    fn test_live_aligner_locks_long_mv_intro_within_250ms() {
        // Distinctive non-periodic phrase intervals starting at lyric_t = 4.0s
        let intervals = vec![
            (4.0, 6.8),
            (8.4, 11.9),
            (13.1, 15.6),
            (19.2, 23.0),
            (24.0, 26.4),
            (28.8, 33.5),
            (36.0, 39.2),
            (41.5, 45.0),
            (50.0, 54.0),
        ];
        let lines = make_synthetic_lines(&intervals);
        let tpl = VocalMaskTemplate::from_lines(&lines, 90.0);
        let mut aligner = LiveDspAligner::new(tpl, 4.0, 0.0, false);

        // Simulated MV with +14.2s extra intro => offset = lyric_t - media_t = -14.2s
        let true_offset = -14.2;
        let mut locked: Option<DspLockUpdate> = None;
        for step in 0..2200 {
            let media_t = step as f64 * 0.02; // 0..44s
            let lyric_t = media_t + true_offset;
            let vp = synth_vocal_prob_from_intervals(lyric_t, &intervals);
            let frame = VocalFrame {
                raw_vocal_prob: 0.,
                vocal_rms: 0.,
                f0_hz: None,
                media_t,
                is_audible_audio: true,
                vocal_prob: vp,
                vocal_energy: vp,
                onset_flux: 0.0,
            };
            if let Some(upd) = aligner.push_frame(frame) {
                if upd.kind == DspLockKind::IntroLock {
                    locked = Some(upd);
                    break;
                }
            }
        }
        let upd = locked.expect("Expected IntroLock on +14.2s MV intro");
        assert!(
            (upd.offset_sec - true_offset).abs() <= 0.25,
            "Expected intro lock near {true_offset:.2}s, got {:.3}s",
            upd.offset_sec
        );
    }

    #[test]
    fn test_live_aligner_mid_song_never_jumps_beyond_4s_on_repeated_chorus() {
        // Identical chorus pattern at 20..40s and 60..80s
        let chorus = [(0.0, 2.5), (3.8, 7.2), (8.5, 11.0), (13.4, 17.5)];
        let mut intervals = Vec::new();
        for &(s, e) in &chorus {
            intervals.push((20.0 + s, 20.0 + e));
        }
        for &(s, e) in &chorus {
            intervals.push((60.0 + s, 60.0 + e));
        }
        let lines = make_synthetic_lines(&intervals);
        let tpl = VocalMaskTemplate::from_lines(&lines, 100.0);
        let mut aligner = LiveDspAligner::new(tpl, 20.0, 0.0, true);

        let true_offset = 1.1;
        let mut updates = Vec::new();
        for step in 0..1200 {
            let media_t = 58.0 + step as f64 * 0.02; // 58..82s
            let vp = synth_vocal_prob_from_intervals(media_t + true_offset, &intervals);
            if let Some(upd) = aligner.push_frame(VocalFrame {
                raw_vocal_prob: 0.,
                vocal_rms: 0.,
                f0_hz: None,
                media_t,
                is_audible_audio: true,
                vocal_prob: vp,
                vocal_energy: vp,
                onset_flux: 0.0,
            }) {
                assert!(
                    upd.offset_sec.abs() <= 4.0,
                    "Mid-song mode MUST NEVER jump beyond +-4.0s, got {:.2}s",
                    upd.offset_sec
                );
                updates.push(upd);
            }
        }
        let last = updates.last().expect("Expected mid-song refinement update");
        assert!(
            (last.offset_sec - true_offset).abs() <= 0.25,
            "Expected mid-song refinement near +{true_offset:.2}s, got {:.3}s",
            last.offset_sec
        );
    }

    #[test]
    fn test_live_aligner_seek_flushes_buffer_and_hysteresis_blocks_micro_jitter() {
        let intervals = vec![
            (5.0, 8.0),
            (9.5, 13.0),
            (15.2, 18.0),
            (20.5, 24.0),
            (26.0, 29.0),
            (72.0, 75.5),
            (77.2, 81.0),
            (83.5, 87.0),
            (89.0, 93.0),
        ];
        let lines = make_synthetic_lines(&intervals);
        let tpl = VocalMaskTemplate::from_lines(&lines, 110.0);
        let mut aligner = LiveDspAligner::new(tpl, 5.0, 0.0, true);

        // Feed 0..30s with tiny 0.10s drift (< 0.18s hysteresis) -> must never shift offset
        for step in 0..1500 {
            let media_t = step as f64 * 0.02;
            let vp = synth_vocal_prob_from_intervals(media_t + 0.10, &intervals);
            if let Some(upd) = aligner.push_frame(VocalFrame {
                raw_vocal_prob: 0.,
                vocal_rms: 0.,
                f0_hz: None,
                media_t,
                is_audible_audio: true,
                vocal_prob: vp,
                vocal_energy: vp,
                onset_flux: 0.0,
            }) {
                assert_ne!(
                    upd.kind,
                    DspLockKind::MidRefinement,
                    "0.10s drift below 0.18s hysteresis must not emit MidRefinement (got {:?})",
                    upd
                );
            }
        }

        // Abrupt forward seek 30.0 -> 71.0 must flush history cleanly without bogus jump
        let mut after_seek_updates = Vec::new();
        for step in 0..1100 {
            let media_t = 71.0 + step as f64 * 0.02;
            let vp = synth_vocal_prob_from_intervals(media_t, &intervals);
            if let Some(upd) = aligner.push_frame(VocalFrame {
                raw_vocal_prob: 0.,
                vocal_rms: 0.,
                f0_hz: None,
                media_t,
                is_audible_audio: true,
                vocal_prob: vp,
                vocal_energy: vp,
                onset_flux: 0.0,
            }) {
                assert!(upd.offset_sec.abs() <= 0.25);
                after_seek_updates.push(upd);
            }
        }
        let _ = after_seek_updates;
    }

    #[test]
    fn test_live_aligner_warm_starts_persisted_dsp_offset_in_mid_mode() {
        let intervals = vec![
            (4.0, 7.2),
            (8.8, 12.0),
            (14.0, 17.5),
            (21.0, 24.8),
            (26.2, 29.5),
        ];
        let lines = make_synthetic_lines(&intervals);
        let tpl = VocalMaskTemplate::from_lines(&lines, 70.0);
        // Play #2 warm-start with persisted AudioDsp offset = -12.0s in mid mode
        let mut aligner = LiveDspAligner::new(tpl, 4.0, -12.0, true);

        for step in 0..2100 {
            let media_t = step as f64 * 0.02; // 0..42s
            let vp = synth_vocal_prob_from_intervals(media_t - 12.0, &intervals);
            if let Some(upd) = aligner.push_frame(VocalFrame {
                raw_vocal_prob: 0.,
                vocal_rms: 0.,
                f0_hz: None,
                media_t,
                is_audible_audio: true,
                vocal_prob: vp,
                vocal_energy: vp,
                onset_flux: 0.0,
            }) {
                assert_ne!(upd.kind, DspLockKind::IntroLock);
                assert!(
                    (upd.offset_sec - (-12.0)).abs() <= 4.0,
                    "Warm-started persisted offset must stay bounded within +-4s of -12.0s, got {:.2}s",
                    upd.offset_sec
                );
            }
        }
    }

    #[test]
    fn test_pause_gate_holds_audible_dj_drop_and_emits_paired_anchor() {
        let mut gate = VocalPauseGate::new();
        let mut held_events = 0usize;
        let mut drop_anchor: Option<(f64, f64, f64)> = None;

        // 0..10s singing
        for s in 0..500 {
            let t = s as f64 * 0.02;
            let f = VocalFrame {
                raw_vocal_prob: 0.,
                vocal_rms: 0.,
                f0_hz: None,
                media_t: t,
                is_audible_audio: true,
                vocal_prob: 0.80,
                vocal_energy: 0.6,
                onset_flux: 0.0,
            };
            assert!(gate.update(f, t, true, Some(t + 1.0)).is_none());
        }

        // 10..22s audible non-vocal DJ drop while lyrics expect singing (next line at 13.0)
        for s in 500..1100 {
            let t = s as f64 * 0.02;
            let f = VocalFrame {
                raw_vocal_prob: 0.,
                vocal_rms: 0.,
                f0_hz: None,
                media_t: t,
                is_audible_audio: true,
                vocal_prob: 0.10,
                vocal_energy: 0.0,
                onset_flux: 0.0,
            };
            if let Some(PauseGateEvent::HoldAt { .. }) = gate.update(f, t, true, Some(13.0)) {
                held_events += 1;
            }
        }
        assert!(held_events >= 1, "Expected PauseGate HoldAt after ~2.8s audible non-vocal drop");
        assert!(gate.active_hold_lyric_sec().is_some());

        // 22..24s vocals return
        for s in 1100..1200 {
            let t = s as f64 * 0.02;
            let f = VocalFrame {
                raw_vocal_prob: 0.,
                vocal_rms: 0.,
                f0_hz: None,
                media_t: t,
                is_audible_audio: true,
                vocal_prob: 0.78,
                vocal_energy: 0.6,
                onset_flux: 0.0,
            };
            if let Some(PauseGateEvent::Release { drop_anchor: da }) =
                gate.update(f, t, true, Some(13.0))
            {
                drop_anchor = da;
            }
        }
        let (ds, de, hl) = drop_anchor.expect("Expected paired drop anchor for >=4s audible break");
        assert!((de - ds) >= 4.0, "Drop span should be >= 4.0s, got {:.2}s", de - ds);
        assert!((12.5..=13.0).contains(&hl), "Hold lyric sec should be just before 13.0, got {hl:.2}");
        assert!(gate.active_hold_lyric_sec().is_none());
    }

    #[test]
    fn test_pause_gate_bypasses_and_releases_on_digital_silence_mute() {
        let mut gate = VocalPauseGate::new();

        // 10s of digital silence (muted player) -> NEVER holds!
        for s in 0..500 {
            let t = s as f64 * 0.02;
            let f = VocalFrame {
                raw_vocal_prob: 0.,
                vocal_rms: 0.,
                f0_hz: None,
                media_t: t,
                is_audible_audio: false,
                vocal_prob: 0.0,
                vocal_energy: 0.0,
                onset_flux: 0.0,
            };
            assert!(gate.update(f, t, true, Some(t + 1.0)).is_none());
        }
        assert!(gate.active_hold_lyric_sec().is_none());

        // Enter audible hold for 5s, then user mutes -> must immediately release WITHOUT anchor!
        let mut got_hold = false;
        for s in 500..750 {
            let t = s as f64 * 0.02;
            let f = VocalFrame {
                raw_vocal_prob: 0.,
                vocal_rms: 0.,
                f0_hz: None,
                media_t: t,
                is_audible_audio: true,
                vocal_prob: 0.05,
                vocal_energy: 0.0,
                onset_flux: 0.0,
            };
            if matches!(gate.update(f, t, true, Some(14.0)), Some(PauseGateEvent::HoldAt { .. })) {
                got_hold = true;
            }
        }
        assert!(got_hold);

        let mute_ev = gate.update(
            VocalFrame {
                raw_vocal_prob: 0.,
                vocal_rms: 0.,
                f0_hz: None,
                media_t: 15.02,
                is_audible_audio: false,
                vocal_prob: 0.0,
                vocal_energy: 0.0,
                onset_flux: 0.0,
            },
            15.02,
            true,
            Some(14.0),
        );
        assert_eq!(mute_ev, Some(PauseGateEvent::Release { drop_anchor: None }));
        assert!(gate.active_hold_lyric_sec().is_none());
    }

    #[test]
    fn test_pause_gate_caps_hold_at_45s() {
        let mut gate = VocalPauseGate::new();
        let mut released_no_anchor = false;
        for s in 0..2600 {
            let t = s as f64 * 0.02; // 0..52s continuous audible instrumental
            let f = VocalFrame {
                raw_vocal_prob: 0.,
                vocal_rms: 0.,
                f0_hz: None,
                media_t: t,
                is_audible_audio: true,
                vocal_prob: 0.05,
                vocal_energy: 0.0,
                onset_flux: 0.0,
            };
            if let Some(PauseGateEvent::Release { drop_anchor: None }) =
                gate.update(f, t, true, Some(5.0))
            {
                released_no_anchor = true;
                break;
            }
        }
        assert!(released_no_anchor, "PauseGate must release with no anchor at 45s cap");
        assert!(gate.active_hold_lyric_sec().is_none());
    }

    #[test]
    fn test_plain_vocal_pacer_waits_for_intro_freezes_on_audible_break_and_ignores_mute() {
        let mut pacer = PlainVocalPacer::new(150.0, 180.0);

        // 1. 8s audible non-vocal intro -> stays at 0.0
        for s in 0..400 {
            let t = s as f64 * 0.02;
            pacer.update(
                VocalFrame {
                    raw_vocal_prob: 0.,
                    vocal_rms: 0.,
                    f0_hz: None,
                    media_t: t,
                    is_audible_audio: true,
                    vocal_prob: 0.08,
                    vocal_energy: 0.0,
                    onset_flux: 0.0,
                },
                0.02,
            );
        }
        assert_eq!(pacer.current_pos(), 0.0);

        // 2. 5s singing -> advances cleanly (> 3.0s)
        for s in 400..650 {
            let t = s as f64 * 0.02;
            pacer.update(
                VocalFrame {
                    raw_vocal_prob: 0.,
                    vocal_rms: 0.,
                    f0_hz: None,
                    media_t: t,
                    is_audible_audio: true,
                    vocal_prob: 0.78,
                    vocal_energy: 0.5,
                    onset_flux: 0.0,
                },
                0.02,
            );
        }
        let after_sing = pacer.current_pos();
        assert!(after_sing > 3.0, "Expected plain pacer to advance >3s while singing, got {after_sing:.2}");

        // 3. 6s audible instrumental break -> freezes after 2.5s
        let mut pos_at_3s = 0.0;
        for s in 650..950 {
            let t = s as f64 * 0.02;
            let p = pacer.update(
                VocalFrame {
                    raw_vocal_prob: 0.,
                    vocal_rms: 0.,
                    f0_hz: None,
                    media_t: t,
                    is_audible_audio: true,
                    vocal_prob: 0.10,
                    vocal_energy: 0.0,
                    onset_flux: 0.0,
                },
                0.02,
            );
            if s == 800 {
                pos_at_3s = p;
            }
        }
        let after_break = pacer.current_pos();
        assert!(
            (after_break - pos_at_3s).abs() < 0.05,
            "Plain pacer must freeze after 2.5s audible break: at_3s={pos_at_3s:.2}, end={after_break:.2}"
        );

        // 4. 6s muted digital silence -> advances normally (mute bypass!)
        for s in 950..1250 {
            let t = s as f64 * 0.02;
            pacer.update(
                VocalFrame {
                    raw_vocal_prob: 0.,
                    vocal_rms: 0.,
                    f0_hz: None,
                    media_t: t,
                    is_audible_audio: false,
                    vocal_prob: 0.0,
                    vocal_energy: 0.0,
                    onset_flux: 0.0,
                },
                0.02,
            );
        }
        assert!(
            pacer.current_pos() > after_break + 3.5,
            "Plain pacer must bypass freezing when muted: before={after_break:.2}, after={:.2}",
            pacer.current_pos()
        );

        // 5. Seek to 90s / 180s re-anchors proportionally near 50% of 150s span (= 75s)
        pacer.reset_for_seek(90.0);
        assert!((pacer.current_pos() - 75.0).abs() < 1.0);
    }

    #[test]
    fn test_pause_gate_tolerates_minor_jitter_and_emits_release_on_seek() {
        let mut gate = VocalPauseGate::new();
        // Engage audible hold at t = 12.8s
        let mut engaged = false;
        for s in 500..660 {
            let t = s as f64 * 0.02;
            let f = VocalFrame {
                raw_vocal_prob: 0.,
                vocal_rms: 0.,
                f0_hz: None,
                media_t: t,
                is_audible_audio: true,
                vocal_prob: 0.08,
                vocal_energy: 0.0,
                onset_flux: 0.0,
            };
            if matches!(gate.update(f, t, true, Some(13.0)), Some(PauseGateEvent::HoldAt { .. })) {
                engaged = true;
            }
        }
        assert!(engaged);
        assert!(gate.active_hold_lyric_sec().is_some());

        // Minor -40ms backward clock jitter from periodic sync_clock MUST NOT silently drop active_hold!
        let jitter_ev = gate.update(
            VocalFrame {
                raw_vocal_prob: 0.,
                vocal_rms: 0.,
                f0_hz: None,
                media_t: 13.14,
                is_audible_audio: true,
                vocal_prob: 0.08,
                vocal_energy: 0.0,
                onset_flux: 0.0,
            },
            13.14,
            true,
            Some(13.0),
        );
        assert!(jitter_ev.is_none());
        assert!(
            gate.active_hold_lyric_sec().is_some(),
            "Small clock jitter must NOT drop active_hold"
        );

        // Genuine +5.0s seek discontinuity MUST emit explicit Release { drop_anchor: None }!
        let seek_ev = gate.update(
            VocalFrame {
                raw_vocal_prob: 0.,
                vocal_rms: 0.,
                f0_hz: None,
                media_t: 18.50,
                is_audible_audio: true,
                vocal_prob: 0.08,
                vocal_energy: 0.0,
                onset_flux: 0.0,
            },
            18.50,
            true,
            Some(20.0),
        );
        assert_eq!(
            seek_ev,
            Some(PauseGateEvent::Release { drop_anchor: None }),
            "Discontinuity reset while holding must emit explicit Release"
        );
        assert!(gate.active_hold_lyric_sec().is_none());
    }

    #[test]
    fn test_estimate_word_syllables_vietnamese_cjk_english() {
        assert_eq!(estimate_word_syllables("thương", true), 1);
        assert_eq!(estimate_word_syllables("nghiêng", true), 1);
        assert_eq!(estimate_word_syllables("khúc", true), 1);

        assert_eq!(estimate_word_syllables("東京", false), 2);
        assert_eq!(estimate_word_syllables("ありがとう", false), 5);
        assert_eq!(estimate_word_syllables("사랑해", false), 3);

        assert_eq!(estimate_word_syllables("love", false), 1);
        assert_eq!(estimate_word_syllables("table", false), 2);
        assert_eq!(estimate_word_syllables("beautiful", false), 3);
        assert_eq!(estimate_word_syllables("forever", false), 3);
        assert_eq!(estimate_word_syllables("sky", false), 1);
        assert_eq!(estimate_word_syllables("make", false), 1);
    }

    #[test]
    fn test_normalized_chorus_key_rejects_short_fillers() {
        assert_eq!(normalized_chorus_key("Oh yeah"), None);
        assert_eq!(normalized_chorus_key("[Music]"), None);
        assert_eq!(
            normalized_chorus_key("Mình cùng đi qua bão giông"),
            Some("minh cung di qua bao giong".to_string())
        );
    }

    #[test]
    fn test_dsp_word_cache_key_invalidates_on_candidate_switch_and_incremental_completion() {
        let k1 = dsp_word_cache_key("abc123", "artist|song", 210.0, "lrclib", "[00:01.00] hello world");
        let k2 = dsp_word_cache_key("abc123", "artist|song", 210.0, "netease", "[00:01.00] hello world");
        let k3 = dsp_word_cache_key("abc123", "artist|song", 210.0, "lrclib", "[00:01.00] hello there");
        let k_spotify = dsp_word_cache_key("", "artist|song", 210.0, "lrclib", "[00:01.00] hello world");
        let k_ytm = dsp_word_cache_key("ytm:bar", "artist|song", 210.0, "lrclib", "[00:01.00] hello world");
        assert_ne!(k1, k2);
        assert_ne!(k1, k3);
        assert_ne!(k1, k_spotify);
        assert_eq!(k_spotify, k_ytm);

        let batch10: Vec<(usize, Option<String>, CachedLineWords)> = (0..10)
            .map(|i| {
                let ck = if i == 0 {
                    Some("minh cung di qua bao giong".to_string())
                } else {
                    None
                };
                (
                    i,
                    ck,
                    CachedLineWords {
                        confidence: 0.70,
                        words: vec![(0, 300), (300, 700)],
                    },
                )
            })
            .collect();

        let mut entry = DspWordCacheEntry::default();
        assert!(entry.merge_session(&batch10, 45.0, 32));
        assert_eq!(entry.version, DSP_WORD_CACHE_VERSION);
        assert_eq!(entry.attempts, 1);
        assert_eq!(entry.eligible_lines, 32);
        assert!(!entry.complete);
        assert_eq!(entry.lines.len(), 10);
        assert!(entry.cached_at_unix > 0);
        assert!(entry.chorus_templates.is_empty());

        // Brief skip (8s < 20s, 0 new lines) must NOT increment attempts
        entry.merge_session(&[], 8.0, 32);
        assert_eq!(entry.attempts, 1);
        assert!(!entry.complete);

        // +0.03 confidence keeps old words; +0.10 replaces old words & chorus template
        let minor = vec![(
            0,
            Some("minh cung di qua bao giong".to_string()),
            CachedLineWords {
                confidence: 0.73,
                words: vec![(10, 310), (310, 710)],
            },
        )];
        entry.merge_session(&minor, 5.0, 32);
        assert_eq!(entry.lines[&0].words, vec![(0, 300), (300, 700)]);
        assert!(entry.chorus_templates.is_empty());

        let major = vec![(
            0,
            Some("minh cung di qua bao giong".to_string()),
            CachedLineWords {
                confidence: 0.80,
                words: vec![(20, 320), (320, 720)],
            },
        )];
        entry.merge_session(&major, 5.0, 32);
        assert_eq!(entry.lines[&0].words, vec![(20, 320), (320, 720)]);
        assert!(entry.chorus_templates.is_empty());

        // Reaching 26/32 lines (>= 80%) sets complete = true, and subsequent calls return false without mutating
        let more16: Vec<(usize, Option<String>, CachedLineWords)> = (10..26)
            .map(|i| {
                (
                    i,
                    None,
                    CachedLineWords {
                        confidence: 0.75,
                        words: vec![(0, 400), (400, 800)],
                    },
                )
            })
            .collect();
        assert!(entry.merge_session(&more16, 10.0, 32));
        assert!(entry.complete);
        let saved_attempts = entry.attempts;
        assert!(!entry.merge_session(&[], 40.0, 32));
        assert_eq!(entry.attempts, saved_attempts);

        // Eligible lines == 0 returns false without mutating
        let mut empty_eligible = DspWordCacheEntry::default();
        assert!(!empty_eligible.merge_session(&[], 45.0, 0));
        assert_eq!(empty_eligible.attempts, 0);

        // Short song >= 35% (4/10 = 40%, < 6 lines) persists even with audible_sec < 20s
        let mut short_song = DspWordCacheEntry::default();
        let four_lines: Vec<(usize, Option<String>, CachedLineWords)> = (0..4)
            .map(|i| {
                (
                    i,
                    None,
                    CachedLineWords {
                        confidence: 0.72,
                        words: vec![(0, 500), (500, 1000)],
                    },
                )
            })
            .collect();
        assert!(short_song.merge_session(&four_lines, 12.0, 10));
        assert_eq!(short_song.attempts, 0);
        assert!(!short_song.complete);

        // 0-line noisy track persists on audible_sec >= 20s and completes after 3 attempts
        let mut noisy = DspWordCacheEntry::default();
        assert!(noisy.merge_session(&[], 25.0, 20));
        assert_eq!(noisy.attempts, 1);
        assert!(!noisy.complete);
        assert!(noisy.merge_session(&[], 25.0, 20));
        assert_eq!(noisy.attempts, 2);
        assert!(!noisy.complete);
        assert!(noisy.merge_session(&[], 25.0, 20));
        assert_eq!(noisy.attempts, 3);
        assert!(noisy.complete);

        // Disk round-trip, TTL expiration, invalid version rejection, and delete in temp dir
        let dir = std::env::temp_dir().join(format!(
            "float_lyric_dsp_cache_test_{}_{}",
            std::process::id(),
            crate::config::now_unix_secs()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        save_dsp_word_cache_in(&dir, &k1, &entry);
        let loaded = load_dsp_word_cache_in(&dir, &k1).expect("saved entry should load");
        assert_eq!(loaded.version, DSP_WORD_CACHE_VERSION);
        assert_eq!(loaded.lines.len(), 26);
        assert!(loaded.complete);
        assert!(loaded.chorus_templates.is_empty());

        // Expired TTL rejected
        let mut expired = entry.clone();
        expired.cached_at_unix = crate::config::now_unix_secs() - DSP_WORD_CACHE_TTL_SECS - 10;
        save_dsp_word_cache_in(&dir, &k2, &expired);
        assert!(load_dsp_word_cache_in(&dir, &k2).is_none());

        // Invalid version rejected
        let mut bad_ver = entry.clone();
        bad_ver.version = 2;
        save_dsp_word_cache_in(&dir, &k3, &bad_ver);
        assert!(load_dsp_word_cache_in(&dir, &k3).is_none());

        delete_dsp_word_cache_in(&dir, &k1);
        assert!(load_dsp_word_cache_in(&dir, &k1).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn project3_a_plus_vietnamese_prior_reduces_length_bias() {
        // Independent synthetic labels: roughly even syllables, very different spelling lengths.
        let cases = [
            ("chúng mình đi chậm nhé", [0.0, 0.68, 1.43, 2.13, 2.85]),
            ("ở ngoài đường có nắng", [0.0, 0.70, 1.39, 2.10, 2.82]),
            ("nghiêng vai nghe gió nhẹ", [0.0, 0.76, 1.48, 2.18, 2.89]),
        ];
        let mut old_errors = Vec::new();
        let mut new_errors = Vec::new();
        for (text, marks) in cases {
            let parsed = crate::lrc::parse_lrc_full(&format!("[00:00.00] {text}\n[00:04.00] aa bb"), 8.0);
            let line = &parsed.lines[0];
            let words = &parsed.bubbles[line.word_start_idx..line.word_end_idx];
            assert_eq!(words.len(), marks.len());
            let old_weights: Vec<_> = words.iter().map(|w| (w.text.chars().count() as f64 * 0.85 + 1.5).max(2.2)).collect();
            let old = pause_warped_prior(line.start_time, line.end_time, &old_weights, &[]);
            let learner = SyllableWordLearner::new(vec![line.clone()], vec![words.iter().map(|w| w.text.clone()).collect()], &HashMap::new());
            let learned_prior = pause_warped_prior(line.start_time, line.end_time, &learner.word_weights_per_line[0], &[]);
            for (i, mark) in marks.iter().enumerate() {
                assert!((learned_prior[i] - words[i].start_time).abs() < 1e-9);
                old_errors.push((old[i]-mark).abs()*1000.0);
                new_errors.push((words[i].start_time-mark).abs()*1000.0);
            }
        }
        old_errors.sort_by(f64::total_cmp);
        new_errors.sort_by(f64::total_cmp);
        let stats = |e: &[f64]| (e[e.len()/2].round(), e[(e.len()*9).div_ceil(10)-1].round());
        println!("Vietnamese 15 marks: old={:?}, A+={:?}", stats(&old_errors), stats(&new_errors));
        assert!(stats(&new_errors).0 < stats(&old_errors).0);
        assert!(stats(&new_errors).1 < stats(&old_errors).1);
    }

    #[test]
    fn project3_a_plus_internal_pause_and_abstention() {
        let marks = [0.0, 0.55, 2.10, 2.65, 3.20];
        let frames: Vec<_> = (0..=184).map(|i| {
            let t = i as f64*0.02;
            let quiet = (1.10..2.0).contains(&t);
            (t, VocalFrame { vocal_prob: if quiet { 0.10 } else { 0.85 }, vocal_energy: if quiet { 0.02 } else { 0.65 }, ..Default::default() })
        }).collect();
        let pauses = internal_vocal_pauses(&frames, 0.0, 3.68);
        assert_eq!(pauses.len(), 1);
        let weights = [1.0; 5];
        let baseline = pause_warped_prior(0.0, 3.68, &weights, &[]);
        let warped = pause_warped_prior(0.0, 3.68, &weights, &pauses);
        let peaks: Vec<_> = marks.iter().enumerate().map(|(i, &t)| OnsetPeak { frame_idx: i, lyric_t: t, flux: 0.8 }).collect();
        let aligned = align_line_words_dp((0.0, 3.68), &[1; 5], &weights, &[false; 5], &peaks, 0.75, &pauses).unwrap();
        let stats = |times: &[f64]| {
            let mut err: Vec<_> = times.iter().zip(marks).map(|(t,m)| (t-m).abs()*1000.0).collect();
            err.sort_by(f64::total_cmp);
            (err[2].round(), err[4].round())
        };
        let replay: Vec<_> = aligned.words.iter().map(|(s,_)| *s as f64/1000.0).collect();
        println!("internal pause: unwarped={:?}, warped={:?}, replay={:?}", stats(&baseline), stats(&warped), stats(&replay));
        assert!(stats(&warped).1 < stats(&baseline).1);
        assert!(stats(&replay).1 <= 100.0);
        assert_eq!(aligned.words.last().unwrap().1, 3680);
        // A burst of extra peaks cannot be used as evidence of individual words.
        let dense: Vec<_> = (0..10).map(|i| OnsetPeak { frame_idx: i, lyric_t: i as f64*0.35, flux: 0.8 }).collect();
        assert!(align_line_words_dp((0.0, 3.68), &[1; 5], &weights, &[false; 5], &dense, 0.85, &[]).is_none());
        assert!(align_line_words_dp((0.0, 3.68), &[1; 5], &weights, &[false; 5], &peaks[..2], 0.85, &[]).is_none());
        // A gap in capture, not actually observed silence, is not a pause.
        let missing: Vec<_> = frames.iter().copied().filter(|(t,_)| !(1.4..1.6).contains(t)).collect();
        assert!(internal_vocal_pauses(&missing, 0.0, 3.68).is_empty());
        let weak: Vec<_> = frames.iter().map(|(t,f)| (*t, VocalFrame { vocal_prob: 0.15, ..*f })).collect();
        assert!(internal_vocal_pauses(&weak, 0.0, 3.68).is_empty());
        let dropout: Vec<_> = frames.iter().map(|(t,_)| (*t, VocalFrame { vocal_prob: if (1.1..1.18).contains(t) { 0.1 } else { 0.8 }, vocal_energy: if (1.1..1.18).contains(t) { 0.02 } else { 0.65 }, ..Default::default() })).collect();
        assert!(internal_vocal_pauses(&dropout, 0.0, 3.68).is_empty());
    }

    #[test]
    fn project3_compare_parser_and_learner_weights() {
        // Marked hypothetical timings are independent of either weight formula.
        for (group, sample, marks) in [
            ("vietnamese", "mây qua trời xanh nhé", &[0.0, 0.70, 1.40, 2.10, 2.80][..]),
            ("english", "a blue little mountain", &[0.0, 0.32, 1.04, 2.10][..]),
            ("cjk", "山水风雨花云", &[0.0, 0.90, 1.90][..]),
        ] {
            let synced = crate::lrc::parse_lrc_full(&format!("[00:00.00] {sample}\n[00:04.00] aa bb"), 8.0);
            let line = &synced.lines[0];
            let words = &synced.bubbles[line.word_start_idx..line.word_end_idx];
            assert_eq!(words.len(), marks.len());
            let learner = SyllableWordLearner::new(
                vec![line.clone()], vec![words.iter().map(|b| b.text.clone()).collect()], &HashMap::new(),
            );
            let weights = &learner.word_weights_per_line[0];
            let total: f64 = weights.iter().sum();
            let mut cursor = line.start_time;
            let weighted: Vec<_> = weights.iter().map(|w| {
                let start = cursor;
                cursor += w / total * (line.end_time-line.start_time);
                start
            }).collect();
            let errors = |times: Vec<f64>| {
                let mut err: Vec<_> = times.iter().zip(marks).map(|(got,expected)| ((got-expected)*1000.0).abs()).collect();
                err.sort_by(f64::total_cmp);
                (((err[(err.len()-1)/2] + err[err.len()/2])*0.5).round(), err[err.len()-1].round())
            };
            println!("{group}: parser={:?}, learner weights={:?}", errors(words.iter().map(|b| b.start_time).collect()), errors(weighted));
            assert!((cursor-line.end_time).abs() < 1e-6);
        }
    }
    #[test]
    fn project3_synthetic_pacing_baseline() {
        // Independent synthetic onset marks; no recordings or lyrics from external sources.
        for (group, marks) in [
            ("fast_to_slow", [0.00, 0.24, 0.48, 1.40, 2.46]),
            ("slow_to_fast", [0.00, 1.20, 2.14, 2.38, 2.62]),
            ("steady", [0.00, 0.70, 1.40, 2.10, 2.80]),
        ] {
            let synced = crate::lrc::parse_lrc_full("[00:00.00] aa bb cc dd ee\n[00:04.00] ff gg", 8.0);
            let line = &synced.lines[0];
            let mut learner = SyllableWordLearner::new(
                vec![line.clone()], vec![vec!["aa", "bb", "cc", "dd", "ee"].into_iter().map(String::from).collect()], &HashMap::new(),
            );
            let mut update = None;
            for i in 0..=230 {
                let t = i as f64 * 0.02;
                let flux = if marks.iter().any(|m| (t-m).abs() < 0.011) { 0.9 } else { 0.01 };
                let frame = VocalFrame {
                    media_t: t, raw_vocal_prob: 0.82, vocal_rms: 0.1, f0_hz: None,
                    is_audible_audio: true, vocal_prob: 0.82, vocal_energy: 0.65, onset_flux: flux,
                };
                if let Some(result) = learner.push_frame(frame, t, false) { update = Some(result); }
            }
            let errors = |onsets: Vec<f64>| {
                let mut e: Vec<f64> = onsets.iter().zip(marks).map(|(actual, expected)| ((actual-expected)*1000.0).abs()).collect();
                e.sort_by(f64::total_cmp);
                (e[e.len()/2].round(), e[e.len()-1].round())
            };
            let baseline = errors(synced.bubbles[..5].iter().map(|b| b.start_time).collect());
            let replay = update.as_ref().map(|u| errors(u.timing.words.iter().map(|(s,_)| *s as f64 / 1000.0).collect()));
            println!("{group}: first median/P90={baseline:?}, DP candidate median/P90={replay:?}, effective replay={:?}", replay.unwrap_or(baseline));
            if group == "steady" {
                assert!(replay.is_some_and(|r| r.1 < baseline.1));
            } else {
                assert!(replay.is_none(), "ambiguous acceleration should not poison replay cache");
            }
            assert_eq!(synced.bubbles[..5].len(), marks.len());
        }
    }
    #[test]
    fn test_syllable_word_learner_aligns_vietnamese_word_bursts_via_dp() {
        let line = SyncedLine {
            start_time: 10.0,
            end_time: 14.0,
            text: "Em đi qua phố cũ".to_string(),
            secondary: None,
            word_start_idx: 0,
            word_end_idx: 5,
        };
        let words = vec!["Em", "đi", "qua", "phố", "cũ"]
            .into_iter()
            .map(String::from)
            .collect();
        let already = HashMap::new();
        let mut learner = SyllableWordLearner::new(vec![line], vec![words], &already);
        assert_eq!(learner.eligible_line_count(), 1);

        let true_onsets = [10.06, 10.42, 11.18, 12.40, 13.10];
        let mut emitted: Option<LearnedLineUpdate> = None;

        // Feed 50 Hz frames from 9.5..14.5s
        let mut step = 0usize;
        while step <= 250 {
            let t = 9.5 + step as f64 * 0.02;
            let flux = true_onsets
                .iter()
                .map(|&on| {
                    let dt = (t - on).abs();
                    if dt <= 0.011 {
                        0.90
                    } else if dt <= 0.031 {
                        0.28
                    } else {
                        0.0
                    }
                })
                .fold(0.01f32, f32::max);
            let frame = VocalFrame {
                raw_vocal_prob: 0.,
                vocal_rms: 0.,
                f0_hz: None,
                media_t: t,
                is_audible_audio: true,
                vocal_prob: 0.82,
                vocal_energy: 0.65,
                onset_flux: flux,
            };
            if let Some(upd) = learner.push_frame(frame, t, false) {
                emitted = Some(upd);
            }
            step += 1;
        }

        let upd = emitted.expect("Expected SyllableWordLearner to emit aligned line");
        assert_eq!(upd.line_idx, 0);
        assert_eq!(
            upd.chorus_key.as_deref(),
            Some("em di qua pho cu")
        );
        assert!(
            upd.timing.confidence >= 0.62,
            "Expected confidence >= 0.62, got {:.3}",
            upd.timing.confidence
        );
        assert_eq!(upd.timing.words.len(), 5);
        let expected_rel = [0.06, 0.42, 1.18, 2.40, 3.10];
        for (i, (&(rs, _), &exp)) in upd.timing.words.iter().zip(expected_rel.iter()).enumerate() {
            let got = rs as f64 * 0.001;
            assert!(
                (got - exp).abs() <= 0.12,
                "Word {i} expected near {exp:.2}s, got {got:.3}s"
            );
        }
        // Final word rel_end_ms must carry the full source line span (4000ms) per Ruling #1
        assert_eq!(upd.timing.words[4].1, 4000);
        assert!(learner.audible_sec() >= 4.9);
    }

    #[test]
    fn test_syllable_word_learner_rejects_noisy_low_vocal_line_and_handles_zero_onsets() {
        let make_learner = || {
            let line = SyncedLine {
                start_time: 10.0,
                end_time: 14.0,
                text: "Em đi qua phố cũ".to_string(),
                secondary: None,
                word_start_idx: 0,
                word_end_idx: 5,
            };
            let words = vec!["Em", "đi", "qua", "phố", "cũ"]
                .into_iter()
                .map(String::from)
                .collect();
            SyllableWordLearner::new(vec![line], vec![words], &HashMap::new())
        };

        let true_onsets = [10.06, 10.42, 11.18, 12.40, 13.10];

        // 1. Low vocal_prob = 0.15 (instrumental bleed) -> None
        let mut l1 = make_learner();
        for step in 0..=250 {
            let t = 9.5 + step as f64 * 0.02;
            let flux = if true_onsets.iter().any(|&on| (t - on).abs() <= 0.011) {
                0.90
            } else {
                0.01
            };
            assert!(l1
                .push_frame(
                    VocalFrame {
                        raw_vocal_prob: 0.,
                        vocal_rms: 0.,
                        f0_hz: None,
                        media_t: t,
                        is_audible_audio: true,
                        vocal_prob: 0.15,
                        vocal_energy: 0.1,
                        onset_flux: flux,
                    },
                    t,
                    false
                )
                .is_none());
        }

        // 2. High vocal_prob = 0.75 with flat onset_flux = 0.0 -> no panic, returns None
        let mut l2 = make_learner();
        for step in 0..=250 {
            let t = 9.5 + step as f64 * 0.02;
            assert!(l2
                .push_frame(
                    VocalFrame {
                        raw_vocal_prob: 0.,
                        vocal_rms: 0.,
                        f0_hz: None,
                        media_t: t,
                        is_audible_audio: true,
                        vocal_prob: 0.75,
                        vocal_energy: 0.5,
                        onset_flux: 0.0,
                    },
                    t,
                    false
                )
                .is_none());
        }

        // 3. Interrupted mid-way by pause_gate_holding = true -> aborts cleanly, returns None
        let mut l3 = make_learner();
        for step in 0..=250 {
            let t = 9.5 + step as f64 * 0.02;
            let flux = if true_onsets.iter().any(|&on| (t - on).abs() <= 0.011) {
                0.90
            } else {
                0.01
            };
            let holding = (11.5..=11.6).contains(&t);
            assert!(l3
                .push_frame(
                    VocalFrame {
                        raw_vocal_prob: 0.,
                        vocal_rms: 0.,
                        f0_hz: None,
                        media_t: t,
                        is_audible_audio: true,
                        vocal_prob: 0.82,
                        vocal_energy: 0.65,
                        onset_flux: flux,
                    },
                    t,
                    holding
                )
                .is_none());
        }

        // 4. Interrupted mid-way by !is_audible_audio -> aborts cleanly, returns None
        let mut l4 = make_learner();
        for step in 0..=250 {
            let t = 9.5 + step as f64 * 0.02;
            let flux = if true_onsets.iter().any(|&on| (t - on).abs() <= 0.011) {
                0.90
            } else {
                0.01
            };
            let audible = !(12.0..=12.1).contains(&t);
            assert!(l4
                .push_frame(
                    VocalFrame {
                        raw_vocal_prob: 0.,
                        vocal_rms: 0.,
                        f0_hz: None,
                        media_t: t,
                        is_audible_audio: audible,
                        vocal_prob: 0.82,
                        vocal_energy: 0.65,
                        onset_flux: flux,
                    },
                    t,
                    false
                )
                .is_none());
        }
    }

    #[test]
    fn test_learned_line_does_not_copy_repeated_chorus_and_preserves_monotonicity() {
        let lrc = "[00:10.00] Mình cùng đi qua bão giông\n\
                   [00:15.00] Một đoạn verse khác hoàn toàn\n\
                   [00:20.00] Mình cùng đi qua bão giông\n\
                   [00:26.00] Mình cùng đi qua bão giông\n";
        let mut synced = crate::lrc::parse_lrc_full(lrc, 35.0);
        assert_eq!(synced.lines.len(), 4);
        synced.lines[0].start_time = 10.0;
        synced.lines[0].end_time = 14.0;
        synced.lines[1].start_time = 15.0;
        synced.lines[1].end_time = 19.0;
        synced.lines[2].start_time = 20.0;
        synced.lines[2].end_time = 24.2; // +5% -> MUST propagate
        synced.lines[3].start_time = 26.0;
        synced.lines[3].end_time = 34.0; // +100% -> MUST NOT propagate

        let line3_before: Vec<(f64, f64)> = synced.bubbles
            [synced.lines[3].word_start_idx..synced.lines[3].word_end_idx]
            .iter()
            .map(|b| (b.start_time, b.end_time))
            .collect();

        let update = LearnedLineUpdate {
            line_idx: 0,
            chorus_key: normalized_chorus_key(&synced.lines[0].text),
            timing: CachedLineWords {
                confidence: 0.88,
                words: vec![
                    (50, 400),
                    (400, 950),
                    (950, 1800),
                    (1800, 2500),
                    (2500, 3200),
                    (3200, 4000),
                ],
            },
        };

        let l2_before = synced.bubbles[synced.lines[2].word_start_idx + 2].start_time;
        let updated = apply_learned_line_to_lyrics(&synced.lines, &mut synced.bubbles, &update);
        assert_eq!(updated, vec![0]);

        // Verify strict monotonicity across ALL bubbles
        for i in 1..synced.bubbles.len() {
            assert!(
                synced.bubbles[i].start_time >= synced.bubbles[i - 1].start_time + 0.045,
                "Bubble {i} violated monotonicity: {} vs {}",
                synced.bubbles[i].start_time,
                synced.bubbles[i - 1].start_time
            );
        }

        // Line 0 applied verbatim
        let l0 = &synced.bubbles[synced.lines[0].word_start_idx..synced.lines[0].word_end_idx];
        assert!((l0[0].start_time - 10.05).abs() < 1e-6);
        assert!((l0[2].start_time - 10.95).abs() < 1e-6);

        // Repeated line retains its original schedule
        let l2 = &synced.bubbles[synced.lines[2].word_start_idx..synced.lines[2].word_end_idx];
        assert_eq!(l2[2].start_time, l2_before);

        // Line 3 untouched (>25% duration mismatch)
        let line3_after: Vec<(f64, f64)> = synced.bubbles
            [synced.lines[3].word_start_idx..synced.lines[3].word_end_idx]
            .iter()
            .map(|b| (b.start_time, b.end_time))
            .collect();
        assert_eq!(line3_after, line3_before);

        // export_warped_lrc serializes <mm:ss.xx> tags matching learned offsets
        let exported =
            crate::lrc::export_warped_lrc(&synced.lines, &synced.bubbles, &crate::clock::LyricTimeMap::default());
        assert!(exported.contains("<00:10.05> Mình"));
        assert!(exported.contains("<00:10.95> đi"));
    }

    #[test]
    fn test_syllable_word_learner_rejects_nan_vocal_prob_without_poisoning_best_confidences() {
        let make_line = || SyncedLine {
            start_time: 10.0,
            end_time: 14.0,
            text: "Em đi qua phố cũ".to_string(),
            secondary: None,
            word_start_idx: 0,
            word_end_idx: 5,
        };
        let make_words = || {
            vec!["Em", "đi", "qua", "phố", "cũ"]
                .into_iter()
                .map(String::from)
                .collect()
        };
        let true_onsets = [10.06, 10.42, 11.18, 12.40, 13.10];
        let flux_at = |t: f64| -> f32 {
            true_onsets
                .iter()
                .map(|&on| {
                    let dt = (t - on).abs();
                    if dt <= 0.011 {
                        0.90
                    } else if dt <= 0.031 {
                        0.28
                    } else {
                        0.0
                    }
                })
                .fold(0.01f32, f32::max)
        };

        // 1. Single NaN vocal_prob frame MUST NOT emit a NaN LearnedLineUpdate
        let mut learner = SyllableWordLearner::new(vec![make_line()], vec![make_words()], &HashMap::new());
        let mut nan_emitted: Option<LearnedLineUpdate> = None;
        for step in 0..=250 {
            let t = 9.5 + step as f64 * 0.02;
            let vp = if (t - 11.5).abs() < 0.005 {
                f32::NAN
            } else {
                0.82
            };
            if let Some(upd) = learner.push_frame(
                VocalFrame {
                    raw_vocal_prob: 0.,
                    vocal_rms: 0.,
                    f0_hz: None,
                    media_t: t,
                    is_audible_audio: true,
                    vocal_prob: vp,
                    vocal_energy: 0.65,
                    onset_flux: flux_at(t),
                },
                t,
                false,
            ) {
                nan_emitted = Some(upd);
            }
        }
        assert!(
            nan_emitted.is_none(),
            "NaN vocal_prob frame must not emit update, got {:?}",
            nan_emitted
        );

        // 2. Replaying clean frames on the same learner MUST succeed (best_confidences not poisoned)
        learner.reset_active_line();
        let mut clean_emitted: Option<LearnedLineUpdate> = None;
        for step in 0..=250 {
            let t = 9.5 + step as f64 * 0.02;
            if let Some(upd) = learner.push_frame(
                VocalFrame {
                    raw_vocal_prob: 0.,
                    vocal_rms: 0.,
                    f0_hz: None,
                    media_t: t,
                    is_audible_audio: true,
                    vocal_prob: 0.82,
                    vocal_energy: 0.65,
                    onset_flux: flux_at(t),
                },
                t,
                false,
            ) {
                clean_emitted = Some(upd);
            }
        }
        let upd = clean_emitted.expect("Clean replay after NaN frame must still emit");
        assert!(upd.timing.confidence.is_finite() && upd.timing.confidence >= 0.62);

        // 3. Non-finite entry in already_learned must be sanitized so it cannot block learning
        let mut poisoned_cache = HashMap::new();
        poisoned_cache.insert(0, f32::NAN);
        let mut learner2 = SyllableWordLearner::new(vec![make_line()], vec![make_words()], &poisoned_cache);
        let mut emitted2: Option<LearnedLineUpdate> = None;
        for step in 0..=250 {
            let t = 9.5 + step as f64 * 0.02;
            if let Some(upd) = learner2.push_frame(
                VocalFrame {
                    raw_vocal_prob: 0.,
                    vocal_rms: 0.,
                    f0_hz: None,
                    media_t: t,
                    is_audible_audio: true,
                    vocal_prob: 0.82,
                    vocal_energy: 0.65,
                    onset_flux: flux_at(t),
                },
                t,
                false,
            ) {
                emitted2 = Some(upd);
            }
        }
        let upd2 = emitted2.expect("NaN already_learned entry must be sanitized away");
        assert!(upd2.timing.confidence.is_finite() && upd2.timing.confidence >= 0.62);
    }

    #[test]
    fn test_milestone2_e2e_learn_propagate_cache_and_export_enhanced_lrc() {
        let raw_lrc = "[00:10.00] Mình cùng đi qua bão giông\n\
                       [00:14.20] Một đêm mưa rơi thật khẽ bên hiên nhà\n\
                       [00:19.00] Mình cùng đi qua bão giông\n\
                       [00:23.40] Chờ ánh nắng mai về\n";
        assert!(
            !crate::lrc::lrc_has_enhanced_word_tags(raw_lrc),
            "Input standard line-level LRC must not contain enhanced word tags"
        );

        let mut synced = crate::lrc::parse_lrc_full(raw_lrc, 30.0);
        assert_eq!(synced.lines.len(), 4);
        let c1_start = synced.lines[0].start_time;
        let c1_end = synced.lines[0].end_time;
        let c1_span = c1_end - c1_start;
        let c2_span = synced.lines[2].end_time - synced.lines[2].start_time;
        assert!(
            (0.75..=1.25).contains(&(c2_span / c1_span)),
            "Chorus 2 span ({c2_span:.2}s) must be compatible with Chorus 1 span ({c1_span:.2}s)"
        );

        let words_per_line: Vec<Vec<String>> = synced
            .lines
            .iter()
            .map(|l| {
                synced.bubbles[l.word_start_idx..l.word_end_idx]
                    .iter()
                    .map(|b| b.text.clone())
                    .collect()
            })
            .collect();
        let initial_c1_starts: Vec<f64> = synced.bubbles
            [synced.lines[0].word_start_idx..synced.lines[0].word_end_idx]
            .iter()
            .map(|b| b.start_time)
            .collect();

        let mut learner =
            SyllableWordLearner::new(synced.lines.clone(), words_per_line, &HashMap::new());
        let eligible_lines = learner.eligible_line_count();
        assert_eq!(eligible_lines, 4);

        // Non-uniform syllable onset bursts across Chorus 1
        let onset_fracs = [0.04, 0.13, 0.26, 0.54, 0.72, 0.86];
        let true_onsets: Vec<f64> = onset_fracs
            .iter()
            .map(|&f| c1_start + f * c1_span)
            .collect();

        let mut emitted: Option<LearnedLineUpdate> = None;
        let t_start = c1_start - 0.5;
        let t_end = c1_end + 0.5;
        let total_steps = ((t_end - t_start) / 0.02).ceil() as usize;
        for step in 0..=total_steps {
            let t = t_start + step as f64 * 0.02;
            let flux = true_onsets
                .iter()
                .map(|&on| {
                    let dt = (t - on).abs();
                    if dt <= 0.011 {
                        0.92
                    } else if dt <= 0.031 {
                        0.30
                    } else {
                        0.0
                    }
                })
                .fold(0.01f32, f32::max);
            let frame = VocalFrame {
                raw_vocal_prob: 0.,
                vocal_rms: 0.,
                f0_hz: None,
                media_t: t,
                is_audible_audio: true,
                vocal_prob: 0.84,
                vocal_energy: 0.68,
                onset_flux: flux,
            };
            if let Some(upd) = learner.push_frame(frame, t, false) {
                emitted = Some(upd);
            }
        }

        let update = emitted.expect("SyllableWordLearner must emit update for Chorus 1");
        assert_eq!(update.line_idx, 0);
        assert!(
            update.timing.confidence >= 0.62,
            "Expected confidence >= 0.62, got {:.3}",
            update.timing.confidence
        );
        let _chorus_key = update
            .chorus_key
            .clone()
            .expect("Chorus 1 must produce a normalized chorus key");

        // Apply to observed line only and verify global bubble monotonicity (>= 0.045s)
        let updated =
            apply_learned_line_to_lyrics(&synced.lines, &mut synced.bubbles, &update);
        assert_eq!(updated, vec![0]);
        for i in 1..synced.bubbles.len() {
            assert!(
                synced.bubbles[i].start_time >= synced.bubbles[i - 1].start_time + 0.045,
                "Bubble {i} violated monotonicity: {} vs {}",
                synced.bubbles[i].start_time,
                synced.bubbles[i - 1].start_time
            );
        }

        let learned_c1_starts: Vec<f64> = synced.bubbles
            [synced.lines[0].word_start_idx..synced.lines[0].word_end_idx]
            .iter()
            .map(|b| b.start_time)
            .collect();
        let learned_c2_starts: Vec<f64> = synced.bubbles
            [synced.lines[2].word_start_idx..synced.lines[2].word_end_idx]
            .iter()
            .map(|b| b.start_time)
            .collect();
        assert!(
            learned_c1_starts
                .iter()
                .zip(initial_c1_starts.iter())
                .any(|(a, b)| (a - b).abs() > 0.10),
            "Learned timings should differ meaningfully from uniform line-level split"
        );

        // Exercise dsp_word_cache merge + save + load roundtrip in a temporary directory
        let cache_key =
            dsp_word_cache_key("e2e_vid", "artist|song", 30.0, "lrclib", raw_lrc);
        let mut entry = DspWordCacheEntry::default();
        let batch = vec![(
            update.line_idx,
            update.chorus_key.clone(),
            update.timing.clone(),
        )];
        assert!(entry.merge_session(&batch, 25.0, eligible_lines));

        let temp_dir = std::env::temp_dir().join(format!(
            "float_lyric_m2_e2e_cache_{}_{}",
            std::process::id(),
            crate::config::now_unix_secs()
        ));
        let _ = std::fs::remove_dir_all(&temp_dir);
        save_dsp_word_cache_in(&temp_dir, &cache_key, &entry);
        let loaded = load_dsp_word_cache_in(&temp_dir, &cache_key);
        let _ = std::fs::remove_dir_all(&temp_dir);

        let loaded = loaded.expect("Saved dsp_word_cache entry must deserialize cleanly");
        assert_eq!(loaded.version, entry.version);
        assert_eq!(loaded.cached_at_unix, entry.cached_at_unix);
        assert_eq!(loaded.complete, entry.complete);
        assert_eq!(loaded.attempts, entry.attempts);
        assert_eq!(loaded.eligible_lines, entry.eligible_lines);
        assert_eq!(loaded.lines, entry.lines);
        assert_eq!(loaded.chorus_templates, entry.chorus_templates);
        assert_eq!(loaded.lines.get(&0), Some(&update.timing));
        assert!(loaded.chorus_templates.is_empty());

        // Export Enhanced LRC, verify tag presence, re-parse, and verify exact centisecond roundtrip
        let exported = crate::lrc::export_warped_lrc(
            &synced.lines,
            &synced.bubbles,
            &crate::clock::LyricTimeMap::default(),
        );
        assert!(
            crate::lrc::lrc_has_enhanced_word_tags(&exported),
            "Exported LRC must contain enhanced word tags:\n{exported}"
        );

        let reparsed = crate::lrc::parse_lrc_full(&exported, 30.0);
        assert_eq!(reparsed.lines.len(), 4);
        let reparsed_c1_starts: Vec<f64> = reparsed.bubbles
            [reparsed.lines[0].word_start_idx..reparsed.lines[0].word_end_idx]
            .iter()
            .map(|b| b.start_time)
            .collect();
        let reparsed_c2_starts: Vec<f64> = reparsed.bubbles
            [reparsed.lines[2].word_start_idx..reparsed.lines[2].word_end_idx]
            .iter()
            .map(|b| b.start_time)
            .collect();

        assert_eq!(reparsed_c1_starts.len(), learned_c1_starts.len());
        for (i, (&got, &expected)) in reparsed_c1_starts
            .iter()
            .zip(learned_c1_starts.iter())
            .enumerate()
        {
            assert!(
                (got - expected).abs() <= 0.015,
                "Chorus 1 word {i} roundtrip mismatch: got {got:.3}s, expected {expected:.3}s"
            );
        }
        assert_eq!(reparsed_c2_starts.len(), learned_c2_starts.len());
        for (i, (&got, &expected)) in reparsed_c2_starts
            .iter()
            .zip(learned_c2_starts.iter())
            .enumerate()
        {
            assert!(
                (got - expected).abs() <= 0.015,
                "Chorus 2 word {i} roundtrip mismatch: got {got:.3}s, expected {expected:.3}s"
            );
        }
    }

    #[test]
    fn test_vocal_frontend_superflux_suppresses_vibrato_ripple_on_sustained_tone() {
        let sr = 48_000u32;
        let mut fe = VocalFrontEnd::new(sr);
        let total_samples = (sr as f64 * 1.15) as usize;
        let mut stereo = Vec::with_capacity(total_samples * 2);
        let mut phase = 0.0f64;

        for n in 0..total_samples {
            let t = n as f64 / sr as f64;
            let sample = if t < 0.80 {
                // Sustained vibrato vocal note (320 Hz +/- 5 Hz @ 5.5 Hz) after 40ms fade-in
                let env = (t / 0.04).min(1.0) * 0.28;
                let freq = 320.0 + 5.0 * (2.0 * std::f64::consts::PI * 5.5 * t).sin();
                phase += 2.0 * std::f64::consts::PI * freq / sr as f64;
                let sig = phase.sin() + 0.65 * (2.0 * phase).sin() + 0.45 * (3.0 * phase).sin();
                (env * sig) as f32
            } else if t < 0.84 {
                // Brief 40ms inter-syllable dip
                0.01f32
            } else {
                // Crisp new syllable onset at 0.84s with bright upper formants
                let dt = t - 0.84;
                let env = (dt / 0.015).min(1.0) * 0.34;
                let w = 2.0 * std::f64::consts::PI * 440.0 * dt;
                let sig = w.sin()
                    + 0.75 * (2.0 * w).sin()
                    + 0.65 * (3.0 * w).sin()
                    + 0.50 * (5.0 * w).sin();
                (env * sig) as f32
            };
            stereo.push(sample);
            stereo.push(sample);
        }

        let mut frames = Vec::new();
        fe.push_stereo_interleaved(&stereo, total_samples as f64 / sr as f64, &mut frames);

        let vibrato_max = frames
            .iter()
            .filter(|f| f.media_t >= 0.25 && f.media_t <= 0.76)
            .map(|f| f.onset_flux)
            .fold(0.0f32, f32::max);
        let attack_max = frames
            .iter()
            .filter(|f| f.media_t >= 0.84 && f.media_t <= 0.96)
            .map(|f| f.onset_flux)
            .fold(0.0f32, f32::max);

        assert!(
            vibrato_max < 0.12,
            "3-bin SuperFlux should suppress vibrato ripples on sustained note, got max={vibrato_max:.4}"
        );
        assert!(
            attack_max > vibrato_max * 2.5 && attack_max > 0.15,
            "New syllable attack must stand out clearly above vibrato floor (attack={attack_max:.4}, vibrato={vibrato_max:.4})"
        );
    }

    #[test]
    fn test_syllable_word_learner_back_to_back_lines_preserve_pre_ring_and_anchor_word0() {
        let lines = vec![
            SyncedLine {
                start_time: 10.0,
                end_time: 12.0,
                text: "One two three four".to_string(),
                secondary: None,
                word_start_idx: 0,
                word_end_idx: 4,
            },
            SyncedLine {
                start_time: 12.0,
                end_time: 14.0,
                text: "Five six seven eight".to_string(),
                secondary: None,
                word_start_idx: 4,
                word_end_idx: 8,
            },
        ];
        let words_per_line = vec![
            vec!["One", "two", "three", "four"]
                .into_iter()
                .map(String::from)
                .collect(),
            vec!["Five", "six", "seven", "eight"]
                .into_iter()
                .map(String::from)
                .collect(),
        ];
        let mut learner = SyllableWordLearner::new(lines, words_per_line, &HashMap::new());

        // Line 0 intentionally has a late false burst at 10.18s (beyond word[0] 60ms clamp)
        // while Line 1 starts immediately at 12.00s right as Line 0 finishes its +0.10s pad.
        let onsets = [10.18, 10.58, 11.06, 11.54, 12.04, 12.52, 13.02, 13.52];
        let mut updates = Vec::new();
        for step in 0..=240 {
            let t = 9.7 + step as f64 * 0.02;
            let flux = onsets
                .iter()
                .map(|&on| {
                    let dt = (t - on).abs();
                    if dt <= 0.011 {
                        0.92
                    } else if dt <= 0.031 {
                        0.25
                    } else {
                        0.0
                    }
                })
                .fold(0.01f32, f32::max);
            let frame = VocalFrame {
                raw_vocal_prob: 0.,
                vocal_rms: 0.,
                f0_hz: None,
                media_t: t,
                is_audible_audio: true,
                vocal_prob: 0.84,
                vocal_energy: 0.65,
                onset_flux: flux,
            };
            if let Some(upd) = learner.push_frame(frame, t, false) {
                updates.push(upd);
            }
        }

        assert_eq!(
            updates.len(),
            2,
            "Both back-to-back lines must emit updates via pre_ring arming"
        );
        assert_eq!(updates[0].line_idx, 0);
        assert_eq!(updates[1].line_idx, 1);
        assert!(
            updates[0].timing.words[0].0 <= 60,
            "Line 0 word[0] must stay anchored within 60ms of line_start, got {}ms",
            updates[0].timing.words[0].0
        );
        assert!(
            updates[1].timing.words[0].0 <= 60,
            "Line 1 word[0] must stay anchored within 60ms of line_start, got {}ms",
            updates[1].timing.words[0].0
        );
    }
    #[test]
    fn test_vocal_frontend_extracts_accurate_yin_f0_for_male_formants_and_rejects_noise() {
        // 1. Harmonic-dominant deep male voices (100 Hz, 120 Hz where 2nd/3rd harmonics are stronger than F0!)
        for &target_hz in &[100.0f32, 120.0f32] {
            let mut fe = VocalFrontEnd::new_with_mode(48_000, true);
            let mut frames = Vec::new();
            let total = 16_800usize;
            let mut pcm = vec![0.0f32; total * 2];
            for i in 0..total {
                let t = i as f32 / 48_000.0;
                let s = 0.10 * (std::f32::consts::TAU * target_hz * t).sin()
                    + 0.24 * (std::f32::consts::TAU * 2.0 * target_hz * t).sin()
                    + 0.18 * (std::f32::consts::TAU * 3.0 * target_hz * t).sin();
                pcm[i * 2] = s;
                pcm[i * 2 + 1] = s;
            }
            fe.push_stereo_interleaved(&pcm, 0.35, &mut frames);
            let last = frames.last().expect("frames produced");
            let f0 = last.f0_hz.expect("male voiced tone must yield Some(f0_hz)");
            let rel_err = (f0 - target_hz).abs() / target_hz;
            assert!(
                rel_err < 0.03,
                "Expected male F0 near {target_hz} Hz (±3%, no octave-up!), got {f0:.2} Hz"
            );
            assert!(last.vocal_rms > 0.01);
            assert!(last.raw_vocal_prob > 0.40);
        }

        // 2. Female speech (220 Hz) & singing (440 Hz)
        for &target_hz in &[220.0f32, 440.0f32] {
            let mut fe = VocalFrontEnd::new_with_mode(48_000, true);
            let mut frames = Vec::new();
            let total = 14_400usize;
            let mut pcm = vec![0.0f32; total * 2];
            for i in 0..total {
                let t = i as f32 / 48_000.0;
                let s = 0.24 * (std::f32::consts::TAU * target_hz * t).sin()
                    + 0.14 * (std::f32::consts::TAU * 2.0 * target_hz * t).sin();
                pcm[i * 2] = s;
                pcm[i * 2 + 1] = s;
            }
            fe.push_stereo_interleaved(&pcm, 0.30, &mut frames);
            let f0 = frames.last().and_then(|f| f.f0_hz).expect("voiced F0");
            assert!(
                (f0 - target_hz).abs() / target_hz < 0.03,
                "target={target_hz}, got={f0}"
            );
        }

        // 3. Unpitched broadband noise -> f0_hz == None
        let mut fe_noise = VocalFrontEnd::new_with_mode(48_000, true);
        let mut frames = Vec::new();
        let mut rng = 0x1234_5678u32;
        let total = 9_600usize;
        let mut pcm = vec![0.0f32; total * 2];
        for i in 0..total {
            rng ^= rng << 13;
            rng ^= rng >> 17;
            rng ^= rng << 5;
            let n = ((rng as f32 / u32::MAX as f32) * 2.0 - 1.0) * 0.25;
            pcm[i * 2] = n;
            pcm[i * 2 + 1] = n;
        }
        fe_noise.push_stereo_interleaved(&pcm, 0.20, &mut frames);
        assert!(frames.last().and_then(|f| f.f0_hz).is_none());
    }

    #[test]
    fn near_mono_music_retains_side_power() {
        for ratio in [0., 0.01, 0.049, 0.051] {
            let mut fe = VocalFrontEnd::new(48000);
            let samples: Vec<_> = (0..9600)
                .flat_map(|i| {
                    let a = i as f32 * std::f32::consts::TAU / 48000.;
                    let mid = 0.25 * ((540. * a).sin() + (180. * a).sin());
                    let side = ratio * mid;
                    [mid + side, mid - side]
                })
                .collect();
            let mut frames = vec![];
            fe.push_stereo_interleaved(&samples, 0.2, &mut frames);
            let power = |x: &[(f32, f32)]| x.iter().map(|(a, b)| a * a + b * b).sum::<f32>();
            assert!((power(&fe.fft_side) / power(&fe.fft_mid) - ratio * ratio).abs() < 1e-6);
        }
    }
    #[test]
    fn test_vocal_frontend_speech_mode_preserves_offcenter_speaker() {
        let mut fe_music = VocalFrontEnd::new_with_mode(48_000, false);
        let mut fe_speech = VocalFrontEnd::new_with_mode(48_000, true);
        let total = 14_400usize;
        let mut pcm = vec![0.0f32; total * 2];
        for i in 0..total {
            let t = i as f32 / 48_000.0;
            let env = 0.65 + 0.35 * (std::f32::consts::TAU * 4.5 * t).sin();
            let voice = env
                * (0.24 * (std::f32::consts::TAU * 180.0 * t).sin()
                    + 0.16 * (std::f32::consts::TAU * 540.0 * t).sin()
                    + 0.10 * (std::f32::consts::TAU * 1260.0 * t).sin());
            pcm[i * 2] = voice;
            pcm[i * 2 + 1] = voice * 0.28;
        }
        let mut f_m = Vec::new();
        let mut f_s = Vec::new();
        fe_music.push_stereo_interleaved(&pcm, 0.30, &mut f_m);
        fe_speech.push_stereo_interleaved(&pcm, 0.30, &mut f_s);
        let speech_last = f_s.last().unwrap();
        let music_last = f_m.last().unwrap();
        assert!(speech_last.vocal_rms > music_last.vocal_rms * 1.25);
        assert!(speech_last.vocal_prob > 0.50);
    }
}
