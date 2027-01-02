//! Evidence for additional *observed* CC occurrences, not duration-based looping.
use super::*;

const BLOCK: usize = 3;
const PHASE_TOL_SEC: f64 = 0.65;

fn optional_adlib(t: &str) -> bool {
    matches!(
        t,
        "oh" | "ooh" | "oooh" | "ah" | "aah" | "yeah" | "yea" | "hey" | "uh" | "woah" | "whoa"
    )
}

// Only for counting equivalent source blocks. Never rewrite the displayed text,
// remove a meaningful word, or use the relaxed key to promote an unmatched cue.
fn block_key(mut t: &[&str]) -> String {
    if t.len() >= 4 && optional_adlib(t[0]) {
        t = &t[1..];
    }
    if t.len() >= 4 && optional_adlib(t[t.len() - 1]) {
        t = &t[..t.len() - 1];
    }
    t.join(" ")
}

struct Group {
    source: Vec<usize>,
    cues: Vec<usize>,
}

fn triple(keys: &[Option<usize>], at: usize) -> Option<[usize; BLOCK]> {
    Some([keys[at]?, keys[at + 1]?, keys[at + 2]?])
}

fn cue_start(tokens: &[TimedToken], bounds: &[(usize, usize)], i: usize) -> Option<f64> {
    let &(lo, hi) = bounds.get(i)?;
    (lo < hi).then(|| tokens[lo].start_sec)
}

fn valid_block(tokens: &[TimedToken], bounds: &[(usize, usize)], at: usize) -> bool {
    let b = &bounds[at..at + BLOCK];
    b.iter().all(|&(lo, hi)| lo < hi)
        && b.windows(2).all(|p| {
            let (lo, hi) = p[0];
            let (next, _) = p[1];
            hi == next
                && tokens[next].start_sec - tokens[lo].start_sec >= 0.25
                && tokens[next].start_sec - tokens[hi - 1].end_sec <= 8.0
        })
}

fn groups(lines: &[SyncedLine], tokens: &[TimedToken], bounds: &[(usize, usize)]) -> Vec<Group> {
    if lines.len() < BLOCK || bounds.len() < BLOCK * 2 {
        return Vec::new();
    }
    let mut intern = HashMap::new();
    let source_keys: Vec<_> = lines
        .iter()
        .map(|l| {
            if !distinctive_text(&l.text) {
                return None;
            }
            let t = align_tokens(&l.text);
            let refs: Vec<_> = t.iter().map(String::as_str).collect();
            let next = intern.len();
            Some(*intern.entry(block_key(&refs)).or_insert(next))
        })
        .collect();
    let cue_keys: Vec<_> = bounds
        .iter()
        .map(|&(lo, hi)| {
            let refs: Vec<_> = tokens[lo..hi].iter().map(|t| t.norm.as_str()).collect();
            intern.get(&block_key(&refs)).copied()
        })
        .collect();
    let mut index: HashMap<[usize; BLOCK], Group> = HashMap::new();
    for i in 0..=source_keys.len() - BLOCK {
        if let Some(key) = triple(&source_keys, i) {
            index
                .entry(key)
                .or_insert_with(|| Group {
                    source: vec![],
                    cues: vec![],
                })
                .source
                .push(i);
        }
    }
    for i in 0..=cue_keys.len() - BLOCK {
        let Some(g) = triple(&cue_keys, i).and_then(|key| index.get_mut(&key)) else {
            continue;
        };
        if !valid_block(tokens, bounds, i) {
            continue;
        }
        if g.cues.last().is_some_and(|&p| {
            i < p + BLOCK
                || tokens[bounds[i].0].start_sec
                    < tokens[bounds[p + BLOCK - 1].1 - 1].end_sec - 0.05
                || tokens[bounds[i].0].start_sec - tokens[bounds[p].0].start_sec < 1.5
        }) {
            continue;
        }
        g.cues.push(i);
    }
    let mut out: Vec<_> = index.into_values().filter(|g| g.cues.len() >= 2).collect();
    out.sort_by_key(|g| (g.source[0], g.cues[0]));
    out
}

fn disjoint_count(starts: &[usize]) -> usize {
    let mut end = 0;
    let mut count = 0;
    for &i in starts {
        if i >= end {
            count += 1;
            end = i + BLOCK;
        }
    }
    count
}

