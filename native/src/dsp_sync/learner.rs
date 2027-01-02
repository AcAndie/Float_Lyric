//! Live word learner session and application of learned word timing.

use super::*;

#[derive(Debug, Clone)]
pub struct LearnedLineUpdate {
    pub line_idx: usize,
    pub chorus_key: Option<String>,
    pub timing: CachedLineWords,
}

pub struct SyllableWordLearner {
    lines: Vec<SyncedLine>,
    syllables_per_line: Vec<Vec<usize>>,
    pub(super) word_weights_per_line: Vec<Vec<f64>>,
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
