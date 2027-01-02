//! Pure-Rust Multi-Source Consensus & YouTube CC Forced-Alignment Engine (~0 MB extra RAM, <5ms).
//!
//! Responsibilities:
//! 1. ASR-tolerant multi-language tokenization (Vietnamese diacritic + phonetic folding, Latin, CJK/Kana/Hangul).
//! 2. Cross-provider lyric content consensus (`compute_cross_provider_consensus`) to reject wrong/mismatched outliers.
//! 3. Cross-provider timing calibration (`calibrate_timing_across_providers`) for Spotify/SMTC/non-CC playback.
//! 4. YouTube CC <-> Synced Lyrics geometric alignment (`align_synced_to_cc`: RANSAC global offset/tempo + Monotonic DP
//!    piecewise break detection for MV intros, mid-video skits, DJ drops, Speed Up / Slowed edits).
//! 5. YouTube CC <-> Plain Lyrics forced alignment (`align_plain_to_cc`) turning unsynced plain text into synced lyrics!

use crate::alignment_quality::{validate, AlignmentQuality, Evidence};
use crate::clock::{AutoSyncSource, LyricTimeMap, TimeAnchor, MAX_OFFSET_MS};
use crate::lrc::{
    clean_display_line, finalize_synced_lyrics, is_cjk_char, parse_any_lyrics, push_line_bubbles,
    split_line_into_words, SyncedLine, SyncedLyrics, YoutubeCaptionCue,
};
use crate::lyrics::MatchedLyrics;
use crate::providers::metadata::{
    detect_latin_iso_lang, detect_script_lang, is_hangul, is_hiragana_or_katakana, ScriptLang,
};
use crate::providers::strip_vietnamese_diacritics;
use std::collections::{HashMap, HashSet};

const ASR_ONSET_BIAS_SEC: f64 = -0.15;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncMethod {
    YtCcVerified,
    YtCcGlobalOffset,
    YtCcTempoWarp,
    YtCcPiecewise,
    HybridCc,
    TimedCc,
    CrossProviderMedian,
}

#[derive(Debug, Clone)]
pub struct AlignmentResult {
    pub time_map: LyricTimeMap,
    pub mode: SyncMethod,
    pub text_overlap_ratio: f64,
    pub matched_lines: usize,
    pub total_lines: usize,
    pub median_residual_sec: f64,
    pub summary_label: String,
}

#[derive(Debug, Clone, Default)]
pub struct ConsensusScore {
    pub agreeing_providers: usize,
    pub bonus_penalty: f64,
}

#[derive(Debug, Clone)]
pub struct TimedToken {
    cue_idx:usize,
    pub norm: String,
    pub start_sec: f64,
    pub end_sec: f64,
}

#[derive(Debug, Clone, Copy)]
struct LineCcCandidate {
    line_idx: usize,
    t_lyric: f64,
    t_media: f64,
    cc_end_sec: f64,
    tok_start: usize,
    tok_end: usize,
    score: f64,
}

// ================================================================
// 1. ASR-Tolerant Multi-Language Normalization & Tokenization
// ================================================================

fn is_cjk_family_char(c: char) -> bool {
    is_cjk_char(c) || is_hiragana_or_katakana(c) || is_hangul(c)
}

fn is_bracketed_sfx(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return true;
    }
    let is_bracketed = (trimmed.starts_with('[') && trimmed.ends_with(']'))
        || (trimmed.starts_with('(') && trimmed.ends_with(')'))
        || (trimmed.starts_with('【') && trimmed.ends_with('】'));
    if !is_bracketed {
        return false;
    }
    let low = strip_vietnamese_diacritics(trimmed);
    low.contains("music")
        || low.contains("nhac")
        || low.contains("applause")
        || low.contains("vo tay")
        || low.contains("instrumental")
        || low.contains("laughter")
        || low.contains("cheering")
        || low.contains("tieng cuoi")
}

/// Tokenizes a line/segment into normalized comparison units:
/// - CJK/Kana/Hangul characters are emitted individually (immune to line/word segmentation differences).
/// - Latin/Vietnamese words have diacritics folded and internal apostrophes stripped (`don't` -> `dont`).
pub fn align_tokens(text: &str) -> Vec<String> {
    if is_bracketed_sfx(text) {
        return Vec::new();
    }
    // Strip inline apostrophes BEFORE diacritic/punctuation folding so `don't` stays one token `dont`
    let mut no_apos = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch == '\'' || ch == '’' {
            continue;
        }
        no_apos.push(ch);
    }
    let folded = strip_vietnamese_diacritics(&no_apos);
    let mut out = Vec::new();
    let mut buf = String::new();

    for ch in folded.chars() {
        if is_cjk_family_char(ch) {
            if !buf.is_empty() {
                out.push(std::mem::take(&mut buf));
            }
            out.push(ch.to_string());
        } else if ch.is_alphanumeric() {
            buf.push(ch);
        } else if !buf.is_empty() {
            out.push(std::mem::take(&mut buf));
        }
    }
    if !buf.is_empty() {
        out.push(buf);
    }
    out
}

/// Down-weights ultra-frequent singing fillers & function words so repeated "oh yeah / em anh / the you"
/// never hijack alignment anchors away from distinctive lyric phrases.
fn token_idf_weight(tok: &str) -> f64 {
    if tok.chars().next().is_some_and(is_cjk_family_char) {
        return 1.0;
    }
    match tok {
        "oh" | "ooh" | "oooh" | "ah" | "aah" | "la" | "na" | "da" | "yeah" | "yea" | "hey"
        | "uh" | "hm" | "hmm" | "woah" | "whoa" | "a" | "i" | "im" | "the" | "and" | "to"
        | "of" | "in" | "on" | "it" | "is" | "you" | "me" | "my" | "we" | "so" | "no" | "do"
        | "be" | "em" | "anh" | "ta" | "va" | "oi" | "nha" | "nhe" | "co" | "khong"
        | "ko" | "duoc" | "roi" | "nhu" | "ma" | "thi" | "de" | "je" | "tu" | "il" | "le"
        | "un" | "et" | "el" | "que" | "en" | "es" => 0.35,
        _ => {
            if tok.len() >= 5 {
                1.2
            } else {
                1.0
            }
        }
    }
}

/// Folds common Vietnamese/Latin ASR phonetic confusions (`ch`/`tr`, `s`/`x`, `d`/`gi`/`r`, `k`/`q`/`c`, trailing `y`/`i`).
fn phonetic_signature(tok: &str) -> String {
    if tok.len() < 2 || !tok.is_ascii() {
        return tok.to_string();
    }
    let mut s = tok.to_string();
    if let Some(rest) = s.strip_prefix("ngh") {
        s = format!("ng{rest}");
    } else if let Some(rest) = s.strip_prefix("gh") {
        s = format!("g{rest}");
    } else if let Some(rest) = s.strip_prefix("tr") {
        s = format!("ch{rest}");
    } else if let Some(rest) = s.strip_prefix("gi") {
        s = format!("z{rest}");
    } else if let Some(rest) = s.strip_prefix('d') {
        s = format!("z{rest}");
    } else if let Some(rest) = s.strip_prefix('r') {
        s = format!("z{rest}");
    } else if let Some(rest) = s.strip_prefix('x') {
        s = format!("s{rest}");
    } else if let Some(rest) = s.strip_prefix('k') {
        s = format!("c{rest}");
    } else if let Some(rest) = s.strip_prefix('q') {
        s = format!("c{rest}");
    }
    if s.ends_with('y') && s.len() >= 2 {
        s.pop();
        s.push('i');
    }
    s
}

