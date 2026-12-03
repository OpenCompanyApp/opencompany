//! Pure awk execution over named VFS input streams. Parsed programs are
//! reusable, while variables, range state, and random state belong to a run.

mod parser;
mod random;

use crate::{
    PrintfValue, ShellError, awk_printf,
    transform::{MAX_DEPTH, Meter, Result, decimal_prefix, matches, regex},
};
use indexmap::IndexMap;
use pcre2::bytes::Regex;
use std::{borrow::Cow, collections::HashMap, rc::Rc};

const MAX_FIELDS: usize = 100_000;

type Id = usize;

#[derive(Clone, Default)]
enum Value {
    #[default]
    Unset,
    Number(f64),
    Text(Rc<str>),
}

impl Value {
    fn text(text: impl Into<Rc<str>>) -> Self {
        Self::Text(text.into())
    }

    fn from_bool(value: bool) -> Self {
        Self::Number(f64::from(u8::from(value)))
    }

    fn printf(&self) -> PrintfValue<'_> {
        match self {
            Self::Unset => PrintfValue::Text(""),
            Self::Text(s) => PrintfValue::Text(s),
            Self::Number(n) if n.fract() == 0.0 && n.abs() < i64::MAX as f64 => {
                PrintfValue::Integer(*n as i64)
            }
            Self::Number(n) => PrintfValue::Float(*n),
        }
    }

    fn number(&self) -> f64 {
        match self {
            Self::Number(n) => *n,
            Self::Unset => 0.0,
            Self::Text(text) => {
                let text = text.trim_start_matches(|c: char| c.is_ascii_whitespace());
                let (prefix, rest) = numeric_span(text);
                if rest == 0 {
                    0.0
                } else {
                    text[..prefix + rest].parse().unwrap_or_default()
                }
            }
        }
    }

    fn is_numeric(&self) -> bool {
        if let Self::Text(text) = self {
            let text = text.trim_matches(|c: char| c.is_ascii_whitespace());
            let (sign, digits) = numeric_span(text);
            digits > 0 && sign + digits == text.len()
        } else {
            true
        }
    }

    fn truthy(&self) -> bool {
        match self {
            Self::Text(s) if s.is_empty() => false,
            _ if self.is_numeric() => self.number() != 0.0,
            _ => true,
        }
    }
}

fn numeric_span(text: &str) -> (usize, usize) {
    let sign = usize::from(text.starts_with(['-', '+']));
    (sign, decimal_prefix(&text.as_bytes()[sign..]))
}

