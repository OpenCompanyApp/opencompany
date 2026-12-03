//! Spreadsheets through `rust_xlsxwriter`.
//!
//! A [`Workbook`] is a list of [`Sheet`]s. A sheet has columns and rows of
//! typed [`Cell`]s, and a column may declare a [`ColumnKind`], which says what
//! plain values in it mean. A SQL result or a CSV-shaped table can therefore
//! be handed over without converting each value first:
//!
//! ```json
//! {
//!   "title": "Q4 revenue",
//!   "sheets": [{
//!     "name": "Revenue",
//!     "columns": [
//!       { "name": "Booked", "kind": "date" },
//!       { "name": "Account", "kind": "text" },
//!       { "name": "EUR", "kind": "number", "format": "thousands" },
//!       { "name": "Paid", "kind": "bool" }
//!     ],
//!     "rows": [["2026-12-02", "ACME", 12500.5, true], ["2026-12-03", "Globex", 300, false]]
//!   }]
//! }
//! ```
//!
//! Every sheet gets a styled header row, column widths fitted to the content
//! and a frozen header row, unless the input says otherwise.
//!
//! # Determinism
//!
//! The file carries no timestamp other than the one the request names as
//! [`Workbook::created`]. Without one the placeholder `1980-01-01T00:00:00Z`
//! is written, the earliest date the zip container can express. Formulas are
//! stored, not evaluated: a spreadsheet application computes them when it
//! opens the file, and shows `cached` until then.

use std::collections::BTreeSet;

use rust_xlsxwriter as xlsx;
use serde::{Deserialize, Deserializer, Serialize, de};
use unicode_width::UnicodeWidthStr;

use crate::date::{Date, DateTime, InvalidDate};
use crate::limited::LimitedWriter;
use crate::limits::{LimitError, Limits};

/// The narrowest and widest a column is fitted to, in Excel width units.
const MIN_COLUMN_WIDTH: f64 = 8.0;
const MAX_COLUMN_WIDTH: f64 = 60.0;
/// Beyond this an integer no longer fits a spreadsheet cell exactly.
const EXACT_INTEGER: i128 = 1 << 53;
/// The most digits after the point a number format may show.
const MAX_DECIMALS: u8 = 9;

/// A workbook: one or more sheets and the document properties.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Workbook {
    /// The sheets, in tab order. At least one.
    pub sheets: Vec<Sheet>,
    /// Document title.
    pub title: Option<String>,
    /// Document author.
    pub author: Option<String>,
    /// Document subject.
    pub subject: Option<String>,
    /// Company shown in the document properties.
    pub company: Option<String>,
    /// Creation and modification time written into the file.
    pub created: Option<DateTime>,
}

/// One worksheet.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Sheet {
    /// Tab name: up to 31 characters, without `[]:*?/\`, unique in the workbook.
    pub name: String,
    /// The columns. Their number fixes the width of the sheet: a row may be
    /// shorter, but not longer. With no columns the rows keep their own shape
    /// and there is no header.
    pub columns: Vec<Column>,
    /// The data rows, below the header.
    #[serde(deserialize_with = "deserialize_rows")]
    pub rows: Vec<Vec<Cell>>,
    /// Write the column names as a styled first row.
    #[serde(default = "default_true")]
    pub header: bool,
    /// Rows and columns to keep visible while scrolling. `None` freezes the
    /// header row when there is one.
    pub freeze: Option<FreezePanes>,
}

impl Default for Sheet {
    fn default() -> Self {
        // A header row is what makes a sheet readable, so it is on unless
        // the input turns it off. A derived default would make it `false`.
        Self {
            name: String::new(),
            columns: Vec::new(),
            rows: Vec::new(),
            header: true,
            freeze: None,
        }
    }
}

fn default_true() -> bool {
    true
}
/// A column definition.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Column {
    /// Header text. Empty headers are not written.
    pub name: String,
    /// What plain values in this column mean. A cell that is already typed,
    /// such as a date object, is written as it is.
    pub kind: Option<ColumnKind>,
    /// Width in Excel units of one character of the default font. `None` fits
    /// the content, within sensible bounds.
    pub width: Option<f64>,
    /// How numbers in this column are shown. Dates always show as dates.
    pub format: Option<NumberFormat>,
}

impl Column {
    /// A column with a header and no further settings.
    pub fn named(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ..Self::default()
        }
    }

    /// A column with a header and a kind.
    pub fn typed(name: impl Into<String>, kind: ColumnKind) -> Self {
        Self {
            name: name.into(),
            kind: Some(kind),
            ..Self::default()
        }
    }
}

