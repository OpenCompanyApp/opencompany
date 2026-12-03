//! Per-query session construction, read-only validation and resource accounting.

use crate::{Error, Limits, QueryResult, Source};
use datafusion::{
    arrow::array::RecordBatch,
    common::TableReference,
    datasource::MemTable,
    error::DataFusionError,
    execution::{
        SessionStateBuilder, SessionStateDefaults,
        context::SQLOptions,
        disk_manager::{DiskManagerBuilder, DiskManagerMode},
        memory_pool::{GreedyMemoryPool, MemoryConsumer, MemoryReservation},
        object_store::ObjectStoreRegistry,
        runtime_env::RuntimeEnvBuilder,
    },
    functions::core,
    object_store::ObjectStore,
    prelude::{SessionConfig, SessionContext},
    sql::{
        parser::{DFParserBuilder, Statement},
        sqlparser::{
            ast::{Query, Select, Statement as SqlStatement, TableFactor, Visit, Visitor},
            dialect::GenericDialect,
            tokenizer::{Token, Tokenizer},
        },
    },
};
use futures::{
    StreamExt,
    future::{AbortHandle, Abortable},
};
use std::{collections::HashSet, ops::ControlFlow, sync::Arc, time::Instant};
use url::Url;

/// Smaller batches bound synchronous work between cancellation checkpoints.
pub(crate) const BATCH_SIZE: usize = 1024;
const MAX_SQL_BYTES: usize = 32 * 1024;
const MAX_SQL_TOKENS: usize = 512;

/// Execute a single read-only query against pre-authorized sources. Call within a
/// Tokio runtime with time enabled. Dropping this future or reaching its deadline
/// cancels polling and releases the session. A synchronous decoder/operator call
/// already in progress returns to the worker before cancellation can drop it.
pub async fn execute(
    sql: &str,
    sources: Vec<Source>,
    limits: Limits,
) -> Result<QueryResult, Error> {
    let (control, registration, probe_rows) = prepare(sql, limits)?;
    let deadline = control.deadline;
    let sql = sql.to_owned();
    let runtime = tokio::runtime::Handle::try_current().map_err(|_| Error::Worker)?;
    let _guard = CancelOnDrop(control.abort.clone());

    // A non-yielding parser or operator must not monopolize the deadline timer.
    let worker = tokio::task::spawn_blocking(move || {
        runtime.block_on(Abortable::new(
            run(&sql, sources, limits, probe_rows, control),
            registration,
        ))
    });
    tokio::time::timeout_at(deadline.into(), worker)
        .await
        .map_err(|_| Error::Timeout)?
        .map_err(|_| Error::Worker)?
        .map_err(|_| Error::Timeout)?
}

/// Execute on the current thread of a disposable sandbox child. The caller
/// must enforce the wall-clock deadline outside this process, since a decoder
/// or operator may run synchronously. Tokio time must be enabled.
pub async fn execute_in_worker(
    sql: &str,
    sources: Vec<Source>,
    limits: Limits,
) -> Result<QueryResult, Error> {
    let (control, _, probe_rows) = prepare(sql, limits)?;
    run(sql, sources, limits, probe_rows, control).await
}

/// Validate ceilings before constructing the engine or consulting a source.
fn prepare(
    sql: &str,
    limits: Limits,
) -> Result<(Cancellation, futures::future::AbortRegistration, usize), Error> {
    if sql.len() > MAX_SQL_BYTES {
        return Err(Error::QuerySize);
    }
    let deadline = Instant::now()
        .checked_add(limits.timeout)
        .ok_or(Error::InvalidLimits)?;
    let probe_rows = limits.max_rows.checked_add(1).ok_or(Error::InvalidLimits)?;
    if limits.memory_bytes > isize::MAX as usize {
        return Err(Error::InvalidLimits);
    }
    let (abort, registration) = AbortHandle::new_pair();
    Ok((Cancellation { deadline, abort }, registration, probe_rows))
}

