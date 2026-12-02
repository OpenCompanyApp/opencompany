//! Builtin jq filters and output formats. All work is confined to the input
//! values and the interpreter's shared meter.

use super::{
    Id, MAX_ITEMS, State, Value, assert_items, extend, input, push, reserve,
    value::{Number, Object, sorted_keys},
};
use crate::{
    ShellError,
    transform::{Meter, Result, matches, regex},
};
use base64::{
    Engine,
    engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig},
};
use std::{cmp::Ordering, mem::size_of, rc::Rc};

const BUILTINS: &[&str] = &[
    "empty",
    "not",
    "length",
    "utf8bytelength",
    "keys",
    "keys_unsorted",
    "values",
    "has",
    "in",
    "map",
    "map_values",
    "select",
    "recurse",
    "add",
    "any",
    "all",
    "range",
    "floor",
    "ceil",
    "round",
    "abs",
    "sqrt",
    "tostring",
    "tonumber",
    "type",
    "ascii_downcase",
    "ascii_upcase",
    "ltrimstr",
    "rtrimstr",
    "trim",
    "ltrim",
    "rtrim",
    "startswith",
    "endswith",
    "split",
    "join",
    "test",
    "sub",
    "gsub",
    "contains",
    "inside",
    "flatten",
    "reverse",
    "sort",
    "sort_by",
    "group_by",
    "unique",
    "unique_by",
    "min",
    "max",
    "min_by",
    "max_by",
    "first",
    "last",
    "nth",
    "limit",
    "to_entries",
    "from_entries",
    "with_entries",
    "tojson",
    "fromjson",
    "error",
    "numbers",
    "strings",
    "booleans",
    "nulls",
    "arrays",
    "objects",
    "iterables",
    "scalars",
];