/// A source may already contain a chorus twice, including an edge ad-lib.
/// Reject a one-pass clock only when CC proves an additional disjoint block.
pub(super) fn has_extra_occurrence(
    lines: &[SyncedLine],
    tokens: &[TimedToken],
    bounds: &[(usize, usize)],
) -> bool {
    groups(lines, tokens, bounds)
        .iter()
        .any(|g| g.cues.len() > disjoint_count(&g.source))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Proposal {
    Empty,
    Source(usize),
    Conflict,
}

fn propose(proposals: &mut [Proposal], cue: usize, line: usize) {
    proposals[cue] = match proposals[cue] {
        Proposal::Empty => Proposal::Source(line),
        Proposal::Source(other) if other == line => Proposal::Source(line),
        _ => Proposal::Conflict,
    };
}

fn median3(mut values: [f64; BLOCK]) -> f64 {
    values.sort_by(f64::total_cmp);
    values[1]
}

struct RepeatPhase {
    rate: f64,
    phase: f64,
    period: f64,
}

impl RepeatPhase {
    // Three homologous cue onsets in two disjoint occurrences are the minimum
    // evidence. A measured period belongs to this pair, never the song duration.
    fn measure(
        lines: &[SyncedLine],
        tokens: &[TimedToken],
        bounds: &[(usize, usize)],
        s: usize,
        a: usize,
        b: usize,
    ) -> Option<Self> {
        let start = |i| cue_start(tokens, bounds, i);
        let first = [start(a)?, start(a + 1)?, start(a + 2)?];
        let second = [start(b)?, start(b + 1)?, start(b + 2)?];
        let rate = (lines[s + 2].start_time - lines[s].start_time) / (first[2] - first[0]);
        if !(crate::clock::MIN_LYRIC_RATE..=crate::clock::MAX_LYRIC_RATE).contains(&rate) {
            return None;
        }
        let phase = median3(std::array::from_fn(|i| {
            first[i] - lines[s + i].start_time / rate
        }));
        let period = median3(std::array::from_fn(|i| second[i] - first[i]));
        let result = Self {
            rate,
            phase,
            period,
        };
        (period >= 1.5
            && (0..BLOCK).all(|i| result.fits(lines[s + i].start_time, first[i], second[i])))
        .then_some(result)
    }

    fn fits(&self, lyric: f64, a: f64, b: f64) -> bool {
        let expected = self.phase + lyric / self.rate;
        (a - expected).abs() <= PHASE_TOL_SEC
            && (b - expected - self.period).abs() <= PHASE_TOL_SEC
            && (b - a - self.period).abs() <= PHASE_TOL_SEC
    }
}

/// Recover exact full cues in a unique source block. For a long repeated run,
/// extend through ambiguous chorus rows only while *both* observed occurrences
/// agree on the exact text and the measured phase/period. No extrapolation to
/// missing captions, no modulo, and no change to YouTube playbackRate.
pub(super) fn recover_observed_occurrences(
    lines: &[SyncedLine],
    cues: &[YoutubeCaptionCue],
    tokens: &[TimedToken],
    bounds: &[(usize, usize)],
    confirmed: &mut Vec<(usize, usize, usize, bool)>,
) {
    let groups = groups(lines, tokens, bounds);
    if groups.is_empty() {
        return;
    }
    let source_exact: Vec<_> = lines
        .iter()
        .map(|l| align_tokens(&l.text).join(" "))
        .collect();
    let cue_exact: Vec<_> = bounds
        .iter()
        .map(|&(lo, hi)| {
            tokens[lo..hi]
                .iter()
                .map(|t| t.norm.as_str())
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect();
    let matches = |s: usize, c: usize| {
        !source_exact[s].is_empty() && cue_exact.get(c) == Some(&source_exact[s])
    };
    let exact_block = |s, c| (0..BLOCK).all(|i| matches(s + i, c + i));
    let mut proposals = vec![Proposal::Empty; cues.len()];
    for group in groups {
        // Multiple identical source occurrences cannot identify which translation
        // is correct without the surrounding unique anchor block.
        if group.source.len() != 1 {
            continue;
        }
        let s = group.source[0];
        for pair in group.cues.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            if !exact_block(s, a) || !exact_block(s, b) {
                continue;
            }
            // A previous unique phase anchor already covered this pair.
            if (0..BLOCK).all(|i| {
                proposals[a + i] == Proposal::Source(s + i)
                    && proposals[b + i] == Proposal::Source(s + i)
            }) {
                continue;
            }
            let Some(phase) = RepeatPhase::measure(lines, tokens, bounds, s, a, b) else {
                continue;
            };
            let fits = |l: usize, c1: usize, c2: usize| {
                matches(l, c1)
                    && matches(l, c2)
                    && cue_start(tokens, bounds, c1)
                        .zip(cue_start(tokens, bounds, c2))
                        .is_some_and(|(t1, t2)| phase.fits(lines[l].start_time, t1, t2))
            };
            let max_len = b - a; // disjoint observed windows, even if the source repeats internally
            let mut left = 0;
            let mut right = BLOCK;
            while left + right < max_len
                && left < s
                && left < a
                && fits(s - left - 1, a - left - 1, b - left - 1)
            {
                left += 1;
            }
            while left + right < max_len
                && s + right < lines.len()
                && b + right < cues.len()
                && fits(s + right, a + right, b + right)
            {
                right += 1;
            }
            for i in 0..left + right {
                propose(&mut proposals, a - left + i, s - left + i);
                propose(&mut proposals, b - left + i, s - left + i);
            }
        }
        // Even when the cadence differs between occurrences, a disjoint exact
        // unique triple still proves these three complete cues (not their neighbors).
        for c in group.cues {
            if exact_block(s, c) {
                for i in 0..BLOCK {
                    propose(&mut proposals, c + i, s + i);
                }
            }
        }
    }
    // DP confirmed spans are sorted and non-overlapping; new proposals cover
    // distinct complete cues. Search only the original spans, not every repeat.
    let original_len = confirmed.len();
    for (c, proposal) in proposals.into_iter().enumerate() {
        let Proposal::Source(line) = proposal else {
            continue;
        };
        let (lo, hi) = bounds[c];
        let idx = confirmed[..original_len].partition_point(|span| span.1 <= lo);
        if idx < original_len && confirmed[idx].0 < hi {
            continue;
        }
        confirmed.push((lo, hi, line, valid_offsets(&cues[c])));
    }
    confirmed.sort_unstable_by_key(|s| s.0);
}