/// What plain values in a column mean.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColumnKind {
    /// Text. Takes strings.
    Text,
    /// A whole number a spreadsheet stores exactly.
    Integer,
    /// Any finite number.
    Number,
    /// A boolean.
    Bool,
    /// A date as `YYYY-MM-DD`.
    Date,
    /// A timestamp in ISO 8601 form.
    #[serde(rename = "datetime")]
    DateTime,
}

/// How a number is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NumberFormat {
    /// The spreadsheet's default.
    General,
    /// `42`
    Integer,
    /// `42.00`, with this many digits after the point.
    Decimal(u8),
    /// `15%`. The value is a share, so `0.15`.
    Percent,
    /// `12,500`
    Thousands,
}

/// Which rows and columns stay visible while the rest scrolls.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FreezePanes {
    /// Rows to freeze, counting from the top.
    pub rows: u32,
    /// Columns to freeze, counting from the left.
    pub columns: u32,
}

/// One typed cell.
///
/// On the wire a plain value is a bare string, number, boolean or `null`. A
/// date, a timestamp or a formula is an object: `{"date": "2026-12-02"}`,
/// `{"datetime": "2026-12-02T10:00:00"}` or
/// `{"formula": "SUM(B2:B5)", "cached": 1234.5}`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum Cell {
    /// Nothing; the cell is left empty.
    Blank,
    /// TRUE or FALSE.
    Bool(bool),
    /// A number. An integer too large to be stored exactly is refused.
    Number(serde_json::Number),
    /// Text.
    Text(String),
    /// A calendar day, shown as `2026-12-02`.
    Date {
        /// The day.
        date: Date,
    },
    /// A timestamp, shown as `2026-12-02 10:00`.
    DateTime {
        /// The timestamp.
        datetime: DateTime,
    },
    /// A formula, stored for the spreadsheet application to evaluate.
    Formula {
        /// The formula, with or without a leading `=`.
        formula: String,
        /// The value to show before the formula is evaluated. Defaults to zero.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cached: Option<f64>,
    },
}

/// Object forms of a cell. Keep a cached result as a JSON number until the
/// untagged object has been decoded, including with arbitrary precision.
#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum CellObject {
    Date {
        date: Date,
    },
    DateTime {
        datetime: DateTime,
    },
    Formula {
        formula: String,
        cached: Option<serde_json::Number>,
    },
}

impl<'de> Deserialize<'de> for Cell {
    /// Read scalar JSON cells directly so numbers never pass through an
    /// untagged enum's buffered representation.
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use de::Error;
        use serde_json::Value;

        match Value::deserialize(deserializer)? {
            Value::Null => Ok(Self::Blank),
            Value::Bool(value) => Ok(Self::Bool(value)),
            Value::Number(value) => Ok(Self::Number(value)),
            Value::String(value) => Ok(Self::Text(value)),
            value @ Value::Object(_) => {
                match serde_json::from_value(value).map_err(D::Error::custom)? {
                    CellObject::Date { date } => Ok(Self::Date { date }),
                    CellObject::DateTime { datetime } => Ok(Self::DateTime { datetime }),
                    CellObject::Formula { formula, cached } => {
                        let cached = cached
                            .map(|number| {
                                number.as_f64().ok_or_else(|| {
                                    D::Error::custom("cached result must fit a finite number")
                                })
                            })
                            .transpose()?;
                        Ok(Self::Formula { formula, cached })
                    }
                }
            }
            Value::Array(_) => Err(D::Error::custom("an array is not a spreadsheet cell")),
        }
    }
}

impl From<&str> for Cell {
    fn from(value: &str) -> Self {
        Self::Text(value.to_owned())
    }
}

impl From<String> for Cell {
    fn from(value: String) -> Self {
        Self::Text(value)
    }
}

impl From<bool> for Cell {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}

impl Cell {
    /// A number cell. `None` for a value that is not a finite number, which
    /// no spreadsheet can hold.
    pub fn number(value: f64) -> Option<Self> {
        serde_json::Number::from_f64(value).map(Self::Number)
    }
}

impl From<i64> for Cell {
    fn from(value: i64) -> Self {
        Self::Number(value.into())
    }
}

/// A finished workbook.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spreadsheet {
    /// The `.xlsx` file.
    pub bytes: Vec<u8>,
    /// The sheet names, in tab order.
    pub sheets: Vec<String>,
    /// Rows written, header rows included.
    pub rows: usize,
}

