//! Child-only parsers. Keep executable payload code out of the application
//! library so ordinary app consumers cannot run a parser in their process.

use std::{io::Cursor, sync::Arc, time::Duration};

use app::file_worker_protocol::{
    Answer, ColumnKind, InputKind, OutputFormat, Query, RENDER, Rows, SQL,
};
use opencompany_render::{RenderInput, RenderJob};
use opencompany_sandbox::{ChildContext, PayloadError, Registry};
use opencompany_sql::{
    FileFormat, Format, Source,
    arrow::{
        datatypes::{DataType, Field, Schema},
        json::ReaderBuilder,
    },
};
use serde::Deserialize;
use serde_json::{Value, json};

/// Dispatch before the application initializes or consumes any child input.
pub(super) fn run() -> ! {
    let mut registry = Registry::new();
    opencompany_extract::register_payload(&mut registry);
    registry.register(SQL, query_payload);
    registry.register_threaded(RENDER, render_payload);
    opencompany_sandbox::run_child(&registry)
}

/// Decode and execute on this process's current thread. The supervisor can
/// stop a decoder or operator that does not reach a cancellation checkpoint.
fn query_payload(args: &Value, bytes: &[u8], _: &ChildContext) -> Result<Value, PayloadError> {
    let request: Query = decode(args)?;
    let mut input = bytes;
    let mut sources = Vec::new();
    for relation in request.relations {
        let (raw, remaining) = input
            .split_at_checked(relation.length)
            .ok_or_else(bad_request)?;
        input = remaining;
        let format = match relation.kind {
            InputKind::Rows(columns) => {
                let schema = Arc::new(Schema::new(
                    columns
                        .into_iter()
                        .map(|column| {
                            let data_type = match column.kind {
                                ColumnKind::Boolean => DataType::Boolean,
                                ColumnKind::Number => DataType::Float64,
                                ColumnKind::Text => DataType::Utf8,
                            };
                            Field::new(column.name, data_type, true)
                        })
                        .collect::<Vec<_>>(),
                ));
                let reader = ReaderBuilder::new(schema.clone())
                    .build(Cursor::new(raw.to_vec()))
                    .map_err(|_| bad_request())?;
                // Arrow batches stay inside the process memory cap. The engine
                // charges each batch against its tighter query pool as it arrives.
                let name = relation.name.clone();
                let stream = futures_util::stream::iter(reader.map(move |batch| {
                    batch.map_err(|_| opencompany_sql::Error::Source {
                        name: name.clone(),
                        reason: "invalid Table cell value",
                    })
                }));
                sources.push(Source::stream(relation.name, schema, stream));
                continue;
            }
            InputKind::Csv => FileFormat::Csv,
            InputKind::Json => FileFormat::Json,
            InputKind::Xlsx => FileFormat::Xlsx { sheet: None },
            InputKind::Parquet => FileFormat::Parquet,
        };
        sources.push(Source::file(relation.name, format, raw.to_vec()));
    }
    if !input.is_empty() {
        return Err(bad_request());
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .map_err(|_| PayloadError::new("worker", "Could not start SQL runtime."))?;
    let result = runtime
        .block_on(opencompany_sql::execute_in_worker(
            &request.statement,
            sources,
            opencompany_sql::Limits {
                max_input_bytes: request.input_bytes,
                memory_bytes: request.memory_bytes,
                timeout: Duration::from_millis(request.timeout_ms),
                max_rows: request.rows,
            },
        ))
        .map_err(sql_error)?;
    let into = if let Some(ceiling) = request.into_bytes {
        let full = result.render(Format::Json, ceiling).map_err(sql_error)?;
        if full.truncation.is_some() {
            return Err(PayloadError::new(
                "sql_limit",
                "The full SQL result must fit the row and byte limits before it can be written.",
            ));
        }
        Some(serde_json::from_str::<Rows>(&full.text).map_err(|_| bad_request())?)
    } else {
        None
    };
    let format = match request.format {
        OutputFormat::Table => Format::Display,
        OutputFormat::Csv => Format::Csv,
        OutputFormat::Json => Format::Json,
    };
    let (text, truncated) = match result.render(format, request.display_bytes) {
        Ok(display) => (display.text, display.truncation.is_some()),
        // A display header may not fit after earlier pipelines. The complete
        // result for an explicit table write has its own independent ceiling.
        Err(opencompany_sql::Error::OutputLimit { .. }) if into.is_some() => (String::new(), true),
        Err(error) => return Err(sql_error(error)),
    };
    serde_json::to_value(Answer {
        text,
        truncated,
        into,
    })
    .map_err(|_| bad_request())
}

#[derive(Deserialize)]
struct RenderArgs {
    format: String,
    limits: opencompany_render::Limits,
}

/// Decode typed render jobs in the child. Bare Typst is accepted as `pdf`,
/// and `pdf-json` accepts the structured input with template data and assets.
fn render_payload(args: &Value, bytes: &[u8], _: &ChildContext) -> Result<Value, PayloadError> {
    let args: RenderArgs = decode(args)?;
    let input = if args.format == "pdf" {
        RenderInput::Pdf(opencompany_render::pdf::PdfInput {
            source: String::from_utf8(bytes.to_vec()).map_err(|_| bad_request())?,
            ..Default::default()
        })
    } else {
        let mut fields: serde_json::Map<String, Value> =
            serde_json::from_slice(bytes).map_err(|_| bad_request())?;
        let format = if args.format == "pdf-json" {
            "pdf"
        } else {
            &args.format
        };
        fields.insert("format".into(), json!(format));
        serde_json::from_value(Value::Object(fields)).map_err(|_| bad_request())?
    };
    // Keep Typst's Rayon work on the current thread. The renderer's XLSX
    // dependency uses its own confined POSIX threads to pack the sheets.
    rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .use_current_thread()
        .build_global()
        .map_err(|_| PayloadError::new("worker", "Could not start render runtime."))?;
    let output = opencompany_render::render(&RenderJob {
        limits: args.limits,
        input,
    })
    .map_err(|error| {
        let failure = error.failure();
        PayloadError::new("render_failed", "The renderer rejected the input.")
            .with_data(json!(failure))
    })?;
    serde_json::to_value(output).map_err(|_| bad_request())
}

fn decode<T: serde::de::DeserializeOwned>(value: &Value) -> Result<T, PayloadError> {
    serde_json::from_value(value.clone()).map_err(|_| bad_request())
}

fn bad_request() -> PayloadError {
    PayloadError::new("invalid_request", "Invalid file worker input.")
}

fn sql_error(error: opencompany_sql::Error) -> PayloadError {
    use opencompany_sql::Error;
    match error {
        Error::MemoryLimit { .. }
        | Error::InputLimit { .. }
        | Error::OutputLimit { .. }
        | Error::Timeout
        | Error::QuerySize => PayloadError::new("sql_limit", error.to_string()),
        // Engine diagnostics can embed cell contents. Return a fixed message.
        Error::Query(_) => PayloadError::new(
            "sql_query",
            "SQL could not plan or execute the query. Check the names with sql --sources.",
        ),
        _ => PayloadError::new("sql_query", error.to_string()),
    }
}
