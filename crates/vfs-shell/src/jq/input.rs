//! JSON text streams for jq. Decode directly into bounded runtime values,
//! preserving signed integers and PHP's bigint-as-string input behavior.

use super::{
    assert_items, invalid_json,
    value::{Number, Object, Value},
};
use crate::{
    ShellError,
    transform::{MAX_DEPTH, Meter, Result},
};
use std::rc::Rc;

/// Decode one file or stdin. PHP first tries a single document and then
/// accumulates complete documents by line, so top-level values must have a
/// newline between them. The decoder only walks the input once.
pub(super) fn decode(
    text: &[u8],
    meter: &mut Meter<'_>,
    bigint_as_string: bool,
) -> Result<Vec<Value>> {
    let mut decoder = Decoder {
        text,
        i: 0,
        depth: 0,
        meter,
        bigint_as_string,
    };
    let mut out = Vec::new();
    decoder.whitespace();
    while decoder.current().is_some() {
        assert_items((out.len() + 1) as u64, "input")?;
        decoder.meter.allocate(std::mem::size_of::<Value>())?;
        out.push(decoder.value()?);
        if !decoder.whitespace() && decoder.current().is_some() {
            return Err(invalid_json());
        }
    }
    Ok(out)
}

struct Decoder<'a, 'm, 'b> {
    text: &'a [u8],
    i: usize,
    depth: usize,
    meter: &'m mut Meter<'b>,
    bigint_as_string: bool,
}

impl Decoder<'_, '_, '_> {
    fn current(&self) -> Option<u8> {
        self.text.get(self.i).copied()
    }

    fn take(&mut self, byte: u8) -> bool {
        if self.current() == Some(byte) {
            self.i += 1;
            true
        } else {
            false
        }
    }

    /// JSON whitespace is ASCII only. Report a line break for stream framing.
    fn whitespace(&mut self) -> bool {
        let start = self.i;
        while matches!(self.current(), Some(b' ' | b'\r' | b'\n' | b'\t')) {
            self.i += 1;
        }
        self.text[start..self.i].contains(&b'\n')
    }

    /// Check depth and work before descending, including for discarded
    /// duplicate object keys.
    fn value(&mut self) -> Result<Value> {
        self.meter.work(1)?;
        if self.depth >= MAX_DEPTH {
            return Err(ShellError::invalid("jq value nested too deeply."));
        }
        self.whitespace();
        Ok(match self.current() {
            Some(b'"') => Value::Text(self.string()?),
            Some(b'-' | b'0'..=b'9') => self.number()?,
            Some(b'[') => {
                self.depth += 1;
                self.i += 1;
                let array = self.array()?;
                self.depth -= 1;
                array
            }
            Some(b'{') => {
                self.depth += 1;
                self.i += 1;
                let object = self.object()?;
                self.depth -= 1;
                object
            }
            Some(b'n') if self.text[self.i..].starts_with(b"null") => {
                self.i += 4;
                Value::Null
            }
            Some(b't') if self.text[self.i..].starts_with(b"true") => {
                self.i += 4;
                Value::Bool(true)
            }
            Some(b'f') if self.text[self.i..].starts_with(b"false") => {
                self.i += 5;
                Value::Bool(false)
            }
            _ => return Err(invalid_json()),
        })
    }

    fn array(&mut self) -> Result<Value> {
        self.whitespace();
        let mut members = Vec::new();
        if !self.take(b']') {
            loop {
                assert_items((members.len() + 1) as u64, "array")?;
                self.meter.allocate(std::mem::size_of::<Value>())?;
                members.push(self.value()?);
                self.whitespace();
                if self.take(b']') {
                    break;
                }
                if !self.take(b',') {
                    return Err(invalid_json());
                }
            }
        }
        Value::new_array(members, self.meter)
    }

    fn object(&mut self) -> Result<Value> {
        self.whitespace();
        let mut members = Object::new();
        if !self.take(b'}') {
            loop {
                self.whitespace();
                let key = self.string()?;
                self.whitespace();
                if !self.take(b':') {
                    return Err(invalid_json());
                }
                assert_items((members.len() + 1) as u64, "object")?;
                self.meter.allocate(64)?;
                members.insert(key, self.value()?);
                self.whitespace();
                if self.take(b'}') {
                    break;
                }
                if !self.take(b',') {
                    return Err(invalid_json());
                }
            }
        }
        Value::new_object(members, self.meter)
    }

    /// Let serde handle escaped control characters and UTF-16 surrogate
    /// validation after bounding the exact quoted token.
    fn string(&mut self) -> Result<Rc<str>> {
        let start = self.i;
        if !self.take(b'"') {
            return Err(invalid_json());
        }
        while let Some(c) = self.current() {
            self.i += 1;
            if c == b'"' {
                self.meter.allocate(self.i - start + 16)?;
                let text: String = serde_json::from_slice(&self.text[start..self.i])
                    .map_err(|_| invalid_json())?;
                return Ok(Rc::from(text));
            }
            if c == b'\\' && self.current().is_some() {
                self.i += 1;
            }
        }
        Err(invalid_json())
    }

    /// Validate JSON number grammar before converting. An integer outside
    /// i64 becomes a string for shell inputs without depending on serde
    /// feature unification across the workspace.
    fn number(&mut self) -> Result<Value> {
        let start = self.i;
        self.take(b'-');
        if !self.take(b'0') {
            self.digits()?;
        }
        let mut float = self.take(b'.');
        if float {
            self.digits()?;
        }
        if self.take(b'e') || self.take(b'E') {
            float = true;
            if !self.take(b'+') {
                self.take(b'-');
            }
            self.digits()?;
        }
        let s = std::str::from_utf8(&self.text[start..self.i]).map_err(|_| invalid_json())?;
        if !float {
            if let Ok(n) = s.parse::<i64>() {
                return Ok(Value::int(n));
            }
            if self.bigint_as_string {
                self.meter.allocate(s.len() + 16)?;
                return Ok(Value::text(s));
            }
        }
        let n = s.parse::<f64>().map_err(|_| invalid_json())?;
        Ok(Value::Num(Number::Float(n)))
    }

    fn digits(&mut self) -> Result<()> {
        let start = self.i;
        while self.current().is_some_and(|b| b.is_ascii_digit()) {
            self.i += 1;
        }
        if start == self.i {
            Err(invalid_json())
        } else {
            Ok(())
        }
    }
}
