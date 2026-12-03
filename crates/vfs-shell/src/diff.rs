//! Bounded shortest-edit-script line diff and lossless text rendering.

use crate::ShellError;
use std::collections::HashSet;
use std::ops::Range;

const MAX_TRACE_CELLS: usize = 4_000_000;
const MAX_WORK: usize = 40_000_000;

/// Comparison rules apply only to matching, leaving original bytes in output.
#[derive(Debug, Default, Clone, Copy)]
pub struct DiffOptions {
    /// Compare lines after Unicode lowercasing.
    pub ignore_case: bool,
    /// Drop horizontal whitespace when matching.
    pub ignore_all_space: bool,
    /// Collapse whitespace runs and remove trailing whitespace.
    pub ignore_space_change: bool,
    /// Skip hunks whose changes are entirely blank.
    pub ignore_blank_lines: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Edit {
    Equal(usize, usize),
    Delete(usize),
    Insert(usize),
}

impl Edit {
    fn left(self) -> Option<usize> {
        match self {
            Self::Equal(left, _) | Self::Delete(left) => Some(left),
            Self::Insert(_) => None,
        }
    }

    fn right(self) -> Option<usize> {
        match self {
            Self::Equal(_, right) | Self::Insert(right) => Some(right),
            Self::Delete(_) => None,
        }
    }
}

struct Lines<'a> {
    text: Vec<&'a [u8]>,
    final_newline: bool,
}

impl<'a> Lines<'a> {
    fn split(text: &'a [u8]) -> Self {
        let (text, final_newline) = if let Some(prefix) = text.strip_suffix(b"\n") {
            (vec_lines(prefix), true)
        } else if text.is_empty() {
            (Vec::new(), true)
        } else {
            (vec_lines(text), false)
        };
        Self {
            text,
            final_newline,
        }
    }

    fn with_prefix(&self, out: &mut Vec<u8>, prefix: &[u8], index: usize) {
        out.extend(prefix);
        out.extend(self.text[index]);
        out.push(b'\n');
        if !self.final_newline && index + 1 == self.text.len() {
            out.extend(b"\\ No newline at end of file\n");
        }
    }
}

fn vec_lines(bytes: &[u8]) -> Vec<&[u8]> {
    bytes.split(|byte| *byte == b'\n').collect()
}

/// Minimal line edits with original file bytes available for normal or unified output.
pub struct LineDiff<'a> {
    left: Lines<'a>,
    right: Lines<'a>,
    options: DiffOptions,
    edits: Vec<Edit>,
}

impl<'a> LineDiff<'a> {
    /// Compare two already-authorized byte streams. Filesystem reads and size
    /// limits are owned by the caller. The edit trace has its own resource cap.
    pub fn new(left: &'a [u8], right: &'a [u8], options: DiffOptions) -> Result<Self, ShellError> {
        let left = Lines::split(left);
        let right = Lines::split(right);
        let edits = edit_script(&left, &right, options)?;
        Ok(Self {
            left,
            right,
            options,
            edits,
        })
    }

    /// Check equality after comparison rules and blank-hunk filtering.
    pub fn identical(&self) -> bool {
        self.hunks(0).is_empty()
    }

    /// Render changed hunks using GNU normal format.
    pub fn normal(&self) -> Vec<u8> {
        let mut output = Vec::new();
        for range in self.hunks(0) {
            let hunk = &self.edits[range.clone()];
            let deleted: Vec<_> = hunk.iter().filter_map(|edit| edit.left()).collect();
            let added: Vec<_> = hunk.iter().filter_map(|edit| edit.right()).collect();
            let left = normal_range(
                position(&deleted, &self.edits[..range.start], Edit::left),
                deleted.len(),
            );
            let right = normal_range(
                position(&added, &self.edits[..range.start], Edit::right),
                added.len(),
            );
            let kind = if deleted.is_empty() {
                'a'
            } else if added.is_empty() {
                'd'
            } else {
                'c'
            };
            output.extend(format!("{left}{kind}{right}\n").bytes());
            for index in deleted {
                self.left.with_prefix(&mut output, b"< ", index);
            }
            if kind == 'c' {
                output.extend(b"---\n");
            }
            for index in added {
                self.right.with_prefix(&mut output, b"> ", index);
            }
        }
        output
    }

