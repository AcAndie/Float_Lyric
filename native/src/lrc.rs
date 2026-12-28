use base64::Engine;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LyricFormat {
    #[default]
    Lrc,
    Yrc,
    Krc,
    Ttml,
    Plain,
}

#[derive(Debug, Clone)]
pub struct LaunchSeed {
    pub fan_dir: f32,
    pub tilt_deg: f32,
}

#[derive(Debug, Clone)]
pub struct LyricWordBubble {
    pub id: u64,
    pub text: String,
    pub start_time: f64,
    pub end_time: f64,
    pub line_index: usize,
    /// Dynamic prosodic/rhythmic emphasis scale (0.76 = quick passing word, 1.0 = normal, 1.22..1.38 = stressed/held word)
    pub emphasis: f32,
    /// Organic anti-collision horizontal anchor in 0.18..0.82 (no rigid grid columns!)
    pub flow_x: f32,
    pub seed: LaunchSeed,
    /// Used for real-time live caption DOM mode (wall-clock seconds)
    pub spawn_wall_sec: Option<f64>,
}

/// Unified line-level representation shared across SoftScroll and KaraokeLine modes.
#[derive(Debug, Clone)]
pub struct SyncedLine {
    pub start_time: f64,
    pub end_time: f64,
    pub text: String,
    pub secondary: Option<String>,
    /// Inclusive..Exclusive index range into `SyncedLyrics::bubbles`
    pub word_start_idx: usize,
    pub word_end_idx: usize,
}

#[derive(Debug, Clone, Default)]
pub struct SyncedLyrics {
    pub bubbles: Vec<LyricWordBubble>,
    pub lines: Vec<SyncedLine>,
}

