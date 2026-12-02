//! Bounded jq filters over JSON text streams. Programs and values cannot
//! access a mount, shell process or host environment.

mod builtins;
mod input;
mod parser;
mod value;

use self::value::{Object, Value, encode};
use crate::{
    ShellError,
    transform::{MAX_DEPTH, Meter, Result},
};
use std::{borrow::Cow, mem::size_of, rc::Rc};

const MAX_ITEMS: usize = 1_000_000;
const MAX_OUTPUTS: usize = 100_000;
type Id = usize;

enum Expr {
    Identity,
    Literal(Value),
    Recurse,
    Field(Id, String),
    Index(Id, Id),
    Slice(Id, Option<Id>, Option<Id>),
    Iterate(Id),
    Array(Option<Id>),
    Object(Vec<Entry>),
    Try(Id),
    Negate(Id),
    If(Id, Id, Option<Id>),
    Call(String, Vec<Id>),
    Binary(&'static str, Id, Id),
    Interpolate(Vec<Id>),
    Format(String),
}

struct Entry {
    key: Id,
    value: Id,
}

/// Compiled jq filter with a flat arena so even a long postfix chain has a
/// bounded drop stack. Evaluation separately checks active call depth.
pub(crate) struct Program {
    nodes: Vec<Expr>,
    root: Id,
}

/// Output and input flags owned by the jq command adapter.
pub(crate) struct OutputFlags {
    pub(crate) raw: bool,
    pub(crate) compact: bool,
    pub(crate) slurp: bool,
    pub(crate) null_input: bool,
    pub(crate) exit_status: bool,
    pub(crate) join: bool,
}

impl Program {
    /// Validate the program before decoding any VFS inputs.
    pub(crate) fn parse(source: &str) -> Result<Self> {
        parser::parse(source)
    }

