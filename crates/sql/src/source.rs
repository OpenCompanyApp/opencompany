//! Explicit query inputs and in-memory file decoding. No source contains a
//! host path, object-store handle, resolver, credentials or authorization code.

mod xlsx;

use crate::{
    Error,
    arrow::{
        array::RecordBatch,
        csv,
        datatypes::{DataType, Field, Schema, SchemaRef},
        error::ArrowError,
        json,
    },
    engine::{BATCH_SIZE, Budget, Cancellation, batch_bytes},
};
use bytes::Bytes;
use futures::{Stream, StreamExt};
use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
use serde_json::value::RawValue;
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    io::{self, Read},
    pin::Pin,
    sync::Arc,
};

/// File format declared by the authorized caller. Input is always owned bytes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FileFormat {
    /// UTF-8 comma-separated records, with a header row.
    Csv,
    /// JSON objects separated by whitespace, or one array of objects.
    Json,
    /// XLSX with column labels on the first populated row.
    Xlsx {
        /// Worksheet name. With no name, read the first sheet in workbook order.
        sheet: Option<String>,
    },
    /// Parquet with the embedded Arrow-compatible schema.
    Parquet,
}

/// One query-scoped relation. Construct it only after applying the caller's
/// authorization policy, including any column projection or row filtering.
pub struct Source {
    name: String,
    data: Data,
}

type BatchStream = Pin<Box<dyn Stream<Item = Result<RecordBatch, Error>> + Send>>;
type Relation = (SchemaRef, Vec<RecordBatch>);

/// The private representation keeps the only stream interface at the trusted
/// caller boundary. SQL cannot create callbacks or control source locations.
enum Data {
    Rows(SchemaRef, BatchStream),
    File(FileFormat, Bytes),
}

impl Source {
    /// Supply pre-authorized batches, with an explicit schema for empty tables.
    pub fn rows(name: impl Into<String>, schema: SchemaRef, batches: Vec<RecordBatch>) -> Self {
        Self::stream(
            name,
            schema,
            futures::stream::iter(batches.into_iter().map(Ok)),
        )
    }

    /// Supply a pre-authorized producer of bounded Arrow batches. The engine
    /// polls it on demand during ingestion, and drops it when the query ends.
    /// The caller must enforce limits on any allocation made before yielding.
    pub fn stream(
        name: impl Into<String>,
        schema: SchemaRef,
        stream: impl Stream<Item = Result<RecordBatch, Error>> + Send + 'static,
    ) -> Self {
        Self {
            name: name.into(),
            data: Data::Rows(schema, Box::pin(stream)),
        }
    }

    /// Supply the bytes of a pre-authorized file, owned by this query.
    pub fn file(name: impl Into<String>, format: FileFormat, bytes: impl Into<Bytes>) -> Self {
        Self {
            name: name.into(),
            data: Data::File(format, bytes.into()),
        }
    }

    /// Reject ambiguous names and charge raw files before any decoding starts.
    pub(super) fn validate(
        &self,
        registered: &mut HashSet<String>,
        budget: &mut Budget,
    ) -> Result<(), Error> {
        if !valid_identifier(&self.name) || !registered.insert(self.name.clone()) {
            return Err(invalid(&self.name, "invalid or duplicate table name"));
        }
        match &self.data {
            Data::File(_, bytes) => budget.input(bytes.len()),
            Data::Rows(schema, _) => validate_columns(&self.name, schema),
        }
    }

    /// Decode or ingest one source, reserving each retained batch before registration.
    pub(super) async fn load(
        self,
        control: &Cancellation,
        budget: &mut Budget,
    ) -> Result<(String, SchemaRef, Vec<RecordBatch>), Error> {
        let name = self.name;
        let (schema, batches) = match self.data {
            Data::Rows(schema, mut stream) => {
                let mut batches = Vec::new();
                while let Some(batch) = stream.next().await {
                    control.check()?;
                    let batch = batch?;
                    if batch.schema() != schema {
                        return Err(invalid(
                            &name,
                            "producer batch does not match the declared schema",
                        ));
                    }
                    budget.input(batch_bytes(&batch))?;
                    if batch.num_rows() != 0 {
                        batches.push(batch);
                    }
                }
                (schema, batches)
            }
            Data::File(format, bytes) => match format {
                FileFormat::Csv => decode_csv(&name, &bytes, control, budget)?,
                FileFormat::Json => decode_json(&name, &bytes, control, budget)?,
                FileFormat::Parquet => decode_parquet(&name, bytes, control, budget)?,
                FileFormat::Xlsx { sheet } => {
                    xlsx::decode(&name, &bytes, sheet.as_deref(), control, budget)?
                }
            },
        };
        validate_columns(&name, &schema)?;
        Ok((name, schema, batches))
    }
}

