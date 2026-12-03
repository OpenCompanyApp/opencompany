//! Shared lexical and resource accounting for the pure text transforms.

use crate::{ShellError, budget::ScriptBudget};
use pcre2::bytes::{Match, Regex, RegexBuilder};

pub(crate) type Result<T> = std::result::Result<T, ShellError>;

/// Bounds recursive parsing, AST evaluation and constructed JSON independently
/// of the shell's mount walk depth.
pub(crate) const MAX_DEPTH: usize = 64;

/// Meter interpreter work against the caller's script budget. Bulk operations
/// charge in batches so an array scan has a bounded cost without consuming a
/// full shell step per member.
pub(crate) struct Meter<'a> {
    pub(crate) budget: &'a mut ScriptBudget,
    pub(crate) ceiling: usize,
    bulk: usize,
    allocation: usize,
}

impl<'a> Meter<'a> {
    pub(crate) fn new(budget: &'a mut ScriptBudget, ceiling: usize) -> Self {
        Self {
            budget,
            ceiling: ceiling.max(1),
            bulk: 0,
            allocation: 0,
        }
    }

    pub(crate) fn step(&mut self) -> Result<()> {
        self.budget.step()
    }

    /// Charge work before materializing values or scanning an input slice.
    pub(crate) fn work(&mut self, amount: usize) -> Result<()> {
        let total = self.bulk.saturating_add(amount);
        for _ in 0..total / 256 {
            self.step()?;
        }
        self.bulk = total % 256;
        Ok(())
    }

    /// Limit cumulative materialization to bound peak allocations even when
    /// a stream retains many independent results.
    pub(crate) fn allocate(&mut self, bytes: usize) -> Result<()> {
        self.allocation = self.allocation.saturating_add(bytes);
        if self.allocation > self.ceiling.saturating_mul(8).max(64 * 1024) {
            return Err(ShellError::invalid(
                "VFS transform exceeded its allocation budget.",
            ));
        }
        self.budget.check_time()
    }
}

/// Match limits keep a single regex evaluation from monopolizing a script
/// step. Inline PCRE directives can only lower the engine's active limits.
pub(crate) fn regex(pattern: &str, flags: &str) -> std::result::Result<Regex, pcre2::Error> {
    RegexBuilder::new()
        .utf(true)
        .ucp(true)
        .caseless(flags.contains('i'))
        .extended(flags.contains('x'))
        .dotall(flags.contains('s'))
        .multi_line(flags.contains('m'))
        .build(&format!("(*LIMIT_MATCH=100000)(*LIMIT_DEPTH=256){pattern}"))
}

/// Iterate PCRE matches over UTF-8. Advancing one byte after a zero-width
/// match could restart PCRE in the middle of a character.
pub(crate) fn matches<'a>(
    regex: &'a Regex,
    subject: &'a str,
) -> impl Iterator<Item = std::result::Result<Match<'a>, pcre2::Error>> {
    let mut locs = regex.capture_locations();
    let mut offset = Some(0);
    std::iter::from_fn(move || {
        let start = offset?;
        let matched = match regex.captures_read_at(&mut locs, subject.as_bytes(), start) {
            Ok(Some(matched)) => matched,
            Ok(None) => return None,
            Err(error) => {
                offset = None;
                return Some(Err(error));
            }
        };
        let mut next = matched.end();
        if matched.start() == next {
            next += 1;
        }
        while next < subject.len() && !subject.is_char_boundary(next) {
            next += 1;
        }
        offset = (next <= subject.len()).then_some(next);
        Some(Ok(matched))
    })
}

/// Return the byte length of a decimal prefix, including a complete exponent.
pub(crate) fn decimal_prefix(bytes: &[u8]) -> usize {
    let digits = |from: usize| {
        from + bytes[from..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count()
    };
    let mut end = digits(0);
    if bytes.get(end) == Some(&b'.') {
        end = digits(end + 1);
    }
    if end == 0 || (end == 1 && bytes[0] == b'.') {
        return 0;
    }
    if matches!(bytes.get(end), Some(b'e' | b'E')) {
        let start = end + 1 + usize::from(matches!(bytes.get(end + 1), Some(b'+' | b'-')));
        let exponent = digits(start);
        if exponent > start {
            end = exponent;
        }
    }
    end
}

pub(crate) fn ident_len(bytes: &[u8]) -> usize {
    bytes
        .iter()
        .take_while(|b| b.is_ascii_alphanumeric() || **b == b'_')
        .count()
}

#[cfg(test)]
mod tests {
    use super::MAX_DEPTH;

    #[test]
    fn arbitrary_sources_and_deep_syntax_never_panic() {
        // Mix valid prefixes and arbitrary UTF-8 fragments with grammar
        // punctuation to exercise lexer boundaries and recursive parsers.
        let alphabet = [
            "a", "1", ".", "_", "\0", "é", "🥝", " ", "\n", "#", "'", "\"", "\\", "(", ")", "[",
            "]", "{", "}", "$", "/", "%", "*", "?", "+", "-", ":", ";", ",", "|", ">",
        ];
        let mut state = 0x1234_5678_u32;
        for len in 0..100 {
            for prefix in ["", "BEGIN {", "{print ", ".rows | ", "if ", "\"\\("] {
                for _ in 0..16 {
                    let mut source = prefix.to_owned();
                    for _ in 0..len {
                        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                        source.push_str(alphabet[(state >> 16) as usize % alphabet.len()]);
                    }
                    let _ = crate::awk::Program::parse(&source);
                    let _ = crate::jq::Program::parse(&source);
                }
            }
        }
        for source in [
            "(".repeat(MAX_DEPTH * 10),
            "- ".repeat(MAX_DEPTH * 10),
            ".|".repeat(MAX_DEPTH * 10),
            "{".repeat(MAX_DEPTH * 10),
        ] {
            assert!(crate::awk::Program::parse(&source).is_err());
            assert!(crate::jq::Program::parse(&source).is_err());
        }
    }
}
