//! Expand path patterns through permission-filtered mount operations.

use super::{Result, Run};
use crate::{Entry, FileKind, Options, normalize_path};
use std::collections::BTreeSet;

const MAX_DIRECTORIES: usize = 50;
const MAX_ENTRIES: usize = 1_000;
const MAX_STATS: usize = 1_000;

impl Run<'_> {
    /// Expand only operands whose quote mask authorizes pattern matching.
    /// Keep a pattern literally if it has no visible matches.
    pub(super) fn paths(&mut self, args: &Options<'_>, offset: usize) -> Result<Vec<String>> {
        let mut paths = Vec::new();
        for (index, &operand) in args.operands.iter().enumerate().skip(offset) {
            if operand == "-" {
                paths.push("-".to_owned());
                continue;
            }
            let path = normalize_path(operand, &self.session.cwd);
            if args.operand_glob.get(index).copied().unwrap_or(false) && has_glob(&path) {
                paths.extend(self.expand(operand, path)?);
            } else {
                paths.push(path);
            }
        }
        Ok(paths)
    }

    fn expand(&mut self, operand: &str, path: String) -> Result<Vec<String>> {
        let parts: Vec<_> = path.split('/').filter(|part| !part.is_empty()).collect();
        let last = parts.iter().rposition(|part| has_glob(part));
        let mut candidates = BTreeSet::from(["/".to_owned()]);
        let mut listed = 0;
        for (index, &part) in parts.iter().enumerate() {
            let more = index + 1 < parts.len();
            let mut next = BTreeSet::new();
            for candidate in &candidates {
                if part == "**" {
                    next.extend(self.glob_directories(candidate, &mut listed)?);
                } else if has_glob(part) {
                    let pattern = Pattern::parse(part);
                    for entry in self.glob_list(candidate, &mut listed)? {
                        if more && entry.kind != FileKind::Directory
                            || !pattern.matches(&entry.name)
                        {
                            continue;
                        }
                        let prefix = format!("{}/", candidate.trim_end_matches('/'));
                        next.insert(if entry.path.starts_with(&prefix) {
                            entry.path
                        } else {
                            prefix + &entry.name
                        });
                    }
                } else {
                    next.insert(normalize_path(part, candidate));
                }
            }
            if next.is_empty() {
                return Ok(vec![path]);
            }
            candidates = next;
        }
        if last.is_some_and(|last| last + 1 < parts.len()) {
            if candidates.len() > MAX_STATS {
                self.glob_note(format!(
                    "glob expansion checked {MAX_STATS} of {} candidate paths for {operand}; narrow the pattern.",
                    candidates.len()
                ));
                candidates = candidates.into_iter().take(MAX_STATS).collect();
            }
            candidates.retain(|candidate| self.filesystem.stat(candidate).is_ok());
        }
        Ok(if candidates.is_empty() {
            vec![path]
        } else {
            candidates.into_iter().collect()
        })
    }

    fn glob_list(&mut self, dir: &str, listed: &mut usize) -> Result<Vec<Entry>> {
        *listed += 1;
        if *listed > MAX_DIRECTORIES {
            self.glob_note(format!("glob expansion listed {MAX_DIRECTORIES} directories and stopped; narrow the pattern."));
            return Ok(Vec::new());
        }
        let mut entries =
            match self
                .filesystem
                .list_bounded(dir, MAX_ENTRIES + 1, 2 * MAX_ENTRIES + 2)
            {
                Ok(entries) => entries,
                Err(error) if matches!(error.code, "not_found" | "not_readable") => Vec::new(),
                Err(error) => return Err(error),
            };
        if entries.len() > MAX_ENTRIES {
            self.glob_note(format!(
                "glob expansion read the first {MAX_ENTRIES} entries of {dir}; narrow the pattern."
            ));
            entries.truncate(MAX_ENTRIES);
        }
        Ok(entries)
    }

    /// The "**" segment includes the starting directory and bounded descendants.
    fn glob_directories(&mut self, base: &str, listed: &mut usize) -> Result<Vec<String>> {
        let mut directories = vec![base.to_owned()];
        let mut current = 0..1;
        for _ in 0..self.limits.max_depth.min(25) {
            let before = directories.len();
            let mut next = Vec::new();
            for index in current {
                let parent = &directories[index];
                for entry in self.glob_list(parent, listed)? {
                    if entry.kind == FileKind::Directory {
                        next.push(normalize_path(&entry.name, parent));
                    }
                }
            }
            if next.is_empty() {
                break;
            }
            directories.extend(next);
            current = before..directories.len();
        }
        Ok(directories)
    }

    fn glob_note(&mut self, message: String) {
        self.glob_was_cut = true;
        self.truncated = true;
        self.push_stderr(&format!("[truncated: {message}]"));
    }
}

