//! Lex the VFS jq dialect and parse precedence, postfix paths and
//! interpolation into a flat arena. Parsing has no storage or I/O effects.

use super::{Entry, Expr, Id, Program, Value, unsupported};
use crate::{
    ShellError,
    transform::{MAX_DEPTH, Result, decimal_prefix, ident_len},
};

const SYMBOLS: &[&str] = &[
    "//=", "|=", "+=", "-=", "*=", "/=", "%=", "==", "!=", "<=", ">=", "//", "?//", "..", ".", "|",
    ",", "(", ")", "[", "]", "{", "}", ":", ";", "?", "+", "-", "*", "/", "%", "<", ">", "=",
];
const KEYWORDS: &[&str] = &[
    "as", "def", "reduce", "foreach", "label", "import", "include", "catch", "or", "and", "then",
    "elif", "else", "end",
];
const ASSIGNMENT: &str = "jq assignment operators (=, |=, +=, ...) are not supported in VFS jq.";
const ASSIGNMENT_HINT: &str = "Build the new value with object construction ({a: .a, b: 1}) or use Code Mode (code_exec) for JSON rewrites.";

#[derive(Clone)]
enum Token {
    Symbol(&'static str),
    Keyword(&'static str),
    Ident(String),
    Field(String),
    Format(String),
    Text(Id),
    Number(String),
}

impl Token {
    fn describe(&self) -> String {
        match self {
            Self::Symbol("eof") => "end of program".into(),
            Self::Symbol(s) | Self::Keyword(s) => format!("\"{s}\""),
            Self::Ident(s) | Self::Field(s) | Self::Format(s) | Self::Number(s) => {
                format!("\"{s}\"")
            }
            Self::Text(_) => "\"str\"".into(),
        }
    }
}

fn syntax(detail: impl std::fmt::Display) -> ShellError {
    ShellError::hint(
        format!("jq: syntax error: {detail}."),
        r#"Examples: jq '.items[] | select(.status == "open") | .name', jq -r '.[] | [.id, .name] | @csv'"#,
    )
}

pub(super) fn parse(source: &str) -> Result<Program> {
    let mut nodes = Vec::new();
    let root = parse_into(source, &mut nodes, 0)?;
    Ok(Program { nodes, root })
}

fn add(nodes: &mut Vec<Expr>, expr: Expr) -> Id {
    let id = nodes.len();
    nodes.push(expr);
    id
}

fn parse_into(source: &str, nodes: &mut Vec<Expr>, depth: usize) -> Result<Id> {
    if depth >= MAX_DEPTH {
        return Err(syntax("program nested too deeply"));
    }
    let tokens = lex(source, nodes, depth)?;
    let mut parser = Parser {
        tokens,
        i: 0,
        depth,
        nodes,
    };
    if parser.at("eof") {
        return Ok(parser.node(Expr::Identity));
    }
    let root = parser.expr(0)?;
    if !parser.at("eof") {
        return Err(syntax(format!("unexpected {}", parser.token().describe())));
    }
    Ok(root)
}

/// Tokenize without fragmenting UTF-8. '$' is rejected as soon as it is
/// scanned, including a binding whose unsupported keyword appears earlier.
fn lex(source: &str, nodes: &mut Vec<Expr>, depth: usize) -> Result<Vec<Token>> {
    let bytes = source.as_bytes();
    let mut i = 0;
    let mut out = Vec::new();
    while let Some(&c) = bytes.get(i) {
        let rest = &source[i..];
        let follows = bytes.get(i + 1).copied().unwrap_or_default();
        let token = match c {
            b if b.is_ascii_whitespace() => {
                i += 1;
                continue;
            }
            b'#' => {
                i += rest.find('\n').unwrap_or(rest.len());
                continue;
            }
            b'"' | b'\'' => Token::Text(quoted(source, &mut i, nodes, depth)?),
            b'.' if name_start(follows) => {
                let len = 1 + ident_len(&bytes[i + 1..]);
                i += len;
                Token::Field(rest[1..len].into())
            }
            b'0'..=b'9' | b'.' if c != b'.' || follows.is_ascii_digit() => {
                let len = decimal_prefix(rest.as_bytes());
                i += len;
                Token::Number(rest[..len].into())
            }
            b if name_start(b) => {
                let mut len = ident_len(rest.as_bytes());
                while rest[len..].starts_with("::")
                    && rest.as_bytes().get(len + 2).is_some_and(|&b| name_start(b))
                {
                    len += 2 + ident_len(&rest.as_bytes()[len + 2..]);
                }
                i += len;
                let name = &rest[..len];
                if let Some(&keyword) = KEYWORDS.iter().find(|&&word| word == name) {
                    Token::Keyword(keyword)
                } else {
                    Token::Ident(name.into())
                }
            }
            b'@' if follows.is_ascii_alphanumeric() || follows == b'_' => {
                let len = 1 + ident_len(&bytes[i + 1..]);
                i += len;
                Token::Format(rest[1..len].into())
            }
            b'$' => {
                return Err(unsupported(
                    "jq variables ($name, --arg) are not supported in VFS jq.",
                    "Inline the literal value, or use Code Mode (code_exec).",
                ));
            }
            _ => {
                let Some(&symbol) = SYMBOLS.iter().find(|&&s| rest.starts_with(s)) else {
                    return Err(syntax(format!(
                        "unexpected character \"{}\"",
                        rest.chars().next().unwrap_or_default()
                    )));
                };
                i += symbol.len();
                Token::Symbol(symbol)
            }
        };
        out.push(token);
    }
    out.push(Token::Symbol("eof"));
    Ok(out)
}

fn name_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_'
}

/// A quoted token is a literal or a sequence of literal and filter nodes.
fn quoted(source: &str, i: &mut usize, nodes: &mut Vec<Expr>, depth: usize) -> Result<Id> {
    let bytes = source.as_bytes();
    let quote = bytes[*i];
    let mut literal = Vec::new();
    let mut parts = Vec::new();
    *i += 1;
    while let Some(&c) = bytes.get(*i) {
        *i += 1;
        if c == quote {
            let text = String::from_utf8_lossy(&literal).into_owned();
            if parts.is_empty() {
                return Ok(add(nodes, Expr::Literal(Value::text(text))));
            }
            if !text.is_empty() {
                parts.push(add(nodes, Expr::Literal(Value::text(text))));
            }
            return Ok(add(nodes, Expr::Interpolate(parts)));
        }
        if c != b'\\' {
            literal.push(c);
            continue;
        }
        let escape = bytes.get(*i).copied().unwrap_or_default();
        if quote == b'\'' {
            if matches!(escape, b'\'' | b'\\') {
                *i += 1;
                literal.push(escape);
            } else {
                literal.push(c);
            }
            continue;
        }
        *i += 1;
        if escape == b'(' {
            if !literal.is_empty() {
                let segment = String::from_utf8_lossy(&literal).into_owned();
                parts.push(add(nodes, Expr::Literal(Value::text(segment))));
                literal.clear();
            }
            let end = interpolation_end(bytes, *i)?;
            // Both bounds are just after '(' or at ')' and thus UTF-8 boundaries.
            parts.push(parse_into(&source[*i..end], nodes, depth + 1)?);
            *i = end + 1;
        } else if escape == b'u' {
            let hex = bytes
                .get(*i..*i + 4)
                .and_then(|hex| std::str::from_utf8(hex).ok())
                .filter(|s| s.bytes().all(|b| b.is_ascii_hexdigit()))
                .and_then(|s| u32::from_str_radix(s, 16).ok())
                .ok_or_else(|| syntax("invalid escape \\u in string"))?;
            *i += 4;
            if let Some(c) = char::from_u32(hex) {
                literal.extend(c.encode_utf8(&mut [0; 4]).as_bytes());
            }
        } else {
            literal.push(match escape {
                b'n' => b'\n',
                b't' => b'\t',
                b'r' => b'\r',
                b'b' => 8,
                b'f' => 12,
                b'"' | b'\\' | b'/' => escape,
                _ => {
                    return Err(syntax(format!(
                        "invalid escape \\{} in string",
                        if escape == 0 {
                            String::new()
                        } else {
                            char::from(escape).to_string()
                        }
                    )));
                }
            });
        }
    }
    Err(syntax("unterminated string"))
}

/// Find the closing paren while ignoring parens inside quoted filter data.
fn interpolation_end(bytes: &[u8], start: usize) -> Result<usize> {
    let mut depth = 1;
    let mut quoted = None;
    let mut i = start;
    while let Some(&c) = bytes.get(i) {
        if let Some(quote) = quoted {
            if c == quote {
                quoted = None;
            } else if c == b'\\' {
                i += 1;
            }
        } else {
            match c {
                b'"' | b'\'' => quoted = Some(c),
                b'(' => depth += 1,
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        return Ok(i);
                    }
                }
                _ => {}
            }
        }
        i += 1;
    }
    Err(syntax(r"unterminated \( interpolation"))
}

