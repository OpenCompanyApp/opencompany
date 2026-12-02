//! Diagnostics: located messages about the input, shared by every renderer.
//!
//! A render that fails returns its problems as values, never as printed text.
//! Each [`Diagnostic`] carries the message, the position in the input it refers
//! to, and the hints and call trace Typst attaches, so the application can show
//! an agent exactly what to change.

use std::fmt;

use serde::{Deserialize, Serialize};

/// How serious a [`Diagnostic`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    /// The render failed; nothing was produced.
    Error,
    /// The render succeeded, but the output may not be what was meant.
    Warning,
}

/// A position in an input file.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Location {
    /// Virtual path of the file, for example `/main.typ`.
    pub file: String,
    /// Line, counting from 1.
    pub line: usize,
    /// Column, counting characters from 1.
    pub column: usize,
}

impl fmt::Display for Location {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}:{}", self.file, self.line, self.column)
    }
}

/// One step in the call trace of a [`Diagnostic`], for example
/// "while calling `table`".
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TracePoint {
    /// What was happening.
    pub message: String,
    /// Where, when the step maps to a position in the input.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<Location>,
}

/// An error or warning about an input file.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Diagnostic {
    /// Error or warning.
    pub severity: Severity,
    /// What is wrong, in one sentence.
    pub message: String,
    /// Where, when the problem maps to a position in the input.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<Location>,
    /// How to fix or work around the problem.
    #[serde(default)]
    pub hints: Vec<String>,
    /// The calls that led to the problem, outermost first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trace: Vec<TracePoint>,
}

impl Diagnostic {
    /// An error without a position.
    pub fn error(message: impl Into<String>) -> Self {
        Self {
            severity: Severity::Error,
            message: message.into(),
            location: None,
            hints: Vec::new(),
            trace: Vec::new(),
        }
    }

    /// A warning without a position.
    pub fn warning(message: impl Into<String>) -> Self {
        Self {
            severity: Severity::Warning,
            ..Self::error(message)
        }
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.severity, self.message)?;
        if let Some(location) = &self.location {
            write!(f, " (at {location})")?;
        }
        for hint in &self.hints {
            write!(f, "\n  hint: {hint}")?;
        }
        for point in &self.trace {
            write!(f, "\n  {}", point.message)?;
        }
        Ok(())
    }
}

impl fmt::Display for Severity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Error => "error",
            Self::Warning => "warning",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The wire shape is part of the sandbox contract: a diagnostic must survive
    // a JSON round trip without losing its position or growing empty lists.
    #[test]
    fn round_trips_compactly() {
        let diagnostic = Diagnostic {
            severity: Severity::Error,
            message: "unknown variable: x".into(),
            location: Some(Location {
                file: "/main.typ".into(),
                line: 3,
                column: 5,
            }),
            hints: vec!["did you mean `y`?".into()],
            trace: Vec::new(),
        };
        let json = serde_json::to_string(&diagnostic).unwrap();
        assert_eq!(
            json,
            "{\"severity\":\"error\",\"message\":\"unknown variable: x\",\
             \"location\":{\"file\":\"/main.typ\",\"line\":3,\"column\":5},\
             \"hints\":[\"did you mean `y`?\"]}"
        );
        assert_eq!(
            serde_json::from_str::<Diagnostic>(&json).unwrap(),
            diagnostic
        );
        assert_eq!(
            diagnostic.to_string(),
            "error: unknown variable: x (at /main.typ:3:5)\n  hint: did you mean `y`?"
        );
        assert_eq!(
            Diagnostic::warning("low ink").to_string(),
            "warning: low ink"
        );
    }
}