/// Drop the future on deadline or caller cancellation, including pending producers.
struct CancelOnDrop(AbortHandle);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Synchronous decoding checkpoints share the same deadline and drop signal.
pub(crate) struct Cancellation {
    deadline: Instant,
    abort: AbortHandle,
}

impl Cancellation {
    /// Stop at the next bounded work unit on cancellation or deadline expiry.
    pub(crate) fn check(&self) -> Result<(), Error> {
        if self.abort.is_aborted() || Instant::now() >= self.deadline {
            return Err(Error::Timeout);
        }
        Ok(())
    }
}

/// Reserve resident inputs, decoded batches and retained results in the same
/// pool used by DataFusion operators. Input byte accounting is cumulative.
pub(crate) struct Budget {
    limits: Limits,
    input_bytes: usize,
    resident: MemoryReservation,
}

impl Budget {
    /// Charge encoded files and Arrow input batches before admitting them.
    pub(crate) fn input(&mut self, bytes: usize) -> Result<(), Error> {
        let max_bytes = self.limits.max_input_bytes;
        self.input_bytes = self
            .input_bytes
            .checked_add(bytes)
            .filter(|total| *total <= max_bytes)
            .ok_or(Error::InputLimit { max_bytes })?;
        self.reserve(bytes)
    }

    /// Keep a tracked buffer charged through query execution.
    pub(crate) fn reserve(&mut self, bytes: usize) -> Result<(), Error> {
        if bytes > self.limits.memory_bytes {
            return Err(Error::MemoryLimit {
                max_bytes: self.limits.memory_bytes,
            });
        }
        self.resident
            .try_grow(bytes)
            .map_err(|error| map_error(error, self.limits))
    }

    /// Reserve decoder scratch separately so its charge ends when decoding does.
    pub(crate) fn scratch(&self) -> Scratch {
        Scratch {
            max_bytes: self.limits.memory_bytes,
            reservation: self.resident.new_empty(),
        }
    }
}

/// A temporary charge for decoder workspaces and expanded input.
pub(crate) struct Scratch {
    max_bytes: usize,
    reservation: MemoryReservation,
}

impl Scratch {
    /// Grow the reservation without enabling spill or exceeding the pool.
    pub(crate) fn grow(&mut self, bytes: usize) -> Result<(), Error> {
        if bytes > self.max_bytes {
            return Err(Error::MemoryLimit {
                max_bytes: self.max_bytes,
            });
        }
        self.reservation
            .try_grow(bytes)
            .map_err(|_| Error::MemoryLimit {
                max_bytes: self.max_bytes,
            })
    }
}

/// Ingest and execute in a fresh session. Validate the statement before any
/// producer is polled and verify the planned statement before execution.
async fn run(
    sql: &str,
    sources: Vec<Source>,
    limits: Limits,
    probe_rows: usize,
    control: Cancellation,
) -> Result<QueryResult, Error> {
    control.check()?;
    let statement = read_statement(sql, limits)?;
    let ctx = session(limits)?;
    let mut budget = Budget {
        limits,
        input_bytes: 0,
        resident: MemoryConsumer::new("authorized SQL inputs and results")
            .register(&ctx.runtime_env().memory_pool),
    };
    let mut names = HashSet::new();
    for source in &sources {
        source.validate(&mut names, &mut budget)?;
    }
    for source in sources {
        control.check()?;
        let (name, schema, batches) = source.load(&control, &mut budget).await?;
        let table =
            MemTable::try_new(schema, vec![batches]).map_err(|err| map_error(err, limits))?;
        ctx.register_table(TableReference::bare(name), Arc::new(table))
            .map_err(|err| map_error(err, limits))?;
    }

    let plan = ctx
        .state()
        .statement_to_plan(statement)
        .await
        .map_err(|err| map_error(err, limits))?;
    SQLOptions::new()
        .with_allow_ddl(false)
        .with_allow_dml(false)
        .with_allow_copy(false)
        .with_allow_statements(false)
        .verify_plan(&plan)
        .map_err(|_| Error::ReadOnly)?;

    let frame = ctx
        .execute_logical_plan(plan)
        .await
        .and_then(|frame| frame.limit(0, Some(probe_rows)))
        .map_err(|err| map_error(err, limits))?;
    let schema = Arc::new(frame.schema().as_arrow().clone());
    let mut stream = frame
        .execute_stream()
        .await
        .map_err(|err| map_error(err, limits))?;
    let mut batches = Vec::new();
    let mut remaining = limits.max_rows;
    let mut truncated = false;
    while let Some(batch) = stream.next().await {
        control.check()?;
        let batch = batch.map_err(|err| map_error(err, limits))?;
        let rows = remaining.min(batch.num_rows());
        if rows > 0 {
            budget.reserve(batch_bytes(&batch))?;
            batches.push(batch.slice(0, rows));
            remaining -= rows;
        }
        if rows < batch.num_rows() {
            truncated = true;
            break;
        }
    }
    control.check()?;
    Ok(QueryResult::new(
        schema,
        batches,
        truncated.then_some(limits.max_rows),
    ))
}

