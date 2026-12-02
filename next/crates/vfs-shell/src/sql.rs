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

/// Parsed arguments for `sql [--format table|csv|json] "SELECT …"`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SqlArgs<'a> {
    /// One shell argument containing the SQL text verbatim.
    pub query: &'a str,
    /// Render encoding, with the text table as the default.
    pub format: SqlOutputFormat,
}

impl<'a> SqlArgs<'a> {
    /// Validate argument shape without consulting storage or a query engine.
    /// The caller must pass the SQL text through its read-only statement gate.
    pub fn parse(argv: &'a [String]) -> Result<Self, ShellError> {
        let error = || ShellError::invalid("Usage: sql [--format table|csv|json] \"SELECT …\".");
        let (query, format) = match argv {
            [query] if !query.starts_with("--") => (query, "table"),
            [end, query] if end == "--" => (query, "table"),
            [flag, query] => (query, flag.strip_prefix("--format=").ok_or_else(error)?),
            [flag, format, query] if flag == "--format" => (query, format.as_str()),
            _ => return Err(error()),
        };
        let format = match format {
            "table" => SqlOutputFormat::Display,
            "csv" => SqlOutputFormat::Csv,
            "json" => SqlOutputFormat::Json,
            _ => return Err(error()),
        };
        if query.trim().is_empty() {
            return Err(error());
        }
        Ok(Self { query, format })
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