/// Represents a parsed LRC line with optional bilingual translation / romanization line
/// sharing the same timestamp (<50ms).
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedLrcLine {
    pub start_time: f64,
    pub primary: String,
    pub secondary: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YoutubeCaptionSeg {
    pub text: String,
    #[serde(default)]
    pub offset_ms: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YoutubeCaptionCue {
    pub start_ms: f64,
    #[serde(default)]
    pub duration_ms: f64,
    pub text: String,
    #[serde(default)]
    pub segs: Vec<YoutubeCaptionSeg>,
}

fn hash_float(n: f64) -> f32 {
    let x = (n * 127.1 + 311.7).sin() * 43758.5453123;
    (x - x.floor()) as f32
}

pub fn get_launch_seed(index: usize) -> LaunchSeed {
    let idx = index as f64;
    let r1 = hash_float(idx * 1.37 + 5.0);
    let r2 = hash_float(idx * 2.91 + 17.0);

    LaunchSeed {
        fan_dir: (r1 - 0.5) * 0.42,
        tilt_deg: (r2 - 0.5) * 3.0,
    }
}

fn is_passing_function_word(word: &str) -> bool {
    let trimmed = word
        .trim_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase();
    matches!(
        trimmed.as_str(),
        // Vietnamese unstressed connectors / passing words
        "và" | "của" | "trong" | "là" | "thì" | "mà" | "như" | "cho" | "với" | "từ"
            | "đến" | "ở" | "đã" | "đang" | "sẽ" | "cũng" | "rồi" | "lại" | "này" | "kia"
            | "đó" | "ấy" | "một" | "những" | "các" | "về" | "qua" | "lên" | "xuống" | "ra"
            | "vào" | "đi" | "làm" | "bị" | "được" | "hay" | "hoặc" | "vì" | "nên" | "nếu"
            | "khi" | "lúc" | "trên" | "dưới" | "giữa" | "bên" | "theo" | "cùng" | "tại"
            // English unstressed function words
            | "the" | "a" | "an" | "of" | "to" | "in" | "on" | "at" | "for" | "and" | "or"
            | "but" | "is" | "are" | "was" | "were" | "be" | "been" | "that" | "this" | "with"
            | "as" | "by" | "from" | "it" | "its" | "so" | "if" | "into" | "than" | "then"
            | "up" | "out" | "my" | "your" | "our" | "their" | "his" | "her"
    )
}

/// Computes dynamic typography emphasis (`0.76..=1.38`) from vocal duration + prosodic cues:
/// - Held / accented / exclamation / phrase-climax words grow larger (`1.18..1.38`)
/// - Quick / passing connector words shrink gracefully (`0.76..0.88`)
pub fn compute_word_emphasis(
    word: &str,
    word_dur: f64,
    avg_line_dur: f64,
    is_phrase_end: bool,
) -> f32 {
    let mut weight = 1.0f32;

    // 1. Rhythm / duration ratio (strongest real musical signal in eLRC/YRC/KRC/TTML/CC!)
    if avg_line_dur > 0.05 {
        let ratio = (word_dur / avg_line_dur) as f32;
        if ratio > 1.15 {
            weight += ((ratio - 1.15) * 0.34).min(0.26);
        } else if ratio < 0.80 {
            weight -= ((0.80 - ratio) * 0.36).min(0.16);
        }
    }
    if word_dur >= 0.72 {
        weight += 0.10;
    } else if word_dur < 0.24 {
        weight -= 0.08;
    }

    // 2. Prosodic & punctuation stress cues
    let passing = is_passing_function_word(word);
    if passing {
        weight -= 0.16;
    } else {
        let char_len = word.chars().filter(|c| c.is_alphanumeric()).count();
        if char_len >= 5 {
            weight += 0.05;
        }
    }

    if word.ends_with(['!', '?']) {
        weight += 0.16;
    } else if word.ends_with([',', ';', '.', '…', '—']) && !passing {
        weight += 0.06;
    }

    // ALL-CAPS shouting / chorus highlight (e.g. "YEAH", "LOVE", "MÃI")
    let alpha_chars: Vec<char> = word.chars().filter(|c| c.is_alphabetic()).collect();
    if alpha_chars.len() >= 2 && alpha_chars.iter().all(|c| c.is_uppercase()) {
        weight += 0.12;
    }

    // Phrase-final held content word often carries melodic sustain
    if is_phrase_end && !passing && word_dur >= 0.45 {
        weight += 0.09;
    }

    weight.clamp(0.76, 1.38)
}

/// Computes an organic, non-grid horizontal position (`0.18..0.82`) that flows naturally
/// across the canvas while guaranteeing generous horizontal separation from recent words.
/// Emphasized hero words gravitate closer to center stage; quick passing words dance softly wider.
pub fn compute_organic_flow_x(global_idx: usize, emphasis: f32) -> f32 {
    // Golden-ratio quasi-random sequence naturally avoids clumping & rigid column grids!
    let frac = ((global_idx as f64) * 0.618_033_988_75 + 0.17).fract() as f32;
    let jitter = (hash_float(global_idx as f64 * 3.71 + 11.0) - 0.5) * 0.08;
    let raw = (frac + jitter).clamp(0.0, 1.0);

    if emphasis >= 1.18 {
        // Stressed/heroic words anchor around center stage (26%..74%) with generous room to bloom
        0.26 + raw * 0.48
    } else if emphasis <= 0.88 {
        // Passing/glossed words float softly across a wider natural band (16%..84%)
        0.16 + raw * 0.68
    } else {
        0.19 + raw * 0.62
    }
}

/// Ensures newly placed words stay generously staggered horizontally away from the
/// immediately preceding 1-2 words, preventing clumping during rapid speech bursts.
pub fn stagger_flow_x(candidate: f32, prev1: Option<f32>, prev2: Option<f32>) -> f32 {
    let mut x = candidate.clamp(0.16, 0.84);
    if let Some(p1) = prev1 {
        if (x - p1).abs() < 0.25 {
            // Evaluate well-separated candidates on both sides; strongly prioritize >= 0.26 away from p1
            let candidates = [
                (p1 + 0.34).min(0.83),
                (p1 - 0.34).max(0.17),
                0.18,
                0.82,
            ];
            let score = |c: f32| -> f32 {
                let d1 = (c - p1).abs();
                let d2 = prev2.map(|p2| (c - p2).abs()).unwrap_or(0.5);
                if d1 < 0.26 {
                    d1 - 0.50
                } else {
                    d1.min(0.44) + d2.min(0.36) * 0.65
                }
            };
            x = candidates
                .into_iter()
                .max_by(|a, b| score(*a).partial_cmp(&score(*b)).unwrap_or(std::cmp::Ordering::Equal))
                .unwrap_or(x);
        }
    }
    x.clamp(0.16, 0.84)
}

/// Enforces strict invariants across ALL lyric formats (LRC, eLRC, YouTube CC, YRC, KRC, TTML):
/// 1. `lines` is monotonically sorted by `start_time` (safe for `partition_point` in Scroll & Karaoke).
/// 2. Each line's words stay contiguous in `bubbles` (preserving `word_start_idx..word_end_idx` for Karaoke).
/// 3. `bubbles` is strictly monotonic in `start_time` (safe for `partition_point` in KineticBurst).
pub(crate) fn finalize_synced_lyrics(synced: &mut SyncedLyrics) {
    if synced.lines.len() > 1 {
        let mut order: Vec<usize> = (0..synced.lines.len()).collect();
        order.sort_by(|&a, &b| {
            synced.lines[a]
                .start_time
                .partial_cmp(&synced.lines[b].start_time)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.cmp(&b))
        });

        let already_sorted = order.iter().enumerate().all(|(new_i, &old_i)| new_i == old_i);
        if !already_sorted {
            let mut old_to_new = vec![0usize; synced.lines.len()];
            let mut reordered_lines = Vec::with_capacity(synced.lines.len());
            let old_lines = std::mem::take(&mut synced.lines);
            let mut slots: Vec<Option<SyncedLine>> = old_lines.into_iter().map(Some).collect();
            for (new_i, old_i) in order.into_iter().enumerate() {
                old_to_new[old_i] = new_i;
                if let Some(l) = slots[old_i].take() {
                    reordered_lines.push(l);
                }
            }
            synced.lines = reordered_lines;
            for b in &mut synced.bubbles {
                if b.line_index < old_to_new.len() {
                    b.line_index = old_to_new[b.line_index];
                }
            }
        }
    }

    if synced.bubbles.len() > 1 {
        // Sort by `(line_index, start_time, id)` so every line's words remain strictly contiguous
        synced.bubbles.sort_by(|a, b| {
            a.line_index
                .cmp(&b.line_index)
                .then_with(|| {
                    a.start_time
                        .partial_cmp(&b.start_time)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .then_with(|| a.id.cmp(&b.id))
        });

        for i in 1..synced.bubbles.len() {
            let prev_start = synced.bubbles[i - 1].start_time;
            if synced.bubbles[i].start_time < prev_start + 0.045 {
                synced.bubbles[i].start_time = prev_start + 0.045;
            }
            if synced.bubbles[i].end_time < synced.bubbles[i].start_time + 0.06 {
                synced.bubbles[i].end_time = synced.bubbles[i].start_time + 0.06;
            }
            let next_start = synced.bubbles[i].start_time;
            if synced.bubbles[i - 1].end_time > next_start {
                synced.bubbles[i - 1].end_time =
                    next_start.max(synced.bubbles[i - 1].start_time + 0.045);
            }
        }
    }

    // Rebuild `word_start_idx..word_end_idx` cleanly from finalized contiguous `bubbles`
    for line in &mut synced.lines {
        line.word_start_idx = 0;
        line.word_end_idx = 0;
    }
    let mut b_idx = 0usize;
    while b_idx < synced.bubbles.len() {
        let li = synced.bubbles[b_idx].line_index;
        let start = b_idx;
        while b_idx < synced.bubbles.len() && synced.bubbles[b_idx].line_index == li {
            b_idx += 1;
        }
        if let Some(line) = synced.lines.get_mut(li) {
            line.word_start_idx = start;
            line.word_end_idx = b_idx;
        }
    }
}

pub(crate) fn push_line_bubbles(
    bubbles: &mut Vec<LyricWordBubble>,
    global_idx: &mut usize,
    line_idx: usize,
    timed_words: Vec<(String, f64, f64)>,
) {
    let count = timed_words.len();
    if count == 0 {
        return;
    }
    let avg_dur = timed_words
        .iter()
        .map(|(_, s, e)| (e - s).max(0.08))
        .sum::<f64>()
        / (count as f64);

    for (wi, (w_text, ws, we)) in timed_words.into_iter().enumerate() {
        let w_dur = (we - ws).max(0.08);
        let is_end = wi + 1 == count;
        let emphasis = compute_word_emphasis(&w_text, w_dur, avg_dur, is_end);
        let raw_x = compute_organic_flow_x(*global_idx, emphasis);
        let prev1 = bubbles.last().map(|b| b.flow_x);
        let prev2 = bubbles.len().checked_sub(2).map(|k| bubbles[k].flow_x);
        let flow_x = stagger_flow_x(raw_x, prev1, prev2);
        bubbles.push(LyricWordBubble {
            id: (*global_idx + 1) as u64,
            text: w_text,
            start_time: ws,
            end_time: we.max(ws + 0.06),
            line_index: line_idx,
            emphasis,
            flow_x,
            seed: get_launch_seed(*global_idx),
            spawn_wall_sec: None,
        });
        *global_idx += 1;
    }
}

pub fn is_cjk_char(c: char) -> bool {
    matches!(
        c as u32,
        0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0xAC00..=0xD7AF
    )
}

/// Splits a lyric or subtitle line into kinetic words.
/// Handles Latin/Vietnamese space-separated text cleanly and chunks CJK strings naturally.
pub fn split_line_into_words(line: &str) -> Vec<String> {
    let cleaned = strip_inline_timestamps(line).replace(['♪', '♫', '•', '\r', '\n', '\t'], " ");
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }

    // Filter out non-lyric YouTube CC sound effects like [Music], (Applause), [Âm nhạc]
    let lower = trimmed.to_lowercase();
    let is_bracketed = (trimmed.starts_with('[') && trimmed.ends_with(']'))
        || (trimmed.starts_with('(') && trimmed.ends_with(')'));
    if is_bracketed
        && (lower.contains("music")
            || lower.contains("nhạc")
            || lower.contains("nhac")
            || lower.contains("applause")
            || lower.contains("vỗ tay")
            || lower.contains("instrumental"))
    {
        return Vec::new();
    }

    let mut out = Vec::new();
    for raw_part in trimmed.split_whitespace() {
        let piece = raw_part.trim_matches(|c: char| {
            matches!(
                c,
                '"' | '\'' | '“' | '”' | '‘' | '’' | '(' | ')' | '[' | ']'
            )
        });
        if piece.is_empty() || piece.chars().all(|c| matches!(c, '-' | '–' | '—' | '/')) {
            continue;
        }

        // Chunk long unbroken CJK sequences into crisp 2-char kinetic tokens
        if piece.chars().filter(|&c| is_cjk_char(c)).count() >= 4 {
            let chars: Vec<char> = piece.chars().collect();
            let mut i = 0;
            while i < chars.len() {
                let take = if chars.len() - i == 3 {
                    3
                } else {
                    2.min(chars.len() - i)
                };
                let token: String = chars[i..i + take].iter().collect();
                if !token.trim().is_empty() {
                    out.push(token);
                }
                i += take;
            }
        } else {
            out.push(piece.to_string());
        }
    }

    out
}

pub fn clean_display_line(text: &str) -> String {
    strip_inline_timestamps(text)
        .replace(['♪', '♫', '•', '\r', '\n', '\t'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn strip_inline_timestamps(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            if let Some(rel_end) = text[i..].find('>') {
                let tag = &text[i + 1..i + rel_end];
                if parse_mmss(tag).is_some() {
                    out.push(' ');
                    i += rel_end + 1;
                    continue;
                }
            }
        }
        let ch = text[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Parses LRC timestamps supporting:
/// - `mm:ss.xx`, `mm:ss.xxx`, `m:ss.xx`, `m:s.xx`
/// - `mm:ss:xx` (colon before centiseconds, common in NetEase/older LRCs)
/// - `mm:ss`
pub fn parse_mmss(s: &str) -> Option<f64> {
    let (mins_s, rest) = s.split_once(':')?;
    if mins_s.is_empty() || mins_s.len() > 3 || !mins_s.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let (secs_s, frac_s) = match rest.split_once('.') {
        Some((a, b)) => (a, b),
        None => match rest.split_once(':') {
            Some((a, b)) => (a, b),
            None => (rest, "0"),
        },
    };
    if secs_s.is_empty() || secs_s.len() > 2 || !secs_s.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    if !frac_s.is_empty() && !frac_s.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }

    let mins: f64 = mins_s.parse().ok()?;
    let secs: f64 = secs_s.parse().ok()?;
    let frac: f64 = if frac_s.is_empty() {
        0.0
    } else {
        let v: f64 = frac_s.parse().ok()?;
        match frac_s.len() {
            1 => v / 10.0,
            2 => v / 100.0,
            _ => v / 10f64.powi(frac_s.len() as i32),
        }
    };
    Some(mins * 60.0 + secs + frac)
}

pub fn extract_lrc_offset_ms(lrc_text: &str) -> f64 {
    for line in lrc_text.lines() {
        let t = line.trim();
        if t.len() > 9 && t.starts_with('[') && t.ends_with(']') {
            let inner = &t[1..t.len() - 1];
            if let Some((k, v)) = inner.split_once(':') {
                if k.eq_ignore_ascii_case("offset") {
                    if let Ok(ms) = v.trim().parse::<f64>() {
                        return ms;
                    }
                }
            }
        }
    }
    0.0
}

/// Parses raw LRC text into sorted lines while preserving bilingual secondary lines
/// (lines sharing a timestamp within <50ms) rather than discarding them.
pub fn parse_lrc_lines(lrc_text: &str) -> Vec<ParsedLrcLine> {
    let offset_sec = extract_lrc_offset_ms(lrc_text) / 1000.0;
    let mut raw_lines: Vec<(f64, String)> = Vec::new();

    for line in lrc_text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut timestamps = Vec::new();
        let mut pos = 0;
        let bytes = trimmed.as_bytes();
        while pos < bytes.len() && bytes[pos] == b'[' {
            if let Some(rel_end) = trimmed[pos..].find(']') {
                let tag = &trimmed[pos + 1..pos + rel_end];
                if let Some(ts) = parse_mmss(tag) {
                    timestamps.push((ts - offset_sec).max(0.0));
                    pos += rel_end + 1;
                    while pos < bytes.len() && bytes[pos] == b' ' {
                        pos += 1;
                    }
                    continue;
                }
            }
            break;
        }
        if timestamps.is_empty() {
            continue;
        }
        let content = trimmed[pos..].trim();
        if content.is_empty() {
            continue;
        }
        for ts in timestamps {
            raw_lines.push((ts, content.to_string()));
        }
    }

    raw_lines.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));

    // Merge bilingual lines sharing the same timestamp (<50ms) into primary + secondary
    let mut parsed: Vec<ParsedLrcLine> = Vec::new();
    for (ts, content) in raw_lines {
        if let Some(prev) = parsed.last_mut() {
            if (ts - prev.start_time).abs() < 0.05 {
                if prev.secondary.is_none() && content != prev.primary {
                    prev.secondary = Some(content);
                }
                continue;
            }
        }
        parsed.push(ParsedLrcLine {
            start_time: ts,
            primary: content,
            secondary: None,
        });
    }

    parsed
}

fn parse_enhanced_line_words(
    raw_text: &str,
    line_end_time: f64,
    offset_sec: f64,
) -> Vec<(String, f64, f64)> {
    let mut segs: Vec<(f64, String)> = Vec::new();
    let mut i = 0;
    let bytes = raw_text.as_bytes();

    while i < bytes.len() {
        if bytes[i] == b'<' {
            if let Some(rel_end) = raw_text[i..].find('>') {
                let tag = &raw_text[i + 1..i + rel_end];
                if let Some(ts) = parse_mmss(tag) {
                    let text_start = i + rel_end + 1;
                    let text_end = raw_text[text_start..]
                        .find('<')
                        .map(|r| text_start + r)
                        .unwrap_or(raw_text.len());
                    let seg_text = raw_text[text_start..text_end].trim();
                    if !seg_text.is_empty() {
                        segs.push(((ts - offset_sec).max(0.0), seg_text.to_string()));
                    }
                    i = text_end;
                    continue;
                }
            }
        }
        let ch = raw_text[i..].chars().next().unwrap();
        i += ch.len_utf8();
    }

    if segs.is_empty() {
        return Vec::new();
    }

    let mut result = Vec::new();
    for idx in 0..segs.len() {
        let (start, ref txt) = segs[idx];
        let end = if idx + 1 < segs.len() {
            segs[idx + 1].0.max(start + 0.14)
        } else {
            line_end_time.max(start + 0.45)
        };

        let sub_words = split_line_into_words(txt);
        if sub_words.len() <= 1 {
            if let Some(w) = sub_words.into_iter().next() {
                result.push((w, start, end));
            }
            continue;
        }

        let weights: Vec<f64> = sub_words
            .iter()
            .map(|w| (w.chars().count() as f64 + 1.0).max(2.0))
            .collect();
        let total_w: f64 = weights.iter().sum();
        let span = (end - start).max(0.08);
        let mut cursor = start;
        for (w, weight) in sub_words.into_iter().zip(weights) {
            let dur = (weight / total_w) * span;
            result.push((w, cursor, cursor + dur));
            cursor += dur;
        }
    }
    result
}

/// Parses LRC and Enhanced LRC (`<mm:ss.xx>`) into unified word bubbles + synced lines.
pub fn parse_lrc_full(lrc_text: &str, total_duration_hint: f64) -> SyncedLyrics {
    let offset_sec = extract_lrc_offset_ms(lrc_text) / 1000.0;
    let parsed = parse_lrc_lines(lrc_text);

    let mut bubbles = Vec::new();
    let mut lines = Vec::new();
    let mut global_idx: usize = 0;

    for i in 0..parsed.len() {
        let start = parsed[i].start_time;
        let text = &parsed[i].primary;
        let raw_gap = if i + 1 < parsed.len() {
            (parsed[i + 1].start_time - start).max(0.35)
        } else {
            let tail = if total_duration_hint > start {
                total_duration_hint - start
            } else {
                4.5
            };
            tail.clamp(2.4, 6.0)
        };
        let line_vocal_span = (raw_gap * 0.92).clamp(0.65, 5.6);
        let line_end = start + line_vocal_span;
        let word_start_idx = bubbles.len();

        let enhanced = parse_enhanced_line_words(text, line_end, offset_sec);
        if !enhanced.is_empty() {
            let line_idx = lines.len();
            push_line_bubbles(&mut bubbles, &mut global_idx, line_idx, enhanced);
            let clean_primary = clean_display_line(text);
            let clean_sec = parsed[i]
                .secondary
                .as_deref()
                .map(clean_display_line)
                .filter(|s| !s.is_empty());
            if !clean_primary.is_empty() {
                lines.push(SyncedLine {
                    start_time: start,
                    end_time: line_end,
                    text: clean_primary,
                    secondary: clean_sec,
                    word_start_idx,
                    word_end_idx: bubbles.len(),
                });
            }
            continue;
        }

        let words = split_line_into_words(text);
        if words.is_empty() {
            continue;
        }
        // Cap vocal span naturally by word count so a short 2-3 word line preceding a 15s
        // instrumental break doesn't crawl across 5.6 seconds!
        let natural_max = (words.len() as f64 * 0.62 + 1.15).clamp(1.6, 5.6);
        let natural_span = line_vocal_span.min(natural_max).max(0.65);
        let natural_line_end = start + natural_span;
        let line_idx = lines.len();
        let weights: Vec<f64> = words
            .iter()
            .map(|w| {
                let pause_bonus = if w.ends_with([',', ';', '.', '!', '?', '—', '–', '，', '。'])
                {
                    2.4
                } else {
                    0.0
                };
                (w.chars().count() as f64 * 0.85 + 1.5 + pause_bonus).max(2.2)
            })
            .collect();
        let total_w: f64 = weights.iter().sum();

        let mut cursor = start;
        let mut timed = Vec::with_capacity(words.len());
        for (w, weight) in words.into_iter().zip(weights) {
            let share = (weight / total_w) * natural_span;
            timed.push((w, cursor, cursor + share));
            cursor += share;
        }
        push_line_bubbles(&mut bubbles, &mut global_idx, line_idx, timed);

        let clean_primary = clean_display_line(text);
        let clean_sec = parsed[i]
            .secondary
            .as_deref()
            .map(clean_display_line)
            .filter(|s| !s.is_empty());
        if !clean_primary.is_empty() {
            lines.push(SyncedLine {
                start_time: start,
                end_time: natural_line_end,
                text: clean_primary,
                secondary: clean_sec,
                word_start_idx,
                word_end_idx: bubbles.len(),
            });
        }
    }

    let mut synced = SyncedLyrics { bubbles, lines };
    finalize_synced_lyrics(&mut synced);
    synced
}

/// Converts YouTube CC timedtext cues (supporting word-level `tOffsetMs` segments!) into unified lyrics.
pub fn parse_youtube_captions_full(cues: &[YoutubeCaptionCue]) -> SyncedLyrics {
    let mut sorted: Vec<YoutubeCaptionCue> = cues
        .iter()
        .filter(|c| !c.text.trim().is_empty() && c.start_ms >= 0.0)
        .cloned()
        .collect();
    sorted.sort_by(|a, b| {
        a.start_ms
            .partial_cmp(&b.start_ms)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    let mut bubbles = Vec::new();
    let mut lines = Vec::new();
    let mut global_idx: usize = 0;

    for i in 0..sorted.len() {
        let cue = &sorted[i];
        let cue_start = cue.start_ms / 1000.0;
        let next_start = sorted.get(i + 1).map(|n| n.start_ms / 1000.0);
        let raw_dur = if cue.duration_ms > 100.0 {
            cue.duration_ms / 1000.0
        } else if let Some(ns) = next_start {
            (ns - cue_start).clamp(0.6, 12.0)
        } else {
            3.2
        };
        let bounded_dur = match next_start {
            Some(ns) if ns > cue_start + 0.25 => {
                raw_dur.min((ns - cue_start) * 0.96).clamp(0.4, 18.0)
            }
            _ => raw_dur.clamp(0.4, 18.0),
        };
        let cue_end = cue_start + bounded_dur;
        let word_start_idx = bubbles.len();
        let line_idx = lines.len();

        let has_word_offsets = cue.segs.len() > 1 && cue.segs.iter().any(|s| s.offset_ms > 20.0);
        if has_word_offsets {
            let mut timed_words: Vec<(String, f64, f64)> = Vec::new();
            let hard_end = match next_start {
                Some(ns) if ns > cue_start + 0.12 => cue_end.min(ns - 0.02),
                _ => cue_end,
            };
            let mut seg_cursor = cue_start;
            for s_idx in 0..cue.segs.len() {
                let seg = &cue.segs[s_idx];
                let raw_seg_start = cue_start + (seg.offset_ms.max(0.0) / 1000.0);
                let seg_start = raw_seg_start.max(seg_cursor).min((hard_end - 0.04).max(cue_start));
                let raw_seg_end = cue
                    .segs
                    .get(s_idx + 1)
                    .map(|n| cue_start + n.offset_ms.max(0.0) / 1000.0)
                    .unwrap_or(hard_end);
                let seg_end = raw_seg_end
                    .min(hard_end.max(seg_start + 0.08))
                    .max(seg_start + 0.08);

                let sub_words = split_line_into_words(&seg.text);
                if sub_words.is_empty() {
                    continue;
                }
                let step = (seg_end - seg_start) / sub_words.len() as f64;
                let mut cur = seg_start;
                for w in sub_words {
                    timed_words.push((w, cur, cur + step));
                    cur += step;
                }
                seg_cursor = cur;
            }

            if !timed_words.is_empty() {
                push_line_bubbles(&mut bubbles, &mut global_idx, line_idx, timed_words);
                let clean = clean_display_line(&cue.text);
                if !clean.is_empty() {
                    lines.push(SyncedLine {
                        start_time: cue_start,
                        end_time: cue_end,
                        text: clean,
                        secondary: None,
                        word_start_idx,
                        word_end_idx: bubbles.len(),
                    });
                }
            }
            continue;
        }

        let words = split_line_into_words(&cue.text);
        if words.is_empty() {
            continue;
        }
        let weights: Vec<f64> = words
            .iter()
            .map(|w| (w.chars().count() as f64 * 0.85 + 1.5).max(2.0))
            .collect();
        let total_w: f64 = weights.iter().sum();

        let mut cursor = cue_start;
        let mut timed = Vec::with_capacity(words.len());
        for (w, weight) in words.into_iter().zip(weights) {
            let share = (weight / total_w) * bounded_dur;
            timed.push((w, cursor, cursor + share));
            cursor += share;
        }
        push_line_bubbles(&mut bubbles, &mut global_idx, line_idx, timed);

        let clean = clean_display_line(&cue.text);
        if !clean.is_empty() {
            lines.push(SyncedLine {
                start_time: cue_start,
                end_time: cue_end,
                text: clean,
                secondary: None,
                word_start_idx,
                word_end_idx: bubbles.len(),
            });
        }
    }

    let mut synced = SyncedLyrics { bubbles, lines };
    finalize_synced_lyrics(&mut synced);
    synced
}

/// Returns true if the text contains at least one `[mm:ss]` LRC timestamp.
pub fn has_lrc_timestamps(text: &str) -> bool {
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix('[') {
            if let Some(end) = rest.find(']') {
                if parse_mmss(&rest[..end]).is_some() {
                    return true;
                }
            }
        }
    }
    false
}

/// Fallback parser for plain (unsynced) lyrics: distributes words smoothly across the song duration.
pub fn parse_plain_lyrics_full(plain_text: &str, duration: f64) -> SyncedLyrics {
    let mut parsed_lines: Vec<(String, Vec<String>)> = Vec::new();
    for raw_line in plain_text.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || (trimmed.starts_with('[') && trimmed.ends_with(']')) {
            continue;
        }
        let words = split_line_into_words(trimmed);
        if !words.is_empty() {
            parsed_lines.push((clean_display_line(trimmed), words));
        }
    }

    if parsed_lines.is_empty() {
        return SyncedLyrics::default();
    }

    let safe_dur = if duration > 15.0 { duration } else { 180.0 };
    let intro_pad = (safe_dur * 0.05).min(6.0);
    let outro_pad = (safe_dur * 0.05).min(6.0);
    let active_span = (safe_dur - intro_pad - outro_pad).max(15.0);

    let total_w: f64 = parsed_lines
        .iter()
        .flat_map(|(_, ws)| ws.iter())
        .map(|w| {
            let pause = if w.ends_with([',', ';', '.', '!', '?']) {
                2.0
            } else {
                0.0
            };
            (w.chars().count() as f64 + 1.5 + pause).max(2.5)
        })
        .sum();

    let mut cursor = intro_pad;
    let mut bubbles = Vec::new();
    let mut lines = Vec::new();
    let mut global_idx: usize = 0;

    for (line_idx, (line_text, words)) in parsed_lines.into_iter().enumerate() {
        let word_start_idx = bubbles.len();
        let line_start = cursor;
        let mut timed = Vec::with_capacity(words.len());

        for word in words {
            let pause = if word.ends_with([',', ';', '.', '!', '?']) {
                2.0
            } else {
                0.0
            };
            let weight = (word.chars().count() as f64 + 1.5 + pause).max(2.5);
            let seg_dur = ((weight / total_w) * active_span).max(0.20);
            timed.push((word, cursor, cursor + seg_dur));
            cursor += seg_dur;
        }
        push_line_bubbles(&mut bubbles, &mut global_idx, line_idx, timed);

        lines.push(SyncedLine {
            start_time: line_start,
            end_time: cursor,
            text: line_text,
            secondary: None,
            word_start_idx,
            word_end_idx: bubbles.len(),
        });
    }

    SyncedLyrics { bubbles, lines }
}

/// Attaches a separate secondary LRC track (e.g. NetEase `tlyric` or `romalrc`) onto `SyncedLyrics::lines`
/// by closest timestamp within ±0.35s.
pub fn attach_secondary_lrc(synced: &mut SyncedLyrics, secondary_lrc: &str) {
    let sec_lines = parse_lrc_lines(secondary_lrc);
    if sec_lines.is_empty() || synced.lines.is_empty() {
        return;
    }
    for line in &mut synced.lines {
        if line.secondary.is_some() {
            continue;
        }
        let mut best: Option<(f64, &str)> = None;
        for s in &sec_lines {
            let delta = (s.start_time - line.start_time).abs();
            if delta <= 0.35 && best.is_none_or(|(bd, _)| delta < bd) {
                best = Some((delta, s.primary.as_str()));
            }
        }
        if let Some((_, txt)) = best {
            let clean = clean_display_line(txt);
            if !clean.is_empty() && clean != line.text {
                line.secondary = Some(clean);
            }
        }
    }
}

/// Helper: parses `[startMs,durMs]` prefix at the beginning of a YRC or KRC line.
fn parse_ms_bracket_pair(line: &str) -> Option<(f64, f64, &str)> {
    let rest = line.strip_prefix('[')?;
    let end = rest.find(']')?;
    let inner = &rest[..end];
    let (a, b) = inner.split_once(',')?;
    let start_ms: f64 = a.trim().parse().ok()?;
    let dur_ms: f64 = b.trim().parse().ok()?;
    Some((start_ms / 1000.0, dur_ms / 1000.0, &rest[end + 1..]))
}

/// Groups raw timed syllable/token pieces into readable words while preserving exact word start/end times.
fn group_timed_syllables(raw_tokens: Vec<(String, f64, f64)>) -> Vec<(String, f64, f64)> {
    let mut out: Vec<(String, f64, f64)> = Vec::new();
    let mut cur_word = String::new();
    let mut cur_start = 0.0;
    let mut cur_end = 0.0;

    let flush =
        |out: &mut Vec<(String, f64, f64)>, buf: &mut String, st: f64, en: f64| {
            let trimmed = buf.trim();
            if !trimmed.is_empty() {
                out.push((trimmed.to_string(), st, en.max(st + 0.10)));
            }
            buf.clear();
        };

    for (tok, st, en) in raw_tokens {
        if tok.is_empty() {
            continue;
        }
        if tok.chars().any(is_cjk_char) {
            flush(&mut out, &mut cur_word, cur_start, cur_end);
            let clean = tok.trim();
            if !clean.is_empty() {
                out.push((clean.to_string(), st, en.max(st + 0.12)));
            }
            continue;
        }

        let starts_ws = tok.chars().next().is_some_and(char::is_whitespace);
        let ends_ws = tok.chars().last().is_some_and(char::is_whitespace);
        if starts_ws {
            flush(&mut out, &mut cur_word, cur_start, cur_end);
        }
        let piece = tok.trim();
        if !piece.is_empty() {
            if cur_word.is_empty() {
                cur_start = st;
            }
            cur_word.push_str(piece);
            cur_end = en;
        }
        if ends_ws {
            flush(&mut out, &mut cur_word, cur_start, cur_end);
        }
    }
    flush(&mut out, &mut cur_word, cur_start, cur_end);
    out
}

/// Parses NetEase Cloud Music **YRC** word-level karaoke lyrics:
/// `[lineStartMs,lineDurMs](wordStartMs,wordDurMs,0)word...`
pub fn parse_yrc_full(
    yrc_text: &str,
    tlyric: Option<&str>,
    romalrc: Option<&str>,
) -> SyncedLyrics {
    let mut bubbles = Vec::new();
    let mut lines = Vec::new();
    let mut global_idx: usize = 0;

    for raw_line in yrc_text.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('{') {
            continue;
        }
        let Some((line_start, line_dur, body)) = parse_ms_bracket_pair(trimmed) else {
            continue;
        };
        let line_end = line_start + line_dur.max(0.35);

        let mut raw_tokens: Vec<(String, f64, f64)> = Vec::new();
        let mut full_text = String::new();
        let mut i = 0usize;
        let bytes = body.as_bytes();
        while i < bytes.len() {
            if bytes[i] == b'(' {
                if let Some(rel_close) = body[i + 1..].find(')') {
                    let meta = &body[i + 1..i + 1 + rel_close];
                    let mut parts = meta.split(',');
                    if let (Some(s_str), Some(d_str)) = (parts.next(), parts.next()) {
                        if let (Ok(w_start_ms), Ok(w_dur_ms)) =
                            (s_str.trim().parse::<f64>(), d_str.trim().parse::<f64>())
                        {
                            let txt_start = i + 2 + rel_close;
                            let txt_end = body[txt_start..]
                                .find('(')
                                .map(|r| txt_start + r)
                                .unwrap_or(body.len());
                            let seg = &body[txt_start..txt_end];
                            if !seg.is_empty() {
                                full_text.push_str(seg);
                                let ws = w_start_ms / 1000.0;
                                let we = (w_start_ms + w_dur_ms.max(80.0)) / 1000.0;
                                raw_tokens.push((seg.to_string(), ws, we));
                            }
                            i = txt_end;
                            continue;
                        }
                    }
                }
            }
            let ch = body[i..].chars().next().unwrap();
            i += ch.len_utf8();
        }

        let words = group_timed_syllables(raw_tokens);
        if words.is_empty() {
            continue;
        }
        let word_start_idx = bubbles.len();
        let line_idx = lines.len();
        push_line_bubbles(&mut bubbles, &mut global_idx, line_idx, words);

        let display = clean_display_line(&full_text);
        if !display.is_empty() {
            lines.push(SyncedLine {
                start_time: line_start,
                end_time: line_end,
                text: display,
                secondary: None,
                word_start_idx,
                word_end_idx: bubbles.len(),
            });
        }
    }

    let mut synced = SyncedLyrics { bubbles, lines };
    if let Some(tl) = tlyric.filter(|s| !s.trim().is_empty()) {
        attach_secondary_lrc(&mut synced, tl);
    }
    if let Some(rm) = romalrc.filter(|s| !s.trim().is_empty()) {
        attach_secondary_lrc(&mut synced, rm);
    }
    finalize_synced_lyrics(&mut synced);
    synced
}

fn extract_krc_language_lines(krc_text: &str) -> Vec<String> {
    #[derive(Deserialize)]
    struct KrcLangRoot {
        #[serde(default)]
        content: Vec<KrcLangBlock>,
    }
    #[derive(Deserialize)]
    struct KrcLangBlock {
        #[serde(rename = "type", default)]
        kind: i32,
        #[serde(rename = "lyricContent", default)]
        lyric_content: Vec<Vec<String>>,
    }

    for line in krc_text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed
            .strip_prefix("[language:")
            .and_then(|s| s.strip_suffix(']'))
        {
            let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(rest.trim()) else {
                continue;
            };
            let Ok(root) = serde_json::from_slice::<KrcLangRoot>(&bytes) else {
                continue;
            };
            let chosen = root
                .content
                .iter()
                .find(|b| b.kind == 1 && !b.lyric_content.is_empty())
                .or_else(|| root.content.iter().find(|b| !b.lyric_content.is_empty()));
            if let Some(block) = chosen {
                return block
                    .lyric_content
                    .iter()
                    .map(|tokens| {
                        let sep = if block.kind == 0 { " " } else { "" };
                        tokens.join(sep).trim().to_string()
                    })
                    .collect();
            }
        }
    }
    Vec::new()
}

