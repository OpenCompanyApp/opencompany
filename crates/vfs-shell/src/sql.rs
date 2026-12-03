//! Pure command adapter for a host-registered `sql` command. The host chooses
//! permitted sources and supplies the rendered output from its SQL engine.

use crate::{CommandOutput, ShellError};

/// SQL stdout encoding requested in the shell.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SqlOutputFormat {
    /// Human-readable text table.
    Display,
    /// Comma-separated records.
    Csv,
    /// Structured JSON.
    Json,
}

/// Parsed arguments for `sql [--format table|csv|json] [--into TABLE] "SELECT …"`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SqlArgs<'a> {
    /// One shell argument containing the SQL text verbatim.
    pub query: &'a str,
    /// Render encoding, with the text table as the default.
    pub format: SqlOutputFormat,
    /// Explicit Table destination for a governed insert.
    pub into: Option<&'a str>,
}

impl<'a> SqlArgs<'a> {
    /// Validate argument shape without consulting storage or a query engine.
    pub fn parse(mut argv: &'a [String]) -> Result<Self, ShellError> {
        let error = || {
            ShellError::invalid("Usage: sql [--format table|csv|json] [--into TABLE] \"SELECT …\".")
        };
        let mut format = None;
        let mut into = None;
        while let Some((flag, rest)) = argv.split_first() {
            if flag == "--" {
                argv = rest;
                break;
            }
            if !flag.starts_with("--") {
                break;
            }
            let (name, value, rest) = if let Some((name, value)) = flag.split_once('=') {
                (name, value, rest)
            } else {
                let (value, rest) = rest.split_first().ok_or_else(error)?;
                (flag.as_str(), value.as_str(), rest)
            };
            match name {
                "--format" if format.is_none() => format = Some(value),
                "--into" if into.is_none() && !value.is_empty() => into = Some(value),
                _ => return Err(error()),
            }
            argv = rest;
        }
        let [query] = argv else {
            return Err(error());
        };
        if query.trim().is_empty() {
            return Err(error());
        }
        let format = match format.unwrap_or("table") {
            "table" => SqlOutputFormat::Display,
            "csv" => SqlOutputFormat::Csv,
            "json" => SqlOutputFormat::Json,
            _ => return Err(error()),
        };
        Ok(Self {
            query,
            format,
            into,
        })
    }
}

/// Convert the engine's budgeted output into shell streams. Keeping the
/// truncation notice on stderr allows downstream commands to parse stdout.
pub fn sql_segment(text: String, truncated: bool) -> CommandOutput {
    CommandOutput {
        stdout: text.into_bytes(),
        stderr: if truncated {
            "sql: result truncated\n".into()
        } else {
            String::new()
        },
        truncated,
        ..CommandOutput::default()
    }
}
