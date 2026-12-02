//! Spreadsheets: every sheet of an XLSX, XLS, XLSB or ODS workbook as CSV.
//!
//! `calamine` reads all four formats (the zip-based ones and the OLE2-based XLS) and
//! hands back the used range of each sheet with typed cells. This module turns each
//! range into one CSV document: fields follow RFC 4180 quoting (a field containing a
//! comma, a quote, a line break or a carriage return is quoted and its quotes doubled),
//! records end with a line feed, and the first row of the sheet is the first record.
//!
//! Values are the cell values, not their display formatting: numbers as shortest
//! round-trip decimals, booleans as `TRUE` and `FALSE`, dates and times as ISO 8601,
//! formula cells as their cached result, error cells as Excel spells them (`#DIV/0!`).
//! A thousands separator or currency symbol a workbook displays is a number *format*
//! and is not reproduced. Trailing all-empty rows and columns are dropped, so a sheet
//! with a padded used range does not become megabytes of commas; empty rows and columns
//! inside the data are kept.
//!
//! `calamine` opens the container on its own, so a zip-based workbook is first streamed
//! through the archive caps ([`crate::archive`]); a decompression bomb is refused before
//! the library allocates for it.

use crate::archive::{Archive, ArchiveCaps};
use crate::error::{DocumentError, ExtractError, malformed};
use crate::kind::{DocumentKind, Magic, sniff};
use crate::model::{ExtractionBody, Output, Sheet, Warning};
use crate::text::OutputBudget;
use calamine::{Data, DataType, Reader, Sheets, Xls, open_workbook_auto_from_rs};
use chrono::{Datelike, Timelike};
use std::io::Cursor;

pub(crate) fn extract(
    bytes: &[u8],
    budget: OutputBudget,
    caps: ArchiveCaps,
) -> Result<ExtractionBody, ExtractError> {
    // Only the concrete XLS reader may open an OLE2 input. Every path to a ZIP
    // reader must pass preflight, including archives with a non-ZIP prefix.
    let cursor = Cursor::new(bytes);
    let mut workbook = if sniff(bytes) == Magic::Ole2 {
        Sheets::Xls(
            Xls::new(cursor)
                .map_err(|error| malformed("the XLS workbook could not be opened", &error))?,
        )
    } else {
        Archive::open(bytes, caps)?.preflight()?;
        open_workbook_auto_from_rs(cursor)
            .map_err(|error| malformed("the workbook could not be opened", &error))?
    };
    let kind = match &workbook {
        Sheets::Xlsx(_) => DocumentKind::Xlsx,
        Sheets::Xls(_) => DocumentKind::Xls,
        Sheets::Xlsb(_) => DocumentKind::Xlsb,
        Sheets::Ods(_) => DocumentKind::Ods,
    };
    let mut sheets = Vec::new();
    let mut warnings = Vec::new();
    // A chart or macro sheet has no cells; it is left out and named in a warning.
    let mut emitted = 0usize;
    for name in workbook.sheet_names() {
        match workbook.worksheet_range(&name) {
            Ok(range) => {
                let projection = sheet(name, &range, budget, emitted)?;
                emitted = emitted.saturating_add(projection.csv.len() + projection.name.len());
                sheets.push(projection);
            }
            Err(error) => {
                let what = format!("sheet `{name}`: {error}");
                emitted = emitted.saturating_add(what.len());
                budget.check(emitted)?;
                warnings.push(Warning::Skipped { what });
            }
        }
    }
    Ok(ExtractionBody {
        kind,
        output: Output::Sheets { sheets },
        warnings,
    })
}

fn sheet(
    name: String,
    range: &calamine::Range<Data>,
    budget: OutputBudget,
    emitted: usize,
) -> Result<Sheet, DocumentError> {
    let emitted = emitted.saturating_add(name.len());
    budget.check(emitted)?;
    let (rows, columns) = used_extent(range);
    let mut csv = String::new();
    for row in 0..rows {
        for column in 0..columns {
            if column > 0 {
                csv.push(',');
            }
            let cell = range.get((row, column)).map_or(&Data::Empty, |cell| cell);
            push_field(&mut csv, &cell_text(cell));
            budget.check(emitted.saturating_add(csv.len()))?;
        }
        csv.push('\n');
        budget.check(emitted.saturating_add(csv.len()))?;
    }
    Ok(Sheet {
        name,
        rows,
        columns,
        csv,
    })
}

