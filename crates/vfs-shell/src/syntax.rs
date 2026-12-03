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

/// A compiled script for the governed executor. The legacy lexer lowers
/// compatible input into this representation.
pub struct Script {
    /// Pipelines in order, including their conditional connectors.
    pub pipelines: Vec<Pipeline>,
}

/// One and-or list item. Compound commands can later occupy a pipeline stage
/// and share its stdin, output descriptors, and exit-status rules.
pub struct Pipeline {
    /// Operator connecting this pipeline to the previous one.
    pub operator: Option<Connector>,
    /// Stages in pipe order.
    pub stages: Vec<Stage>,
}

/// Executable syntax accepted by this version of the script evaluator.
#[non_exhaustive]
pub enum Stage {
    /// A legacy simple command after quote removal. Future rich syntax
    /// lowers expansion results to the same argv shape before dispatch.
    Simple(Command),
}

impl Stage {
    pub(crate) fn simple(&self) -> &Command {
        match self {
            Self::Simple(command) => command,
        }
    }
}

/// Compile compatible VFS source into inert executable syntax. The AST is
/// independent of storage and cannot open a host process.
pub fn parse_script(source: &str) -> Result<Script, crate::ShellError> {
    const MAX_SOURCE_BYTES: usize = 2_000_000;
    if source.len() > MAX_SOURCE_BYTES {
        return Err(crate::ShellError::hint(
            format!("VFS script exceeds the {MAX_SOURCE_BYTES}-byte source limit."),
            "Split the script into smaller calls.",
        ));
    }
    let pipelines = crate::parse(source)?
        .into_iter()
        .map(|group| Pipeline {
            operator: group.operator,
            stages: group.pipeline.into_iter().map(Stage::Simple).collect(),
        })
        .collect();
    Ok(Script { pipelines })
}
