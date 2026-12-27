pub mod amll;
pub mod kugou;
pub mod lrclib;
pub mod netease;
pub mod qqmusic;

use crate::lrc::is_cjk_char;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

pub const BROWSER_USER_AGENT: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProviderConfig {
    pub enable_lrclib: bool,
    pub enable_amll: bool,
    pub enable_netease: bool,
    pub enable_qqmusic: bool,
    pub enable_kugou: bool,
}

impl Default for ProviderConfig {
    fn default() -> Self {
        Self {
            enable_lrclib: true,
            enable_amll: true,
            enable_netease: true,
            enable_qqmusic: true,
            enable_kugou: true,
        }
    }
}

impl ProviderConfig {
    pub fn bitmask(self) -> u8 {
        (u8::from(self.enable_amll))
            | (u8::from(self.enable_lrclib) << 1)
            | (u8::from(self.enable_netease) << 2)
            | (u8::from(self.enable_qqmusic) << 3)
            | (u8::from(self.enable_kugou) << 4)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VersionKind {
    #[default]
    Original,
    /// Uniform speed/pitch shift (Speed Up, Nightcore, Slowed, Reverb, Pitched)
    LinearTempoShift,
    /// Structural remix or alternate arrangement (Remix, Vinahouse, Mashup, Live, Acoustic, Cover, Lofi...)
    StructuralRemix,
}

#[derive(Debug, Clone)]
pub struct SearchPlan {
    /// Clean original-title hypotheses (used for original tracks & reference fallback)
    pub base_hyps: Vec<(String, String)>,
    /// Version-preserving hypotheses (e.g. `"Cắt Đôi Nỗi Sầu Vinahouse Remix"`) tried FIRST for remixes
    pub remix_hyps: Vec<(String, String)>,
    pub query_tags: HashSet<&'static str>,
    pub version_kind: VersionKind,
}

const LINEAR_TEMPO_TAGS: &[&str] = &["speed up", "sped up", "nightcore", "slowed", "reverb", "pitched"];

const UNAMBIGUOUS_PHRASE_TAGS: &[(&str, &str)] = &[
    (" speed up ", "speed up"),
    (" sped up ", "sped up"),
    (" lo fi ", "lofi"),
    (" lofi ver ", "lofi"),
    (" piano version ", "piano version"),
    (" acoustic version ", "acoustic"),
    (" radio edit ", "radio edit"),
    (" extended mix ", "extended"),
    (" club mix ", "remix"),
    (" dj mix ", "remix"),
    (" house mix ", "remix"),
    (" deep house ", "house"),
    (" vina house ", "vinahouse"),
    (" nhac san ", "vinahouse"),
    (" bass boosted ", "bass boosted"),
    (" slowed reverb ", "slowed"),
    (" slowed and reverb ", "slowed"),
    (" live session ", "live"),
    (" live version ", "live"),
    (" live performance ", "live"),
    (" live acoustic ", "live"),
    (" live at ", "live"),
    (" live from ", "live"),
];

const UNAMBIGUOUS_WORD_TAGS: &[(&str, &str)] = &[
    ("remix", "remix"),
    ("vinahouse", "vinahouse"),
    ("mashup", "mashup"),
    ("nonstop", "nonstop"),
    ("nightcore", "nightcore"),
    ("slowed", "slowed"),
    ("reverb", "reverb"),
    ("pitched", "pitched"),
    ("speedup", "speed up"),
    ("spedup", "sped up"),
    ("lofi", "lofi"),
    ("karaoke", "karaoke"),
    ("instrumental", "instrumental"),
    ("acoustic", "acoustic"),
    ("bootleg", "bootleg"),
    ("8d", "8d"),
    ("edm", "edm"),
    ("dj", "dj"),
    ("cukak", "remix"),
    ("orinn", "remix"),
];

/// Tokens that indicate an alternate version ONLY inside brackets `(...)`/`[...]` or after `-`/`|`,
/// preventing false positives on ordinary song titles like "Live Forever", "Discover", "Our House".
const CONTEXTUAL_WORD_TAGS: &[(&str, &str)] = &[
    ("live", "live"),
    ("cover", "cover"),
    ("mix", "remix"),
    ("house", "house"),
    ("club", "club"),
    ("extended", "extended"),
    ("flip", "remix"),
    ("vip", "vip"),
    ("edit", "edit"),
    ("ver", "version"),
    ("version", "version"),
];

pub fn strip_vietnamese_diacritics(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        let mapped = match ch {
            'à' | 'á' | 'ạ' | 'ả' | 'ã' | 'â' | 'ầ' | 'ấ' | 'ậ' | 'ẩ' | 'ẫ' | 'ă' | 'ằ' | 'ắ' | 'ặ' | 'ẳ' | 'ẵ'
            | 'À' | 'Á' | 'Ạ' | 'Ả' | 'Ã' | 'Â' | 'Ầ' | 'Ấ' | 'Ậ' | 'Ẩ' | 'Ẫ' | 'Ă' | 'Ằ' | 'Ắ' | 'Ặ' | 'Ẳ' | 'Ẵ'
            | 'ä' | 'å' | 'Ä' | 'Å' => Some('a'),
            'è' | 'é' | 'ẹ' | 'ẻ' | 'ẽ' | 'ê' | 'ề' | 'ế' | 'ệ' | 'ể' | 'ễ'
            | 'È' | 'É' | 'Ẹ' | 'Ẻ' | 'Ẽ' | 'Ê' | 'Ề' | 'Ế' | 'Ệ' | 'Ể' | 'Ễ'
            | 'ë' | 'Ë' => Some('e'),
            'ì' | 'í' | 'ị' | 'ỉ' | 'ĩ' | 'Ì' | 'Í' | 'Ị' | 'Ỉ' | 'Ĩ' | 'î' | 'ï' | 'Î' | 'Ï' | 'İ' => Some('i'),
            'ò' | 'ó' | 'ọ' | 'ỏ' | 'õ' | 'ô' | 'ồ' | 'ố' | 'ộ' | 'ổ' | 'ỗ' | 'ơ' | 'ờ' | 'ớ' | 'ợ' | 'ở' | 'ỡ'
            | 'Ò' | 'Ó' | 'Ọ' | 'Ỏ' | 'Õ' | 'Ô' | 'Ồ' | 'Ố' | 'Ộ' | 'Ổ' | 'Ỗ' | 'Ơ' | 'Ờ' | 'Ớ' | 'Ợ' | 'Ở' | 'Ỡ'
            | 'ö' | 'ø' | 'Ö' | 'Ø' => Some('o'),
            'ù' | 'ú' | 'ụ' | 'ủ' | 'ũ' | 'ư' | 'ừ' | 'ứ' | 'ự' | 'ử' | 'ữ'
            | 'Ù' | 'Ú' | 'Ụ' | 'Ủ' | 'Ũ' | 'Ư' | 'Ừ' | 'Ứ' | 'Ự' | 'Ử' | 'Ữ'
            | 'û' | 'ü' | 'Û' | 'Ü' => Some('u'),
            'ỳ' | 'ý' | 'ỵ' | 'ỷ' | 'ỹ' | 'Ỳ' | 'Ý' | 'Ỵ' | 'Ỷ' | 'Ỹ' | 'ÿ' | 'Ÿ' => Some('y'),
            'đ' | 'Đ' => Some('d'),
            'ñ' | 'Ñ' => Some('n'),
            'ç' | 'Ç' => Some('c'),
            _ => None,
        };
        if let Some(m) = mapped {
            out.push(m);
        } else {
            for lc in ch.to_lowercase() {
                if lc.is_alphanumeric() || lc.is_whitespace() {
                    out.push(lc);
                } else {
                    out.push(' ');
                }
            }
        }
    }
    out
}

pub fn tokenize(s: &str) -> HashSet<String> {
    let mut tokens = HashSet::new();
    let normalized = strip_vietnamese_diacritics(s);
    for raw_tok in normalized.split_whitespace() {
        if raw_tok.is_empty() {
            continue;
        }
        if raw_tok.chars().any(is_cjk_char) {
            let mut ascii_buf = String::new();
            for ch in raw_tok.chars() {
                if is_cjk_char(ch) {
                    if !ascii_buf.is_empty() {
                        tokens.insert(std::mem::take(&mut ascii_buf));
                    }
                    tokens.insert(ch.to_string());
                } else {
                    ascii_buf.push(ch);
                }
            }
            if !ascii_buf.is_empty() {
                tokens.insert(ascii_buf);
            }
        } else {
            tokens.insert(raw_tok.to_string());
        }
    }
    tokens
}

pub fn token_similarity(a: &str, b: &str) -> f64 {
    let sa = tokenize(a);
    let sb = tokenize(b);
    if sa.is_empty() || sb.is_empty() {
        return 0.0;
    }
    let overlap = sa.intersection(&sb).count() as f64;
    let union = sa.union(&sb).count() as f64;
    if union <= 0.0 {
        return 0.0;
    }
    let jaccard = overlap / union;
    if overlap >= 2.0 {
        let dice = (2.0 * overlap) / ((sa.len() + sb.len()) as f64);
        0.5 * (jaccard + dice)
    } else {
        jaccard
    }
}

fn extract_bracket_segments(s: &str) -> Vec<String> {
    let mut segments = Vec::new();
    let pairs = [('(', ')'), ('[', ']'), ('【', '】'), ('「', '」')];
    for (open, close) in pairs {
        let mut depth = 0usize;
        let mut buf = String::new();
        for ch in s.chars() {
            if ch == open {
                if depth > 0 {
                    buf.push(ch);
                }
                depth += 1;
            } else if ch == close && depth > 0 {
                depth -= 1;
                if depth == 0 {
                    let t = buf.trim();
                    if !t.is_empty() {
                        segments.push(t.to_string());
                    }
                    buf.clear();
                } else {
                    buf.push(ch);
                }
            } else if depth > 0 {
                buf.push(ch);
            }
        }
    }
    segments
}

fn normalized_word_pad(s: &str) -> (Vec<String>, String) {
    let folded = strip_vietnamese_diacritics(s);
    let words: Vec<String> = folded.split_whitespace().map(str::to_string).collect();
    let padded = if words.is_empty() {
        String::new()
    } else {
        format!(" {} ", words.join(" "))
    };
    (words, padded)
}

/// Word-boundary & context-aware version tag detector covering Remix, Vinahouse, EDM,
/// Speed Up, Slowed + Reverb, Nightcore, Mashup, Nonstop, Live, Acoustic, Cover, and Lofi.
pub fn detect_version_tags(s: &str) -> HashSet<&'static str> {
    let mut tags = HashSet::new();
    let (words, padded) = normalized_word_pad(s);
    if words.is_empty() {
        return tags;
    }

