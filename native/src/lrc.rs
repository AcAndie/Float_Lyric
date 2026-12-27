use serde::{Deserialize, Serialize};

#[derive(Debug, Clone)]
pub struct LaunchSeed {
    pub lane_x: f32,
    pub focal_lift: f32,
    pub drift_speed: f32,
    pub fan_dir: f32,
    pub tilt_deg: f32,
    pub size_weight: f32,
}

#[derive(Debug, Clone)]
pub struct LyricWordBubble {
    pub id: u64,
    pub text: String,
    pub start_time: f64,
    pub end_time: f64,
    #[allow(dead_code)]
    pub line_index: usize,
    pub seed: LaunchSeed,
    /// Used for real-time live caption DOM mode (wall-clock seconds)
    pub spawn_wall_sec: Option<f64>,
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
    let r3 = hash_float(idx * 4.23 + 31.0);

    let golden_phase = (idx * 2.3999632297).sin() as f32;
    let lane_x = (golden_phase * 0.70 + (r1 - 0.5) * 0.26).clamp(-0.82, 0.82);

    LaunchSeed {
        lane_x,
        focal_lift: r2,
        drift_speed: 0.78 + r3 * 0.64,
        fan_dir: lane_x * 0.72 + (r1 - 0.5) * 0.45,
        tilt_deg: (r2 - 0.5) * 6.5,
        size_weight: 0.94 + r3 * 0.18,
    }
}

fn is_cjk_char(c: char) -> bool {
    matches!(
        c as u32,
        0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0xAC00..=0xD7AF
    )
}