/// Bounded Levenshtein distance (returns early once distance exceeds `max_dist`).
fn bounded_levenshtein(a: &[u8], b: &[u8], max_dist: usize) -> Option<usize> {
    let la = a.len();
    let lb = b.len();
    if la.abs_diff(lb) > max_dist {
        return None;
    }
    if la == 0 {
        return Some(lb);
    }
    if lb == 0 {
        return Some(la);
    }
    let mut prev: Vec<usize> = (0..=lb).collect();
    let mut curr = vec![0usize; lb + 1];
    for i in 1..=la {
        curr[0] = i;
        let mut row_min = curr[0];
        for j in 1..=lb {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let v = (prev[j] + 1).min(curr[j - 1] + 1).min(prev[j - 1] + cost);
            curr[j] = v;
            row_min = row_min.min(v);
        }
        if row_min > max_dist {
            return None;
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    (prev[lb] <= max_dist).then_some(prev[lb])
}

/// Detects whether a lyric/caption snippet contains Vietnamese-specific characters/diacritics
/// so Vietnamese ASR phonetic folding (`d/gi/r -> z`, `tr -> ch`, `x -> s`) NEVER corrupts English/European matching!
pub(crate) fn text_looks_vietnamese(s: &str) -> bool {
    let mut vn_marks = 0usize;
    for ch in s.chars() {
        let is_vn_specific = matches!(
            ch,
            'ă' | 'Ă' | 'đ' | 'Đ' | 'ơ' | 'Ơ' | 'ư' | 'Ư'
                | 'ạ' | 'ả' | 'ã' | 'ầ' | 'ấ' | 'ậ' | 'ẩ' | 'ẫ' | 'ằ' | 'ắ' | 'ặ' | 'ẳ' | 'ẵ'
                | 'ẹ' | 'ẻ' | 'ẽ' | 'ề' | 'ế' | 'ệ' | 'ể' | 'ễ'
                | 'ị' | 'ỉ' | 'ĩ'
                | 'ọ' | 'ỏ' | 'õ' | 'ồ' | 'ố' | 'ộ' | 'ổ' | 'ỗ' | 'ờ' | 'ớ' | 'ợ' | 'ở' | 'ỡ'
                | 'ụ' | 'ủ' | 'ũ' | 'ừ' | 'ứ' | 'ự' | 'ử' | 'ữ'
                | 'ỳ' | 'ý' | 'ỵ' | 'ỷ' | 'ỹ'
                | 'Ạ' | 'Ả' | 'Ã' | 'Ầ' | 'Ấ' | 'Ậ' | 'Ẩ' | 'Ẫ' | 'Ằ' | 'Ắ' | 'Ặ' | 'Ẳ' | 'Ẵ'
                | 'Ẹ' | 'Ẻ' | 'Ẽ' | 'Ề' | 'Ế' | 'Ệ' | 'Ể' | 'Ễ'
                | 'Ị' | 'Ỉ' | 'Ĩ'
                | 'Ọ' | 'Ỏ' | 'Õ' | 'Ồ' | 'Ố' | 'Ộ' | 'Ổ' | 'Ỗ' | 'Ờ' | 'Ớ' | 'Ợ' | 'Ở' | 'Ỡ'
                | 'Ụ' | 'Ủ' | 'Ũ' | 'Ừ' | 'Ứ' | 'Ự' | 'Ử' | 'Ữ'
                | 'Ỳ' | 'Ý' | 'Ỵ' | 'Ỷ' | 'Ỹ'
                | '\u{031B}' | '\u{0323}' | '\u{0309}'
        );
        if is_vn_specific {
            vn_marks += 1;
            if vn_marks >= 2 {
                return true;
            }
        }
    }
    vn_marks >= 1 && s.chars().count() <= 24
}

/// Similarity between two normalized tokens (`0.0` = mismatch, `1.0` = exact).
#[inline]
pub(crate) fn token_match_sim_with_lang(a: &str, b: &str, use_vn_phonetics: bool) -> f64 {
    if a == b {
        return 1.0;
    }
    if a.is_empty() || b.is_empty() || !a.is_ascii() || !b.is_ascii() {
        return 0.0;
    }
    // Vietnamese ASR phonetic confusion match (e.g. "troi" vs "choi", "sau" vs "xau", "nay" vs "nai")
    // ONLY enabled when text is actually Vietnamese!
    if use_vn_phonetics
        && a.len() >= 2
        && b.len() >= 2
        && phonetic_signature(a) == phonetic_signature(b)
    {
        return 0.85;
    }
    let min_l = a.len().min(b.len());
    let max_l = a.len().max(b.len());
    if min_l >= 4 {
        let max_d = if max_l >= 7 { 2 } else { 1 };
        if let Some(d) = bounded_levenshtein(a.as_bytes(), b.as_bytes(), max_d) {
            return (1.0 - (d as f64 / max_l as f64)).max(0.65);
        }
    }
    0.0
}

fn valid_offsets(c: &YoutubeCaptionCue) -> bool {
    c.segs.len() > 1
        && c.segs.iter().all(|s| {
            s.offset_ms.is_finite()
                && s.offset_ms >= 0.
                && (c.duration_ms <= 0. || s.offset_ms < c.duration_ms)
        })
        && c.segs.windows(2).all(|p| p[0].offset_ms <= p[1].offset_ms)
        && c.segs.iter().any(|s| s.offset_ms > 20.)
}

/// Flattens YouTube CC cues (preserving exact word-level `tOffsetMs` when present!)
/// into a strictly monotonic stream of timed normalized tokens.
pub fn build_cc_token_stream(cues: &[YoutubeCaptionCue]) -> Vec<TimedToken> {
    let mut sorted: Vec<_> = cues
        .iter()
        .enumerate()
        .filter(|(_, c)| (0.0..=86_400_000.).contains(&c.start_ms) && !is_bracketed_sfx(&c.text))
        .collect();
    sorted.sort_by(|a, b| a.1.start_ms.total_cmp(&b.1.start_ms));
    let mut tokens = Vec::new();
    let mut last_start = 0.0f64;
    for i in 0..sorted.len() {
        let (cue_idx, cue) = sorted[i];
        let cue_start = cue.start_ms / 1000.;
        let next_start = sorted.get(i + 1).map(|n| n.1.start_ms / 1000.);
        let raw_dur = if cue.duration_ms > 100.0 {
            cue.duration_ms / 1000.0
        } else if let Some(ns) = next_start {
            (ns - cue_start).clamp(0.4, 10.0)
        } else {
            3.0
        };
        let bounded_dur = match next_start {
            Some(ns) if ns > cue_start + 0.15 => raw_dur.min(ns - cue_start).clamp(0.25, 14.0),
            _ => raw_dur.clamp(0.25, 14.0),
        };
        let cue_end = cue_start + bounded_dur;

        let has_word_offsets = valid_offsets(cue);
        if has_word_offsets {
            let hard_end = match next_start {
                Some(ns) if ns > cue_start + 0.10 => cue_end.min(ns - 0.01),
                _ => cue_end,
            };
            let mut seg_cursor = cue_start;
            for s_idx in 0..cue.segs.len() {
                let seg = &cue.segs[s_idx];
                let raw_s = cue_start + seg.offset_ms.max(0.0) / 1000.0;
                let s_start = raw_s.max(seg_cursor).min((hard_end - 0.03).max(cue_start));
                let raw_e = cue
                    .segs
                    .get(s_idx + 1)
                    .map(|n| cue_start + n.offset_ms.max(0.0) / 1000.0)
                    .unwrap_or(hard_end);
                let s_end = raw_e.min(hard_end.max(s_start + 0.06)).max(s_start + 0.06);
                let sub = align_tokens(&seg.text);
                if sub.is_empty() {
                    continue;
                }
                let step = (s_end - s_start) / sub.len() as f64;
                let mut cur = s_start;
                for tok in sub {
                    let st = cur.max(last_start);
                    let en = (cur + step).max(st + 0.04);
                    tokens.push(TimedToken {
                        cue_idx,
                        norm: tok,
                        start_sec: st,
                        end_sec: en,
                    });
                    last_start = st;
                    cur += step;
                }
                seg_cursor = cur;
            }
        } else {
            let sub = align_tokens(&cue.text);
            if sub.is_empty() {
                continue;
            }
            let weights: Vec<f64> = sub
                .iter()
                .map(|t| (t.chars().count() as f64 * 0.8 + 1.2).max(1.5))
                .collect();
            let total_w: f64 = weights.iter().sum();
            let mut cur = cue_start;
            for (tok, w) in sub.into_iter().zip(weights) {
                let share = (w / total_w) * bounded_dur;
                let st = cur.max(last_start);
                let en = (cur + share).max(st + 0.04);
                tokens.push(TimedToken {
                    cue_idx,
                    norm: tok,
                    start_sec: st,
                    end_sec: en,
                });
                last_start = st;
                cur += share;
            }
        }
    }

    tokens
}

/// Checks whether YouTube CC text is in a compatible script/language with the clean lyric text.
/// Prevents aligning a translated subtitle (e.g. English CC on a French/Japanese/Vietnamese song)!
pub fn is_cc_compatible_with_lyrics(lyric_sample: &str, cc_cues: &[YoutubeCaptionCue]) -> bool {
    let cc_sample: String = cc_cues
        .iter()
        .filter(|c| !is_bracketed_sfx(&c.text))
        .take(60)
        .map(|c| c.text.as_str())
        .collect::<Vec<_>>()
        .join(" ");

    if lyric_sample.trim().is_empty() || cc_sample.trim().is_empty() {
        return false;
    }

    let l_script = detect_script_lang(lyric_sample);
    let c_script = detect_script_lang(&cc_sample);

    // Allow CJK family flexibility only within same language (or Japanese <-> Chinese Kanji overlap)
    match (l_script, c_script) {
        (ScriptLang::MixedOrUnknown, _) | (_, ScriptLang::MixedOrUnknown) => {}
        (a, b) if a == b => {}
        (ScriptLang::Japanese, ScriptLang::Chinese)
        | (ScriptLang::Chinese, ScriptLang::Japanese) => {}
        // Vietnamese lyrics vs unaccented/ASCII ASR (sometimes ASR misses Vietnamese diacritics!)
        (ScriptLang::Vietnamese, ScriptLang::EnglishLatin) => {
            // Reject ONLY if CC is clearly pure English (not unaccented Vietnamese!)
            if detect_latin_iso_lang(&cc_sample) == Some("en") {
                return false;
            }
        }
        (ScriptLang::EnglishLatin, ScriptLang::Vietnamese) => {
            // English/French song with Vietnamese translated CC -> incompatible!
            return false;
        }
        _ => return false,
    }

    // Discriminate Latin languages (e.g. French song with English CC -> incompatible!)
    if matches!(l_script, ScriptLang::EnglishLatin | ScriptLang::Vietnamese)
        && matches!(c_script, ScriptLang::EnglishLatin | ScriptLang::Vietnamese)
    {
        if let (Some(li), Some(ci)) = (
            detect_latin_iso_lang(lyric_sample),
            detect_latin_iso_lang(&cc_sample),
        ) {
            if li != ci {
                return false;
            }
        }
    }

    true
}

// ================================================================
// 2. Cross-Provider Content Consensus (Anti-Wrong-Lyrics)
// ================================================================

pub fn canonical_provider_family(provider: &str) -> &'static str {
    let stripped = provider.strip_prefix("cache:").unwrap_or(provider);
    if stripped.starts_with("amll") {
        "amll"
    } else if stripped.starts_with("lrclib") {
        "lrclib"
    } else if stripped.starts_with("netease") {
        "netease"
    } else if stripped.starts_with("qq") {
        "qqmusic"
    } else if stripped.starts_with("kugou") {
        "kugou"
    } else if stripped == "override" {
        "override"
    } else {
        "other"
    }
}

struct ContentFingerprint {
    tokens: HashSet<String>,
    bigrams: HashSet<String>,
}

fn build_content_fingerprint(m: &MatchedLyrics) -> ContentFingerprint {
    let parsed = parse_any_lyrics(&m.raw_lrc, m.format, None, m.duration.max(60.0));
    let mut all_toks: Vec<String> = Vec::new();
    for line in &parsed.lines {
        all_toks.extend(align_tokens(&line.text));
    }
    let mut tokens = HashSet::with_capacity(all_toks.len());
    let mut bigrams = HashSet::with_capacity(all_toks.len());
    for t in &all_toks {
        tokens.insert(t.clone());
    }
    for w in all_toks.windows(2) {
        bigrams.insert(format!("{} {}", w[0], w[1]));
    }
    ContentFingerprint { tokens, bigrams }
}

fn fingerprint_similarity(a: &ContentFingerprint, b: &ContentFingerprint) -> f64 {
    if a.tokens.is_empty() || b.tokens.is_empty() {
        return 0.0;
    }
    let tok_ov = a.tokens.intersection(&b.tokens).count() as f64;
    let tok_dice = (2.0 * tok_ov) / ((a.tokens.len() + b.tokens.len()) as f64);

    if a.bigrams.is_empty() || b.bigrams.is_empty() {
        return tok_dice;
    }
    let bi_ov = a.bigrams.intersection(&b.bigrams).count() as f64;
    let bi_dice = (2.0 * bi_ov) / ((a.bigrams.len() + b.bigrams.len()) as f64);
    0.45 * tok_dice + 0.55 * bi_dice
}

/// Evaluates lyric-body agreement across DISTINCT providers in a candidate pool.
/// - Candidates confirmed by 1+ other providers receive strong consensus bonus (`+160..+260`).
/// - An outlier candidate disagreeing with a confirmed 2+ provider majority receives `-380` penalty!
pub fn compute_cross_provider_consensus(candidates: &[MatchedLyrics]) -> Vec<ConsensusScore> {
    let n = candidates.len();
    if n <= 1 {
        return vec![ConsensusScore::default(); n];
    }

    let families: Vec<&'static str> = candidates
        .iter()
        .map(|c| canonical_provider_family(&c.provider))
        .collect();
    let fps: Vec<ContentFingerprint> = candidates.iter().map(build_content_fingerprint).collect();

    let mut sim_matrix = vec![vec![0.0f64; n]; n];
    for i in 0..n {
        for j in (i + 1)..n {
            let s = fingerprint_similarity(&fps[i], &fps[j]);
            sim_matrix[i][j] = s;
            sim_matrix[j][i] = s;
        }
    }

    // Count how many distinct OTHER provider families agree with each candidate (`sim >= 0.46`)
    let mut agreeing_fams: Vec<HashSet<&'static str>> = vec![HashSet::new(); n];
    for i in 0..n {
        for j in 0..n {
            if i != j && families[i] != families[j] && sim_matrix[i][j] >= 0.46 {
                agreeing_fams[i].insert(families[j]);
            }
        }
    }

    // Identify indices belonging to any confirmed multi-provider consensus cluster
    let cluster_members: Vec<usize> = (0..n)
        .filter(|&i| !agreeing_fams[i].is_empty())
        .collect();
    let has_majority_cluster = cluster_members.len() >= 2;

    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let count = agreeing_fams[i].len();
        let bonus_penalty = if count >= 2 {
            260.0
        } else if count == 1 {
            160.0
        } else if has_majority_cluster {
            let max_to_cluster = cluster_members
                .iter()
                .map(|&m| sim_matrix[i][m])
                .fold(0.0f64, f64::max);
            if max_to_cluster < 0.22 {
                -380.0
            } else {
                0.0
            }
        } else {
            0.0
        };
        out.push(ConsensusScore {
            agreeing_providers: count,
            bonus_penalty,
        });
    }
    out
}

// ================================================================
// 3. Sliding-Window Ordered Line <-> CC Stream Matcher
// ================================================================

/// Scores ordered fuzzy alignment of `query` tokens against a contiguous slice `window` of CC tokens.
/// Returns `(normalized_score_0_to_1, matched_start_offset, matched_end_offset_exclusive)`.
fn score_ordered_window(
    query: &[String],
    q_weights: &[f64],
    total_q_weight: f64,
    window: &[TimedToken],
    use_vn_phonetics: bool,
) -> Option<(f64, usize, usize)> {
    let m = query.len();
    let w = window.len();
    if m == 0 || w == 0 || total_q_weight <= 0.0 {
        return None;
    }

    // Monotone LCS-like DP maximizing matched IDF weight (small: m <= 18, w <= 26)
    let cols = w + 1;
    let mut dp = vec![0.0f64; (m + 1) * cols];
    // Track which choice we took: 0 = skip query, 1 = skip window, 2 = match (i-1, j-1)
    let mut back = vec![0u8; (m + 1) * cols];

    for i in 1..=m {
        let qi = &query[i - 1];
        let wi = q_weights[i - 1];
        for j in 1..=w {
            let mut best = dp[(i - 1) * cols + j];
            let mut dir = 0u8;

            let left = dp[i * cols + (j - 1)];
            if left > best {
                best = left;
                dir = 1;
            }

            let sim = token_match_sim_with_lang(qi, &window[j - 1].norm, use_vn_phonetics);
            if sim > 0.0 {
                let diag = dp[(i - 1) * cols + (j - 1)] + sim * wi;
                if diag > best {
                    best = diag;
                    dir = 2;
                }
            }
            dp[i * cols + j] = best;
            back[i * cols + j] = dir;
        }
    }

    let raw_score = dp[m * cols + w];
    if raw_score <= 0.0 {
        return None;
    }

    // Backtrack to locate exact first & last matched token indices in `window`
    let mut ci = m;
    let mut cj = w;
    let mut first_j: Option<usize> = None;
    let mut last_j: Option<usize> = None;
    let mut first_i: Option<usize> = None;
    while ci > 0 && cj > 0 {
        match back[ci * cols + cj] {
            2 => {
                let jj = cj - 1;
                let ii = ci - 1;
                if last_j.is_none() {
                    last_j = Some(jj);
                }
                first_j = Some(jj);
                first_i = Some(ii);
                ci -= 1;
                cj -= 1;
            }
            1 => cj -= 1,
            _ => ci -= 1,
        }
    }

    let (fj, lj) = (first_j?, last_j?);
    let fi = first_i.unwrap_or(0);
    let span_sec = (window[lj].end_sec - window[fj].start_sec).max(0.0);
    // Reject pathological spans stretching across 16+ seconds for a single sung line
    let max_reasonable_span = (m as f64 * 1.15 + 4.5).clamp(6.0, 16.0);
    if span_sec > max_reasonable_span {
        return None;
    }

    // Small density penalty if the matched tokens are scattered across too many unrelated CC tokens
    let matched_tok_span = (lj - fj + 1) as f64;
    let compactness = ((m as f64) / matched_tok_span.max(m as f64)).clamp(0.55, 1.0);
    // Slight preference when line start matches near the beginning of `query` (reduces onset offset error!)
    let lead_bonus = if fi == 0 {
        1.0
    } else if fi == 1 {
        0.95
    } else {
        0.88
    };
    let norm_score = (raw_score / total_q_weight) * (0.78 + 0.22 * compactness) * lead_bonus;

    // Back-project onset only within the same CC cue so a dropped leading word never crosses an inter-cue gap.
    let mut est_start_j = fj;
    for _ in 0..fi {
        if est_start_j == 0 || window[est_start_j - 1].cue_idx != window[fj].cue_idx {
            break;
        }
        est_start_j -= 1;
    }
    Some((norm_score, est_start_j, lj + 1))
}

struct CcInvertedIndex {
    exact: HashMap<String, Vec<usize>>,
    phonetic: HashMap<String, Vec<usize>>,
}

fn build_inverted_index(cc_tokens: &[TimedToken]) -> CcInvertedIndex {
    let mut exact: HashMap<String, Vec<usize>> = HashMap::with_capacity(cc_tokens.len());
    let mut phonetic: HashMap<String, Vec<usize>> = HashMap::with_capacity(cc_tokens.len());
    for (idx, tok) in cc_tokens.iter().enumerate() {
        exact.entry(tok.norm.clone()).or_default().push(idx);
        if tok.norm.len() >= 2 && tok.norm.is_ascii() {
            phonetic
                .entry(phonetic_signature(&tok.norm))
                .or_default()
                .push(idx);
        }
    }
    CcInvertedIndex { exact, phonetic }
}

/// Reusable CC token stream + inverted index built ONCE per reconciliation pass
/// so scoring 5 pooled candidates + running alignment never rebuilds the index 6 times!
pub struct PreparedCcIndex {
    tokens: Vec<TimedToken>,
    index: CcInvertedIndex,
    cc_is_vietnamese: bool,
}

impl PreparedCcIndex {
    pub fn build(cc_cues: &[YoutubeCaptionCue]) -> Option<Self> {
        let tokens = build_cc_token_stream(cc_cues);
        if tokens.len() < 8 {
            return None;
        }
        let cc_is_vietnamese = cc_cues
            .iter()
            .take(36)
            .any(|c| text_looks_vietnamese(&c.text));
        let index = build_inverted_index(&tokens);
        Some(Self {
            tokens,
            index,
            cc_is_vietnamese,
        })
    }
}