/// Quote a single SQL identifier, preserving case, punctuation and spaces.
/// Never apply this to a whole SQL expression or a qualified name.
pub fn quote_identifier(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// Derive a stable table identifier from a canonical VFS path supplied by the
/// caller. The full path hash distinguishes directories and similarly named
/// basenames. This is purely lexical and performs no path resolution.
pub fn table_name_for_path(path: &str) -> String {
    let basename = path
        .rsplit('/')
        .find(|part| !part.is_empty())
        .unwrap_or("source");
    let label: String = basename
        .chars()
        .take(32)
        .map(|symbol| {
            if symbol.is_ascii_alphanumeric() {
                symbol.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    format!(
        "vfs_{label}_{}",
        hex::encode(Sha256::digest(path.as_bytes()))
    )
}

/// SQL identifiers can contain arbitrary labels when quoted. Reject control
/// characters that make the names unsafe to show in diagnostics and headers.
fn valid_identifier(name: &str) -> bool {
    !name.is_empty() && !name.chars().any(char::is_control)
}

/// Keep every top-level SQL column unambiguous in quoted form.
fn validate_columns(name: &str, schema: &Schema) -> Result<(), Error> {
    let mut names = HashSet::new();
    if schema.fields().is_empty()
        || schema
            .fields()
            .iter()
            .any(|field| !valid_identifier(field.name()) || !names.insert(field.name()))
    {
        return Err(invalid(name, "expected nonempty, unique column names"));
    }
    Ok(())
}

/// A safe source diagnostic. Library decoder errors can include raw cell values.
fn invalid(name: &str, reason: &'static str) -> Error {
    Error::Source {
        name: name.to_owned(),
        reason,
    }
}

/// Keep each file batch in the query's pool before moving to the next batch.
fn collect_batches(
    name: &str,
    schema: SchemaRef,
    reader: impl Iterator<Item = Result<RecordBatch, ArrowError>>,
    control: &Cancellation,
    budget: &mut Budget,
) -> Result<Relation, Error> {
    validate_columns(name, &schema)?;
    let mut batches = Vec::new();
    for batch in reader {
        control.check()?;
        let batch = batch.map_err(|_| invalid(name, "could not decode record batch"))?;
        budget.reserve(batch_bytes(&batch))?;
        batches.push(batch);
    }
    Ok((schema, batches))
}

/// Interrupt sequential decoders that can otherwise read many records in a
/// single inference or decode call. A rejected read is mapped back to Timeout.
struct CheckedRead<'a> {
    bytes: &'a [u8],
    control: &'a Cancellation,
}

impl Read for CheckedRead<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.control.check().map_err(io::Error::other)?;
        self.bytes.read(buffer)
    }
}

/// Infer CSV types over the entire input, then decode with the same dialect.
fn decode_csv(
    name: &str,
    bytes: &[u8],
    control: &Cancellation,
    budget: &mut Budget,
) -> Result<Relation, Error> {
    let mut scratch = budget.scratch();
    scratch.grow(bytes.len())?;
    let read = || CheckedRead { bytes, control };
    let inferred = csv::reader::Format::default()
        .with_header(true)
        .infer_schema(read(), None);
    control.check()?;
    let (schema, _) = inferred.map_err(|_| invalid(name, "invalid CSV header or records"))?;
    let schema = Arc::new(schema);
    let reader = csv::ReaderBuilder::new(schema.clone())
        .with_header(true)
        .with_batch_size(BATCH_SIZE)
        .build(read())
        .map_err(|_| invalid(name, "could not open CSV data"))?;
    collect_batches(name, schema, reader, control, budget)
}

/// Canonical ordering for inferred JSON object keys, including nested objects.
fn ordered_json_field(field: &Field) -> Field {
    let ordered = match field.data_type() {
        DataType::Struct(fields) => DataType::Struct(ordered_json_fields(fields).into()),
        DataType::List(item) => DataType::List(Arc::new(ordered_json_field(item))),
        _ => return field.clone(),
    };
    field.clone().with_data_type(ordered)
}

fn ordered_json_fields(fields: &[Arc<Field>]) -> Vec<Field> {
    let mut fields: Vec<_> = fields
        .iter()
        .map(|field| ordered_json_field(field))
        .collect();
    fields.sort_unstable_by(|a, b| a.name().cmp(b.name()));
    fields
}

/// Infer from JSON objects without round-tripping exact JSON numbers through
/// serde's serializer. Arrow receives the original bytes with either serde
/// feature configuration.
fn decode_json(
    name: &str,
    bytes: &[u8],
    control: &Cancellation,
    budget: &mut Budget,
) -> Result<Relation, Error> {
    let mut scratch = budget.scratch();
    scratch.grow(bytes.len())?;

    // Borrow array entries instead of allocating or rewriting the JSON text.
    let array: Vec<&RawValue>;
    let records = || serde_json::Deserializer::from_slice(bytes).into_iter::<&RawValue>();
    let iter: Box<dyn Iterator<Item = Result<&RawValue, serde_json::Error>>>;
    if bytes.iter().find(|byte| !byte.is_ascii_whitespace()) == Some(&b'[') {
        // Each valid object requires at least two bytes plus a separator. Allow
        // for the capacity growth of a vector of borrowed fat pointers.
        scratch.grow(
            bytes
                .len()
                .saturating_mul(2 * size_of::<&RawValue>())
                .div_ceil(3),
        )?;
        array = serde_json::from_slice(bytes).map_err(|_| invalid(name, "invalid JSON array"))?;
        iter = Box::new(array.iter().copied().map(Ok));
    } else {
        array = Vec::new();
        iter = Box::new(records());
    }
    let inferred = json::reader::infer_json_schema_from_iterator(iter.map(|raw| {
        control
            .check()
            .map_err(|err| ArrowError::ExternalError(Box::new(err)))?;
        raw.and_then(|raw| serde_json::from_str::<serde_json::Value>(raw.get()))
            .map_err(|_| ArrowError::JsonError("invalid JSON record".into()))
    }));
    control.check()?;
    let schema = inferred.map_err(|_| invalid(name, "expected compatible JSON objects"))?;
    let schema = Arc::new(Schema::new(ordered_json_fields(schema.fields())));
    validate_columns(name, &schema)?;

    if array.is_empty() {
        let reader = json::ReaderBuilder::new(schema.clone())
            .with_batch_size(BATCH_SIZE)
            .build(io::BufReader::new(CheckedRead { bytes, control }))
            .map_err(|_| invalid(name, "could not open JSON data"))?;
        return collect_batches(name, schema, reader, control, budget);
    }

    let mut decoder = json::ReaderBuilder::new(schema.clone())
        .with_batch_size(BATCH_SIZE)
        .build_decoder()
        .map_err(|_| invalid(name, "could not open JSON data"))?;
    let mut batches = Vec::new();
    for chunk in array.chunks(BATCH_SIZE) {
        control.check()?;
        for record in chunk {
            decoder
                .decode(record.get().as_bytes())
                .map_err(|_| invalid(name, "invalid JSON record"))?;
        }
        if let Some(batch) = decoder
            .flush()
            .map_err(|_| invalid(name, "invalid JSON record"))?
        {
            budget.reserve(batch_bytes(&batch))?;
            batches.push(batch);
        }
    }
    Ok((schema, batches))
}

/// Reserve a Parquet row group's expanded representation before decoding.
/// Only in-memory byte readers are created, even for files with external
/// column annotations.
fn decode_parquet(
    name: &str,
    bytes: Bytes,
    control: &Cancellation,
    budget: &mut Budget,
) -> Result<Relation, Error> {
    let reader = ParquetRecordBatchReaderBuilder::try_new(bytes)
        .map_err(|_| invalid(name, "invalid Parquet metadata"))?;
    let schema = reader.schema().clone();
    let mut scratch = budget.scratch();
    let largest_group = reader
        .metadata()
        .row_groups()
        .iter()
        .map(|group| usize::try_from(group.total_byte_size()).unwrap_or(usize::MAX))
        .max()
        .unwrap_or(0);
    scratch.grow(largest_group)?;
    if reader
        .metadata()
        .row_groups()
        .iter()
        .flat_map(|group| group.columns())
        .any(|column| column.file_path().is_some())
    {
        return Err(invalid(name, "external Parquet columns are disabled"));
    }
    let reader = reader
        .with_batch_size(BATCH_SIZE)
        .build()
        .map_err(|_| invalid(name, "could not open Parquet data"))?;
    collect_batches(name, schema, reader, control, budget)
}
