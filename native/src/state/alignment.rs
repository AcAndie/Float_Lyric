//! At most one active match and one replaceable request. No matching on the UI thread.
use super::*;
use crate::align::{hybrid_cc, AlignmentResult, LineTimingSource};
use crate::lrc::SyncedLyrics;
use std::hash::{DefaultHasher, Hash, Hasher};

pub(super) fn fingerprint(cues: &[YoutubeCaptionCue], lang: Option<&str>, asr: bool) -> u64 {
    let mut h = DefaultHasher::new();
    (lang, asr, cues.len()).hash(&mut h);
    for c in cues {
        (
            c.start_ms.to_bits(),
            c.duration_ms.to_bits(),
            &c.text,
            c.segs.len(),
        )
            .hash(&mut h);
        for s in &c.segs {
            (s.offset_ms.to_bits(), &s.text).hash(&mut h);
        }
    }
    h.finish()
}

// Keep the existing bounded CC cache storage but invalidate mappings accepted
// before the current coverage, repeat and piecewise geometry checks.
// No user/manual maps are removed.
fn alignment_key(video: &str, index: usize, raw_lrc: &str, cc_hash: &str) -> String {
    // A TTML parser revision can change the executable lyric timeline even
    // when raw LRC and caption bytes are unchanged.
    format!("cc2|r3|{video}|{index}|{}|{cc_hash}", crate::config::fnv1a_hex(raw_lrc))
}

struct Request {
    generation: u64,
    token: u64,
    key: String,
    cc: ReferenceCc,
    active: usize,
    locked: bool,
    force: bool,
    allow_timed: bool,
    duration: f64,
    pool: Vec<(usize, MatchedLyrics)>,
    count: usize,
}
struct AlignmentDecision {
    index: usize,
    scores: Vec<Option<f64>>,
    info: AlignmentResult,
    synced: SyncedLyrics,
    sources: Vec<LineTimingSource>,
}
struct Completed {
    generation: u64,
    token: u64,
    key: String,
    video: String,
    force: bool,
    decision: Option<AlignmentDecision>,
}
pub struct AlignmentWorker {
    generation: u64,
    busy: bool,
    pending: Option<Request>,
    ready: Option<(Completed, Instant, f64)>,
    tx: WakeSender<Completed>,
    rx: UnboundedReceiver<Completed>,
}
impl AlignmentWorker {
    pub fn new(hwnd: HWND) -> Self {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        Self {
            generation: 0,
            busy: false,
            pending: None,
            ready: None,
            tx: WakeSender::new(tx, hwnd),
            rx,
        }
    }
    pub(super) fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.pending = None;
        self.ready = None;
    }
    fn launch(&mut self, rt: &tokio::runtime::Handle) {
        if self.busy {
            return;
        }
        if let Some(job) = self.pending.take() {
            self.busy = true;
            let tx = self.tx.clone();
            rt.spawn(async move {
                let mut reply = Completed {
                    generation: job.generation,
                    token: job.token,
                    key: job.key.clone(),
                    video: job.cc.video_id.clone(),
                    force: job.force,
                    decision: None,
                };
                reply.decision = tokio::task::spawn_blocking(move || evaluate(&job))
                    .await
                    .ok()
                    .flatten();
                let _ = tx.send(reply);
            });
        }
    }
}
fn select(scores: &[Option<f64>], active: usize, locked: bool) -> usize {
    if locked {
        return active;
    }
    let current = scores[active].unwrap_or_default();
    let mut best = active;
    for (i, s) in scores.iter().enumerate() {
        if s.is_some_and(|v| {
            v >= 0.60 && v >= current + 0.12 && v > scores[best].unwrap_or_default()
        }) {
            best = i;
        }
    }
    best
}
fn evaluate(job: &Request) -> Option<AlignmentDecision> {
    let cc = &job.cc;
    let prep = PreparedCcIndex::build(&cc.cues)?;
    let mut scores = vec![None; job.count];
    for (i, c) in &job.pool {
        scores[*i] = score_candidate_against_cc_prepared(c, &cc.cues, &prep, cc.is_asr);
    }
    let index = select(&scores, job.active, job.locked);
    let cand = &job.pool.iter().find(|(i, _)| *i == index)?.1;
    let fmt = if cand.is_plain {
        LyricFormat::Plain
    } else {
        cand.format
    };
    let parsed = parse_any_lyrics(
        &cand.raw_lrc,
        fmt,
        cand.secondary_lrc.as_deref(),
        job.duration,
    );
    if !cand.is_plain {
        if let Some(info) = align_synced_to_cc_prepared(&parsed.lines, &cc.cues, &prep, cc.is_asr) {
            return Some(AlignmentDecision {
                index,
                scores,
                info,
                synced: parsed,
                sources: vec![],
            });
        }
    }
    let mut h = hybrid_cc(&parsed.lines, &cc.cues, &prep, cc.is_asr)?;
    let best_cc_score = scores.iter().flatten().copied().fold(0.0_f64, f64::max);
    if h.info.matched_lines == 0 && !(job.allow_timed && best_cc_score >= 0.60) {
        return None;
    }
    // A partial transcript is not evidence that the remaining timed lyrics were cut.
    // The verified-map path above preserves all source words even with sparse captions.
    // Below that confidence level, prefer the existing timed timeline to a substantially
    // shorter reconstruction. Gate on word counts, not cue/line counts: segmented
    // captions can produce more lines than the original while still losing most words.
    if !cand.is_plain && h.synced.bubbles.len() * 4 < parsed.bubbles.len() * 3 {
        logger::log_info(&format!(
            "CC v2 coverage rejected: output {}/{} source words, {}/{} source lines",
            h.synced.bubbles.len(), parsed.bubbles.len(), h.synced.lines.len(), parsed.lines.len()
        ));
        return None;
    }
    h.info.summary_label.push_str(&format!(" · gốc {} câu", parsed.lines.len()));
    Some(AlignmentDecision {
        index,
        scores,
        info: h.info,
        synced: h.synced,
        sources: h.sources,
    })
}