/// Rows and columns up to the last non-empty cell, so a padded used range (a million
/// blank formatted rows is common in exported workbooks) yields no empty records.
fn used_extent(range: &calamine::Range<Data>) -> (usize, usize) {
    let mut rows = 0;
    let mut columns = 0;
    for (row, column, cell) in range.cells() {
        if !cell.is_empty() {
            rows = rows.max(row + 1);
            columns = columns.max(column + 1);
        }
    }
    (rows, columns)
}

fn cell_text(data: &Data) -> String {
    match data {
        Data::Empty => String::new(),
        Data::String(text) => text.clone(),
        Data::Int(value) => value.to_string(),
        // Rust's `Display` for floats is the shortest form that round-trips and never
        // uses an exponent: 45000.0 prints as `45000`, 0.1 as `0.1`.
        Data::Float(value) => value.to_string(),
        Data::Bool(value) => if *value { "TRUE" } else { "FALSE" }.to_string(),
        Data::DateTime(value) => date_time_text(value),
        Data::DateTimeIso(text) | Data::DurationIso(text) => text.clone(),
        Data::Error(error) => error.to_string(),
    }
}

/// Serial dates as ISO 8601. A value at exactly midnight is written as a date, any
/// other as date and time; sub-second precision is dropped. A duration cell (the
/// `[hh]:mm:ss` formats) is written as hours, minutes and seconds, hours unbounded.
fn date_time_text(value: &calamine::ExcelDateTime) -> String {
    let Some(date_time) = value.as_datetime() else {
        // Out of chrono's range: the serial number is still the value.
        return value.as_f64().to_string();
    };
    if value.is_duration() {
        let seconds = (value.as_f64() * 86_400.0).round() as i64;
        let sign = if seconds < 0 { "-" } else { "" };
        let seconds = seconds.unsigned_abs();
        return format!(
            "{sign}{:02}:{:02}:{:02}",
            seconds / 3600,
            (seconds % 3600) / 60,
            seconds % 60
        );
    }
    let date = format!(
        "{:04}-{:02}-{:02}",
        date_time.year(),
        date_time.month(),
        date_time.day()
    );
    if date_time.time() == chrono::NaiveTime::MIN {
        return date;
    }
    format!(
        "{date} {:02}:{:02}:{:02}",
        date_time.hour(),
        date_time.minute(),
        date_time.second()
    )
}