    for &(phrase, canonical) in UNAMBIGUOUS_PHRASE_TAGS {
        if padded.contains(phrase) {
            tags.insert(canonical);
        }
    }

    for w in &words {
        for &(tok, canonical) in UNAMBIGUOUS_WORD_TAGS {
            if w == tok {
                tags.insert(canonical);
            }
        }
    }

    // Contextual tags inside `(...)`, `[...]`, `【...】`, `「...」`, or after `|` / `｜` / ` - `
    let mut ctx_parts = extract_bracket_segments(s);
    for sep in [" | ", " ｜ ", " - ", " – ", " — "] {
        if let Some((_, tail)) = s.split_once(sep) {
            ctx_parts.push(tail.to_string());
        }
    }
    for part in ctx_parts {
        let (cwords, _) = normalized_word_pad(&part);
        for w in &cwords {
            for &(tok, canonical) in CONTEXTUAL_WORD_TAGS {
                if w == tok {
                    tags.insert(canonical);
                }
            }
        }
    }

    // Trailing standalone "cover" at the end of an unbracketed title (e.g. "Lạc Trôi Cover")
    if words.len() >= 2 && words.last().is_some_and(|w| w == "cover") {
        tags.insert("cover");
    }

    tags
}

pub fn classify_version_kind(tags: &HashSet<&'static str>) -> VersionKind {
    if tags.is_empty() {
        return VersionKind::Original;
    }
    if tags.iter().all(|t| LINEAR_TEMPO_TAGS.contains(t)) {
        VersionKind::LinearTempoShift
    } else {
        VersionKind::StructuralRemix
    }
}

