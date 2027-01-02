//! DSP learned-word cache identity, persistence and timing restoration.

use super::*;

const DSP_LEARNER_MIN_WORDS: usize = 2;
const DSP_LEARNER_MAX_WORDS: usize = 32;
const DSP_LEARNER_MIN_LINE_SPAN_SEC: f64 = 0.15;

pub(crate) fn build_words_per_line(
    lines: &[SyncedLine],
    bubbles: &[LyricWordBubble],
) -> Vec<Vec<String>> {
    lines
        .iter()
        .map(|line| {
            if eligible_word_line(line, bubbles) {
                bubbles[line.word_start_idx..line.word_end_idx]
                    .iter()
                    .map(|b| b.text.clone())
                    .collect()
            } else {
                Vec::new()
            }
        })
        .collect()
}

pub(super) fn word_cache_timeline_identity(lines: &[SyncedLine], alignment_key: &str, map: &LyricTimeMap, raw: &str) -> String {
    let mut normalized = map.clone();
    // A cold DSP lock updates only the learned global offset; line-relative timing
    // is still in the same source timeline. Verified CC/provider maps keep identity.
    if matches!(map.effective_auto_sync_source(), AutoSyncSource::None | AutoSyncSource::AudioDsp)
        && !map.is_user_customized()
    {
        normalized.offset_ms = 0;
        normalized.set_auto_synced(AutoSyncSource::None);
    }
    let bounds: Vec<_> = lines.iter().map(|l| (l.start_time.to_bits(), l.end_time.to_bits(), l.word_start_idx, l.word_end_idx)).collect();
    format!("v3|{alignment_key}|{normalized:?}|{bounds:?}|{raw}")
}
pub(crate) fn count_eligible_word_lines(lines: &[SyncedLine], bubbles: &[LyricWordBubble]) -> usize {
    lines.iter().filter(|line| eligible_word_line(line, bubbles)).count()
}

pub(super) fn eligible_word_line(line: &SyncedLine, bubbles: &[LyricWordBubble]) -> bool {
    line.start_time.is_finite()
        && line.end_time.is_finite()
        && line.end_time > line.start_time + DSP_LEARNER_MIN_LINE_SPAN_SEC
        && line.word_end_idx <= bubbles.len()
        && (DSP_LEARNER_MIN_WORDS..=DSP_LEARNER_MAX_WORDS)
            .contains(&line.word_end_idx.saturating_sub(line.word_start_idx))
}

pub(super) fn remember_word_timings(line: &SyncedLine, bubbles: &[LyricWordBubble], snapshot: &mut HashMap<usize, (f64, f64, f32)>) {
    if let Some(words) = bubbles.get(line.word_start_idx..line.word_end_idx) {
        for (i, b) in words.iter().enumerate() {
            snapshot.entry(line.word_start_idx + i).or_insert((b.start_time, b.end_time, b.emphasis));
        }
    }
}