    /// Evaluate each JSON input in order and bound both the intermediate
    /// streams and the encoded output. -e uses the final emitted value.
    pub(crate) fn run(
        &self,
        inputs: &[(String, Cow<'_, [u8]>)],
        flags: OutputFlags,
        mut meter: Meter<'_>,
    ) -> Result<(Vec<u8>, u8)> {
        let values = if flags.null_input {
            vec![Value::Null]
        } else {
            let mut values = Vec::new();
            for (_, bytes) in inputs {
                let decoded = input::decode(bytes, &mut meter, true)?;
                extend(&mut meter, &mut values, decoded, "input")?;
            }
            if flags.slurp {
                vec![Value::new_array(values, &mut meter)?]
            } else {
                values
            }
        };
        let mut state = State {
            nodes: &self.nodes,
            meter,
            depth: 0,
        };
        let mut output = Vec::new();
        let mut last = None;
        let ceiling = state.meter.ceiling;
        let mut bytes = 0_usize;
        for value in values {
            let stream = state.eval(self.root, &value)?;
            if stream.len() > MAX_OUTPUTS {
                return Err(ShellError::invalid(
                    "jq produced too many results for the VFS budget.",
                ));
            }
            for result in stream {
                state.meter.work(1)?;
                let encoded = match &result {
                    Value::Text(text) if flags.raw || flags.join => Cow::Borrowed(text.as_ref()),
                    _ => Cow::Owned(state.encode(&result, flags.compact)?),
                };
                bytes = bytes.saturating_add(encoded.len()).saturating_add(1);
                if bytes > ceiling {
                    return Err(ShellError::new(
                        "invalid_request",
                        format!("jq output would exceed {ceiling} bytes."),
                        serde_json::json!({"max_bytes": ceiling, "hint": "Select less, or redirect a smaller result."}),
                    ));
                }
                output.extend_from_slice(encoded.as_bytes());
                if !flags.join {
                    output.push(b'\n');
                }
                last = Some(result.truthy());
            }
        }
        let status = if flags.exit_status {
            match last {
                None => 4,
                Some(false) => 1,
                Some(true) => 0,
            }
        } else {
            0
        };
        Ok((output, status))
    }
}

struct State<'p, 'm> {
    nodes: &'p [Expr],
    meter: Meter<'m>,
    depth: usize,
}

impl State<'_, '_> {
    fn eval(&mut self, id: Id, input: &Value) -> Result<Vec<Value>> {
        if self.depth >= MAX_DEPTH {
            return Err(ShellError::invalid("jq expression nested too deeply."));
        }
        self.meter.step()?;
        self.depth += 1;
        let result = self.eval_node(&self.nodes[id], input);
        self.depth -= 1;
        result
    }

    /// Evaluate a node to a bounded stream. Optional filters can drop
    /// language errors, but cannot swallow a resource or capability error.
    fn eval_node(&mut self, expr: &Expr, input: &Value) -> Result<Vec<Value>> {
        Ok(match expr {
            Expr::Identity => vec![input.clone()],
            Expr::Literal(value) => vec![value.clone()],
            Expr::Recurse => {
                let mut out = Vec::new();
                self.recurse(input, &mut out)?;
                out
            }
            Expr::Field(target, key) => self
                .eval(*target, input)?
                .iter()
                .map(|value| value.field(key))
                .collect::<Result<_>>()?,
            Expr::Index(target, index) => {
                let mut out = Vec::new();
                for value in self.eval(*target, input)? {
                    for key in self.eval(*index, input)? {
                        push(&mut self.meter, &mut out, "expression", || {
                            value.index(&key)
                        })?;
                    }
                }
                out
            }
            Expr::Slice(target, start, end) => {
                let mut out = Vec::new();
                for value in self.eval(*target, input)? {
                    let start = self.one(*start, input)?;
                    let end = self.one(*end, input)?;
                    let slice = self.slice(value, start, end)?;
                    push(&mut self.meter, &mut out, "expression", || Ok(slice))?;
                }
                out
            }
            Expr::Iterate(target) => {
                let mut out = Vec::new();
                for value in self.eval(*target, input)? {
                    let members = match &value {
                        Value::Array(a) => a.members.len(),
                        Value::Object(o) => o.members.len(),
                        _ => {
                            return Err(ShellError::invalid(format!(
                                "jq: cannot iterate over {}.",
                                value.kind()
                            )));
                        }
                    };
                    reserve(&mut self.meter, &mut out, members, "expression")?;
                    out.extend(value.members("iterate")?.cloned());
                }
                out
            }
            Expr::Try(id) => optional(self.eval(*id, input))?,
            Expr::Array(inner) => {
                let items = inner
                    .map(|id| self.eval(id, input))
                    .transpose()?
                    .unwrap_or_default();
                vec![Value::new_array(items, &mut self.meter)?]
            }
            Expr::Object(entries) => self.construct(entries, input)?,
            Expr::Negate(id) => {
                let mut items = self.eval(*id, input)?;
                for value in &mut items {
                    if let Value::Num(n) = value {
                        *n = n.negated();
                    } else {
                        return Err(ShellError::invalid(format!(
                            "jq: cannot negate {}.",
                            value.kind()
                        )));
                    }
                }
                items
            }
            Expr::If(cond, yes, no) => {
                let mut out = Vec::new();
                for condition in self.eval(*cond, input)? {
                    let branch = if condition.truthy() { Some(*yes) } else { *no };
                    let values = if let Some(id) = branch {
                        self.eval(id, input)?
                    } else {
                        vec![input.clone()]
                    };
                    extend(&mut self.meter, &mut out, values, "expression")?;
                }
                out
            }
            Expr::Call(name, args) => self.call(name, args, input)?,
            Expr::Binary(op, left, right) => self.binary(op, *left, *right, input)?,
            Expr::Interpolate(parts) => self.interpolate(parts, input)?,
            Expr::Format(name) => vec![self.format(name, input)?],
        })
    }

    fn one(&mut self, id: Option<Id>, input: &Value) -> Result<Value> {
        Ok(id
            .map(|id| self.eval(id, input))
            .transpose()?
            .and_then(|values| values.into_iter().next())
            .unwrap_or_default())
    }

    fn binary(&mut self, op: &str, left: Id, right: Id, input: &Value) -> Result<Vec<Value>> {
        let mut out = Vec::new();
        match op {
            "|" => {
                for value in self.eval(left, input)? {
                    let results = self.eval(right, &value)?;
                    extend(&mut self.meter, &mut out, results, "expression")?;
                }
            }
            "," => {
                out = self.eval(left, input)?;
                let tail = self.eval(right, input)?;
                extend(&mut self.meter, &mut out, tail, "expression")?;
            }
            "//" => {
                out = optional(self.eval(left, input))?;
                out.retain(Value::truthy);
                if out.is_empty() {
                    out = self.eval(right, input)?;
                }
            }
            "and" | "or" => {
                for value in self.eval(left, input)? {
                    let truth = value.truthy();
                    if truth == (op == "or") {
                        push(&mut self.meter, &mut out, "expression", || {
                            Ok(Value::Bool(truth))
                        })?;
                    } else {
                        let values = self.eval(right, input)?;
                        reserve(&mut self.meter, &mut out, values.len(), "expression")?;
                        out.extend(values.into_iter().map(|value| Value::Bool(value.truthy())));
                    }
                }
            }
            _ => {
                // Binary arithmetic and comparison traverse right values first.
                let rights = self.eval(right, input)?;
                if !rights.is_empty() {
                    let lefts = self.eval(left, input)?;
                    for right in &rights {
                        reserve(&mut self.meter, &mut out, lefts.len(), "expression")?;
                        for left in &lefts {
                            out.push(self.apply(op, left, right)?);
                        }
                    }
                }
            }
        }
        Ok(out)
    }

    /// Build a cartesian product of the entry streams, checking the aggregate
    /// count and map slots before copying each successive partial object.
    fn construct(&mut self, entries: &[Entry], input: &Value) -> Result<Vec<Value>> {
        let mut out = vec![Object::new()];
        for entry in entries {
            let keys = self.eval(entry.key, input)?;
            let values = self.eval(entry.value, input)?;
            let count = out
                .len()
                .saturating_mul(keys.len())
                .saturating_mul(values.len());
            assert_items(count as u64, "expression")?;
            self.meter.work(count)?;
            let mut next = Vec::new();
            for object in out {
                for key in &keys {
                    let Value::Text(key) = key else {
                        return Err(ShellError::invalid(format!(
                            "jq: object keys must be strings, got {}.",
                            key.kind()
                        )));
                    };
                    for value in &values {
                        self.meter.allocate(
                            (object.len() + 1).saturating_mul(64) + size_of::<Object>(),
                        )?;
                        self.meter.work(object.len())?;
                        let mut copy = object.clone();
                        copy.insert(key.clone(), value.clone());
                        next.push(copy);
                    }
                }
            }
            out = next;
        }
        out.into_iter()
            .map(|object| Value::new_object(object, &mut self.meter))
            .collect()
    }

    fn slice(&mut self, value: Value, start: Value, end: Value) -> Result<Value> {
        let range = |len: usize| {
            let offset = |n: i64| {
                if n < 0 {
                    (len as i64).saturating_add(n).max(0) as usize
                } else {
                    (n as usize).min(len)
                }
            };
            let start = offset(start.cast_int());
            let end = if matches!(end, Value::Null) {
                len
            } else {
                offset(end.cast_int())
            };
            start..end.max(start)
        };
        if let Value::Text(text) = value {
            self.scan(&text)?;
            let range = range(text.chars().count());
            let (start, end) = (
                text.char_indices()
                    .nth(range.start)
                    .map_or(text.len(), |(i, _)| i),
                text.char_indices()
                    .nth(range.end)
                    .map_or(text.len(), |(i, _)| i),
            );
            return self.text(&text[start..end], "slice");
        }
        if matches!(value, Value::Null) {
            return Ok(value);
        }
        let items = value.array("slice")?;
        let items = &items[range(items.len())];
        self.meter
            .allocate(items.len().saturating_mul(size_of::<Value>()))?;
        Value::new_array(items.to_vec(), &mut self.meter)
    }

    fn recurse(&mut self, value: &Value, out: &mut Vec<Value>) -> Result<()> {
        push(&mut self.meter, out, "..", || Ok(value.clone()))?;
        if let Ok(members) = value.members("..") {
            for member in members {
                self.recurse(member, out)?;
            }
        }
        Ok(())
    }

    /// Interpolation is a cartesian product; check each string before copying.
    fn interpolate(&mut self, parts: &[Id], input: &Value) -> Result<Vec<Value>> {
        let mut prefixes = vec![Rc::<str>::from("")];
        for part in parts {
            let values = self.eval(*part, input)?;
            let mut next = Vec::new();
            let count = prefixes.len().saturating_mul(values.len());
            assert_items(count as u64, "expression")?;
            self.meter.work(count)?;
            self.meter
                .allocate(count.saturating_mul(size_of::<Rc<str>>()))?;
            for prefix in &prefixes {
                for value in &values {
                    let part = match value {
                        Value::Text(text) => Cow::Borrowed(text.as_ref()),
                        _ => Cow::Owned(self.encode(value, true)?),
                    };
                    next.push(self.concat(prefix, &part, "string interpolation")?);
                }
            }
            prefixes = next;
        }
        Ok(prefixes.into_iter().map(Value::Text).collect())
    }

    /// Handle arithmetic for the dialect's operand types and jq's total-order
    /// comparisons. Array/object operations share unchanged child values.
    fn apply(&mut self, op: &str, left: &Value, right: &Value) -> Result<Value> {
        if matches!(op, "==" | "!=" | "<" | "<=" | ">" | ">=") {
            let order = left.compare(right, &mut self.meter)?;
            return Ok(Value::Bool(match op {
                "==" => order.is_eq(),
                "!=" => order.is_ne(),
                "<" => order.is_lt(),
                "<=" => order.is_le(),
                ">" => order.is_gt(),
                _ => order.is_ge(),
            }));
        }
        if op == "+" && matches!(left, Value::Null) {
            return Ok(right.clone());
        }
        if op == "+" && matches!(right, Value::Null) {
            return Ok(left.clone());
        }
        if let (Value::Num(a), Value::Num(b)) = (left, right) {
            return Ok(match op {
                "/" if b.float() == 0.0 => {
                    return Err(ShellError::invalid("jq: division by zero."));
                }
                "%" if b.int() == 0 => return Err(modulo_error()),
                "%" => Value::int(a.int().checked_rem(b.int()).unwrap_or(0)),
                _ => Value::Num(a.arithmetic(*b, op)),
            });
        }
        Ok(match (op, left, right) {
            ("+", Value::Text(a), Value::Text(b)) => Value::Text(self.concat(a, b, "string")?),
            ("/", Value::Text(a), Value::Text(b)) => self.split(a, b)?,
            ("+", Value::Array(l), Value::Array(r)) => {
                let mut out = Vec::new();
                let count = l.members.len() + r.members.len();
                reserve(&mut self.meter, &mut out, count, "array")?;
                out.extend(l.members.iter().chain(&r.members).cloned());
                Value::new_array(out, &mut self.meter)?
            }
            ("-", Value::Array(l), Value::Array(r)) => {
                let mut out = Vec::new();
                'keep: for item in &l.members {
                    for remove in &r.members {
                        if item.compare(remove, &mut self.meter)?.is_eq() {
                            continue 'keep;
                        }
                    }
                    push(&mut self.meter, &mut out, "array", || Ok(item.clone()))?;
                }
                Value::new_array(out, &mut self.meter)?
            }
            ("+" | "*", Value::Object(l), Value::Object(r)) => {
                self.merge(&l.members, &r.members, op == "*")?
            }
            ("%", _, _) => return Err(modulo_error()),
            (op, _, _) => {
                let action = match op {
                    "+" => "added",
                    "-" => "subtracted",
                    "*" => "multiplied",
                    _ => "divided",
                };
                return Err(ShellError::invalid(format!(
                    "jq: {} and {} cannot be {action}.",
                    left.kind(),
                    right.kind()
                )));
            }
        })
    }

    fn merge(&mut self, left: &Object, right: &Object, deep: bool) -> Result<Value> {
        let count = left.len().saturating_add(right.len());
        self.meter.work(count)?;
        self.meter.allocate(count.saturating_mul(64))?;
        let mut merged = left.clone();
        for (key, value) in right {
            let value = match (merged.get(key), value) {
                (Some(Value::Object(a)), Value::Object(b)) if deep => {
                    self.merge(&a.members, &b.members, true)?
                }
                _ => value.clone(),
            };
            merged.insert(key.clone(), value);
        }
        Value::new_object(merged, &mut self.meter)
    }

    fn split(&mut self, text: &str, separator: &str) -> Result<Value> {
        self.scan(text)?;
        let mut out = Vec::new();
        if !text.is_empty() {
            if separator.is_empty() {
                for ch in text.chars() {
                    let value = self.text(ch.encode_utf8(&mut [0; 4]), "split")?;
                    push(&mut self.meter, &mut out, "split", || Ok(value))?;
                }
            } else {
                for part in text.split(separator) {
                    let value = self.text(part, "split")?;
                    push(&mut self.meter, &mut out, "split", || Ok(value))?;
                }
            }
        }
        Value::new_array(out, &mut self.meter)
    }

    fn concat(&mut self, left: &str, right: &str, what: &str) -> Result<Rc<str>> {
        let size = left.len().saturating_add(right.len());
        self.grow(size, what)?;
        let mut text = String::with_capacity(size);
        text.push_str(left);
        text.push_str(right);
        Ok(Rc::from(text))
    }

    fn text(&mut self, text: &str, what: &str) -> Result<Value> {
        self.grow(text.len(), what)?;
        Ok(Value::text(text))
    }

    fn grow(&mut self, size: usize, what: &str) -> Result<()> {
        let ceiling = self.meter.ceiling;
        if size > ceiling {
            return Err(byte_error(ceiling, what));
        }
        self.meter.allocate(size.saturating_add(16))
    }

    /// Meter repeated serialization even when a downstream filter drops it.
    fn encode(&mut self, value: &Value, compact: bool) -> Result<String> {
        self.meter.work(value.size().div_ceil(128))?;
        let encoded = encode(value, compact, self.meter.ceiling)?;
        self.meter.allocate(encoded.len())?;
        Ok(encoded)
    }

    fn scan(&mut self, text: &str) -> Result<()> {
        self.meter.work(text.len().div_ceil(128))
    }
}

fn modulo_error() -> ShellError {
    ShellError::invalid("jq: % requires two numbers and a non-zero divisor.")
}

fn invalid_json() -> ShellError {
    ShellError::hint(
        "jq input is not valid JSON.",
        "Check the input with cat; jq accepts one JSON document, NDJSON, or concatenated documents.",
    )
}

fn unsupported(message: impl Into<String>, hint: &str) -> ShellError {
    ShellError::new("unsupported", message, serde_json::json!({"hint": hint}))
}

fn byte_error(max: usize, what: &str) -> ShellError {
    ShellError::new(
        "invalid_request",
        format!("jq {what} would exceed {max} bytes."),
        serde_json::json!({"max_bytes": max}),
    )
}

fn assert_items(count: u64, what: &str) -> Result<()> {
    if count > MAX_ITEMS as u64 {
        Err(ShellError::hint(
            format!("jq {what} would produce {count} values; the VFS limit is {MAX_ITEMS}."),
            "Narrow the input or use limit/first on a smaller range.",
        ))
    } else {
        Ok(())
    }
}

fn optional(result: Result<Vec<Value>>) -> Result<Vec<Value>> {
    match result {
        Err(error) if error.code == "invalid_request" && error.message.starts_with("jq: ") => {
            Ok(Vec::new())
        }
        other => other,
    }
}

/// Check the next complete batch before attempting to allocate its slots.
fn reserve(
    meter: &mut Meter<'_>,
    out: &mut Vec<Value>,
    additional: usize,
    what: &str,
) -> Result<()> {
    assert_items(out.len().saturating_add(additional) as u64, what)?;
    meter.work(additional)?;
    meter.allocate(additional.saturating_mul(size_of::<Value>()))?;
    out.reserve(additional);
    Ok(())
}

fn push(
    meter: &mut Meter<'_>,
    out: &mut Vec<Value>,
    what: &str,
    value: impl FnOnce() -> Result<Value>,
) -> Result<()> {
    reserve(meter, out, 1, what)?;
    out.push(value()?);
    Ok(())
}

fn extend(
    meter: &mut Meter<'_>,
    out: &mut Vec<Value>,
    values: Vec<Value>,
    what: &str,
) -> Result<()> {
    reserve(meter, out, values.len(), what)?;
    out.extend(values);
    Ok(())
}
