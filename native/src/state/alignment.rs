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
    let h = hybrid_cc(&parsed.lines, &cc.cues, &prep, cc.is_asr)?;
    if h.info.matched_lines == 0 && !job.allow_timed {
        return None;
    }
    Some(AlignmentDecision {
        index,
        scores,
        info: h.info,
        synced: h.synced,
        sources: h.sources,
    })
}

impl AppState {
    pub(super) fn enqueue_alignment(&mut self, cc: ReferenceCc, force: bool) -> bool {
        let active = self.track.active_candidate_idx;
        let Some(c) = self.track.candidate_pool.get(active) else {
            return false;
        };
        let key = format!(
            "cc2|{}|{}|{}|{:x}",
            cc.video_id,
            active,
            crate::config::fnv1a_hex(&c.raw_lrc),
            fingerprint(&cc.cues, cc.lang.as_deref(), cc.is_asr)
        );
        if !force && self.track.last_auto_aligned_key == key {
            return false;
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
            allow_timed: self.source.ext_cc_user_enabled || force,
            duration: if self.clock.duration > 5. {
                self.clock.duration
            } else {
                c.duration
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
                    .map_or(pos, |l| map.lyric_to_media(l.end_time).min(pos + 2.))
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
            self.apply_dsp_word_cache_if_eligible();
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
        self.track.last_auto_aligned_key = format!(
            "cc2|{}|{}|{}|{}",
            r.video,
            d.index,
            crate::config::fnv1a_hex(&cand.raw_lrc),
            r.key.rsplit('|').next().unwrap_or_default()
        );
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