/// Two-way version tag penalty:
/// - Strongly penalizes candidates carrying unrequested version tags (e.g. Remix when user plays Original).
/// - Moderately penalizes Original candidates when user plays a Remix/SpeedUp/Slowed so a real
///   matching Remix always wins, while still allowing Original lyrics as a labeled reference fallback.
pub fn version_tag_penalty(candidate_text: &str, query_tags: &HashSet<&'static str>) -> f64 {
    let cand_tags = detect_version_tags(candidate_text);
    let mut penalty = 0.0;
    for tag in &cand_tags {
        if !query_tags.contains(tag) {
            penalty += 550.0;
        }
    }
    if !query_tags.is_empty() {
        let mut missing_pen = 0.0f64;
        for tag in query_tags {
            if !cand_tags.contains(tag) {
                missing_pen += 260.0;
            }
        }
        penalty += missing_pen.min(520.0);
    }
    penalty
}

/// Returns `true` when user is playing a Remix / SpeedUp / Slowed / Live version
/// (`!query_tags.is_empty()`), yet `candidate_text` carries none of those version tags
/// (meaning it is the original studio track serving as reference lyrics).
pub fn is_version_mismatch(candidate_text: &str, query_tags: &HashSet<&'static str>) -> bool {
    if query_tags.is_empty() {
        return false;
    }
    let cand_tags = detect_version_tags(candidate_text);
    cand_tags.is_disjoint(query_tags)
}

