//! Deterministic, byte-budgeted presentation of SQL results.
//! Truncation always stops at a complete record and leaves structured output valid.

use crate::{
    Error,
    arrow::{
        array::RecordBatch,
        datatypes::{DataType, Schema, SchemaRef},
        util::display::{ArrayFormatter, FormatOptions},
    },
};
use std::{fmt, io};

/// Requested result encoding.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Format {
    /// A compact text table with escaped control characters.
    Display,
    /// Comma-separated rows with a header and LF record endings.
    Csv,
    /// JSON with ordered `columns` and row arrays, preserving duplicate labels.
    Json,
}

/// Typed notice accompanying a successfully truncated result.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Truncation {
    /// The query had additional rows beyond its row limit.
    RowLimit {
        /// Configured row ceiling.
        max_rows: usize,
    },
    /// A result row would have exceeded the renderer's byte limit.
    ByteLimit {
        /// Configured presentation ceiling.
        max_bytes: usize,
    },
}

/// Query rows with their Arrow schema and the execution truncation notice.
#[derive(Debug)]
pub struct QueryResult {
    schema: SchemaRef,
    batches: Vec<RecordBatch>,
    truncation: Option<Truncation>,
}

/// A serialized result with an optional truncation notice separate from its text.
#[derive(Debug)]
pub struct Output {
    /// Complete records with machine-readable CSV/JSON kept free of diagnostics.
    pub text: String,
    /// First limit affecting the presentation. QueryResult retains its own row notice.
    pub truncation: Option<Truncation>,
}

impl QueryResult {
    pub(crate) fn new(
        schema: SchemaRef,
        batches: Vec<RecordBatch>,
        row_limit: Option<usize>,
    ) -> Self {
        Self {
            schema,
            batches,
            truncation: row_limit.map(|max_rows| Truncation::RowLimit { max_rows }),
        }
    }

    /// Access column labels and types, including for a result with no rows.
    pub fn schema(&self) -> &Schema {
        &self.schema
    }

    /// Borrow the typed rows, in execution order.
    pub fn batches(&self) -> &[RecordBatch] {
        &self.batches
    }

    /// Determine whether execution discarded rows before presentation.
    pub fn truncation(&self) -> Option<Truncation> {
        self.truncation
    }

    /// Render whole rows up to a UTF-8 byte budget, including the header and
    /// any JSON closing delimiters. A budget smaller than the header returns
    /// `Error::OutputLimit` so CSV/JSON consumers never get a partial document.
    pub fn render(&self, format: Format, max_bytes: usize) -> Result<Output, Error> {
        let suffix: &[u8] = if format == Format::Json { b"]}" } else { b"" };
        let row_budget = max_bytes
            .checked_sub(suffix.len())
            .ok_or(Error::OutputLimit { max_bytes })?;
        let mut output = Buffer::new(row_budget);
        header(&self.schema, format, &mut output).map_err(|_| Error::OutputLimit { max_bytes })?;
        let mut cell = Buffer::new(0);
        let mut first = true;
        let mut truncation = self.truncation;
        'batches: for batch in &self.batches {
            let options = FormatOptions::new().with_display_error(false);
            let formatters = batch
                .columns()
                .iter()
                .map(|column| ArrayFormatter::try_new(column.as_ref(), &options))
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| Error::Render)?;
            let nulls: Vec<_> = batch
                .columns()
                .iter()
                .map(|column| column.logical_nulls())
                .collect();
            for row in 0..batch.num_rows() {
                let start = output.bytes.len();
                let values = formatters
                    .iter()
                    .zip(&nulls)
                    .zip(batch.schema_ref().fields())
                    .map(|((formatter, nulls), field)| {
                        (
                            formatter.value(row),
                            nulls.as_ref().is_some_and(|nulls| nulls.is_null(row)),
                            field.data_type(),
                        )
                    });
                let result = write_row(format, &mut output, &mut cell, first, values);
                if output.full || cell.full {
                    output.bytes.truncate(start);
                    truncation = Some(Truncation::ByteLimit { max_bytes });
                    break 'batches;
                }
                result?;
                first = false;
            }
        }
        output.bytes.extend_from_slice(suffix);
        let text = String::from_utf8(output.bytes).map_err(|_| Error::Render)?;
        Ok(Output { text, truncation })
    }
}

/// Write one header, even if the result is empty.
fn header(schema: &Schema, format: Format, output: &mut Buffer) -> io::Result<()> {
    if format == Format::Json {
        output.append(b"{\"columns\":[")?;
    }
    for (index, field) in schema.fields().iter().enumerate() {
        separator(format, output, index)?;
        encode(format, output, field.name(), false, &DataType::Utf8)?;
    }
    output.append(if format == Format::Json {
        b"],\"rows\":["
    } else {
        b"\n"
    })
}

