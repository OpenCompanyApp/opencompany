//! UTF-8 repair used by PHP's `mb_convert_encoding`.

use std::{borrow::Cow, str};

/// Replace invalid sequences with PHP's default substitution character.
pub fn utf8_to_utf8(mut bytes: &[u8]) -> Cow<'_, str> {
    let mut repaired = String::new();
    while let Err(error) = str::from_utf8(bytes) {
        let (valid, invalid) = bytes.split_at(error.valid_up_to());
        if let Ok(valid) = str::from_utf8(valid) {
            repaired.push_str(valid);
        }
        repaired.push('?');
        let Some(length) = error.error_len() else {
            return Cow::Owned(repaired);
        };
        bytes = &invalid[length..];
    }
    let tail = str::from_utf8(bytes).unwrap_or_default();
    if repaired.is_empty() {
        Cow::Borrowed(tail)
    } else {
        repaired.push_str(tail);
        Cow::Owned(repaired)
    }
}
