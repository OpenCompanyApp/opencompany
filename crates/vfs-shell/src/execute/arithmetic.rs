//! Numeric filters over shell operands or stdin. Operators are evaluated locally.

use super::{CommandContext, Result, Segment};
use crate::{
    CommandSpec, Options, ShellError, parse_options,
    printf::{PrintfValue, awk_printf, escapes},
};
use serde_json::json;

pub(super) fn dispatch(cx: &mut CommandContext<'_, '_>) -> Result<Segment> {
    let mut result = Segment {
        class: Some("read-transform"),
        ..Segment::default()
    };
    if cx.name == "seq" {
        result.stdout = seq(cx)?;
        return Ok(result);
    }
    let source = if cx.name == "bc" {
        if cx.has_stdin {
            std::str::from_utf8(cx.stdin)
                .map_err(|_| arithmetic_only())?
                .to_owned()
        } else {
            cx.argv
                .iter()
                .filter(|word| !matches!(word.as_str(), "-l" | "-q" | "-lq" | "-ql"))
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join(" ")
        }
    } else {
        cx.argv.join(" ")
    };
    if cx.name == "expr" {
        let value = evaluate(&source, &cx.run.budget)?;
        result.status = u8::from(value == "0");
        result.stdout = format!("{value}\n").into_bytes();
    } else {
        for expression in source
            .split(['\n', ';'])
            .map(str::trim)
            .filter(|s| !matches!(*s, "" | "quit"))
        {
            cx.run.budget.check_time()?;
            result
                .stdout
                .extend(evaluate(expression, &cx.run.budget)?.bytes());
            result.stdout.push(b'\n');
            cx.run.check_pipe(result.stdout.len())?;
        }
    }
    Ok(result)
}

/// Negative numeric operands must survive the shared option scanner.
pub(super) fn seq_options<'a>(
    spec: &'a CommandSpec,
    words: &'a [String],
    literal: &[bool],
) -> Result<Options<'a>> {
    let numeric: Vec<_> = words
        .iter()
        .enumerate()
        .map(|(i, word)| {
            literal.get(i).copied().unwrap_or(false) || word.trim().parse::<f64>().is_ok()
        })
        .collect();
    parse_options("seq", spec, words, &numeric, &[])
}

/// Bound both the number of generated values and the formatted byte stream.
fn seq(cx: &mut CommandContext<'_, '_>) -> Result<Vec<u8>> {
    let spec = cx
        .spec
        .ok_or_else(|| ShellError::invalid("Missing seq option contract."))?;
    let args = seq_options(spec, cx.argv, cx.literal)?;
    let invalid = || {
        ShellError::invalid("seq requires 1 to 3 numeric operands: seq [FIRST [INCREMENT]] LAST.")
    };
    let values: Vec<_> = args
        .operands
        .iter()
        .map(|raw| {
            raw.trim()
                .parse::<f64>()
                .ok()
                .filter(|n| n.is_finite())
                .ok_or_else(invalid)
        })
        .collect::<Result<_>>()?;
    let (start, step, end) = match values.as_slice() {
        [end] => (1., 1., *end),
        [start, end] => (*start, 1., *end),
        [start, step, end] => (*start, *step, *end),
        _ => return Err(invalid()),
    };
    if step == 0. {
        return Err(ShellError::invalid("seq increment must not be zero."));
    }
    let places = args
        .operands
        .iter()
        .filter_map(|raw| raw.split_once('.'))
        .map(|(_, fraction)| fraction.len())
        .max()
        .unwrap_or(0);
    let format = args.value("-f");
    let separator = args
        .value("-s")
        .map_or_else(|| vec![b'\n'], |raw| escapes(raw.as_bytes(), false).0);
    let mut rendered = Vec::new();
    let mut bytes = 0usize;
    for index in 0..=10_000 {
        cx.run.budget.check_time()?;
        let number = start + f64::from(index) * step;
        if (step > 0. && number > end + 1e-9) || (step < 0. && number < end - 1e-9) {
            break;
        }
        if index == 10_000 {
            return Err(ShellError::invalid(
                "seq output exceeds the VFS limit of 10000 values.",
            ));
        }
        let value = if let Some(format) = format {
            awk_printf(format.as_bytes(), &[PrintfValue::Float(number)])?
        } else {
            cx.run.check_pipe(places)?;
            format!("{number:.places$}").into_bytes()
        };
        bytes = bytes.saturating_add(value.len());
        cx.run.check_pipe(bytes)?;
        rendered.push(value);
    }
    let pad = if args.has("-w") && format.is_none() {
        rendered.iter().map(Vec::len).max().unwrap_or(0)
    } else {
        0
    };
    let mut stdout = Vec::new();
    if rendered.is_empty() {
        return Ok(stdout);
    }
    for (index, value) in rendered.into_iter().enumerate() {
        if index > 0 {
            cx.run
                .check_pipe(stdout.len().saturating_add(separator.len()))?;
            stdout.extend_from_slice(&separator);
        }
        let len = stdout.len().saturating_add(value.len().max(pad));
        cx.run.check_pipe(len)?;
        stdout.resize(stdout.len() + pad.saturating_sub(value.len()), b'0');
        stdout.extend(value);
    }
    cx.run.check_pipe(stdout.len().saturating_add(1))?;
    stdout.push(b'\n');
    Ok(stdout)
}