/// Parses Kugou Music **KRC** word-level karaoke lyrics (decrypted UTF-8 text):
/// `[lineStartMs,lineDurMs]<wordOffsetMs,wordDurMs,0>word...` plus optional `[language:<base64>]`.
pub fn parse_krc_full(krc_text: &str) -> SyncedLyrics {
    let offset_sec = extract_lrc_offset_ms(krc_text) / 1000.0;
    let lang_lines = extract_krc_language_lines(krc_text);

    let mut bubbles = Vec::new();
    let mut lines = Vec::new();
    let mut global_idx: usize = 0;

    for raw_line in krc_text.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some((raw_start, line_dur, body)) = parse_ms_bracket_pair(trimmed) else {
            continue;
        };
        let line_start = (raw_start - offset_sec).max(0.0);
        let line_end = line_start + line_dur.max(0.35);

        let mut raw_tokens: Vec<(String, f64, f64)> = Vec::new();
        let mut full_text = String::new();
        let mut i = 0usize;
        let bytes = body.as_bytes();
        while i < bytes.len() {
            if bytes[i] == b'<' {
                if let Some(rel_close) = body[i + 1..].find('>') {
                    let meta = &body[i + 1..i + 1 + rel_close];
                    let mut parts = meta.split(',');
                    if let (Some(off_str), Some(dur_str)) = (parts.next(), parts.next()) {
                        if let (Ok(off_ms), Ok(dur_ms)) =
                            (off_str.trim().parse::<f64>(), dur_str.trim().parse::<f64>())
                        {
                            let txt_start = i + 2 + rel_close;
                            let txt_end = body[txt_start..]
                                .find('<')
                                .map(|r| txt_start + r)
                                .unwrap_or(body.len());
                            let seg = &body[txt_start..txt_end];
                            if !seg.is_empty() {
                                full_text.push_str(seg);
                                let ws = line_start + (off_ms / 1000.0).max(0.0);
                                let we = ws + (dur_ms.max(80.0) / 1000.0);
                                raw_tokens.push((seg.to_string(), ws, we));
                            }
                            i = txt_end;
                            continue;
                        }
                    }
                }
            }
            let ch = body[i..].chars().next().unwrap();
            i += ch.len_utf8();
        }

        let words = group_timed_syllables(raw_tokens);
        if words.is_empty() {
            continue;
        }

        let word_start_idx = bubbles.len();
        let line_idx = lines.len();
        push_line_bubbles(&mut bubbles, &mut global_idx, line_idx, words);

        let display = clean_display_line(&full_text);
        let secondary = lang_lines
            .get(line_idx)
            .map(|s| clean_display_line(s))
            .filter(|s| !s.is_empty() && *s != display);
        if !display.is_empty() {
            lines.push(SyncedLine {
                start_time: line_start,
                end_time: line_end,
                text: display,
                secondary,
                word_start_idx,
                word_end_idx: bubbles.len(),
            });
        }
    }

    // Filter unsolicited Chinese `[language:]` translations on Latin/Vietnamese tracks
    let primary_sample: String = lines
        .iter()
        .take(24)
        .map(|l| l.text.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    let sec_sample: String = lines
        .iter()
        .filter_map(|l| l.secondary.as_deref())
        .take(24)
        .collect::<Vec<_>>()
        .join(" ");
    if !primary_sample.is_empty()
        && !sec_sample.is_empty()
        && !crate::providers::is_predominantly_cjk(&primary_sample)
        && crate::providers::is_predominantly_cjk(&sec_sample)
    {
        for line in &mut lines {
            line.secondary = None;
        }
    }

    let mut synced = SyncedLyrics { bubbles, lines };
    finalize_synced_lyrics(&mut synced);
    synced
}