/// A problem with a sheet as a whole.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, thiserror::Error)]
#[serde(tag = "problem", rename_all = "snake_case")]
pub enum SheetProblem {
    /// There is no sheet.
    #[error("a workbook needs at least one sheet")]
    NoSheets,
    /// The writer refused the sheet's name.
    #[error("sheet {index}: {message}")]
    Rejected {
        /// Position of the sheet, counting from 1.
        index: usize,
        /// What the writer said.
        message: String,
    },
}

/// A problem with one cell, or with a column.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, thiserror::Error)]
#[error("sheet {sheet}, row {row}, column {column}: {problem}")]
pub struct CellProblem {
    /// The sheet's tab name.
    pub sheet: String,
    /// The row, counting the header row, from 1. Zero when the problem is
    /// the column itself rather than a cell in it.
    pub row: usize,
    /// The column header, or its letter.
    pub column: String,
    /// What is wrong.
    pub problem: CellReason,
}

/// What is wrong with a cell or a column.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, thiserror::Error)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum CellReason {
    /// More cells than the sheet has columns.
    #[error("the row has {found} cells but the sheet has {expected} columns")]
    RowTooWide {
        /// Number of columns.
        expected: usize,
        /// Number of cells in the row.
        found: usize,
    },
    /// A value that is not of the column's kind.
    #[error("a {expected} column takes {expected}, not {found}")]
    WrongValue {
        /// What the column takes.
        expected: &'static str,
        /// A description of the value.
        found: String,
    },
    /// An integer too large to be stored exactly.
    #[error("{value} is too large to store exactly as a spreadsheet number; make the column text")]
    Imprecise {
        /// The number.
        value: String,
    },
    /// A number that is not finite.
    #[error("{value} is not a finite number")]
    NotFinite {
        /// The number as given.
        value: String,
    },
    /// A number format with too many decimals.
    #[error("{decimals} decimals is too many; a number format shows at most 9")]
    TooManyDecimals {
        /// What was asked for.
        decimals: u8,
    },
    /// A date the calendar does not have.
    #[error("{error}")]
    InvalidDate {
        /// Why the date is invalid.
        #[serde(with = "crate::error_as_string")]
        error: InvalidDate,
    },
    /// A date outside the years 1900 to 9999 that spreadsheets store.
    #[error("{value} is outside the years 1900 to 9999 that spreadsheets store")]
    OutOfRange {
        /// The date as given.
        value: String,
    },
    /// A formula without any expression.
    #[error("the formula is blank")]
    BlankFormula,
}