impl State<'_, '_> {
    /// Dispatch by arity, retaining the PHP capability diagnostics for
    /// unknown functions and arities.
    pub(super) fn call(&mut self, name: &str, args: &[Id], input: &Value) -> Result<Vec<Value>> {
        let result = match (name, args) {
            ("empty", []) => return Ok(Vec::new()),
            ("not", []) => Value::Bool(!input.truthy()),
            ("length", []) => match input {
                Value::Null => Value::int(0),
                Value::Bool(_) => return Err(ShellError::invalid("jq: boolean has no length.")),
                Value::Num(n) => Value::Num(n.absolute()),
                Value::Text(s) => {
                    self.scan(s)?;
                    Value::count(s.chars().count())
                }
                Value::Array(a) => Value::count(a.members.len()),
                Value::Object(o) => Value::count(o.members.len()),
            },
            ("utf8bytelength", []) => Value::count(input.string(name)?.len()),
            ("keys" | "keys_unsorted", []) => {
                let mut keys = Vec::new();
                if let Value::Array(a) = input {
                    reserve(&mut self.meter, &mut keys, a.members.len(), "expression")?;
                    keys.extend((0..a.members.len()).map(Value::count));
                } else {
                    let object = input.object(name)?;
                    reserve(&mut self.meter, &mut keys, object.len(), "expression")?;
                    if name == "keys" {
                        keys.extend(
                            sorted_keys(object, &mut self.meter)?
                                .into_iter()
                                .map(|key| Value::Text(key.clone())),
                        );
                    } else {
                        keys.extend(object.keys().map(|key| Value::Text(key.clone())));
                    }
                }
                Value::new_array(keys, &mut self.meter)?
            }
            ("values", []) => {
                return Ok((!matches!(input, Value::Null))
                    .then(|| input.clone())
                    .into_iter()
                    .collect());
            }
            ("has", [key]) => Value::Bool(input.has(&self.one(Some(*key), input)?, name)?),
            ("in", [object]) => Value::Bool(self.one(Some(*object), input)?.has(input, name)?),
            ("map", [filter]) => {
                let mut out = Vec::new();
                for item in input.members(name)? {
                    let results = self.eval(*filter, item)?;
                    extend(&mut self.meter, &mut out, results, "map")?;
                }
                Value::new_array(out, &mut self.meter)?
            }
            ("map_values", [filter]) => {
                if let Value::Array(a) = input {
                    let mut out = Vec::new();
                    reserve(&mut self.meter, &mut out, a.members.len(), "map_values")?;
                    for item in &a.members {
                        out.push(self.one(Some(*filter), item)?);
                    }
                    Value::new_array(out, &mut self.meter)?
                } else {
                    let object = input.object(name)?;
                    self.meter.allocate(object.len().saturating_mul(64))?;
                    let mut out = Object::with_capacity(object.len());
                    for (key, item) in object {
                        if let Some(value) = self.eval(*filter, item)?.into_iter().next() {
                            out.insert(key.clone(), value);
                        }
                    }
                    Value::new_object(out, &mut self.meter)?
                }
            }
            ("select", [predicate]) => {
                let mut out = self.eval(*predicate, input)?;
                out.retain(Value::truthy);
                out.fill(input.clone());
                return Ok(out);
            }
            ("recurse", []) => {
                let mut out = Vec::new();
                self.recurse(input, &mut out)?;
                return Ok(out);
            }
            ("add", []) => {
                let mut items = input.members(name)?;
                let mut out = items.next().cloned().unwrap_or_default();
                for item in items {
                    self.meter.work(1)?;
                    out = self.apply("+", &out, item)?;
                }
                out
            }
            ("any" | "all", []) => Value::Bool(self.quantify(name, None, input)?),
            ("any" | "all", [filter]) => Value::Bool(self.quantify(name, Some(*filter), input)?),
            ("range", [to]) => {
                let to = self.one(Some(*to), input)?.cast_int();
                return self.range(0, to);
            }
            ("range", [from, to]) => {
                let from = self.one(Some(*from), input)?.cast_int();
                let to = self.one(Some(*to), input)?.cast_int();
                return self.range(from, to);
            }
            ("floor" | "ceil" | "round" | "abs" | "sqrt", []) => {
                let n = input.number(name)?;
                let float = n.float();
                match name {
                    "abs" => Value::Num(n.absolute()),
                    "sqrt" => Value::Num(Number::Float(float.sqrt())),
                    _ if let Number::Int(n) = n => Value::int(n),
                    "floor" => Value::int(float.floor() as i64),
                    "ceil" => Value::int(float.ceil() as i64),
                    _ => Value::int(float.round() as i64),
                }
            }
            ("tostring", []) if matches!(input, Value::Text(_)) => input.clone(),
            ("tostring" | "tojson", []) => Value::text(self.encode(input, true)?),
            ("tonumber", []) => {
                if matches!(input, Value::Num(_)) {
                    input.clone()
                } else if let Value::Text(text) = input
                    && let Ok(value) =
                        Value::parse_number(text.trim_matches(|c: char| c.is_ascii_whitespace()))
                {
                    value
                } else {
                    return Err(ShellError::invalid(format!(
                        "jq: cannot parse {} as a number.",
                        self.encode(input, true)?
                    )));
                }
            }
            ("type", []) => Value::text(input.kind()),
            ("ascii_downcase" | "ascii_upcase", []) => {
                let text = input.string(name)?;
                self.grow(text.len(), name)?;
                Value::text(if name == "ascii_upcase" {
                    text.to_ascii_uppercase()
                } else {
                    text.to_ascii_lowercase()
                })
            }
            ("trim" | "ltrim" | "rtrim", []) => {
                let text = input.string(name)?;
                self.scan(text)?;
                let blank = |c: char| matches!(c, ' ' | '\t' | '\r' | '\n' | '\0' | '\x0b');
                self.text(
                    match name {
                        "ltrim" => text.trim_start_matches(blank),
                        "rtrim" => text.trim_end_matches(blank),
                        _ => text.trim_matches(blank),
                    },
                    name,
                )?
            }
            ("ltrimstr" | "rtrimstr", [filter]) => {
                let arg = self.one(Some(*filter), input)?;
                if let (Value::Text(text), Value::Text(arg)) = (input, arg) {
                    let part = if name == "ltrimstr" {
                        text.strip_prefix(arg.as_ref())
                    } else {
                        text.strip_suffix(arg.as_ref())
                    };
                    self.text(part.unwrap_or(text), name)?
                } else {
                    input.clone()
                }
            }
            ("startswith" | "endswith" | "split" | "join", [filter]) => {
                let arg = self.one(Some(*filter), input)?;
                let arg = self.scalar(&arg, false)?;
                match name {
                    "startswith" => Value::Bool(input.string(name)?.starts_with(&arg)),
                    "endswith" => Value::Bool(input.string(name)?.ends_with(&arg)),
                    "split" => self.split(input.string(name)?, &arg)?,
                    _ => Value::text(self.join(input, &arg)?),
                }
            }
            ("test" | "sub" | "gsub", [_, ..])
                if matches!(
                    (name, args.len()),
                    ("test", 1 | 2) | ("sub" | "gsub", 2 | 3)
                ) =>
            {
                self.regex_builtin(name, args, input)?
            }
            ("contains" | "inside", [filter]) => {
                let arg = self.one(Some(*filter), input)?;
                Value::Bool(if name == "contains" {
                    input.contains(&arg, &mut self.meter)?
                } else {
                    arg.contains(input, &mut self.meter)?
                })
            }
            ("flatten", [] | [_]) => {
                let depth = if args.is_empty() {
                    1_000
                } else {
                    self.one(args.first().copied(), input)?.cast_int()
                };
                let mut out = Vec::new();
                flatten(input.array(name)?, depth, &mut out, &mut self.meter)?;
                Value::new_array(out, &mut self.meter)?
            }
            ("reverse", []) => match input {
                Value::Text(s) => {
                    self.scan(s)?;
                    self.grow(s.len(), name)?;
                    Value::text(s.chars().rev().collect::<String>())
                }
                Value::Null => Value::new_array(Vec::new(), &mut self.meter)?,
                _ => {
                    let items = input.array(name)?;
                    let mut out = Vec::new();
                    reserve(&mut self.meter, &mut out, items.len(), name)?;
                    out.extend(items.iter().rev().cloned());
                    Value::new_array(out, &mut self.meter)?
                }
            },
            ("sort" | "unique" | "min" | "max", [])
            | ("sort_by" | "group_by" | "unique_by" | "min_by" | "max_by", [_]) => {
                self.order(name, args.first().copied(), input)?
            }
            ("first" | "last", []) => {
                let items = input.array(name)?;
                (if name == "first" {
                    items.first()
                } else {
                    items.last()
                })
                .cloned()
                .unwrap_or_default()
            }
            ("first" | "last", [filter]) => {
                let items = self.eval(*filter, input)?;
                return Ok(if name == "first" {
                    items.into_iter().next()
                } else {
                    items.into_iter().next_back()
                }
                .into_iter()
                .collect());
            }
            ("nth", [filter]) => {
                let index = self.one(Some(*filter), input)?.cast_int();
                input
                    .array(name)?
                    .get(index as usize)
                    .cloned()
                    .unwrap_or_default()
            }
            ("limit", [n, filter]) => {
                let mut items = self.eval(*filter, input)?;
                let n = self.one(Some(*n), input)?.cast_int().max(0);
                items.truncate(n as usize);
                return Ok(items);
            }
            ("to_entries", []) => {
                let entries = self.entries(input)?;
                Value::new_array(entries, &mut self.meter)?
            }
            ("from_entries", []) => self.build_object(input.array(name)?)?,
            ("with_entries", [filter]) => {
                let mut mapped = Vec::new();
                for entry in self.entries(input)? {
                    let results = self.eval(*filter, &entry)?;
                    extend(&mut self.meter, &mut mapped, results, "with_entries")?;
                }
                self.build_object(&mapped)?
            }
            ("fromjson", []) => {
                let mut values =
                    input::decode(input.string(name)?.as_bytes(), &mut self.meter, false).map_err(
                        |error| {
                            if error.message.starts_with("jq input is not valid JSON") {
                                ShellError::invalid("jq: fromjson input is not valid JSON.")
                            } else {
                                error
                            }
                        },
                    )?;
                let [value] = values.as_mut_slice() else {
                    return Err(ShellError::invalid("jq: fromjson input is not valid JSON."));
                };
                std::mem::take(value)
            }
            ("error", [] | [_]) => {
                let value = if args.is_empty() {
                    input.clone()
                } else {
                    self.one(args.first().copied(), input)?
                };
                let text = if let Value::Text(text) = value {
                    text.to_string()
                } else {
                    self.encode(&value, true)?
                };
                return Err(ShellError::invalid(format!("jq: error: {text}")));
            }
            (
                "numbers" | "strings" | "booleans" | "nulls" | "arrays" | "objects" | "iterables"
                | "scalars",
                [],
            ) => {
                let matches = match name {
                    "numbers" => matches!(input, Value::Num(_)),
                    "strings" => matches!(input, Value::Text(_)),
                    "booleans" => matches!(input, Value::Bool(_)),
                    "nulls" => matches!(input, Value::Null),
                    "arrays" => matches!(input, Value::Array(_)),
                    "objects" => matches!(input, Value::Object(_)),
                    "iterables" => matches!(input, Value::Array(_) | Value::Object(_)),
                    _ => !matches!(input, Value::Array(_) | Value::Object(_)),
                };
                return Ok(matches.then(|| input.clone()).into_iter().collect());
            }
            _ => {
                return Err(ShellError::new(
                    "unsupported",
                    format!(
                        "jq function {name}/{} is not supported in VFS jq.",
                        args.len()
                    ),
                    serde_json::json!({"supported_functions": BUILTINS, "hint": "Use Code Mode (code_exec) for JSON rewrites (del, assignment, reduce, variables)."}),
                ));
            }
        };
        Ok(vec![result])
    }