/// Finds up to 5 distinct high-confidence CC matches for each distinctive lyric line.
/// Returns `(candidates_per_line, total_distinctive_lines, lines_with_any_match)`.
fn find_line_candidates_in_cc_indexed(
    line_texts: &[(usize, f64, &str)],
    cc_tokens: &[TimedToken],
    inv: &CcInvertedIndex,
    is_asr: bool,
    cc_is_vietnamese: bool,
) -> (Vec<Vec<LineCcCandidate>>, usize, usize) {
    let n_lines = line_texts.len();
    if n_lines == 0 || cc_tokens.is_empty() {
        return (vec![Vec::new(); n_lines], 0, 0);
    }

    let use_vn_phonetics = cc_is_vietnamese
        || line_texts
            .iter()
            .take(30)
            .any(|&(_, _, t)| text_looks_vietnamese(t));
    let exact_idx = &inv.exact;
    let phon_idx = &inv.phonetic;
    let min_sim = if is_asr { 0.44 } else { 0.52 };
    let bias = if is_asr { ASR_ONSET_BIAS_SEC } else { 0.0 };

    let mut per_line: Vec<Vec<LineCcCandidate>> = vec![Vec::new(); n_lines];
    let mut distinctive_lines = 0usize;
    let mut matched_distinctive = 0usize;

    for (slot, &(line_idx, t_lyric, text)) in line_texts.iter().enumerate() {
        if crate::providers::metadata::is_credit_or_meta_line(text.trim()) {
            continue;
        }
        let mut query = align_tokens(text);
        if query.len() > 18 {
            query.truncate(18);
        }
        let m = query.len();
        let is_cjk = query
            .first()
            .is_some_and(|t| t.chars().next().is_some_and(is_cjk_family_char));
        let min_tokens = if is_cjk { 3 } else { 2 };
        if m < min_tokens {
            continue;
        }
        let q_weights: Vec<f64> = query.iter().map(|t| token_idf_weight(t)).collect();
        let total_w: f64 = q_weights.iter().sum();
        if (!is_cjk && total_w < 1.55) || (is_cjk && m < 3) {
            continue;
        }
        distinctive_lines += 1;

        // Collect candidate starting indices in `cc_tokens` via exact + phonetic inverted index
        let mut seed_votes: HashMap<usize, u8> = HashMap::new();
        for (qi, qtok) in query.iter().enumerate() {
            if let Some(positions) = exact_idx.get(qtok.as_str()) {
                // Skip overly generic words appearing >40 times in the song unless query is very short
                if positions.len() <= 45 || m <= 3 {
                    for &p in positions {
                        let start_guess = p.saturating_sub(qi);
                        // Bucket by 2 tokens to avoid redundant overlapping DP evaluations
                        let bucket = start_guess / 2;
                        let entry = seed_votes.entry(bucket).or_insert(0);
                        *entry = entry.saturating_add(2);
                    }
                }
            } else if use_vn_phonetics && qtok.len() >= 2 && qtok.is_ascii() {
                let psig = phonetic_signature(qtok);
                if let Some(positions) = phon_idx.get(&psig) {
                    if positions.len() <= 35 {
                        for &p in positions {
                            let start_guess = p.saturating_sub(qi);
                            let bucket = start_guess / 2;
                            let entry = seed_votes.entry(bucket).or_insert(0);
                            *entry = entry.saturating_add(1);
                        }
                    }
                }
            }
        }

        if seed_votes.is_empty() {
            continue;
        }

        // Evaluate top candidate buckets by vote count
        let mut buckets: Vec<(usize, u8)> = seed_votes.into_iter().collect();
        buckets.sort_by_key(|a| (std::cmp::Reverse(a.1), a.0));
        buckets.truncate(22);

        let win_len = (m + (m / 2).clamp(3, 8)).min(26);
        let mut raw_hits: Vec<LineCcCandidate> = Vec::new();
        for (bucket, _votes) in buckets {
            let start = (bucket * 2).saturating_sub(1);
            let end = (start + win_len).min(cc_tokens.len());
            if start >= end {
                continue;
            }
            if let Some((sc, rel_s, rel_e)) = score_ordered_window(
                &query,
                &q_weights,
                total_w,
                &cc_tokens[start..end],
                use_vn_phonetics,
            ) {
                if sc >= min_sim {
                    let tok_s = start + rel_s;
                    let tok_e = (start + rel_e).min(cc_tokens.len());
                    if tok_s < tok_e {
                        let t_media = (cc_tokens[tok_s].start_sec + bias).max(0.0);
                        let cc_end = (cc_tokens[tok_e - 1].end_sec + bias).max(t_media + 0.25);
                        raw_hits.push(LineCcCandidate {
                            line_idx,
                            t_lyric,
                            t_media,
                            cc_end_sec: cc_end,
                            tok_start: tok_s,
                            tok_end: tok_e,
                            score: sc,
                        });
                    }
                }
            }
        }

        if raw_hits.is_empty() {
            continue;
        }

        // Retain close repetitions but suppress multiple windows around the same tokens.
        raw_hits.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then(a.tok_start.cmp(&b.tok_start))
        });
        let mut kept: Vec<LineCcCandidate> = Vec::with_capacity(5);
        for hit in raw_hits {
            if kept.iter().all(|k| {
                let overlap = k
                    .tok_end
                    .min(hit.tok_end)
                    .saturating_sub(k.tok_start.max(hit.tok_start));
                5 * overlap <= 3 * (k.tok_end - k.tok_start).min(hit.tok_end - hit.tok_start)
            }) {
                kept.push(hit);
                if kept.len() >= 5 {
                    break;
                }
            }
        }
        if !kept.is_empty() {
            matched_distinctive += 1;
            kept.sort_by(|a, b| {
                a.t_media
                    .partial_cmp(&b.t_media)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            per_line[slot] = kept;
        }
    }

    (per_line, distinctive_lines, matched_distinctive)
}