/// Why a workbook could not be produced.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum XlsxError {
    /// A sheet cannot be written as described.
    #[error(transparent)]
    Sheet(#[from] SheetProblem),
    /// A cell cannot be written as described.
    #[error(transparent)]
    Cell(#[from] CellProblem),
    /// A limit was exceeded.
    #[error(transparent)]
    Limit(#[from] LimitError),
    /// The writer failed for a reason no input is supposed to cause.
    #[error("the spreadsheet could not be written: {0}")]
    Writer(String),
}

/// The error as the render child reports it: one key naming what went wrong
/// (`sheet`, `cell`, `limit` or `writer`) and its detail.
impl Serialize for XlsxError {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;

        let mut map = serializer.serialize_map(Some(1))?;
        match self {
            Self::Sheet(problem) => map.serialize_entry("sheet", problem)?,
            Self::Cell(problem) => map.serialize_entry("cell", problem)?,
            Self::Limit(limit) => map.serialize_entry("limit", limit)?,
            Self::Writer(message) => map.serialize_entry("writer", message)?,
        }
        map.end()
    }
}

/// Build the `.xlsx` file.
pub fn build(workbook: &Workbook, limits: &Limits) -> Result<Spreadsheet, XlsxError> {
    if workbook.sheets.is_empty() {
        return Err(SheetProblem::NoSheets.into());
    }

    // Everything is checked before anything is written, so a bad cell in the
    // last sheet never leaves a half-built workbook behind.
    let grids = workbook
        .sheets
        .iter()
        .map(|sheet| Grid::prepare(sheet, limits))
        .collect::<Result<Vec<_>, XlsxError>>()?;
    let rows_written: usize = grids.iter().map(Grid::row_count).sum();
    limits.check_rows(rows_written)?;

    let mut book = xlsx::Workbook::new();
    book.set_properties(&properties(workbook)?);
    // Formats live in the workbook, and a worksheet borrows it, so every
    // format is created before the first worksheet exists.
    let formats = Formats::create();

    let mut names = Vec::with_capacity(workbook.sheets.len());
    let mut used_names = BTreeSet::new();
    for (index, (sheet, grid)) in workbook.sheets.iter().zip(&grids).enumerate() {
        let worksheet = book.add_worksheet();
        worksheet
            .set_name(&sheet.name)
            .map_err(|error| SheetProblem::Rejected {
                index: index + 1,
                message: error.to_string(),
            })?;
        if !used_names.insert(sheet.name.to_lowercase()) {
            return Err(SheetProblem::Rejected {
                index: index + 1,
                message: format!("worksheet name {:?} has already been used", sheet.name),
            }
            .into());
        }
        grid.write(worksheet, &formats)?;
        names.push(sheet.name.clone());
    }

    // The file streams through a writer that stops at the output limit, so
    // an oversized workbook is refused before it fills memory.
    let mut writer = LimitedWriter::new(limits.max_output_bytes);
    book.save_to_writer(&mut writer).map_err(|error| {
        if writer.overflowed() {
            LimitError::OutputBytes {
                limit: limits.max_output_bytes,
                actual: None,
            }
            .into()
        } else {
            XlsxError::Writer(error.to_string())
        }
    })?;
    Ok(Spreadsheet {
        bytes: writer.into_bytes(),
        sheets: names,
        rows: rows_written,
    })
}

/// The document properties, with the creation date the request names.
fn properties(workbook: &Workbook) -> Result<xlsx::DocProperties, XlsxError> {
    let created = match workbook.created {
        Some(created) => created
            .validate()
            .map_err(|error| XlsxError::Writer(error.to_string()))?,
        None => DateTime::PLACEHOLDER,
    };
    // The writer puts this one value in both the created and the modified
    // property, and would otherwise read the clock for them.
    let mut properties = xlsx::DocProperties::new()
        .set_creation_datetime(&excel_datetime(created).map_err(XlsxError::Writer)?);
    if let Some(title) = &workbook.title {
        properties = properties.set_title(title);
    }
    if let Some(author) = &workbook.author {
        properties = properties.set_author(author);
    }
    if let Some(subject) = &workbook.subject {
        properties = properties.set_subject(subject);
    }
    if let Some(company) = &workbook.company {
        properties = properties.set_company(company);
    }
    Ok(properties)
}

/// A calendar value in the writer's form.
///
/// Fails for a date outside the years 1900 to 9999. [`Grid::prepare`] has
/// already refused those for cells, so this only guards against a bug.
fn excel_datetime(datetime: DateTime) -> Result<xlsx::ExcelDateTime, String> {
    let year = u16::try_from(datetime.date.year)
        .ok()
        .filter(|year| (1900..=9999).contains(year))
        .ok_or_else(|| {
            format!("{datetime} is outside the years 1900 to 9999 that spreadsheets store")
        })?;
    xlsx::ExcelDateTime::from_ymd(year, datetime.date.month, datetime.date.day)
        .and_then(|date| {
            date.and_hms(
                u16::from(datetime.hour),
                datetime.minute,
                f64::from(datetime.second),
            )
        })
        .map_err(|error| error.to_string())
}

/// A cell ready for the writer.
#[derive(Debug, Clone, PartialEq)]
enum CellValue {
    Blank,
    Bool(bool),
    Number(f64),
    Text {
        text: String,
        wrap: bool,
    },
    Date(Date),
    DateTime(DateTime),
    Formula {
        formula: String,
        cached: Option<f64>,
    },
}

/// How a cell is shown. Ordered so the set of formats can be built in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum CellFormat {
    General,
    WrappedText,
    Date,
    DateTime,
    Number(NumberFormat),
}

/// Every format a cell can need.
const CELL_FORMATS: [CellFormat; 17] = [
    CellFormat::General,
    CellFormat::WrappedText,
    CellFormat::Date,
    CellFormat::DateTime,
    CellFormat::Number(NumberFormat::Integer),
    CellFormat::Number(NumberFormat::Decimal(0)),
    CellFormat::Number(NumberFormat::Decimal(1)),
    CellFormat::Number(NumberFormat::Decimal(2)),
    CellFormat::Number(NumberFormat::Decimal(3)),
    CellFormat::Number(NumberFormat::Decimal(4)),
    CellFormat::Number(NumberFormat::Decimal(5)),
    CellFormat::Number(NumberFormat::Decimal(6)),
    CellFormat::Number(NumberFormat::Decimal(7)),
    CellFormat::Number(NumberFormat::Decimal(8)),
    CellFormat::Number(NumberFormat::Decimal(9)),
    CellFormat::Number(NumberFormat::Percent),
    CellFormat::Number(NumberFormat::Thousands),
];

