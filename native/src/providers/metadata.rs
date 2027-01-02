//! Song metadata extraction (YouTube description credits, keywords, Content ID),
//! script/language classification, and anti-wrong-language scoring guards.

use crate::lrc::is_cjk_char;
use crate::providers::{clean_artist_text, clean_single_text, normalize_metadata, strip_vietnamese_diacritics, VersionKind};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MusicAttribution {
    #[serde(default)]
    pub track: String,
    #[serde(default)]
    pub artist: String,
    #[serde(default)]
    pub album: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScriptLang {
    #[default]
    MixedOrUnknown,
    Vietnamese,
    EnglishLatin,
    Chinese,
    Japanese,
    Korean,
    Cyrillic,
}

impl ScriptLang {
    pub fn is_cjk_family(self) -> bool {
        matches!(self, Self::Chinese | Self::Japanese | Self::Korean)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderId {
    Amll,
    Lrclib,
    QqMusic,
    Netease,
    Kugou,
}

impl ProviderId {
    pub fn from_str_loose(s: &str) -> Option<Self> {
        let lower = s.trim().to_ascii_lowercase();
        match lower.as_str() {
            "amll" | "amll_ttml" | "ttml" | "apple" | "apple_music" => Some(Self::Amll),
            "lrclib" | "lrclib_exact" | "lrclib_cleaned" | "spotify" => Some(Self::Lrclib),
            "qq" | "qqmusic" | "qq_music" => Some(Self::QqMusic),
            "netease" | "netease_yrc" | "ncm" | "163" => Some(Self::Netease),
            "kugou" | "kugou_krc" => Some(Self::Kugou),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct TrackContext {
    pub video_id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration: f64,
    pub current_position: f64,
    pub description: Option<String>,
    pub keywords: Vec<String>,
    pub music_attribution: Option<MusicAttribution>,
    pub music_attributions: Vec<MusicAttribution>,
    pub video_category: Option<String>,
    pub manual_override: Option<(String, String)>,
}

#[derive(Debug, Clone, Default)]
pub struct ResolvedTrack {
    pub canonical_title: String,
    pub canonical_artist: String,
    pub canonical_album: String,
    pub canonical_duration: Option<f64>,
    pub base_hyps: Vec<(String, String)>,
    pub remix_hyps: Vec<(String, String)>,
    pub requested_remix: Option<String>,
    pub query_tags: HashSet<&'static str>,
    pub version_kind: VersionKind,
    pub expected_lang: ScriptLang,
    /// Exact ISO 639-1 language code when known (e.g. `"fr"`, `"vi"`, `"en"`, `"zh"`, `"ja"`, `"ko"`)
    pub expected_iso_lang: String,
    pub artist_trusted: bool,
    pub resolve_source: String,
    pub provider_priority: Vec<ProviderId>,
}

#[inline]
pub fn is_hiragana_or_katakana(ch: char) -> bool {
    let u = ch as u32;
    (0x3040..=0x30FF).contains(&u) || (0x31F0..=0x31FF).contains(&u) || (0xFF66..=0xFF9F).contains(&u)
}

#[inline]
pub fn is_hangul(ch: char) -> bool {
    let u = ch as u32;
    (0xAC00..=0xD7AF).contains(&u) || (0x1100..=0x11FF).contains(&u) || (0x3130..=0x318F).contains(&u)
}

#[inline]
pub fn is_hanzi(ch: char) -> bool {
    let u = ch as u32;
    (0x4E00..=0x9FFF).contains(&u) || (0x3400..=0x4DBF).contains(&u)
}

#[inline]
pub fn is_cyrillic(ch: char) -> bool {
    let u = ch as u32;
    (0x0400..=0x04FF).contains(&u)
}

#[inline]
pub fn is_vietnamese_diacritic(ch: char) -> bool {
    matches!(
        ch,
        'ă' | 'Ă'
            | 'đ'
            | 'Đ'
            | 'ơ'
            | 'Ơ'
            | 'ư'
            | 'Ư'
            | 'ạ'
            | 'Ạ'
            | 'ả'
            | 'Ả'
            | 'ấ'
            | 'Ấ'
            | 'ầ'
            | 'Ầ'
            | 'ẩ'
            | 'Ẩ'
            | 'ẫ'
            | 'Ẫ'
            | 'ậ'
            | 'Ậ'
            | 'ắ'
            | 'Ắ'
            | 'ằ'
            | 'Ằ'
            | 'ẳ'
            | 'Ẳ'
            | 'ẵ'
            | 'Ẵ'
            | 'ặ'
            | 'Ặ'
            | 'ẹ'
            | 'Ẹ'
            | 'ẻ'
            | 'Ẻ'
            | 'ẽ'
            | 'Ẽ'
            | 'ế'
            | 'Ế'
            | 'ề'
            | 'Ề'
            | 'ể'
            | 'Ể'
            | 'ễ'
            | 'Ễ'
            | 'ệ'
            | 'Ệ'
            | 'ỉ'
            | 'Ỉ'
            | 'ị'
            | 'Ị'
            | 'ọ'
            | 'Ọ'
            | 'ỏ'
            | 'Ỏ'
            | 'ố'
            | 'Ố'
            | 'ồ'
            | 'Ồ'
            | 'ổ'
            | 'Ổ'
            | 'ỗ'
            | 'Ỗ'
            | 'ộ'
            | 'Ộ'
            | 'ớ'
            | 'Ớ'
            | 'ờ'
            | 'Ờ'
            | 'ở'
            | 'Ở'
            | 'ỡ'
            | 'Ỡ'
            | 'ợ'
            | 'Ợ'
            | 'ụ'
            | 'Ụ'
            | 'ủ'
            | 'Ủ'
            | 'ứ'
            | 'Ứ'
            | 'ừ'
            | 'Ừ'
            | 'ử'
            | 'Ử'
            | 'ữ'
            | 'Ữ'
            | 'ự'
            | 'Ự'
            | 'ỳ'
            | 'Ỳ'
            | 'ỵ'
            | 'Ỵ'
            | 'ỷ'
            | 'Ỷ'
            | 'ỹ'
            | 'Ỹ'
    )
}

/// Strips LRC/YRC/KRC/TTML timestamp/tag markup so script analysis examines real primary lyric text only.
pub(super) fn strip_lyric_markup(raw: &str) -> String {
    // Share the exact TTML primary-line extractor with `parse_ttml_full` so `x-translation`,
    // `x-roman`, `x-bg`, and multi-line XML attributes never pollute language detection.
    if raw.contains("<tt") && raw.contains("<p") {
        if let Some(lines) = crate::lrc::extract_ttml_primary_lines(raw) {
            let mut out = String::with_capacity(raw.len().min(2048));
            for line in lines {
                if !out.is_empty() {
                    out.push('\n');
                }
                for ch in line.chars() {
                    if out.len() >= 1800 {
                        return out;
                    }
                    out.push(ch);
                }
            }
            return out;
        }
    }

    let mut out = String::with_capacity(raw.len().min(2048));
    let mut in_sq = false;
    let mut in_ang = false;
    let mut in_paren = false;
    for ch in raw.chars() {
        if out.len() >= 1800 {
            break;
        }
        match ch {
            '\n' | '\r' => {
                // Reset unclosed delimiter flags per line so one stray `(` or `<` never blanks the sample
                in_sq = false;
                in_ang = false;
                in_paren = false;
                out.push('\n');
            }
            '[' => in_sq = true,
            ']' => {
                in_sq = false;
                out.push(' ');
            }
            '<' => in_ang = true,
            '>' => {
                in_ang = false;
                out.push(' ');
            }
            '(' => in_paren = true,
            ')' => {
                in_paren = false;
                out.push(' ');
            }
            _ if !in_sq && !in_ang && !in_paren => out.push(ch),
            _ => {}
        }
    }
    out
}

/// Detects the dominant script/language family of a title or lyric text.
pub fn detect_script_lang(text: &str) -> ScriptLang {
    let cleaned = if text.contains('[') || text.contains('<') {
        strip_lyric_markup(text)
    } else {
        text.to_string()
    };

    let cleaned = super::normalize_compat(&cleaned);

    let mut total_alpha = 0usize;
    let mut kana = 0usize;
    let mut hangul = 0usize;
    let mut hanzi = 0usize;
    let mut cyrillic = 0usize;
    let mut vn_marks = 0usize;
    let mut latin = 0usize;

    for ch in cleaned.chars() {
        if is_hiragana_or_katakana(ch) {
            kana += 1;
            total_alpha += 1;
        } else if is_hangul(ch) {
            hangul += 1;
            total_alpha += 1;
        } else if is_hanzi(ch) {
            hanzi += 1;
            total_alpha += 1;
        } else if is_cyrillic(ch) {
            cyrillic += 1;
            total_alpha += 1;
        } else if ch.is_alphabetic() {
            latin += 1;
            total_alpha += 1;
            if is_vietnamese_diacritic(ch) {
                vn_marks += 1;
            }
        }
    }

    if total_alpha == 0 {
        return ScriptLang::MixedOrUnknown;
    }

    if kana >= 2 || (kana >= 1 && kana + hanzi >= total_alpha / 3) {
        return ScriptLang::Japanese;
    }
    if hangul >= 2 || (hangul >= 1 && hangul * 100 / total_alpha >= 20) {
        return ScriptLang::Korean;
    }
    if hanzi >= 2 && hanzi * 100 / total_alpha >= 25 {
        return ScriptLang::Chinese;
    }
    if cyrillic >= 3 && cyrillic * 100 / total_alpha >= 30 {
        return ScriptLang::Cyrillic;
    }
    if vn_marks >= 1 && latin * 100 / total_alpha >= 45 {
        return ScriptLang::Vietnamese;
    }
    if latin * 100 / total_alpha >= 55 {
        return ScriptLang::EnglishLatin;
    }
    ScriptLang::MixedOrUnknown
}

const TRANSLATED_COVER_MARKERS: &[&str] = &[
    "中文版",
    "国语版",
    "粤语版",
    "中文翻唱",
    "翻唱",
    "填词",
    "日文版",
    "韩文版",
    "英文版",
    "vietnamese ver",
    "vietnamese version",
    "loi viet",
    "cover loi viet",
    "nhac hoa loi viet",
    "vietsub",
    "ban dich",
    "loi dich",
    "english ver",
    "english version",
    "english translation",
    "english cover",
    "eng ver",
    "french ver",
    "french version",
    "spanish ver",
    "spanish version",
    "german ver",
    "japanese ver",
    "chinese ver",
    "korean ver",
];

pub fn normalize_iso_lang(code: &str) -> &'static str {
    let lower = code.trim().to_ascii_lowercase();
    let prefix = lower.split(['-', '_']).next().unwrap_or("");
    match prefix {
        "vi" | "vn" | "vietnamese" => "vi",
        "en" | "english" => "en",
        "fr" | "french" => "fr",
        "es" | "spanish" => "es",
        "de" | "german" => "de",
        "it" | "italian" => "it",
        "pt" | "portuguese" => "pt",
        "zh" | "cmn" | "yue" | "cn" | "chinese" | "mandarin" | "cantonese" => "zh",
        "ja" | "jp" | "japanese" => "ja",
        "ko" | "kr" | "korean" => "ko",
        "ru" | "uk" | "russian" => "ru",
        "th" | "thai" => "th",
        _ => "",
    }
}

/// Lightweight zero-dependency Latin language discriminator (`fr`, `es`, `de`, `en`, `vi`)
/// on lyric bodies (>= 20 words) so an English translation/cover on a French song is caught!
pub fn detect_latin_iso_lang(text: &str) -> Option<&'static str> {
    let cleaned = if text.contains('[') || text.contains('<') {
        strip_lyric_markup(text)
    } else {
        text.to_string()
    };

    let cleaned = super::normalize_compat(&cleaned);

    let mut vn_chars = 0usize;
    let mut fr_diac = 0usize;
    let mut es_diac = 0usize;
    let mut de_diac = 0usize;
    for ch in cleaned.chars() {
        if is_vietnamese_diacritic(ch) {
            vn_chars += 1;
        }
        match ch.to_lowercase().next().unwrap_or(ch) {
            'ç' | 'œ' | 'è' | 'ê' | 'ù' | 'â' | 'î' | 'ô' | 'û' => fr_diac += 1,
            'ñ' | '¡' | '¿' => es_diac += 1,
            'ß' | 'ä' | 'ö' | 'ü' => de_diac += 1,
            _ => {}
        }
    }
    if vn_chars >= 4 {
        return Some("vi");
    }

    const FR_WORDS: &[&str] = &[
        "je", "tu", "il", "elle", "nous", "vous", "ils", "elles", "les", "des", "dans", "pour",
        "avec", "mais", "pas", "suis", "est", "sont", "une", "mon", "ton", "son", "mes", "tes",
        "ses", "cœur", "coeur", "amour", "moi", "toi", "tout", "tous", "sans", "rien", "jamais",
        "toujours", "comme", "quand", "plus", "qui", "que", "sur", "sous", "nuit", "jour", "vie",
        "monde", "yeux", "où", "être", "avoir", "faire", "dire", "voir", "peux", "veux", "fait",
        "dit", "et", "au", "aux", "du", "ce", "cette", "ces", "ne", "se", "un", "ma", "ta", "sa",
        "lui", "leur", "leurs", "aussi", "encore", "peu", "bien", "très", "où",
    ];
    const ES_WORDS: &[&str] = &[
        "el", "los", "las", "que", "por", "para", "con", "una", "pero", "como", "todo", "todos",
        "soy", "eres", "estoy", "estas", "estás", "corazón", "corazon", "amor", "sin", "más",
        "mas", "mi", "mis", "tus", "sus", "yo", "tú", "él", "ella", "nosotros", "cuando", "donde",
        "dónde", "nunca", "siempre", "vida", "noche", "día", "dia", "mundo", "ojos", "quiero",
        "puedo", "tengo", "hay", "del", "al", "muy", "solo", "sólo", "nada", "algo", "porque",
        "también", "tambien", "te", "ti", "lo", "le", "les", "un", "unos", "unas", "ya",
    ];
    const DE_WORDS: &[&str] = &[
        "ich", "du", "und", "die", "der", "das", "nicht", "ein", "eine", "einen", "einem",
        "einer", "mit", "für", "fuer", "auf", "ist", "bin", "bist", "sind", "wir", "ihr", "sie",
        "dein", "deine", "mein", "meine", "sein", "seine", "auch", "aber", "noch", "nur", "wie",
        "wenn", "dann", "dich", "mich", "mir", "dir", "uns", "euch", "hier", "doch", "schon",
        "alles", "nichts", "liebe", "nacht", "herz", "welt", "leben", "aus", "bei", "nach", "von",
    ];
    const EN_WORDS: &[&str] = &[
        "the", "and", "you", "that", "with", "for", "this", "have", "from", "your", "they",
        "what", "when", "where", "which", "there", "their", "would", "could", "should", "about",
        "into", "just", "like", "know", "will", "been", "were", "was", "are", "not", "but", "all",
        "out", "can", "one", "our", "she", "her", "his", "him", "who", "why", "how", "now", "then",
        "than", "here", "only", "never", "always", "love", "night", "heart", "life", "world",
        "time", "away", "back", "down", "feel", "want", "need", "make", "take", "come", "give",
        "tell", "eyes", "mind", "soul", "gonna", "wanna", "gotta", "yeah", "baby", "i'm", "don't",
        "can't", "won't", "you're", "we're", "it's", "that's", "didn't", "ain't", "i'll", "i've",
        "you'll", "you've", "isn't", "aren't", "wasn't", "my", "we", "it",
    ];

    let mut total_words = 0usize;
    let mut fr = fr_diac.min(6) * 2;
    let mut es = es_diac.min(6) * 2;
    let mut de = de_diac.min(6) * 2;
    let mut en = 0usize;

    let mut cur = String::new();
    let flush_word = |w: &str,
                      total_words: &mut usize,
                      fr: &mut usize,
                      es: &mut usize,
                      de: &mut usize,
                      en: &mut usize| {
        if w.is_empty() {
            return;
        }
        let trimmed = w.trim_matches('\'');
        if trimmed.is_empty() {
            return;
        }
        *total_words += 1;
        if let Some((prefix, rest)) = trimmed.split_once('\'') {
            if matches!(prefix, "j" | "c" | "d" | "l" | "n" | "qu" | "s" | "m" | "t")
                && !rest.is_empty()
                && rest != "t"
                && rest != "s"
                && rest != "m"
                && rest != "re"
                && rest != "ve"
                && rest != "ll"
                && rest != "d"
            {
                *fr += 2;
                if FR_WORDS.contains(&rest) {
                    *fr += 1;
                }
                return;
            }
        }
        if EN_WORDS.contains(&trimmed) {
            *en += if trimmed.contains('\'') { 2 } else { 1 };
        }
        if FR_WORDS.contains(&trimmed) {
            *fr += 1;
        }
        if ES_WORDS.contains(&trimmed) {
            *es += 1;
        }
        if DE_WORDS.contains(&trimmed) {
            *de += 1;
        }
    };

    for ch in cleaned.chars() {
        if ch.is_alphabetic() {
            for lc in ch.to_lowercase() {
                cur.push(lc);
            }
        } else if ch == '\'' || ch == '’' {
            cur.push('\'');
        } else if !cur.is_empty() {
            flush_word(&cur, &mut total_words, &mut fr, &mut es, &mut de, &mut en);
            cur.clear();
        }
    }
    if !cur.is_empty() {
        flush_word(&cur, &mut total_words, &mut fr, &mut es, &mut de, &mut en);
    }

    if total_words < 20 {
        return None;
    }

    let mut scores = [("fr", fr), ("es", es), ("de", de), ("en", en)];
    scores.sort_by_key(|a| std::cmp::Reverse(a.1));
    let (best_iso, best_score) = scores[0];
    let second_score = scores[1].1;

    if best_score >= 6
        && best_score * 100 >= total_words * 16
        && best_score * 100 >= second_score * 145
    {
        Some(best_iso)
    } else {
        None
    }
}

/// Infers a local ISO 639-1 language hint even when AI is disabled (e.g. `vi`, `zh`, `ja`, `ko`, `ru`, `fr`, `es`, `de`).
pub fn infer_local_iso_lang(title_or_ctx: &str, script: ScriptLang) -> String {
    match script {
        ScriptLang::Vietnamese => "vi".to_string(),
        ScriptLang::Chinese => "zh".to_string(),
        ScriptLang::Japanese => "ja".to_string(),
        ScriptLang::Korean => "ko".to_string(),
        ScriptLang::Cyrillic => "ru".to_string(),
        ScriptLang::EnglishLatin => {
            if let Some(iso) = detect_latin_iso_lang(title_or_ctx) {
                return iso.to_string();
            }
            let lower = title_or_ctx.to_lowercase();
            let has_pt_tilde = lower.contains('ã') || lower.contains('õ');
            if !has_pt_tilde
                && lower
                    .chars()
                    .any(|c| matches!(c, 'ç' | 'œ' | 'è' | 'ê' | 'ù'))
            {
                return "fr".to_string();
            }
            if lower.chars().any(|c| matches!(c, 'ñ' | '¡' | '¿')) {
                return "es".to_string();
            }
            if lower.contains('ß') {
                return "de".to_string();
            }
            String::new()
        }
        ScriptLang::MixedOrUnknown => String::new(),
    }
}

fn strip_line_timing_tags(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '[' {
            if let Some(rel) = chars[i + 1..].iter().position(|&c| c == ']') {
                i += rel + 2;
                out.push(' ');
                continue;
            }
        } else if ch == '<' {
            if let Some(rel) = chars[i + 1..].iter().position(|&c| c == '>') {
                i += rel + 2;
                out.push(' ');
                continue;
            }
        } else if ch == '(' {
            // Strip YRC word-timing tuples like `(1200,350,0)` while keeping real lyric text `(yeah)`
            if let Some(rel) = chars[i + 1..].iter().position(|&c| c == ')') {
                let inner = &chars[i + 1..i + 1 + rel];
                if !inner.is_empty()
                    && inner.iter().all(|c| c.is_ascii_digit() || *c == ',')
                    && inner.contains(&',')
                {
                    i += rel + 2;
                    continue;
                }
            }
        }
        out.push(ch);
        i += 1;
    }
    out
}

pub(crate) fn is_credit_or_meta_line(trimmed: &str) -> bool {
    let low = trimmed.to_lowercase();
    let prefixes = [
        "作词", "作曲", "编曲", "制作人", "混音", "录音", "监制", "出品", "发行", "和声", "吉他",
        "母带", "词：", "曲：", "词:", "曲:", "lyricist:", "composer:", "arranger:", "producer:",
        "written by", "composed by",
    ];
    prefixes.iter().any(|p| low.starts_with(p))
}

/// Counts meaningful non-empty, non-credit lyric lines across LRC, YRC, KRC, TTML, and Plain formats.
pub fn count_meaningful_lyric_lines(raw: &str) -> usize {
    let trimmed_raw = raw.trim_start_matches('\u{feff}').trim();
    if trimmed_raw.is_empty() {
        return 0;
    }

    if trimmed_raw.contains("<tt") && trimmed_raw.contains("<p") {
        if let Some(lines) = crate::lrc::extract_ttml_primary_lines(trimmed_raw) {
            return lines
                .into_iter()
                .filter(|t| {
                    let alpha_count = t
                        .chars()
                        .filter(|c| {
                            c.is_alphanumeric()
                                || is_cjk_char(*c)
                                || is_hangul(*c)
                                || is_hiragana_or_katakana(*c)
                        })
                        .count();
                    alpha_count >= 2 && !is_credit_or_meta_line(t)
                })
                .count();
        }
    }

    let mut count = 0usize;
    for raw_line in trimmed_raw.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        // Skip NetEase YRC JSON credit/metadata header lines (`{"t":0,"c":[...]}`)
        if trimmed.starts_with('{') && trimmed.ends_with('}') {
            continue;
        }
        // Skip ID-tag metadata lines like `[ti:Song]`, `[ar:Artist]`, `[by:Uploader]`
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            let inner = &trimmed[1..trimmed.len() - 1];
            if inner
                .split_once(':')
                .is_some_and(|(k, _)| k.chars().all(|c| c.is_ascii_alphabetic()))
            {
                continue;
            }
        }
        let text = strip_line_timing_tags(trimmed);
        let clean = text
            .trim()
            .trim_matches(|c: char| matches!(c, '♪' | '♫' | '~' | '-' | '—' | '.' | '·' | ' '));
        if clean.is_empty() || is_credit_or_meta_line(clean) {
            continue;
        }
        let alpha_count = clean
            .chars()
            .filter(|c| {
                c.is_alphanumeric()
                    || is_cjk_char(*c)
                    || is_hangul(*c)
                    || is_hiragana_or_katakana(*c)
            })
            .count();
        if alpha_count >= 2 {
            count += 1;
        }
    }
    count
}

fn estimate_lyric_span_secs(raw: &str) -> Option<f64> {
    if raw.contains("<tt") && raw.contains("<p") {
        return crate::providers::amll::estimate_ttml_duration(raw);
    }
    let mut max_sec = 0.0f64;
    for line in raw.lines() {
        let mut s = line.trim();
        while let Some(open) = s.find('[') {
            let after = &s[open + 1..];
            let Some(close) = after.find(']') else {
                break;
            };
            let tag = &after[..close];
            if let Some((mm, ss)) = tag.split_once(':') {
                if let (Ok(m), Ok(sec)) = (mm.trim().parse::<f64>(), ss.trim().parse::<f64>()) {
                    let t = m * 60.0 + sec;
                    if t.is_finite() && t > max_sec && t < 7200.0 {
                        max_sec = t;
                    }
                }
            } else if let Some((ms_str, dur_str)) = tag.split_once(',') {
                if let (Ok(ms), Ok(dur)) =
                    (ms_str.trim().parse::<f64>(), dur_str.trim().parse::<f64>())
                {
                    let t = (ms + dur.max(0.0)) / 1000.0;
                    if t.is_finite() && t > max_sec && t < 7200.0 {
                        max_sec = t;
                    }
                }
            }
            s = &after[close + 1..];
        }
    }
    if max_sec > 1.0 {
        Some(max_sec)
    } else {
        None
    }
}

/// Rejects instrumental placeholder LRCs (`纯音乐，请欣赏`, `暂无歌词`, `Instrumental`, `No lyrics`)
/// and severely truncated stub LRCs (< 4 meaningful lines on songs > 60s).
pub fn is_placeholder_or_stub_lrc(raw: &str, target_duration: Option<f64>) -> bool {
    let lines = count_meaningful_lyric_lines(raw);
    if lines == 0 {
        return true;
    }

    if lines <= 5 {
        let stripped = strip_lyric_markup(raw).to_lowercase();
        let folded = normalize_metadata(&stripped);
        const PLACEHOLDERS: &[&str] = &[
            "纯音乐",
            "请欣赏",
            "暂无歌词",
            "没有填词",
            "此歌曲为没有填词",
            "无歌词",
            "instrumental",
            "no lyrics",
            "lyrics not available",
            "lyrics unavailable",
            "music only",
            "nhac khong loi",
        ];
        if PLACEHOLDERS
            .iter()
            .any(|p| stripped.contains(p) || folded.contains(p))
        {
            return true;
        }
    }

    if target_duration.is_some_and(|d| d > 60.0) {
        if lines < 4 {
            return true;
        }
    } else if lines < 2 {
        return true;
    }

    false
}

/// Scores lyric completeness so full 30-60 line synced lyrics decisively beat 5-line snippets
/// or 30-second preview clips when multiple providers match the same track.
pub fn lyric_completeness_adjustment(raw: &str, target_duration: Option<f64>) -> f64 {
    let lines = count_meaningful_lyric_lines(raw);
    let span = estimate_lyric_span_secs(raw);

    if let Some(d) = target_duration {
        if d > 150.0 {
            let mut adj = if lines < 10 {
                -220.0
            } else if lines < 16 {
                -90.0
            } else if lines >= 24 {
                45.0
            } else {
                0.0
            };
            if let Some(s) = span {
                if s < d * 0.45 {
                    adj -= 140.0;
                }
            }
            return adj;
        } else if d > 60.0 {
            return if lines < 8 {
                -120.0
            } else if lines >= 16 {
                30.0
            } else {
                0.0
            };
        }
    }

    if lines >= 20 {
        30.0
    } else {
        0.0
    }
}

fn has_unrequested_translation_marker(cand_title: &str, query_tags: &HashSet<&'static str>) -> bool {
    if query_tags.contains("cover") {
        return false;
    }
    let lower = cand_title.to_lowercase();
    let folded = normalize_metadata(cand_title);
    TRANSLATED_COVER_MARKERS
        .iter()
        .any(|m| lower.contains(m) || folded.contains(m))
}

/// Computes a penalty (or huge rejection penalty >= 800) when a candidate's lyric body or title
/// clearly violates the expected song language/script (fixes "sai ngôn ngữ" across providers,
/// including English translations/covers on French/Spanish/German tracks!).
pub fn lyric_language_penalty(
    lyric_body: &str,
    cand_title: &str,
    expected: ScriptLang,
    expected_iso_lang: &str,
    query_tags: &HashSet<&'static str>,
) -> f64 {
    let mut pen = 0.0;
    if has_unrequested_translation_marker(cand_title, query_tags) {
        pen += 520.0;
    }

    let body_lang = detect_script_lang(lyric_body);
    let exp_iso = normalize_iso_lang(expected_iso_lang);

    // Discriminate Latin languages (e.g. French song receiving an English cover/translation!)
    if matches!(exp_iso, "fr" | "es" | "de" | "en")
        && (body_lang == ScriptLang::EnglishLatin || body_lang == ScriptLang::MixedOrUnknown)
    {
        if let Some(detected_iso) = detect_latin_iso_lang(lyric_body) {
            if detected_iso != exp_iso {
                pen += 480.0;
            }
        }
    }

    if expected == ScriptLang::MixedOrUnknown {
        return pen;
    }

    if body_lang == ScriptLang::MixedOrUnknown || body_lang == expected {
        return pen;
    }

    match (expected, body_lang) {
        // Vietnamese track must NEVER return CJK or Cyrillic lyrics; English-only is also wrong
        (ScriptLang::Vietnamese, ScriptLang::Chinese | ScriptLang::Japanese | ScriptLang::Korean | ScriptLang::Cyrillic) => {
            pen += 900.0;
        }
        (ScriptLang::Vietnamese, ScriptLang::EnglishLatin) => {
            pen += 520.0;
        }
        // English/Western Latin track must NEVER return predominantly CJK / Cyrillic lyrics
        (ScriptLang::EnglishLatin, ScriptLang::Chinese | ScriptLang::Japanese | ScriptLang::Korean | ScriptLang::Cyrillic) => {
            pen += 880.0;
        }
        (ScriptLang::EnglishLatin, ScriptLang::Vietnamese) => {
            // Only penalize Vietnamese lyrics when the song was EXPLICITLY identified as a Western
            // language (e.g. AI or diacritics confirmed "en"/"fr"/"es"/"de"). When `exp_iso` is empty,
            // an ASCII title like "Breakfast", "Simple Love", "Waiting For You", or unaccented V-Pop
            // can genuinely have Vietnamese lyrics!
            if matches!(exp_iso, "en" | "fr" | "es" | "de" | "it" | "pt") {
                pen += 480.0;
            }
        }
        // CJK tracks: reject Cyrillic or Vietnamese cover when original is Chinese/Japanese/Korean
        (ScriptLang::Chinese, ScriptLang::Vietnamese | ScriptLang::Cyrillic | ScriptLang::Korean) => {
            pen += 680.0;
        }
        (ScriptLang::Chinese, ScriptLang::EnglishLatin) => {
            pen += 460.0;
        }
        (ScriptLang::Japanese, ScriptLang::Chinese | ScriptLang::Korean | ScriptLang::Vietnamese | ScriptLang::Cyrillic) => {
            pen += 620.0;
        }
        (ScriptLang::Japanese, ScriptLang::EnglishLatin) => {
            pen += 360.0;
        }
        (ScriptLang::Korean, ScriptLang::Chinese | ScriptLang::Japanese | ScriptLang::Vietnamese | ScriptLang::Cyrillic) => {
            pen += 620.0;
        }
        (ScriptLang::Korean, ScriptLang::EnglishLatin) => {
            pen += 280.0; // K-Pop often has mixed English/Korean lines
        }
        (ScriptLang::Cyrillic, ScriptLang::Chinese | ScriptLang::Japanese | ScriptLang::Korean | ScriptLang::Vietnamese) => {
            pen += 820.0;
        }
        _ => {}
    }

    pen
}

/// Default smart provider ordering by script/language family (used when AI doesn't specify one).
pub fn default_provider_priority_for_lang(
    lang: ScriptLang,
    version: VersionKind,
) -> Vec<ProviderId> {
    if version != VersionKind::Original && lang == ScriptLang::Vietnamese {
        return vec![
            ProviderId::QqMusic,
            ProviderId::Netease,
            ProviderId::Lrclib,
            ProviderId::Kugou,
            ProviderId::Amll,
        ];
    }
    match lang {
        ScriptLang::Chinese => vec![
            ProviderId::Netease,
            ProviderId::QqMusic,
            ProviderId::Kugou,
            ProviderId::Amll,
            ProviderId::Lrclib,
        ],
        ScriptLang::Japanese => vec![
            ProviderId::Amll,
            ProviderId::Netease,
            ProviderId::Lrclib,
            ProviderId::QqMusic,
            ProviderId::Kugou,
        ],
        ScriptLang::Korean => vec![
            ProviderId::Amll,
            ProviderId::Lrclib,
            ProviderId::Netease,
            ProviderId::QqMusic,
            ProviderId::Kugou,
        ],
        ScriptLang::EnglishLatin | ScriptLang::Cyrillic => vec![
            ProviderId::Amll,
            ProviderId::Lrclib,
            ProviderId::QqMusic,
            ProviderId::Netease,
            ProviderId::Kugou,
        ],
        ScriptLang::Vietnamese => vec![
            ProviderId::Lrclib,
            ProviderId::Amll,
            ProviderId::QqMusic,
            ProviderId::Netease,
            ProviderId::Kugou,
        ],
        ScriptLang::MixedOrUnknown => vec![
            ProviderId::Amll,
            ProviderId::Lrclib,
            ProviderId::QqMusic,
            ProviderId::Netease,
            ProviderId::Kugou,
        ],
    }
}

/// Checks if a string contains at least one CJK / Kana / Hangul character.
pub fn has_cjk_or_kana_or_hangul(s: &str) -> bool {
    s.chars()
        .any(|c| is_cjk_char(c) || is_hiragana_or_katakana(c) || is_hangul(c))
}

/// Splits bilingual titles like `"Đáp Án Của Bạn (你的答案)"`, `"你的答案 / Đáp Án Của Bạn"`,
/// or `"Idol (アイドル)"` into ordered script-pure variants (native CJK/Kana/Hangul FIRST!).
pub fn split_bilingual_pair(raw: &str) -> Vec<String> {
    let mut native_parts: Vec<String> = Vec::new();
    let mut latin_parts: Vec<String> = Vec::new();
    let mut push = |seg: &str| {
        let cleaned = clean_single_text(seg);
        let t = cleaned.trim();
        if t.chars().count() < 2 {
            return;
        }
        if has_cjk_or_kana_or_hangul(t) {
            if !native_parts.iter().any(|x| x.eq_ignore_ascii_case(t)) {
                native_parts.push(t.to_string());
            }
        } else if !latin_parts.iter().any(|x| x.eq_ignore_ascii_case(t)) {
            latin_parts.push(t.to_string());
        }
    };

    // Extract inner bracketed segments if they carry an alternate script
    for (open, close) in [('(', ')'), ('[', ']'), ('「', '」'), ('『', '』'), ('《', '》'), ('【', '】')] {
        let mut depth = 0usize;
        let mut buf = String::new();
        for ch in raw.chars() {
            if ch == open {
                if depth > 0 {
                    buf.push(ch);
                }
                depth += 1;
            } else if ch == close && depth > 0 {
                depth -= 1;
                if depth == 0 {
                    let seg = buf.trim();
                    if seg.chars().count() >= 2 && !is_pure_noise_segment(seg) {
                        push(seg);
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

    // Split outer text on `/` or ` - ` when mixing CJK & Latin
    let outer = clean_single_text(raw);
    if has_cjk_or_kana_or_hangul(&outer) && outer.chars().any(|c| c.is_ascii_alphabetic()) {
        for piece in outer.split(['/', '｜', '|']) {
            push(piece);
        }
    }
    push(&outer);

    let mut out = native_parts;
    out.extend(latin_parts);
    out
}

// Historical policy: only used to derive pre-existing manual override/config identities.
pub(super) fn legacy_noise_segment(seg: &str) -> bool {
    let folded = strip_vietnamese_diacritics(seg);
    let words: Vec<&str> = folded.split_whitespace().collect();
    if words.is_empty() {
        return true;
    }
    let noise_words: &[&str] = &[
        "official", "music", "video", "audio", "mv", "m", "v", "lyric", "lyrics", "vietsub",
        "engsub", "pinyin", "karaoke", "visualizer", "hd", "4k", "hq", "full", "ver", "version",
        "clip", "stage", "performance", "live", "nhac", "tre", "hot", "tiktok", "top", "hay",
        "nhat", "chill", "buon", "moi", "2020", "2021", "2022", "2023", "2024", "2025", "2026",
        "2027", "shorts", "short", "ost", "theme", "song", "co", "loi", "bai", "hat", "trung",
        "hoa", "han", "nhat", "au", "my", "douyin", "sub", "trans", "bgm", "beat", "hd1080",
        "1080p", "60fps",
    ];
    words.iter().all(|w| noise_words.contains(w) || w.chars().all(|c| c.is_ascii_digit()))
}

/// Only unambiguous upload/format boilerplate. Never discard ordinary words or digits
/// solely because they can also occur in a video description.
pub fn is_pure_noise_segment(seg: &str) -> bool {
    let folded = super::normalize_metadata(seg);
    let words: Vec<&str> = folded.split_whitespace().collect();
    const BOILERPLATE: &[&str] = &[
        "official", "video", "audio", "mv", "lyric", "lyrics", "vietsub", "engsub",
        "pinyin", "visualizer", "hd", "4k", "hq", "1080p", "hd1080", "60fps",
    ];
    words.is_empty()
        || words.iter().all(|w| BOILERPLATE.contains(w))
        || (words.len() > 1 && words.contains(&"official")
            && words.iter().all(|w| BOILERPLATE.contains(w) || *w == "music"))
}

fn clean_credit_value(raw: &str) -> String {
    let trimmed = raw
        .trim()
        .trim_start_matches([
            ':', '：', '-', '–', '—', '•', '·', '|', '►', '▶', '🎵', '🎶', '🎧', '★', '☆', '✨',
        ])
        .trim();
    // Drop inline URLs at the end of a credit line
    let no_url = trimmed
        .split("http://")
        .next()
        .unwrap_or(trimmed)
        .split("https://")
        .next()
        .unwrap_or(trimmed)
        .trim();
    no_url
        .trim_matches(|c: char| matches!(c, '"' | '\'' | '“' | '”' | '‘' | '’'))
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn match_labeled_line<'a>(line: &'a str, labels: &[&str]) -> Option<&'a str> {
    let trimmed = line
        .trim()
        .trim_start_matches(|c: char| !c.is_alphanumeric() && !is_cjk_char(c) && !is_hangul(c) && !is_hiragana_or_katakana(c))
        .trim();
    if trimmed.is_empty() || trimmed.len() > 220 {
        return None;
    }

    // Split on ASCII `:` or fullwidth `：`
    let (lhs, rhs) = trimmed
        .split_once(':')
        .or_else(|| trimmed.split_once('：'))?;
    let lhs_norm = normalize_metadata(lhs)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let lhs_raw_trimmed = lhs.trim();

    if labels
        .iter()
        .any(|lbl| lhs_norm == *lbl || lhs_raw_trimmed == *lbl)
    {
        let val = rhs.trim();
        if !val.is_empty() && !val.starts_with("//") {
            return Some(val);
        }
    }
    None
}

const DESC_TITLE_LABELS: &[&str] = &[
    "bai hat",
    "ten bai hat",
    "ten bai",
    "ca khuc",
    "nhac pham",
    "ten goc",
    "bai goc",
    "nhac goc",
    "ban goc",
    "tua de",
    "song",
    "song title",
    "song name",
    "track",
    "track name",
    "track title",
    "title",
    "original song",
    "original title",
    "original",
    "music",
    "bgm",
    "歌名",
    "歌曲",
    "曲名",
    "原曲",
    "楽曲",
    "곡명",
    "노래",
    "제목",
    "원곡",
];

const DESC_ARTIST_LABELS: &[&str] = &[
    "ca si",
    "ca sy",
    "nghe si",
    "trinh bay",
    "the hien",
    "bieu dien",
    "hat boi",
    "nguyen xuong",
    "ca si goc",
    "artist",
    "artists",
    "singer",
    "vocal",
    "vocals",
    "performed by",
    "performer",
    "original artist",
    "original singer",
    "musician",
    "by",
    "歌手",
    "原唱",
    "演唱",
    "歌",
    "アーティスト",
    "가수",
    "아티스트",
    "원곡자",
];

/// Extracts structured `(title, artist)` candidate pairs from a YouTube video description:
/// 1. `"Provided to YouTube by ..."` auto-Topic format (`Title · Artist 1 · Artist 2`)
/// 2. Plain-text `"Music in this video"` block (`Song\n<title>\nArtist\n<artist>`)
/// 3. Multilingual labeled credits (`Bài hát:`, `Tên gốc:`, `Song:`, `Original:`, `歌名:`, `Ca sĩ:`, `Nguyên xướng:`, `Artist:`, `原唱:`)
///
/// Automatically splits bilingual values like `"Đáp Án Của Bạn (你的答案)"` so native script is tried first!
pub fn extract_description_credits(desc: &str) -> Vec<(String, String)> {
    let trimmed_desc = desc.trim();
    if trimmed_desc.is_empty() {
        return Vec::new();
    }

    let mut out: Vec<(String, String)> = Vec::new();
    let mut push_pair = |t: String, a: String| {
        let tt = t.trim().to_string();
        let aa = clean_artist_text(&a);
        if tt.is_empty() || tt.chars().count() > 110 || is_pure_noise_segment(&tt) {
            return;
        }
        let key = format!(
            "{}|{}",
            normalize_metadata(&tt),
            normalize_metadata(&aa)
        );
        if !out.iter().any(|(et, ea)| {
            format!(
                "{}|{}",
                normalize_metadata(et),
                normalize_metadata(ea)
            ) == key
        }) {
            out.push((tt, aa));
        }
    };

    let lines: Vec<&str> = trimmed_desc.lines().map(str::trim).collect();

    // 1. YouTube Auto-Generated Topic description ("Provided to YouTube by ...")
    if lines
        .first()
        .is_some_and(|l| l.to_ascii_lowercase().starts_with("provided to youtube by"))
    {
        if let Some(song_line) = lines.iter().skip(1).find(|l| !l.is_empty()) {
            if let Some((t, rest)) = song_line.split_once(" · ") {
                let first_artist = rest.split(" · ").next().unwrap_or(rest).trim();
                push_pair(t.trim().to_string(), first_artist.to_string());
            }
        }
    }

    // 2. Plain-text "Music in this video" block (`Song\n<title>\nArtist\n<artist>`)
    for i in 0..lines.len().saturating_sub(1) {
        let low = normalize_metadata(lines[i]);
        if matches!(low.as_str(), "song" | "bai hat" | "bai nhac") && !lines[i + 1].is_empty() {
            let song_val = clean_credit_value(lines[i + 1]);
            let mut artist_val = String::new();
            for j in (i + 2)..(i + 5).min(lines.len().saturating_sub(1)) {
                let alow = normalize_metadata(lines[j]);
                if matches!(alow.as_str(), "artist" | "nghe si" | "ca si") && !lines[j + 1].is_empty() {
                    artist_val = clean_credit_value(lines[j + 1]);
                    break;
                }
            }
            if !song_val.is_empty() && !artist_val.is_empty() {
                push_pair(song_val, artist_val);
            }
        }
    }

    // 3. Labeled lines (`Bài hát: ...`, `Song: ...`, `Tên gốc: ...`, `Ca sĩ: ...`, `Nguyên xướng: ...`)
    let mut found_titles: Vec<String> = Vec::new();
    let mut found_artists: Vec<String> = Vec::new();
    for &line in lines.iter().take(60) {
        if let Some(val) = match_labeled_line(line, DESC_TITLE_LABELS) {
            let cleaned = clean_credit_value(val);
            if !cleaned.is_empty() && cleaned.chars().count() <= 120 {
                // Handle inline `Song: Title - Artist`
                if let Some((l, r)) = cleaned.split_once(" - ") {
                    let l_clean = clean_credit_value(l);
                    let r_clean = clean_credit_value(r);
                    if !l_clean.is_empty() && !r_clean.is_empty() && found_artists.is_empty() {
                        found_titles.push(l_clean);
                        found_artists.push(r_clean);
                        continue;
                    }
                }
                found_titles.push(cleaned);
            }
        } else if let Some(val) = match_labeled_line(line, DESC_ARTIST_LABELS) {
            let cleaned = clean_credit_value(val);
            if !cleaned.is_empty() && cleaned.chars().count() <= 80 {
                found_artists.push(cleaned);
            }
        }
    }

    // Split bilingual values in titles & artists so native scripts pair cleanly with native artists!
    let mut title_variants: Vec<String> = Vec::new();
    for raw_t in &found_titles {
        for v in split_bilingual_pair(raw_t) {
            if !title_variants.iter().any(|x| x.eq_ignore_ascii_case(&v)) {
                title_variants.push(v);
            }
        }
    }
    let mut artist_variants: Vec<String> = Vec::new();
    for raw_a in &found_artists {
        for v in split_bilingual_pair(raw_a) {
            if !artist_variants.iter().any(|x| x.eq_ignore_ascii_case(&v)) {
                artist_variants.push(v);
            }
        }
    }

    // Pair native-script title with native-script artist first, then Latin with Latin, then fallback
    let native_artist = artist_variants
        .iter()
        .find(|a| has_cjk_or_kana_or_hangul(a))
        .cloned();
    let latin_artist = artist_variants
        .iter()
        .find(|a| !has_cjk_or_kana_or_hangul(a))
        .cloned();
    let any_artist = artist_variants.first().cloned().unwrap_or_default();

    for t in title_variants.into_iter().take(4) {
        if has_cjk_or_kana_or_hangul(&t) {
            let a = native_artist.clone().unwrap_or_else(|| any_artist.clone());
            push_pair(t.clone(), a);
            if !any_artist.is_empty() {
                push_pair(t, String::new());
            }
        } else {
            let a = latin_artist.clone().unwrap_or_else(|| any_artist.clone());
            push_pair(t.clone(), a);
        }
    }

    out
}

/// Extracts high-signal song/artist clues from YouTube `videoDetails.keywords`
/// (especially native CJK/Kana/Hangul titles hidden in tags of Vietsub/re-up videos!).
pub fn extract_keyword_clues(keywords: &[String], raw_title: &str) -> Vec<String> {
    if keywords.is_empty() {
        return Vec::new();
    }
    let title_has_cjk = has_cjk_or_kana_or_hangul(raw_title);
    let mut native_clues: Vec<String> = Vec::new();
    let mut clean_clues: Vec<String> = Vec::new();

    for raw_kw in keywords.iter().take(30) {
        let kw = clean_credit_value(raw_kw);
        let char_len = kw.chars().count();
        if !(2..=65).contains(&char_len) || is_pure_noise_segment(&kw) {
            continue;
        }
        let folded = normalize_metadata(&kw);
        if folded.contains("nhac trung")
            || folded.contains("nhac hoa")
            || folded.contains("nhac tre")
            || folded.contains("nhac buon")
            || folded.contains("nhac chill")
            || folded.contains("vietsub")
            || folded.contains("tiktok")
            || folded.contains("douyin")
            || folded.contains("lyrics")
            || folded.contains("official")
            || folded.contains("playlist")
            || folded.contains("top 10")
            || folded.contains("top 20")
            || folded.contains("hay nhat")
        {
            continue;
        }

        if has_cjk_or_kana_or_hangul(&kw) {
            if !native_clues.iter().any(|x| x == &kw) {
                native_clues.push(kw);
            }
        } else if !title_has_cjk
            && kw.split_whitespace().count() <= 7
            && !clean_clues.iter().any(|x| x.eq_ignore_ascii_case(&kw))
        {
            clean_clues.push(kw);
        }
    }

    native_clues.truncate(4);
    clean_clues.truncate(3);
    let mut out = native_clues;
    out.extend(clean_clues);
    out
}

/// Shared unified scoring & rejection gate across ALL lyric providers (AMLL, LRCLIB, NetEase, QQ, Kugou)
/// so scores are directly comparable across providers and wrong-artist / wrong-language tracks are filtered out!
#[allow(clippy::too_many_arguments)]
pub fn score_lyric_candidate(
    title_sim: f64,
    artist_sim: Option<f64>,
    artist_trusted: bool,
    cand_duration: Option<f64>,
    target_duration: Option<f64>,
    cand_label: &str,
    lyric_body: &str,
    query_tags: &HashSet<&'static str>,
    expected_lang: ScriptLang,
    expected_iso_lang: &str,
) -> Option<f64> {
    if title_sim < 0.52 {
        return None;
    }

    if !lyric_body.is_empty() && is_placeholder_or_stub_lrc(lyric_body, target_duration) {
        return None;
    }

    // An explicitly different alternate arrangement is never a studio-reference fallback.
    // Keep intentional studio-reference lookup for a requested alternate version only.
    if !super::version_candidate_compatible(cand_label, query_tags, true) {
        return None;
    }
    let is_remix_query = !query_tags.is_empty();
    let is_ref_fallback = crate::providers::is_version_mismatch(cand_label, query_tags);

    let mut score = title_sim * 620.0 + artist_sim.unwrap_or(0.45) * 340.0;

    // Hard artist mismatch guard when we have a trusted artist (Spotify/ContentID/iTunes/Deezer/Description/AI)
    if artist_trusted {
        if let Some(a_sim) = artist_sim {
            if a_sim < 0.22 {
                if title_sim < 0.90 {
                    return None;
                }
                // Exact same title by a different artist (e.g. "Hello" Adele vs Lionel Richie)
                if let (Some(cd), Some(td)) = (cand_duration, target_duration) {
                    if cd > 5.0 && td > 5.0 && (cd - td).abs() > 8.0 && !is_remix_query {
                        return None;
                    }
                }
                score -= 340.0;
            }
        }
    }

    // Duration scoring & severe mismatch rejection
    if let (Some(cd), Some(td)) = (cand_duration, target_duration) {
        if cd > 5.0 && td > 5.0 {
            let delta = (cd - td).abs();
            if !is_remix_query && delta > 75.0 {
                return None;
            }
            if delta <= 2.5 {
                score += 180.0;
            } else if delta <= 6.0 {
                score += 90.0;
            } else if delta > 15.0 {
                score -= ((delta - 15.0) * 6.5).min(300.0);
            }
        }
    }

    score -= crate::providers::version_tag_penalty(cand_label, query_tags);
    if !lyric_body.is_empty() {
        // A Latin title does not establish the language of the vocals.
        let scoring_lang = if expected_lang == ScriptLang::EnglishLatin
            && expected_iso_lang.is_empty()
            && title_sim >= 0.90
            && artist_sim.is_some_and(|a| a >= 0.80)
            && !has_unrequested_translation_marker(cand_label, query_tags)
        {
            ScriptLang::MixedOrUnknown
        } else {
            expected_lang
        };
        score -= lyric_language_penalty(
            lyric_body,
            cand_label,
            scoring_lang,
            expected_iso_lang,
            query_tags,
        );
        score += lyric_completeness_adjustment(lyric_body, target_duration);
    } else if has_unrequested_translation_marker(cand_label, query_tags) {
        score -= 520.0;
    }

    let min_floor = if is_ref_fallback { 180.0 } else { 420.0 };
    if score >= min_floor {
        Some(score)
    } else {
        None
    }
}

#[cfg(test)]
mod p2_tests {
    use super::*;

    #[test]
    fn exact_latin_title_and_artist_allow_unknown_vocal_language() {
        // Synthetic non-song text to exercise script detection.
        let body = "テスト用の文章です。\nこれは例文です。\n今日は木曜日です。\n次の項目を確認します。";
        let tags = HashSet::new();
        let score = |artist, iso| score_lyric_candidate(1.0, Some(artist), true, Some(45.0), Some(45.0), "Example Track", body, &tags, ScriptLang::EnglishLatin, iso);
        assert!(score(1.0, "").is_some());
        assert!(score(0.3, "").is_none());
        assert!(score(1.0, "en").is_none());
    }

    #[test]
    fn test_yrc_json_credit_only_rejected_as_stub() {
        let yrc_credits_only = concat!(
            "{\"t\":0,\"c\":[{\"tx\":\"作词: \"},{\"tx\":\"Tester\"}]}\n",
            "{\"t\":1000,\"c\":[{\"tx\":\"作曲: \"},{\"tx\":\"Composer\"}]}\n",
            "{\"t\":2000,\"c\":[{\"tx\":\"编曲: \"},{\"tx\":\"Arranger\"}]}\n",
            "{\"t\":3000,\"c\":[{\"tx\":\"制作人: \"},{\"tx\":\"Producer\"}]}\n",
            "{\"t\":4000,\"c\":[{\"tx\":\"混音: \"},{\"tx\":\"Mixer\"}]}\n"
        );
        assert_eq!(
            count_meaningful_lyric_lines(yrc_credits_only),
            0,
            "NetEase YRC JSON metadata header lines must NOT be counted as meaningful lyrics"
        );
        assert!(is_placeholder_or_stub_lrc(yrc_credits_only, Some(200.0)));
    }
}
