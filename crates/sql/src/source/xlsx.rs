//! XLSX decoding from in-memory workbooks. Use sparse cell iteration so a
//! distant cell cannot induce a dense worksheet allocation in the decoder.

use super::{Relation, invalid, validate_columns};
use crate::{
    Error,
    arrow::{
        array::{
            ArrayRef, BooleanArray, Float64Array, Int64Array, RecordBatch, StringBuilder,
            TimestampMillisecondArray,
        },
        datatypes::{DataType, Field, Schema, TimeUnit},
    },
    engine::{BATCH_SIZE, Budget, Cancellation, batch_bytes},
};
use calamine::{DataRef, Reader, Xlsx};
use std::{borrow::Cow, collections::BTreeMap, io::Cursor, sync::Arc};
use zip::ZipArchive;

type Row<'a> = BTreeMap<u32, DataRef<'a>>;

/// Decode a selected worksheet. Reserve the declared ZIP expansion and sparse
/// cell storage before converting bounded batches into Arrow. Ignore blank
/// rows and use cached cell values without evaluating formulas or links.
pub(super) fn decode(
    name: &str,
    bytes: &[u8],
    sheet: Option<&str>,
    control: &Cancellation,
    budget: &mut Budget,
) -> Result<Relation, Error> {
    let mut scratch = budget.scratch();
    let archive =
        ZipArchive::new(Cursor::new(bytes)).map_err(|_| invalid(name, "invalid XLSX archive"))?;
    let expanded = archive
        .decompressed_size()
        .and_then(|size| usize::try_from(size).ok())
        .unwrap_or(usize::MAX);
    scratch.grow(expanded)?;
    drop(archive);

    let mut book =
        Xlsx::new(Cursor::new(bytes)).map_err(|_| invalid(name, "invalid XLSX workbook"))?;
    let first_sheet;
    let sheet = match sheet {
        Some(sheet) => sheet,
        None => {
            first_sheet = book
                .sheet_names()
                .into_iter()
                .next()
                .ok_or_else(|| invalid(name, "workbook has no worksheets"))?;
            &first_sheet
        }
    };
    let mut reader = book
        .worksheet_cells_reader(sheet)
        .map_err(|_| invalid(name, "could not open worksheet"))?;
    let mut rows = BTreeMap::<u32, Row<'_>>::new();
    let mut width = 0;
    while let Some(cell) = reader
        .next_cell()
        .map_err(|_| invalid(name, "invalid worksheet cell"))?
    {
        control.check()?;
        let (row, column) = cell.get_position();
        if row >= 1_048_576 || column >= 16_384 {
            return Err(invalid(name, "worksheet cell is outside XLSX dimensions"));
        }
        let value = cell.get_value();
        if matches!(value, DataRef::Empty) {
            continue;
        }
        // Include sparse map entries and owned string storage. Shared strings
        // live in the workbook until Arrow copies them during column conversion.
        let owned_bytes = match value {
            DataRef::String(s) | DataRef::DateTimeIso(s) | DataRef::DurationIso(s) => s.len(),
            _ => 0,
        };
        scratch.grow(128 + owned_bytes)?;
        if rows
            .entry(row)
            .or_default()
            .insert(column, value.clone())
            .is_some()
        {
            return Err(invalid(name, "duplicate worksheet cell position"));
        }
        width = width.max(column + 1);
    }
    let (_, header) = rows
        .pop_first()
        .ok_or_else(|| invalid(name, "expected a worksheet header"))?;
    let rows: Vec<_> = rows.into_values().collect();

    let mut types = vec![DataType::Null; width as usize];
    for row in &rows {
        control.check()?;
        for (index, cell) in row {
            let current = &mut types[*index as usize];
            let next = cell_type(cell);
            *current = match (&*current, next) {
                (DataType::Null, next) => next,
                (old, next) if *old == next => next,
                (DataType::Int64, DataType::Float64) | (DataType::Float64, DataType::Int64) => {
                    DataType::Float64
                }
                _ => DataType::Utf8,
            };
        }
    }

    let mut fields = Vec::with_capacity(width as usize);
    for (index, ty) in types.into_iter().enumerate() {
        let label = header
            .get(&(index as u32))
            .map(cell_text)
            .filter(|label| !label.is_empty())
            .unwrap_or_else(|| Cow::Owned(format!("column_{}", index + 1)));
        scratch.grow(label.len() + size_of::<Field>())?;
        let ty = if ty == DataType::Null {
            DataType::Utf8
        } else {
            ty
        };
        fields.push(Field::new(label.into_owned(), ty, true));
    }
    let schema = Arc::new(Schema::new(fields));
    validate_columns(name, &schema)?;

    let mut batches = Vec::new();
    for chunk in rows.chunks(BATCH_SIZE) {
        let mut arrays = Vec::new();
        let mut chunk_scratch = budget.scratch();
        for (index, field) in schema.fields().iter().enumerate() {
            control.check()?;
            let values = chunk.iter().map(|row| row.get(&(index as u32)));
            let array = column_array(field.data_type(), values, &mut chunk_scratch)?;
            arrays.push(array);
        }
        let batch = RecordBatch::try_new(schema.clone(), arrays)
            .map_err(|_| invalid(name, "could not assemble worksheet rows"))?;
        drop(chunk_scratch);
        budget.reserve(batch_bytes(&batch))?;
        batches.push(batch);
    }
    Ok((schema, batches))
}