    /// Render a unified patch. The caller supplies file labels, which are used
    /// exactly as provided.
    pub fn unified(&self, left_label: &str, right_label: &str, context: usize) -> Vec<u8> {
        let hunks = self.hunks(context);
        if hunks.is_empty() {
            return Vec::new();
        }
        let mut output = format!("--- {left_label}\n+++ {right_label}\n").into_bytes();
        for range in hunks {
            let hunk = &self.edits[range.clone()];
            let left: Vec<_> = hunk.iter().filter_map(|edit| edit.left()).collect();
            let right: Vec<_> = hunk.iter().filter_map(|edit| edit.right()).collect();
            let left = unified_range(
                position(&left, &self.edits[..range.start], Edit::left),
                left.len(),
            );
            let right = unified_range(
                position(&right, &self.edits[..range.start], Edit::right),
                right.len(),
            );
            output.extend(format!("@@ -{left} +{right} @@\n").bytes());
            for &edit in hunk {
                match edit {
                    Edit::Equal(index, _) => self.left.with_prefix(&mut output, b" ", index),
                    Edit::Delete(index) => self.left.with_prefix(&mut output, b"-", index),
                    Edit::Insert(index) => self.right.with_prefix(&mut output, b"+", index),
                }
            }
        }
        output
    }

    /// Cluster changes close enough for their context ranges to intersect.
    fn hunks(&self, context: usize) -> Vec<Range<usize>> {
        let mut changes = self
            .edits
            .iter()
            .enumerate()
            .filter_map(|(index, edit)| (!matches!(edit, Edit::Equal(_, _))).then_some(index));
        let Some(mut first) = changes.next() else {
            return Vec::new();
        };
        let mut last = first;
        let mut ranges = Vec::new();
        for next in changes {
            if next - last - 1 > context.saturating_mul(2) {
                self.push_hunk(&mut ranges, first, last, context);
                first = next;
            }
            last = next;
        }
        self.push_hunk(&mut ranges, first, last, context);
        ranges
    }

    fn push_hunk(&self, ranges: &mut Vec<Range<usize>>, first: usize, last: usize, context: usize) {
        let range = first.saturating_sub(context)
            ..last
                .saturating_add(context)
                .saturating_add(1)
                .min(self.edits.len());
        if self.options.ignore_blank_lines
            && self.edits[range.clone()].iter().all(|edit| match *edit {
                Edit::Equal(_, _) => true,
                Edit::Delete(index) => blank(self.left.text[index]),
                Edit::Insert(index) => blank(self.right.text[index]),
            })
        {
            return;
        }
        ranges.push(range);
    }
}

fn blank(line: &[u8]) -> bool {
    line.iter()
        .all(|byte| matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | b'\0' | b'\x0b'))
}

/// When a hunk has no lines on one side, report the preceding line number.
fn position(lines: &[usize], before: &[Edit], side: impl Fn(Edit) -> Option<usize>) -> usize {
    lines
        .first()
        .copied()
        .or_else(|| before.iter().rev().find_map(|&edit| side(edit)))
        .map_or(0, |index| index + 1)
}

fn normal_range(start: usize, count: usize) -> String {
    if count > 1 {
        format!("{start},{}", start + count - 1)
    } else {
        start.to_string()
    }
}

fn unified_range(start: usize, count: usize) -> String {
    if count == 1 {
        start.to_string()
    } else {
        format!("{start},{count}")
    }
}

/// Build keys separately so ignore flags never rewrite the printed lines.
fn keys(lines: &Lines<'_>, options: DiffOptions, tag_eof: bool) -> Vec<Vec<u8>> {
    let last = lines.text.len().saturating_sub(1);
    lines
        .text
        .iter()
        .enumerate()
        .map(|(index, line)| {
            let text = if options.ignore_case {
                String::from_utf8_lossy(line).to_lowercase().into_bytes()
            } else {
                line.to_vec()
            };
            let space = |byte: u8| matches!(byte, b' ' | b'\t' | b'\r' | b'\x0c' | b'\x0b');
            let mut key = Vec::new();
            if options.ignore_all_space {
                key.extend(text.into_iter().filter(|&byte| !space(byte)));
            } else if options.ignore_space_change {
                let mut in_space = false;
                for byte in text {
                    if space(byte) {
                        if !in_space {
                            key.push(b' ');
                        }
                        in_space = true;
                    } else {
                        key.push(byte);
                        in_space = false;
                    }
                }
                while key.last().is_some_and(|byte| {
                    matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | b'\0' | b'\x0b')
                }) {
                    key.pop();
                }
            } else {
                key = text;
            }
            if tag_eof && index == last && !lines.final_newline {
                key.extend(b"\0eof");
            }
            key
        })
        .collect()
}