/// The sheet as the writer receives it: values typed, formats and widths
/// decided.
struct Grid {
    header: Option<Vec<String>>,
    rows: Vec<Vec<(CellValue, CellFormat)>>,
    widths: Vec<f64>,
    freeze: Option<(u32, u32)>,
}

impl Grid {
    /// Rows, header included.
    fn row_count(&self) -> usize {
        self.rows.len() + usize::from(self.header.is_some())
    }
    /// Check the sheet against the limits and type its cells.
    fn prepare(sheet: &Sheet, limits: &Limits) -> Result<Self, XlsxError> {
        // Every rejection names the sheet, the row and the column.
        let problem = |row: usize, position: usize, problem: CellReason| CellProblem {
            sheet: sheet.name.clone(),
            row,
            column: column_label(sheet, position),
            problem,
        };
        // Without columns the widest row sets the width.
        let width = match sheet.columns.len() {
            0 => sheet.rows.iter().map(Vec::len).max().unwrap_or(0),
            width => width,
        };
        limits.check_columns(width)?;
        let header = (sheet.header && sheet.columns.iter().any(|column| !column.name.is_empty()))
            .then(|| {
                sheet
                    .columns
                    .iter()
                    .map(|column| column.name.clone())
                    .collect()
            });
        limits.check_rows(
            sheet
                .rows
                .len()
                .saturating_add(usize::from(header.is_some())),
        )?;

        // A column's declared number format is checked once, for every cell
        // in it.
        let mut formats = Vec::with_capacity(width);
        for position in 0..width {
            let declared = sheet.columns.get(position).and_then(|column| column.format);
            if let Some(NumberFormat::Decimal(decimals)) = declared
                && decimals > MAX_DECIMALS
            {
                return Err(problem(0, position, CellReason::TooManyDecimals { decimals }).into());
            }
            let default = match sheet.columns.get(position).and_then(|column| column.kind) {
                Some(ColumnKind::Integer) => NumberFormat::Integer,
                _ => NumberFormat::General,
            };
            formats.push(CellFormat::Number(declared.unwrap_or(default)));
        }

        let kind_at = |position: usize| sheet.columns.get(position).and_then(|column| column.kind);
        let mut rows = Vec::with_capacity(sheet.rows.len());
        for (row_index, row) in sheet.rows.iter().enumerate() {
            let row_number = row_index + 1 + usize::from(header.is_some());
            if row.len() > width {
                return Err(problem(
                    row_number,
                    width,
                    CellReason::RowTooWide {
                        expected: width,
                        found: row.len(),
                    },
                )
                .into());
            }
            let mut cells = Vec::with_capacity(width);
            for (position, default_format) in formats.iter().enumerate() {
                let cell = row.get(position).unwrap_or(&Cell::Blank);
                let value = coerce(cell, kind_at(position))
                    .and_then(|value| -> Result<CellValue, CellReason> {
                        value.check_range()?;
                        Ok(value)
                    })
                    .map_err(|reason| problem(row_number, position, reason))?;
                let format = match value {
                    CellValue::Date(_) => CellFormat::Date,
                    CellValue::DateTime(_) => CellFormat::DateTime,
                    CellValue::Text { wrap: true, .. } => CellFormat::WrappedText,
                    _ => *default_format,
                };
                cells.push((value, format));
            }
            rows.push(cells);
        }

        // Without a request, the header row is what is worth keeping visible.
        let freeze = sheet.freeze.unwrap_or(FreezePanes {
            rows: u32::from(header.is_some()),
            columns: 0,
        });
        let freeze = Some((freeze.rows, freeze.columns));
        Ok(Self {
            widths: fit_widths(sheet, &header, &rows, width),
            header,
            rows,
            freeze,
        })
    }