fn arithmetic_only() -> ShellError {
    ShellError::new(
        "unsupported",
        "Only numeric expressions (+ - * / % and parentheses) are supported.",
        json!({"suggestion":"Use awk 'BEGIN { print ... }' for richer math."}),
    )
}

/// Tokenize only the numeric expression language, then apply operator precedence.
fn evaluate(source: &str, budget: &crate::budget::ScriptBudget) -> Result<String> {
    if source.is_empty()
        || !source.bytes().all(|byte| {
            byte.is_ascii_digit() || byte.is_ascii_whitespace() || byte == b'.' || operator(byte)
        })
    {
        return Err(arithmetic_only());
    }
    let mut parser = Parser {
        tokens: Tokens(source).peekable(),
        budget,
    };
    let value = parser.expression(0, 0)?;
    if parser.tokens.peek().is_some() {
        return Err(ShellError::invalid("Invalid numeric expression."));
    }
    Ok(if value.fract() == 0. {
        (value as i64).to_string()
    } else {
        format!("{value:.10}")
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_owned()
    })
}

fn operator(byte: u8) -> bool {
    b"+-*/%()".contains(&byte)
}

/// Stream ASCII tokens so large piped expressions do not allocate one
/// reference per operator before they reach the depth or time limit.
struct Tokens<'a>(&'a str);

impl<'a> Iterator for Tokens<'a> {
    type Item = &'a str;

    fn next(&mut self) -> Option<Self::Item> {
        let source = self.0.trim_start_matches(|c: char| c.is_ascii_whitespace());
        let first = *source.as_bytes().first()?;
        let length = if operator(first) {
            1
        } else {
            source
                .bytes()
                .take_while(|byte| !operator(*byte) && !byte.is_ascii_whitespace())
                .count()
        };
        let (token, rest) = source.split_at(length);
        self.0 = rest;
        Some(token)
    }
}

/// Precedence parser with a fixed nesting limit for untrusted input.
struct Parser<'a, 'run> {
    tokens: std::iter::Peekable<Tokens<'a>>,
    budget: &'run crate::budget::ScriptBudget,
}

impl Parser<'_, '_> {
    fn expression(&mut self, minimum: u8, depth: usize) -> Result<f64> {
        if depth >= 128 {
            return Err(ShellError::invalid(
                "Numeric expression nesting limit exceeded.",
            ));
        }
        self.budget.check_time()?;
        let first = self
            .tokens
            .next()
            .ok_or_else(|| ShellError::invalid("Invalid numeric expression."))?;
        let mut left = match first {
            "+" => self.expression(3, depth + 1)?,
            "-" => -self.expression(3, depth + 1)?,
            "(" => {
                let value = self.expression(0, depth + 1)?;
                if self.tokens.next() != Some(")") {
                    return Err(ShellError::invalid("Unclosed numeric expression group."));
                }
                value
            }
            raw => {
                let number = raw.parse::<f64>().ok().filter(|_| {
                    raw.starts_with(|c: char| c.is_ascii_digit())
                        && raw.ends_with(|c: char| c.is_ascii_digit())
                });
                number.ok_or_else(|| ShellError::invalid("Invalid numeric expression."))?
            }
        };
        while let Some(operator) = self.tokens.peek().copied() {
            let priority = match operator {
                "+" | "-" => 1,
                "*" | "/" | "%" => 2,
                _ => break,
            };
            if priority < minimum {
                break;
            }
            self.tokens.next();
            let right = self.expression(priority + 1, depth + 1)?;
            left = match operator {
                "+" => left + right,
                "-" => left - right,
                "*" => left * right,
                _ if right == 0. => return Err(ShellError::invalid("Division by zero.")),
                "/" => left / right,
                _ => left % right,
            };
        }
        Ok(left)
    }
}