    fn quantify(&mut self, name: &str, filter: Option<Id>, input: &Value) -> Result<bool> {
        let any = name == "any";
        for value in input.members(name)? {
            self.meter.work(1)?;
            if let Some(filter) = filter {
                if self
                    .eval(filter, value)?
                    .iter()
                    .any(|value| value.truthy() == any)
                {
                    return Ok(any);
                }
            } else if value.truthy() == any {
                return Ok(any);
            }
        }
        Ok(!any)
    }

    fn range(&mut self, from: i64, to: i64) -> Result<Vec<Value>> {
        let count = if to > from {
            to.abs_diff(from).min(i64::MAX as u64)
        } else {
            0
        };
        assert_items(count, "range")?;
        let mut out = Vec::new();
        reserve(&mut self.meter, &mut out, count as usize, "range")?;
        out.extend((from..to).map(Value::int));
        Ok(out)
    }

    fn join(&mut self, input: &Value, sep: &str) -> Result<String> {
        let mut out = String::new();
        for (i, value) in input.members("join")?.enumerate() {
            if matches!(value, Value::Array(_) | Value::Object(_)) {
                return Err(ShellError::invalid(format!(
                    "jq: cannot join {}.",
                    value.kind()
                )));
            }
            let part = if matches!(value, Value::Null) {
                String::new()
            } else {
                self.scalar(value, true)?
            };
            self.append(&mut out, if i == 0 { "" } else { sep }, "join")?;
            self.append(&mut out, &part, "join")?;
            self.meter.work(1)?;
        }
        Ok(out)
    }