pub(super) fn restore_word_timings(bubbles: &mut [LyricWordBubble], snapshot: &mut HashMap<usize, (f64, f64, f32)>) -> bool {
    let saved = std::mem::take(snapshot);
    if saved.is_empty() || saved.keys().any(|&idx| idx >= bubbles.len()) {
        return false;
    }
    for (idx, (start, end, emphasis)) in saved {
        let b = &mut bubbles[idx];
        b.start_time = start;
        b.end_time = end;
        b.emphasis = emphasis;
    }
    true
}
pub(crate) fn apply_dsp_word_cache_entry(
    lines: &[SyncedLine],
    bubbles: &mut [LyricWordBubble],
    entry: &DspWordCacheEntry,
    snapshot: &mut HashMap<usize, (f64, f64, f32)>,
) -> (HashMap<usize, f32>, usize) {
    let mut learned_confidences = HashMap::new();
    let mut applied_count = 0usize;

    for (&line_idx, cached) in &entry.lines {
        if !lines.get(line_idx).is_some_and(|line| eligible_word_line(line, bubbles)) || !cached.confidence.is_finite() || !(0.62..=1.0).contains(&cached.confidence) { continue; }
        remember_word_timings(&lines[line_idx], bubbles, snapshot);
        if apply_line_relative_word_timings(lines, bubbles, line_idx, &cached.words) {
            learned_confidences.insert(line_idx, cached.confidence);
            applied_count += 1;
        }
    }

    (learned_confidences, applied_count)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn flush_dsp_word_cache_in(
    dir: &std::path::Path,
    key: &str,
    complete: &mut bool,
    eligible_lines: usize,
    session_learned: &mut HashMap<usize, (Option<String>, CachedLineWords)>,
    session_audible_sec: f64,
    attempt_recorded: &mut bool,
) -> bool {
    if key.is_empty() || *complete || eligible_lines == 0 {
        return false;
    }
    let count_attempt =
        session_audible_sec >= DSP_WORD_CACHE_MIN_AUDIBLE_SEC && !*attempt_recorded;
    if session_learned.is_empty() && !count_attempt {
        return false;
    }
    let mut entry = load_dsp_word_cache_in(dir, key).unwrap_or_default();
    let batch: Vec<(usize, Option<String>, CachedLineWords)> = session_learned
        .iter()
        .map(|(&idx, (ck, cw))| (idx, ck.clone(), cw.clone()))
        .collect();
    let effective_audible = if count_attempt {
        session_audible_sec
    } else {
        0.0
    };
    let should_save = entry.merge_session(&batch, effective_audible, eligible_lines);
    if count_attempt {
        *attempt_recorded = true;
    }
    *complete = entry.complete;
    if should_save || *complete {
        session_learned.clear();
    }
    if should_save {
        save_dsp_word_cache_in(dir, key, &entry);
        true
    } else {
        false
    }
}

pub(crate) fn record_worker_audible_progress(current_worker: &mut f64, reported: f64) {
    if reported.is_finite() && reported > *current_worker {
        *current_worker = reported;
    }
}

pub(crate) fn commit_worker_audible_progress(committed: &mut f64, current_worker: &mut f64) {
    if current_worker.is_finite() && *current_worker > 0.0 {
        *committed += *current_worker;
    }
    *current_worker = 0.0;
}

pub(crate) fn record_learned_line_update(
    updated_lines: &[usize],
    update: &LearnedLineUpdate,
    applied_word_timings: &mut bool,
    learned_confidences: &mut HashMap<usize, f32>,
    session_learned_words: &mut HashMap<usize, (Option<String>, CachedLineWords)>,
) -> bool {
    if updated_lines.is_empty() {
        return false;
    }
    *applied_word_timings = true;
    if !updated_lines.contains(&update.line_idx) {
        return true;
    }
    let should_update_conf = learned_confidences
        .get(&update.line_idx)
        .is_none_or(|&prev| update.timing.confidence > prev);
    if should_update_conf {
        learned_confidences.insert(update.line_idx, update.timing.confidence);
    }
    let should_buffer = session_learned_words
        .get(&update.line_idx)
        .is_none_or(|(_, prev)| update.timing.confidence > prev.confidence);
    if should_buffer {
        session_learned_words.insert(
            update.line_idx,
            (update.chorus_key.clone(), update.timing.clone()),
        );
    }
    true
}

impl AppState {
    pub(super) fn current_candidate_dsp_word_cache_key(&self) -> Option<String> {
        let cand = self
            .track
            .candidate_pool
            .get(self.track.active_candidate_idx)?;
        Some(dsp_word_cache_key(
            &self.source.last_ext_video_id,
            &self.track.sig,
            self.clock.duration,
            &cand.provider,
            &word_cache_timeline_identity(&self.track.lines, &self.track.last_auto_aligned_key, &self.track.current_time_map, &cand.raw_lrc),
        ))
    }

    pub(crate) fn reset_dsp_word_cache_state(&mut self) {
        self.restore_source_word_timings();
        self.dsp.reset_word_cache_state();
    }

    pub(super) fn remember_source_word_timings(&mut self, line_idx: usize) {
        if let Some(line) = self.track.lines.get(line_idx) {
            remember_word_timings(line, &self.track.bubbles, &mut self.dsp.source_word_timings);
        }
    }
    pub(super) fn restore_source_word_timings(&mut self) {
        if restore_word_timings(&mut self.track.bubbles, &mut self.dsp.source_word_timings) {
            self.renderer.clear_word_cache();
        }
        self.dsp.applied_word_timings = false;
    }
    pub(crate) fn apply_dsp_word_cache_if_eligible(&mut self) {
        if !self.cfg.auto_sync_with_audio
            || !self.track.has_online_lyrics
            || self.source.showcase_active
            || self.track.is_live_wall_mode
            || !self.active_candidate_can_learn_words()
        {
            return;
        }
        let Some(key) = self.current_candidate_dsp_word_cache_key() else {
            return;
        };
        if key == self.dsp.word_cache_key {
            return;
        }
        self.reset_dsp_word_cache_state();
        self.dsp.word_cache_key = key.clone();
        self.dsp.eligible_line_count =
            count_eligible_word_lines(&self.track.lines, &self.track.bubbles);

        if let Some(entry) = load_dsp_word_cache_in(&dsp_word_cache_dir(), &key) {

            let (confs, applied) = apply_dsp_word_cache_entry(
                &self.track.lines,
                &mut self.track.bubbles,
                &entry,
                &mut self.dsp.source_word_timings,
            );
            self.dsp.word_cache_complete = entry.complete && applied == entry.lines.len();
            self.dsp.learned_from_cache = !entry.lines.is_empty() && applied > 0;
            self.dsp.applied_word_timings = applied > 0;
            self.dsp.learned_confidences = confs;
            if applied > 0 {
                self.renderer.clear_word_cache();
            }
            logger::log_info(&format!(
                "DSP word cache warm-start: applied={} cached_lines={} complete={}",
                applied,
                entry.lines.len(),
                entry.complete
            ));
        }
        self.update_dsp_status_badge();
    }

    pub fn flush_dsp_word_cache(&mut self) {
        if self.track.drift_warning.is_some() { return; }
        let dir = dsp_word_cache_dir();
        let total_audible_sec = self.dsp.session_audible_sec + self.dsp.worker_audible_sec;
        let saved = flush_dsp_word_cache_in(
            &dir,
            &self.dsp.word_cache_key,
            &mut self.dsp.word_cache_complete,
            self.dsp.eligible_line_count,
            &mut self.dsp.session_learned_words,
            total_audible_sec,
            &mut self.dsp.word_attempt_recorded,
        );
        if saved {
            logger::log_info(&format!(
                "DSP word cache flushed: key={} words={}/{} complete={}",
                self.dsp.word_cache_key,
                self.dsp.learned_confidences.len(),
                self.dsp.eligible_line_count,
                self.dsp.word_cache_complete
            ));
        }
    }

    pub(super) fn delete_current_dsp_word_cache(&self) {
        let key_opt = if !self.dsp.word_cache_key.is_empty() {
            Some(self.dsp.word_cache_key.clone())
        } else {
            self.current_candidate_dsp_word_cache_key()
        };
        if let Some(key) = key_opt {
            delete_dsp_word_cache_in(&dsp_word_cache_dir(), &key);
        }
    }
}