struct Parser<'a> {
    tokens: Vec<Token>,
    i: usize,
    depth: usize,
    nodes: &'a mut Vec<Expr>,
}

impl Parser<'_> {
    fn token(&self) -> &Token {
        &self.tokens[self.i]
    }
    fn kind(&self) -> &'static str {
        match self.token() {
            Token::Symbol(s) | Token::Keyword(s) => s,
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
                "expected \"{kind}\" but found {}",
                self.token().describe()
            )))
        }
    }

    fn node(&mut self, expr: Expr) -> Id {
        add(self.nodes, expr)
    }

    fn nested<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        if self.depth >= MAX_DEPTH {
            return Err(syntax("program nested too deeply"));
        }
        self.depth += 1;
        let result = f(self);
        self.depth -= 1;
        result
    }

    /// The object's value grammar admits pipes but excludes unparenthesized
    /// commas. Comparisons consume one operator at their precedence level.
    fn expr(&mut self, min: u8) -> Result<Id> {
        self.nested(|p| p.binary(min, false))
    }

    fn binary(&mut self, min: u8, no_comma: bool) -> Result<Id> {
        let mut left = if self.take("-") {
            let rhs = self.nested(|p| p.binary(9, no_comma))?;
            self.node(Expr::Negate(rhs))
        } else {
            let root = self.primary()?;
            self.postfix(root)?
        };
        let mut compared = false;
        loop {
            let op = self.kind();
            if matches!(op, "=" | "|=" | "+=" | "-=" | "*=" | "/=" | "%=" | "//=") {
                return Err(unsupported(ASSIGNMENT, ASSIGNMENT_HINT));
            }
            let prec = match op {
                "|" => 1,
                "," if !no_comma => 2,
                "//" => 3,
                "or" => 4,
                "and" => 5,
                "==" | "!=" | "<" | "<=" | ">" | ">=" if !compared => 6,
                "+" | "-" => 7,
                "*" | "/" | "%" => 8,
                _ => break,
            };
            if prec < min {
                break;
            }
            self.i += 1;
            let right =
                self.nested(|p| p.binary(prec + u8::from(!matches!(op, "|" | "//")), no_comma))?;
            compared |= prec == 6;
            left = self.node(Expr::Binary(op, left, right));
        }
        Ok(left)
    }

    /// Consume indexing, slices, iteration and optional filters in order.
    fn postfix(&mut self, mut root: Id) -> Result<Id> {
        loop {
            let expr = match self.token().clone() {
                Token::Field(name) => {
                    self.i += 1;
                    Expr::Field(root, name)
                }
                Token::Symbol(".")
                    if matches!(
                        self.tokens.get(self.i + 1),
                        Some(Token::Text(_) | Token::Symbol("["))
                    ) =>
                {
                    self.i += 1;
                    if let Token::Text(key) = self.token() {
                        let key = *key;
                        self.i += 1;
                        Expr::Index(root, key)
                    } else {
                        continue;
                    }
                }
                Token::Symbol("[") => {
                    self.i += 1;
                    if self.take("]") {
                        Expr::Iterate(root)
                    } else {
                        let from = (!self.at(":")).then(|| self.expr(0)).transpose()?;
                        let expr = if self.take(":") {
                            let to = (!self.at("]")).then(|| self.expr(0)).transpose()?;
                            Expr::Slice(root, from, to)
                        } else if let Some(index) = from {
                            Expr::Index(root, index)
                        } else {
                            return Err(syntax("expected an index"));
                        };
                        self.expect("]")?;
                        expr
                    }
                }
                Token::Symbol("?") => {
                    self.i += 1;
                    Expr::Try(root)
                }
                _ => break,
            };
            root = self.node(expr);
        }
        Ok(root)
    }

    fn primary(&mut self) -> Result<Id> {
        let token = self.token().clone();
        self.i += 1;
        let expr = match token {
            Token::Symbol(".") => {
                if let Token::Text(key) = self.token() {
                    let key = *key;
                    let root = self.node(Expr::Identity);
                    self.i += 1;
                    Expr::Index(root, key)
                } else {
                    Expr::Identity
                }
            }
            Token::Field(name) => {
                let root = self.node(Expr::Identity);
                Expr::Field(root, name)
            }
            Token::Symbol("..") => Expr::Recurse,
            Token::Number(n) => Expr::Literal(Value::parse_number(&n)?),
            Token::Text(id) => return Ok(id),
            Token::Format(name) => {
                if matches!(self.token(), Token::Text(_)) {
                    return Err(unsupported(
                        r#"jq @format "string" interpolation is not supported in VFS jq."#,
                        r#"Use "\(...)" interpolation and pipe the value through @csv/@tsv separately."#,
                    ));
                }
                Expr::Format(name)
            }
            Token::Symbol("(") => {
                let inner = self.expr(0)?;
                self.expect(")")?;
                return Ok(inner);
            }
            Token::Symbol("[") => {
                let inner = (!self.at("]")).then(|| self.expr(0)).transpose()?;
                self.expect("]")?;
                Expr::Array(inner)
            }
            Token::Symbol("{") => Expr::Object(self.object()?),
            Token::Ident(name) => self.identifier(name)?,
            Token::Keyword(
                name @ ("as" | "def" | "reduce" | "foreach" | "label" | "import" | "include"
                | "catch"),
            ) => return Err(reject_keyword(name)),
            _ => return Err(syntax(format!("unexpected {}", token.describe()))),
        };
        Ok(self.node(expr))
    }

    fn identifier(&mut self, name: String) -> Result<Expr> {
        Ok(match name.as_str() {
            "true" => Expr::Literal(Value::Bool(true)),
            "false" => Expr::Literal(Value::Bool(false)),
            "null" => Expr::Literal(Value::Null),
            "if" => self.conditional()?,
            "try" => {
                let body = self.nested(|p| {
                    let root = p.primary()?;
                    p.postfix(root)
                })?;
                if self.at("catch") {
                    return Err(ShellError::unsupported(
                        "jq try ... catch is not supported in VFS jq; use try EXPR or EXPR? to drop errors.",
                    ));
                }
                Expr::Try(body)
            }
            _ => {
                let mut args = Vec::new();
                if self.take("(") {
                    args.push(self.expr(0)?);
                    while self.take(";") {
                        args.push(self.expr(0)?);
                    }
                    self.expect(")")?;
                }
                Expr::Call(name, args)
            }
        })
    }

    fn conditional(&mut self) -> Result<Expr> {
        let cond = self.expr(0)?;
        self.expect("then")?;
        let yes = self.expr(0)?;
        let no = if self.take("elif") {
            let rest = self.nested(Self::conditional)?;
            Some(self.node(rest))
        } else {
            let no = self.take("else").then(|| self.expr(0)).transpose()?;
            self.expect("end")?;
            no
        };
        Ok(Expr::If(cond, yes, no))
    }

    fn object(&mut self) -> Result<Vec<Entry>> {
        let mut entries = Vec::new();
        while !self.take("}") {
            let token = self.token().clone();
            self.i += 1;
            let (key, shorthand) = match token {
                Token::Ident(name) | Token::Field(name) => (
                    self.node(Expr::Literal(Value::text(name.clone()))),
                    Some(name),
                ),
                Token::Keyword(name) => (
                    self.node(Expr::Literal(Value::text(name))),
                    Some(name.into()),
                ),
                Token::Text(id) => {
                    let name = match &self.nodes[id] {
                        Expr::Literal(Value::Text(s)) => Some(s.to_string()),
                        _ => None,
                    };
                    (id, name)
                }
                Token::Symbol("(") => {
                    let filter = self.expr(0)?;
                    self.expect(")")?;
                    (filter, None)
                }
                _ => return Err(syntax("expected an object key")),
            };
            let value = if self.take(":") {
                self.nested(|p| p.binary(0, true))?
            } else if let Some(name) = shorthand {
                let root = self.node(Expr::Identity);
                self.node(Expr::Field(root, name))
            } else {
                return Err(syntax("computed object keys need a value ({(.k): .v})"));
            };
            entries.push(Entry { key, value });
            if !self.take(",") && !self.at("}") {
                return Err(syntax("expected , or } in object"));
            }
        }
        Ok(entries)
    }
}

fn reject_keyword(name: &str) -> ShellError {
    unsupported(
        format!("jq {name} is not supported in VFS jq."),
        "Use map/select/sort_by/group_by/add for aggregation, or Code Mode (code_exec).",
    )
}
