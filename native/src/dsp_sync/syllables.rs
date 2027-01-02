//! Word syllable weights and normalized chorus key.

/// Estimates syllable count for a word token across Vietnamese, CJK/Kana/Hangul, and Latin scripts.
pub fn estimate_word_syllables(word: &str, line_is_vietnamese: bool) -> usize {
    let cjk_count = word
        .chars()
        .filter(|&c| crate::lrc::is_cjk_char(c))
        .count();
    if cjk_count > 0 {
        return cjk_count;
    }
    if line_is_vietnamese {
        return 1;
    }
    let folded = crate::providers::strip_vietnamese_diacritics(word);
    let letters: Vec<char> = folded.chars().filter(|c| c.is_ascii_alphabetic()).collect();
    if letters.is_empty() {
        return 1;
    }

    let mut groups = 0usize;
    let mut in_vowel = false;
    for &ch in &letters {
        let is_vowel = matches!(ch, 'a' | 'e' | 'i' | 'o' | 'u' | 'y');
        if is_vowel {
            if !in_vowel {
                groups += 1;
                in_vowel = true;
            }
        } else {
            in_vowel = false;
        }
    }

    let len = letters.len();
    if groups > 1 && letters[len - 1] == 'e' && (len < 2 || letters[len - 2] != 'l') {
        groups -= 1;
    }
    groups.clamp(1, 6)
}

/// Returns a normalized chorus matching key built from `align_tokens`, rejecting short lines (`< 3` tokens).
pub fn normalized_chorus_key(line_text: &str) -> Option<String> {
    let tokens = crate::align::align_tokens(line_text);
    if tokens.len() < 3 {
        return None;
    }
    Some(tokens.join(" "))
}