    /// Keep range/size failures out of optional filter error handling and
    /// check regex replacements before appending each matched segment.
    fn regex_builtin(&mut self, name: &str, args: &[Id], input: &Value) -> Result<Value> {
        let flag = if name == "test" { 1 } else { 2 };
        let flags = self.one(args.get(flag).copied(), input)?;
        let flags = self.scalar(&flags, false)?;
        let replacement = if name == "test" {
            String::new()
        } else {
            let value = self.one(args.get(1).copied(), input)?;
            self.scalar(&value, false)?
        };
        let pattern = self.one(args.first().copied(), input)?;
        let pattern = self.scalar(&pattern, false)?;
        self.meter
            .allocate(pattern.len().saturating_mul(32) + 128)?;
        let compiled = regex(&pattern, &flags).map_err(|_| {
            ShellError::invalid(format!("jq: invalid regular expression {pattern}."))
        })?;
        let text = input.string(name)?;
        self.scan(text)?;
        if name == "test" {
            return Ok(Value::Bool(
                compiled.is_match(text.as_bytes()).unwrap_or(false),
            ));
        }
        let mut out = String::new();
        let mut end = 0;
        let mut size = text.len();
        for matched in matches(&compiled, text) {
            self.meter.step()?;
            let matched = matched.map_err(|_| {
                ShellError::invalid(format!(
                    "jq: {name} regex failed to run (too complex or invalid)."
                ))
            })?;
            size = size
                .saturating_sub(matched.as_bytes().len())
                .saturating_add(replacement.len());
            if size > self.meter.ceiling {
                return Err(super::byte_error(self.meter.ceiling, name));
            }
            let prefix = String::from_utf8_lossy(&text.as_bytes()[end..matched.start()]);
            self.append(&mut out, &prefix, name)?;
            self.append(&mut out, &replacement, name)?;
            end = matched.end();
            if name != "gsub" && !flags.contains('g') {
                break;
            }
        }
        self.append(
            &mut out,
            &String::from_utf8_lossy(&text.as_bytes()[end..]),
            name,
        )?;
        Ok(Value::text(out))
    }