/// Returns `true` if the lyric text is predominantly CJK (e.g. Chinese/Japanese/Korean)
/// vs Latin/Vietnamese, used to avoid showing unsolicited Chinese translations on Western/Vietnamese songs.
pub fn is_predominantly_cjk(text: &str) -> bool {
    let mut cjk = 0usize;
    let mut alpha = 0usize;
    for ch in text.chars() {
        if is_cjk_char(ch) {
            cjk += 1;
            alpha += 1;
        } else if ch.is_alphabetic() {
            alpha += 1;
        }
    }
    alpha > 0 && cjk * 100 / alpha >= 45
}

/// Picks the most helpful secondary track (`tlyric` vs `romalrc`):
/// - Drops unsolicited CJK-only translations when the primary track is Latin/Vietnamese.
/// - Prefers `romalrc` (romanization) over CJK-only `tlyric` on Japanese/Korean/Chinese tracks.
pub fn choose_secondary_lrc(
    primary_raw: &str,
    tlyric: Option<String>,
    romalrc: Option<String>,
) -> Option<String> {
    let primary_cjk = is_predominantly_cjk(primary_raw);
    let t_is_cjk = tlyric.as_deref().is_some_and(is_predominantly_cjk);

    if primary_cjk {
        if let Some(rm) = romalrc {
            return Some(rm);
        }
        return tlyric;
    }

    // Primary is Latin/Vietnamese: keep non-CJK translation (e.g., Vietnamese/English),
    // skip unsolicited Chinese-only `tlyric` that clutters Western/VN tracks.
    if !t_is_cjk {
        if let Some(tl) = tlyric {
            return Some(tl);
        }
    }
    romalrc
}

fn strip_bracketed_segments(s: &str, open: char, close: char) -> String {
    let mut out = String::with_capacity(s.len());
    let mut depth = 0usize;
    for ch in s.chars() {
        if ch == open {
            depth += 1;
        } else if ch == close && depth > 0 {
            depth -= 1;
            out.push(' ');
        } else if depth == 0 {
            out.push(ch);
        }
    }
    out
}

/// UTF-8-safe ASCII case-insensitive substring search directly on `haystack`'s bytes.
fn find_ascii_case_insensitive(
    haystack: &str,
    needle_ascii_lower: &str,
    require_word_end: bool,
) -> Option<usize> {
    let h = haystack.as_bytes();
    let n = needle_ascii_lower.as_bytes();
    if n.is_empty() || n.len() > h.len() {
        return None;
    }
    for pos in 0..=h.len() - n.len() {
        if h[pos..pos + n.len()]
            .iter()
            .zip(n.iter())
            .all(|(&hb, &nb)| hb.to_ascii_lowercase() == nb)
        {
            if require_word_end {
                let end = pos + n.len();
                if end < h.len() {
                    let next_ch = haystack[end..].chars().next().unwrap_or(' ');
                    if next_ch.is_alphanumeric() {
                        continue;
                    }
                }
            }
            return Some(pos);
        }
    }
    None
}

