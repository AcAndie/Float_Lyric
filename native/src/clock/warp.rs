//! Shared forward warp, vocal spans, and occurrence-aware inverse.
//! A span's media interval is half-open. Anchors win at the right edge of a jump.
use super::{LyricTimeMap, TimeAnchor};

// The global rate is a user setting; the local slope is derived from two anchors.
// Both currently accept the advertised range, but do not round the local slope.
const MIN_LOCAL_SLOPE: f64 = 0.55;
const MAX_LOCAL_SLOPE: f64 = 1.85;
const EPS: f64 = 1e-8;
const DROP_LEAD_SEC: f64 = 0.08;

fn local_slope(a: TimeAnchor, b: TimeAnchor) -> Option<f64> {
    let slope = (b.lyric_sec - a.lyric_sec) / (b.media_sec - a.media_sec);
    (b.media_sec > a.media_sec && (MIN_LOCAL_SLOPE - EPS..=MAX_LOCAL_SLOPE + EPS).contains(&slope))
        .then_some(slope)
}

#[derive(Clone, Copy)]
struct Segment {
    rate: f64,
    vocal_end: f64,
}

fn segment(a: TimeAnchor, b: TimeAnchor, rate: f64) -> Segment {
    if let Some(slope) = local_slope(a, b) {
        return Segment {
            rate: slope,
            vocal_end: b.media_sec,
        };
    }
    // Positive but abnormally slow (including equal anchors): natural playback,
    // then an instrumental hold. Negative and excessively fast: natural playback,
    // then a repeat or cut at the next anchor.
    let dl = b.lyric_sec - a.lyric_sec;
    let slope = dl / (b.media_sec - a.media_sec);
    let vocal_end = if dl >= 0.0 && slope < MIN_LOCAL_SLOPE {
        let hold = (b.lyric_sec - DROP_LEAD_SEC).max(a.lyric_sec);
        (a.media_sec + (hold - a.lyric_sec) / rate).min(b.media_sec)
    } else {
        b.media_sec
    };
    Segment { rate, vocal_end }
}

/// One affine vocal span; gaps/holds are deliberately not vocal playback.
#[derive(Clone, Copy)]
struct Span {
    start: f64,
    end: f64,
    origin: TimeAnchor,
    rate: f64,
}

impl Span {
    fn media_at(self, lyric: f64) -> f64 {
        self.origin.media_sec + (lyric - self.origin.lyric_sec) / self.rate
    }

    fn lyric_at(self, media: f64) -> f64 {
        self.origin.lyric_sec + (media - self.origin.media_sec) * self.rate
    }

    fn onset(self, lyric: f64) -> Option<f64> {
        let media = self.media_at(lyric);
        (media.is_finite() && media >= self.start - EPS && media < self.end - EPS)
            .then(|| media.max(self.start))
    }
}

/// Consecutive vocal spans without a discontinuity in either timeline.
/// One lyric timestamp occurs at most once in a run; repeats create a new run.
pub(crate) struct PlaybackRun {
    spans: Vec<Span>,
}

impl PlaybackRun {
    pub(crate) fn onset(&self, lyric: f64) -> Option<f64> {
        self.spans.iter().find_map(|s| s.onset(lyric))
    }

    pub(crate) fn endpoint(&self, lyric: f64) -> Option<f64> {
        self.onset(lyric).or_else(|| {
            let last = *self.spans.last()?;
            (last.end.is_finite() && (last.media_at(lyric) - last.end).abs() <= EPS)
                .then_some(last.end)
        })
    }

    pub(crate) fn media_end(&self) -> f64 {
        self.spans.last().expect("nonempty vocal run").end
    }
}

fn push_span(runs: &mut Vec<PlaybackRun>, span: Span) {
    if span.end <= span.start {
        return;
    }
    if let Some(run) = runs.last_mut() {
        if let Some(prev) = run.spans.last() {
            if (prev.end - span.start).abs() <= EPS
                && (prev.lyric_at(prev.end) - span.lyric_at(span.start)).abs() <= EPS
            {
                run.spans.push(span);
                return;
            }
        }
    }
    runs.push(PlaybackRun { spans: vec![span] });
}