enum Expr {
    Literal(Value),
    Var(String),
    Index(String, Vec<Id>),
    Field(Id),
    Group(Vec<Id>),
    Regex(String),
    Choose(Id, Id, Id),
    In(String, Vec<Id>),
    Unary(&'static str, Id),
    Binary(&'static str, Id, Id),
    Assign(&'static str, Id, Id),
    Inc(bool, bool, Id),
    Call(&'static str, Vec<Id>),
}

enum Stmt {
    Block(Vec<Stmt>),
    Eval(Id),
    Print(Vec<Id>, bool),
    If(Id, Box<Stmt>, Option<Box<Stmt>>),
    Loop(
        Option<Box<Stmt>>,
        Option<Id>,
        Option<Box<Stmt>>,
        Box<Stmt>,
        bool,
    ),
    ForIn(String, String, Box<Stmt>),
    Delete(String, Option<Vec<Id>>),
    Next,
    Exit(Option<Id>),
    Break,
    Continue,
}

struct Rule {
    start: Option<Id>,
    end: Option<Id>,
    action: Option<Stmt>,
}

/// Compiled rules and expression arena, with no host or storage capability.
#[derive(Default)]
pub(crate) struct Program {
    nodes: Vec<Expr>,
    begin: Vec<Stmt>,
    end: Vec<Stmt>,
    rules: Vec<Rule>,
}

impl Program {
    /// Validate syntax and refuse commands outside the virtual dialect.
    pub(crate) fn parse(source: &str) -> Result<Self> {
        parser::parse(source)
    }

    /// Execute BEGIN, record rules, then END. An explicit exit skips the
    /// remaining records and still runs END, whose exit can replace the status.
    pub(crate) fn run(
        &self,
        inputs: &[(String, Cow<'_, [u8]>)],
        separator: String,
        assignments: Vec<(String, String)>,
        meter: Meter<'_>,
    ) -> Result<(Vec<u8>, u8)> {
        let mut state = State::new(self, separator, assignments, meter);
        let mut status = match state.records(inputs)? {
            Flow::ContinueRun => 0,
            Flow::Exit(code) => code,
            flow => {
                return Err(ShellError::invalid(format!(
                    "awk: {} used outside a loop.",
                    flow.name()
                )));
            }
        };
        if let Flow::Exit(code) = state.block(&self.end)? {
            status = code;
        }
        Ok((state.output, status))
    }
}

#[derive(Clone, Copy)]
enum Flow {
    ContinueRun,
    Break,
    Continue,
    Next,
    Exit(u8),
}

impl Flow {
    fn name(self) -> &'static str {
        match self {
            Self::Break => "break",
            Self::Continue => "continue",
            Self::Next => "next",
            Self::ContinueRun => "",
            Self::Exit(_) => "exit",
        }
    }
}

struct State<'p, 'm> {
    nodes: &'p [Expr],
    program: &'p Program,
    meter: Meter<'m>,
    vars: HashMap<String, Value>,
    arrays: HashMap<String, IndexMap<Rc<str>, Value>>,
    record: Rc<str>,
    fields: Option<Vec<Rc<str>>>,
    output: Vec<u8>,
    ranges: Vec<bool>,
    regexes: HashMap<String, Regex>,
    random: random::Generator,
    depth: usize,
}

impl<'p, 'm> State<'p, 'm> {
    fn new(
        program: &'p Program,
        separator: String,
        assignments: Vec<(String, String)>,
        meter: Meter<'m>,
    ) -> Self {
        let mut vars = HashMap::from([
            ("FS".into(), Value::text(separator)),
            ("OFS".into(), Value::text(" ")),
            ("ORS".into(), Value::text("\n")),
            ("RS".into(), Value::text("\n")),
            ("SUBSEP".into(), Value::text("\x1c")),
            ("NR".into(), Value::Number(0.0)),
            ("FNR".into(), Value::Number(0.0)),
            ("RSTART".into(), Value::Number(0.0)),
            ("RLENGTH".into(), Value::Number(-1.0)),
            ("FILENAME".into(), Value::text("")),
            ("CONVFMT".into(), Value::text("%.6g")),
            ("OFMT".into(), Value::text("%.6g")),
        ]);
        vars.extend(
            assignments
                .into_iter()
                .map(|(key, value)| (key, Value::text(value))),
        );
        Self {
            nodes: &program.nodes,
            program,
            meter,
            vars,
            arrays: HashMap::new(),
            record: Rc::from(""),
            fields: Some(Vec::new()),
            output: Vec::new(),
            ranges: vec![false; program.rules.len()],
            regexes: HashMap::new(),
            random: random::Generator::new(random::clock_seed()),
            depth: 0,
        }
    }

    fn tick(&mut self) -> Result<()> {
        self.meter.step().map_err(|error| {
            if error.message.contains("execution step budget") {
                ShellError::hint(
                    "awk program exceeded the VFS step budget.",
                    "Check for an infinite loop, or narrow the input.",
                )
            } else {
                error
            }
        })
    }

    /// PHP counts records by LF even when RS is assigned. Both next and
    /// nextfile advance one record in the recorded dialect.
    fn records(&mut self, inputs: &[(String, Cow<'_, [u8]>)]) -> Result<Flow> {
        let flow = self.block(&self.program.begin)?;
        if !matches!(flow, Flow::ContinueRun)
            || (self.program.rules.is_empty() && self.program.end.is_empty())
        {
            return Ok(flow);
        }
        for (path, content) in inputs {
            self.vars.insert(
                "FILENAME".into(),
                Value::text(if path == "-" { "" } else { path }),
            );
            self.vars.insert("FNR".into(), Value::Number(0.0));
            let content = String::from_utf8_lossy(content);
            for record in content.split_terminator('\n') {
                self.tick()?;
                for name in ["NR", "FNR"] {
                    if let Some(value) = self.vars.get_mut(name) {
                        *value = Value::Number(value.number() + 1.0);
                    }
                }
                self.meter.allocate(record.len().saturating_add(16))?;
                self.set_record(Rc::from(record));
                match self.rules()? {
                    Flow::ContinueRun | Flow::Next => {}
                    flow => return Ok(flow),
                }
            }
        }
        Ok(Flow::ContinueRun)
    }

    /// Close an active range after its end pattern has matched, including
    /// when the start and end both match this record.
    fn rules(&mut self) -> Result<Flow> {
        for (index, rule) in self.program.rules.iter().enumerate() {
            if let Some(start) = rule.start {
                if !self.ranges[index] && !self.eval(start)?.truthy() {
                    continue;
                }
                if let Some(end) = rule.end {
                    self.ranges[index] = !self.eval(end)?.truthy();
                }
            }
            if let Some(action) = &rule.action {
                let flow = self.exec(action)?;
                if !matches!(flow, Flow::ContinueRun) {
                    return Ok(flow);
                }
            } else {
                self.print(&[])?;
            }
        }
        Ok(Flow::ContinueRun)
    }

    fn block(&mut self, body: &[Stmt]) -> Result<Flow> {
        for statement in body {
            let flow = self.exec(statement)?;
            if !matches!(flow, Flow::ContinueRun) {
                return Ok(flow);
            }
        }
        Ok(Flow::ContinueRun)
    }

    /// Charge every statement, including an empty loop body, before running it.
    fn exec(&mut self, statement: &Stmt) -> Result<Flow> {
        self.tick()?;
        match statement {
            Stmt::Block(body) => return self.block(body),
            Stmt::Eval(id) => {
                self.eval(*id)?;
            }
            Stmt::Print(args, false) => self.print(args)?,
            Stmt::Print(args, true) => {
                let bytes = self.format(args)?;
                self.emit(&[&bytes])?;
            }
            Stmt::If(cond, yes, no) => {
                if self.eval(*cond)?.truthy() {
                    return self.exec(yes);
                }
                if let Some(no) = no {
                    return self.exec(no);
                }
            }
            Stmt::Loop(init, cond, step, body, post) => {
                if let Some(init) = init {
                    let flow = self.exec(init)?;
                    if !matches!(flow, Flow::ContinueRun) {
                        return Ok(flow);
                    }
                }
                let mut first = true;
                loop {
                    if (!post || !first)
                        && let Some(cond) = cond
                        && !self.eval(*cond)?.truthy()
                    {
                        break;
                    }
                    first = false;
                    match self.exec(body)? {
                        Flow::Break => break,
                        Flow::Continue | Flow::ContinueRun => {}
                        flow => return Ok(flow),
                    }
                    if let Some(step) = step {
                        let flow = self.exec(step)?;
                        if !matches!(flow, Flow::ContinueRun) {
                            return Ok(flow);
                        }
                    }
                }
            }
            Stmt::ForIn(variable, array, body) => {
                // A snapshot preserves insertion order across edits in the body.
                let keys: Vec<_> = self
                    .arrays
                    .get(array)
                    .into_iter()
                    .flat_map(IndexMap::keys)
                    .cloned()
                    .collect();
                for key in keys {
                    self.vars.insert(variable.clone(), Value::Text(key));
                    match self.exec(body)? {
                        Flow::Break => break,
                        Flow::Continue | Flow::ContinueRun => {}
                        flow => return Ok(flow),
                    }
                }
            }
            Stmt::Delete(name, Some(sub)) => {
                let key = self.subscript(sub)?;
                if let Some(array) = self.arrays.get_mut(name) {
                    array.shift_remove(&key);
                }
            }
            Stmt::Delete(name, None) => {
                self.arrays.insert(name.clone(), IndexMap::new());
            }
            Stmt::Next => return Ok(Flow::Next),
            Stmt::Break => return Ok(Flow::Break),
            Stmt::Continue => return Ok(Flow::Continue),
            Stmt::Exit(code) => {
                let code = code
                    .map(|id| self.eval(id))
                    .transpose()?
                    .unwrap_or_default()
                    .number();
                return Ok(Flow::Exit(code.clamp(0.0, 255.0) as u8));
            }
        }
        Ok(Flow::ContinueRun)
    }

    fn eval(&mut self, id: Id) -> Result<Value> {
        if self.depth >= MAX_DEPTH {
            return Err(ShellError::invalid("awk expression nested too deeply."));
        }
        self.tick()?;
        self.depth += 1;
        let result = self.eval_node(&self.nodes[id]);
        self.depth -= 1;
        result
    }

    /// Preserve operand evaluation order and short-circuit guards, especially
    /// where an operand can mutate the record or a variable.
    fn eval_node(&mut self, node: &Expr) -> Result<Value> {
        Ok(match node {
            Expr::Literal(value) => value.clone(),
            Expr::Regex(pattern) => {
                let record = self.record.clone();
                Value::from_bool(self.matches(pattern, &record)?)
            }
            Expr::Var(name) if self.arrays.contains_key(name) => {
                return Err(ShellError::invalid(format!(
                    "awk: attempt to use array {name} in a scalar context."
                )));
            }
            Expr::Var(name) if name == "NF" => Value::Number(self.fields()?.len() as f64),
            Expr::Var(name) => self.variable(name),
            Expr::Index(name, sub) => {
                let key = self.subscript(sub)?;
                self.arrays
                    .get(name)
                    .and_then(|a| a.get(&key))
                    .cloned()
                    .unwrap_or_default()
            }
            Expr::Field(id) => {
                let index = self.eval(*id)?.number() as i64;
                Value::Text(self.field(index)?)
            }
            Expr::Group(ids) => self.arg(ids, 0)?,
            Expr::Choose(cond, yes, no) => {
                let branch = if self.eval(*cond)?.truthy() {
                    *yes
                } else {
                    *no
                };
                self.eval(branch)?
            }
            Expr::In(name, sub) => {
                let key = self.subscript(sub)?;
                Value::from_bool(self.arrays.get(name).is_some_and(|a| a.contains_key(&key)))
            }
            Expr::Unary(op, id) => {
                let value = self.eval(*id)?;
                match *op {
                    "!" => Value::from_bool(!value.truthy()),
                    "-" => Value::Number(-value.number()),
                    _ => Value::Number(value.number()),
                }
            }
            Expr::Binary(op, left, right) => self.binary(op, *left, *right)?,
            Expr::Assign(op, target, rhs) => {
                let rhs = self.eval(*rhs)?;
                let value = if *op == "=" {
                    rhs
                } else {
                    Value::Number(arithmetic(
                        &op[..1],
                        self.eval(*target)?.number(),
                        rhs.number(),
                    )?)
                };
                self.store(*target, value.clone())?;
                value
            }
            Expr::Inc(add, prefix, target) => {
                let old = self.eval(*target)?.number();
                let new = old + if *add { 1.0 } else { -1.0 };
                self.store(*target, Value::Number(new))?;
                Value::Number(if *prefix { new } else { old })
            }
            Expr::Call(name, args) => self.call(name, args)?,
        })
    }

    fn binary(&mut self, op: &str, left: Id, right: Id) -> Result<Value> {
        let a = self.eval(left)?;
        match op {
            "&&" => return Ok(Value::from_bool(a.truthy() && self.eval(right)?.truthy())),
            "||" => return Ok(Value::from_bool(a.truthy() || self.eval(right)?.truthy())),
            "~" | "!~" => {
                let subject = self.string(a, false)?;
                let pattern = self.pattern(Some(right))?;
                return Ok(Value::from_bool(
                    self.matches(&pattern, &subject)? == (op == "~"),
                ));
            }
            _ => {}
        }
        if op == "concat" {
            let a = self.string(a, false)?;
            let b = self.eval(right)?;
            let b = self.string(b, false)?;
            return Ok(Value::text(self.join(
                &[a, b],
                "",
                "string concatenation",
            )?));
        }
        let b = self.eval(right)?;
        Ok(match op {
            "<" | "<=" | ">" | ">=" | "==" | "!=" => {
                let order = if a.is_numeric() && b.is_numeric() {
                    a.number()
                        .partial_cmp(&b.number())
                        .unwrap_or(std::cmp::Ordering::Greater)
                } else {
                    self.string(a, false)?.cmp(&self.string(b, false)?)
                };
                Value::from_bool(match op {
                    "<" => order.is_lt(),
                    "<=" => order.is_le(),
                    ">" => order.is_gt(),
                    ">=" => order.is_ge(),
                    "==" => order.is_eq(),
                    _ => order.is_ne(),
                })
            }
            _ => Value::Number(arithmetic(op, a.number(), b.number())?),
        })
    }

    fn arg(&mut self, args: &[Id], index: usize) -> Result<Value> {
        Ok(args
            .get(index)
            .map(|id| self.eval(*id))
            .transpose()?
            .unwrap_or_default())
    }

    fn text_arg(&mut self, args: &[Id], index: usize) -> Result<Rc<str>> {
        let value = self.arg(args, index)?;
        self.string(value, false)
    }

    fn variable(&self, name: &str) -> Value {
        self.vars.get(name).cloned().unwrap_or_default()
    }

    fn var_text(&self, name: &str) -> Result<Rc<str>> {
        self.string(self.variable(name), false)
    }

    fn string(&self, value: Value, output: bool) -> Result<Rc<str>> {
        Ok(match value {
            Value::Unset => Rc::from(""),
            Value::Text(s) => s,
            Value::Number(n) if n.fract() == 0.0 && n.abs() < 1e16 => {
                Rc::from((n as i64).to_string())
            }
            Value::Number(n) => {
                let key = if output { "OFMT" } else { "CONVFMT" };
                // A numeric format variable cannot recursively format itself.
                let format = match self.vars.get(key) {
                    Some(Value::Text(s)) => s.as_bytes(),
                    _ => b"%.6g",
                };
                let bytes = awk_printf(format, &[PrintfValue::Float(n)])?;
                Rc::from(String::from_utf8_lossy(&bytes).as_ref())
            }
        })
    }

    fn subscript(&mut self, ids: &[Id]) -> Result<Rc<str>> {
        let mut parts = Vec::new();
        for &id in ids {
            let value = self.eval(id)?;
            parts.push(self.string(value, false)?);
        }
        Ok(Rc::from(self.join(
            &parts,
            &self.var_text("SUBSEP")?,
            "array subscript",
        )?))
    }

    fn store(&mut self, id: Id, value: Value) -> Result<()> {
        match &self.nodes[id] {
            Expr::Var(name) if name == "NF" => self.resize_fields(value.number() as i64, None),
            Expr::Var(name) => {
                self.vars.insert(name.clone(), value);
                Ok(())
            }
            Expr::Index(name, sub) => {
                let key = self.subscript(sub)?;
                self.meter.allocate(64)?;
                self.arrays
                    .entry(name.clone())
                    .or_default()
                    .insert(key, value);
                Ok(())
            }
            Expr::Field(id) => {
                let index = self.eval(*id)?.number() as i64;
                let text = self.string(value, false)?;
                match index {
                    0 => {
                        self.set_record(text);
                        Ok(())
                    }
                    n if n < 0 => Err(ShellError::invalid(format!(
                        "awk: attempt to assign field {n}."
                    ))),
                    n => self.resize_fields(n, Some(text)),
                }
            }
            Expr::Group(ids) if let [id] = ids.as_slice() => self.store(*id, value),
            _ => Err(ShellError::invalid("awk: assignment to a non-variable.")),
        }
    }

    fn set_record(&mut self, text: Rc<str>) {
        self.record = text;
        self.fields = None;
    }

    /// Split lazily so touching $0 alone never allocates a field list.
    fn fields(&mut self) -> Result<&[Rc<str>]> {
        if self.fields.is_none() {
            let record = self.record.clone();
            let separator = self.var_text("FS")?;
            self.fields = Some(self.split(&record, &separator, false)?);
        }
        Ok(self.fields.as_deref().unwrap_or_default())
    }

    fn field(&mut self, index: i64) -> Result<Rc<str>> {
        if index < 0 {
            return Err(ShellError::invalid(format!(
                "awk: attempt to access field {index}."
            )));
        }
        if index == 0 {
            return Ok(self.record.clone());
        }
        Ok(self
            .fields()?
            .get(index as usize - 1)
            .cloned()
            .unwrap_or_else(|| Rc::from("")))
    }

    fn resize_fields(&mut self, index: i64, value: Option<Rc<str>>) -> Result<()> {
        field_count(index.max(0) as usize)?;
        self.fields()?;
        let mut fields = self.fields.take().unwrap_or_default();
        let size = index.max(0) as usize;
        let len = if value.is_some() {
            size.max(fields.len())
        } else {
            size
        };
        self.meter
            .allocate(len.saturating_sub(fields.len()).saturating_mul(24))?;
        let empty = Rc::<str>::from("");
        fields.resize(len, empty);
        if let Some(value) = value
            && let Some(field) = fields.get_mut(size.saturating_sub(1))
        {
            *field = value;
        }
        let record = self.join(&fields, &self.var_text("OFS")?, "record")?;
        self.record = Rc::from(record);
        self.fields = Some(fields);
        Ok(())
    }

    /// Split by blanks, a literal single byte or PCRE. Cap the field count
    /// before allocating each entry, including matches of an empty regex.
    fn split(&mut self, text: &str, sep: &str, literal_regex: bool) -> Result<Vec<Rc<str>>> {
        self.meter.work(text.len().div_ceil(128))?;
        let mut out = Vec::new();
        if text.is_empty() {
            return Ok(out);
        }
        let mut push = |part: &str, meter: &mut Meter<'_>| {
            field_count(out.len() + 1)?;
            meter.allocate(part.len() + 24)?;
            out.push(Rc::from(part));
            Ok(())
        };
        if !literal_regex && sep == " " {
            for part in text.split([' ', '\n', '\t']).filter(|p| !p.is_empty()) {
                push(part, &mut self.meter)?;
            }
        } else if !literal_regex && (sep.len() == 1 || sep == "\\t") {
            for part in text.split(if sep == "\\t" { "\t" } else { sep }) {
                push(part, &mut self.meter)?;
            }
        } else {
            let re = self.regex(sep)?;
            let mut start = 0;
            for matched in matches(&re, text) {
                let Ok(matched) = matched else {
                    return Ok(vec![Rc::from(text)]);
                };
                // PCRE can match a partial codepoint with \C.
                push(
                    &String::from_utf8_lossy(&text.as_bytes()[start..matched.start()]),
                    &mut self.meter,
                )?;
                start = matched.end();
            }
            push(
                &String::from_utf8_lossy(&text.as_bytes()[start..]),
                &mut self.meter,
            )?;
        }
        Ok(out)
    }

    fn format(&mut self, args: &[Id]) -> Result<Vec<u8>> {
        let mut values = Vec::new();
        for &arg in args {
            values.push(self.eval(arg)?);
        }
        let mut values = values.into_iter();
        let format = self.string(values.next().unwrap_or_default(), false)?;
        let values: Vec<_> = values.collect();
        let args: Vec<_> = values.iter().map(Value::printf).collect();
        let bytes = awk_printf(format.as_bytes(), &args)?;
        self.bytes(bytes.len(), "formatted string")?;
        self.meter.allocate(bytes.len())?;
        Ok(bytes)
    }

    fn print(&mut self, args: &[Id]) -> Result<()> {
        let line = if args.is_empty() {
            self.record.clone()
        } else {
            let mut parts = Vec::new();
            for &arg in args {
                let value = self.eval(arg)?;
                parts.push(self.string(value, true)?);
            }
            Rc::from(self.join(&parts, &self.var_text("OFS")?, "print output")?)
        };
        let newline = self.var_text("ORS")?;
        self.emit(&[line.as_bytes(), newline.as_bytes()])
    }

    fn emit(&mut self, pieces: &[&[u8]]) -> Result<()> {
        let bytes = pieces
            .iter()
            .fold(self.output.len(), |n, piece| n.saturating_add(piece.len()));
        if bytes > self.meter.ceiling.min(50_000_000) {
            return Err(ShellError::hint(
                "awk output exceeded the VFS limit.",
                "Filter more narrowly or summarize in END.",
            ));
        }
        for piece in pieces {
            self.output.extend_from_slice(piece);
        }
        Ok(())
    }

    fn bytes(&self, size: usize, what: &str) -> Result<()> {
        let max = self.meter.ceiling;
        if size > max {
            return Err(ShellError::new(
                "invalid_request",
                format!("awk {what} would exceed {max} bytes."),
                serde_json::json!({
                    "max_bytes": max, "hint": "A loop is growing a string without bound; narrow the program."
                }),
            ));
        }
        Ok(())
    }

    fn join(&mut self, parts: &[Rc<str>], sep: &str, what: &str) -> Result<String> {
        let separators = sep.len().saturating_mul(parts.len().saturating_sub(1));
        self.meter.work(parts.len())?;
        let size = parts
            .iter()
            .fold(separators, |n, part| n.saturating_add(part.len()));
        self.bytes(size, what)?;
        self.meter.allocate(size)?;
        Ok(parts.join(sep))
    }

    fn regex(&mut self, pattern: &str) -> Result<Regex> {
        if let Some(existing) = self.regexes.get(pattern) {
            return Ok(existing.clone());
        }
        self.meter
            .allocate(pattern.len().saturating_mul(32) + 128)?;
        let re = regex(pattern, "").map_err(|_| {
            ShellError::invalid(format!("awk: invalid regular expression /{pattern}/."))
        })?;
        if self.regexes.len() < 128 {
            self.regexes.insert(pattern.into(), re.clone());
        }
        Ok(re)
    }

    fn matches(&mut self, pattern: &str, subject: &str) -> Result<bool> {
        self.meter.work(subject.len().div_ceil(128))?;
        self.regex(pattern)?
            .is_match(subject.as_bytes())
            .map_err(|_| {
                ShellError::invalid(format!(
                    "awk: regular expression /{pattern}/ failed to run."
                ))
            })
    }

    fn pattern(&mut self, id: Option<Id>) -> Result<Rc<str>> {
        let Some(id) = id else {
            return Ok(Rc::from(""));
        };
        if let Expr::Regex(pattern) = &self.nodes[id] {
            return Ok(Rc::from(pattern.as_str()));
        }
        let value = self.eval(id)?;
        self.string(value, false)
    }

    /// Builtins share the scalar, field, regex and output budgets of the
    /// evaluator. None has a shell, network or filesystem callback.
    fn call(&mut self, name: &str, args: &[Id]) -> Result<Value> {
        Ok(match name {
            "length" => {
                let size = match args.first().map(|&id| &self.nodes[id]) {
                    None => {
                        self.meter.work(self.record.len().div_ceil(128))?;
                        self.record.chars().count()
                    }
                    Some(Expr::Var(name)) if self.arrays.contains_key(name) => {
                        self.arrays[name].len()
                    }
                    _ => {
                        let text = self.text_arg(args, 0)?;
                        self.meter.work(text.len().div_ceil(128))?;
                        text.chars().count()
                    }
                };
                Value::Number(size as f64)
            }
            "substr" => {
                let text = self.text_arg(args, 0)?;
                self.meter.work(text.len().div_ceil(128))?;
                let start = self.arg(args, 1)?.number().round() as i64;
                let end = if args.len() > 2 {
                    start.saturating_add(self.arg(args, 2)?.number().round() as i64)
                } else {
                    text.len() as i64 + 1
                };
                let start = start.max(1);
                let out: String = text
                    .chars()
                    .skip((start - 1) as usize)
                    .take(end.saturating_sub(start).max(0) as usize)
                    .collect();
                self.meter.allocate(out.len())?;
                Value::text(out)
            }
            "index" => {
                let subject = self.text_arg(args, 0)?;
                let needle = self.text_arg(args, 1)?;
                self.meter.work(subject.len().div_ceil(128))?;
                Value::Number(
                    subject
                        .find(needle.as_ref())
                        .map_or(0, |offset| subject[..offset].chars().count() + 1)
                        as f64,
                )
            }
            "split" => {
                let Some(Expr::Var(array)) = args.get(1).map(|&id| &self.nodes[id]) else {
                    return Err(ShellError::invalid(
                        "awk: split requires an array name as its second argument.",
                    ));
                };
                let regex = args
                    .get(2)
                    .is_some_and(|&id| matches!(self.nodes[id], Expr::Regex(_)));
                let sep = if let Some(&id) = args.get(2) {
                    self.pattern(Some(id))?
                } else {
                    self.var_text("FS")?
                };
                let text = self.text_arg(args, 0)?;
                let fields = self.split(&text, &sep, regex)?;
                let len = fields.len();
                self.meter.allocate(len.saturating_mul(64))?;
                self.arrays.insert(
                    array.clone(),
                    fields
                        .into_iter()
                        .enumerate()
                        .map(|(i, s)| (Rc::from((i + 1).to_string()), Value::Text(s)))
                        .collect(),
                );
                self.vars.remove(array);
                Value::Number(len as f64)
            }
            "sub" | "gsub" => Value::Number(self.substitute(args, name == "gsub")? as f64),
            "match" => {
                let subject = self.text_arg(args, 0)?;
                let pattern = self.pattern(args.get(1).copied())?;
                self.meter.work(subject.len().div_ceil(128))?;
                let matched = self
                    .regex(&pattern)?
                    .find(subject.as_bytes())
                    .ok()
                    .flatten();
                let (start, length) = matched.map_or((0.0, -1.0), |m| {
                    let prefix = String::from_utf8_lossy(&subject.as_bytes()[..m.start()]);
                    let matched = String::from_utf8_lossy(m.as_bytes());
                    (
                        (prefix.chars().count() + 1) as f64,
                        matched.chars().count() as f64,
                    )
                });
                self.vars.insert("RSTART".into(), Value::Number(start));
                self.vars.insert("RLENGTH".into(), Value::Number(length));
                Value::Number(start)
            }
            "sprintf" => Value::text(String::from_utf8_lossy(&self.format(args)?).into_owned()),
            "tolower" | "toupper" => {
                let text = self.text_arg(args, 0)?;
                self.meter.allocate(text.len().saturating_mul(3))?;
                let text = if name == "tolower" {
                    text.to_lowercase()
                } else {
                    text.to_uppercase()
                };
                self.bytes(text.len(), "case conversion")?;
                Value::text(text)
            }
            "int" => Value::Number(self.arg(args, 0)?.number().trunc()),
            "sqrt" => Value::Number(self.arg(args, 0)?.number().sqrt()),
            "exp" => Value::Number(self.arg(args, 0)?.number().exp()),
            "log" => Value::Number(self.arg(args, 0)?.number().ln()),
            "sin" => Value::Number(self.arg(args, 0)?.number().sin()),
            "cos" => Value::Number(self.arg(args, 0)?.number().cos()),
            "atan2" => Value::Number(
                self.arg(args, 0)?
                    .number()
                    .atan2(self.arg(args, 1)?.number()),
            ),
            "rand" => Value::Number(self.random.next()),
            "srand" => {
                let seed = if args.is_empty() {
                    random::clock_seed()
                } else {
                    self.arg(args, 0)?.number() as i64 as u32
                };
                self.random = random::Generator::new(seed);
                Value::Number(0.0)
            }
            _ => {
                return Err(ShellError::unsupported(format!(
                    "awk {name}() is not supported in VFS awk."
                )));
            }
        })
    }

    /// Expand ampersand and escaped ampersand per match, checking growth
    /// before appending each piece of the replacement.
    fn substitute(&mut self, args: &[Id], global: bool) -> Result<usize> {
        let [pattern, replacement, rest @ ..] = args else {
            return Err(ShellError::invalid(
                "awk: sub/gsub require a regex and a replacement.",
            ));
        };
        let pattern = self.pattern(Some(*pattern))?;
        let value = self.eval(*replacement)?;
        let replacement = self.string(value, false)?;
        let target = rest.first().copied();
        let subject = if let Some(target) = target {
            let value = self.eval(target)?;
            self.string(value, false)?
        } else {
            self.record.clone()
        };
        self.meter.work(subject.len().div_ceil(128))?;
        let re = self.regex(&pattern)?;
        let mut output = Vec::new();
        let mut end = 0;
        let mut count = 0;
        let mut size = subject.len();
        for matched in matches(&re, &subject) {
            self.tick()?;
            let matched = matched
                .map_err(|_| ShellError::invalid("awk: regular expression failed to run."))?;
            self.meter.allocate(matched.start() - end)?;
            output.extend_from_slice(&subject.as_bytes()[end..matched.start()]);
            end = matched.end();
            size -= matched.as_bytes().len();
            self.meter.work(replacement.len().div_ceil(128))?;
            let mut bytes = replacement.as_bytes().iter().peekable();
            while let Some(&byte) = bytes.next() {
                let literal = [byte];
                let piece = match byte {
                    b'&' => matched.as_bytes(),
                    b'\\' if matches!(bytes.peek(), Some(b'&' | b'\\')) => {
                        let Some(escaped) = bytes.next() else {
                            break;
                        };
                        std::slice::from_ref(escaped)
                    }
                    _ => &literal,
                };
                size = size.saturating_add(piece.len());
                self.bytes(size, "sub/gsub result")?;
                self.meter.allocate(piece.len())?;
                output.extend_from_slice(piece);
            }
            count += 1;
            if !global {
                break;
            }
        }
        if count > 0 {
            self.meter.allocate(subject.len() - end)?;
            output.extend_from_slice(&subject.as_bytes()[end..]);
            let result = Rc::from(String::from_utf8_lossy(&output).as_ref());
            if let Some(target) = target {
                self.store(target, Value::Text(result))?;
            } else {
                self.set_record(result);
            }
        }
        Ok(count)
    }
}

fn field_count(count: usize) -> Result<()> {
    if count > MAX_FIELDS {
        Err(ShellError::hint(
            format!("awk: field {count} exceeds the VFS limit of {MAX_FIELDS} fields."),
            "Assign a smaller NF or field index.",
        ))
    } else {
        Ok(())
    }
}

fn arithmetic(op: &str, left: f64, right: f64) -> Result<f64> {
    Ok(match op {
        "+" => left + right,
        "-" => left - right,
        "*" => left * right,
        "/" if right == 0.0 => return Err(ShellError::invalid("awk: division by zero.")),
        "%" if right == 0.0 => return Err(ShellError::invalid("awk: division by zero in %.")),
        "/" => left / right,
        "%" => left % right,
        "^" => left.powf(right),
        _ => return Err(ShellError::invalid(format!("awk: unknown operator {op}."))),
    })
}
