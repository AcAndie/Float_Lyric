pub mod amll;
pub mod kugou;
pub mod lrclib;
pub mod metadata;
pub mod netease;
pub mod qqmusic;
pub mod resolver;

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

const LINEAR_TEMPO_TAGS: &[&str] = &["speed up", "nightcore", "slowed", "reverb", "pitched"];
const LINEAR_TEMPO_MODIFIERS: &[&str] = &["version", "edit"];

const UNAMBIGUOUS_PHRASE_TAGS: &[(&str, &str)] = &[
    (" speed up ", "speed up"),
    (" sped up ", "speed up"),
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
    ("spedup", "speed up"),
    ("lofi", "lofi"),
    ("karaoke", "karaoke"),
    ("instrumental", "instrumental"),
    ("acoustic", "acoustic"),
    ("bootleg", "bootleg"),
    ("8d", "8d"),
    ("edm", "edm"),
    ("cukak", "remix"),
    ("orinn", "remix"),
];

/// Tokens that indicate an alternate version ONLY inside brackets `(...)`/`[...]` or after `-`/`|`,
/// preventing false positives on ordinary song titles/artists like "Live Forever", "DJ Snake", "Our House".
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

#[inline]
pub(crate) fn is_definitive_http_miss(status: reqwest::StatusCode) -> bool {
    status == reqwest::StatusCode::NOT_FOUND
}

/// Evidence for a definitive provider miss. A successful search alone is insufficient
/// when a promising candidate still has an unresolved lyric download.
#[derive(Debug)]
pub(super) struct LookupCompletion {
    complete: bool,
}

impl LookupCompletion {
    pub(super) fn new() -> Self { Self { complete: true } }
    pub(super) fn record(&mut self, resolved: bool) { self.complete &= resolved; }
    pub(super) fn is_complete(&self) -> bool { self.complete }
}

pub fn strip_vietnamese_diacritics(s: &str) -> String {
    // Legacy fold: persistent track keys must remain compatible.
    fold_diacritics(s, false)
}

pub(crate) fn is_thai_combining_mark(c: char) -> bool {
    matches!(c as u32, 0x0E31 | 0x0E34..=0x0E3A | 0x0E47..=0x0E4E)
}

fn fold_diacritics(s: &str, multilingual: bool) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        // Drop NFD Unicode combining diacritical marks (e.g. `e` + U+0302 + U+0323 -> `e`, `o` + U+031B -> `o`)
        let code = ch as u32;
        if multilingual && matches!(code,
            0x0591..=0x05BD | 0x05BF | 0x05C1..=0x05C2 | 0x05C4..=0x05C5 | 0x05C7
            | 0x0610..=0x061A | 0x064B..=0x065F | 0x0670
            | 0x06D6..=0x06DC | 0x06DF..=0x06E4 | 0x06E7..=0x06E8 | 0x06EA..=0x06ED
            | 0x08D3..=0x08E1 | 0x08E3..=0x08FF
        ) {
            continue;
        }
        if (0x0300..=0x036F).contains(&code)
            || (0x1AB0..=0x1AFF).contains(&code)
            || (0x1DC0..=0x1DFF).contains(&code)
        {
            continue;
        }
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
                if lc.is_alphanumeric() || lc.is_whitespace() || (multilingual && is_thai_combining_mark(lc)) {
                    out.push(lc);
                } else {
                    out.push(' ');
                }
            }
        }
    }
    out
}

/// Compatibility normalization applies only to lookup text, never to the display string.
/// Windows already supplies Unicode NFKC; keep an ASCII fast path for index scanning.
pub fn normalize_metadata(s: &str) -> String {
    let normalized = normalize_compat(s);
    if normalized.is_ascii() {
        strip_vietnamese_diacritics(&normalized)
    } else {
        // Lowercase first so expanding case mappings (e.g. U+0130) fold consistently.
        fold_diacritics(&normalized.to_lowercase(), true)
    }
}

// Retain punctuation and diacritics for bracket parsing and language detection.
pub(super) fn normalize_compat(s: &str) -> std::borrow::Cow<'_, str> {
    use windows::Win32::Globalization::{NormalizeString, NormalizationKC};
    if s.is_ascii() {
        return std::borrow::Cow::Borrowed(s);
    }
    let utf16: Vec<u16> = s.encode_utf16().collect();
    let capacity = unsafe { NormalizeString(NormalizationKC, &utf16, None) };
    if capacity > 0 {
        let mut buffer = vec![0u16; capacity as usize];
        let mut n = unsafe { NormalizeString(NormalizationKC, &utf16, Some(&mut buffer)) };
        if n < 0 {
            buffer.resize(n.unsigned_abs() as usize, 0);
            n = unsafe { NormalizeString(NormalizationKC, &utf16, Some(&mut buffer)) };
        }
        if n > 0 {
            return std::borrow::Cow::Owned(String::from_utf16_lossy(&buffer[..n as usize]));
        }
    }
    std::borrow::Cow::Borrowed(s)
}

pub fn tokenize(s: &str) -> HashSet<String> {
    tokenize_with(s, normalize_metadata)
}

fn tokenize_with(s: &str, fold: fn(&str) -> String) -> HashSet<String> {
    let mut tokens = HashSet::new();
    let normalized = fold(s);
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
    token_similarity_with(a, b, normalize_metadata)
}