/// Format one row transactionally. The caller rolls back any partially
/// serialized record if a write would exceed its remaining byte budget.
fn write_row<'a>(
    format: Format,
    output: &mut Buffer,
    cell: &mut Buffer,
    first: bool,
    values: impl ExactSizeIterator<
        Item = (
            crate::arrow::util::display::ValueFormatter<'a>,
            bool,
            &'a DataType,
        ),
    >,
) -> Result<(), Error> {
    let finish = |output: &mut Buffer, bytes| output.append(bytes).map_err(|_| Error::Render);
    if format == Format::Json {
        finish(output, if first { b"[" } else { b",[" })?;
    }
    let single_field_csv = format == Format::Csv && values.len() == 1;
    for (index, (value, null, ty)) in values.enumerate() {
        separator(format, output, index).map_err(|_| Error::Render)?;
        cell.reset(output.remaining());
        if !null {
            value.write(cell).map_err(|_| Error::Render)?;
        }
        let text = std::str::from_utf8(&cell.bytes).map_err(|_| Error::Render)?;
        // A physically blank CSV record is skipped by most readers. Keep
        // a single null column as one quoted, empty field.
        encode(format, output, text, null && !single_field_csv, ty).map_err(|_| Error::Render)?;
    }
    finish(output, if format == Format::Json { b"]" } else { b"\n" })
}

fn separator(format: Format, output: &mut Buffer, index: usize) -> io::Result<()> {
    if index == 0 {
        return Ok(());
    }
    output.append(if format == Format::Display {
        b" | "
    } else {
        b","
    })
}

/// Escape display controls, quote CSV fields and emit native JSON numbers and
/// booleans. Decimal and temporal values remain exact strings in JSON.
fn encode(
    format: Format,
    output: &mut Buffer,
    text: &str,
    null: bool,
    ty: &DataType,
) -> io::Result<()> {
    match format {
        Format::Display if null => output.append(b"NULL"),
        Format::Display => {
            for symbol in text.chars() {
                if symbol.is_control() || matches!(symbol, '\\' | '|') {
                    if symbol == '|' {
                        output.append(b"\\|")?;
                    } else {
                        for escaped in symbol.escape_default() {
                            output.append(escaped.encode_utf8(&mut [0; 4]).as_bytes())?;
                        }
                    }
                } else {
                    output.append(symbol.encode_utf8(&mut [0; 4]).as_bytes())?;
                }
            }
            Ok(())
        }
        Format::Csv if null => Ok(()),
        Format::Csv => {
            if text.is_empty()
                || text
                    .bytes()
                    .any(|byte| matches!(byte, b',' | b'"' | b'\n' | b'\r'))
            {
                output.append(b"\"")?;
                for (index, part) in text.split('"').enumerate() {
                    if index > 0 {
                        output.append(b"\"\"")?;
                    }
                    output.append(part.as_bytes())?;
                }
                output.append(b"\"")
            } else {
                output.append(text.as_bytes())
            }
        }
        Format::Json if null => output.append(b"null"),
        Format::Json => match value_type(ty) {
            ty if ty.is_integer() || *ty == DataType::Boolean => output.append(text.as_bytes()),
            ty if ty.is_floating() && text.parse::<f64>().is_ok_and(|value| value.is_finite()) => {
                output.append(text.as_bytes())
            }
            ty if ty.is_floating() => output.append(b"null"),
            _ => serde_json::to_writer(output, text).map_err(io::Error::other),
        },
    }
}

/// Dictionary and run-end encodings are physical storage details.
fn value_type(ty: &DataType) -> &DataType {
    match ty {
        DataType::Dictionary(_, values) => value_type(values),
        DataType::RunEndEncoded(_, values) => value_type(values.data_type()),
        _ => ty,
    }
}

/// Byte-limited buffer shared by Arrow formatting and the JSON serializer.
struct Buffer {
    bytes: Vec<u8>,
    limit: usize,
    full: bool,
}

impl Buffer {
    fn new(limit: usize) -> Self {
        Self {
            bytes: Vec::new(),
            limit,
            full: false,
        }
    }

    fn remaining(&self) -> usize {
        self.limit - self.bytes.len()
    }

    fn reset(&mut self, limit: usize) {
        self.bytes.clear();
        self.limit = limit;
        self.full = false;
    }

    fn append(&mut self, bytes: &[u8]) -> io::Result<()> {
        if bytes.len() > self.remaining() {
            self.full = true;
            return Err(io::Error::other("SQL output budget exceeded"));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(())
    }
}

impl io::Write for Buffer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.append(bytes)?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl fmt::Write for Buffer {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.append(text.as_bytes()).map_err(|_| fmt::Error)
    }
}