pub fn clean_single_text(raw: &str) -> String {
    let mut s = strip_bracketed_segments(raw, '[', ']');
    s = strip_bracketed_segments(&s, '【', '】');
    s = strip_bracketed_segments(&s, '「', '」');
    s = strip_bracketed_segments(&s, '(', ')');

    for (noise, word_end) in [
        ("official music video", true),
        ("official video", true),
        ("official audio", true),
        ("official mv", true),
        ("official visualizer", true),
        ("official lyric video", true),
        ("lyric video", true),
        ("lyrics video", true),
        ("full mv", true),
        ("m/v", true),
        (" mv", true),
        (" lyrics", true),
        (" lyric", true),
        (" 4k", true),
        (" hd", true),
        (" hq", true),
    ] {
        while let Some(pos) = find_ascii_case_insensitive(&s, noise, word_end) {
            s.replace_range(pos..pos + noise.len(), " ");
        }
    }

    for ft in [" feat.", " feat ", " ft.", " ft "] {
        if let Some(pos) = find_ascii_case_insensitive(&s, ft, false) {
            s.truncate(pos);
        }
    }

    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn clean_artist_text(raw_artist: &str) -> String {
    let mut artist = raw_artist.trim().to_string();
    for suffix in [
        " - Topic",
        " - topic",
        "VEVO",
        " Official",
        " OFFICIAL",
        " Channel",
        " Music",
    ] {
        if artist.ends_with(suffix) && artist.len() > suffix.len() + 1 {
            artist.truncate(artist.len() - suffix.len());
        }
    }
    for ft in [" feat.", " feat ", " ft.", " ft "] {
        if let Some(pos) = find_ascii_case_insensitive(&artist, ft, false) {
            artist.truncate(pos);
        }
    }
    let cleaned = artist.split_whitespace().collect::<Vec<_>>().join(" ");
    let lower = cleaned.to_lowercase();
    if matches!(
        lower.as_str(),
        "youtube" | "youtube music" | "soundcloud" | "unknown" | "chrome" | "edge" | "spotify"
    ) {
        String::new()
    } else {
        cleaned
    }
}

/// Generates ordered `(title, artist)` query hypotheses handling BOTH Western ("Artist - Title"),
/// Vietnamese YouTube ("Tên Bài - Ca Sĩ"), and pipe ("Tên Bài | Ca Sĩ") formats.
pub fn generate_query_hypotheses(raw_title: &str, raw_artist: &str) -> Vec<(String, String)> {
    let mut hyps: Vec<(String, String)> = Vec::new();
    let mut push_unique = |t: String, a: String| {
        let tt = t.trim().to_string();
        let aa = a.trim().to_string();
        if tt.is_empty() {
            return;
        }
        let key = format!(
            "{}|{}",
            strip_vietnamese_diacritics(&tt),
            strip_vietnamese_diacritics(&aa)
        );
        if !hyps.iter().any(|(et, ea)| {
            format!(
                "{}|{}",
                strip_vietnamese_diacritics(et),
                strip_vietnamese_diacritics(ea)
            ) == key
        }) {
            hyps.push((tt, aa));
        }
    };

    let clean_channel = clean_artist_text(raw_artist);

    let mut pipe_parts = raw_title.split(['|', '｜']);
    let main_part = pipe_parts.next().unwrap_or(raw_title);
    let pipe_tail = pipe_parts.next().map(clean_single_text).unwrap_or_default();

    let cleaned_main = clean_single_text(main_part);

    let mut dash_pair: Option<(String, String)> = None;
    for sep in [" - ", " – ", " — "] {
        if let Some((l, r)) = cleaned_main.split_once(sep) {
            let left = clean_single_text(l);
            let right = clean_single_text(r);
            if !left.is_empty() && !right.is_empty() {
                dash_pair = Some((left, right));
                break;
            }
        }
    }

    if let Some((left, right)) = dash_pair {
        let sim_left = if clean_channel.is_empty() {
            0.0
        } else {
            token_similarity(&clean_channel, &left)
        };
        let sim_right = if clean_channel.is_empty() {
            0.0
        } else {
            token_similarity(&clean_channel, &right)
        };

        if sim_left > sim_right + 0.05 {
            push_unique(right.clone(), left.clone());
            push_unique(left.clone(), right.clone());
        } else {
            push_unique(left.clone(), right.clone());
            push_unique(right.clone(), left.clone());
        }
        push_unique(left, String::new());
        push_unique(right, String::new());
    } else {
        if !clean_channel.is_empty() {
            push_unique(cleaned_main.clone(), clean_channel.clone());
        }
        if !pipe_tail.is_empty() && pipe_tail.split_whitespace().count() <= 4 {
            push_unique(cleaned_main.clone(), pipe_tail);
        }
        push_unique(cleaned_main, String::new());
    }

    drop(push_unique);

    if hyps.is_empty() {
        let fallback = raw_title.trim().to_string();
        if !fallback.is_empty() {
            hyps.push((fallback, clean_channel));
        }
    }

    hyps
}

fn extract_remix_descriptor(raw_title: &str, query_tags: &HashSet<&'static str>) -> Option<String> {
    for seg in extract_bracket_segments(raw_title) {
        let seg_tags = detect_version_tags(&seg);
        if !seg_tags.is_empty() {
            let cleaned = seg
                .split_whitespace()
                .filter(|w| !w.eq_ignore_ascii_case("official") && !w.eq_ignore_ascii_case("audio") && !w.eq_ignore_ascii_case("mv") && !w.eq_ignore_ascii_case("video"))
                .collect::<Vec<_>>()
                .join(" ");
            if !cleaned.is_empty() && cleaned.chars().count() <= 36 {
                return Some(cleaned);
            }
        }
    }
    // Fallback to highest-signal canonical tag
    for preferred in [
        "vinahouse",
        "remix",
        "speed up",
        "sped up",
        "slowed",
        "nightcore",
        "lofi",
        "acoustic",
        "live",
        "cover",
        "mashup",
    ] {
        if query_tags.contains(preferred) {
            return Some(preferred.to_string());
        }
    }
    None
}

/// Builds a complete Remix-aware search plan:
/// - `base_hyps`: clean original-title hypotheses
/// - `remix_hyps`: version-preserving queries tried in parallel when the track is a Remix/SpeedUp/Slowed/Live
pub fn generate_search_plan(raw_title: &str, raw_artist: &str) -> SearchPlan {
    let base_hyps = generate_query_hypotheses(raw_title, raw_artist);
    let query_tags = detect_version_tags(&format!("{raw_title} {raw_artist}"));
    let version_kind = classify_version_kind(&query_tags);
    let mut remix_hyps: Vec<(String, String)> = Vec::new();

    if !query_tags.is_empty() {
        if let Some((base_t, base_a)) = base_hyps.first() {
            if let Some(desc) = extract_remix_descriptor(raw_title, &query_tags) {
                let norm_t = strip_vietnamese_diacritics(base_t);
                let norm_d = strip_vietnamese_diacritics(&desc);
                let combined_t = if norm_t.contains(&norm_d) {
                    base_t.clone()
                } else {
                    format!("{base_t} {desc}")
                };
                remix_hyps.push((combined_t, base_a.clone()));
            }
            if query_tags.contains("remix") {
                let fallback_remix = format!("{base_t} Remix");
                if !remix_hyps.iter().any(|(t, _)| t.eq_ignore_ascii_case(&fallback_remix)) {
                    remix_hyps.push((fallback_remix, base_a.clone()));
                }
            }
        }
    }

    SearchPlan {
        base_hyps,
        remix_hyps,
        query_tags,
        version_kind,
    }
}

pub fn track_signature(title: &str, artist: &str) -> String {
    let hyps = generate_query_hypotheses(title, artist);
    let (t, a) = hyps
        .first()
        .cloned()
        .unwrap_or_else(|| (title.to_string(), artist.to_string()));
    let base = format!(
        "{}|{}",
        strip_vietnamese_diacritics(&a)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" "),
        strip_vietnamese_diacritics(&t)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    );
    let tags = detect_version_tags(&format!("{title} {artist}"));
    if tags.is_empty() {
        base
    } else {
        let mut sorted: Vec<&'static str> = tags.into_iter().collect();
        sorted.sort_unstable();
        format!("{base}|v:{}", sorted.join(","))
    }
}

/// 15-second duration bucket distinguishing original edits (e.g. 3:30) from long MV intros (e.g. 4:45).
pub fn duration_bucket(duration: f64) -> u32 {
    if duration > 5.0 && duration.is_finite() {
        (duration / 15.0).round() as u32
    } else {
        0
    }
}

pub fn track_offset_key(sig: &str, duration: f64) -> String {
    let b = duration_bucket(duration);
    if b > 0 {
        format!("{sig}|d{b}")
    } else {
        sig.to_string()
    }
}

pub fn track_cache_key(sig: &str, duration: f64, pcfg: ProviderConfig) -> String {
    format!("{sig}|d{}|p{:02x}", duration_bucket(duration), pcfg.bitmask())
}