/// Count Arrow payloads and a conservative per-row minimum for zero-width data.
pub(crate) fn batch_bytes(batch: &RecordBatch) -> usize {
    batch.get_array_memory_size().max(batch.num_rows())
}

/// Convert pool denials even when the planner/executor wraps the original error.
fn map_error(error: DataFusionError, limits: Limits) -> Error {
    if matches!(error.find_root(), DataFusionError::ResourcesExhausted(_)) {
        Error::MemoryLimit {
            max_bytes: limits.memory_bytes,
        }
    } else {
        Error::Query(error)
    }
}

/// Fixed configuration with no environment loading, file formats, table
/// functions, custom catalogs, or URL resolution. Only DataFusion's compiled
/// computational functions are installed. Never accept caller session options.
fn session(limits: Limits) -> Result<SessionContext, Error> {
    let runtime = RuntimeEnvBuilder::new()
        .with_memory_pool(Arc::new(GreedyMemoryPool::new(limits.memory_bytes)))
        .with_disk_manager_builder(
            DiskManagerBuilder::default().with_mode(DiskManagerMode::Disabled),
        )
        .with_object_store_registry(Arc::new(NoStores))
        .build_arc()
        .map_err(|err| map_error(err, limits))?;
    let config = SessionConfig::new()
        .with_create_default_catalog_and_schema(true)
        .with_information_schema(false)
        .with_target_partitions(1)
        .with_batch_size(BATCH_SIZE);
    // Register a fixed set of scalar functions so workspace feature unification
    // cannot add more. DataFusion's aggregate and window packages operate on rows.
    let scalar_functions = vec![
        core::coalesce(),
        core::nullif(),
        core::nvl(),
        core::nvl2(),
        core::greatest(),
        core::least(),
        core::overlay(),
        core::get_field(),
        core::named_struct(),
        core::r#struct(),
    ];
    let state = SessionStateBuilder::new()
        .with_config(config)
        .with_runtime_env(runtime)
        .with_expr_planners(SessionStateDefaults::default_expr_planners())
        .with_scalar_functions(scalar_functions)
        .with_aggregate_functions(SessionStateDefaults::default_aggregate_functions())
        .with_window_functions(SessionStateDefaults::default_window_functions())
        .build();
    Ok(SessionContext::new_with_state(state))
}

/// Deny every store lookup including the local filesystem. This layer also
/// protects the session if DataFusion adds another store-based scan path.
#[derive(Debug)]
struct NoStores;

impl ObjectStoreRegistry for NoStores {
    fn register_store(&self, _: &Url, _: Arc<dyn ObjectStore>) -> Option<Arc<dyn ObjectStore>> {
        None
    }

