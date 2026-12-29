//! 100% pure-Rust, zero-AI Audio DSP Singing Voice Detection, Live Alignment & Pacing Engine.
//! Platform-independent (Win32-free) so every DSP component is deterministically unit-testable.

#![allow(dead_code)]

use crate::lrc::SyncedLine;
use std::collections::VecDeque;
use std::f32::consts::TAU;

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
        let sr = sample_rate.clamp(8_000, 192_000);
        let hop_size = ((sr as f64) / DSP_TARGET_HOP_HZ)
            .round()
            .clamp(64.0, DSP_FRAME_SIZE as f64) as usize;
        let silence_linear_rms = 10.0f32.powf(AUDIBLE_SILENCE_DBFS / 20.0);
        let hann: Vec<f32> = (0..DSP_FRAME_SIZE)
            .map(|i| 0.5 * (1.0 - (TAU * (i as f32) / (DSP_FRAME_SIZE as f32)).cos()))
            .collect();
        Self {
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

    pub fn reset(&mut self) {
        self.mid_ring.fill(0.0);
        self.side_ring.fill(0.0);
        self.ring_pos = 0;
        self.samples_since_hop = 0;
        self.total_samples_pushed = 0;
        self.prev_masked_mag.fill(0.0);
        self.mod_ring.fill(0.0);
        self.mod_pos = 0;
        self.mod_filled = 0;
        self.noise_floor_rms = self.silence_linear_rms;
        self.peak_vocal_rms = 0.05;
        self.smoothed_prob = 0.0;
        self.smoothed_energy = 0.0;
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
                media_t,
                is_audible_audio: false,
                vocal_prob: 0.0,
                vocal_energy: 0.0,
                onset_flux: 0.0,
            };
        }

        fft_in_place(&mut self.fft_mid);
        fft_in_place(&mut self.fft_side);

        let mono_bypass = rms_side < 0.05 * rms_mid;
        let bin_hz = (self.sample_rate as f32) / (DSP_FRAME_SIZE as f32);
        let half_n = DSP_FRAME_SIZE / 2;

        let mut total_power = 0.0f32;
        let mut core_masked_power = 0.0f32;
        let mut core_log_sum = 0.0f32;
        let mut core_bins = 0usize;
        let mut onset_flux = 0.0f32;

        for k in 1..=half_n {
            let freq = k as f32 * bin_hz;
            let (mr, mi) = self.fft_mid[k];
            let (sr, si) = self.fft_side[k];
            let m_pow = mr * mr + mi * mi;
            let s_pow = sr * sr + si * si;
            total_power += m_pow + s_pow;

            let m_mag = m_pow.sqrt();
            let s_mag = s_pow.sqrt();
            let w_center = if mono_bypass {
                1.0
            } else {
                ((m_mag - 0.85 * s_mag) / (m_mag + 1e-6)).clamp(0.0, 1.0)
            };

            if (180.0..=3800.0).contains(&freq) {
                let masked_mag = m_mag * w_center;
                if (300.0..=3400.0).contains(&freq) {
                    let masked_pow = masked_mag * masked_mag;
                    core_masked_power += masked_pow;
                    core_log_sum += (masked_pow + 1e-12).ln();
                    core_bins += 1;

                    let diff = masked_mag - self.prev_masked_mag[k];
                    if diff > 0.0 {
                        onset_flux += diff;
                    }
                    self.prev_masked_mag[k] = masked_mag;
                } else {
                    self.prev_masked_mag[k] = 0.0;
                }
            } else {
                self.prev_masked_mag[k] = 0.0;
            }
        }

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
        let harm = self.compute_vocal_harmonicity();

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

        // Normalize onset_flux into a clean sample-rate/frame-size invariant scale
        let norm_flux = (onset_flux / (DSP_FRAME_SIZE as f32 * 0.25)).max(0.0);

        VocalFrame {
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

    fn compute_vocal_harmonicity(&mut self) -> f32 {
        let ds_sr = (self.sample_rate as f32) / (YIN_DECIM as f32);
        // Simple 1-pole HPF (~150 Hz) + LPF (~1800 Hz) on 4x-decimated mid signal
        let hp_rc = 1.0 / (TAU * 150.0);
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
            return 0.0;
        }

        let tau_min = (ds_sr / 900.0).floor().max(4.0) as usize;
        let tau_max = (ds_sr / 85.0).ceil().min((YIN_BUF_LEN / 2 - 2) as f32) as usize;
        if tau_max <= tau_min {
            return 0.0;
        }
        let win = YIN_BUF_LEN / 2;

        let mut running_sum = 0.0f32;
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
            if tau >= tau_min && cmndf < min_cmndf {
                min_cmndf = cmndf;
            }
        }

        // Typical singing pitch CMNDF dips below 0.15; unpitched drums/noise stay > 0.55
        ((0.60 - min_cmndf) / 0.48).clamp(0.0, 1.0)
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

    pub fn current_offset_sec(&self) -> f64 {
        self.current_offset_sec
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
            let ready_after_onset = self.first_vocal_media_t.is_some_and(|fv| {
                (frame.media_t - fv) >= 10.0 && self.phrase_transitions >= 2
            });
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
}