impl LyricTimeMap {
    /// Exact forward warp before the legacy zero clamp. No allocations on render ticks.
    pub(crate) fn media_to_lyric_unclamped(&self, media: f64) -> f64 {
        if !media.is_finite() {
            return media;
        }
        let rate = Self::sanitize_lyric_rate(self.lyric_rate);
        let offset = f64::from(self.offset_ms) / 1000.0;
        let Some(first) = self.anchors.first().copied() else {
            return media * rate + offset;
        };
        let prefix_rate = self
            .anchors
            .get(1)
            .and_then(|b| local_slope(first, *b))
            .unwrap_or(rate);
        if media < first.media_sec {
            return first.lyric_sec + (media - first.media_sec) * prefix_rate + offset;
        }
        let hi = self.anchors.partition_point(|a| a.media_sec <= media);
        if hi == 0 {
            return media * rate + offset;
        }
        let a = self.anchors[hi - 1];
        if let Some(b) = self.anchors.get(hi) {
            let s = segment(a, *b, rate);
            return a.lyric_sec + (media.min(s.vocal_end) - a.media_sec) * s.rate + offset;
        }
        a.lyric_sec + (media - a.media_sec) * rate + offset
    }

    pub fn media_to_lyric(&self, media: f64) -> f64 {
        self.media_to_lyric_unclamped(media).max(0.0)
    }

    /// Construct the exact same affine portions used by forward playback.
    /// Negative pre-roll is included for legacy export clamping, not inverse seeking.
    pub(crate) fn playback_runs(&self) -> Option<Vec<PlaybackRun>> {
        if !self.lyric_rate.is_finite()
            || self.anchors.iter().any(|a| {
                !a.media_sec.is_finite()
                    || !a.lyric_sec.is_finite()
                    || a.media_sec < 0.0
                    || a.lyric_sec < 0.0
            })
            || self
                .anchors
                .windows(2)
                .any(|p| p[1].media_sec <= p[0].media_sec)
        {
            return None;
        }
        let rate = Self::sanitize_lyric_rate(self.lyric_rate);
        let offset = f64::from(self.offset_ms) / 1000.0;
        let mut runs = Vec::new();
        let mut add = |start, end, anchor: TimeAnchor, slope| {
            push_span(
                &mut runs,
                Span {
                    start,
                    end,
                    origin: TimeAnchor {
                        lyric_sec: anchor.lyric_sec + offset,
                        ..anchor
                    },
                    rate: slope,
                },
            );
        };
        let Some(first) = self.anchors.first().copied() else {
            add(
                f64::NEG_INFINITY,
                f64::INFINITY,
                TimeAnchor {
                    media_sec: 0.0,
                    lyric_sec: 0.0,
                },
                rate,
            );
            return Some(runs);
        };
        let prefix_rate = self
            .anchors
            .get(1)
            .and_then(|b| local_slope(first, *b))
            .unwrap_or(rate);
        add(f64::NEG_INFINITY, first.media_sec, first, prefix_rate);
        for pair in self.anchors.windows(2) {
            let s = segment(pair[0], pair[1], rate);
            add(pair[0].media_sec, s.vocal_end, pair[0], s.rate);
        }
        let last = *self.anchors.last().unwrap();
        add(last.media_sec, f64::INFINITY, last, rate);
        Some(runs)
    }

    /// Earliest actual vocal occurrence; skipped lyric timestamps have no inverse.
    pub fn lyric_to_media(&self, lyric: f64) -> Option<f64> {
        if !lyric.is_finite() {
            return None;
        }
        if self.anchors.len() <= 1 {
            if !self.lyric_rate.is_finite() {
                return None;
            }
            let a = self.anchors.first().copied().unwrap_or(TimeAnchor {
                media_sec: 0.0,
                lyric_sec: 0.0,
            });
            if !a.media_sec.is_finite()
                || !a.lyric_sec.is_finite()
                || a.media_sec < 0.0
                || a.lyric_sec < 0.0
            {
                return None;
            }
            let media = a.media_sec
                + (lyric - a.lyric_sec - f64::from(self.offset_ms) / 1000.0)
                    / Self::sanitize_lyric_rate(self.lyric_rate);
            return (media.is_finite() && media >= 0.0).then_some(media);
        }
        self.playback_runs()?
            .iter()
            .filter_map(|r| r.onset(lyric))
            .find(|m| *m >= 0.0)
    }

    /// Select the actual occurrence nearest the caller's media-time evidence.
    pub(crate) fn lyric_to_media_near(&self, lyric: f64, media_hint: f64) -> Option<f64> {
        if self.anchors.len() <= 1 || !media_hint.is_finite() {
            return self.lyric_to_media(lyric);
        }
        self.playback_runs()?
            .iter()
            .filter_map(|r| r.onset(lyric))
            .filter(|m| *m >= 0.0)
            .min_by(|a, b| (a - media_hint).abs().total_cmp(&(b - media_hint).abs()))
    }
}
