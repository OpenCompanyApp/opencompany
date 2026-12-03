//! Immutable jq values preserve object insertion order, share subtrees between
//! streams, and cache their depth and logical size for bounded construction.

use crate::{
    ShellError,
    transform::{MAX_DEPTH, Meter, Result},
};
use indexmap::IndexMap;
use serde::Serialize;
use std::{cmp::Ordering, io, rc::Rc};

use super::assert_items;

pub(super) type Object = IndexMap<Rc<str>, Value>;

#[derive(Clone, Copy)]
pub(super) enum Number {
    Int(i64),
    Float(f64),
}

impl Number {
    pub(super) fn float(self) -> f64 {
        match self {
            Self::Int(n) => n as f64,
            Self::Float(n) => n,
        }
    }

    pub(super) fn int(self) -> i64 {
        match self {
            Self::Int(n) => n,
            Self::Float(n) => n as i64,
        }
    }

    /// Keep PHP integer arithmetic exact until it overflows the signed range.
    pub(super) fn arithmetic(self, rhs: Self, op: &str) -> Self {
        if let (Self::Int(a), Self::Int(b)) = (self, rhs) {
            let exact = match op {
                "+" => a.checked_add(b),
                "-" => a.checked_sub(b),
                "*" => a.checked_mul(b),
                _ => None,
            };
            if let Some(n) = exact {
                return Self::Int(n);
            }
        }
        let a = self.float();
        let b = rhs.float();
        Self::Float(match op {
            "+" => a + b,
            "-" => a - b,
            "*" => a * b,
            _ => a / b,
        })
    }

    pub(super) fn negated(self) -> Self {
        match self {
            Self::Int(n) if let Some(neg) = n.checked_neg() => Self::Int(neg),
            _ => Self::Float(-self.float()),
        }
    }

    pub(super) fn absolute(self) -> Self {
        if self.float().is_sign_negative() {
            self.negated()
        } else {
            self
        }
    }

    /// Compare mixed integer/double pairs without rounding the integer first.
    fn cmp(self, other: Self) -> Ordering {
        match (self, other) {
            (Self::Int(a), Self::Int(b)) => a.cmp(&b),
            (Self::Int(a), Self::Float(b)) if (i64::MIN as f64..i64::MAX as f64).contains(&b) => a
                .cmp(&(b as i64))
                .then_with(|| (a as f64).partial_cmp(&b).unwrap_or(Ordering::Equal)),
            (Self::Int(_), Self::Float(b)) if b >= i64::MAX as f64 => Ordering::Less,
            (Self::Float(_), Self::Int(_)) => other.cmp(self).reverse(),
            _ => self
                .float()
                .partial_cmp(&other.float())
                .unwrap_or_else(|| self.float().total_cmp(&other.float())),
        }
    }
}

pub(super) struct Container<T> {
    pub(super) members: T,
    depth: usize,
    size: usize,
}

#[derive(Clone, Default)]
pub(super) enum Value {
    #[default]
    Null,
    Bool(bool),
    Num(Number),
    Text(Rc<str>),
    Array(Rc<Container<Vec<Value>>>),
    Object(Rc<Container<Object>>),
}

impl Value {
    pub(super) fn text(value: impl Into<Rc<str>>) -> Self {
        Self::Text(value.into())
    }
    pub(super) fn int(value: i64) -> Self {
        Self::Num(Number::Int(value))
    }
    pub(super) fn count(value: usize) -> Self {
        Self::int(value as i64)
    }

    pub(super) fn parse_number(text: &str) -> Result<Self> {
        if let Ok(n) = text.parse::<i64>() {
            return Ok(Self::int(n));
        }
        let number = text
            .parse::<f64>()
            .map_err(|_| ShellError::invalid("jq: invalid number."))?;
        Ok(Self::Num(Number::Float(number)))
    }

    pub(super) fn truthy(&self) -> bool {
        !matches!(self, Self::Null | Self::Bool(false))
    }

    fn rank(&self) -> u8 {
        match self {
            Self::Null => 0,
            Self::Bool(false) => 1,
            Self::Bool(true) => 2,
            Self::Num(_) => 3,
            Self::Text(_) => 4,
            Self::Array(_) => 5,
            Self::Object(_) => 6,
        }
    }