pub(crate) fn parse_ttml_time(s: &str) -> Option<f64> {
    let t = s.trim();
    if let Some(ms) = t.strip_suffix("ms") {
        return ms.trim().parse::<f64>().ok().map(|v| v / 1000.0);
    }
    if let Some(sec) = t.strip_suffix('s') {
        return sec.trim().parse::<f64>().ok();
    }
    let parts: Vec<&str> = t.split(':').collect();
    match parts.len() {
        1 => parts[0].parse::<f64>().ok(),
        2 => {
            let m: f64 = parts[0].parse().ok()?;
            let s: f64 = parts[1].parse().ok()?;
            Some(m * 60.0 + s)
        }
        3 => {
            let h: f64 = parts[0].parse().ok()?;
            let m: f64 = parts[1].parse().ok()?;
            let s: f64 = parts[2].parse().ok()?;
            Some(h * 3600.0 + m * 60.0 + s)
        }
        _ => None,
    }
}

const TTM_NS: &str = "http://www.w3.org/ns/ttml#metadata";
const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";

fn xml_lang_attr<'a>(node: roxmltree::Node<'a, 'a>) -> Option<&'a str> {
    node.attribute((XML_NS, "lang"))
        .or_else(|| node.attribute("lang"))
        .or_else(|| {
            node.attributes()
                .find(|a| a.name() == "lang")
                .map(|a| a.value())
        })
}