    /// Write the sheet.
    fn write(&self, worksheet: &mut xlsx::Worksheet, formats: &Formats) -> Result<(), XlsxError> {
        let writer_error = |error: xlsx::XlsxError| XlsxError::Writer(error.to_string());
        if let Some((rows, columns)) = self.freeze {
            let columns = u16::try_from(columns)
                .map_err(|_| XlsxError::Writer("too many frozen columns".to_owned()))?;
            worksheet
                .set_freeze_panes(rows, columns)
                .map_err(writer_error)?;
        }
        for (position, width) in self.widths.iter().enumerate() {
            let position = u16::try_from(position)
                .map_err(|_| XlsxError::Writer("too many columns".to_owned()))?;
            worksheet
                .set_column_width(position, *width)
                .map_err(writer_error)?;
        }
        if let Some(header) = &self.header {
            for (position, name) in header.iter().enumerate() {
                let position = u16::try_from(position)
                    .map_err(|_| XlsxError::Writer("too many columns".to_owned()))?;
                worksheet
                    .write_string_with_format(0, position, name, formats.header())
                    .map_err(writer_error)?;
            }
        }
        for (row_index, row) in self.rows.iter().enumerate() {
            let row_number = u32::try_from(row_index + usize::from(self.header.is_some()))
                .map_err(|_| XlsxError::Writer("too many rows".to_owned()))?;
            for (position, (cell, format)) in row.iter().enumerate() {
                let position = u16::try_from(position)
                    .map_err(|_| XlsxError::Writer("too many columns".to_owned()))?;
                let format = formats.get(*format);
                let written = match cell {
                    CellValue::Blank => Ok(&mut *worksheet),
                    CellValue::Bool(value) => {
                        worksheet.write_boolean_with_format(row_number, position, *value, format)
                    }
                    CellValue::Number(value) => {
                        worksheet.write_number_with_format(row_number, position, *value, format)
                    }
                    CellValue::Text { text, .. } => {
                        worksheet.write_string_with_format(row_number, position, text, format)
                    }
                    CellValue::Date(date) => worksheet.write_datetime_with_format(
                        row_number,
                        position,
                        excel_datetime(DateTime::midnight(*date)).map_err(XlsxError::Writer)?,
                        format,
                    ),
                    CellValue::DateTime(datetime) => worksheet.write_datetime_with_format(
                        row_number,
                        position,
                        excel_datetime(*datetime).map_err(XlsxError::Writer)?,
                        format,
                    ),
                    CellValue::Formula { formula, cached } => {
                        // The stored result is what viewers show before a
                        // spreadsheet application recalculates.
                        let stored = xlsx::Formula::new(formula)
                            .set_result(cached.unwrap_or_default().to_string());
                        worksheet.write_formula_with_format(row_number, position, stored, format)
                    }
                };
                written.map(|_| ()).map_err(writer_error)?;
            }
        }
        Ok(())
    }
}

impl CellValue {
    /// The text a reader sees in the cell, for fitting the column width.
    fn shown_as(&self, format: CellFormat) -> String {
        match self {
            Self::Blank => String::new(),
            Self::Bool(value) => if *value { "TRUE" } else { "FALSE" }.to_owned(),
            Self::Number(value) => match format {
                CellFormat::Number(NumberFormat::Integer) => format!("{value:.0}"),
                CellFormat::Number(NumberFormat::Decimal(decimals)) => {
                    format!("{value:.width$}", width = usize::from(decimals))
                }
                CellFormat::Number(NumberFormat::Percent) => format!("{:.0}%", value * 100.0),
                CellFormat::Number(NumberFormat::Thousands) => grouped(*value),
                _ => value.to_string(),
            },
            Self::Text { text, .. } => text.lines().next().unwrap_or_default().to_owned(),
            Self::Date(date) => date.to_string(),
            Self::DateTime(datetime) => {
                format!(
                    "{} {:02}:{:02}",
                    datetime.date, datetime.hour, datetime.minute
                )
            }
            Self::Formula {
                cached: Some(value),
                ..
            } => value.to_string(),
            Self::Formula { cached: None, .. } => String::from("formula"),
        }
    }
}

/// Column widths in Excel units: the declared one, else fitted to the content.
fn fit_widths(
    sheet: &Sheet,
    header: &Option<Vec<String>>,
    rows: &[Vec<(CellValue, CellFormat)>],
    width: usize,
) -> Vec<f64> {
    (0..width)
        .map(|position| {
            let declared = sheet.columns.get(position).and_then(|column| column.width);
            let header_width = header
                .as_ref()
                .and_then(|header| header.get(position))
                .map_or(0, |name| name.lines().next().unwrap_or_default().width());
            let widest = rows
                .iter()
                .filter_map(|row| row.get(position))
                .map(|(cell, format)| cell.shown_as(*format).width())
                .fold(header_width, usize::max);
            let fitted = f64::from(u16::try_from(widest + 2).unwrap_or(u16::MAX))
                .clamp(MIN_COLUMN_WIDTH, MAX_COLUMN_WIDTH);
            declared.unwrap_or(fitted)
        })
        .collect()
}