    pub(super) fn kind(&self) -> &'static str {
        match self {
            Self::Null => "null",
            Self::Bool(_) => "boolean",
            Self::Num(_) => "number",
            Self::Text(_) => "string",
            Self::Array(_) => "array",
            Self::Object(_) => "object",
        }
    }

    pub(super) fn mismatch(&self, name: &str, expected: &str) -> ShellError {
        ShellError::invalid(format!(
            "jq: {name} requires {expected}, got {}.",
            self.kind()
        ))
    }

    pub(super) fn array(&self, name: &str) -> Result<&[Self]> {
        if let Self::Array(a) = self {
            Ok(&a.members)
        } else {
            Err(self.mismatch(name, "an array"))
        }
    }

    pub(super) fn object(&self, name: &str) -> Result<&Object> {
        if let Self::Object(a) = self {
            Ok(&a.members)
        } else {
            Err(self.mismatch(name, "an object"))
        }
    }

    pub(super) fn string(&self, name: &str) -> Result<&str> {
        if let Self::Text(s) = self {
            Ok(s)
        } else {
            Err(self.mismatch(name, "a string"))
        }
    }

    pub(super) fn number(&self, name: &str) -> Result<Number> {
        if let Self::Num(n) = self {
            Ok(*n)
        } else {
            Err(self.mismatch(name, "a number"))
        }
    }

    /// PHP casts scalar builtin arguments to integer, with null and false zero.
    pub(super) fn cast_int(&self) -> i64 {
        match self {
            Self::Num(n) => n.int(),
            Self::Bool(v) => i64::from(*v),
            Self::Text(s) => {
                let s = s.trim_start_matches(|c: char| c.is_ascii_whitespace());
                let sign = usize::from(s.starts_with(['-', '+']));
                let end = sign + crate::transform::decimal_prefix(&s.as_bytes()[sign..]);
                match Self::parse_number(&s[..end]) {
                    Ok(Self::Num(n)) => n.int(),
                    _ => 0,
                }
            }
            Self::Array(a) => i64::from(!a.members.is_empty()),
            Self::Object(_) => 1,
            Self::Null => 0,
        }
    }

    pub(super) fn members(&self, name: &str) -> Result<Box<dyn Iterator<Item = &Self> + '_>> {
        match self {
            Self::Array(a) => Ok(Box::new(a.members.iter())),
            Self::Object(o) => Ok(Box::new(o.members.values())),
            _ => Err(self.mismatch(name, "an array or object")),
        }
    }

    pub(super) fn field(&self, key: &str) -> Result<Self> {
        match self {
            Self::Null => Ok(Self::Null),
            Self::Object(o) => Ok(o.members.get(key).cloned().unwrap_or_default()),
            _ => Err(ShellError::invalid(format!(
                "jq: cannot index {} with \"{key}\".",
                self.kind()
            ))),
        }
    }

    pub(super) fn index(&self, key: &Self) -> Result<Self> {
        match key {
            Self::Text(key) => self.field(key),
            Self::Num(Number::Int(n)) => self.numeric_index(*n),
            Self::Num(Number::Float(n)) => self.numeric_index(n.floor() as i64),
            _ => Err(ShellError::invalid(format!(
                "jq: cannot index {} with {}.",
                self.kind(),
                key.kind()
            ))),
        }
    }

    fn numeric_index(&self, index: i64) -> Result<Self> {
        match self {
            Self::Null => Ok(Self::Null),
            Self::Array(a) => {
                let index = if index < 0 {
                    index.saturating_add(a.members.len() as i64)
                } else {
                    index
                };
                Ok(usize::try_from(index)
                    .ok()
                    .and_then(|i| a.members.get(i))
                    .cloned()
                    .unwrap_or_default())
            }
            _ => Err(ShellError::invalid(format!(
                "jq: cannot index {} with a number.",
                self.kind()
            ))),
        }
    }

    pub(super) fn has(&self, key: &Self, name: &str) -> Result<bool> {
        if let Self::Array(a) = self {
            return Ok(
                matches!(key, Self::Num(Number::Int(i)) if *i >= 0 && (*i as usize) < a.members.len()),
            );
        }
        let key = key.scalar(false, usize::MAX)?;
        Ok(self.object(name)?.contains_key(key.as_str()))
    }

    fn depth(&self) -> usize {
        match self {
            Self::Array(a) => a.depth,
            Self::Object(o) => o.depth,
            _ => 0,
        }
    }

    pub(super) fn size(&self) -> usize {
        match self {
            Self::Array(a) => a.size,
            Self::Object(o) => o.size,
            Self::Text(s) => s.len() + 2,
            _ => 1,
        }
    }

    /// Name the large-array error before allocating slots. Cached subtree
    /// weights also catch exponential logical growth through shared children.
    pub(super) fn new_array(members: Vec<Self>, meter: &mut Meter<'_>) -> Result<Self> {
        assert_items(members.len() as u64, "array")?;
        let container = container(members.iter().map(|value| (0, value)), meter)?;
        Ok(Self::Array(Rc::new(Container {
            members,
            depth: container.0,
            size: container.1,
        })))
    }

    pub(super) fn new_object(members: Object, meter: &mut Meter<'_>) -> Result<Self> {
        assert_items(members.len() as u64, "object")?;
        let container = container(
            members.iter().map(|(key, value)| (key.len() + 3, value)),
            meter,
        )?;
        Ok(Self::Object(Rc::new(Container {
            members,
            depth: container.0,
            size: container.1,
        })))
    }

    pub(super) fn scalar(&self, json_bool: bool, ceiling: usize) -> Result<String> {
        Ok(match self {
            Self::Null if !json_bool => String::new(),
            Self::Bool(false) if !json_bool => String::new(),
            Self::Bool(true) if !json_bool => "1".into(),
            Self::Text(s) => s.to_string(),
            _ => encode(self, true, ceiling)?,
        })
    }

    /// Compare in jq's total type order. Charge nested comparisons so sort,
    /// membership and recursive containment can share the caller's budget.
    pub(super) fn compare(&self, rhs: &Self, meter: &mut Meter<'_>) -> Result<Ordering> {
        meter.work(1)?;
        let order = self.rank().cmp(&rhs.rank());
        if !order.is_eq() {
            return Ok(order);
        }
        Ok(match (self, rhs) {
            (Self::Num(a), Self::Num(b)) => a.cmp(*b),
            (Self::Text(a), Self::Text(b)) => {
                if Rc::ptr_eq(a, b) {
                    Ordering::Equal
                } else {
                    meter.work(a.len().min(b.len()).div_ceil(128))?;
                    a.cmp(b)
                }
            }
            (Self::Array(a), Self::Array(b)) => {
                if Rc::ptr_eq(a, b) {
                    return Ok(Ordering::Equal);
                }
                for (a, b) in a.members.iter().zip(&b.members) {
                    let order = a.compare(b, meter)?;
                    if !order.is_eq() {
                        return Ok(order);
                    }
                }
                a.members.len().cmp(&b.members.len())
            }
            (Self::Object(a), Self::Object(b)) => {
                if Rc::ptr_eq(a, b) {
                    return Ok(Ordering::Equal);
                }
                let keys = sorted_keys(&a.members, meter)?;
                let rhs_keys = sorted_keys(&b.members, meter)?;
                let order = keys.cmp(&rhs_keys);
                if !order.is_eq() {
                    return Ok(order);
                }
                for key in keys {
                    let order = a.members[key].compare(&b.members[key], meter)?;
                    if !order.is_eq() {
                        return Ok(order);
                    }
                }
                Ordering::Equal
            }
            _ => Ordering::Equal,
        })
    }

    /// Structural contains is potentially quadratic, so budget each candidate.
    pub(super) fn contains(&self, rhs: &Self, meter: &mut Meter<'_>) -> Result<bool> {
        meter.work(1)?;
        match (self, rhs) {
            (Self::Text(a), Self::Text(b)) => {
                meter.work(a.len().div_ceil(128))?;
                Ok(a.contains(b.as_ref()))
            }
            (Self::Array(a), Self::Array(b)) => {
                for needle in &b.members {
                    let mut found = false;
                    for item in &a.members {
                        if item.contains(needle, meter)? {
                            found = true;
                            break;
                        }
                    }
                    if !found {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            (Self::Object(a), Self::Object(b)) => {
                for (key, value) in &b.members {
                    let Some(candidate) = a.members.get(key) else {
                        return Ok(false);
                    };
                    if !candidate.contains(value, meter)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            _ => Ok(self.compare(rhs, meter)?.is_eq()),
        }
    }
}

/// Compute limits without recursively traversing previously validated values.
fn container<'a>(
    members: impl Iterator<Item = (usize, &'a Value)>,
    meter: &mut Meter<'_>,
) -> Result<(usize, usize)> {
    let mut depth = 1;
    let mut size = 2_usize;
    for (key, value) in members {
        depth = depth.max(value.depth() + 1);
        size = size
            .saturating_add(key)
            .saturating_add(value.size())
            .saturating_add(1);
    }
    if depth > MAX_DEPTH {
        return Err(ShellError::invalid("jq value nested too deeply."));
    }
    if size > meter.ceiling {
        return Err(super::byte_error(meter.ceiling, "value"));
    }
    // Container validation is one linear pass over already allocated slots.
    meter.work(size.min(256))?;
    meter.allocate(32)?;
    Ok((depth, size))
}

/// Meter key sorting without using a comparator whose order could change on
/// exhaustion. The cost uses the longest key's length as an upper bound.
pub(super) fn sorted_keys<'a>(
    object: &'a Object,
    meter: &mut Meter<'_>,
) -> Result<Vec<&'a Rc<str>>> {
    let length = object.keys().map(|key| key.len()).max().unwrap_or_default();
    let n = object.len();
    meter.work(
        n.saturating_mul(n.max(1).ilog2() as usize + 1)
            .saturating_mul(length.div_ceil(128).max(1)),
    )?;
    let mut keys: Vec<_> = object.keys().collect();
    keys.sort_unstable();
    Ok(keys)
}

impl Serialize for Value {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        match self {
            Self::Null => serializer.serialize_unit(),
            Self::Bool(b) => serializer.serialize_bool(*b),
            Self::Num(Number::Int(n)) => serializer.serialize_i64(*n),
            Self::Num(Number::Float(n)) => {
                if !n.is_finite() {
                    return Err(serde::ser::Error::custom("non-finite number"));
                }
                if n.fract() == 0.0 && *n >= i64::MIN as f64 && *n < i64::MAX as f64 {
                    serializer.serialize_i64(*n as i64)
                } else {
                    serializer.serialize_f64(*n)
                }
            }
            Self::Text(s) => serializer.serialize_str(s),
            Self::Array(a) => a.members.serialize(serializer),
            Self::Object(o) => {
                serializer.collect_map(o.members.iter().map(|(key, value)| (key.as_ref(), value)))
            }
        }
    }
}

struct CappedWriter {
    bytes: Vec<u8>,
    ceiling: usize,
    overflow: bool,
}

impl io::Write for CappedWriter {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if data.len() > self.ceiling.saturating_sub(self.bytes.len()) {
            self.overflow = true;
            return Err(io::Error::other("jq encode limit"));
        }
        self.bytes.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Serialize directly into a byte-capped writer, retaining insertion order
/// and the two-space pretty output used by jq.
pub(super) fn encode(value: &Value, compact: bool, ceiling: usize) -> Result<String> {
    let mut writer = CappedWriter {
        bytes: Vec::new(),
        ceiling,
        overflow: false,
    };
    let encoded = if compact {
        serde_json::to_writer(&mut writer, value)
    } else {
        value.serialize(&mut serde_json::Serializer::pretty(&mut writer))
    };
    if writer.overflow {
        return Err(ShellError::new(
            "invalid_request",
            format!("jq value is too large to encode (over {ceiling} bytes)."),
            serde_json::json!({"max_bytes": ceiling, "hint": "Select a smaller part of the input."}),
        ));
    }
    encoded.map_err(|_| ShellError::invalid("jq: value cannot be encoded as JSON."))?;
    String::from_utf8(writer.bytes)
        .map_err(|_| ShellError::invalid("jq: value cannot be encoded as JSON."))
}