fn has_glob(path: &str) -> bool {
    path.bytes().any(|byte| matches!(byte, b'*' | b'?' | b'['))
}

pub(super) struct Pattern {
    dot_ok: bool,
    tokens: Vec<Token>,
}

enum Token {
    Star,
    One,
    Literal(char),
    Class {
        negated: bool,
        ranges: Vec<(char, char)>,
    },
}

impl Pattern {
    pub(super) fn parse(pattern: &str) -> Self {
        let chars: Vec<_> = pattern.chars().collect();
        let mut tokens = Vec::new();
        let mut at = 0;
        while let Some(&char) = chars.get(at) {
            at += 1;
            let token = match char {
                '*' => Token::Star,
                '?' => Token::One,
                '\\' => {
                    let escaped = chars.get(at).copied();
                    at += usize::from(escaped.is_some());
                    Token::Literal(escaped.unwrap_or('\\'))
                }
                '[' => {
                    if let Some((token, next)) = char_class(&chars, at) {
                        at = next;
                        token
                    } else {
                        Token::Literal('[')
                    }
                }
                other => Token::Literal(other),
            };
            tokens.push(token);
        }
        let dot_ok = matches!(tokens.first(), Some(Token::Literal('.')));
        Self { dot_ok, tokens }
    }

    /// Iterate over token/name prefixes instead of backtracking on repeated
    /// stars. Literal leading dots are required for hidden entries.
    pub(super) fn matches(&self, name: &str) -> bool {
        if name.starts_with('.') && !self.dot_ok {
            return false;
        }
        let chars: Vec<_> = name.chars().collect();
        let mut before = vec![false; chars.len() + 1];
        before[0] = true;
        let mut after = before.clone();
        for token in &self.tokens {
            after[0] = matches!(token, Token::Star) && before[0];
            for (index, &ch) in chars.iter().enumerate() {
                after[index + 1] = match token {
                    Token::Star => after[index] || before[index + 1],
                    Token::One => before[index],
                    Token::Literal(expected) => before[index] && ch == *expected,
                    Token::Class { negated, ranges } => {
                        before[index]
                            && ranges
                                .iter()
                                .any(|&(first, last)| (first..=last).contains(&ch))
                                != *negated
                    }
                };
            }
            std::mem::swap(&mut before, &mut after);
        }
        before[chars.len()]
    }
}

fn char_class(chars: &[char], mut at: usize) -> Option<(Token, usize)> {
    let negated = chars.get(at).is_some_and(|ch| matches!(ch, '!' | '^'));
    at += usize::from(negated);
    let mut ranges = Vec::new();
    if chars.get(at) == Some(&']') {
        ranges.push((']', ']'));
        at += 1;
    }
    while let Some(&first) = chars.get(at) {
        if first == ']' {
            return (!ranges.is_empty()).then_some((Token::Class { negated, ranges }, at + 1));
        }
        at += 1;
        if chars.get(at) == Some(&'-')
            && let Some(&last) = chars.get(at + 1).filter(|&&last| last != ']')
        {
            ranges.push((first, last));
            at += 2;
        } else {
            ranges.push((first, first));
        }
    }
    None
}