/// `12,500` from `12500`.
fn grouped(value: f64) -> String {
    let digits = format!("{value:.0}");
    let (sign, digits) = digits
        .strip_prefix('-')
        .map_or(("", digits.as_str()), |rest| ("-", rest));
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
    for (position, digit) in digits.chars().enumerate() {
        if position > 0 && (digits.len() - position).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    format!("{sign}{grouped}")
}

/// The column's header, or its letter (`A`, ..., `AA`) when it has none.
fn column_label(sheet: &Sheet, position: usize) -> String {
    match sheet.columns.get(position) {
        Some(column) if !column.name.is_empty() => column.name.clone(),
        _ => {
            let mut label = String::new();
            let mut number = position + 1;
            while number > 0 {
                number -= 1;
                let digit = u8::try_from(number % 26).unwrap_or(25);
                label.insert(0, char::from(b'A' + digit));
                number /= 26;
            }
            label
        }
    }
}

/// Turn one cell into its typed value under the column's kind.
fn coerce(cell: &Cell, kind: Option<ColumnKind>) -> Result<CellValue, CellReason> {
    let wrong = || CellReason::WrongValue {
        expected: match kind {
            Some(ColumnKind::Text) => "text",
            Some(ColumnKind::Integer) => "a whole number",
            Some(ColumnKind::Number) => "a number",
            Some(ColumnKind::Bool) => "a boolean",
            Some(ColumnKind::Date) => "a date (YYYY-MM-DD)",
            Some(ColumnKind::DateTime) => "a timestamp (YYYY-MM-DDTHH:MM:SS)",
            None => "any plain value",
        },
        found: describe(cell),
    };
    Ok(match (kind, cell) {
        (_, Cell::Blank) => CellValue::Blank,
        (None | Some(ColumnKind::Text), Cell::Text(text)) => CellValue::Text {
            text: text.clone(),
            wrap: text.contains('\n'),
        },
        (None | Some(ColumnKind::Bool), Cell::Bool(value)) => CellValue::Bool(*value),
        (None | Some(ColumnKind::Number) | Some(ColumnKind::Integer), Cell::Number(number)) => {
            let value = number_value(number)?;
            if kind == Some(ColumnKind::Integer) && value.fract() != 0.0 {
                return Err(wrong());
            }
            CellValue::Number(value)
        }
        (Some(ColumnKind::Date), Cell::Text(text)) => {
            CellValue::Date(Date::parse(text).map_err(|error| CellReason::InvalidDate { error })?)
        }
        (Some(ColumnKind::DateTime), Cell::Text(text)) => CellValue::DateTime(
            DateTime::parse(text)
                .or_else(|_| Date::parse(text).and_then(|date| DateTime::new(date, 0, 0, 0)))
                .map_err(|error| CellReason::InvalidDate { error })?,
        ),
        (_, Cell::Date { date }) => CellValue::Date(
            date.validate()
                .map_err(|error| CellReason::InvalidDate { error })?,
        ),
        (_, Cell::DateTime { datetime }) => CellValue::DateTime(
            datetime
                .validate()
                .map_err(|error| CellReason::InvalidDate { error })?,
        ),
        (_, Cell::Formula { formula, cached }) => {
            let formula = formula.trim().trim_start_matches('=').to_owned();
            if formula.is_empty() {
                return Err(CellReason::BlankFormula);
            }
            CellValue::Formula {
                formula,
                cached: *cached,
            }
        }
        _ => return Err(wrong()),
    })
}

impl CellValue {
    /// Refuse a date spreadsheets cannot store.
    fn check_range(&self) -> Result<(), CellReason> {
        let year = match self {
            Self::Date(date) => date.year,
            Self::DateTime(datetime) => datetime.date.year,
            _ => return Ok(()),
        };
        if (1900..=9999).contains(&year) {
            Ok(())
        } else {
            Err(CellReason::OutOfRange {
                value: match self {
                    Self::Date(date) => date.to_string(),
                    Self::DateTime(datetime) => datetime.to_string(),
                    _ => String::new(),
                },
            })
        }
    }
}

/// A short description of a cell, for error messages.
fn describe(cell: &Cell) -> String {
    let short = |text: &str| -> String { text.chars().take(40).collect() };
    match cell {
        Cell::Blank => "nothing".to_owned(),
        Cell::Bool(value) => format!("the boolean {value}"),
        Cell::Number(number) => format!("the number {number}"),
        Cell::Text(text) => format!("the text {:?}", short(text)),
        Cell::Date { date } => format!("the date {date}"),
        Cell::DateTime { datetime } => format!("the timestamp {datetime}"),
        Cell::Formula { formula, .. } => format!("the formula {:?}", short(formula)),
    }
}

/// The number behind a JSON number, refusing what a spreadsheet cannot keep.
fn number_value(number: &serde_json::Number) -> Result<f64, CellReason> {
    // Integers are exact in JSON. A spreadsheet keeps 15 to 17 significant
    // digits, so beyond 2^53 a cell would silently show a different number.
    let integer = number
        .as_i64()
        .map(i128::from)
        .or_else(|| number.as_u64().map(i128::from));
    if let Some(integer) = integer
        && integer.abs() > EXACT_INTEGER
    {
        return Err(CellReason::Imprecise {
            value: integer.to_string(),
        });
    }
    number
        .as_f64()
        .filter(|value| value.is_finite())
        .ok_or_else(|| CellReason::NotFinite {
            value: number.to_string(),
        })
}

/// The formats a workbook uses, each created once.
struct Formats {
    header: xlsx::Format,
    general: xlsx::Format,
    cells: Vec<(CellFormat, xlsx::Format)>,
}

impl Formats {
    /// Create every format a cell can need.
    fn create() -> Self {
        let cells = CELL_FORMATS
            .iter()
            .map(|format| (*format, build_format(*format)))
            .collect();
        Self {
            header: header_format(),
            general: xlsx::Format::new(),
            cells,
        }
    }

    /// The header row's format.
    fn header(&self) -> &xlsx::Format {
        &self.header
    }

    /// A cell's format.
    fn get(&self, format: CellFormat) -> &xlsx::Format {
        self.cells
            .iter()
            .find(|(known, _)| *known == format)
            .map(|(_, format)| format)
            // Every format of `CELL_FORMATS` is created above; this only
            // keeps a missing one from panicking.
            .unwrap_or(&self.general)
    }
}

/// The header row: bold on a light grey band, with a thin rule underneath.
fn header_format() -> xlsx::Format {
    xlsx::Format::new()
        .set_bold()
        .set_background_color(xlsx::Color::RGB(0xF3_F4_F6))
        .set_border_bottom(xlsx::FormatBorder::Thin)
        .set_border_bottom_color(xlsx::Color::RGB(0xD1_D5_DB))
}

/// The writer's form of a number format.
fn build_format(format: CellFormat) -> xlsx::Format {
    let plain = xlsx::Format::new();
    match format {
        CellFormat::General | CellFormat::Number(NumberFormat::General) => plain,
        CellFormat::WrappedText => plain.set_text_wrap(),
        CellFormat::Date => plain.set_num_format("yyyy-mm-dd"),
        CellFormat::DateTime => plain.set_num_format("yyyy-mm-dd hh:mm"),
        CellFormat::Number(NumberFormat::Integer) => plain.set_num_format("0"),
        CellFormat::Number(NumberFormat::Decimal(decimals)) => {
            let mut pattern = String::from("0.");
            pattern.extend(std::iter::repeat_n(
                '0',
                usize::from(decimals.min(MAX_DECIMALS)),
            ));
            plain.set_num_format(pattern)
        }
        CellFormat::Number(NumberFormat::Percent) => plain.set_num_format("0.0%"),
        CellFormat::Number(NumberFormat::Thousands) => plain.set_num_format("#,##0"),
    }
}

/// Read rows so that a bad cell is reported with its row and column.
fn deserialize_rows<'de, D>(deserializer: D) -> Result<Vec<Vec<Cell>>, D::Error>
where
    D: Deserializer<'de>,
{
    struct Rows;

    impl<'de> de::Visitor<'de> for Rows {
        type Value = Vec<Vec<Cell>>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("an array of rows")
        }

        fn visit_seq<A: de::SeqAccess<'de>>(
            self,
            mut sequence: A,
        ) -> Result<Self::Value, A::Error> {
            let mut rows = Vec::new();
            loop {
                match sequence.next_element::<RowCells>() {
                    Ok(Some(row)) => rows.push(row.0),
                    Ok(None) => break,
                    Err(error) => {
                        return Err(de::Error::custom(format!(
                            "row {}: {error}",
                            rows.len() + 1
                        )));
                    }
                }
            }
            Ok(rows)
        }
    }

    deserializer.deserialize_seq(Rows)
}

/// One row, which adds its own number to any error about a cell.
struct RowCells(Vec<Cell>);

impl<'de> Deserialize<'de> for RowCells {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct Cells;

        impl<'de> de::Visitor<'de> for Cells {
            type Value = RowCells;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("an array of cells")
            }

            fn visit_seq<A: de::SeqAccess<'de>>(
                self,
                mut sequence: A,
            ) -> Result<Self::Value, A::Error> {
                let mut cells = Vec::new();
                while let Some(cell) = sequence
                    .next_element::<Cell>()
                    .map_err(|error| de::Error::custom(format!("cell {}: {error}", cells.len())))?
                {
                    cells.push(cell);
                }
                Ok(RowCells(cells))
            }
        }

        deserializer.deserialize_seq(Cells)
    }
}
