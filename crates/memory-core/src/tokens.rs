//! Token estimates for strings, ported from `TokenEstimator`.
//!
//! The estimate is deliberately cheap and heuristic: it never calls a
//! tokenizer. It is only compared against other estimates made the same way,
//! which is why it must stay byte-for-byte identical to PHP.

use crate::php;

/// Estimates the token count of a string.
///
/// The empty string and `"0"` are empty for PHP and estimate to zero. Text
/// with more than ten characters per word (CJK and symbol heavy text, where
/// PHP's word count undercounts) estimates at 1.5 tokens per character; every
/// other text at 1.3 tokens per word, both rounded up.
pub fn estimate(text: &str) -> i64 {
    if php::is_empty(text) {
        return 0;
    }
    let word_count = php::str_word_count(text);
    let char_count = text.chars().count() as i64;
    let per_char = char_count as f64 * 1.5;
    if word_count > 0 && (char_count as f64 / word_count as f64) > 10.0 {
        return per_char.ceil() as i64;
    }
    if word_count == 0 {
        return per_char.ceil() as i64;
    }
    (word_count as f64 * 1.3).ceil() as i64
}

/// Estimates a conversation from the text content of its messages.
pub fn estimate_total<'a>(contents: impl IntoIterator<Item = &'a str>) -> i64 {
    contents.into_iter().map(estimate).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_round_up_with_a_margin() {
        assert_eq!(estimate("hello world"), 3);
        assert_eq!(estimate("one two three four"), 6);
    }

    #[test]
    fn php_empty_strings_estimate_to_zero() {
        // PHP's empty() is true for "0" as well as for "".
        assert_eq!(estimate(""), 0);
        assert_eq!(estimate("0"), 0);
        assert_eq!(estimate("00"), 3);
    }

    #[test]
    fn character_heavy_text_is_priced_per_character() {
        // No ASCII words: every character counts.
        assert_eq!(estimate("你好世界"), 6);
        // Many characters per word.
        // 27 characters, one word: over ten characters per word.
        assert_eq!(estimate(&format!("{} memory", "你".repeat(20))), 41);
        // Exactly ten characters per word is not character-heavy.
        assert_eq!(estimate(&format!("{} memory", "你".repeat(3))), 2);
    }

    #[test]
    fn totals_sum_estimates() {
        assert_eq!(estimate_total(["hello world", "", "你好"]), 6);
    }
}