fn token_similarity_with(a: &str, b: &str, fold: fn(&str) -> String) -> f64 {
    let sa = tokenize_with(a, fold);
    let sb = tokenize_with(b, fold);
    if sa.is_empty() || sb.is_empty() {
        return 0.0;
    }
    let overlap = sa.intersection(&sb).count() as f64;
    let union = sa.union(&sb).count() as f64;
    if union <= 0.0 {
        return 0.0;
    }
    let jaccard = overlap / union;
    let dice = (2.0 * overlap) / ((sa.len() + sb.len()) as f64);
    let min_len = sa.len().min(sb.len()) as f64;
    let max_len = sa.len().max(sb.len()) as f64;
    let containment = overlap / min_len;

    if overlap >= 2.0 {
        let base = 0.5 * (jaccard + dice);
        // Safe containment boost when a clean title is fully contained in a slightly longer subtitle
        // (e.g. "Nơi Này Có Anh" inside "Nơi Này Có Anh (Single Version)"), guarded by length ratio
        if containment >= 0.99 && max_len <= min_len * 2.5 {
            base.max(0.55 * dice + 0.45 * containment)
        } else {
            base
        }
    } else {
        jaccard
    }
}

/// Multi-artist-aware similarity (e.g. `"DH, 151 GDucky, Minh"` vs `"GDucky"` or `"DH & GDucky"`).
/// Prevents featured-artist lists from being penalized down to 0.25 Jaccard while keeping unrelated
/// artists (`"Dove Cameron"`) strictly at 0.0!
pub fn artist_similarity(query_artist: &str, cand_artist: &str) -> f64 {
    let base = token_similarity(query_artist, cand_artist);
    if base >= 0.85 || query_artist.trim().is_empty() || cand_artist.trim().is_empty() {
        return base;
    }

    let split_parts = |s: &str| -> Vec<String> {
        let mut parts: Vec<String> = Vec::new();
        for chunk in s.split([',', '&', '、', '/', ';', '+']) {
            for sub in chunk.split(" x ") {
                for sub2 in sub.split(" X ") {
                    let clean = sub2.trim();
                    if clean.chars().count() >= 2 {
                        parts.push(clean.to_string());
                    }
                }
            }
        }
        if parts.is_empty() && !s.trim().is_empty() {
            parts.push(s.trim().to_string());
        }
        parts
    };

    let q_parts = split_parts(query_artist);
    let c_parts = split_parts(cand_artist);
    if q_parts.len() <= 1 && c_parts.len() <= 1 {
        return base;
    }

    let mut matched_count = 0usize;
    let mut best_part_sim = 0.0f64;
    for qp in &q_parts {
        let qt = tokenize(qp);
        if qt.is_empty() {
            continue;
        }
        let mut best_for_q = 0.0f64;
        for cp in &c_parts {
            let ct = tokenize(cp);
            if ct.is_empty() {
                continue;
            }
            let mut s = token_similarity(qp, cp);
            // Also match `"151 GDucky"` vs `"GDucky"` when a non-numeric distinctive token (>=3 chars) matches!
            let shared_distinctive = qt
                .intersection(&ct)
                .any(|tok| tok.chars().count() >= 3 && !tok.chars().all(|ch| ch.is_ascii_digit()));
            if shared_distinctive && s < 0.72 {
                s = 0.72;
            }
            if s > best_for_q {
                best_for_q = s;
            }
        }
        if best_for_q >= 0.70 {
            matched_count += 1;
            if best_for_q > best_part_sim {
                best_part_sim = best_for_q;
            }
        }
    }

    if matched_count >= 2 {
        base.max(0.86)
    } else if matched_count == 1 {
        base.max(best_part_sim.clamp(0.70, 0.78))
    } else {
        base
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
    word_pad_with(s, normalize_metadata)
}

fn word_pad_with(s: &str, fold: fn(&str) -> String) -> (Vec<String>, String) {
    let folded = fold(s);
    let words: Vec<String> = folded.split_whitespace().map(str::to_string).collect();
    let padded = if words.is_empty() {
        String::new()
    } else {
        format!(" {} ", words.join(" "))
    };
    (words, padded)
}

const KNOWN_DJ_ARTISTS: &[&str] = &[
    "dj snake",
    "dj khaled",
    "dj mustard",
    "dj premier",
    "dj shadow",
    "dj tiesto",
    "dj tiësto",
    "dj okawari",
    "dj soda",
    "dj mie",
    "dj jazzy jeff",
    "dj drama",
    "dj fresh",
    "dj cassidy",
    "dj quik",
    "dj paul",
    "dj koo",
];

fn legacy_strip_known_dj_artists(s: &str) -> String {
    let mut out = s.to_string();
    loop {
        let lower = out.to_lowercase();
        let mut found: Option<(usize, usize)> = None;
        for &artist in KNOWN_DJ_ARTISTS {
            if let Some(pos) = lower.find(artist) {
                let end = pos + artist.len();
                let left_ok = pos == 0
                    || !lower[..pos]
                        .chars()
                        .next_back()
                        .is_some_and(char::is_alphanumeric);
                let right_ok = end == lower.len()
                    || !lower[end..]
                        .chars()
                        .next()
                        .is_some_and(char::is_alphanumeric);
                if left_ok && right_ok {
                    found = Some((pos, end));
                    break;
                }
            }
        }
        let Some((pos, end)) = found else {
            break;
        };
        // Only splice cleanly if byte indices lie on valid char boundaries in `out`
        if out.is_char_boundary(pos) && out.is_char_boundary(end) {
            out.replace_range(pos..end, " ");
        } else {
            break;
        }
    }
    out
}

// Operate on the lowercase buffer itself (Unicode case conversion can change byte length).
fn strip_known_dj_artists(s: &str) -> String {
    let mut out = s.to_lowercase();
    for artist in KNOWN_DJ_ARTISTS {
        let mut from = 0;
        while let Some(relative) = out[from..].find(artist) {
            let start = from + relative;
            let end = start + artist.len();
            let left = out[..start].chars().next_back();
            let right = out[end..].chars().next();
            if !left.is_some_and(char::is_alphanumeric) && !right.is_some_and(char::is_alphanumeric) {
                out.replace_range(start..end, " ");
                from = start + 1;
            } else {
                from = end;
            }
        }
    }
    out
}

/// Checks if an unbracketed 2nd dash segment is clearly a version suffix (e.g. `Live`, `Cover`,
/// `Club Mix`, `Acoustic Ver`) rather than a standard Western song title (`Live Forever`, `In Da Club`, `My House`).
fn is_short_version_dash_suffix(seg: &str, fold: fn(&str) -> String) -> bool {
    let (cwords, _) = word_pad_with(seg, fold);
    if cwords.is_empty() || cwords.len() > 3 {
        return false;
    }
    let is_ver_word = |w: &str| -> bool {
        CONTEXTUAL_WORD_TAGS.iter().any(|&(tok, _)| tok == w)
            || UNAMBIGUOUS_WORD_TAGS.iter().any(|&(tok, _)| tok == w)
            || matches!(
                w,
                "acoustic"
                    | "instrumental"
                    | "karaoke"
                    | "radio"
                    | "original"
                    | "official"
                    | "audio"
                    | "video"
                    | "mv"
                    | "session"
                    | "unplugged"
                    | "piano"
                    | "guitar"
                    | "dance"
                    | "bass"
                    | "deep"
                    | "future"
                    | "tech"
                    | "tropical"
                    | "viet"
                    | "vn"
                    | "nhac"
                    | "tre"
                    | "dj"
            )
    };
    let has_ctx_tag = cwords
        .iter()
        .any(|w| CONTEXTUAL_WORD_TAGS.iter().any(|&(tok, _)| tok == w));
    has_ctx_tag && cwords.iter().all(|w| is_ver_word(w))
}

/// Word-boundary & context-aware version tag detector covering Remix, Vinahouse, EDM,
/// Speed Up, Slowed + Reverb, Nightcore, Mashup, Nonstop, Live, Acoustic, Cover, and Lofi.
pub fn detect_version_tags(s: &str) -> HashSet<&'static str> {
    let mut tags = detect_version_tags_with(s, false);
    if let Some((head, _)) = s.split_once(" | ") {
        tags.extend(detect_version_tags_with(head, false));
    }
    tags
}