/// Splits a lyric or subtitle line into kinetic words.
/// Handles Latin/Vietnamese space-separated text cleanly and chunks CJK strings naturally.
pub fn split_line_into_words(line: &str) -> Vec<String> {
    let cleaned = strip_inline_timestamps(line)
        .replace(['♪', '♫', '•', '\r', '\n', '\t'], " ");
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }

    // Filter out non-lyric YouTube CC sound effects like [Music], (Applause), [Âm nhạc]
    let lower = trimmed.to_lowercase();
    if (trimmed.starts_with('[') && trimmed.ends_with(']'))
        || (trimmed.starts_with('(') && trimmed.ends_with(')'))
    {
        if lower.contains("music")
            || lower.contains("nhạc")
            || lower.contains("nhac")
            || lower.contains("applause")
            || lower.contains("vỗ tay")
            || lower.contains("instrumental")
        {
            return Vec::new();
        }
    }

    let mut out = Vec::new();
    for raw_part in trimmed.split_whitespace() {
        let piece = raw_part
            .trim_matches(|c: char| matches!(c, '"' | '\'' | '“' | '”' | '‘' | '’' | '(' | ')' | '[' | ']'));
        if piece.is_empty() || piece.chars().all(|c| matches!(c, '-' | '–' | '—' | '/')) {
            continue;
        }

        // Chunk long unbroken CJK sequences into crisp 2-char kinetic tokens
        if piece.chars().filter(|&c| is_cjk_char(c)).count() >= 4 {
            let chars: Vec<char> = piece.chars().collect();
            let mut i = 0;
            while i < chars.len() {
                let take = if chars.len() - i == 3 { 3 } else { 2.min(chars.len() - i) };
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

fn parse_mmss(s: &str) -> Option<f64> {
    let (mins_s, rest) = s.split_once(':')?;
    if mins_s.is_empty() || mins_s.len() > 3 || !mins_s.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let (secs_s, frac_s) = match rest.split_once('.') {
        Some((a, b)) => (a, b),
        None => (rest, "0"),
    };
    if secs_s.len() != 2 || !secs_s.chars().all(|c| c.is_ascii_digit()) {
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

fn parse_enhanced_line_words(raw_text: &str, line_end_time: f64, offset_sec: f64) -> Vec<(String, f64, f64)> {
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

        let weights: Vec<f64> = sub_words.iter().map(|w| (w.chars().count() as f64 + 1.0).max(2.0)).collect();
        let total_w: f64 = weights.iter().sum();
        let span = (end - start).max(0.2);
        let mut cursor = start;
        for (w, weight) in sub_words.into_iter().zip(weights) {
            let dur = ((weight / total_w) * span).max(0.12);
            result.push((w, cursor, cursor + dur));
            cursor += dur;
        }
    }
    result
}

/// Parses LRC and Enhanced LRC (`<mm:ss.xx>`) into individual timed kinetic word bubbles.
pub fn parse_lrc_to_bubbles(lrc_text: &str, total_duration_hint: f64) -> Vec<LyricWordBubble> {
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

    // Deduplicate bilingual lines sharing the same timestamp (<50ms) so words never collide
    let mut parsed: Vec<(f64, String)> = Vec::new();
    for item in raw_lines {
        if let Some(prev) = parsed.last() {
            if (item.0 - prev.0).abs() < 0.05 {
                continue;
            }
        }
        parsed.push(item);
    }

    let mut out = Vec::new();
    let mut global_idx: usize = 0;

    for i in 0..parsed.len() {
        let (start, ref text) = parsed[i];
        let raw_gap = if i + 1 < parsed.len() {
            (parsed[i + 1].0 - start).max(0.35)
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

        // 1. Enhanced LRC branch
        let enhanced = parse_enhanced_line_words(text, line_end, offset_sec);
        if !enhanced.is_empty() {
            for (w_text, w_start, w_end) in enhanced {
                out.push(LyricWordBubble {
                    id: (global_idx + 1) as u64,
                    text: w_text,
                    start_time: w_start,
                    end_time: w_end,
                    line_index: i,
                    seed: get_launch_seed(global_idx),
                    spawn_wall_sec: None,
                });
                global_idx += 1;
            }
            continue;
        }

        // 2. Standard LRC branch
        let words = split_line_into_words(text);
        if words.is_empty() {
            continue;
        }
        let weights: Vec<f64> = words
            .iter()
            .map(|w| {
                let pause_bonus = if w.ends_with([',', ';', '.', '!', '?', '—', '–', '，', '。']) {
                    2.4
                } else {
                    0.0
                };
                (w.chars().count() as f64 * 0.85 + 1.5 + pause_bonus).max(2.2)
            })
            .collect();
        let total_w: f64 = weights.iter().sum();

        let mut cursor = start;
        for (w, weight) in words.into_iter().zip(weights) {
            let share = ((weight / total_w) * line_vocal_span).max(0.18);
            out.push(LyricWordBubble {
                id: (global_idx + 1) as u64,
                text: w,
                start_time: cursor,
                end_time: cursor + share,
                line_index: i,
                seed: get_launch_seed(global_idx),
                spawn_wall_sec: None,
            });
            cursor += share;
            global_idx += 1;
        }
    }

    out
}

/// Converts YouTube CC timedtext cues (supporting word-level `tOffsetMs` segments!) into kinetic word bubbles.
pub fn parse_youtube_captions_to_bubbles(cues: &[YoutubeCaptionCue]) -> Vec<LyricWordBubble> {
    let mut sorted: Vec<YoutubeCaptionCue> = cues
        .iter()
        .filter(|c| !c.text.trim().is_empty() && c.start_ms >= 0.0)
        .cloned()
        .collect();
    sorted.sort_by(|a, b| a.start_ms.partial_cmp(&b.start_ms).unwrap_or(std::cmp::Ordering::Equal));

    let mut out = Vec::new();
    let mut global_idx: usize = 0;

    for i in 0..sorted.len() {
        let cue = &sorted[i];
        let cue_start = cue.start_ms / 1000.0;
        let next_start = sorted.get(i + 1).map(|n| n.start_ms / 1000.0);
        let raw_dur = if cue.duration_ms > 100.0 {
            cue.duration_ms / 1000.0
        } else if let Some(ns) = next_start {
            (ns - cue_start).clamp(0.6, 5.2)
        } else {
            3.2
        };
        let bounded_dur = match next_start {
            Some(ns) if ns > cue_start + 0.25 => raw_dur.min((ns - cue_start) * 0.96).clamp(0.4, 6.0),
            _ => raw_dur.clamp(0.4, 6.0),
        };
        let cue_end = cue_start + bounded_dur;

        // If YouTube json3 provides word-level segments with non-zero offsets, use exact word timings!
        let has_word_offsets = cue.segs.len() > 1 && cue.segs.iter().any(|s| s.offset_ms > 20.0);
        if has_word_offsets {
            for s_idx in 0..cue.segs.len() {
                let seg = &cue.segs[s_idx];
                let seg_start = cue_start + (seg.offset_ms.max(0.0) / 1000.0);
                let seg_end = cue
                    .segs
                    .get(s_idx + 1)
                    .map(|n| (cue_start + n.offset_ms / 1000.0).max(seg_start + 0.14))
                    .unwrap_or_else(|| cue_end.max(seg_start + 0.35));

                let sub_words = split_line_into_words(&seg.text);
                if sub_words.is_empty() {
                    continue;
                }
                let step = ((seg_end - seg_start) / sub_words.len() as f64).max(0.14);
                let mut cur = seg_start;
                for w in sub_words {
                    out.push(LyricWordBubble {
                        id: (global_idx + 1) as u64,
                        text: w,
                        start_time: cur,
                        end_time: cur + step,
                        line_index: i,
                        seed: get_launch_seed(global_idx),
                        spawn_wall_sec: None,
                    });
                    cur += step;
                    global_idx += 1;
                }
            }
            continue;
        }

        // Standard cue-level timing -> distribute words naturally across cue duration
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
        for (w, weight) in words.into_iter().zip(weights) {
            let share = ((weight / total_w) * bounded_dur).max(0.16);
            out.push(LyricWordBubble {
                id: (global_idx + 1) as u64,
                text: w,
                start_time: cursor,
                end_time: cursor + share,
                line_index: i,
                seed: get_launch_seed(global_idx),
                spawn_wall_sec: None,
            });
            cursor += share;
            global_idx += 1;
        }
    }

    out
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
pub fn parse_plain_lyrics_to_bubbles(plain_text: &str, duration: f64) -> Vec<LyricWordBubble> {
    let mut all_words: Vec<(String, usize)> = Vec::new();
    for (line_idx, raw_line) in plain_text.lines().enumerate() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || (trimmed.starts_with('[') && trimmed.ends_with(']')) {
            continue;
        }
        for w in split_line_into_words(trimmed) {
            all_words.push((w, line_idx));
        }
    }

    if all_words.is_empty() {
        return Vec::new();
    }

    let safe_dur = if duration > 15.0 { duration } else { 180.0 };
    let intro_pad = (safe_dur * 0.05).min(6.0);
    let outro_pad = (safe_dur * 0.05).min(6.0);
    let active_span = (safe_dur - intro_pad - outro_pad).max(15.0);

    let weights: Vec<f64> = all_words
        .iter()
        .map(|(w, _)| {
            let pause = if w.ends_with([',', ';', '.', '!', '?']) { 2.0 } else { 0.0 };
            (w.chars().count() as f64 + 1.5 + pause).max(2.5)
        })
        .collect();
    let total_w: f64 = weights.iter().sum();

    let mut cursor = intro_pad;
    let mut out = Vec::with_capacity(all_words.len());
    for (idx, ((word, line_idx), weight)) in all_words.into_iter().zip(weights).enumerate() {
        let seg_dur = ((weight / total_w) * active_span).max(0.20);
        out.push(LyricWordBubble {
            id: (idx + 1) as u64,
            text: word,
            start_time: cursor,
            end_time: cursor + seg_dur,
            line_index: line_idx,
            seed: get_launch_seed(idx),
            spawn_wall_sec: None,
        });
        cursor += seg_dur;
    }

    out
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
        let words = parse_lrc_to_bubbles(lrc, 30.0);
        assert_eq!(words.len(), 2);
        assert!((words[0].start_time - 9.5).abs() < 0.01);
        assert!((words[1].start_time - 10.3).abs() < 0.01);
    }

    #[test]
    fn test_youtube_caption_word_segs() {
        let cues = vec![YoutubeCaptionCue {
            start_ms: 12_000.0,
            duration_ms: 2_500.0,
            text: "Xin chào thế giới".to_string(),
            segs: vec![
                YoutubeCaptionSeg { text: "Xin".into(), offset_ms: 0.0 },
                YoutubeCaptionSeg { text: "chào".into(), offset_ms: 450.0 },
                YoutubeCaptionSeg { text: "thế giới".into(), offset_ms: 900.0 },
            ],
        }];
        let words = parse_youtube_captions_to_bubbles(&cues);
        assert_eq!(words.len(), 4);
        assert!((words[1].start_time - 12.45).abs() < 0.01);
    }
}
