//! Live alignment lock search and refinement.

use super::*;

const INTRO_SEARCH_BOUND_SEC: f64 = 30.0;
const MID_SEARCH_BOUND_SEC: f64 = 4.0;
const MID_HYSTERESIS_SEC: f64 = 0.18;
pub(super) const SEEK_DISCONTINUITY_SEC: f64 = 0.60;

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

pub struct LiveDspAligner {
    template: VocalMaskTemplate,
    first_line_start: f64,
    lyric_rate: f64,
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
            lyric_rate: 1.0,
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

    pub fn with_lyric_rate(mut self, lyric_rate: f64) -> Self {
        self.lyric_rate = crate::clock::LyricTimeMap::sanitize_lyric_rate(lyric_rate);
        self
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

        let mut step_sec = TEMPLATE_BIN_SEC;
        if let Some(prev) = self.prev_media_t {
            let step = frame.media_t - prev;
            if (step - TEMPLATE_BIN_SEC).abs() > SEEK_DISCONTINUITY_SEC || step < -0.05 {
                let off = self.current_offset_sec;
                self.reset_for_seek(off, frame.media_t);
            } else {
                step_sec = step.clamp(0.005, 0.12);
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
        self.total_audible_sec += step_sec;
        if vp >= 0.45 {
            self.total_vocal_sec += step_sec;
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
                self.sustained_vocal_sec += step_sec;
                if self.sustained_vocal_sec >= 0.45 {
                    self.first_vocal_media_t =
                        Some((frame.media_t - self.sustained_vocal_sec).max(0.0));
                    self.in_vocal_state = true;
                    self.phrase_transitions = 1;
                }
            } else {
                if self.sustained_vocal_sec == 0.0 && vp < 0.25 {
                    self.pre_vocal_quiet_sec += step_sec;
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

        // Mode 2: Mid-Song Micro-Refinement (+-4.0s) — gate on media span (>= 12s) rather than
        // raw 50 Hz frame count so playback_rate 1.7x / 2.0x still refines reliably!
        let span_sec = self
            .samples
            .front()
            .map_or(0.0, |&(t0, _)| frame.media_t - t0);
        if (frame.media_t - self.last_eval_media_t) >= 2.0
            && span_sec >= 12.0
            && self.samples.len() >= 240
        {
            self.last_eval_media_t = frame.media_t;
            return self.evaluate_mid_refinement();
        }

        None
    }

    fn score_candidate(&self, delta: f64, stride: usize, use_onset_bonus: bool) -> f32 {
        let rate = self.lyric_rate;
        let mut count = 0usize;
        let mut sum_v = 0.0f64;
        let mut sum_l = 0.0f64;
        for &(t, v) in self.samples.iter().step_by(stride.max(1)) {
            let l = self.template.sample_at(t * rate + delta) as f64;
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
            let lf = self.template.sample_at(t * rate + delta) as f64;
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
                    let err = ((fv * rate + delta) - self.first_line_start).abs();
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
        // Require non-trivial singing & pause contrast inside rolling buffer (scaled for 1x..2x rates)
        let total = self.samples.len().max(1);
        let vocal_cnt = self.samples.iter().filter(|&&(_, v)| v >= 0.45).count();
        let quiet_cnt = self.samples.iter().filter(|&&(_, v)| v <= 0.25).count();
        if vocal_cnt < 40 || quiet_cnt < 30 || vocal_cnt * 100 < total * 12 || quiet_cnt * 100 < total * 10 {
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