/// Ignore common prefix/suffix and lines present only on one side before
/// running Myers. Reinsert unmatched gaps in deletion-then-insertion order.
fn edit_script(
    left: &Lines<'_>,
    right: &Lines<'_>,
    options: DiffOptions,
) -> Result<Vec<Edit>, ShellError> {
    let tag_eof = left.final_newline != right.final_newline
        && !left.text.is_empty()
        && !right.text.is_empty();
    let a = keys(left, options, tag_eof);
    let b = keys(right, options, tag_eof);
    let prefix = a.iter().zip(&b).take_while(|(a, b)| a == b).count();
    let suffix = a[prefix..]
        .iter()
        .rev()
        .zip(b[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let (a_end, b_end) = (a.len() - suffix, b.len() - suffix);
    let (a_middle, b_middle) = (&a[prefix..a_end], &b[prefix..b_end]);
    let a_keys: HashSet<_> = a_middle.iter().collect();
    let b_keys: HashSet<_> = b_middle.iter().collect();
    let a_kept: Vec<_> = a_middle
        .iter()
        .enumerate()
        .filter(|(_, key)| b_keys.contains(key))
        .collect();
    let b_kept: Vec<_> = b_middle
        .iter()
        .enumerate()
        .filter(|(_, key)| a_keys.contains(key))
        .collect();
    let pairs = myers(&a_kept, &b_kept)?;
    let mut edits: Vec<_> = (0..prefix).map(|index| Edit::Equal(index, index)).collect();
    let (mut x, mut y) = (prefix, prefix);
    for (i, j) in pairs
        .into_iter()
        .map(|(i, j)| (a_kept[i].0 + prefix, b_kept[j].0 + prefix))
        .chain([(a_end, b_end)])
    {
        edits.extend((x..i).map(Edit::Delete));
        edits.extend((y..j).map(Edit::Insert));
        if i < a_end {
            edits.push(Edit::Equal(i, j));
        }
        x = i + 1;
        y = j + 1;
    }
    edits.extend((0..suffix).map(|index| Edit::Equal(a_end + index, b_end + index)));
    Ok(edits)
}

/// Compute only matched pairs. Frontier cells use u32 to keep the same memory
/// cap as the PHP packed trace. Each new frontier is checked before allocation.
fn myers(
    a: &[(usize, &Vec<u8>)],
    b: &[(usize, &Vec<u8>)],
) -> Result<Vec<(usize, usize)>, ShellError> {
    if a.is_empty() || b.is_empty() {
        return Ok(Vec::new());
    }
    let limit = a
        .len()
        .checked_add(b.len())
        .filter(|&len| u32::try_from(len).is_ok())
        .ok_or_else(diff_budget)?;
    let (n, m) = (a.len() as i64, b.len() as i64);
    let mut trace: Vec<Vec<u32>> = vec![vec![0]];
    let mut cells = 0;
    let mut work = 0;
    for step in 0..=limit {
        cells += step;
        if cells > MAX_TRACE_CELLS {
            return Err(diff_budget());
        }
        let d = step as i64;
        let previous = &trace[step];
        let mut current = Vec::with_capacity(step + 1);
        for k in (-d..=d).step_by(2) {
            let (left, right) = (traced(previous, d, k - 1), traced(previous, d, k + 1));
            let mut x = if move_down(k, d, left, right) {
                right.unwrap_or(0)
            } else {
                left.unwrap_or(0) + 1
            };
            let mut y = x - k;
            while x < n && y < m && a[x as usize].1 == b[y as usize].1 {
                x += 1;
                y += 1;
                work += 1;
            }
            work += 1;
            if work > MAX_WORK {
                return Err(diff_budget());
            }
            if x >= n && y >= m {
                return Ok(backtrack(&trace, n, m));
            }
            current.push(x as u32);
        }
        trace.push(current);
    }
    Ok(Vec::new())
}

fn diff_budget() -> ShellError {
    ShellError::hint(
        "diff: inputs too different to diff within budget.",
        "Compare smaller sections (head/sed -n) or use cmp/sha256sum to check equality.",
    )
}

fn traced(frontier: &[u32], depth: i64, k: i64) -> Option<i64> {
    let offset = k + depth - 1;
    if depth == 0 {
        return (k == 1).then_some(0);
    }
    if offset < 0 || offset % 2 != 0 {
        return None;
    }
    frontier.get((offset / 2) as usize).map(|&x| i64::from(x))
}

/// Tie-breaking is part of the diff format for repeated lines.
fn move_down(k: i64, d: i64, left: Option<i64>, right: Option<i64>) -> bool {
    k == -d || k != d && left.unwrap_or(-1) < right.unwrap_or(-1)
}

fn backtrack(trace: &[Vec<u32>], mut x: i64, mut y: i64) -> Vec<(usize, usize)> {
    let mut pairs = Vec::new();
    for (step, frontier) in trace.iter().enumerate().rev() {
        let d = step as i64;
        let k = x - y;
        let (left, right) = (traced(frontier, d, k - 1), traced(frontier, d, k + 1));
        let prev_k = if move_down(k, d, left, right) {
            k + 1
        } else {
            k - 1
        };
        let prev_x = traced(frontier, d, prev_k).unwrap_or(0);
        let prev_y = prev_x - prev_k;
        while x > prev_x && y > prev_y {
            x -= 1;
            y -= 1;
            pairs.push((x as usize, y as usize));
        }
        x = prev_x;
        y = prev_y;
    }
    pairs.reverse();
    pairs
}