fn select_best_ttml_secondary(
    primary_text: &str,
    translations: &[(Option<String>, String)],
    roman: Option<String>,
) -> Option<String> {
    let primary_cjk = crate::providers::is_predominantly_cjk(primary_text);

    // 1. Always prefer explicit Vietnamese translation if available
    if let Some((_, txt)) = translations.iter().find(|(lang, _)| {
        lang.as_deref()
            .is_some_and(|l| l.to_ascii_lowercase().starts_with("vi"))
    }) {
        return Some(txt.clone());
    }

    // 2. For CJK primary lyrics: prefer English translation, then romanization (Romaji/Pinyin),
    //    then any non-identical translation (including zh if JP/KR).
    if primary_cjk {
        if let Some((_, txt)) = translations.iter().find(|(lang, _)| {
            lang.as_deref()
                .is_some_and(|l| l.to_ascii_lowercase().starts_with("en"))
        }) {
            return Some(txt.clone());
        }
        if let Some(rm) = roman {
            return Some(rm);
        }
        return translations.first().map(|(_, txt)| txt.clone());
    }

    // 3. For Latin / Vietnamese primary lyrics: drop unsolicited Chinese/CJK translations!
    if let Some((_, txt)) = translations.iter().find(|(lang, txt)| {
        let is_zh = lang
            .as_deref()
            .is_some_and(|l| l.to_ascii_lowercase().starts_with("zh"));
        !is_zh && !crate::providers::is_predominantly_cjk(txt)
    }) {
        return Some(txt.clone());
    }

    roman.filter(|r| !crate::providers::is_predominantly_cjk(r))
}