/// Fast text-verification score (`0.0..=1.0`) reusing a pre-built `PreparedCcIndex`.
pub fn score_candidate_against_cc_prepared(
    candidate: &MatchedLyrics,
    cc_cues: &[YoutubeCaptionCue],
    prepared: &PreparedCcIndex,
    is_asr: bool,
) -> Option<f64> {
    if cc_cues.is_empty() {
        return None;
    }
    let parsed = parse_any_lyrics(
        &candidate.raw_lrc,
        candidate.format,
        None,
        candidate.duration.max(60.0),
    );
    if parsed.lines.is_empty() {
        return None;
    }
    let sample: String = parsed
        .lines
        .iter()
        .take(40)
        .map(|l| l.text.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    if !is_cc_compatible_with_lyrics(&sample, cc_cues) {
        return None;
    }

    let line_refs: Vec<(usize, f64, &str)> = parsed
        .lines
        .iter()
        .enumerate()
        .map(|(idx, l)| (idx, l.start_time, l.text.as_str()))
        .collect();
    let (per_line, distinctive, _matched) = find_line_candidates_in_cc_indexed(
        &line_refs,
        &prepared.tokens,
        &prepared.index,
        is_asr,
        prepared.cc_is_vietnamese,
    );
    if distinctive == 0 {
        return None;
    }

    let path = run_piecewise_monotonic_dp(&per_line, None);
    let text = per_line
        .iter()
        .filter_map(|v| v.iter().map(|c| c.score).reduce(f64::max))
        .sum::<f64>()
        / distinctive as f64;
    let mut score = 0.40 * text + 0.30 * path.len() as f64 / distinctive as f64;
    let mut weight = 0.70;
    let mut tempo = false;
    if !candidate.is_plain && path.len() >= 3 {
        let mut pairs = path
            .windows(2)
            .filter_map(|w| {
                let dm = w[1].t_media - w[0].t_media;
                (dm >= 1.).then_some(((w[1].t_lyric - w[0].t_lyric) / dm, dm))
            })
            .collect::<Vec<_>>();
        if !pairs.is_empty() {
            let rate = weighted_median(&mut pairs).clamp(0.55, 1.85);
            let ratio = pairs
                .iter()
                .filter(|(r, dt)| ((r / rate - 1.) * dt).abs() <= 0.8)
                .count() as f64
                / pairs.len() as f64;
            tempo = pairs.len() >= 4 && ratio >= 0.8 && (rate - 1.).abs() > 0.02;
            score += 0.20 * ratio;
            weight += 0.20;
        }
    }
    let media = (cc_cues.last()?.start_ms + cc_cues.last()?.duration_ms) / 1000.;
    if !tempo && candidate.duration > 0. && media > 0. {
        score += 0.10 * (1. - (candidate.duration / media).ln().abs() / 1.5f64.ln()).clamp(0., 1.);
        weight += 0.10;
    }
    Some((score / weight).clamp(0., 1.))
}

// ================================================================
// 4. Synced Lyrics <-> YouTube CC Alignment (RANSAC + Piecewise DP)
// ================================================================

fn weighted_median(pairs: &mut [(f64, f64)]) -> f64 {
    if pairs.is_empty() {
        return 0.0;
    }
    pairs.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let total_w: f64 = pairs.iter().map(|(_, w)| *w).sum();
    if total_w <= 0.0 {
        return pairs[pairs.len() / 2].0;
    }
    let half = total_w * 0.5;
    let mut acc = 0.0;
    for &(val, w) in pairs.iter() {
        acc += w;
        if acc >= half {
            return val;
        }
    }
    pairs.last().map(|p| p.0).unwrap_or(0.0)
}

fn margin(c: &LineCcCandidate, row: &[LineCcCandidate]) -> f64 {
    c.score
        - row
            .iter()
            .filter(|x| x.tok_start != c.tok_start || x.tok_end != c.tok_end)
            .map(|x| x.score)
            .fold(0., f64::max)
}
fn distinctive_text(text: &str) -> bool {
    if crate::providers::metadata::is_credit_or_meta_line(text.trim()) {
        return false;
    }
    let q = align_tokens(text);
    let is_cjk = q
        .first()
        .is_some_and(|t| t.chars().next().is_some_and(is_cjk_family_char));
    if is_cjk {
        q.len() >= 3
    } else {
        q.len() >= 2 && q.iter().map(|t| token_idf_weight(t)).sum::<f64>() >= 1.55
    }
}
fn run_offset(run: &[LineCcCandidate], rate: f64) -> f64 {
    weighted_median(
        &mut run
            .iter()
            .map(|c| (c.t_lyric - rate * c.t_media, c.score))
            .collect::<Vec<_>>(),
    )
}
fn evaluate_global_model(
    per_line: &[Vec<LineCcCandidate>],
    rate: f64,
    offset: f64,
    inlier_tol: f64,
) -> (f64, Vec<LineCcCandidate>) {
    let mut inliers: Vec<LineCcCandidate> = Vec::new();
    let mut total_score = 0.0f64;
    let mut last_media = -1e9f64;

    for cands in per_line {
        let mut best: Option<(f64, LineCcCandidate)> = None;
        for &c in cands {
            if c.t_media <= last_media || inliers.last().is_some_and(|p| p.tok_end > c.tok_start) {
                continue;
            }
            let pred_lyric = rate * c.t_media + offset;
            let err = (pred_lyric - c.t_lyric).abs();
            if err <= inlier_tol {
                let w = c.score * (1.0 - (err / (inlier_tol * 1.35)));
                if best.is_none_or(|(bw, _)| w > bw) {
                    best = Some((w, c));
                }
            }
        }
        if let Some((w, chosen)) = best {
            last_media = chosen.t_media;
            total_score += w;
            inliers.push(chosen);
        }
    }
    (total_score, inliers)
}

/// Runs Monotonic DP over line->CC matches to recover the optimal ordered sequence even across
/// mid-song MV dialogue skits, DJ drops, or cut verses!
fn run_piecewise_monotonic_dp(
    per_line: &[Vec<LineCcCandidate>],
    global_rate: Option<f64>,
) -> Vec<LineCcCandidate> {
    // Flatten non-empty candidates while preserving line index order
    let mut nodes: Vec<LineCcCandidate> = Vec::new();
    for cands in per_line {
        for &c in cands {
            nodes.push(c);
        }
    }
    let n = nodes.len();
    if n == 0 {
        return Vec::new();
    }

    let mut dp = vec![0.0f64; n];
    let mut prev: Vec<Option<usize>> = vec![None; n];

    for i in 0..n {
        let cur = nodes[i];
        let base_reward = cur.score * 10.0;
        let mut best_val = base_reward;
        let mut best_prev: Option<usize> = None;

        for j in (0..i).rev() {
            let p = nodes[j];
            if p.line_idx >= cur.line_idx || p.tok_end > cur.tok_start {
                continue;
            }
            // Don't link across too many skipped lines if unnecessary
            if cur.line_idx - p.line_idx > 28 {
                break;
            }
            let dm = cur.t_media - p.t_media;
            let dl = cur.t_lyric - p.t_lyric;
            if dm <= 0.25 || dl <= 0.25 {
                continue;
            }
            let trans = if let Some(global_rate) = global_rate {
                let expected_dl = dm * global_rate;
                let shift_delta = (dl - expected_dl).abs() / global_rate;
                if shift_delta <= 1.5 {
                    4.5 - shift_delta * 1.2
                } else {
                    let skipped = per_line[p.line_idx + 1..cur.line_idx]
                        .iter()
                        .filter(|v| !v.is_empty())
                        .count();
                    -6. - 2.5 * shift_delta.ln_1p() - 0.8 * skipped.min(8) as f64
                }
            } else {
                0.
            };
            let cand_val = dp[j] + base_reward + trans;
            if cand_val > best_val {
                best_val = cand_val;
                best_prev = Some(j);
            }
        }
        dp[i] = best_val;
        prev[i] = best_prev;
    }

    let Some(mut cur_idx) = (0..n).max_by(|&a, &b| {
        dp[a]
            .partial_cmp(&dp[b])
            .unwrap_or(std::cmp::Ordering::Equal)
    }) else {
        return Vec::new();
    };

    let mut path = Vec::new();
    loop {
        path.push(nodes[cur_idx]);
        match prev[cur_idx] {
            Some(p) => cur_idx = p,
            None => break,
        }
    }
    path.reverse();
    path
}

/// Aligns already-synced lyrics (`TTML`, `YRC`, `KRC`, `LRC`) onto YouTube CC (Manual or Auto-ASR)
/// without destroying word-level timestamps — outputting a clean `LyricTimeMap` (global offset,
/// tempo rate, or piecewise `TimeAnchor` segments for MV dialogue skits / DJ drops)!
#[cfg(test)]
pub fn align_synced_to_cc(
    lines: &[SyncedLine],
    cc_cues: &[YoutubeCaptionCue],
    is_asr: bool,
) -> Option<AlignmentResult> {
    let prepared = PreparedCcIndex::build(cc_cues)?;
    align_synced_to_cc_prepared(lines, cc_cues, &prepared, is_asr)
}

pub fn align_synced_to_cc_prepared(
    lines: &[SyncedLine],
    cc_cues: &[YoutubeCaptionCue],
    prepared: &PreparedCcIndex,
    is_asr: bool,
) -> Option<AlignmentResult> {
    if lines.len() < 3 || cc_cues.is_empty() || prepared.tokens.len() < 10 {
        return None;
    }

    let sample: String = lines
        .iter()
        .take(45)
        .map(|l| l.text.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    if !is_cc_compatible_with_lyrics(&sample, cc_cues) {
        return None;
    }

    let line_refs: Vec<(usize, f64, &str)> = lines
        .iter()
        .enumerate()
        .map(|(i, l)| (i, l.start_time, l.text.as_str()))
        .collect();
    let (per_line, distinctive, matched_any) = find_line_candidates_in_cc_indexed(
        &line_refs,
        &prepared.tokens,
        &prepared.index,
        is_asr,
        prepared.cc_is_vietnamese,
    );
    if distinctive == 0 || matched_any < 2 {
        return None;
    }

    let overlap_ratio = matched_any as f64 / distinctive as f64;
    let min_overlap = if is_asr { 0.16 } else { 0.22 };
    if overlap_ratio < min_overlap {
        return None;
    }

    // Collect top candidate anchors for RANSAC hypothesis generation
    let mut flat_cands: Vec<LineCcCandidate> =
        per_line.iter().flat_map(|v| v.iter().copied()).collect();
    if flat_cands.len() < 2 {
        return None;
    }
    flat_cands.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let sample_cands: Vec<LineCcCandidate> = flat_cands.into_iter().take(70).collect();

    let inlier_tol = if is_asr { 1.75 } else { 1.40 };
    let mut best_model = (1.0f64, 0.0f64);
    let mut best_score = -1.0f64;
    let mut best_inliers: Vec<LineCcCandidate> = Vec::new();

    // 1A. Pure-shift hypotheses (r = 1.0) — exact for MVs with intros & offset studio LRCs
    for c in &sample_cands {
        let b = c.t_lyric - c.t_media;
        let (sc, inl) = evaluate_global_model(&per_line, 1.0, b, inlier_tol);
        // Small parsimony bonus for pure shift (r = 1.0) so ASR noise never tilts a 1.00x song!
        let adj = sc * 1.06;
        if adj > best_score {
            best_score = adj;
            best_model = (1.0, b);
            best_inliers = inl;
        }
    }

    let unit_offset = run_offset(&best_inliers, 1.);
    // 1B. Affine hypotheses — catches Speed Up / Slowed / Content-ID 1.03x edits!
    let affine_pool: Vec<LineCcCandidate> = sample_cands.iter().copied().take(36).collect();
    for i in 0..affine_pool.len() {
        for j in (i + 1)..affine_pool.len() {
            let (a, b) = if affine_pool[i].line_idx < affine_pool[j].line_idx {
                (affine_pool[i], affine_pool[j])
            } else if affine_pool[j].line_idx < affine_pool[i].line_idx {
                (affine_pool[j], affine_pool[i])
            } else {
                continue;
            };
            let dm = b.t_media - a.t_media;
            let dl = b.t_lyric - a.t_lyric;
            if dm < 15.0 || dl < 12.0 {
                continue;
            }
            let r = dl / dm;
            if !(crate::clock::MIN_LYRIC_RATE..=crate::clock::MAX_LYRIC_RATE).contains(&r) {
                continue;
            }
            let off = a.t_lyric - r * a.t_media;
            let (sc, inl) = evaluate_global_model(&per_line, r, off, inlier_tol);
            if sc > best_score {
                best_score = sc;
                best_model = (r, off);
                best_inliers = inl;
            }
        }
    }

    let min_required_inliers = if lines.len() < 8 { 2 } else { 3 };
    if best_inliers.len() < min_required_inliers {
        return None;
    }

    // Refine global (r, b) via weighted Theil-Sen median slope + weighted median offset
    let mut slopes: Vec<(f64, f64)> = Vec::new();
    for i in 0..best_inliers.len() {
        for j in (i + 1)..best_inliers.len() {
            let dm = best_inliers[j].t_media - best_inliers[i].t_media;
            let dl = best_inliers[j].t_lyric - best_inliers[i].t_lyric;
            if dm >= 12.0 && dl > 4.0 {
                let s = dl / dm;
                if (crate::clock::MIN_LYRIC_RATE..=crate::clock::MAX_LYRIC_RATE).contains(&s) {
                    let w = (best_inliers[i].score * best_inliers[j].score) * dm.min(90.0);
                    slopes.push((s, w));
                }
            }
        }
    }
    let mut refined_rate = if !slopes.is_empty() && (best_model.0 - 1.0).abs() >= 0.010 {
        weighted_median(&mut slopes)
    } else if !slopes.is_empty() {
        let med_s = weighted_median(&mut slopes);
        if (med_s - 1.0).abs() >= 0.018 {
            med_s
        } else {
            1.0
        }
    } else {
        best_model.0
    };

    if (refined_rate - 1.0).abs() < 0.012 {
        refined_rate = 1.0;
    } else {
        refined_rate = (refined_rate * 1000.0).round() / 1000.0;
    }

    let mut off_samples: Vec<(f64, f64)> = best_inliers
        .iter()
        .map(|c| (c.t_lyric - refined_rate * c.t_media, c.score))
        .collect();
    let refined_offset = weighted_median(&mut off_samples);

    // 2. Check for Piecewise Structural Breaks (MV mid-song dialogue / DJ drop / cut verse) via DP.
    // Also probe `rate = 1.0` piecewise when RANSAC tilted the slope across a 35-45s MV dialogue break!
    let extract_confirmed_runs = |rate: f64| -> Vec<Vec<LineCcCandidate>> {
        let dp_path = run_piecewise_monotonic_dp(&per_line, Some(rate));
        let mut runs: Vec<Vec<LineCcCandidate>> = Vec::new();
        for pt in &dp_path {
            if margin(pt, &per_line[pt.line_idx]) < 0.12 {
                continue;
            }
            let pt_off = pt.t_lyric - rate * pt.t_media;
            let fits_last = runs.last().is_some_and(|run| {
                let mut offs: Vec<(f64, f64)> = run
                    .iter()
                    .map(|r| (r.t_lyric - rate * r.t_media, r.score))
                    .collect();
                let med = weighted_median(&mut offs);
                (pt_off - med).abs() <= 1.35
            });
            if fits_last {
                if let Some(last) = runs.last_mut() {
                    last.push(*pt);
                }
            } else {
                runs.push(vec![*pt]);
            }
        }
        runs
            .into_iter()
            .filter(|r| {
                if r.len() < 3 || r.last().unwrap().t_media - r[0].t_media < 6. {
                    return false;
                }
                let off = run_offset(r, rate);
                weighted_median(
                    &mut r
                        .iter()
                        .map(|c| (((c.t_lyric - rate * c.t_media - off) / rate).abs(), 1.))
                        .collect::<Vec<_>>(),
                ) <= 0.45
            })
            .collect()
    };

    let mut models = Vec::new();
    let mut sung = lines.iter().filter(|l| distinctive_text(&l.text));
    let first_sung = sung.next()?.start_time;
    let last_sung = sung.next_back().map_or(first_sung, |l| l.start_time);
    let bounds = (first_sung, last_sung);
    let mut consider = |mode, mut map: LyricTimeMap, cuts: &[f64]| {
        map.set_auto_synced(AutoSyncSource::YoutubeCc);
        // Do not hide outliers by validating only RANSAC inliers.
        let mut chosen: Vec<(LineCcCandidate, bool)> = Vec::new();
        for row in &per_line {
            let Some(best) = row.iter().max_by(|a, b| a.score.total_cmp(&b.score)) else {
                continue;
            };
            if margin(best, row) >= 0.12 {
                chosen.push((*best, true));
            } else {
                let mut fits = row
                    .iter()
                    .filter(|c| (map.lyric_to_media(c.t_lyric) - c.t_media).abs() <= 0.65);
                let Some(one) = fits.next() else { continue };
                if fits.next().is_some() {
                    continue;
                }
                chosen.push((*one, false));
            }
        }
        let mut filtered: Vec<(LineCcCandidate, bool)> = Vec::with_capacity(chosen.len());
        for &(c, ind) in &chosen {
            let err = (map.lyric_to_media(c.t_lyric) - c.t_media).abs();
            // A missed repeat (e.g. ASR dropped chorus #2) pointing back to tokens already owned by
            // another well-fitting line is missing coverage, not a structural inversion.
            let owned_by_better_fit = chosen.iter().any(|&(other, _)| {
                other.line_idx != c.line_idx
                    && {
                        let ov = c
                            .tok_end
                            .min(other.tok_end)
                            .saturating_sub(c.tok_start.max(other.tok_start));
                        ov * 2 > (c.tok_end - c.tok_start).max(1)
                    }
                    && {
                        let oerr = (map.lyric_to_media(other.t_lyric) - other.t_media).abs();
                        oerr <= 0.65 && oerr + 0.5 < err
                    }
            });
            if owned_by_better_fit || (c.score < 0.65 && err > 1.5) {
                continue;
            }
            filtered.push((c, ind));
        }
        let mut evidence = Vec::with_capacity(filtered.len());
        let mut independent = 0usize;
        let mut prev_end = 0usize;
        let mut prev_media = f64::NEG_INFINITY;
        for (c, ind) in filtered {
            // Allow <=2-token same-cue back-projection overlap while rejecting temporal/structural swaps.
            if c.t_media <= prev_media || c.tok_start + 2 < prev_end || c.tok_end <= prev_end {
                return;
            }
            if ind {
                independent += 1;
            }
            prev_end = c.tok_end;
            prev_media = c.t_media;
            evidence.push(Evidence {
                index: c.line_idx,
                media: c.t_media,
                lyric: c.t_lyric,
            });
        }
        if independent < 3 {
            return;
        }
        let d = validate(&map, &evidence, distinctive, bounds, cuts);
        if d.quality == AlignmentQuality::Verified {
            models.push((mode, map, evidence.len(), d));
        }
    };
    consider(SyncMethod::YtCcVerified, LyricTimeMap::default(), &[]);
    for (rate, off) in [(1., unit_offset), (refined_rate, refined_offset)] {
        let mut map = LyricTimeMap {
            lyric_rate: rate,
            ..Default::default()
        };
        if off.abs() > 59. {
            let mid = best_inliers[best_inliers.len() / 2];
            map.anchors.push(TimeAnchor {
                media_sec: mid.t_media,
                lyric_sec: (rate * mid.t_media + off).max(0.),
            });
        } else {
            map.offset_ms = (off * 1000.).round() as i32;
        }
        consider(
            if rate == 1. {
                SyncMethod::YtCcGlobalOffset
            } else {
                SyncMethod::YtCcTempoWarp
            },
            map,
            &[],
        );
    }
    for rate in [1., refined_rate].into_iter().take(if refined_rate == 1. { 1 } else { 2 }) {
        let runs = extract_confirmed_runs(rate);
        if runs.len() < 2 {
            continue;
        }
        let mut cuts = Vec::new();
        let supported = runs.windows(2).all(|w| {
            let a = w[0].last().unwrap();
            let b = w[1][0];
            let shift = (b.t_lyric - a.t_lyric) / rate - (b.t_media - a.t_media);
            let skipped = lines[a.line_idx + 1..b.line_idx]
                .iter()
                .filter(|l| distinctive_text(&l.text))
                .count();
            if shift > 1.5 && skipped >= 2 {
                cuts.push(b.t_media);
                return true;
            }
            if shift.abs() <= 4. {
                return true;
            }
            // A pause or dialogue must not hide another matched verse.
            shift < 0.
                && b.t_media - a.cc_end_sec >= -shift - 1.5
                && !per_line
                    .iter()
                    .flatten()
                    .any(|c| c.tok_start >= a.tok_end && c.tok_end <= b.tok_start)
        });
        if !supported {
            continue;
        }
        let mut map = LyricTimeMap {
            lyric_rate: rate,
            ..Default::default()
        };
        for run in runs {
            let off = run_offset(&run, rate);
            for p in [&run[0], run.last().unwrap()] {
                map.anchors.push(TimeAnchor {
                    media_sec: p.t_media,
                    lyric_sec: (rate * p.t_media + off).max(0.),
                });
            }
        }
        consider(SyncMethod::YtCcPiecewise, map, &cuts);
    }
    let coverage = models.iter().map(|m| m.3.coverage).reduce(f64::max)?;
    models.retain(|m| m.3.coverage >= coverage - 0.05);
    let p90 = models.iter().filter_map(|m| m.3.p90).reduce(f64::min)?;
    let (mode, time_map, matched_lines, diag) = models
        .into_iter()
        .find(|m| m.3.p90.is_some_and(|p| p <= p90 + 0.10))?;
    // The source-to-video map cannot represent a positively identified extra
    // occurrence of a source block. Let Hybrid construct that separate occurrence.
    if !exact_repeated_blocks(lines, &prepared.tokens, &cue_token_bounds(&prepared.tokens, cc_cues.len())).is_empty() {
        return None;
    }
    let median_res = diag.median?;
    let cc_tag = if is_asr { "YT ASR" } else { "YT CC" };
    let summary_label = match mode {
        SyncMethod::YtCcVerified => format!("✓ Khớp chuẩn {cc_tag} ({matched_lines} câu)"),
        SyncMethod::YtCcGlobalOffset => {
            let off_sec = if !time_map.anchors.is_empty() {
                time_map.anchors[0].lyric_sec - time_map.anchors[0].media_sec
            } else {
                time_map.offset_ms as f64 / 1000.0
            };
            format!(
                "🎯 Tự căn {cc_tag} ({}{:.2}s · {matched_lines} câu)",
                if off_sec >= 0.0 { "+" } else { "" },
                off_sec
            )
        }
        SyncMethod::YtCcTempoWarp => {
            let off_sec = if !time_map.anchors.is_empty() {
                time_map.anchors[0].lyric_sec - time_map.lyric_rate * time_map.anchors[0].media_sec
            } else {
                time_map.offset_ms as f64 / 1000.0
            };
            format!(
                "🎯 Tự căn {cc_tag} ({:.2}x · {}{:.1}s)",
                time_map.lyric_rate,
                if off_sec >= 0.0 { "+" } else { "" },
                off_sec
            )
        }
        SyncMethod::YtCcPiecewise => format!(
            "🎯 Tự căn theo đoạn {cc_tag} ({} neo · {matched_lines} câu)",
            time_map.anchors.len()
        ),
        SyncMethod::HybridCc | SyncMethod::TimedCc | SyncMethod::CrossProviderMedian => {
            format!("🎯 Tự căn {cc_tag}")
        }
    };

    Some(AlignmentResult {
        time_map,
        mode,
        text_overlap_ratio: overlap_ratio,
        matched_lines,
        total_lines: lines.len(),
        median_residual_sec: median_res,
        summary_label: format!("{} · P90 {:.2}s", summary_label, diag.p90?),
    })
}

// ================================================================

// 5. Plain (Unsynced) Lyrics <-> YouTube CC Forced Alignment
// ================================================================

/// Upgrades unsynced plain lyrics (e.g. `lrclib_plain`) into full `SyncedLyrics` with exact
/// YouTube CC timestamps (including word-level timing on matched lines when CC has `tOffsetMs`!).
#[cfg(test)]
pub fn align_plain_to_cc(
    plain_text: &str,
    cc_cues: &[YoutubeCaptionCue],
    is_asr: bool,
    duration: f64,
) -> Option<(SyncedLyrics, AlignmentResult)> {
    let prepared = PreparedCcIndex::build(cc_cues)?;
    align_plain_to_cc_prepared(plain_text, cc_cues, &prepared, is_asr, duration)
}

/// Reuses a pre-built `PreparedCcIndex` for plain-lyrics forced alignment without rebuilding
/// the CC token stream and inverted index a second time.
#[cfg(test)]
pub fn align_plain_to_cc_prepared(
    plain_text: &str,
    cc_cues: &[YoutubeCaptionCue],
    prepared: &PreparedCcIndex,
    is_asr: bool,
    duration: f64,
) -> Option<(SyncedLyrics, AlignmentResult)> {
    let parsed = crate::lrc::parse_plain_lyrics_full(plain_text, duration);
    let h = hybrid_cc(&parsed.lines, cc_cues, prepared, is_asr)?;
    Some((h.synced, h.info))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineTimingSource {
    WordOffsets,
    Cue,
    Fallback,
}
pub struct HybridAlignment {
    pub synced: SyncedLyrics,
    pub info: AlignmentResult,
    pub sources: Vec<LineTimingSource>,
}

fn cue_token_bounds(tokens: &[TimedToken], cue_count: usize) -> Vec<(usize, usize)> {
    let mut bounds = vec![(0, 0); cue_count];
    let mut idx = 0;
    while idx < tokens.len() {
        let cid = tokens[idx].cue_idx;
        let end = idx + tokens[idx..].iter().take_while(|t| t.cue_idx == cid).count();
        bounds[cid] = (idx, end);
        idx = end;
    }
    bounds
}

/// Three consecutive, distinctive source lines match three complete, consecutive
/// CC cues exactly in two separate locations. An isolated phrase or ambiguous
/// source block is not sufficient evidence for a structural repeat.
fn exact_repeated_blocks(
    lines: &[SyncedLine],
    tokens: &[TimedToken],
    cue_bounds: &[(usize, usize)],
) -> Vec<(usize, usize)> {
    if cue_bounds.len() < 6 {
        return Vec::new();
    }
    let mut source_index: HashMap<String, Vec<usize>> = HashMap::new();
    for (idx, line) in lines.iter().enumerate() {
        if !distinctive_text(&line.text) || crate::providers::metadata::is_credit_or_meta_line(line.text.trim()) {
            continue;
        }
        source_index.entry(align_tokens(&line.text).join(" ")).or_default().push(idx);
    }
    let exact: Vec<&[usize]> = cue_bounds.iter().map(|&(lo, hi)| {
        let key = tokens[lo..hi].iter().map(|t| t.norm.as_str()).collect::<Vec<_>>().join(" ");
        source_index.get(&key).map_or(&[][..], Vec::as_slice)
    }).collect();
    let mut occurrences: HashMap<usize, Vec<usize>> = HashMap::new();
    for c in 0..cue_bounds.len() - 2 {
        if (c..c + 2).any(|i| {
            let (first, hi) = cue_bounds[i];
            let (lo, next_hi) = cue_bounds[i + 1];
            hi == 0 || lo == next_hi || hi != lo
                || tokens[lo].start_sec - tokens[first].start_sec < 0.25
                || tokens[lo].start_sec - tokens[hi - 1].end_sec > 8.
        }) {
            continue;
        }
        let mut matches = exact[c].iter().copied().filter(|idx| {
            exact[c + 1].contains(&(idx + 1)) && exact[c + 2].contains(&(idx + 2))
        });
        if let Some(idx) = matches.next() {
            if matches.next().is_none() {
                occurrences.entry(idx).or_default().push(c);
            }
        }
    }
    // Process in video order, including when the same source text appears again later.
    let mut blocks = Vec::new();
    for (idx, starts) in occurrences {
        let first = starts[0];
        let last = *starts.last().unwrap();
        if last - first >= 3
            && tokens[cue_bounds[last].0].start_sec >= tokens[cue_bounds[first + 2].1 - 1].end_sec - 0.05
            && tokens[cue_bounds[last].0].start_sec - tokens[cue_bounds[first].0].start_sec >= 1.5
        {
            blocks.extend(starts.into_iter().map(|c| (c, idx)));
        }
    }
    blocks.sort_unstable();
    blocks
}

fn recover_exact_repeated_blocks(
    lines: &[SyncedLine],
    cues: &[YoutubeCaptionCue],
    tokens: &[TimedToken],
    cue_bounds: &[(usize, usize)],
    confirmed: &mut Vec<(usize, usize, usize, bool)>,
) {
    for (c, idx) in exact_repeated_blocks(lines, tokens, cue_bounds) {
        let spans = (0..3).map(|i| {
            let (lo, hi) = cue_bounds[c + i];
            (lo, hi, idx + i, valid_offsets(&cues[c + i]))
        }).collect::<Vec<_>>();
        if spans.iter().any(|&(lo, hi, idx, _)| {
            confirmed.iter().any(|&(a, b, j, _)| lo < b && a < hi && (a, b, j) != (lo, hi, idx))
        }) {
            continue;
        }
        for span in spans {
            if !confirmed.contains(&span) {
                confirmed.push(span);
            }
        }
    }
    confirmed.sort_unstable_by_key(|s| s.0);
}

fn contextual_margin(
    path: &[LineCcCandidate],
    i: usize,
    rows: &[Vec<LineCcCandidate>],
) -> Option<f64> {
    let c = &path[i];
    let row = &rows[c.line_idx];
    let raw = margin(c, row);
    if raw >= 0.12 {
        return Some(raw);
    }
    let independent = |p: &&LineCcCandidate| margin(p, &rows[p.line_idx]) >= 0.12;
    let left = path[..i].iter().rev().take(10).find(independent)?;
    let right = path[i + 1..].iter().take(10).find(independent)?;
    if right.t_media - left.t_media > 60.0 || right.t_lyric <= left.t_lyric {
        return None;
    }
    let fraction = (c.t_lyric - left.t_lyric) / (right.t_lyric - left.t_lyric);
    let predicted = left.t_media + fraction * (right.t_media - left.t_media);
    if !predicted.is_finite() || (predicted - c.t_media).abs() > 0.65 {
        return None;
    }
    let other = row
        .iter()
        .filter(|p| {
            p.tok_start != c.tok_start
                && p.tok_start >= left.tok_end
                && p.tok_end <= right.tok_start
                && (predicted - p.t_media).abs() <= 0.65
        })
        .map(|p| p.score)
        .fold(0., f64::max);
    (c.score - other >= 0.06).then_some(c.score - other)
}

fn sub_cue_fallback_text(cue: &YoutubeCaptionCue, cue_lo: usize, lo: usize, hi: usize) -> String {
    if cue.segs.is_empty() {
        return clean_display_line(&cue.text);
    }
    let mut t_idx = cue_lo;
    let mut parts = Vec::new();
    for seg in &cue.segs {
        let n = align_tokens(&seg.text).len();
        if n == 0 {
            continue;
        }
        if t_idx + n > lo && t_idx < hi {
            let trimmed = seg.text.trim();
            if !trimmed.is_empty() {
                parts.push(trimmed);
            }
        }
        t_idx += n;
    }
    if parts.is_empty() {
        clean_display_line(&cue.text)
    } else {
        clean_display_line(&parts.join(" "))
    }
}

/// Rebuild on video time. Keeps confirmed online lines across cue boundaries and inside
/// word-offset cues while leaving unverified regions intact as CC fallback.
pub fn hybrid_cc(
    lines: &[SyncedLine],
    cues: &[YoutubeCaptionCue],
    prep: &PreparedCcIndex,
    asr: bool,
) -> Option<HybridAlignment> {
    let sample = lines
        .iter()
        .take(45)
        .map(|l| l.text.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    if lines.len() < 3 || cues.len() < 3 || !is_cc_compatible_with_lyrics(&sample, cues) {
        return None;
    }
    let refs = lines
        .iter()
        .enumerate()
        .map(|(i, l)| (i, l.start_time, l.text.as_str()))
        .collect::<Vec<_>>();
    let tokens = &prep.tokens;
    let (rows, _, _) =
        find_line_candidates_in_cc_indexed(&refs, tokens, &prep.index, asr, prep.cc_is_vietnamese);
    let path = run_piecewise_monotonic_dp(&rows, None);
    let deltas: Vec<Option<f64>> = (0..path.len())
        .map(|i| contextual_margin(&path, i, &rows))
        .collect();
    let mut accepted_list: Vec<&LineCcCandidate> = Vec::new();
    for (i, c) in path.iter().enumerate() {
        let Some(delta) = deltas[i] else {
            continue;
        };
        let mut near = 0usize;
        let mut measured = 0usize;
        for (j, p) in path.iter().enumerate().skip(i.saturating_sub(2)).take(5) {
            if i == j || i.abs_diff(j) > 2 {
                continue;
            }
            if (p.t_media - c.t_media).abs() <= 15.0
                || c.line_idx.abs_diff(p.line_idx) <= i.abs_diff(j) + 2
            {
                measured += 1;
                if c.line_idx.abs_diff(p.line_idx) <= i.abs_diff(j) + 1 && deltas[j].is_some() {
                    near += 1;
                }
            }
        }
        // CC is the only clock here. Omit unmeasurable timing/order terms and renormalize per spec.
        let m_term = (delta / 0.12).min(1.);
        let confidence = if measured > 0 {
            let order = near as f64 / measured as f64;
            (0.40 * c.score + 0.25 * order + 0.10 * m_term) / 0.75
        } else {
            (0.40 * c.score + 0.10 * m_term) / 0.50
        };
        if c.score >= 0.65 && (confidence >= 0.80 || (confidence >= 0.65 && near > 0)) {
            accepted_list.push(c);
        }
    }

    // Precompute token bounds `(lo, hi)` for each cue index present in `tokens`.
    let cue_bounds = cue_token_bounds(tokens, cues.len());

    // Resolve non-overlapping confirmed spans without splitting cues that lack valid word offsets.
    let mut confirmed: Vec<(usize, usize, usize, bool)> = Vec::new();
    let mut prev_end = 0usize;
    for (pos_idx, c) in accepted_list.iter().enumerate() {
        let mut lo = c.tok_start;
        let mut hi = c.tok_end;
        if lo >= hi || hi > tokens.len() || lo < prev_end {
            continue;
        }
        let start_cid = tokens[lo].cue_idx;
        let end_cid = tokens[hi - 1].cue_idx;
        let (s_lo, s_hi) = cue_bounds[start_cid];
        let (_e_lo, e_hi) = cue_bounds[end_cid];
        let left_clean = lo == s_lo || valid_offsets(&cues[start_cid]);
        let right_clean = hi == e_hi || valid_offsets(&cues[end_cid]);
        if !left_clean || !right_clean {
            // Never split a cue without valid offsets; allow absorbing whole single cue if >=70% covered.
            let next_in_same_cue = accepted_list
                .get(pos_idx + 1)
                .is_some_and(|n| n.tok_start < e_hi);
            if start_cid == end_cid
                && s_lo >= prev_end
                && !next_in_same_cue
                && (hi - lo) * 10 >= (s_hi - s_lo).max(1) * 7
            {
                lo = s_lo;
                hi = s_hi;
            } else {
                continue;
            }
        }
        let mut all_offsets = true;
        let mut cur = lo;
        while cur < hi {
            let cid = tokens[cur].cue_idx;
            if !valid_offsets(&cues[cid]) {
                all_offsets = false;
                break;
            }
            cur = cue_bounds[cid].1.min(hi);
        }
        confirmed.push((lo, hi, c.line_idx, all_offsets));
        prev_end = hi;
    }
    recover_exact_repeated_blocks(lines, cues, tokens, &cue_bounds, &mut confirmed);

    // Interleave unconfirmed fallback regions (split by cue) and confirmed online lines.
    struct HybridSpan<'a> {
        lo: usize,
        hi: usize,
        online: Option<&'a SyncedLine>,
        word_offsets: bool,
        fallback_text: Option<String>,
    }
    let mut spans: Vec<HybridSpan<'_>> = Vec::new();
    let push_fallbacks = |spans: &mut Vec<HybridSpan<'_>>, from: usize, to: usize| {
        let mut cur = from;
        while cur < to {
            let cid = tokens[cur].cue_idx;
            let (c_lo, c_hi) = cue_bounds[cid];
            let seg_end = c_hi.min(to);
            let text = if cur == c_lo && seg_end == c_hi {
                clean_display_line(&cues[cid].text)
            } else {
                sub_cue_fallback_text(&cues[cid], c_lo, cur, seg_end)
            };
            spans.push(HybridSpan {
                lo: cur,
                hi: seg_end,
                online: None,
                word_offsets: false,
                fallback_text: Some(text),
            });
            cur = seg_end;
        }
    };

    let mut cursor_tok = 0usize;
    for (lo, hi, line_idx, word_offsets) in confirmed {
        if cursor_tok < lo {
            push_fallbacks(&mut spans, cursor_tok, lo);
        }
        spans.push(HybridSpan {
            lo,
            hi,
            online: Some(&lines[line_idx]),
            word_offsets,
            fallback_text: None,
        });
        cursor_tok = hi;
    }
    if cursor_tok < tokens.len() {
        push_fallbacks(&mut spans, cursor_tok, tokens.len());
    }

    let mut synced = SyncedLyrics::default();
    let mut sources = Vec::new();
    let mut global = 0;
    let mut matched = 0;
    for HybridSpan {
        lo,
        hi,
        online,
        word_offsets,
        fallback_text,
    } in spans
    {
        let slice = &tokens[lo..hi];
        let ls = slice[0].start_sec;
        let raw_end = tokens[hi - 1].end_sec;
        let le = tokens
            .get(hi)
            .filter(|n| n.start_sec > ls)
            .map_or(raw_end, |n| raw_end.min(n.start_sec));
        if le <= ls {
            continue;
        }
        let text = match online {
            Some(l) => l.text.clone(),
            None => fallback_text.unwrap_or_default(),
        };
        let words = split_line_into_words(&text);
        if words.is_empty() {
            continue;
        }
        let mut timed = map_line_words_to_cc_span(&words, ls, le, slice, 0.);
        let mut cursor = ls;
        for (_, s, e) in &mut timed {
            *s = s.max(cursor).min(le);
            *e = e.max(*s).min(le);
            cursor = *e;
        }
        if timed.iter().any(|(_, s, e)| e <= s) {
            let step = (le - ls) / words.len() as f64;
            timed = words
                .into_iter()
                .enumerate()
                .map(|(i, w)| (w, ls + i as f64 * step, ls + (i + 1) as f64 * step))
                .collect();
        }
        let word_start_idx = synced.bubbles.len();
        push_line_bubbles(&mut synced.bubbles, &mut global, synced.lines.len(), timed);
        synced.lines.push(SyncedLine {
            start_time: ls,
            end_time: le,
            text,
            secondary: online.and_then(|l| l.secondary.clone()),
            word_start_idx,
            word_end_idx: synced.bubbles.len(),
        });
        matched += usize::from(online.is_some());
        sources.push(if online.is_none() {
            LineTimingSource::Fallback
        } else if word_offsets {
            LineTimingSource::WordOffsets
        } else {
            LineTimingSource::Cue
        });
    }
    finalize_synced_lyrics(&mut synced);
    let total = synced.lines.len();
    if total < 3 {
        return None;
    }
    let mut time_map = LyricTimeMap::default();
    time_map.set_auto_synced(AutoSyncSource::YoutubeCc);
    let label = if matched > 0 {
        "Hybrid CC"
    } else {
        "CC theo video"
    };
    let info = AlignmentResult {
        time_map,
        mode: if matched > 0 { SyncMethod::HybridCc } else { SyncMethod::TimedCc },
        text_overlap_ratio: matched as f64 / total as f64,
        matched_lines: matched,
        total_lines: total,
        median_residual_sec: 0.,
        summary_label: format!("{label} · {matched}/{total} câu online"),
    };
    Some(HybridAlignment {
        synced,
        info,
        sources,
    })
}

fn distribute_words_weighted(words: &[String], start: f64, end: f64) -> Vec<(String, f64, f64)> {
    let span = (end - start).max(0.30);
    let weights: Vec<f64> = words
        .iter()
        .map(|w| (w.chars().count() as f64 * 0.85 + 1.5).max(2.0))
        .collect();
    let total_w: f64 = weights.iter().sum();
    let mut cur = start;
    let mut out = Vec::with_capacity(words.len());
    for (w, wt) in words.iter().zip(weights) {
        let share = (wt / total_w) * span;
        out.push((w.clone(), cur, cur + share));
        cur += share;
    }
    out
}

/// Maps words of an anchored clean line onto exact CC token timestamps where words match,
/// smoothly interpolating any unaligned words in between.
fn map_line_words_to_cc_span(
    words: &[String],
    line_start: f64,
    line_end: f64,
    cc_slice: &[TimedToken],
    bias: f64,
) -> Vec<(String, f64, f64)> {
    if cc_slice.len() < 2 || words.len() <= 1 {
        return distribute_words_weighted(words, line_start, line_end);
    }

    let mut matched_times: Vec<Option<(f64, f64)>> = vec![None; words.len()];
    let use_vn = words.iter().any(|w| text_looks_vietnamese(w));
    let mut cc_cursor = 0usize;
    let mut hit_count = 0usize;

    for (wi, w) in words.iter().enumerate() {
        let w_toks = align_tokens(w);
        let Some(first_t) = w_toks.first() else {
            continue;
        };
        let search_end = (cc_cursor + 4).min(cc_slice.len());
        let mut best: Option<(usize, f64)> = None;
        for (j, ct) in cc_slice.iter().enumerate().take(search_end).skip(cc_cursor) {
            let sim = token_match_sim_with_lang(first_t, &ct.norm, use_vn);
            if sim >= 0.75 && best.is_none_or(|(_, bs)| sim > bs) {
                best = Some((j, sim));
            }
        }
        if let Some((j, _)) = best {
            let st = (cc_slice[j].start_sec + bias).max(line_start);
            let en = (cc_slice[j].end_sec + bias).max(st + 0.08);
            matched_times[wi] = Some((st, en));
            cc_cursor = j + 1;
            hit_count += 1;
        }
    }

    if hit_count < 2 {
        return distribute_words_weighted(words, line_start, line_end);
    }

    // Fill unmatched words linearly between known word timestamps
    let mut out = Vec::with_capacity(words.len());
    let mut i = 0usize;
    while i < words.len() {
        if let Some((st, en)) = matched_times[i] {
            out.push((words[i].clone(), st, en));
            i += 1;
        } else {
            let gap_start_idx = i;
            while i < words.len() && matched_times[i].is_none() {
                i += 1;
            }
            let t0 = out
                .last()
                .map(|(_, _, e)| *e)
                .unwrap_or(line_start);
            let t1 = if i < words.len() {
                matched_times[i].map(|(s, _)| s).unwrap_or(line_end)
            } else {
                line_end
            };
            let span = (t1 - t0).max(0.08 * (i - gap_start_idx) as f64);
            let step = span / (i - gap_start_idx) as f64;
            for (k, w) in words[gap_start_idx..i].iter().enumerate() {
                let s = t0 + k as f64 * step;
                out.push((w.clone(), s, s + step));
            }
        }
    }
    out
}

// ================================================================
// 6. Cross-Provider Timing Calibration (Works even WITHOUT YouTube CC!)
// ================================================================

/// Measures median timestamp shift `median(t_a - t_b)` between two synced lyric tracks
/// sharing overlapping normalized lines. Returns `(median_delta, matched_pairs, median_abs_residual)`.
fn compare_synced_line_offsets(a: &[SyncedLine], b: &[SyncedLine]) -> Option<(f64, usize, f64)> {
    if a.len() < 4 || b.len() < 4 {
        return None;
    }
    let norm_key = |s: &str| -> String { align_tokens(s).join(" ") };
    let mut b_map: HashMap<String, Vec<f64>> = HashMap::with_capacity(b.len());
    for l in b {
        let k = norm_key(&l.text);
        if k.len() >= 6 {
            b_map.entry(k).or_default().push(l.start_time);
        }
    }

    let mut deltas: Vec<(f64, f64)> = Vec::new();
    for l in a {
        let k = norm_key(&l.text);
        let Some(times) = b_map.get(&k) else {
            continue;
        };
        // Pick closest occurrence in `b` within ±45s (handles repeated choruses cleanly)
        if let Some(&bt) = times
            .iter()
            .min_by(|x, y| {
                (l.start_time - **x)
                    .abs()
                    .partial_cmp(&(l.start_time - **y).abs())
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
        {
            let d = l.start_time - bt;
            if d.abs() <= 45.0 {
                deltas.push((d, 1.0));
            }
        }
    }

    if deltas.len() < 5 {
        return None;
    }
    let med = weighted_median(&mut deltas);
    let mut res: Vec<(f64, f64)> = deltas.iter().map(|(d, _)| ((d - med).abs(), 1.0)).collect();
    let mad = weighted_median(&mut res);
    if mad > 0.75 {
        return None;
    }
    Some((med, deltas.len(), mad))
}

/// Calibrates the winning synced candidate's offset against agreeing peer providers when YouTube CC
/// is unavailable (e.g. Spotify / Apple Music / YouTube videos without captions):
/// - Case A: 2+ other distinct providers tightly agree with each other (`|Δ1 - Δ2| <= 0.45s`) while
///   the winner is uniformly shifted (`>= 0.50s`) -> align winner onto the multi-provider median!
/// - Case B: winner's duration differs from `playing_duration` by `> 5s`, while an agreeing peer
///   matches `playing_duration` within `<= 3.0s` -> shift winner onto the duration-matched peer!
pub fn calibrate_timing_across_providers(
    winner: &MatchedLyrics,
    pool: &[MatchedLyrics],
    playing_duration: Option<f64>,
) -> Option<AlignmentResult> {
    if winner.is_plain || pool.len() < 2 {
        return None;
    }
    let winner_fam = canonical_provider_family(&winner.provider);
    let winner_parsed = parse_any_lyrics(
        &winner.raw_lrc,
        winner.format,
        None,
        winner.duration.max(60.0),
    );
    if winner_parsed.lines.len() < 5 {
        return None;
    }

    let mut peer_deltas: Vec<(&'static str, f64, usize, f64, Option<f64>)> = Vec::new();
    let mut seen_fams: HashSet<&'static str> = HashSet::new();
    seen_fams.insert(winner_fam);

    for cand in pool {
        if cand.is_plain {
            continue;
        }
        let fam = canonical_provider_family(&cand.provider);
        if !seen_fams.insert(fam) {
            continue;
        }
        let parsed = parse_any_lyrics(&cand.raw_lrc, cand.format, None, cand.duration.max(60.0));
        if let Some((delta, pairs, mad)) =
            compare_synced_line_offsets(&winner_parsed.lines, &parsed.lines)
        {
            peer_deltas.push((fam, delta, pairs, mad, cand.matched_duration));
        }
    }

    if peer_deltas.is_empty() {
        return None;
    }

    // Case A: 2+ distinct peer providers agree tightly with each other while winner is shifted!
    if peer_deltas.len() >= 2 {
        let mut best_cluster: Vec<(f64, usize, f64)> = Vec::new();
        for i in 0..peer_deltas.len() {
            let mut cluster = vec![(peer_deltas[i].1, peer_deltas[i].2, peer_deltas[i].3)];
            for (j, peer) in peer_deltas.iter().enumerate() {
                if i != j && (peer.1 - peer_deltas[i].1).abs() <= 0.45 {
                    cluster.push((peer.1, peer.2, peer.3));
                }
            }
            if cluster.len() > best_cluster.len() {
                best_cluster = cluster;
            }
        }
        if best_cluster.len() >= 2 {
            let mut vals: Vec<(f64, f64)> = best_cluster.iter().map(|(d, _, _)| (*d, 1.0)).collect();
            let med_delta = weighted_median(&mut vals);
            let off_ms = (med_delta * 1000.0).round() as i32;
            if off_ms.abs() >= 500 && off_ms.abs() <= MAX_OFFSET_MS {
                let mut tm = LyricTimeMap {
                    offset_ms: off_ms,
                    ..Default::default()
                };
                tm.set_auto_synced(AutoSyncSource::CrossProvider);
                let pairs = best_cluster.iter().map(|(_, p, _)| *p).max().unwrap_or(5);
                let mad = best_cluster.iter().map(|(_, _, m)| *m).fold(0.0, f64::max);
                return Some(AlignmentResult {
                    time_map: tm,
                    mode: SyncMethod::CrossProviderMedian,
                    text_overlap_ratio: 1.0,
                    matched_lines: pairs,
                    total_lines: winner_parsed.lines.len(),
                    median_residual_sec: mad,
                    summary_label: format!(
                        "✓ Hiệu chuẩn {} nguồn ({}{:.2}s)",
                        best_cluster.len() + 1,
                        if off_ms >= 0 { "+" } else { "" },
                        off_ms as f64 / 1000.0
                    ),
                });
            }
        }
    }

    // Case B: Winner duration differs >5s from playing media, while an agreeing peer matches within <=3s!
    if let Some(pd) = playing_duration.filter(|&d| d > 10.0) {
        let winner_dur_off = winner
            .matched_duration
            .is_none_or(|wd| (wd - pd).abs() > 5.0);
        if winner_dur_off {
            if let Some((_, delta, pairs, mad, _)) = peer_deltas
                .iter()
                .find(|(_, _, p, m, md)| *p >= 6 && *m <= 0.60 && md.is_some_and(|d| (d - pd).abs() <= 3.0))
            {
                let off_ms = (delta * 1000.0).round() as i32;
                if off_ms.abs() >= 500 && off_ms.abs() <= MAX_OFFSET_MS {
                    let mut tm = LyricTimeMap {
                        offset_ms: off_ms,
                        ..Default::default()
                    };
                    tm.set_auto_synced(AutoSyncSource::CrossProvider);
                    return Some(AlignmentResult {
                        time_map: tm,
                        mode: SyncMethod::CrossProviderMedian,
                        text_overlap_ratio: 1.0,
                        matched_lines: *pairs,
                        total_lines: winner_parsed.lines.len(),
                        median_residual_sec: *mad,
                        summary_label: format!(
                            "✓ Hiệu chuẩn theo độ dài bài ({}{:.2}s)",
                            if off_ms >= 0 { "+" } else { "" },
                            off_ms as f64 / 1000.0
                        ),
                    });
                }
            }
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lrc::{parse_lrc_full, LyricFormat, YoutubeCaptionSeg};

    fn make_cue(start_sec: f64, dur_sec: f64, text: &str) -> YoutubeCaptionCue {
        YoutubeCaptionCue {
            start_ms: start_sec * 1000.0,
            duration_ms: dur_sec * 1000.0,
            text: text.to_string(),
            segs: Vec::new(),
        }
    }

    #[test]
    fn prefer_simplest_verified_clock_and_reject_local_drift() {
        let words=["amber paper garden","bright copper raven","coral wind ocean","distant sky maple","evening candle yellow","forest mist valley"];
        let raw=words.iter().enumerate().map(|(i,w)|format!("[00:{:02}.00] {w}",5+9*i)).collect::<Vec<_>>().join("\n");
        let lines=parse_lrc_full(&raw,60.).lines;
        for (r,b,expected) in [(1.,0.,SyncMethod::YtCcVerified),(1.,3.,SyncMethod::YtCcGlobalOffset),(1.15,40.,SyncMethod::YtCcTempoWarp),(0.8,0.,SyncMethod::YtCcTempoWarp)] {
            let mut cc:Vec<_>=lines.iter().map(|l|make_cue(l.start_time/r+b,2.,&l.text)).collect();
            assert_eq!(align_synced_to_cc(&lines,&cc,false).unwrap().mode,expected);
            cc[2].start_ms+=5000.;
            assert!(align_synced_to_cc(&lines,&cc,false).is_none());
        }
    }

    #[test]
    fn verified_model_tolerates_asr_dropped_first_word_and_missed_chorus_repeat() {
        let raw = "\
[00:05.00] golden river flows quietly tonight
[00:11.00] neon harbor chorus shining bright
[00:17.00] silver lantern hanging above roof
[00:23.00] velvet shadows walking beside bridge
[00:29.00] crystal raindrop falling over stone
[00:35.00] neon harbor chorus shining bright
[00:41.00] autumn breeze carries distant voice
[00:47.00] morning sunlight wakes sleepy street";
        let lines = parse_lrc_full(raw, 60.0).lines;
        // Simulate real YouTube Auto-ASR:
        // - line 3 drops word 0 ("velvet") so back-projection overlaps line 2's last token
        // - line 5 (2nd chorus repeat) is completely missed by ASR (only line 1's occurrence exists)
        let cc = vec![
            make_cue(5.0, 4.0, "golden river flows quietly tonight"),
            make_cue(11.0, 4.0, "neon harbor chorus shining bright"),
            make_cue(17.0, 4.0, "silver lantern hanging above roof"),
            make_cue(23.6, 3.5, "shadows walking beside bridge"),
            make_cue(29.0, 4.0, "crystal raindrop falling over stone"),
            make_cue(41.0, 4.0, "autumn breeze carries distant voice"),
            make_cue(47.0, 4.0, "morning sunlight wakes sleepy street"),
        ];
        let res = align_synced_to_cc(&lines, &cc, true)
            .expect("normal ASR with dropped leading word and missed chorus repeat must stay Verified");
        assert!(matches!(
            res.mode,
            SyncMethod::YtCcVerified | SyncMethod::YtCcGlobalOffset
        ));

        // Genuine structural swap (lines 2 and 4 swapped in video) must STILL be rejected!
        let mut swapped = cc.clone();
        swapped[2].text = "crystal raindrop falling over stone".into();
        swapped[4].text = "silver lantern hanging above roof".into();
        assert!(
            align_synced_to_cc(&lines, &swapped, true).is_none(),
            "swapped verse order must NOT pass verified clock alignment"
        );
    }

    #[test]
    fn lrc_credit_headers_and_intro_fillers_do_not_disqualify_verified_alignment() {
        let raw = "\
[00:00.00] 作词 : Test Lyricist
[00:01.00] 作曲 : Test Composer
[00:03.00] Oh
[00:15.00] amber paper garden glowing softly
[00:21.00] bright copper raven crossing valley
[00:27.00] coral wind ocean calling loudly
[00:33.00] distant sky maple turning crimson
[00:39.00] evening candle yellow burning steady
[00:45.00] forest mist valley sleeping gently";
        let lines = parse_lrc_full(raw, 60.0).lines;
        let cc: Vec<_> = lines[3..]
            .iter()
            .map(|l| make_cue(l.start_time, 3.5, &l.text))
            .collect();
        let res = align_synced_to_cc(&lines, &cc, false)
            .expect("LRC credit headers 15s before first sung line must not disqualify Verified");
        assert_eq!(res.mode, SyncMethod::YtCcVerified);
    }

    #[test]
    fn hybrid_recovers_extra_exact_repeated_block_with_online_text() {
        let mut lines = parse_lrc_full("[00:00]Unique opening amber pattern\n[00:04]Copper river sample alpha\n[00:08]Indigo garden sample bravo\n[00:12]Silver mountain sample charlie\n[00:16]Unique closing violet signal", 20.).lines;
        lines[1].secondary = Some("synthetic translation".into());
        let cues = [0, 1, 2, 3, 1, 2, 3, 4].iter().enumerate()
            .map(|(i, &j)| make_cue(i as f64 * 4., 3., &lines[j].text))
            .collect::<Vec<_>>();
        let h = hybrid_cc(&lines, &cues, &PreparedCcIndex::build(&cues).unwrap(), false).unwrap();
        assert_eq!(h.synced.lines.len(), cues.len());
        for idx in [1, 4] {
            assert_eq!(h.sources[idx], LineTimingSource::Cue);
            assert_eq!(h.synced.lines[idx].secondary.as_deref(), Some("synthetic translation"));
        }
        assert_eq!(h.synced.lines[4].start_time, 16.);
        assert!(h.info.time_map.is_identity());
    }
    #[test]
    fn hybrid_cc_keeps_confirmed_lines_across_cues_within_segmented_cues_and_repeated_chorus() {
        let raw = "\
[00:05.00] unique opening verse river moonlight
[00:10.00] chorus first line glowing midnight
[00:15.00] chorus second line drifting slowly
[00:20.00] chorus third line calling softly
[00:25.00] chorus fourth line fading gently
[00:30.00] unique bridge verse emerald mountain
[00:35.00] chorus first line glowing midnight
[00:40.00] chorus second line drifting slowly
[00:45.00] chorus third line calling softly
[00:50.00] chorus fourth line fading gently
[00:55.00] unique closing verse lantern harbor
[01:05.00] missed neighbor one silver cloud
[01:10.00] missed neighbor two velvet ocean
[01:15.00] isolated unique final line beacon";
        let mut lines = parse_lrc_full(raw, 90.0).lines;
        lines[0].secondary = Some("dịch mở đầu".into());
        lines[5].secondary = Some("dịch đoạn nối".into());

        // Cues combine:
        // - line 0 split across TWO consecutive cues (cross-cue confirmed line!)
        // - 4-line repeated chorus (both occurrences bracketed by unique verses)
        // - line 5 inside a segmented ASR cue that ALSO has 1 extra leading ASR word
        // - line 13 isolated after 2 missed lines + 20s gap
        let cues = vec![
            make_cue(10.0, 2.0, "unique opening verse"),
            make_cue(12.2, 2.0, "river moonlight"),
            make_cue(15.0, 3.0, "chorus first line glowing midnight"),
            make_cue(20.0, 3.0, "chorus second line drifting slowly"),
            make_cue(25.0, 3.0, "chorus third line calling softly"),
            make_cue(30.0, 3.0, "chorus fourth line fading gently"),
            YoutubeCaptionCue {
                start_ms: 34_000.0,
                duration_ms: 4_500.0,
                text: "yeah unique bridge verse emerald mountain".into(),
                segs: vec![
                    YoutubeCaptionSeg { text: "yeah".into(), offset_ms: 0.0 },
                    YoutubeCaptionSeg { text: "unique".into(), offset_ms: 800.0 },
                    YoutubeCaptionSeg { text: "bridge".into(), offset_ms: 1500.0 },
                    YoutubeCaptionSeg { text: "verse".into(), offset_ms: 2200.0 },
                    YoutubeCaptionSeg { text: "emerald".into(), offset_ms: 2900.0 },
                    YoutubeCaptionSeg { text: "mountain".into(), offset_ms: 3600.0 },
                ],
            },
            make_cue(40.0, 3.0, "chorus first line glowing midnight"),
            make_cue(45.0, 3.0, "chorus second line drifting slowly"),
            make_cue(50.0, 3.0, "chorus third line calling softly"),
            make_cue(55.0, 3.0, "chorus fourth line fading gently"),
            make_cue(60.0, 3.0, "unique closing verse lantern harbor"),
            make_cue(85.0, 3.0, "isolated unique final line beacon"),
        ];
        let prep = PreparedCcIndex::build(&cues).unwrap();
        let h = hybrid_cc(&lines, &cues, &prep, true).unwrap();
        assert_eq!(h.info.mode, SyncMethod::HybridCc);
        // 1. Cross-cue line 0 preserved with its translation
        let l0 = h.synced.lines.iter().find(|l| l.text == lines[0].text);
        assert!(l0.is_some(), "cross-cue confirmed line 0 must be kept");
        assert_eq!(l0.unwrap().secondary.as_deref(), Some("dịch mở đầu"));
        // 2. Segmented cue with 1 stray leading word keeps line 5 + translation + WordOffsets
        let l5_idx = h.synced.lines.iter().position(|l| l.text == lines[5].text);
        assert!(l5_idx.is_some(), "line 5 inside segmented ASR cue must be kept");
        assert_eq!(h.synced.lines[l5_idx.unwrap()].secondary.as_deref(), Some("dịch đoạn nối"));
        assert_eq!(h.sources[l5_idx.unwrap()], LineTimingSource::WordOffsets);
        // 3. Repeated 4-line chorus (lines 2 & 3 in middle of chorus) kept via contextual margin
        let chorus_mid = h.synced.lines.iter().filter(|l| l.text == lines[2].text || l.text == lines[3].text).count();
        assert!(chorus_mid >= 4, "all 4 middle chorus occurrences should be confirmed, got {chorus_mid}");
        // 4. Isolated unique final line kept even when both prior lines were dropped
        assert!(
            h.synced.lines.iter().any(|l| l.text == lines[13].text),
            "isolated exact unique line must not be dropped when adjacent lines are missing"
        );
    }

    #[test]
    fn ordered_score_never_reuses_chorus_tokens() {
        let hit = |line_idx, tok_start| LineCcCandidate {
            line_idx,
            tok_start,
            tok_end: tok_start + 3,
            score: 1.,
            t_media: tok_start as f64,
            t_lyric: line_idx as f64,
            cc_end_sec: 0.,
        };
        let path = run_piecewise_monotonic_dp(
            &[vec![hit(0, 0)], vec![hit(1, 1), hit(1, 4)], vec![hit(2, 0)]],
            None,
        );
        assert_eq!(path.len(), 2);
        assert_eq!(path[1].tok_start, 4);
    }

    #[test]
    fn test_vietnamese_asr_mv_intro_offset_recovery() {
        // Studio LRC starts singing at 10s..46s
        let studio_lrc = "\
[00:10.00] Em là ai từ đâu bước đến nơi đây dịu dàng pha sắc nắng
[00:16.00] Vì câu ca em hát trong chiều mưa bay nhẹ nhàng
[00:22.00] Mùa xuân đến bên hiên nhà rộn ràng tiếng cười vang
[00:28.00] Cầm tay nhau đi qua bao con phố quen thuộc này
[00:34.00] Ngàn vì sao lung linh tỏa sáng trên bầu trời đêm
[00:40.00] Nơi này có anh luôn chờ đợi bước chân người về";
        let synced = parse_lrc_full(studio_lrc, 60.0);

        // Official MV has an 18.5s cinematic intro, PLUS YouTube ASR typos (missing diacritics, phonetic swaps!)
        let asr_cues = vec![
            make_cue(2.0, 4.0, "[Âm nhạc]"),
            make_cue(28.65, 5.2, "em la ai tu dau buoc den noi day ziu zang pha xac nang"),
            make_cue(34.60, 5.0, "vi cau ca em hat chong chieu mua bay nhe nhang"),
            make_cue(40.70, 5.0, "mua xuan den ben hien nha ron rang tieng cuoi vang"),
            make_cue(46.65, 5.0, "cam tai nhau di qua bao con pho quen thuoc nai"),
            make_cue(52.60, 5.0, "ngan vi xao lung linh toa sang chen bau choi dem"),
            make_cue(58.65, 5.0, "noi nai co anh luon cho doi buoc chan nguoi ve"),
        ];

        let res = align_synced_to_cc(&synced.lines, &asr_cues, true)
            .expect("should align Vietnamese studio LRC to noisy MV ASR");
        assert_eq!(res.mode, SyncMethod::YtCcGlobalOffset);
        assert!(res.matched_lines >= 5);
        // At MV media=28.5s -> should map to studio lyric ~10.0s (offset ≈ -18500ms)
        let mapped = res.time_map.media_to_lyric(28.5);
        assert!(
            (mapped - 10.0).abs() < 0.35,
            "Expected media 28.5s -> lyric ~10.0s, got {mapped:.2}s (offset_ms={})",
            res.time_map.offset_ms
        );
    }

    #[test]
    fn test_speedup_tempo_warp_alignment() {
        // Original studio lyrics at 1.0x (10s, 20s, 30s, 40s, 50s, 60s)
        let lrc = "\
[00:10.00] Walking down the midnight avenue under neon skies
[00:20.00] Shadows dancing softly while the silver moonlight shines
[00:30.00] Every heartbeat echoes through the quiet autumn breeze
[00:40.00] Memories returning like the whisper in the trees
[00:50.00] Holding onto moments before morning comes around
[01:00.00] Lost inside the rhythm of this timeless glowing sound";
        let synced = parse_lrc_full(lrc, 80.0);

        // YouTube Speed Up 1.25x + 8s intro: t_media = 8.0 + (t_lyric - 10.0) / 1.25
        let cc = vec![
            make_cue(8.0, 5.0, "Walking down the midnight avenue under neon skies"),
            make_cue(16.0, 5.0, "Shadows dancing softly while the silver moonlight shines"),
            make_cue(24.0, 5.0, "Every heartbeat echoes through the quiet autumn breeze"),
            make_cue(32.0, 5.0, "Memories returning like the whisper in the trees"),
            make_cue(40.0, 5.0, "Holding onto moments before morning comes around"),
            make_cue(48.0, 5.0, "Lost inside the rhythm of this timeless glowing sound"),
        ];

        let res = align_synced_to_cc(&synced.lines, &cc, false)
            .expect("should recover 1.25x speed up + 8s intro");
        assert_eq!(res.mode, SyncMethod::YtCcTempoWarp);
        assert!(
            (res.time_map.lyric_rate - 1.25).abs() < 0.03,
            "Expected rate ~1.25x, got {:.3}x",
            res.time_map.lyric_rate
        );
        assert!((res.time_map.media_to_lyric(8.0) - 10.0).abs() < 0.35);
        assert!((res.time_map.media_to_lyric(48.0) - 60.0).abs() < 0.35);
    }

    #[test]
    fn test_piecewise_mv_mid_song_dialogue_break() {
        let lrc = "\
[00:10.00] First verse opening line with clear distinctive words
[00:16.00] Second line continues telling our bright story tonight
[00:22.00] Third line builds momentum before the dramatic pause
[00:30.00] Chorus explodes back in after the cinematic skit
[00:36.00] Melody keeps soaring high across the golden horizon
[00:42.00] Final refrain resolves gently into peaceful silence";
        let synced = parse_lrc_full(lrc, 60.0);

        // Part 1 shifted by +10s (media 20, 26, 32), then 25s MV acting scene, Part 2 shifted by +35s (media 65, 71, 77)
        let cc = vec![
            make_cue(20.0, 4.0, "First verse opening line with clear distinctive words"),
            make_cue(26.0, 4.0, "Second line continues telling our bright story tonight"),
            make_cue(32.0, 4.0, "Third line builds momentum before the dramatic pause"),
            make_cue(44.0, 4.0, "Hey wait a minute did you hear that sound outside"),
            make_cue(65.0, 4.0, "Chorus explodes back in after the cinematic skit"),
            make_cue(71.0, 4.0, "Melody keeps soaring high across the golden horizon"),
            make_cue(77.0, 4.0, "Final refrain resolves gently into peaceful silence"),
        ];

        let res = align_synced_to_cc(&synced.lines, &cc, false)
            .expect("should detect piecewise MV dialogue break");
        assert_eq!(res.mode, SyncMethod::YtCcPiecewise);
        assert!(res.time_map.anchors.len() >= 2);
        assert!((res.time_map.media_to_lyric(20.0) - 10.0).abs() < 0.4);
        assert!((res.time_map.media_to_lyric(32.0) - 22.0).abs() < 0.4);
        assert!((res.time_map.media_to_lyric(65.0) - 30.0).abs() < 0.4);
        assert!((res.time_map.media_to_lyric(77.0) - 42.0).abs() < 0.4);
    }

    #[test]
    fn test_plain_lyrics_forced_alignment_with_word_offsets() {
        let plain = "\
Đêm buông nhẹ trên miền cực quang xanh
Từng giọt sáng lơ lửng giữa bầu trời
Nhịp tim khẽ trôi theo làn mây trắng
Nghe thanh âm ngân vang trong im lặng
Dải ánh sáng trượt nhẹ qua từng chữ";

        let cc = vec![
            YoutubeCaptionCue {
                start_ms: 12_000.0,
                duration_ms: 4_000.0,
                text: "Đêm buông nhẹ trên miền cực quang xanh".into(),
                segs: vec![
                    YoutubeCaptionSeg { text: "Đêm buông".into(), offset_ms: 0.0 },
                    YoutubeCaptionSeg { text: "nhẹ trên".into(), offset_ms: 1000.0 },
                    YoutubeCaptionSeg { text: "miền cực quang xanh".into(), offset_ms: 2100.0 },
                ],
            },
            make_cue(18.0, 4.0, "Từng giọt sáng lơ lửng giữa bầu trời"),
            // Missing line spans an 8s gap. Never invent its timing.
            make_cue(30.0, 4.0, "Nghe thanh âm ngân vang trong im lặng"),
            make_cue(36.0, 4.0, "Dải ánh sáng trượt nhẹ qua từng chữ"),
        ];

        let (synced, info) = align_plain_to_cc(plain, &cc, false, 45.0)
            .expect("should force-align plain lyrics onto YT CC");
        assert_eq!(info.mode, SyncMethod::HybridCc);
        assert_eq!(synced.lines.len(), 4);
        assert!((synced.lines[0].start_time - 12.0).abs() < 0.2);
        assert!((synced.lines[1].start_time - 18.0).abs() < 0.2);
        assert!((synced.lines[2].start_time-30.).abs()<0.2);
        assert!((synced.lines[3].start_time-36.).abs()<0.2);
        assert!(synced.bubbles.iter().all(|b|b.end_time<=22. || b.start_time>=30.));
    }

    #[test]
    fn hybrid_keeps_translation_only_on_confirmed_lines_and_ignores_intro() {
        let mut lines=parse_lrc_full("[00:01]Alpha violet garden\n[00:05]Copper river bank\n[00:12]Amber orchid cloud\n[00:14]Deep winter storm",20.).lines;
        lines[0].secondary=Some("translation".into());
        let mut cues=vec![make_cue(20.,3.,"alpha violet garden"),make_cue(24.,3.,"some unrelated subtitle"),make_cue(105.,2.,"amber orchid cloud"),make_cue(109.,2.,"deep winter storm")];
        cues.push(make_cue(120.,2.,"[Music]"));
        let h=hybrid_cc(&lines,&cues,&PreparedCcIndex::build(&cues).unwrap(),true).unwrap();
        assert_eq!(h.sources.len(),4);
        assert_eq!(h.sources[1],LineTimingSource::Fallback);
        assert_eq!(h.synced.lines[0].secondary.as_deref(),Some("translation"));
        assert_eq!(h.synced.lines[0].start_time,20.);
        assert!(h.info.time_map.is_identity());
        assert!(h.synced.bubbles.iter().all(|b|b.end_time<=27. || b.start_time>=105.));
    }

    #[test]
    fn test_translated_cc_safely_skipped() {
        let french_lrc = "\
[00:10.00] Oh ma douce souffrance pourquoi s'acharner tu recommences
[00:16.00] Je ne suis qu'un être sans importance dans la nuit
[00:22.00] Sans lui je suis un peu paro je déambule seule dans le métro
[00:28.00] Une dernière danse pour oublier ma peine immense";
        let synced = parse_lrc_full(french_lrc, 60.0);

        let english_cc = vec![
            make_cue(15.0, 4.0, "Oh my sweet suffering why do you keep starting over again"),
            make_cue(21.0, 4.0, "I am only a being without any importance in the night"),
            make_cue(27.0, 4.0, "Without him I am lost wandering alone through the subway"),
            make_cue(33.0, 4.0, "One last dance to forget all my immense sorrow and pain"),
        ];

        assert!(
            align_synced_to_cc(&synced.lines, &english_cc, false).is_none(),
            "English translated CC must NOT attempt to align French lyrics"
        );
    }

    #[test]
    fn test_cross_provider_consensus_rejects_wrong_outlier_and_calibrates_timing() {
        let good_lrc = "\
[00:10.00] Walking down the midnight avenue under neon skies
[00:16.00] Shadows dancing softly while the silver moonlight shines
[00:22.00] Every heartbeat echoes through the quiet autumn breeze
[00:28.00] Memories returning like the whisper in the trees
[00:34.00] Holding onto moments before morning comes around
[00:40.00] Lost inside the rhythm of this timeless glowing sound";
        let shifted_good_lrc = "\
[00:12.50] Walking down the midnight avenue under neon skies
[00:18.50] Shadows dancing softly while the silver moonlight shines
[00:24.50] Every heartbeat echoes through the quiet autumn breeze
[00:30.50] Memories returning like the whisper in the trees
[00:36.50] Holding onto moments before morning comes around
[00:42.50] Lost inside the rhythm of this timeless glowing sound";
        let wrong_song_lrc = "\
[00:10.00] Totally different unrelated lyrics about sunny beaches
[00:16.00] Palm trees swaying gently beside tropical blue waves
[00:22.00] Driving convertible cars along the California coast";

        let c_amll = MatchedLyrics {
            raw_lrc: shifted_good_lrc.into(),
            duration: 210.0,
            provider: "amll_ttml".into(),
            format: LyricFormat::Lrc,
            matched_duration: Some(210.0),
            ..Default::default()
        };
        let c_lrclib = MatchedLyrics {
            raw_lrc: good_lrc.into(),
            duration: 210.0,
            provider: "lrclib_exact".into(),
            format: LyricFormat::Lrc,
            matched_duration: Some(210.0),
            ..Default::default()
        };
        let c_qq = MatchedLyrics {
            raw_lrc: good_lrc.into(),
            duration: 210.0,
            provider: "qqmusic".into(),
            format: LyricFormat::Lrc,
            matched_duration: Some(210.0),
            ..Default::default()
        };
        let c_kugou_wrong = MatchedLyrics {
            raw_lrc: wrong_song_lrc.into(),
            duration: 210.0,
            provider: "kugou_krc".into(),
            format: LyricFormat::Lrc,
            matched_duration: Some(210.0),
            ..Default::default()
        };

        let pool = vec![c_amll.clone(), c_lrclib, c_qq, c_kugou_wrong];
        let cons = compute_cross_provider_consensus(&pool);
        assert!(cons[0].agreeing_providers >= 2 && cons[0].bonus_penalty >= 250.0);
        assert!(
            cons[3].bonus_penalty <= -350.0,
            "Wrong outlier must receive heavy penalty, got {}",
            cons[3].bonus_penalty
        );

        // Cross-provider timing calibration shifts +2.5s AMLL back into alignment with LRCLIB+QQ!
        let cal = calibrate_timing_across_providers(&c_amll, &pool, Some(210.0))
            .expect("should calibrate shifted AMLL against agreeing LRCLIB + QQ");
        assert_eq!(cal.mode, SyncMethod::CrossProviderMedian);
        assert!(
            (cal.time_map.offset_ms - 2500).abs() <= 80,
            "Expected ~+2500ms offset, got {}ms",
            cal.time_map.offset_ms
        );
    }

    #[test]
    fn test_cjk_alignment_with_repeated_choruses_and_mv_intro() {
        // Japanese song with repeated chorus lines at 0:25 and 1:05, studio LRC vs MV (+12s intro)
        let lrc = "\
[00:10.00] 沈むように溶けてゆくように
[00:16.00] 二人だけの空が広がる夜に
[00:25.00] 騒がしい日々に笑えない君に
[00:32.00] 思い付く限り眩しい明日を
[00:48.00] 明けない夜に落ちてゆく前に
[01:05.00] 騒がしい日々に笑えない君に
[01:12.00] 思い付く限り眩しい明日を";
        let synced = parse_lrc_full(lrc, 90.0);

        let cc = vec![
            make_cue(22.0, 5.0, "沈むように溶けてゆくように"),
            make_cue(28.0, 5.0, "二人だけの空が広がる夜に"),
            make_cue(37.0, 5.0, "騒がしい日々に笑えない君に"),
            make_cue(44.0, 5.0, "思い付く限り眩しい明日を"),
            make_cue(60.0, 5.0, "明けない夜に落ちてゆく前に"),
            make_cue(77.0, 5.0, "騒がしい日々に笑えない君に"),
            make_cue(84.0, 5.0, "思い付く限り眩しい明日を"),
        ];

        let res = align_synced_to_cc(&synced.lines, &cc, false)
            .expect("should align Japanese lyrics with repeated choruses");
        assert_eq!(res.mode, SyncMethod::YtCcGlobalOffset);
        assert!(res.matched_lines >= 6);
        assert!((res.time_map.media_to_lyric(22.0) - 10.0).abs() < 0.25);
        assert!((res.time_map.media_to_lyric(77.0) - 65.0).abs() < 0.25);
    }

    #[test]
    fn test_mv_long_dialogue_break_prefers_unit_rate_piecewise_over_tilted_ransac() {
        // 1.0x studio track with a 42-second acting/dialogue break inside the MV:
        // Part 1 at +5s offset, Part 2 at +47s offset. MUST resolve as rate ~1.0x piecewise,
        // never a distorted linear tempo warp!
        let lrc = "\
[00:10.00] Midnight streetlights flicker softly along the river walk
[00:18.00] Footsteps echo slowly under silver autumn rain tonight
[00:26.00] Holding onto memories before the northern winds arrive
[00:34.00] Distant sirens fading gently over quiet rooftops now
[00:46.00] Morning breaks with golden ribbons painting every cloud
[00:54.00] Voices rising together like a choir in the sunlit square
[01:02.00] Every shadow disappears beneath the warmth of spring
[01:10.00] Carrying this melody until the final curtain falls";
        let synced = parse_lrc_full(lrc, 90.0);

        let cc = vec![
            make_cue(15.0, 5.0, "Midnight streetlights flicker softly along the river walk"),
            make_cue(23.0, 5.0, "Footsteps echo slowly under silver autumn rain tonight"),
            make_cue(31.0, 5.0, "Holding onto memories before the northern winds arrive"),
            make_cue(39.0, 5.0, "Distant sirens fading gently over quiet rooftops now"),
            make_cue(58.0, 5.0, "Wait right here I need to tell you something important"),
            make_cue(72.0, 5.0, "Are you sure we should leave before sunrise tomorrow"),
            make_cue(93.0, 5.0, "Morning breaks with golden ribbons painting every cloud"),
            make_cue(101.0, 5.0, "Voices rising together like a choir in the sunlit square"),
            make_cue(109.0, 5.0, "Every shadow disappears beneath the warmth of spring"),
            make_cue(117.0, 5.0, "Carrying this melody until the final curtain falls"),
        ];

        let res = align_synced_to_cc(&synced.lines, &cc, false)
            .expect("should align MV with 42s mid-song dialogue break");
        assert_eq!(
            res.mode,
            SyncMethod::YtCcPiecewise,
            "Expected YtCcPiecewise (not tilted tempo warp), got {:?} (rate={:.3})",
            res.mode,
            res.time_map.lyric_rate
        );
        assert!(
            (res.time_map.lyric_rate - 1.0).abs() < 0.03,
            "Unit-rate piecewise must preserve ~1.0x rate, got {:.3}",
            res.time_map.lyric_rate
        );
        assert!((res.time_map.media_to_lyric(15.0) - 10.0).abs() < 0.35);
        assert!((res.time_map.media_to_lyric(93.0) - 46.0).abs() < 0.35);
    }

    #[test]
    fn test_tempo_warp_summary_label_handles_long_intro_over_59s() {
        // 1.25x Speed Up track AFTER a 70-second MV/DJ intro (> 59s -> uses anchor instead of offset_ms)
        let lrc = "\
[00:10.00] First shimmering chorus line racing through the neon sky
[00:20.00] Second heartbeat pulsing faster with electric summer bass
[00:30.00] Third bright wave crashing over crowded midnight streets
[00:40.00] Fourth soaring hook lifting everyone above the floor
[00:50.00] Fifth sparkling drop echoing across the horizon now
[01:00.00] Sixth final line glowing softly as the rhythm fades";
        let synced = parse_lrc_full(lrc, 75.0);

        // lyric = 1.25 * (media - 70) + 10 => media = 70 + (lyric - 10) / 1.25
        let cc = vec![
            make_cue(70.0, 4.0, "First shimmering chorus line racing through the neon sky"),
            make_cue(78.0, 4.0, "Second heartbeat pulsing faster with electric summer bass"),
            make_cue(86.0, 4.0, "Third bright wave crashing over crowded midnight streets"),
            make_cue(94.0, 4.0, "Fourth soaring hook lifting everyone above the floor"),
            make_cue(102.0, 4.0, "Fifth sparkling drop echoing across the horizon now"),
            make_cue(110.0, 4.0, "Sixth final line glowing softly as the rhythm fades"),
        ];

        let res = align_synced_to_cc(&synced.lines, &cc, false)
            .expect("should recover 1.25x speed up after 70s intro");
        assert_eq!(res.mode, SyncMethod::YtCcTempoWarp);
        assert!(!res.time_map.anchors.is_empty());
        // Summary label must reflect the real negative offset (~-77.5s), NOT `+0.0s`!
        assert!(
            !res.summary_label.contains("+0.0s"),
            "Summary label lost >59s intro offset: {}",
            res.summary_label
        );
        assert!((res.time_map.media_to_lyric(70.0) - 10.0).abs() < 0.4);
        assert!((res.time_map.media_to_lyric(110.0) - 60.0).abs() < 0.4);
    }

    #[test]
    fn test_align_extreme_offset_no_i32_min_overflow() {
        // 1. Out-of-range timestamps (> 24h = 86_400_000 ms) are filtered by `build_cc_token_stream`
        //    and must cleanly return `None` without panicking on integer conversions.
        let lrc = "\
[00:10.00] First shimmering chorus line racing through the neon sky
[00:20.00] Second heartbeat pulsing faster with electric summer bass
[00:30.00] Third bright wave crashing over crowded midnight streets
[00:40.00] Fourth soaring hook lifting everyone above the floor
[00:50.00] Fifth sparkling drop echoing across the horizon now
[01:00.00] Sixth final line glowing softly as the rhythm fades";
        let synced = parse_lrc_full(lrc, 75.0);

        let make_shifted_cc = |base: f64| {
            vec![
                make_cue(base + 10.0, 4.0, "First shimmering chorus line racing through the neon sky"),
                make_cue(base + 20.0, 4.0, "Second heartbeat pulsing faster with electric summer bass"),
                make_cue(base + 30.0, 4.0, "Third bright wave crashing over crowded midnight streets"),
                make_cue(base + 40.0, 4.0, "Fourth soaring hook lifting everyone above the floor"),
                make_cue(base + 50.0, 4.0, "Fifth sparkling drop echoing across the horizon now"),
                make_cue(base + 60.0, 4.0, "Sixth final line glowing softly as the rhythm fades"),
            ]
        };

        let cc_over_24h = make_shifted_cc(2_500_000.0);
        assert!(
            align_synced_to_cc(&synced.lines, &cc_over_24h, false).is_none(),
            "Cues above 86_400s must be filtered cleanly without panicking"
        );

        // 2. Valid large offset inside 24h (> 59s MAX_OFFSET_MS) MUST verify via TimeAnchor
        //    with offset_ms == 0 and accurate media_to_lyric mapping (no i32 overflow or false Verified!).
        let base_in_range = 50_000.0;
        let cc_large = make_shifted_cc(base_in_range);
        let res = align_synced_to_cc(&synced.lines, &cc_large, false)
            .expect("In-range 50_000s offset must align cleanly via TimeAnchor");
        assert_eq!(res.mode, SyncMethod::YtCcGlobalOffset);
        assert_eq!(res.time_map.offset_ms, 0);
        assert!(
            !res.time_map.anchors.is_empty(),
            "Large offset > 59s must be represented as a TimeAnchor"
        );
        assert!(
            (res.time_map.media_to_lyric(base_in_range + 10.0) - 10.0).abs() < 0.35,
            "Expected media 50010s -> lyric ~10s, got {}",
            res.time_map.media_to_lyric(base_in_range + 10.0)
        );

        // 3. Direct integer boundary guard on LyricTimeMap::set_offset_ms (i32::MIN / i32::MAX)
        let mut tm = LyricTimeMap::default();
        tm.set_offset_ms(i32::MIN);
        assert_eq!(tm.offset_ms, crate::clock::MIN_OFFSET_MS);
        tm.set_offset_ms(i32::MAX);
        assert_eq!(tm.offset_ms, crate::clock::MAX_OFFSET_MS);
    }

    #[test]
    fn test_speedup_tempo_warp_160x_nightcore() {
        let lrc = "\
[00:10.00] First shimmering chorus line racing through the neon sky
[00:26.00] Second heartbeat pulsing faster with electric summer bass
[00:42.00] Third bright wave crashing over crowded midnight streets
[00:58.00] Fourth soaring hook lifting everyone above the floor
[01:14.00] Fifth sparkling drop echoing across the horizon now
[01:30.00] Sixth final line glowing softly as the rhythm fades";
        let synced = parse_lrc_full(lrc, 110.0);

        // 1.60x Nightcore: lyric = 1.60 * media + 2.0 => media = (lyric - 2.0) / 1.60
        let cc = vec![
            make_cue(5.0, 4.0, "First shimmering chorus line racing through the neon sky"),
            make_cue(15.0, 4.0, "Second heartbeat pulsing faster with electric summer bass"),
            make_cue(25.0, 4.0, "Third bright wave crashing over crowded midnight streets"),
            make_cue(35.0, 4.0, "Fourth soaring hook lifting everyone above the floor"),
            make_cue(45.0, 4.0, "Fifth sparkling drop echoing across the horizon now"),
            make_cue(55.0, 4.0, "Sixth final line glowing softly as the rhythm fades"),
        ];

        let res = align_synced_to_cc(&synced.lines, &cc, false)
            .expect("should recover 1.60x Nightcore tempo warp");
        assert_eq!(res.mode, SyncMethod::YtCcTempoWarp);
        assert!(
            (res.time_map.lyric_rate - 1.60).abs() < 0.06,
            "Expected ~1.60x rate, got {:.3}",
            res.time_map.lyric_rate
        );
    }

    #[test]
    fn test_phonetic_folding_not_applied_to_english_lyrics() {
        // English lyrics must NOT trigger Vietnamese phonetic folding (d/r->z, tr->ch, s/x->s)
        assert_eq!(token_match_sim_with_lang("day", "ray", false), 0.0);
        assert_eq!(token_match_sim_with_lang("train", "chain", false), 0.0);
        assert_eq!(token_match_sim_with_lang("say", "xay", false), 0.0);
        // Vietnamese lyrics MUST preserve Vietnamese ASR phonetic confusion matching!
        assert!(token_match_sim_with_lang("troi", "choi", true) >= 0.80);
        assert!(token_match_sim_with_lang("sau", "xau", true) >= 0.80);
        assert!(text_looks_vietnamese("Đêm nay trời mưa nhẹ rơi bên hiên"));
        assert!(!text_looks_vietnamese("Tonight the rain falls softly outside"));
    }
}