    /// Sort keys once, then apply stable ordering, grouping, or deduplication
    /// without re-running key filters for each comparator invocation.
    fn order(&mut self, name: &str, filter: Option<Id>, input: &Value) -> Result<Value> {
        let items = input.array(name)?;
        let count = items.len();
        self.meter
            .allocate(count.saturating_mul(size_of::<(Value, Value)>()))?;
        let mut keyed = Vec::with_capacity(count);
        for item in items {
            let key = if let Some(id) = filter {
                let mut keys = self.eval(id, item)?;
                if let [key] = keys.as_mut_slice() {
                    std::mem::take(key)
                } else {
                    Value::new_array(keys, &mut self.meter)?
                }
            } else {
                item.clone()
            };
            keyed.push((key, item.clone()));
        }
        let ordered = stable_order(&keyed, &mut self.meter)?;
        match name {
            "min" | "min_by" => {
                return Ok(ordered.first().map_or(Value::Null, |&i| keyed[i].1.clone()));
            }
            "max" | "max_by" => {
                return Ok(ordered.last().map_or(Value::Null, |&i| keyed[i].1.clone()));
            }
            _ => {}
        }
        let mut out = Vec::new();
        let mut group = Vec::new();
        let mut last: Option<usize> = None;
        for i in ordered {
            let (key, item) = &keyed[i];
            let fresh = if matches!(name, "sort" | "sort_by") {
                true
            } else if let Some(last) = last {
                !key.compare(&keyed[last].0, &mut self.meter)?.is_eq()
            } else {
                true
            };
            if name == "group_by" {
                if fresh && !group.is_empty() {
                    let array = Value::new_array(std::mem::take(&mut group), &mut self.meter)?;
                    push(&mut self.meter, &mut out, name, || Ok(array))?;
                }
                push(&mut self.meter, &mut group, name, || Ok(item.clone()))?;
            } else if fresh {
                push(&mut self.meter, &mut out, name, || Ok(item.clone()))?;
            }
            last = Some(i);
        }
        if !group.is_empty() {
            let array = Value::new_array(group, &mut self.meter)?;
            push(&mut self.meter, &mut out, name, || Ok(array))?;
        }
        Value::new_array(out, &mut self.meter)
    }