/// Appends one CSV field with RFC 4180 quoting.
fn push_field(csv: &mut String, text: &str) {
    if !text.contains([',', '"', '\r', '\n']) {
        csv.push_str(text);
        return;
    }
    csv.push('"');
    for character in text.chars() {
        if character == '"' {
            csv.push('"');
        }
        csv.push(character);
    }
    csv.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;
    use calamine::CellErrorType;

    fn range(cells: &[(u32, u32, Data)]) -> calamine::Range<Data> {
        let mut range = calamine::Range::new((0, 0), (3, 3));
        for (row, column, data) in cells {
            range.set_value((*row, *column), data.clone());
        }
        range
    }

    // The four cases RFC 4180 requires quoting for, plus the one it forbids inside an
    // unquoted field.
    #[test]
    fn fields_are_quoted_per_rfc_4180() {
        let mut csv = String::new();
        for text in [
            "plain",
            "a,b",
            "say \"hi\"",
            "two\nlines",
            "carriage\rreturn",
        ] {
            push_field(&mut csv, text);
            csv.push('\n');
        }
        assert_eq!(
            csv,
            "plain\n\"a,b\"\n\"say \"\"hi\"\"\"\n\"two\nlines\"\n\"carriage\rreturn\"\n"
        );
    }

    #[test]
    fn cells_render_as_values_with_iso_dates_and_excel_errors() {
        let sheet = sheet(
            "Sheet1".into(),
            &range(&[
                (0, 0, Data::String("Total".into())),
                (0, 1, Data::Int(42)),
                (0, 2, Data::Float(0.1)),
                (1, 0, Data::Bool(true)),
                (1, 1, Data::Error(CellErrorType::Div0)),
                (1, 2, Data::DateTimeIso("2026-01-15T09:30:00".into())),
                (2, 0, Data::Float(45000.0)),
                // Padding inside the used range stays, so columns keep their meaning.
                (2, 3, Data::String("end".into())),
            ]),
            OutputBudget::new(u64::MAX),
            0,
        )
        .unwrap();
        assert_eq!(
            sheet.csv,
            "Total,42,0.1,\nTRUE,#DIV/0!,2026-01-15T09:30:00,\n45000,,,end\n"
        );
        assert_eq!((sheet.rows, sheet.columns), (3, 4));
    }

    // An exported workbook often carries thousands of formatted-but-empty rows at the
    // end of its used range; they must not become empty records.
    #[test]
    fn trailing_empty_rows_and_columns_are_dropped() {
        let range = range(&[
            (0, 1, Data::Int(1)),
            (2, 1, Data::Int(3)),
            (1, 2, Data::Int(2)),
        ]);
        assert_eq!(used_extent(&range), (3, 3));
        let rendered = sheet("S".into(), &range, OutputBudget::new(u64::MAX), 0).unwrap();
        assert_eq!(rendered.csv, ",1,\n,,2\n,3,\n");
        let empty = calamine::Range::<Data>::new((0, 0), (9, 9));
        assert_eq!(used_extent(&empty), (0, 0));
        assert_eq!(
            sheet("E".into(), &empty, OutputBudget::new(u64::MAX), 0)
                .unwrap()
                .csv,
            ""
        );
    }

    #[test]
    fn a_sheet_over_the_output_cap_is_refused_while_it_is_written() {
        let error = sheet(
            "S".into(),
            &range(&[(0, 0, Data::String("x".repeat(64)))]),
            OutputBudget::new(16),
            0,
        )
        .unwrap_err();
        assert!(matches!(error, DocumentError::OutputTooLarge { limit: 16 }));
    }

    // Two individually small sheets still share one projection budget.
    #[test]
    fn a_sheet_spends_the_budget_left_by_earlier_sheets() {
        let data = range(&[(0, 0, Data::String("abcdef".into()))]);
        let budget = OutputBudget::new(15);
        let first = sheet("A".into(), &data, budget, 0).unwrap();
        let emitted = first.csv.len() + first.name.len();
        assert_eq!(
            sheet("B".into(), &data, budget, emitted),
            Err(DocumentError::OutputTooLarge { limit: 15 })
        );
    }

    // Excel stores dates as serial days; whole numbers are dates, fractions are times
    // of day, and the 1904 epoch belongs to old Mac workbooks.
    #[test]
    fn serial_dates_render_as_iso_dates_times_and_durations() {
        use calamine::{ExcelDateTime, ExcelDateTimeType};
        let serial = |value: f64, kind| ExcelDateTime::new(value, kind, false);
        assert_eq!(
            date_time_text(&serial(46029.0, ExcelDateTimeType::DateTime)),
            "2026-01-07"
        );
        assert_eq!(
            date_time_text(&serial(46029.5, ExcelDateTimeType::DateTime)),
            "2026-01-07 12:00:00"
        );
        // Serials below 60 carry Excel's phantom 29 February 1900: the reader adds a day.
        assert_eq!(
            date_time_text(&serial(0.5, ExcelDateTimeType::DateTime)),
            "1899-12-31 12:00:00"
        );
        assert_eq!(
            date_time_text(&serial(1.5, ExcelDateTimeType::TimeDelta)),
            "36:00:00"
        );
        assert_eq!(
            date_time_text(&serial(-0.25, ExcelDateTimeType::TimeDelta)),
            "-06:00:00"
        );
        assert_eq!(
            date_time_text(&ExcelDateTime::new(0.0, ExcelDateTimeType::DateTime, true)),
            "1904-01-01"
        );
    }
}
