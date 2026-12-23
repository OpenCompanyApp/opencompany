# OpenCompany SQL

The application authorizes Tables and files for the acting user or agent before making a
source. This crate executes a single read-only SQL query over exactly those sources. Each
execution has a fresh catalog. The caller supplies Arrow batches or a batch stream for
Tables and owned bytes for tabular files. File sources never carry a path or URL.

Use `table_name_for_path` on canonical VFS paths to derive distinct, stable SQL names. Use
`quote_identifier` for table and column names in generated SQL. SQL uses double quotes
for identifiers and single quotes for text. For example, a caller that registers a source
under `orders` can run:

```sql
SELECT "Order Status", COUNT(*) AS count
FROM orders
GROUP BY "Order Status"
ORDER BY count DESC
```

DataFusion receives only in-memory tables and computational functions. A statement gate
checks the entire parsed query before any input is decoded or producer polled. DataFusion's
logical-plan checks run before execution. Table functions, file formats, object stores,
URL tables, information schema and disk spilling are disabled. The engine has no callback
that lets SQL request another source.

Supported files are CSV with headers, JSON arrays or whitespace-separated JSON objects,
XLSX with a header row and an optional sheet name, and Parquet with an embedded schema.
CSV and JSON infer a schema across the supplied records. XLSX uses cached cell values and
skips blank rows. Homogeneous columns keep numeric, boolean and date/time types. Mixed
XLSX columns are represented as text. Parquet preserves the embedded Arrow types.

The query deadline covers source ingestion, planning and execution. Cancellation drops
the execution stream and its session. Synchronous decoding and compute operations
observe cancellation at the next checkpoint. Input bytes are counted across registered
files and input batches. The memory ceiling covers DataFusion's reservation pool and
accounted buffers, including retained batches and decoder expansion estimates. Process
isolation is the boundary for overall RSS and for forcibly stopping synchronous file
decoders. Avok runs queries over untrusted file bytes in its sandboxed worker process. The application also owns concurrency limits and any allocations made by a
source producer before it hands a batch to this crate.

`QueryResult` exposes the typed Arrow results and a row-limit notice if an additional
result was detected. Use `ORDER BY` when a stable row order matters. `render` supports a
text table, CSV and JSON with a byte ceiling. It returns complete rows, with truncation
metadata separate from stdout. JSON uses ordered `columns` and row arrays so duplicate
labels survive. Booleans and finite numbers use JSON primitives. Dates, timestamps,
decimals and complex Arrow display values use strings. SQL null is JSON null, an empty
CSV field, or `NULL` in the display table.

Avok owns the `sql` command registration and any write into a Table through a governed
change set. Scripts reach the engine by running `sql` through `app.vfs.shell`. The VFS shell crate provides the command argument and
output adapters for that registration.
