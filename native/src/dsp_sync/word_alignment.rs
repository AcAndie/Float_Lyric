//! Onset peak detection and dynamic-programming word alignment.

use super::*;

pub(super) const LEARNER_MIN_WORDS: usize = 2;
pub(super) const LEARNER_MAX_WORDS: usize = 32;
pub(super) const LEARNER_PAD_SEC: f64 = 0.10;
pub(super) const LEARNER_ENTRY_GRACE_SEC: f64 = 0.25;
pub(super) const LEARNER_MIN_LINE_SPAN_SEC: f64 = 0.15;
pub(super) const LEARNER_MAX_ACTIVE_FRAMES: usize = 1024;
pub(super) const LEARNER_PRE_RING_LEN: usize = 12;
pub(super) const LEARNER_MIN_MEAN_VOCAL_PROB: f32 = 0.40;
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

#[derive(Debug, Clone, Copy)]
pub(super) struct OnsetPeak {
    pub(super) frame_idx: usize,
    pub(super) lyric_t: f64,
    pub(super) flux: f32,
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

pub(super) fn pick_onset_peaks(frames: &[(f64, VocalFrame)]) -> Vec<OnsetPeak> {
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
pub(super) fn detect_vocal_active_end(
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
pub(super) fn internal_vocal_pauses(frames: &[(f64, VocalFrame)], start: f64, end: f64) -> Vec<(f64, f64)> {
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

pub(super) fn pause_warped_prior(start: f64, end: f64, weights: &[f64], pauses: &[(f64, f64)]) -> Vec<f64> {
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

pub(super) fn align_line_words_dp(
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