    fn entries(&mut self, input: &Value) -> Result<Vec<Value>> {
        let keys: Box<dyn Iterator<Item = (Value, &Value)>> = match input {
            Value::Array(a) => Box::new(
                a.members
                    .iter()
                    .enumerate()
                    .map(|(i, v)| (Value::count(i), v)),
            ),
            _ => Box::new(
                input
                    .object("to_entries")?
                    .iter()
                    .map(|(k, v)| (Value::Text(k.clone()), v)),
            ),
        };
        let mut out = Vec::new();
        let (key_name, value_name) = (Rc::<str>::from("key"), Rc::<str>::from("value"));
        for (key, value) in keys {
            self.meter.allocate(128)?;
            let entry = Value::new_object(
                Object::from([(key_name.clone(), key), (value_name.clone(), value.clone())]),
                &mut self.meter,
            )?;
            push(&mut self.meter, &mut out, "to_entries", || Ok(entry))?;
        }
        Ok(out)
    }

    fn build_object(&mut self, entries: &[Value]) -> Result<Value> {
        let mut out = Object::new();
        for entry in entries {
            self.meter.work(1)?;
            let missing = || ShellError::invalid("jq: from_entries needs objects with a \"key\".");
            let Value::Object(o) = entry else {
                return Err(missing());
            };
            let pick = |keys: &[&str]| {
                keys.iter()
                    .filter_map(|&key| o.members.get(key))
                    .find(|v| !matches!(v, Value::Null))
            };
            let key = pick(&["key", "k", "name", "Name", "Key"]).ok_or_else(missing)?;
            let key = self.scalar(key, true)?;
            let value = pick(&["value", "v", "Value"]).cloned().unwrap_or_default();
            self.meter.allocate(key.len().saturating_add(64))?;
            out.insert(Rc::from(key), value);
        }
        Value::new_object(out, &mut self.meter)
    }

    fn append(&mut self, out: &mut String, text: &str, name: &str) -> Result<()> {
        let size = out.len().saturating_add(text.len());
        if size > self.meter.ceiling {
            return Err(super::byte_error(self.meter.ceiling, name));
        }
        self.meter.allocate(text.len())?;
        out.push_str(text);
        Ok(())
    }

    fn scalar(&mut self, value: &Value, json_bool: bool) -> Result<String> {
        if let Value::Text(text) = value {
            self.meter.allocate(text.len())?;
            return Ok(text.to_string());
        }
        if matches!(value, Value::Array(_) | Value::Object(_)) {
            return self.encode(value, true);
        }
        value.scalar(json_bool, self.meter.ceiling)
    }