/// Infer homogeneous primitive columns. Mixed columns retain cell values as text.
fn cell_type(cell: &DataRef<'_>) -> DataType {
    match cell {
        DataRef::Int(_) => DataType::Int64,
        DataRef::Float(_) => DataType::Float64,
        DataRef::Bool(_) => DataType::Boolean,
        DataRef::DateTime(value) if value.is_datetime() && value.as_datetime().is_some() => {
            DataType::Timestamp(TimeUnit::Millisecond, None)
        }
        _ => DataType::Utf8,
    }
}

/// Convert sparse cells to a typed Arrow column, filling missing cells with null.
fn column_array<'a>(
    ty: &DataType,
    cells: impl ExactSizeIterator<Item = Option<&'a DataRef<'a>>>,
    scratch: &mut crate::engine::Scratch,
) -> Result<ArrayRef, Error> {
    scratch.grow(cells.len() * 16)?;
    let array: ArrayRef = match ty {
        DataType::Int64 => Arc::new(Int64Array::from_iter(cells.map(|cell| match cell {
            Some(DataRef::Int(value)) => Some(*value),
            _ => None,
        }))),
        DataType::Float64 => Arc::new(Float64Array::from_iter(cells.map(|cell| match cell {
            Some(DataRef::Float(value)) => Some(*value),
            Some(DataRef::Int(value)) => Some(*value as f64),
            _ => None,
        }))),
        DataType::Boolean => Arc::new(BooleanArray::from_iter(cells.map(|cell| match cell {
            Some(DataRef::Bool(value)) => Some(*value),
            _ => None,
        }))),
        DataType::Timestamp(TimeUnit::Millisecond, None) => {
            Arc::new(TimestampMillisecondArray::from_iter(cells.map(|cell| {
                match cell {
                    Some(DataRef::DateTime(value)) => value
                        .as_datetime()
                        .map(|value| value.and_utc().timestamp_millis()),
                    _ => None,
                }
            })))
        }
        _ => {
            let mut builder = StringBuilder::new();
            for cell in cells {
                if let Some(cell) = cell {
                    let value = cell_text(cell);
                    scratch.grow(value.len().saturating_mul(2))?;
                    builder.append_value(value.as_ref());
                } else {
                    builder.append_null();
                }
            }
            Arc::new(builder.finish())
        }
    };
    Ok(array)
}

/// Convert mixed cells and header labels predictably, with ISO dates.
fn cell_text<'a>(cell: &'a DataRef<'_>) -> Cow<'a, str> {
    let owned = match cell {
        DataRef::Int(value) => value.to_string(),
        DataRef::Float(value) => value.to_string(),
        DataRef::Bool(value) => value.to_string(),
        DataRef::DateTime(value) => value.as_datetime().map_or_else(
            || value.to_string(),
            |date| date.format("%Y-%m-%dT%H:%M:%S%.f").to_string(),
        ),
        DataRef::String(value) | DataRef::DateTimeIso(value) | DataRef::DurationIso(value) => {
            return Cow::Borrowed(value);
        }
        DataRef::SharedString(value) => return Cow::Borrowed(value),
        DataRef::Error(value) => value.to_string(),
        DataRef::Empty => return Cow::Borrowed(""),
    };
    Cow::Owned(owned)
}