pub(crate) fn can_use_cc_v2_cache(
    force: bool,
    has_drift_warning: bool,
    cached: &LyricTimeMap,
) -> bool {
    !force
        && !has_drift_warning
        && !cached.is_identity()
        && cached.effective_auto_sync_source() == AutoSyncSource::YoutubeCc
}

impl AppState {
    pub(super) fn enqueue_alignment(&mut self, cc: ReferenceCc, force: bool) -> bool {
        let active = self.track.active_candidate_idx;
        let (cand_raw_lrc, cand_duration) = {
            let Some(c) = self.track.candidate_pool.get(active) else {
                return false;
            };
            (c.raw_lrc.clone(), c.duration)
        };
        let key = alignment_key(&cc.video_id, active, &cand_raw_lrc,
            &format!("{:x}", fingerprint(&cc.cues, cc.lang.as_deref(), cc.is_asr)));
        if !force && self.track.last_auto_aligned_key == key {
            return false;
        }
        if !force && self.track.drift_warning.is_none() {
            if let Some(cached) = self.cfg.get_cc_v2_time_map(&key).cloned() {
                if can_use_cc_v2_cache(force, self.track.drift_warning.is_some(), &cached) {
                    let needs_studio_restore =
                        !self.track.cc_sources.is_empty() || self.track.plain_upgraded_by_cc;
                    if !needs_studio_restore || self.apply_online_candidate(active, false) {
                        self.alignment.invalidate();
                        self.flush_dsp_word_cache();
                        self.reset_dsp_word_cache_state();
                        self.reset_audio_dsp_session();
                        self.track.cc_sources.clear();
                        self.track.plain_upgraded_by_cc = false;
                        self.track.current_time_map = cached;
                        self.track.current_offset_ms = self.track.current_time_map.offset_ms;
                        self.track.last_auto_aligned_key = key;
                        self.track.sync_status_badge = "🎯 Tự căn YT CC (cache v2)".into();
                        self.renderer.clear_word_cache();
                        self.renderer.reset_prosody();
                        self.apply_dsp_word_cache_if_eligible();
                        self.ensure_pacer();
                        return false;
                    }
                }
            }
        }
        self.alignment.invalidate();
        self.track.last_auto_aligned_key = key.clone();
        let pool = self
            .track
            .candidate_pool
            .iter()
            .enumerate()
            .filter(|(i, _)| *i == active || *i < if active < 5 { 5 } else { 4 })
            .map(|(i, c)| (i, c.clone()))
            .collect();
        self.alignment.pending = Some(Request {
            generation: self.alignment.generation,
            token: self.track.lookup_token,
            key,
            cc,
            active,
            locked: self.track.user_picked_candidate,
            force,
            allow_timed: self.source.ext_cc_user_enabled,
            duration: if self.clock.duration > 5. {
                self.clock.duration
            } else {
                cand_duration
            },
            pool,
            count: self.track.candidate_pool.len(),
        });
        self.alignment.launch(&self.rt);
        true
    }
    fn accepts_alignment(&self, r: &Completed) -> bool {
        r.generation == self.alignment.generation
            && self.track.lookup_token == r.token
            && r.video == self.source.last_ext_video_id
            && r.key == self.track.last_auto_aligned_key
            && (self.cfg.auto_sync_with_cc || r.force)
            && self.track.has_online_lyrics
            && !self.source.showcase_active
            && !self.track.is_live_wall_mode
            && !self.track.has_manual_override
            && !self.track.current_time_map.is_user_customized()
    }
    pub(super) fn drain_alignment(&mut self, actions: &mut Vec<WindowAction>) {
        while let Ok(reply) = self.alignment.rx.try_recv() {
            self.alignment.busy = false;
            self.alignment.launch(&self.rt);
            if !self.accepts_alignment(&reply) {
                continue;
            }
            let pos = self.clock.current_time();
            let map = &self.track.current_time_map;
            let t = map.media_to_lyric(pos);
            let large = reply.decision.as_ref().is_none_or(|d| {
                !d.sources.is_empty() || (d.info.time_map.media_to_lyric(pos) - t).abs() > 1.5
            });
            let boundary = if large || reply.force || !self.visible || self.ui.fullscreen_hidden {
                pos
            } else {
                self.track
                    .lines
                    .iter()
                    .find(|l| l.start_time <= t && t < l.end_time)
                    .map_or(pos, |l| map.lyric_to_media_near(l.end_time, pos).unwrap_or(pos).clamp(pos, pos + 2.))
            };
            self.alignment.ready = Some((reply, Instant::now(), boundary));
        }
        let Some((r, at, boundary)) = &self.alignment.ready else {
            return;
        };
        if !self.accepts_alignment(r) {
            self.alignment.ready = None;
            return;
        }
        if self.visible
            && !self.ui.fullscreen_hidden
            && self.clock.is_playing
            && self.clock.current_time() < *boundary
            && at.elapsed().as_secs_f64() < 2.
        {
            self.ensure_pacer();
            return;
        }
        let (r, _, _) = self.alignment.ready.take().unwrap();
        let Some(d) = r.decision else {
            if r.force {
                self.show_toast("Không đủ bằng chứng CC · Giữ căn giờ hiện tại");
            }
            if !r.force
                && self.track.current_time_map.effective_auto_sync_source()
                    == AutoSyncSource::YoutubeCc
            {
                self.reset_audio_dsp_session();
                self.track.current_time_map = LyricTimeMap::default();
                self.track.current_offset_ms = 0;
                self.apply_online_candidate(self.track.active_candidate_idx, false);
                self.track.sync_status_badge = "CC chưa đủ tin cậy · Dùng lời gốc".into();
                actions.extend(self.refresh_audio_dsp_state());
            }
            if !r.force {
                let had_identity = self.track.current_time_map.is_identity();
                if let Some(msg) = apply_worker_none_fallbacks(
                    &mut self.track,
                    self.clock.duration,
                    &self.source.last_ext_video_id,
                    self.cfg.auto_sync_with_cc,
                    false,
                ) {
                    self.show_toast(msg);
                }
                if had_identity && !self.track.current_time_map.is_identity() {
                    self.persist_current_time_map();
                }
            }
            self.apply_dsp_word_cache_if_eligible();
            self.ensure_pacer();
            return;
        };
        let Some(cand) = self.track.candidate_pool.get(d.index).cloned() else {
            return;
        };
        self.flush_dsp_word_cache();
        self.reset_dsp_word_cache_state();
        self.reset_audio_dsp_session();
        self.track.active_candidate_idx = d.index;
        self.track.is_reference_fallback = cand.is_reference_fallback;
        self.track.reference_orig_duration = cand.matched_duration;
        self.track.matched_title = cand.matched_title.clone();
        self.track.matched_artist = cand.matched_artist.clone();
        self.track.candidate_cc_scores = d.scores;
        self.track.bubbles = d.synced.bubbles;
        self.track.lines = d.synced.lines;
        self.track.cc_sources = d.sources;
        self.track.plain_upgraded_by_cc = cand.is_plain;
        self.track.source_badge = format_display_badge(&cand, false, cand.is_plain);
        self.track.current_time_map = d.info.time_map;
        self.track.current_offset_ms = self.track.current_time_map.offset_ms;
        if r.force {
            self.track.drift_warning = None;
        }
        self.track.sync_status_badge = match self.track.drift_warning {
            Some((_, delta)) => format!(
                "⚠ Lệch nghi ngờ {:.1}s · {}",
                delta.abs(),
                d.info.summary_label
            ),
            None => d.info.summary_label,
        };
        let cc_words = self
            .track
            .cc_sources
            .iter()
            .filter(|s| **s == LineTimingSource::WordOffsets)
            .count();
        logger::log_info(&format!(
            "CC v2 {:?} {}/{} overlap={:.2} median={:?} offsets={cc_words}",
            d.info.mode,
            d.info.matched_lines,
            d.info.total_lines,
            d.info.text_overlap_ratio,
            self.track
                .cc_sources
                .is_empty()
                .then_some(d.info.median_residual_sec)
        ));
        self.track.last_auto_aligned_key = alignment_key(&r.video, d.index, &cand.raw_lrc,
            r.key.rsplit('|').next().unwrap_or_default());
        if self.track.cc_sources.is_empty() {
            self.persist_current_time_map();
        }
        self.renderer.clear_word_cache();
        self.renderer.reset_prosody();
        self.apply_dsp_word_cache_if_eligible();
        actions.extend(self.refresh_audio_dsp_state());
        if r.force {
            self.show_toast(self.track.sync_status_badge.clone());
        }
        self.ensure_pacer();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn synthetic(count: usize) -> Request {
        let mut raw = String::new();
        let mut cues = vec![];
        for i in 0..count {
            let t = i * 4;
            let text = format!("sample{i} item{i} group{i} feature{i} unit{i} index{i}");
            raw.push_str(&format!("[{:02}:{:02}.00] {text}\n", t / 60, t % 60));
            cues.push(YoutubeCaptionCue {
                start_ms: t as f64 * 1000.,
                duration_ms: 3000.,
                text,
                segs: vec![],
            });
        }
        let duration = (count * 4) as f64;
        let pool = (0..5)
            .map(|i| {
                (
                    i,
                    MatchedLyrics {
                        raw_lrc: raw.clone(),
                        duration,
                        provider: format!("test{i}"),
                        ..Default::default()
                    },
                )
            })
            .collect();
        Request {
            generation: 1,
            token: 1,
            key: "test".into(),
            cc: ReferenceCc {
                video_id: "yttrk:test:0".into(),
                cues,
                lang: None,
                is_asr: false,
            },
            active: 0,
            locked: false,
            force: false,
            allow_timed: true,
            duration,
            pool,
            count: 5,
        }
    }
    #[test]
    fn new_alignment_cache_identity_does_not_reuse_pre_repeat_maps() {
        let old = format!("cc2|id|0|{}|abc", crate::config::fnv1a_hex("fixture"));
        let new = alignment_key("id", 0, "fixture", "abc");
        assert_ne!(new, old);
        assert_ne!(new, format!("cc2|r1|id|0|{}|abc", crate::config::fnv1a_hex("fixture")));
        assert_ne!(new, format!("cc2|r2|id|0|{}|abc", crate::config::fnv1a_hex("fixture")));
        assert!(new.starts_with("cc2|r3|"));
        assert!(new.ends_with("|abc"));
        assert_ne!(new, alignment_key("id", 1, "fixture", "abc"));
    }
    #[test]
    fn sparse_cc_cannot_replace_full_timed_lyrics() {
        let mut job = synthetic(32);
        // Only six distant lines survive ASR. A non-affine shift prevents verified mapping.
        job.cc.cues = [0, 2, 7, 9, 21, 27]
            .iter()
            .enumerate()
            .map(|(i, &idx)| {
                let mut cue = job.cc.cues[idx].clone();
                cue.start_ms += [0., 800., 3000., 1800., 5400., 1000.][i];
                cue
            })
            .collect();
        job.cc.is_asr = true;
        assert!(evaluate(&job).is_none(), "sparse CC must not erase timed provider lines");

        // Plain lyrics have no source timing to preserve; a partial CC remains useful.
        for (_, candidate) in &mut job.pool {
            candidate.is_plain = true;
            candidate.raw_lrc = candidate.raw_lrc.lines()
                .filter_map(|l| l.split_once(']').map(|(_, text)| text.trim()))
                .collect::<Vec<_>>().join("\n");
        }
        let plain = evaluate(&job).expect("plain can use measured partial CC");
        assert_eq!(plain.info.mode, crate::align::SyncMethod::HybridCc);
        assert_eq!(plain.synced.lines.len(), 6);
    }
    #[test]
    fn extra_confirmed_block_prevents_identity_map_from_hiding_tail_occurrence() {
        let mut job = synthetic(18);
        for (i, idx) in (5..8).enumerate() {
            let mut cue = job.cc.cues[idx].clone();
            cue.start_ms = (18 + i) as f64 * 4000.;
            job.cc.cues.push(cue);
        }
        job.duration = 84.;
        let d = evaluate(&job).expect("repeat has enough CC evidence");
        assert_eq!(d.info.mode, crate::align::SyncMethod::HybridCc);
        assert_eq!(d.synced.lines.len(), 21);
        assert_eq!(d.sources[18], LineTimingSource::Cue);
        assert_eq!(d.synced.lines[18].start_time, 72.);
    }
    #[test]
    fn worker_switches_to_hybrid_for_a_local_five_second_error() {
        let mut job = synthetic(20);
        for c in &mut job.cc.cues[8..12] {
            c.start_ms += 5000.;
        }
        job.cc
            .cues
            .sort_by(|a, b| a.start_ms.total_cmp(&b.start_ms));
        let decision = evaluate(&job).unwrap();
        assert!(decision.info.time_map.is_identity());
        assert!(!decision.sources.is_empty());
        assert_eq!(decision.sources.len(), decision.synced.lines.len());
    }
    #[test]
    fn untrusted_repeats_keep_video_order_and_export_once() {
        let mut job = synthetic(12);
        let duplicate = job.cc.cues[0].text.clone();
        for i in [4, 8] {
            job.cc.cues[i].text = duplicate.clone();
        }
        let a = job.cc.cues[3].text.clone();
        job.cc.cues[3].text = job.cc.cues[9].text.clone();
        job.cc.cues[9].text = a;
        let d = evaluate(&job).unwrap();
        assert_eq!(d.info.mode, crate::align::SyncMethod::HybridCc);
        assert_eq!(d.sources[0], LineTimingSource::Fallback);
        assert_eq!(d.sources[8], LineTimingSource::Fallback);
        assert_eq!(d.synced.lines.len(), job.cc.cues.len());
        for (i, l) in d.synced.lines.iter().enumerate() {
            assert_eq!(l.start_time, job.cc.cues[i].start_ms / 1000.);
        }
        let export =
            crate::lrc::export_warped_lrc(&d.synced.lines, &d.synced.bubbles, &d.info.time_map, None).unwrap();
        let roundtrip = crate::lrc::parse_lrc_full(&export, job.duration);
        assert_eq!(roundtrip.lines.len(), d.synced.lines.len());
        for (a, b) in roundtrip.lines.iter().zip(&d.synced.lines) {
            assert!((a.start_time - b.start_time).abs() < 0.02);
        }
    }
    #[test]
    fn wrong_variant_loses_unless_locked_and_tiny_cc_is_ignored() {
        let mut job = synthetic(10);
        job.pool[0].1.raw_lrc = job.pool[0]
            .1
            .raw_lrc
            .lines()
            .enumerate()
            .map(|(i, _)| format!("[00:{:02}.00] unrelated content example", 4 * i))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(evaluate(&job).unwrap().index, 1);
        job.locked = true;
        let d = evaluate(&job).unwrap();
        assert_eq!(d.index, 0);
        assert_eq!(d.info.mode, crate::align::SyncMethod::TimedCc);
        job.cc.cues.truncate(2);
        assert!(evaluate(&job).is_none());
    }
    #[test]
    fn force_resync_and_cc_on_never_overwrite_online_lyrics_with_zero_match_cc() {
        let mut job = synthetic(10);
        for (i, c) in job.cc.cues.iter_mut().enumerate() {
            c.text = format!("commentary unrelated podcast speech episode{i}");
        }
        // Even with YouTube [CC] enabled OR manual Resync click, 0%-match CC must NEVER wipe online lyrics
        job.allow_timed = true;
        job.force = false;
        assert!(
            evaluate(&job).is_none(),
            "YouTube [CC] ON must not replace good online lyrics with 0%-match captions"
        );
        job.allow_timed = false;
        job.force = true;
        assert!(
            evaluate(&job).is_none(),
            "Manual Resync must return None so safety toast fires instead of wiping online lyrics"
        );
    }
    #[test]
    fn invalidate_drops_waiting_and_ready_jobs() {
        let mut w = AlignmentWorker::new(HWND::default());
        let req = synthetic(4);
        w.ready = Some((
            Completed {
                generation: w.generation,
                token: req.token,
                key: req.key.clone(),
                video: req.cc.video_id.clone(),
                force: false,
                decision: None,
            },
            Instant::now(),
            1.,
        ));
        w.pending = Some(req);
        let generation = w.generation;
        w.invalidate();
        assert_ne!(generation, w.generation);
        assert!(w.ready.is_none() && w.pending.is_none());
    }
    #[test]
    fn synthetic_alignment_cost() {
        for n in [75, 225] {
            let job = synthetic(n);
            let started = Instant::now();
            let d = evaluate(&job).unwrap();
            println!(
                "{}s, five sources: {:?}, {:?}",
                n * 4,
                started.elapsed(),
                d.info.mode
            );
            assert_eq!(d.info.mode, crate::align::SyncMethod::YtCcVerified);
        }
    }
    #[test]
    fn locked_source_and_small_margins_stay_put() {
        assert_eq!(select(&[Some(0.2), Some(0.9)], 0, true), 0);
        assert_eq!(select(&[Some(0.6), Some(0.71)], 0, false), 0);
        assert_eq!(select(&[None, Some(0.59)], 0, false), 0);
        assert_eq!(select(&[Some(0.2), Some(0.9)], 0, false), 1);
    }
    #[test]
    fn same_length_caption_edits_change_identity() {
        let mut c = vec![YoutubeCaptionCue {
            start_ms: 0.,
            duration_ms: 1000.,
            text: "sample".into(),
            segs: vec![],
        }];
        let key = fingerprint(&c, None, true);
        c[0].start_ms += 1.;
        assert_ne!(key, fingerprint(&c, None, true));
        assert_ne!(
            fingerprint(&c, Some("vi"), true),
            fingerprint(&c, None, true)
        );
        assert_ne!(fingerprint(&c, None, false), fingerprint(&c, None, true));
    }
}
