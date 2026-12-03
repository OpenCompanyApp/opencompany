//! Translate export records and bounded uploads to and from the row cell map.

use std::{collections::BTreeMap, io::Cursor};

use laravel::Result;
use serde_json::Value;

use super::{invalid, rows::Cells};
use crate::models::tables::DataTableColumn;

/// Data transfer accepts CSV column names and the documented JSON row shapes.
#[derive(Clone, Copy)]
pub(crate) enum Format {
    Csv,
    Json,
}

impl Format {
    pub(crate) fn parse(text: &str) -> Result<Self> {
        match text {
            "csv" => Ok(Self::Csv),
            "json" => Ok(Self::Json),
            _ => Err(invalid("format", "Choose CSV or JSON.")),
        }
    }

    pub(crate) fn extension(self) -> &'static str {
        match self {
            Self::Csv => "csv",
            Self::Json => "json",
        }
    }
}

/// Convert the upload into a fallible iterator. CSV is parsed one record at a
/// time, and invalid records roll back the enclosing domain transaction.
pub(crate) fn import_cells<'a>(
    format: Format,
    bytes: &'a [u8],
    columns: &[DataTableColumn],
) -> Result<Box<dyn Iterator<Item = Result<Cells>> + Send + 'a>> {
    match format {
        Format::Json => {
            let value: Value = serde_json::from_slice(bytes)
                .map_err(|_| invalid("file", "The file must contain valid JSON."))?;
            let rows = match value {
                Value::Array(rows) => rows,
                Value::Object(mut object) => match object.remove("rows") {
                    Some(Value::Array(rows)) => rows,
                    _ => return Err(invalid("file", "The file must contain a list of rows.")),
                },
                _ => return Err(invalid("file", "The file must contain a list of rows.")),
            };
            Ok(Box::new(rows.into_iter().map(|value| {
                let cells = match value {
                    Value::Object(mut object) => {
                        object.remove("data").unwrap_or(Value::Object(object))
                    }
                    other => other,
                };
                match cells {
                    Value::Object(object) => Ok(object),
                    Value::Array(items) if items.is_empty() => Ok(Cells::new()),
                    _ => Err(invalid("file", "Every row must contain a cell map.")),
                }
            })))
        }
        Format::Csv => {
            let mut reader = csv::ReaderBuilder::new()
                .flexible(true)
                .from_reader(Cursor::new(bytes));
            let names: BTreeMap<_, _> = columns
                .iter()
                .map(|column| (column.name.as_str(), column.id.to_string()))
                .collect();
            let headers = reader
                .headers()
                .map_err(|_| invalid("file", "The CSV header is invalid."))?;
            let columns: Vec<_> = headers
                .iter()
                .enumerate()
                .filter_map(|(index, name)| names.get(name).map(|id| (index, id.clone())))
                .collect();
            Ok(Box::new(reader.into_records().map(move |record| {
                let record = record.map_err(|_| invalid("file", "The CSV row is invalid."))?;
                Ok(columns
                    .iter()
                    .map(|(index, id)| {
                        (
                            id.clone(),
                            record
                                .get(*index)
                                .map_or(Value::Null, |cell| Value::String(cell.to_owned())),
                        )
                    })
                    .collect())
            })))
        }
    }
}

/// Encode a bounded CSV batch. Cells with structured values use JSON text.
pub(crate) fn csv_bytes(records: impl IntoIterator<Item = Vec<String>>) -> Result<Vec<u8>> {
    let mut writer = csv::WriterBuilder::new()
        .terminator(csv::Terminator::Any(b'\n'))
        .from_writer(Vec::new());
    for record in records {
        writer
            .write_record(record)
            .map_err(|_| laravel::Error::msg("Unable to encode table CSV."))?;
    }
    writer
        .into_inner()
        .map_err(|_| laravel::Error::msg("Unable to finish table CSV."))
}

pub(crate) fn csv_cell(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(value) => value.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::{Format, csv_bytes, import_cells};
    use serde_json::json;

    #[test]
    fn json_export_shape_and_late_invalid_row() {
        let data = br#"{"rows":[{"data":{"col":123456789012345678901234567890}}, null]}"#;
        let mut rows = import_cells(Format::Json, data, &[]).unwrap();
        assert_eq!(
            rows.next().unwrap().unwrap()["col"].to_string(),
            "123456789012345678901234567890"
        );
        assert!(rows.next().unwrap().is_err());
    }

    #[test]
    fn csv_escapes_quotes_and_newlines() {
        assert_eq!(
            csv_bytes([vec!["Desk".into(), "Owned by \"Ada\"\nTeam".into()]]).unwrap(),
            b"Desk,\"Owned by \"\"Ada\"\"\nTeam\"\n"
        );
        assert_eq!(super::csv_cell(Some(&json!([true, null]))), "[true,null]");
    }
}