fn collect_xml_text(node: roxmltree::Node<'_, '_>, out: &mut String) {
    for child in node.children() {
        if child.is_text() {
            if let Some(t) = child.text() {
                out.push_str(t);
            }
        } else if child.is_element() {
            let role = xml_ttm_role(child);
            if matches!(role, Some("x-translation" | "x-roman" | "x-bg")) {
                continue;
            }
            collect_xml_text(child, out);
        }
    }
}

fn xml_ttm_role<'a>(node: roxmltree::Node<'a, 'a>) -> Option<&'a str> {
    node.attribute((TTM_NS, "role"))
        .or_else(|| node.attributes().find(|a| a.name() == "role").map(|a| a.value()))
}

/// Parses Apple Music / **AMLL TTML** syllable-synced XML lyrics via `roxmltree`,
/// cleanly handling nested `<span>` elements (such as `ttm:role="x-bg"` background vocals),
/// `<span begin="..." end="...">` word timings, XML entities, and `x-translation` / `x-roman`.
pub fn parse_ttml_full(ttml_xml: &str) -> SyncedLyrics {
    let cleaned_xml = ttml_xml.trim_start_matches('\u{feff}').trim();
    let Ok(doc) = roxmltree::Document::parse(cleaned_xml) else {
        return SyncedLyrics::default();
    };

    let mut bubbles = Vec::new();
    let mut lines = Vec::new();
    let mut global_idx: usize = 0;

    for p_node in doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "p")
    {
        let Some(line_start) = p_node.attribute("begin").and_then(parse_ttml_time) else {
            continue;
        };
        let line_end = p_node
            .attribute("end")
            .and_then(parse_ttml_time)
            .unwrap_or(line_start + 3.5)
            .max(line_start + 0.35);

        let mut raw_tokens: Vec<(String, f64, f64)> = Vec::new();
        let mut full_text = String::new();
        let mut translations: Vec<(Option<String>, String)> = Vec::new();
        let mut roman: Option<String> = None;
        let mut found_span = false;

        for child in p_node.children() {
            if child.is_text() {
                if found_span {
                    if let Some(gap) = child.text() {
                        if gap.chars().any(char::is_whitespace) {
                            if let Some(last) = raw_tokens.last_mut() {
                                if !last.0.ends_with(' ') {
                                    last.0.push(' ');
                                }
                            }
                            if !full_text.ends_with(' ') && !full_text.is_empty() {
                                full_text.push(' ');
                            }
                        }
                    }
                }
                continue;
            }

            if !child.is_element() || child.tag_name().name() != "span" {
                continue;
            }

            match xml_ttm_role(child) {
                Some("x-translation") => {
                    let mut buf = String::new();
                    for sub in child.descendants().filter(|d| d.is_text()) {
                        if let Some(t) = sub.text() {
                            buf.push_str(t);
                        }
                    }
                    let clean = clean_display_line(&buf);
                    if !clean.is_empty() {
                        let lang = xml_lang_attr(child).map(str::to_string);
                        translations.push((lang, clean));
                    }
                    continue;
                }
                Some("x-roman") => {
                    let mut buf = String::new();
                    for sub in child.descendants().filter(|d| d.is_text()) {
                        if let Some(t) = sub.text() {
                            buf.push_str(t);
                        }
                    }
                    let clean = clean_display_line(&buf);
                    if !clean.is_empty() && roman.is_none() {
                        roman = Some(clean);
                    }
                    continue;
                }
                Some("x-bg") => {
                    // Cleanly skips entire nested background-vocal subtree without breaking outer <p>!
                    continue;
                }
                _ => {}
            }

            if let Some(ws) = child.attribute("begin").and_then(parse_ttml_time) {
                let we = child
                    .attribute("end")
                    .and_then(parse_ttml_time)
                    .unwrap_or(ws + 0.35)
                    .max(ws + 0.08);
                let mut text_piece = String::new();
                collect_xml_text(child, &mut text_piece);
                if !text_piece.is_empty() {
                    found_span = true;
                    full_text.push_str(&text_piece);
                    raw_tokens.push((text_piece, ws, we));
                }
            }
        }

        let words = if !raw_tokens.is_empty() {
            group_timed_syllables(raw_tokens)
        } else {
            let mut plain_buf = String::new();
            collect_xml_text(p_node, &mut plain_buf);
            let plain_p = clean_display_line(&plain_buf);
            full_text = plain_p.clone();
            let ws = split_line_into_words(&plain_p);
            if ws.is_empty() {
                Vec::new()
            } else {
                let span = (line_end - line_start).max(0.35);
                let step = span / ws.len() as f64;
                ws.into_iter()
                    .enumerate()
                    .map(|(k, w)| {
                        let st = line_start + k as f64 * step;
                        (w, st, st + step)
                    })
                    .collect()
            }
        };

        if words.is_empty() {
            continue;
        }

        let word_start_idx = bubbles.len();
        let line_idx = lines.len();
        push_line_bubbles(&mut bubbles, &mut global_idx, line_idx, words);

        let display = clean_display_line(&full_text);
        let secondary = select_best_ttml_secondary(&display, &translations, roman)
            .filter(|s| *s != display);
        if !display.is_empty() {
            lines.push(SyncedLine {
                start_time: line_start,
                end_time: line_end,
                text: display,
                secondary,
                word_start_idx,
                word_end_idx: bubbles.len(),
            });
        }
    }

    let mut synced = SyncedLyrics { bubbles, lines };
    finalize_synced_lyrics(&mut synced);
    synced
}

fn format_lrc_ts(sec: f64) -> String {
    let clamped = sec.max(0.0);
    let total_cs = (clamped * 100.0).round() as u64;
    let mins = total_cs / 6000;
    let secs = (total_cs % 6000) / 100;
    let cs = total_cs % 100;
    format!("{mins:02}:{secs:02}.{cs:02}")
}

/// Exports the current synced lyrics warped through `time_map` as Enhanced LRC (`[mm:ss.xx]<mm:ss.xx>word`),
/// allowing users to permanently save a Remix / Speed Up / Tap-Sync alignment to `%APPDATA%\FloatLyric\overrides`.
pub fn export_warped_lrc(
    lines: &[SyncedLine],
    bubbles: &[LyricWordBubble],
    time_map: &crate::clock::LyricTimeMap,
) -> String {
    let mut out = String::with_capacity(lines.len() * 48);
    for line in lines {
        let line_media = time_map.lyric_to_media(line.start_time);
        let ts = format_lrc_ts(line_media);
        let words = bubbles
            .get(line.word_start_idx..line.word_end_idx)
            .unwrap_or(&[]);

        if words.len() > 1 {
            out.push('[');
            out.push_str(&ts);
            out.push_str("] ");
            for (i, w) in words.iter().enumerate() {
                if i > 0 {
                    out.push(' ');
                }
                let wt = format_lrc_ts(time_map.lyric_to_media(w.start_time));
                out.push('<');
                out.push_str(&wt);
                out.push_str("> ");
                out.push_str(&w.text);
            }
            out.push('\n');
        } else {
            out.push('[');
            out.push_str(&ts);
            out.push_str("] ");
            out.push_str(&line.text);
            out.push('\n');
        }

        if let Some(ref sec) = line.secondary {
            if !sec.trim().is_empty() {
                out.push('[');
                out.push_str(&ts);
                out.push_str("] ");
                out.push_str(sec.trim());
                out.push('\n');
            }
        }
    }
    out
}

/// Auto-detects format (`Ttml` / `Yrc` / `Krc` / `Lrc` / `Plain`) for dropped files or cached strings.
pub fn detect_lyric_format(raw: &str) -> LyricFormat {
    let trimmed = raw.trim_start_matches('\u{feff}').trim();
    if trimmed.contains("<tt") && trimmed.contains("<p") {
        return LyricFormat::Ttml;
    }
    for line in trimmed.lines().take(25) {
        let t = line.trim();
        if let Some((_, _, body)) = parse_ms_bracket_pair(t) {
            if body.contains('<') && body.contains('>') {
                return LyricFormat::Krc;
            }
            if body.contains('(') && body.contains(')') {
                return LyricFormat::Yrc;
            }
        }
    }
    if has_lrc_timestamps(trimmed) {
        LyricFormat::Lrc
    } else {
        LyricFormat::Plain
    }
}