    /// Encode delimited, textual or binary representations within the
    /// content ceiling. Each escaped byte is counted before being appended.
    pub(super) fn format(&mut self, name: &str, input: &Value) -> Result<Value> {
        if name == "json" {
            return Ok(Value::text(self.encode(input, true)?));
        }
        if matches!(name, "csv" | "tsv") || (name == "sh" && matches!(input, Value::Array(_))) {
            let label = match name {
                "csv" => "@csv",
                "tsv" => "@tsv",
                _ => "@sh",
            };
            let items = input.array(label)?;
            let mut out = String::new();
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    self.append(
                        &mut out,
                        match name {
                            "csv" => ",",
                            "tsv" => "\t",
                            _ => " ",
                        },
                        name,
                    )?;
                }
                let text = self.format_scalar(item)?;
                self.escape(&mut out, &text, name, matches!(item, Value::Text(_)))?;
            }
            return Ok(Value::text(out));
        }
        if !matches!(name, "text" | "base64" | "base64d" | "uri" | "html" | "sh") {
            return Err(ShellError::unsupported(format!(
                "jq format @{name} is not supported in VFS jq."
            )));
        }
        let text = self.format_scalar(input)?;
        self.scan(&text)?;
        Ok(match name {
            "text" => Value::text(text),
            "base64" => {
                self.grow(text.len().div_ceil(3).saturating_mul(4), name)?;
                Value::text(base64::engine::general_purpose::STANDARD.encode(text))
            }
            "base64d" => {
                // PHP ignores non-base64 bytes when strict mode is disabled.
                self.grow(text.len(), name)?;
                let mut bytes: Vec<_> = text
                    .bytes()
                    .filter(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/'))
                    .collect();
                if bytes.len() % 4 == 1 {
                    bytes.pop();
                }
                let engine = GeneralPurpose::new(
                    &base64::alphabet::STANDARD,
                    GeneralPurposeConfig::new()
                        .with_decode_padding_mode(DecodePaddingMode::Indifferent)
                        .with_decode_allow_trailing_bits(true),
                );
                let decoded = engine.decode(bytes).unwrap_or_default();
                Value::text(String::from_utf8_lossy(&decoded).into_owned())
            }
            "uri" => {
                let mut out = String::new();
                for b in text.bytes() {
                    let hex = b"0123456789ABCDEF";
                    let encoded = [b'%', hex[(b >> 4) as usize], hex[(b & 15) as usize]];
                    let chunk = if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
                        &encoded[..0]
                    } else {
                        &encoded[..]
                    };
                    if chunk.is_empty() {
                        self.append(&mut out, char::from(b).encode_utf8(&mut [0; 4]), name)?;
                    } else if let Ok(chunk) = std::str::from_utf8(chunk) {
                        self.append(&mut out, chunk, name)?;
                    }
                }
                Value::text(out)
            }
            _ => {
                let mut out = String::new();
                self.escape(&mut out, &text, name, false)?;
                Value::text(out)
            }
        })
    }

    fn format_scalar(&mut self, input: &Value) -> Result<String> {
        if matches!(input, Value::Null) {
            Ok(String::new())
        } else {
            self.scalar(input, true)
        }
    }

    fn escape(&mut self, out: &mut String, text: &str, name: &str, string: bool) -> Result<()> {
        self.scan(text)?;
        let quote = match name {
            "csv" if string => "\"",
            "sh" => "'",
            _ => "",
        };
        self.append(out, quote, name)?;
        for c in text.chars() {
            let literal = &mut [0; 4];
            let piece = match (name, c) {
                ("csv", '"') if string => "\"\"",
                ("tsv", '\\') => "\\\\",
                ("tsv", '\t') => "\\t",
                ("tsv", '\n') => "\\n",
                ("tsv", '\r') => "\\r",
                ("html", '&') => "&amp;",
                ("html", '<') => "&lt;",
                ("html", '>') => "&gt;",
                ("html", '"') => "&quot;",
                ("html", '\'') => "&#039;",
                ("sh", '\'') => "'\\''",
                _ => c.encode_utf8(literal),
            };
            self.append(out, piece, name)?;
        }
        self.append(out, quote, name)
    }
}

/// Flatten recursively within the already-validated value depth.
fn flatten(items: &[Value], depth: i64, out: &mut Vec<Value>, meter: &mut Meter<'_>) -> Result<()> {
    for item in items {
        meter.work(1)?;
        if depth > 0
            && let Value::Array(a) = item
        {
            flatten(&a.members, depth - 1, out, meter)?;
        } else {
            push(meter, out, "flatten", || Ok(item.clone()))?;
        }
    }
    Ok(())
}

/// Stable, fallible mergesort over indices. A comparison can exhaust its
/// budget without changing sort order or continuing the remaining comparisons.
fn stable_order(items: &[(Value, Value)], meter: &mut Meter<'_>) -> Result<Vec<usize>> {
    let len = items.len();
    assert_items(len as u64, "sort")?;
    meter.allocate(len.min(MAX_ITEMS).saturating_mul(2 * size_of::<usize>()))?;
    let mut order: Vec<_> = (0..len).collect();
    let mut scratch = vec![0; len];
    let mut width = 1;
    while width < len {
        for start in (0..len).step_by(2 * width) {
            let middle = (start + width).min(len);
            let end = (middle + width).min(len);
            let (mut l, mut r) = (start, middle);
            for slot in &mut scratch[start..end] {
                meter.work(1)?;
                if l == middle
                    || (r < end
                        && items[order[l]].0.compare(&items[order[r]].0, meter)?
                            == Ordering::Greater)
                {
                    *slot = order[r];
                    r += 1;
                } else {
                    *slot = order[l];
                    l += 1;
                }
            }
        }
        std::mem::swap(&mut order, &mut scratch);
        width *= 2;
    }
    Ok(order)
}
