//! Parse the VFS awk dialect into a flat expression arena. Statements can
//! nest, but a depth guard bounds their parser and evaluator stacks.

use super::{Expr, Id, Program, Rule, Stmt, Value};
use crate::{
    ShellError,
    transform::{MAX_DEPTH, Result, decimal_prefix, ident_len},
};

const KEYWORDS: &[&str] = &[
    "BEGIN", "END", "if", "else", "while", "for", "do", "break", "continue", "next", "nextfile",
    "exit", "print", "printf", "delete", "in", "getline", "function", "func", "return",
];
const BUILTINS: &[&str] = &[
    "length", "substr", "index", "split", "sub", "gsub", "match", "sprintf", "tolower", "toupper",
    "int", "sqrt", "exp", "log", "sin", "cos", "atan2", "rand", "srand", "system", "close",
    "fflush",
];
const SYMBOLS: &[&str] = &[
    "&&", "||", "==", "!=", "<=", ">=", "!~", "++", "--", "+=", "-=", "*=", "/=", "%=", "^=", "**",
    ">>", "{", "}", "(", ")", "[", "]", ";", ",", "+", "-", "*", "/", "%", "^", "!", "<", ">", "|",
    "?", ":", "~", "=", "$",
];

#[derive(Clone)]
enum Token {
    Symbol(&'static str),
    Keyword(&'static str),
    Builtin(&'static str),
    Name(String, bool),
    Text(String),
    Number(f64),
    Regex(String),
}

impl Token {
    fn describe(&self) -> String {
        match self {
            Self::Symbol(s) | Self::Keyword(s) | Self::Builtin(s) => (*s).into(),
            Self::Name(s, _) | Self::Text(s) | Self::Regex(s) => s.clone(),
            Self::Number(n) => n.to_string(),
        }
    }

    /// Slash starts a regex only when the previous token cannot end an operand.
    fn allows_regex(&self) -> bool {
        !matches!(
            self,
            Self::Text(_)
                | Self::Number(_)
                | Self::Name(..)
                | Self::Regex(_)
                | Self::Symbol(")" | "]" | "$" | "++" | "--")
                | Self::Keyword("getline")
                | Self::Builtin("length")
        )
    }

    fn starts_operand(&self) -> bool {
        matches!(
            self,
            Self::Text(_)
                | Self::Number(_)
                | Self::Name(..)
                | Self::Regex(_)
                | Self::Symbol("$" | "(" | "!" | "++" | "--")
                | Self::Builtin(_)
        )
    }
}

fn syntax(detail: impl std::fmt::Display) -> ShellError {
    ShellError::hint(
        format!("awk: syntax error: {detail}."),
        "Example: awk -F, 'NR>1 {sum += $3} END {print sum}' /files/data.csv",
    )
}

/// Scan an awk string or regular expression, preserving the dialect's
/// backslash rules and ignoring regex delimiters inside bracket classes.
fn quoted(bytes: &[u8], i: &mut usize, regex: bool) -> Result<String> {
    let end = if regex { b'/' } else { b'"' };
    let mut class = false;
    let mut out = Vec::new();
    *i += 1;
    while let Some(&c) = bytes.get(*i) {
        *i += 1;
        if c == end && !class {
            return Ok(String::from_utf8_lossy(&out).into_owned());
        }
        if c == b'\\'
            && let Some(&e) = bytes.get(*i)
        {
            *i += 1;
            let decoded = if regex {
                (e == b'/').then_some(e)
            } else {
                match e {
                    b'n' => Some(b'\n'),
                    b't' => Some(b'\t'),
                    b'r' => Some(b'\r'),
                    b'a' => Some(7),
                    b'b' => Some(8),
                    b'f' => Some(12),
                    b'v' => Some(11),
                    b'\\' | b'"' | b'/' => Some(e),
                    _ => None,
                }
            };
            if decoded.is_none() {
                out.push(b'\\');
            }
            out.push(decoded.unwrap_or(e));
        } else {
            if regex {
                match c {
                    b'[' => class = true,
                    b']' => class = false,
                    b'\n' => return Err(syntax("newline in regex")),
                    _ => {}
                }
            }
            out.push(c);
        }
    }
    Err(syntax(if regex {
        "unterminated regex"
    } else {
        "unterminated string"
    }))
}

/// Produce inert tokens. ASCII syntax tokens never split a UTF-8 character.
fn lex(source: &str) -> Result<Vec<Token>> {
    let bytes = source.as_bytes();
    let mut i = 0;
    let mut tokens = Vec::new();
    while let Some(&c) = bytes.get(i) {
        let rest = &source[i..];
        let token = match c {
            b' ' | b'\t' | b'\r' => {
                i += 1;
                continue;
            }
            b'\\' if bytes.get(i + 1) == Some(&b'\n') => {
                i += 2;
                continue;
            }
            b'#' => {
                i += rest.find('\n').unwrap_or(rest.len());
                continue;
            }
            b'\n' => {
                i += 1;
                Token::Symbol("nl")
            }
            b'"' => Token::Text(quoted(bytes, &mut i, false)?),
            b'/' if tokens.last().is_none_or(Token::allows_regex) => {
                Token::Regex(quoted(bytes, &mut i, true)?)
            }
            b'0'..=b'9' | b'.' if c != b'.' || bytes.get(i + 1).is_some_and(u8::is_ascii_digit) => {
                let hex = if rest.starts_with("0x") || rest.starts_with("0X") {
                    rest.as_bytes()[2..]
                        .iter()
                        .take_while(|b| b.is_ascii_hexdigit())
                        .count()
                } else {
                    0
                };
                if hex > 0 {
                    let number = rest.as_bytes()[2..hex + 2].iter().fold(0.0, |n, b| {
                        n * 16.0 + f64::from(char::from(*b).to_digit(16).unwrap_or_default())
                    });
                    i += hex + 2;
                    Token::Number(number)
                } else {
                    let len = decimal_prefix(rest.as_bytes());
                    i += len;
                    Token::Number(rest[..len].parse().unwrap_or_default())
                }
            }
            b'A'..=b'Z' | b'a'..=b'z' | b'_' => {
                let len = ident_len(rest.as_bytes());
                let name = &rest[..len];
                i += len;
                if let Some(&word) = KEYWORDS.iter().find(|&&word| word == name) {
                    Token::Keyword(word)
                } else if let Some(&word) = BUILTINS.iter().find(|&&word| word == name) {
                    Token::Builtin(word)
                } else {
                    Token::Name(name.into(), bytes.get(i) == Some(&b'('))
                }
            }
            _ => {
                let Some(&op) = SYMBOLS.iter().find(|&&op| rest.starts_with(op)) else {
                    return Err(syntax(format!(
                        "unexpected character \"{}\"",
                        rest.chars().next().unwrap_or_default()
                    )));
                };
                i += op.len();
                Token::Symbol(if op == "**" { "^" } else { op })
            }
        };
        tokens.push(token);
    }
    tokens.push(Token::Symbol("eof"));
    Ok(tokens)
}

struct Parser {
    tokens: Vec<Token>,
    i: usize,
    depth: usize,
    print: bool,
    nodes: Vec<Expr>,
}

/// Collect BEGIN, END and record rules in source order without evaluating
/// them or opening files. Program size is already bounded by the shell lexer.
pub(super) fn parse(source: &str) -> Result<Program> {
    let mut parser = Parser {
        tokens: lex(source)?,
        i: 0,
        depth: 0,
        print: false,
        nodes: Vec::new(),
    };
    let mut program = Program::default();
    parser.terminators();
    while !parser.at("eof") {
        match parser.kind() {
            "BEGIN" => {
                parser.i += 1;
                program.begin.push(parser.block()?);
            }
            "END" => {
                parser.i += 1;
                program.end.push(parser.block()?);
            }
            "function" | "func" => {
                return Err(ShellError::suggestion(
                    "awk user-defined functions are not supported in VFS awk.",
                    "Inline the logic, or use Code Mode (code_exec).",
                ));
            }
            _ => {
                let start = (!parser.at("{")).then(|| parser.expr(0)).transpose()?;
                let end = if parser.take(",") {
                    parser.newlines();
                    Some(parser.expr(0)?)
                } else {
                    None
                };
                let action = parser.at("{").then(|| parser.block()).transpose()?;
                program.rules.push(Rule { start, end, action });
            }
        }
        parser.terminators();
    }
    program.nodes = parser.nodes;
    Ok(program)
}

impl Parser {
    fn token(&self) -> &Token {
        &self.tokens[self.i]
    }

    fn kind(&self) -> &'static str {
        match self.token() {
            Token::Symbol(s) | Token::Keyword(s) => s,
            Token::Name(..) => "name",
            _ => "",
        }
    }

    fn at(&self, kind: &str) -> bool {
        self.kind() == kind
    }

    fn take(&mut self, kind: &str) -> bool {
        if self.at(kind) {
            self.i += 1;
            true
        } else {
            false
        }
    }

    fn expect(&mut self, kind: &str) -> Result<()> {
        if self.take(kind) {
            Ok(())
        } else {
            Err(syntax(format!(
                "expected \"{kind}\" but found \"{}\"",
                self.token().describe()
            )))
        }
    }

    fn newlines(&mut self) {
        while self.take("nl") {}
    }
    fn terminators(&mut self) {
        while self.take("nl") || self.take(";") {}
    }
    fn at_end(&self) -> bool {
        matches!(self.kind(), ";" | "nl" | "}" | "eof")
    }
    fn name(&mut self) -> Result<String> {
        if let Token::Name(name, _) = self.token().clone() {
            self.i += 1;
            Ok(name)
        } else {
            Err(syntax("expected a name"))
        }
    }

    fn node(&mut self, expr: Expr) -> Id {
        let id = self.nodes.len();
        self.nodes.push(expr);
        id
    }

    /// Guard recursive syntax even when nesting has no corresponding AST node.
    fn nested<T>(&mut self, parse: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        if self.depth >= MAX_DEPTH {
            return Err(syntax("program nested too deeply"));
        }
        self.depth += 1;
        let result = parse(self);
        self.depth -= 1;
        result
    }

    fn block(&mut self) -> Result<Stmt> {
        self.newlines();
        self.expect("{")?;
        self.terminators();
        let mut body = Vec::new();
        while !self.take("}") {
            if self.at("eof") {
                return Err(syntax("missing }"));
            }
            body.push(self.statement()?);
            self.terminators();
        }
        Ok(Stmt::Block(body))
    }

    fn parenthesized(&mut self) -> Result<Id> {
        self.expect("(")?;
        let value = self.expr(0)?;
        self.expect(")")?;
        Ok(value)
    }

    /// Parse recursive statement bodies and require a terminator after simple statements.
    fn statement(&mut self) -> Result<Stmt> {
        self.nested(|p| {
            let kind = p.kind();
            Ok(match kind {
                "{" => p.block()?,
                ";" => {
                    p.i += 1;
                    Stmt::Block(Vec::new())
                }
                "if" => {
                    p.i += 1;
                    let cond = p.parenthesized()?;
                    p.newlines();
                    let yes = p.statement()?;
                    let save = p.i;
                    p.terminators();
                    let no = if p.take("else") {
                        p.newlines();
                        Some(Box::new(p.statement()?))
                    } else {
                        p.i = save;
                        None
                    };
                    Stmt::If(cond, Box::new(yes), no)
                }
                "while" | "do" | "for" => {
                    p.i += 1;
                    p.loop_statement(kind)?
                }
                _ => {
                    let statement = p.simple()?;
                    if !p.at_end() {
                        return Err(syntax("expected ; or newline after statement"));
                    }
                    statement
                }
            })
        })
    }

    /// Lower the loop variants into one bounded execution path.
    fn loop_statement(&mut self, kind: &str) -> Result<Stmt> {
        let (mut init, mut step) = (None, None);
        let cond = match kind {
            "do" => {
                self.newlines();
                let body = self.statement()?;
                self.terminators();
                if !self.take("while") {
                    return Err(syntax("expected while after do body"));
                }
                return Ok(Stmt::Loop(
                    None,
                    Some(self.parenthesized()?),
                    None,
                    Box::new(body),
                    true,
                ));
            }
            "while" => Some(self.parenthesized()?),
            _ => {
                self.expect("(")?;
                if self.at("name")
                    && matches!(self.tokens.get(self.i + 1), Some(Token::Keyword("in")))
                {
                    let variable = self.name()?;
                    self.i += 1;
                    let array = self.name()?;
                    self.expect(")")?;
                    self.newlines();
                    return Ok(Stmt::ForIn(variable, array, Box::new(self.statement()?)));
                }
                if !self.at(";") {
                    init = Some(Box::new(self.simple()?));
                }
                self.expect(";")?;
                self.newlines();
                let cond = (!self.at(";")).then(|| self.expr(0)).transpose()?;
                self.expect(";")?;
                self.newlines();
                if !self.at(")") {
                    step = Some(Box::new(self.simple()?));
                }
                self.expect(")")?;
                cond
            }
        };
        let body = if self.take(";") {
            Stmt::Block(Vec::new())
        } else {
            self.newlines();
            self.statement()?
        };
        Ok(Stmt::Loop(init, cond, step, Box::new(body), false))
    }

    fn print_end(&self) -> bool {
        self.at_end() || matches!(self.kind(), ">" | ">>" | "|")
    }

    /// In print arguments a bare > is redirection. Parentheses restore
    /// comparison syntax and can also enclose the entire argument list.
    fn print_args(&mut self) -> Result<Vec<Id>> {
        if self.print_end() {
            return Ok(Vec::new());
        }
        let save = self.i;
        if self.take("(") {
            let nodes = self.nodes.len();
            self.print = false;
            let args = self.list(")")?;
            self.expect(")")?;
            if self.print_end() {
                return Ok(args);
            }
            self.i = save;
            self.nodes.truncate(nodes);
        }
        self.print = true;
        self.list("")
    }

    fn simple(&mut self) -> Result<Stmt> {
        let kind = self.kind();
        Ok(match kind {
            "print" | "printf" => {
                self.i += 1;
                let args = self.print_args();
                self.print = false;
                let args = args?;
                if matches!(self.kind(), ">" | ">>" | "|") {
                    return Err(ShellError::suggestion(
                        "awk output redirection (print > file, print | cmd) is not supported in VFS awk.",
                        "Redirect the whole awk command instead: awk '...' input > /files/out.txt",
                    ));
                }
                if kind == "printf" && args.is_empty() {
                    return Err(syntax("printf requires a format"));
                }
                Stmt::Print(args, kind == "printf")
            }
            "next" | "nextfile" => {
                self.i += 1;
                Stmt::Next
            }
            "break" => {
                self.i += 1;
                Stmt::Break
            }
            "continue" => {
                self.i += 1;
                Stmt::Continue
            }
            "exit" => {
                self.i += 1;
                Stmt::Exit((!self.at_end()).then(|| self.expr(0)).transpose()?)
            }
            "delete" => {
                self.i += 1;
                let name = self.name()?;
                let sub = self.take("[").then(|| self.delimited("]")).transpose()?;
                Stmt::Delete(name, sub)
            }
            "getline" => {
                return Err(ShellError::suggestion(
                    "awk getline is not supported in VFS awk.",
                    "Process input line by line with patterns, or join files first.",
                ));
            }
            "return" => {
                return Err(ShellError::unsupported(
                    "awk return is only valid in user functions, which VFS awk does not support.",
                ));
            }
            _ => Stmt::Eval(self.expr(0)?),
        })
    }

    fn list(&mut self, closer: &str) -> Result<Vec<Id>> {
        if !closer.is_empty() && self.at(closer) {
            return Ok(Vec::new());
        }
        let mut args = vec![self.expr(0)?];
        while self.take(",") {
            self.newlines();
            args.push(self.expr(0)?);
        }
        Ok(args)
    }

    fn delimited(&mut self, closer: &str) -> Result<Vec<Id>> {
        let list = self.list(closer)?;
        self.expect(closer)?;
        Ok(list)
    }

    /// Precedence climbing keeps implicit concatenation, right-associative
    /// assignment and exponentiation, and the awk-specific membership syntax.
    fn expr(&mut self, min: u8) -> Result<Id> {
        self.nested(|p| {
            let mut left = if matches!(p.kind(), "!" | "-" | "+") {
                let op = p.kind();
                p.i += 1;
                let expr = p.expr(12)?;
                p.node(Expr::Unary(op, expr))
            } else {
                p.inc()?
            };
            let mut compared = false;
            loop {
                let mut op = p.kind();
                let prec = match op {
                    "=" | "+=" | "-=" | "*=" | "/=" | "%=" | "^=" => 1,
                    "?" => 2,
                    "||" => 3,
                    "&&" => 4,
                    "in" => 5,
                    "~" | "!~" => 6,
                    "<" | "<=" | "==" | "!=" | ">=" | ">"
                        if !(op == ">" && p.print) && !compared =>
                    {
                        7
                    }
                    "+" | "-" => 9,
                    "*" | "/" | "%" => 10,
                    "^" => 12,
                    _ if p.token().starts_operand() => {
                        op = "concat";
                        8
                    }
                    _ => break,
                };
                if prec < min {
                    break;
                }
                if op != "concat" {
                    p.i += 1;
                }
                left = match op {
                    "?" => {
                        p.newlines();
                        let yes = p.expr(2)?;
                        p.newlines();
                        p.expect(":")?;
                        p.newlines();
                        let no = p.expr(2)?;
                        p.node(Expr::Choose(left, yes, no))
                    }
                    "in" => {
                        let name = p.name()?;
                        let keys = match &p.nodes[left] {
                            Expr::Group(keys) => keys.clone(),
                            _ => vec![left],
                        };
                        p.node(Expr::In(name, keys))
                    }
                    _ => {
                        if prec == 1 && !p.lvalue(left) {
                            return Err(syntax("assignment to a non-variable"));
                        }
                        if prec == 1 || matches!(op, "&&" | "||") {
                            p.newlines();
                        }
                        let right = p.expr(prec + u8::from(prec != 1 && op != "^"))?;
                        compared |= prec == 7;
                        if prec == 1 {
                            p.node(Expr::Assign(op, left, right))
                        } else {
                            p.node(Expr::Binary(op, left, right))
                        }
                    }
                };
            }
            Ok(left)
        })
    }

    fn lvalue(&self, id: Id) -> bool {
        matches!(
            self.nodes[id],
            Expr::Var(_) | Expr::Index(..) | Expr::Field(_)
        )
    }

    fn inc(&mut self) -> Result<Id> {
        let op = self.kind();
        if matches!(op, "++" | "--") {
            self.i += 1;
            let target = self.nested(Self::inc)?;
            if !self.lvalue(target) {
                return Err(syntax("++/-- requires a variable"));
            }
            return Ok(self.node(Expr::Inc(op == "++", true, target)));
        }
        let target = self.primary()?;
        let op = self.kind();
        if self.lvalue(target) && matches!(op, "++" | "--") {
            self.i += 1;
            return Ok(self.node(Expr::Inc(op == "++", false, target)));
        }
        Ok(target)
    }

    /// A field operand binds more tightly than ++, except the prefix
    /// forms immediately following the dollar sign.
    fn primary(&mut self) -> Result<Id> {
        let token = self.token().clone();
        self.i += 1;
        let expr = match token {
            Token::Number(n) => Expr::Literal(Value::Number(n)),
            Token::Text(text) => Expr::Literal(Value::text(text)),
            Token::Regex(pattern) => Expr::Regex(pattern),
            Token::Symbol("$") => {
                let op = self.kind();
                let operand = self.nested(|p| {
                    if matches!(op, "++" | "--" | "-") {
                        p.i += 1;
                    }
                    p.primary()
                })?;
                let operand = match op {
                    "++" | "--" => self.node(Expr::Inc(op == "++", true, operand)),
                    "-" => self.node(Expr::Unary("-", operand)),
                    _ => operand,
                };
                Expr::Field(operand)
            }
            Token::Symbol("(") => {
                let print = std::mem::replace(&mut self.print, false);
                let items = self.delimited(")")?;
                self.print = print;
                if items.len() != 1 && !self.at("in") {
                    return Err(syntax("a parenthesized list must be followed by \"in\""));
                }
                Expr::Group(items)
            }
            Token::Name(name, true) => {
                return Err(ShellError::suggestion(
                    format!("awk user-defined function {name}() is not supported in VFS awk."),
                    "Use the built-in functions (length substr index split sub gsub match sprintf tolower toupper int).",
                ));
            }
            Token::Name(name, false) if self.take("[") => Expr::Index(name, self.delimited("]")?),
            Token::Name(name, false) => Expr::Var(name),
            Token::Builtin(name) => {
                if matches!(name, "system" | "close" | "fflush") {
                    return Err(ShellError::suggestion(
                        format!("awk {name}() is not supported in VFS awk."),
                        "VFS awk cannot run commands or manage files; redirect the awk output instead.",
                    ));
                }
                let args = if self.take("(") {
                    let print = std::mem::replace(&mut self.print, false);
                    let list = self.delimited(")")?;
                    self.print = print;
                    list
                } else if name == "length" {
                    Vec::new()
                } else {
                    return Err(syntax(format!("{name} requires parentheses")));
                };
                Expr::Call(name, args)
            }
            Token::Keyword("getline") => {
                return Err(ShellError::unsupported(
                    "awk getline is not supported in VFS awk.",
                ));
            }
            _ => return Err(syntax(format!("unexpected {}", token.describe()))),
        };
        Ok(self.node(expr))
    }
}