/// Unified entry point for all formats (LRC, eLRC, YRC, KRC, TTML, Plain) + optional secondary LRC track.
pub fn parse_any_lyrics(
    raw: &str,
    format: LyricFormat,
    secondary_lrc: Option<&str>,
    duration: f64,
) -> SyncedLyrics {
    match format {
        LyricFormat::Yrc => parse_yrc_full(raw, secondary_lrc, None),
        LyricFormat::Krc => {
            let mut s = parse_krc_full(raw);
            if let Some(sec) = secondary_lrc {
                attach_secondary_lrc(&mut s, sec);
            }
            s
        }
        LyricFormat::Ttml => parse_ttml_full(raw),
        LyricFormat::Lrc => {
            let mut s = parse_lrc_full(raw, duration);
            if let Some(sec) = secondary_lrc {
                attach_secondary_lrc(&mut s, sec);
            }
            s
        }
        LyricFormat::Plain => parse_plain_lyrics_full(raw, duration),
    }
}

pub const SHOWCASE_ENHANCED_LRC: &str = r#"
[00:00.60] <00:00.60> Đêm <00:01.20> buông <00:01.80> nhẹ, <00:02.60> trên <00:03.20> miền <00:03.85> cực <00:04.50> quang <00:05.05> xanh
[00:05.90] <00:05.90> Từng <00:06.50> giọt <00:07.15> sáng, <00:07.95> lơ <00:08.60> lửng <00:09.25> giữa <00:09.85> bầu <00:10.45> trời
[00:11.30] <00:11.30> Nhịp <00:11.90> tim <00:12.50> khẽ <00:13.10> trôi, <00:13.90> theo <00:14.55> làn <00:15.20> mây <00:15.80> lấp <00:16.35> lánh
[00:17.10] <00:17.10> Nghe <00:17.75> thanh <00:18.40> âm, <00:19.20> ngân <00:19.85> vang <00:20.50> trong <00:21.15> im <00:21.75> lặng
[00:22.60] <00:22.60> Dải <00:23.25> ánh <00:23.90> sáng, <00:24.75> trượt <00:25.45> nhẹ <00:26.10> qua <00:26.75> từng <00:27.40> chữ
[00:28.20] <00:28.20> Nối <00:28.85> câu <00:29.50> hát, <00:30.35> liền <00:31.00> mạch <00:31.70> giữa <00:32.40> màn <00:33.05> đêm
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_lrc_offset_and_enhanced() {
        let lrc = "[offset:+500]\n[00:10.00] <00:10.00> Hello <00:10.80> world";
        let synced = parse_lrc_full(lrc, 30.0);
        assert_eq!(synced.bubbles.len(), 2);
        assert_eq!(synced.lines.len(), 1);
        assert!((synced.bubbles[0].start_time - 9.5).abs() < 0.01);
        assert!((synced.bubbles[1].start_time - 10.3).abs() < 0.01);
    }

    #[test]
    fn test_word_emphasis_stressed_vs_passing() {
        // Quick Vietnamese/English passing connector words shrink gracefully
        let e_passing_vn = compute_word_emphasis("trong", 0.22, 0.50, false);
        let e_passing_en = compute_word_emphasis("the", 0.18, 0.45, false);
        // Held / exclaimed / phrase-final stressed content words grow noticeably bigger
        let e_stressed_vn = compute_word_emphasis("quang!", 0.95, 0.48, true);
        let e_stressed_caps = compute_word_emphasis("LOVE", 0.80, 0.45, true);

        assert!(e_passing_vn < 0.86, "passing VN word should be small, got {e_passing_vn}");
        assert!(e_passing_en < 0.86, "passing EN word should be small, got {e_passing_en}");
        assert!(e_stressed_vn > 1.25, "stressed word should be large, got {e_stressed_vn}");
        assert!(e_stressed_caps > 1.25, "ALL-CAPS held word should be large, got {e_stressed_caps}");
    }

    #[test]
    fn test_lrc_colon_centiseconds_and_single_digit_seconds() {
        assert!((parse_mmss("01:02:34").unwrap() - 62.34).abs() < 0.001);
        assert!((parse_mmss("0:5.50").unwrap() - 5.50).abs() < 0.001);
        assert!((parse_mmss("02:10").unwrap() - 130.0).abs() < 0.001);
        assert!(has_lrc_timestamps("[01:02:34] NetEase colon format"));
    }

    #[test]
    fn test_lrc_bilingual_lines_preserved_without_word_collision() {
        let lrc = "[00:12.00] 夢ならばどれほどよかったでしょう\n[00:12.02] Giá như đó chỉ là một giấc mơ\n[00:18.00] Next line";
        let synced = parse_lrc_full(lrc, 30.0);
        assert_eq!(synced.lines.len(), 2);
        assert_eq!(synced.lines[0].text, "夢ならばどれほどよかったでしょう");
        assert_eq!(
            synced.lines[0].secondary.as_deref(),
            Some("Giá như đó chỉ là một giấc mơ")
        );
        assert!(synced.bubbles.iter().all(|b| b.text != "Giá"));
        assert!(synced.bubbles.len() >= 4);
    }

    #[test]
    fn test_lrc_multiple_timestamps_per_line() {
        let lrc = "[00:10.00][01:10.00] Chorus line";
        let lines = parse_lrc_lines(lrc);
        assert_eq!(lines.len(), 2);
        assert!((lines[0].start_time - 10.0).abs() < 0.01);
        assert!((lines[1].start_time - 70.0).abs() < 0.01);
    }

    #[test]
    fn test_youtube_caption_word_segs() {
        let cues = vec![YoutubeCaptionCue {
            start_ms: 12_000.0,
            duration_ms: 2_500.0,
            text: "Xin chào thế giới".to_string(),
            segs: vec![
                YoutubeCaptionSeg {
                    text: "Xin".into(),
                    offset_ms: 0.0,
                },
                YoutubeCaptionSeg {
                    text: "chào".into(),
                    offset_ms: 450.0,
                },
                YoutubeCaptionSeg {
                    text: "thế giới".into(),
                    offset_ms: 900.0,
                },
            ],
        }];
        let synced = parse_youtube_captions_full(&cues);
        assert_eq!(synced.bubbles.len(), 4);
        assert_eq!(synced.lines.len(), 1);
        assert!((synced.bubbles[1].start_time - 12.45).abs() < 0.01);
    }

    #[test]
    fn test_yrc_word_level_and_tlyric_merge() {
        let yrc = r#"{"t":0,"c":[{"tx":"作词: Test"}]}
[10000,3200](10000,600,0)Hel(10600,600,0)lo (11200,900,0)world
[14000,2500](14000,500,0)夜(14500,500,0)に(15000,800,0)駆ける"#;
        let tlyric = "[00:10.05] Xin chào thế giới\n[00:14.00] Chạy vào màn đêm";
        assert_eq!(detect_lyric_format(yrc), LyricFormat::Yrc);
        let synced = parse_yrc_full(yrc, Some(tlyric), None);
        assert_eq!(synced.lines.len(), 2);
        assert_eq!(synced.lines[0].text, "Hello world");
        assert_eq!(
            synced.lines[0].secondary.as_deref(),
            Some("Xin chào thế giới")
        );
        assert_eq!(synced.lines[1].secondary.as_deref(), Some("Chạy vào màn đêm"));
        assert_eq!(synced.bubbles[0].text, "Hello");
        assert!((synced.bubbles[0].start_time - 10.0).abs() < 0.01);
        assert!((synced.bubbles[0].end_time - 11.2).abs() < 0.01);
        assert_eq!(synced.bubbles[1].text, "world");
    }

    #[test]
    fn test_krc_word_level_and_language_block() {
        let lang_json =
            r#"{"version":1,"content":[{"language":0,"type":1,"lyricContent":[["Xin ","chào"]]}]}"#;
        let b64 = base64::engine::general_purpose::STANDARD.encode(lang_json);
        let krc = format!(
            "[offset:0]\n[language:{b64}]\n[5000,2000]<0,500,0>Hel<500,500,0>lo <1000,800,0>there"
        );
        assert_eq!(detect_lyric_format(&krc), LyricFormat::Krc);
        let synced = parse_krc_full(&krc);
        assert_eq!(synced.lines.len(), 1);
        assert_eq!(synced.lines[0].text, "Hello there");
        assert_eq!(synced.lines[0].secondary.as_deref(), Some("Xin chào"));
        assert_eq!(synced.bubbles.len(), 2);
        assert!((synced.bubbles[0].start_time - 5.0).abs() < 0.01);
        assert!((synced.bubbles[1].start_time - 6.0).abs() < 0.01);
    }

    #[test]
    fn test_ttml_amll_syllables_and_translation() {
        let ttml = r#"<?xml version="1.0" encoding="utf-8"?>
<tt xmlns="http://www.w3.org/ns/ttml" xmlns:ttm="http://www.w3.org/ns/ttml#metadata">
  <body><div>
    <p begin="00:12.000" end="00:15.500"><span begin="00:12.000" end="00:12.800">Shine</span> <span begin="00:12.900" end="00:14.100">bright &amp; clear</span><span ttm:role="x-bg"><span begin="00:13.200" end="00:14.000">(ooh yeah)</span></span><span ttm:role="x-translation">Tỏa sáng rực rỡ</span></p>
  </div></body>
</tt>"#;
        assert_eq!(detect_lyric_format(ttml), LyricFormat::Ttml);
        let synced = parse_ttml_full(ttml);
        assert_eq!(synced.lines.len(), 1);
        assert_eq!(synced.lines[0].text, "Shine bright & clear");
        assert_eq!(synced.lines[0].secondary.as_deref(), Some("Tỏa sáng rực rỡ"));
        assert!(synced.bubbles.iter().all(|b| !b.text.contains("ooh")));
        assert!(synced.bubbles.len() >= 2);
        assert_eq!(synced.bubbles[0].text, "Shine");
        assert!((synced.bubbles[0].start_time - 12.0).abs() < 0.01);
    }

    #[test]
    fn test_dense_youtube_speech_captions_strictly_monotonic_and_staggered() {
        // Simulates fast spoken YouTube speech (like Jim Rohn ~6 words/sec) where cues
        // have overlapping durations and high word counts — must NEVER overflow or collide!
        let cues = vec![
            YoutubeCaptionCue {
                start_ms: 10_000.0,
                duration_ms: 5_000.0, // rolling ASR duration exceeds next cue start!
                text: "Indifference is one of the seven silent killers of personal success and happiness today"
                    .to_string(),
                segs: vec![],
            },
            YoutubeCaptionCue {
                start_ms: 12_200.0,
                duration_ms: 4_800.0,
                text: "and you must guard your mind against doubt worry and indecision every day"
                    .to_string(),
                segs: vec![
                    YoutubeCaptionSeg { text: "and you must".into(), offset_ms: 0.0 },
                    YoutubeCaptionSeg { text: "guard your mind".into(), offset_ms: 450.0 },
                    YoutubeCaptionSeg { text: "against doubt worry".into(), offset_ms: 950.0 },
                    YoutubeCaptionSeg { text: "and indecision every day".into(), offset_ms: 2800.0 },
                ],
            },
            YoutubeCaptionCue {
                start_ms: 14_300.0,
                duration_ms: 2_500.0,
                text: "because discipline shapes your destiny".to_string(),
                segs: vec![],
            },
        ];

        let synced = parse_youtube_captions_full(&cues);
        assert!(synced.bubbles.len() >= 28);

        for i in 1..synced.bubbles.len() {
            let prev = &synced.bubbles[i - 1];
            let curr = &synced.bubbles[i];
            assert!(
                curr.start_time >= prev.start_time + 0.04,
                "Bubble {} ({}) overlapped bubble {} ({}): {:.3} vs {:.3}",
                i,
                curr.text,
                i - 1,
                prev.text,
                curr.start_time,
                prev.start_time
            );
            assert!(
                (curr.flow_x - prev.flow_x).abs() >= 0.20,
                "Adjacent bubbles {} and {} should stagger horizontally: {:.2} vs {:.2}",
                prev.text,
                curr.text,
                prev.flow_x,
                curr.flow_x
            );
        }
    }

    #[test]
    fn test_long_tts_story_sentence_preserves_full_duration() {
        let cues = vec![
            YoutubeCaptionCue {
                start_ms: 0.0,
                duration_ms: 11_500.0,
                text: "Một câu văn truyện dài nhiều vế có nhịp đọc kéo dài hơn mười giây liên tục không bị nén thời gian".to_string(),
                segs: vec![],
            },
            YoutubeCaptionCue {
                start_ms: 11_800.0,
                duration_ms: 4_000.0,
                text: "Câu tiếp theo bắt đầu sau đó".to_string(),
                segs: vec![],
            },
        ];
        let synced = parse_youtube_captions_full(&cues);
        assert_eq!(synced.lines.len(), 2);
        assert!(
            synced.lines[0].end_time >= 10.5,
            "Long TTS sentence should not be clamped to 6s, got {:.2}s",
            synced.lines[0].end_time
        );
    }

    #[test]
    fn test_yrc_krc_ttml_monotonic_and_karaoke_slice_integrity() {
        // Out-of-order duet lines in TTML: line 2 starts earlier than line 1!
        let duet_ttml = r#"<?xml version="1.0" encoding="utf-8"?>
<tt xmlns="http://www.w3.org/ns/ttml" xmlns:ttm="http://www.w3.org/ns/ttml#metadata">
  <body><div>
    <p begin="00:20.000" end="00:23.000"><span begin="00:20.000" end="00:21.000">Second</span> <span begin="00:21.000" end="00:22.500">line</span></p>
    <p begin="00:10.000" end="00:13.000"><span begin="00:10.000" end="00:11.000">First</span> <span begin="00:11.000" end="00:12.500">line</span></p>
  </div></body>
</tt>"#;
        let synced = parse_ttml_full(duet_ttml);
        assert_eq!(synced.lines.len(), 2);
        assert_eq!(synced.lines[0].text, "First line");
        assert_eq!(synced.lines[1].text, "Second line");

        // Verify strict monotonicity of bubbles AND exact contiguous line slices for KaraokeLine!
        for i in 1..synced.bubbles.len() {
            assert!(synced.bubbles[i].start_time > synced.bubbles[i - 1].start_time);
        }
        let l0_words: Vec<&str> = synced.bubbles[synced.lines[0].word_start_idx..synced.lines[0].word_end_idx]
            .iter()
            .map(|b| b.text.as_str())
            .collect();
        let l1_words: Vec<&str> = synced.bubbles[synced.lines[1].word_start_idx..synced.lines[1].word_end_idx]
            .iter()
            .map(|b| b.text.as_str())
            .collect();
        assert_eq!(l0_words, vec!["First", "line"]);
        assert_eq!(l1_words, vec!["Second", "line"]);
    }

    #[test]
    fn test_ttml_and_krc_language_filtering() {
        // TTML with both Chinese (first!) and Vietnamese translation on English song -> MUST pick Vietnamese!
        let ttml_multi = r#"<?xml version="1.0" encoding="utf-8"?>
<tt xmlns="http://www.w3.org/ns/ttml" xmlns:ttm="http://www.w3.org/ns/ttml#metadata">
  <body><div>
    <p begin="00:05.000" end="00:08.000">
      <span begin="00:05.000" end="00:06.500">Hello</span> <span begin="00:06.500" end="00:08.000">world</span>
      <span ttm:role="x-translation" xml:lang="zh-Hans">你好世界</span>
      <span ttm:role="x-translation" xml:lang="vi">Xin chào thế giới</span>
    </p>
  </div></body>
</tt>"#;
        let s_vi = parse_ttml_full(ttml_multi);
        assert_eq!(s_vi.lines[0].secondary.as_deref(), Some("Xin chào thế giới"));

        // TTML with ONLY unsolicited Chinese translation on Vietnamese song -> MUST drop it!
        let ttml_zh_only = r#"<?xml version="1.0" encoding="utf-8"?>
<tt xmlns="http://www.w3.org/ns/ttml" xmlns:ttm="http://www.w3.org/ns/ttml#metadata">
  <body><div>
    <p begin="00:05.000" end="00:08.000">
      <span begin="00:05.000" end="00:08.000">Nơi này có anh</span>
      <span ttm:role="x-translation" xml:lang="zh-Hans">这里有我</span>
    </p>
  </div></body>
</tt>"#;
        let s_drop = parse_ttml_full(ttml_zh_only);
        assert_eq!(s_drop.lines[0].secondary, None);

        // KRC with Chinese `[language:]` on English track -> MUST drop it!
        let zh_lang_json =
            r#"{"version":1,"content":[{"language":0,"type":1,"lyricContent":[["你好","世界"]]}]}"#;
        let b64 = base64::engine::general_purpose::STANDARD.encode(zh_lang_json);
        let krc = format!("[language:{b64}]\n[5000,2000]<0,500,0>Hello <500,800,0>world");
        let s_krc = parse_krc_full(&krc);
        assert_eq!(s_krc.lines[0].secondary, None);
    }

    #[test]
    fn test_export_warped_lrc_roundtrip() {
        let orig = "[00:10.00] <00:10.00> Đêm <00:11.00> buông\n[00:20.00] <00:20.00> Nhẹ <00:21.00> trôi";
        let synced = parse_lrc_full(orig, 30.0);
        let mut tm = crate::clock::LyricTimeMap::default();
        // Speed Up 1.25x + 12s DJ intro: lyric 10s -> media 20s, lyric 20s -> media 28s
        tm.add_or_update_anchor(20.0, 10.0);
        tm.add_or_update_anchor(28.0, 20.0);

        let exported = export_warped_lrc(&synced.lines, &synced.bubbles, &tm);
        let reparsed = parse_lrc_full(&exported, 40.0);
        assert_eq!(reparsed.lines.len(), 2);
        assert!((reparsed.lines[0].start_time - 20.0).abs() < 0.05);
        assert!((reparsed.lines[1].start_time - 28.0).abs() < 0.05);
    }

    #[test]
    fn test_short_line_before_long_instrumental_not_stretched_to_5_6s() {
        let lrc = "[00:10.00] Em ơi\n[00:35.00] Sau đoạn nhạc dạo dài hai mươi lăm giây";
        let synced = parse_lrc_full(lrc, 50.0);
        assert_eq!(synced.lines.len(), 2);
        let span = synced.lines[0].end_time - synced.lines[0].start_time;
        assert!(
            span <= 2.6,
            "2-word line before 25s break must stay snappy (<=2.6s), got {span:.2}s"
        );
    }
}
