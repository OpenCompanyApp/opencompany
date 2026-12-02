//! Data emitted by the virtual shell lexer, before any filesystem access.

use serde::Serialize;

/// Relationship of one pipeline to the preceding pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Connector {
    /// Execute regardless of the previous exit status.
    #[serde(rename = ";")]
    Always,
    /// Execute when the previous status is zero.
    #[serde(rename = "&&")]
    OnSuccess,
    /// Execute when the previous status is nonzero.
    #[serde(rename = "||")]
    OnFailure,
}

impl Connector {
    pub(crate) fn token(self) -> &'static str {
        match self {
            Self::Always => ";",
            Self::OnSuccess => "&&",
            Self::OnFailure => "||",
        }
    }
}

/// A sequence of simple commands connected by pipes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Group {
    /// The preceding list operator, absent on the first group.
    pub operator: Option<Connector>,
    /// Commands in evaluation order.
    pub pipeline: Vec<Command>,
}

/// A simple command with quote and redirection details preserved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Command {
    /// Quote-removed words, including the command name.
    pub words: Vec<String>,
    /// Whether a word starts with quoted or escaped text, by index in words.
    pub literal: Vec<bool>,
    /// Whether a word has an unquoted glob metacharacter, by index in words.
    pub glob: Vec<bool>,
    /// Redirections in source order. The caller must preserve that order.
    pub redirections: Vec<Redirect>,
    /// Literal heredoc or here-string bytes, if set.
    pub stdin: Option<String>,
    /// Whether to invert the command's status.
    pub negate: bool,
    /// Source text used in diagnostics, with outer separators removed.
    pub source: String,
}

/// The stream whose destination changes in a redirection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Stream {
    /// Standard input.
    Stdin,
    /// Standard output.
    Stdout,
    /// Standard error.
    Stderr,
}

/// Operation requested on the redirection target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RedirectMode {
    /// Read bytes from a virtual path.
    Read,
    /// Replace the target's content.
    Overwrite,
    /// Append to the target's content.
    Append,
    /// Duplicate the current destination of the other stream.
    Merge,
}

/// One redirection, with a path relative to the runtime working directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Redirect {
    /// Stream to redirect.
    pub stream: Stream,
    /// Mode of the redirection.
    pub mode: RedirectMode,
    /// Path before normalization, or descriptor marker "&1"/"&2" for a merge.
    pub path: String,
}