    fn get_store(&self, _: &Url) -> datafusion::error::Result<Arc<dyn ObjectStore>> {
        Err(DataFusionError::Plan(
            "SQL object stores are disabled".into(),
        ))
    }
}

/// Restrict the AST before DataFusion tries to resolve any relations or functions.
fn read_statement(sql: &str, limits: Limits) -> Result<Statement, Error> {
    let tokens = Tokenizer::new(&GenericDialect {}, sql)
        .tokenize_with_location()
        .map_err(|err| Error::Query(DataFusionError::Plan(err.to_string())))?;
    if tokens
        .iter()
        .filter(|token| !matches!(token.token, Token::Whitespace(_)))
        .count()
        > MAX_SQL_TOKENS
    {
        return Err(Error::QuerySize);
    }
    let mut statements = DFParserBuilder::new(tokens)
        .build()
        .and_then(|mut parser| parser.parse_statements())
        .map_err(|err| map_error(err, limits))?;
    if statements.len() != 1 {
        return Err(Error::ReadOnly);
    }
    let Some(Statement::Statement(statement)) = statements.pop_front() else {
        return Err(Error::ReadOnly);
    };
    if statement.visit(&mut ReadOnly).is_break() {
        return Err(Error::ReadOnly);
    }
    Ok(Statement::Statement(statement))
}

/// Validate the statement without loading a source and collect potentially
/// referenced catalog names. CTE aliases may appear in the set. This is a
/// planning hint only, and every selected source still needs authorization.
pub fn referenced_tables(sql: &str) -> Result<HashSet<String>, Error> {
    if sql.len() > MAX_SQL_BYTES {
        return Err(Error::QuerySize);
    }
    let Statement::Statement(statement) = read_statement(sql, Limits::default())? else {
        return Err(Error::ReadOnly);
    };
    #[derive(Default)]
    struct Names(HashSet<String>);
    impl Visitor for Names {
        type Break = ();

        fn pre_visit_table_factor(&mut self, table: &TableFactor) -> ControlFlow<Self::Break> {
            if let TableFactor::Table { name, .. } = table
                && let Some(part) = name.0.last().and_then(|part| part.as_ident())
            {
                self.0.insert(if part.quote_style.is_none() {
                    part.value.to_ascii_lowercase()
                } else {
                    part.value.clone()
                });
            }
            ControlFlow::Continue(())
        }
    }
    let mut names = Names::default();
    let _ = statement.visit(&mut names);
    Ok(names.0)
}

/// Deny mutations in subqueries as well as at the top level, and admit only
/// plain registered relations, CTEs, derived queries and joins in FROM clauses.
struct ReadOnly;

impl Visitor for ReadOnly {
    type Break = ();

    fn pre_visit_statement(&mut self, statement: &SqlStatement) -> ControlFlow<Self::Break> {
        if matches!(statement, SqlStatement::Query(_)) {
            ControlFlow::Continue(())
        } else {
            ControlFlow::Break(())
        }
    }

    fn pre_visit_query(&mut self, query: &Query) -> ControlFlow<Self::Break> {
        if query.locks.is_empty() {
            ControlFlow::Continue(())
        } else {
            ControlFlow::Break(())
        }
    }

    fn pre_visit_select(&mut self, select: &Select) -> ControlFlow<Self::Break> {
        if select.into.is_none() {
            ControlFlow::Continue(())
        } else {
            ControlFlow::Break(())
        }
    }

    fn pre_visit_table_factor(&mut self, table: &TableFactor) -> ControlFlow<Self::Break> {
        match table {
            TableFactor::Table {
                args: None, name, ..
            } if name.0.iter().all(|part| part.as_ident().is_some()) => ControlFlow::Continue(()),
            TableFactor::Derived { .. } | TableFactor::NestedJoin { .. } => {
                ControlFlow::Continue(())
            }
            _ => ControlFlow::Break(()),
        }
    }
}