fn detect_version_tags_with(s: &str, legacy: bool) -> HashSet<&'static str> {
    let mut tags = HashSet::new();
    let fold = if legacy { strip_vietnamese_diacritics } else { normalize_metadata };
    let cleaned_dj = if legacy { legacy_strip_known_dj_artists(s) } else { strip_known_dj_artists(&normalize_compat(s)) };
    let (words, padded) = word_pad_with(&cleaned_dj, fold);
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

    // Contextual tags inside `(...)`, `[...]`, `【...】`, `「...」` (known DJ artists already stripped!)
    let bracket_parts = extract_bracket_segments(&cleaned_dj);
    for part in &bracket_parts {
        let (cwords, _) = word_pad_with(part, fold);
        for w in &cwords {
            if w == "dj" {
                tags.insert("dj");
            }
        }
    }
    let mut ctx_parts = bracket_parts;
    // Pipe suffixes (`Song | Acoustic Live`) remain contextual
    for sep in [" | ", " ｜ "] {
        if let Some((_, tail)) = cleaned_dj.split_once(sep) {
            ctx_parts.push(tail.to_string());
        }
    }
    // Dash suffixes: do NOT treat the 2nd segment of `Artist - Title` (e.g. `Oasis - Live Forever`,
    // `50 Cent - In Da Club`, `Flo Rida - My House`, `P!nk - Cover Me In Sunshine`) as remix context!
    // Only inspect 3rd+ dash segments (`Artist - Title - Acoustic Version`) or pure short version suffixes.
    for sep in [" - ", " – ", " — "] {
        if cleaned_dj.contains(sep) {
            let parts: Vec<&str> = cleaned_dj.split(sep).collect();
            for (idx, part) in parts.iter().enumerate().skip(1) {
                if idx >= 2 || is_short_version_dash_suffix(part, fold) {
                    ctx_parts.push((*part).to_string());
                }
            }
        }
    }
    for part in ctx_parts {
        let (cwords, _) = word_pad_with(&part, fold);
        for (i, w) in cwords.iter().enumerate() {
            if !legacy && w == "mix" && i > 0 && cwords[i - 1] == "original" { continue; }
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

    if !legacy {
        // Generic Version/Ver is not itself an alternate arrangement.
        tags.remove("version");
        if tags.contains("vinahouse") { tags.insert("remix"); }
        if tags.iter().any(|tag| LINEAR_TEMPO_TAGS.contains(tag)) {
            tags.remove("edit");
        }
    }
    tags
}

pub fn classify_version_kind(tags: &HashSet<&'static str>) -> VersionKind {
    if tags.is_empty() {
        return VersionKind::Original;
    }
    let has_linear = tags.iter().any(|t| LINEAR_TEMPO_TAGS.contains(t));
    if has_linear
        && tags
            .iter()
            .all(|t| LINEAR_TEMPO_TAGS.contains(t) || LINEAR_TEMPO_MODIFIERS.contains(t))
    {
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

/// Exact version for catalog metadata; lyric lookup may additionally use a studio reference.
pub(crate) fn version_candidate_compatible(label: &str, requested: &HashSet<&'static str>, allow_studio_reference: bool) -> bool {
    let actual = detect_version_tags(label);
    actual == *requested || (allow_studio_reference && !requested.is_empty() && actual.is_empty())
}

/// Returns `true` when user is playing a Remix / SpeedUp / Slowed / Live version
/// (`!query_tags.is_empty()`), yet `candidate_text` carries none of those version tags
/// (meaning it is the original studio track serving as reference lyrics).
pub fn is_version_mismatch(candidate_text: &str, query_tags: &HashSet<&'static str>) -> bool {
    if query_tags.is_empty() {
        return false;
    }
    let cand_tags = detect_version_tags(candidate_text);
    cand_tags != *query_tags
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
    // LRC metadata (artist/title/credit tags) is not language evidence.
    let lyric_is_cjk = |raw: &str| {
        if crate::lrc::has_lrc_timestamps(raw) {
            is_predominantly_cjk(&metadata::strip_lyric_markup(raw))
        } else {
            is_predominantly_cjk(raw)
        }
    };
    let primary_cjk = lyric_is_cjk(primary_raw);
    let t_is_cjk = tlyric.as_deref().is_some_and(lyric_is_cjk);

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

fn strip_leading_notification_count(raw: &str) -> &str {
    let trimmed = raw.trim_start();
    if let Some(rest) = trimmed.strip_prefix('(') {
        if let Some(close) = rest.find(')') {
            let inside = &rest[..close];
            if !inside.is_empty() && inside.len() <= 4 && inside.bytes().all(|b| b.is_ascii_digit())
            {
                return rest[close + 1..].trim_start();
            }
        }
    }
    trimmed
}

fn strip_hashtags_and_decorative_symbols(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for word in s.split_whitespace() {
        if word.starts_with('#') && word.len() > 1 {
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        for ch in word.chars() {
            // Strip decorative music/fire emojis while keeping all real scripts & punctuation
            let u = ch as u32;
            let is_emoji = (0x1F300..=0x1FAFF).contains(&u)
                || (0x2600..=0x27BF).contains(&u)
                || matches!(ch, '►' | '▶' | '▪' | '▫' | '●' | '•' | '★' | '☆');
            if is_emoji {
                out.push(' ');
            } else {
                out.push(ch);
            }
        }
    }
    out
}

/// Extracts quoted/book-bracketed song titles common in J-Pop/C-Pop/V-Pop uploads:
/// e.g. `YOASOBI「アイドル」 Official MV` -> `("アイドル", "YOASOBI")`,
/// `周杰伦《晴天》MV` -> `("晴天", "周杰伦")`,
/// `Sơn Tùng M-TP "Lạc Trôi"` -> `("Lạc Trôi", "Sơn Tùng M-TP")`.
fn extract_quoted_title_pair(raw: &str, noise: fn(&str) -> bool) -> Option<(String, String)> {
    for (open, close) in [('「', '」'), ('『', '』'), ('《', '》')] {
        if let Some(start) = raw.find(open) {
            let after_open = start + open.len_utf8();
            if let Some(rel_end) = raw[after_open..].find(close) {
                let inner = raw[after_open..after_open + rel_end].trim();
                let before = raw[..start].trim();
                let after = raw[after_open + rel_end + close.len_utf8()..].trim();
                let clean_inner = clean_single_text(inner);
                if clean_inner.chars().count() >= 2 && !noise(&clean_inner)
                {
                    let clean_before = clean_single_text(before);
                    let clean_after = clean_single_text(after);
                    let outer = if !clean_before.is_empty() && !noise(&clean_before) {
                        clean_before
                    } else if !clean_after.is_empty() && !noise(&clean_after) {
                        clean_after
                    } else {
                        String::new()
                    };
                    return Some((clean_inner, outer));
                }
            }
        }
    }
    None
}

/// Extracts non-noise alternate-script segments from inside `(...)` or `[...]`
/// (e.g. `Idol (アイドル)` -> `アイドル`, `Đáp Án Của Bạn (你的答案)` -> `你的答案`).
fn extract_alt_script_brackets(raw: &str, noise: fn(&str) -> bool, legacy: bool) -> Vec<String> {
    let mut out = Vec::new();
    let outer_has_cjk = metadata::has_cjk_or_kana_or_hangul(&strip_bracketed_segments(
        &strip_bracketed_segments(raw, '(', ')'),
        '[',
        ']',
    ));
    for seg in extract_bracket_segments(raw) {
        if seg.chars().count() < 2 || seg.chars().count() > 64 {
            continue;
        }
        if !detect_version_tags_with(&seg, legacy).is_empty() || noise(&seg) {
            continue;
        }
        let seg_has_cjk = metadata::has_cjk_or_kana_or_hangul(&seg);
        if seg_has_cjk && !outer_has_cjk {
            let cleaned = clean_single_text(&seg);
            if !cleaned.is_empty() && !out.contains(&cleaned) {
                out.push(cleaned);
            }
        }
    }
    out
}

pub fn clean_single_text(raw: &str) -> String {
    let trimmed = strip_leading_notification_count(raw);
    let mut s = strip_hashtags_and_decorative_symbols(trimmed);
    s = strip_bracketed_segments(&s, '[', ']');
    s = strip_bracketed_segments(&s, '【', '】');
    s = strip_bracketed_segments(&s, '(', ')');
    // Unwrap CJK/quote title brackets rather than deleting their contents!
    s = s
        .replace(['「', '」', '『', '』', '《', '》', '"', '“', '”'], " ");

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
        (" vietsub", true),
        (" engsub", true),
        (" pinyin", true),
        (" karaoke", true),
        (" 4k", true),
        (" hd", true),
        (" hq", true),
    ] {
        while let Some(pos) = find_ascii_case_insensitive(&s, noise, word_end) {
            s.replace_range(pos..pos + noise.len(), " ");
        }
    }

    // Strip trailing lyric quote subtitles common on V-Pop / Lofi uploads (e.g. `Đạt Long Vinh ~ Anh xin mời em...`)
    if let Some(pos) = s.find(" ~ ") {
        if pos >= 2 {
            s.truncate(pos);
        }
    }

    for ft in [" feat.", " feat ", " ft.", " ft ", " prod.", " prod "] {
        if let Some(pos) = find_ascii_case_insensitive(&s, ft, false) {
            s.truncate(pos);
        }
    }

    let joined = s.split_whitespace().collect::<Vec<_>>().join(" ");
    joined
        .trim_matches(|c: char| matches!(c, '-' | '–' | '—' | '|' | '｜' | '/' | ':' | '·' | ','))
        .trim()
        .to_string()
}

/// Detects generic YouTube lyric/re-upload/compilation channels whose channel name should NOT be
/// treated as the real song artist (e.g. `7clouds`, `Unique Vibes`, `Nhạc Chill`, `Vietsub`).
pub fn is_likely_reup_channel(raw_artist: &str) -> bool {
    let folded = strip_vietnamese_diacritics(raw_artist);
    let norm = folded.split_whitespace().collect::<Vec<_>>().join(" ");
    if norm.is_empty() {
        return true;
    }
    let exact_reup = [
        "youtube",
        "youtube music",
        "soundcloud",
        "unknown",
        "chrome",
        "edge",
        "spotify",
        "7clouds",
        "unique vibes",
        "syrebralvibes",
        "cassiopeia",
        "latin hype",
        "latinhype",
        "vibe music",
        "cloudx music",
        "royal bass",
        "1 9 6 7",
        "1967",
        "lofi girl",
        "chilledcow",
        "the vibe guide",
        "chill tracks",
        "proximity",
        "trap nation",
        "chill nation",
        "nightblue music",
        "mrsuicidesheep",
        "xkitsune",
    ];
    if exact_reup.contains(&norm.as_str()) {
        return true;
    }

    let padded = format!(" {norm} ");
    let reup_phrases = [
        " lyrics ",
        " lyric ",
        " vietsub ",
        " engsub ",
        " nhac tre ",
        " nhac hoa ",
        " nhac trung ",
        " nhac chill ",
        " nhac buon ",
        " nhac hay ",
        " kenh nhac ",
        " loi bai hat ",
        " douyin ",
        " tiktok ",
        " lofi ",
        " chill ",
        " nonstop ",
        " vinahouse ",
        " karaoke ",
        " top music ",
        " vibe ",
        " vibes ",
        "daily music",
        "sub team",
        "musicchannel",
        "ehpmusicchannel",
        "tieng viet",
    ];
    reup_phrases.iter().any(|p| padded.contains(p))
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
    if is_likely_reup_channel(&cleaned) {
        String::new()
    } else {
        cleaned
    }
}

fn obvious_version_suffix(raw: &str) -> bool {
    let (words, _) = normalized_word_pad(raw);
    !words.is_empty() && words.len() <= 6
        && (!detect_version_tags(&format!("({raw})")).is_empty()
            || matches!(words.iter().map(String::as_str).collect::<Vec<_>>().as_slice(), ["original", "mix" | "version"]))
        && words.iter().all(|word| {
            UNAMBIGUOUS_WORD_TAGS.iter().any(|(w, _)| *w == word)
                || CONTEXTUAL_WORD_TAGS.iter().any(|(w, _)| *w == word)
                || matches!(word.as_str(), "speed" | "sped" | "up" | "original" | "official" | "audio" | "video" | "mv" | "session" | "unplugged" | "piano" | "guitar" | "radio" | "dance" | "deep" | "bass" | "dj" | "vina")
        })
}

/// Splits a string on a list of multi-char delimiters, dropping pure-noise chunks (like `Official MV`, `4K`, `Vietsub`).
fn split_meaningful_segments(raw: &str, delimiters: &[&str], noise: fn(&str) -> bool, legacy: bool) -> Vec<String> {
    let mut parts: Vec<String> = vec![raw.to_string()];
    for &delim in delimiters {
        let mut next = Vec::new();
        for p in parts {
            for piece in p.split(delim) {
                next.push(piece.to_string());
            }
        }
        parts = next;
    }
    parts
        .into_iter()
        .enumerate()
        .filter(|(i, p)| legacy || *i == 0 || !obvious_version_suffix(p))
        .map(|(_, p)| clean_single_text(&p))
        .filter(|p| !p.is_empty() && !noise(p))
        .collect()
}

/// Generates ordered `(title, artist)` query hypotheses handling:
/// - Western (`Artist - Title`) & Vietnamese (`Tên Bài - Ca Sĩ`)
/// - Vietnamese MV pipes (`Sơn Tùng M-TP | CHÚNG TA CỦA HIỆN TẠI | OFFICIAL MV`)
/// - Japanese/Chinese book brackets (`YOASOBI「アイドル」`, `周杰伦《晴天》`)
/// - Slash format (`夜に駆ける / YOASOBI`), multi-dash titles, embedded alt-script brackets, and re-up channels!
pub fn generate_query_hypotheses(raw_title: &str, raw_artist: &str) -> Vec<(String, String)> {
    generate_query_hypotheses_with(raw_title, raw_artist, false)
}

fn generate_query_hypotheses_with(raw_title: &str, raw_artist: &str, legacy: bool) -> Vec<(String, String)> {
    let noise = if legacy { metadata::legacy_noise_segment } else { metadata::is_pure_noise_segment };
    let fold = if legacy { strip_vietnamese_diacritics } else { normalize_metadata };
    let similarity = |a: &str, b: &str| token_similarity_with(a, b, fold);
    let mut hyps: Vec<(String, String)> = Vec::new();
    let mut push_unique = |t: String, a: String| {
        let tt = t.trim().to_string();
        let aa = a.trim().to_string();
        if tt.is_empty() || noise(&tt) {
            return;
        }
        let key = format!(
            "{}|{}",
            fold(&tt),
            fold(&aa)
        );
        if !hyps.iter().any(|(et, ea)| {
            format!(
                "{}|{}",
                fold(et),
                fold(ea)
            ) == key
        }) {
            hyps.push((tt, aa));
        }
    };

    let raw_trimmed = strip_leading_notification_count(raw_title);
    let clean_channel = clean_artist_text(raw_artist);
    let alt_script_titles = extract_alt_script_brackets(raw_trimmed, noise, legacy);

    // 1. Japanese / Chinese book-bracket format: `YOASOBI「アイドル」 Official MV` / `周杰伦《晴天》`
    if let Some((quoted_title, outer_artist)) = extract_quoted_title_pair(raw_trimmed, noise) {
        let chosen_artist = if !outer_artist.is_empty() {
            outer_artist
        } else {
            clean_channel.clone()
        };
        push_unique(quoted_title.clone(), chosen_artist);
        push_unique(quoted_title, String::new());
    }

    // 2. Pipe-separated segments (`Artist | TITLE | OFFICIAL MV`, `Title | Artist`,
    //    or bilingual Vietsub pipes like `[Vietsub+Pinyin] Biển, Đảo Và Em - Mã Dã | 马也_Crabbit - 海屿你`)
    let raw_pipe_parts: Vec<&str> = raw_trimmed.split(['|', '｜']).collect();
    let raw_meaningful_pipes: Vec<&str> = raw_pipe_parts
        .iter()
        .copied()
        .enumerate()
        .filter(|(i, p)| legacy || *i == 0 || !obvious_version_suffix(p))
        .map(|(_, p)| p)
        .filter(|p| {
            let c = clean_single_text(p);
            !c.is_empty() && !noise(&c)
        })
        .collect();
    // Strip trailing re-up / Lofi channel collab suffix (`Về Quê Ngoại x Bolero Lofi` -> `Về Quê Ngoại`)
    let strip_reup_collab = |seg: &str| -> String {
        for sep in [" x ", " X "] {
            if let Some((lhs, rhs)) = seg.split_once(sep) {
                let l = lhs.trim();
                let r = rhs.trim();
                let rhs_is_channel = !clean_channel.is_empty()
                    && similarity(&clean_channel, r) >= 0.45;
                if l.chars().count() >= 2 && (rhs_is_channel || is_likely_reup_channel(r)) {
                    return l.to_string();
                }
            }
        }
        seg.to_string()
    };

    let meaningful_pipes: Vec<String> = raw_meaningful_pipes
        .iter()
        .map(|p| strip_reup_collab(&clean_single_text(p)))
        .filter(|p| !p.is_empty() && !noise(p))
        .collect();

    // If a bilingual Vietsub pipe contains a native CJK/Kana/Hangul segment AFTER a Latin/Vietnamese
    // segment (e.g. `Biển, Đảo Và Em - Mã Dã | 马也_Crabbit - 海屿你`), prioritize the native segment FIRST!
    if raw_meaningful_pipes.len() >= 2
        && meaningful_pipes
            .first()
            .is_some_and(|first| !metadata::has_cjk_or_kana_or_hangul(first))
    {
        if let Some(&native_raw) = raw_meaningful_pipes
            .iter()
            .skip(1)
            .find(|p| metadata::has_cjk_or_kana_or_hangul(p))
        {
            let native_dash = split_meaningful_segments(native_raw, &[" - ", " – ", " — "], noise, legacy);
            if native_dash.len() >= 2 {
                // CJK pipe halves are almost universally `Artist - Song` (e.g. `马也_Crabbit - 海屿你`, `阿冗 - 你的答案`)
                let n_left = native_dash[0].clone();
                let n_right = native_dash[1].clone();
                push_unique(n_right.clone(), n_left.clone());
                push_unique(n_left.clone(), n_right.clone());
                push_unique(n_right, String::new());
                push_unique(n_left, String::new());
            } else {
                let n_clean = clean_single_text(native_raw);
                if !n_clean.is_empty() {
                    push_unique(n_clean, String::new());
                }
            }
        }
    }

    let mut handled_pair = false;

    // Check if the FIRST meaningful pipe segment itself has a dash pair (e.g. `Artist - Title | 4K`)
    let mut primary_segment = meaningful_pipes
        .first()
        .cloned()
        .unwrap_or_else(|| clean_single_text(raw_trimmed));

    let dash_parts = split_meaningful_segments(
        raw_meaningful_pipes.first().copied().unwrap_or(raw_trimmed),
        &[" - ", " – ", " — "],
        noise,
        legacy,
    );

    if !legacy && dash_parts.len() == 1 && [" - ", " – ", " — "].iter().any(|d| primary_segment.contains(d)) {
        primary_segment = dash_parts[0].clone();
    }
    if dash_parts.len() >= 2 {
        handled_pair = true;
        let left = dash_parts[0].clone();
        let right = dash_parts[1].clone();
        let sim_left = if clean_channel.is_empty() {
            0.0
        } else {
            similarity(&clean_channel, &left)
        };
        let sim_right = if clean_channel.is_empty() {
            0.0
        } else {
            similarity(&clean_channel, &right)
        };

        if sim_left > sim_right + 0.05 {
            // Left matches channel -> `Artist - Title`
            push_unique(right.clone(), left.clone());
            for alt in &alt_script_titles {
                push_unique(alt.clone(), left.clone());
            }
            push_unique(left.clone(), right.clone());
        } else if sim_right > sim_left + 0.05 {
            // Right matches channel -> `Title - Artist`
            push_unique(left.clone(), right.clone());
            for alt in &alt_script_titles {
                push_unique(alt.clone(), right.clone());
            }
            push_unique(right.clone(), left.clone());
        } else {
            // Channel didn't match either side (e.g. re-up channel `7clouds` / `Nhạc Chill`).
            // Emit BOTH orientations cleanly and let Catalog/Provider scoring verify!
            // Heuristic: if left has CJK/Vietnamese-only markers vs pure ASCII, still keep left-first
            // for Vietnamese default while ensuring right-first is immediately second hypothesis.
            push_unique(left.clone(), right.clone());
            push_unique(right.clone(), left.clone());
            for alt in &alt_script_titles {
                push_unique(alt.clone(), right.clone());
                push_unique(alt.clone(), left.clone());
            }
        }
        push_unique(left, String::new());
        push_unique(right, String::new());
    } else if meaningful_pipes.len() >= 2 {
        // Pipe pair: e.g. `Sơn Tùng M-TP | CHÚNG TA CỦA HIỆN TẠI | OFFICIAL MV` OR `LẦN CUỐI | Ngọt`
        handled_pair = true;
        let left = meaningful_pipes[0].clone();
        let right = meaningful_pipes[1].clone();
        let sim_left = if clean_channel.is_empty() {
            0.0
        } else {
            similarity(&clean_channel, &left)
        };
        let sim_right = if clean_channel.is_empty() {
            0.0
        } else {
            similarity(&clean_channel, &right)
        };

        if sim_left > sim_right + 0.05 {
            // `Artist | SONG TITLE` (extremely common in V-Pop MVs!)
            push_unique(right.clone(), left.clone());
            for alt in &alt_script_titles {
                push_unique(alt.clone(), left.clone());
            }
            push_unique(left.clone(), right.clone());
        } else {
            // `SONG TITLE | Artist` (e.g. `LẦN CUỐI | Ngọt`)
            push_unique(left.clone(), right.clone());
            for alt in &alt_script_titles {
                push_unique(alt.clone(), right.clone());
            }
            push_unique(right.clone(), left.clone());
        }
        push_unique(left, String::new());
        push_unique(right, String::new());
    } else {
        // Check slash format: `夜に駆ける / YOASOBI` or `Artist / Title`
        let slash_parts = split_meaningful_segments(raw_trimmed, &[" / ", " ／ "], noise, legacy);
        if !legacy && slash_parts.len() == 1 && [" / ", " ／ "].iter().any(|d| primary_segment.contains(d)) {
            primary_segment = slash_parts[0].clone();
        }
        if slash_parts.len() >= 2 {
            handled_pair = true;
            let left = slash_parts[0].clone();
            let right = slash_parts[1].clone();
            let sim_left = if clean_channel.is_empty() {
                0.0
            } else {
                similarity(&clean_channel, &left)
            };
            let sim_right = if clean_channel.is_empty() {
                0.0
            } else {
                similarity(&clean_channel, &right)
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
        }
    }

    if !handled_pair {
        for alt in &alt_script_titles {
            if !clean_channel.is_empty() {
                push_unique(alt.clone(), clean_channel.clone());
            }
            push_unique(alt.clone(), String::new());
        }
        if !clean_channel.is_empty() {
            push_unique(primary_segment.clone(), clean_channel.clone());
        }
        push_unique(primary_segment, String::new());
    }

    drop(push_unique);

    if hyps.is_empty() {
        let fallback = raw_trimmed.trim().to_string();
        if !fallback.is_empty() {
            hyps.push((fallback, clean_channel));
        }
    }

    hyps
}

/// Extract a named remixer only from explicit version suffixes.
fn legacy_named_remix_descriptor(raw: &str) -> Option<String> {
    let mut segments = extract_bracket_segments(raw);
    segments.extend(raw.split('|').skip(1).map(|s| s.split(['(', '[']).next().unwrap_or(s).to_string()));
    for segment in segments {
        let (words, _) = word_pad_with(&segment, strip_vietnamese_diacritics);
        if let Some(i) = words.iter().position(|w| w == "remix") {
            let name = &words[..i];
            if (1..=5).contains(&name.len()) && !name.iter().any(|w| matches!(w.as_str(), "official" | "lyrics" | "video" | "audio" | "speed" | "slowed" | "extended" | "original" | "nightcore")) {
                return Some(name.join(" "));
            }
        }
    }
    None
}

/// Style labels are not artist/remixer identities (e.g. Vinahouse Remix / Remix Vinahouse).
pub(crate) fn named_remix_descriptor(raw: &str) -> Option<String> {
    let normalized = normalize_compat(raw);
    let raw = normalized.as_ref();
    // Prefer explicit descriptors in the title before later pipe fields (album,
    // upload credits). A bare title ending in "... Remix" has no name boundary.
    let mut segments = Vec::new();
    for (idx, field) in raw.split('|').enumerate() {
        segments.extend(extract_bracket_segments(field));
        for sep in [" - ", " – ", " — "] {
            segments.extend(field.split(sep).skip(1).map(|s| {
                s.split(['(', '[']).next().unwrap_or(s).to_string()
            }));
        }
        if idx > 0 {
            segments.push(field.split(['(', '[']).next().unwrap_or(field).to_string());
        }
    }
    const NON_NAMES: &[&str] = &["official", "lyrics", "video", "audio", "speed", "slowed", "extended", "original", "nightcore", "vinahouse", "vina", "house", "club", "edm", "dance", "techno", "trance", "dj", "remix", "mix", "version", "edit", "lofi", "acoustic", "up", "sped", "down", "reverb", "pitched", "bass", "boosted", "radio", "instrumental", "karaoke", "live", "cover", "bootleg", "vip"];
    for segment in segments {
        let (words, _) = normalized_word_pad(&segment);
        if let Some(i) = words.iter().position(|w| w == "remix") {
            let name = if words.get(i + 1).is_some_and(|w| w == "by") { &words[i + 2..] } else { &words[..i] };
            if (1..=5).contains(&name.len()) && !name.iter().all(|w| NON_NAMES.contains(&w.as_str()))
                && !name.iter().any(|w| matches!(w.as_str(), "official" | "lyrics" | "video" | "audio")) {
                return Some(name.join(" "));
            }
        }
    }
    None
}

pub(crate) fn matches_named_remix(label: &str, name: &str) -> bool {
    let (words, _) = normalized_word_pad(name);
    !words.is_empty() && named_remix_descriptor(label).is_some_and(|actual| actual == words.join(" "))
}

/// Distinguish an explicit Original request from ordinary untagged metadata.
/// Only use clear version labels, not a standalone word in a song/artist name.
pub(super) fn has_explicit_original_marker(raw: &str) -> bool {
    let normalized = normalize_compat(raw);
    let is_label = |s: &str| {
        matches!(normalized_word_pad(s).0.join(" ").as_str(), "original" | "original mix" | "original version" | "original ver")
    };
    if extract_bracket_segments(&normalized).iter().any(|s| is_label(s)) {
        return true;
    }
    if [" | ", " - ", " – ", " — "].iter().any(|&sep| normalized.split(sep).skip(1).any(is_label)) {
        return true;
    }
    let (_, padded) = normalized_word_pad(&normalized);
    [" original mix ", " original version ", " original ver "].iter().any(|&suffix| padded.ends_with(suffix))
}

pub(crate) fn conflicts_named_remix(label: &str, name: Option<&str>) -> bool {
    name.is_some_and(|name| detect_version_tags(label).contains("remix") && !matches_named_remix(label, name))
}

fn extract_remix_descriptor(raw_title: &str, query_tags: &HashSet<&'static str>) -> Option<String> {
    if let Some(name) = named_remix_descriptor(raw_title) {
        return Some(format!("{name} remix"));
    }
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
    let mut query_tags = detect_version_tags(raw_title);
    query_tags.extend(detect_version_tags(raw_artist));
    let version_kind = classify_version_kind(&query_tags);
    let mut remix_hyps: Vec<(String, String)> = Vec::new();

    if !query_tags.is_empty() {
        if let Some((base_t, base_a)) = base_hyps.first() {
            if let Some(desc) = extract_remix_descriptor(raw_title, &query_tags) {
                let norm_t = normalize_metadata(base_t);
                let norm_d = normalize_metadata(&desc);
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
    signature_with(title, artist, true)
}

/// Automatic lookup identity, separate from the stable user override/config key.
pub(crate) fn lookup_signature(title: &str, artist: &str) -> String {
    signature_with(&normalize_compat(title), &normalize_compat(artist), false)
}

fn signature_with(title: &str, artist: &str, legacy: bool) -> String {
    let fold = if legacy { strip_vietnamese_diacritics } else { normalize_metadata };
    let hyps = generate_query_hypotheses_with(title, artist, legacy);
    let (t, a) = hyps
        .first()
        .cloned()
        .unwrap_or_else(|| (title.to_string(), artist.to_string()));
    let base = format!(
        "{}|{}",
        fold(&a)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" "),
        fold(&t)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    );
    let tags = if legacy { detect_version_tags_with(&format!("{title} {artist}"), true) } else {
        let mut tags = detect_version_tags(title);
        tags.extend(detect_version_tags(artist));
        tags
    };
    if tags.is_empty() {
        if !legacy && (has_explicit_original_marker(title) || has_explicit_original_marker(artist)) {
            format!("{base}|v:original")
        } else {
            base
        }
    } else {
        let mut sorted: Vec<&'static str> = tags.into_iter().collect();
        sorted.sort_unstable();
        let remix = (if legacy { legacy_named_remix_descriptor(title) } else { named_remix_descriptor(title).or_else(|| named_remix_descriptor(artist)) }).map(|n| format!("|mix:{n}")).unwrap_or_default();
        format!("{base}|v:{}{remix}", sorted.join(","))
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
    format!("v4|r4|{sig}|d{}|p{:02x}", duration_bucket(duration), pcfg.bitmask())
}

#[cfg(test)]
mod p0_tests {
    use super::*;

    #[test]
    fn test_pipe_reup_collab_noise_does_not_panic() {
        let hyps = generate_query_hypotheses("Official x Bolero Lofi | Hot x Bolero Lofi", "");
        assert!(hyps.len() <= 5);
        let hyps2 = generate_query_hypotheses("MV x 7clouds | 2026 x 7clouds", "");
        assert!(hyps2.len() <= 5);
    }

    #[test]
    fn test_remix_classifier_bracketed_dj_snake_and_normal_artist_title() {
        // Bracketed famous DJ artists MUST NOT be tagged as Remix
        assert!(detect_version_tags("Lean On (feat. MØ & DJ Snake)").is_empty());
        assert!(detect_version_tags("I'm the One (feat. DJ Khaled, Justin Bieber)").is_empty());
        assert!(detect_version_tags("Wild Thoughts [feat. Rihanna & DJ Khaled]").is_empty());

        // Standard Western `Artist - Title` tracks containing contextual words MUST NOT be tagged as Remix
        assert!(detect_version_tags("Oasis - Live Forever").is_empty());
        assert!(detect_version_tags("50 Cent - In Da Club").is_empty());
        assert!(detect_version_tags("Flo Rida - My House").is_empty());
        assert!(detect_version_tags("P!nk - Cover Me In Sunshine").is_empty());
        assert!(detect_version_tags("Swedish House Mafia - Don't You Worry Child").is_empty());

        // True remixes / live / cover versions MUST still be detected
        assert!(detect_version_tags("Oasis - Live Forever (Live at Knebworth)").contains("live"));
        assert!(detect_version_tags("Lạc Trôi - Sơn Tùng M-TP - Acoustic Version").contains("acoustic"));
        assert!(detect_version_tags("Cắt Đôi Nỗi Sầu (DJ Thai Hoang Remix)").contains("remix"));
        assert!(detect_version_tags("Cắt Đôi Nỗi Sầu (DJ Thai Hoang)").contains("dj"));
    }

    #[test]
    fn test_strip_vietnamese_diacritics_handles_nfd_combining_marks() {
        // NFD decomposed "Việt Nam Trời Đêm"
        let nfd = "Vie\u{0302}\u{0323}t Nam Tro\u{031B}\u{0300}i \u{0110}e\u{0302}m";
        assert_eq!(strip_vietnamese_diacritics(nfd), "viet nam troi dem");
    }
}

#[cfg(test)]
mod stabilization_tests;
