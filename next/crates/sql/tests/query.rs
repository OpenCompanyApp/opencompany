//! Query contracts at the caller's authorization boundary.

use opencompany_sql::arrow::{
    array::{Int64Array, RecordBatch, StringArray},
    datatypes::{DataType, Field, Schema},
};
use opencompany_sql::{
    Error, FileFormat, Format, Limits, Source, Truncation, execute, quote_identifier,
    table_name_for_path,
};
use std::{sync::Arc, time::Duration};

#[tokio::test]
async fn joins_and_groups_large_tables() {
    // The full 50k rows must contribute even with a small output budget.
    let rows = RecordBatch::try_from_iter([
        (
            "group id",
            Arc::new(Int64Array::from_iter_values((0..50_000).map(|id| id % 2))) as _,
        ),
        ("amount", Arc::new(Int64Array::from_value(3, 50_000)) as _),
    ])
    .unwrap();
    let schema = rows.schema();
    let groups = RecordBatch::try_from_iter([
        ("id", Arc::new(Int64Array::from(vec![0, 1])) as _),
        (
            "label",
            Arc::new(StringArray::from(vec!["odd name", "even name"])) as _,
        ),
    ])
    .unwrap();
    let groups_schema = groups.schema();
    let name = table_name_for_path("/tables/Quarterly Sales/rows.ndjson");
    let sql = format!(
        "WITH input AS (SELECT * FROM {}) SELECT label, SUM(amount) AS total FROM input JOIN groups ON \"group id\" = id GROUP BY label ORDER BY label",
        quote_identifier(&name)
    );
    let result = execute(
        &sql,
        vec![
            Source::rows(&name, schema, vec![rows]),
            Source::rows("groups", groups_schema, vec![groups]),
        ],
        Limits::default(),
    )
    .await
    .unwrap();
    let output = result.render(Format::Csv, 1000).unwrap();
    assert_eq!(
        output.text,
        "label,total\neven name,75000\nodd name,75000\n"
    );
    assert_eq!(output.truncation, None);
}

#[tokio::test]
async fn rejects_writes_and_direct_path_access() {
    // Exercise both the SQL statement gate and the isolated catalog.
    for sql in [
        "CREATE TABLE hacked AS SELECT 1",
        "CREATE EXTERNAL TABLE hacked STORED AS CSV LOCATION '/etc/passwd'",
        "INSERT INTO missing VALUES (1)",
        "UPDATE missing SET x = 1",
        "DELETE FROM missing",
        "DROP TABLE missing",
        "COPY (SELECT 1) TO '/tmp/gitconfig'",
        "SET datafusion.catalog.create_default_catalog_and_schema = true",
        "EXPLAIN SELECT 1",
        "SELECT 1 INTO copied",
        "WITH changed AS (DELETE FROM missing RETURNING *) SELECT * FROM changed",
        "SELECT 1; SELECT 2",
        "SELECT * FROM read_csv('/etc/passwd')",
        "SELECT input_file_name()",
        "SELECT http_get('http://example.test/a.csv')",
        "SELECT read_file('/etc/passwd')",
        "SELECT * FROM '/etc/passwd'",
        "SELECT * FROM 'http://example.test/a.csv'",
        "SELECT * FROM information_schema.tables",
    ] {
        assert!(
            execute(sql, vec![], Limits::default()).await.is_err(),
            "{sql}"
        );
    }
    let output = execute(
        "SELECT 'http://example.test/a.csv' AS literal",
        vec![],
        Limits::default(),
    )
    .await
    .unwrap();
    assert_eq!(
        output.render(Format::Csv, 100).unwrap().text,
        "literal\nhttp://example.test/a.csv\n"
    );
}

#[tokio::test]
async fn reports_each_query_limit() {
    let limits = Limits {
        max_input_bytes: 3,
        ..Limits::default()
    };
    assert!(matches!(
        execute(
            "SELECT * FROM sample",
            vec![Source::file("sample", FileFormat::Csv, b"id\n1\n".to_vec())],
            limits
        )
        .await,
        Err(Error::InputLimit { .. })
    ));

    let limits = Limits {
        memory_bytes: 1,
        ..Limits::default()
    };
    assert!(matches!(
        execute("SELECT 1 AS n", vec![], limits).await,
        Err(Error::MemoryLimit { .. })
    ));

    let limits = Limits {
        max_rows: 2,
        ..Limits::default()
    };
    let output = execute("SELECT * FROM (VALUES (1), (2), (3)) t(n)", vec![], limits)
        .await
        .unwrap();
    assert_eq!(output.render(Format::Csv, 100).unwrap().text, "n\n1\n2\n");
    assert_eq!(
        output.render(Format::Display, 100).unwrap().truncation,
        Some(Truncation::RowLimit { max_rows: 2 })
    );
    let output = execute("SELECT * FROM (VALUES (1), (2)) t(n)", vec![], limits)
        .await
        .unwrap();
    assert_eq!(output.render(Format::Csv, 100).unwrap().truncation, None);
    assert_eq!(
        output.render(Format::Display, 4).unwrap().truncation,
        Some(Truncation::ByteLimit { max_bytes: 4 })
    );
}

#[tokio::test]
async fn timeout_cancels_a_pending_source() {
    // Dropping the query must drop the pending producer, releasing its resources.
    let hold = Arc::new(());
    let captured = hold.clone();
    let stream = futures::stream::poll_fn(move |_| {
        let _ = &captured;
        std::task::Poll::Pending
    });
    let schema = Arc::new(Schema::new(vec![Field::new("x", DataType::Int64, true)]));
    let limits = Limits {
        timeout: Duration::from_millis(100),
        ..Limits::default()
    };
    assert!(matches!(
        execute(
            "SELECT * FROM sample",
            vec![Source::stream("sample", schema, stream)],
            limits
        )
        .await,
        Err(Error::Timeout)
    ));
    for _ in 0..50 {
        if Arc::strong_count(&hold) == 1 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("query did not release its source");
}

#[tokio::test]
async fn preserves_null_date_and_decimal_output() {
    let result = execute(
        "SELECT DATE '2026-12-02' AS day, CAST('123.450' AS DECIMAL(12,3)) AS amount, NULL AS absent, true AS ok",
        vec![], Limits::default(),
    ).await.unwrap();
    assert_eq!(
        result.render(Format::Csv, 100).unwrap().text,
        "day,amount,absent,ok\n2026-12-02,123.450,,true\n"
    );
    let result: serde_json::Value =
        serde_json::from_str(&result.render(Format::Json, 200).unwrap().text).unwrap();
    assert_eq!(
        result,
        serde_json::json!({"columns": ["day","amount","absent","ok"], "rows": [["2026-12-02","123.450",null,true]]})
    );
}

#[tokio::test]
async fn quoted_identifiers_preserve_labels() {
    let batch =
        RecordBatch::try_from_iter([("\"sales total", Arc::new(Int64Array::from(vec![4])) as _)])
            .unwrap();
    let result = execute(
        &format!(
            "select {} as n from {}",
            quote_identifier("\"sales total"),
            quote_identifier("May.Sales")
        ),
        vec![Source::rows("May.Sales", batch.schema(), vec![batch])],
        Limits::default(),
    )
    .await
    .unwrap();
    assert_eq!(result.render(Format::Csv, 100).unwrap().text, "n\n4\n");
    assert_ne!(
        table_name_for_path("/files/a-b.csv"),
        table_name_for_path("/files/a_b.csv")
    );
    assert_ne!(
        table_name_for_path("/files/one/a.csv"),
        table_name_for_path("/files/two/a.csv")
    );
}

#[tokio::test]
async fn respects_the_pool_inside_an_aggregate() {
    // All source bytes fit and the result would be just one scalar. The
    // distinct-value state must still fail at DataFusion's memory boundary.
    let values = Int64Array::from_iter_values(0..50_000);
    let batch = RecordBatch::try_from_iter([("id", Arc::new(values) as _)]).unwrap();
    let limits = Limits {
        memory_bytes: batch.get_array_memory_size() + 16 * 1024,
        ..Limits::default()
    };
    let sources = vec![Source::rows("sample", batch.schema(), vec![batch])];
    let result = execute(
        "SELECT COUNT(DISTINCT id) AS count FROM sample",
        sources,
        limits,
    )
    .await;
    assert!(
        matches!(result, Err(Error::MemoryLimit { .. })),
        "{result:?}"
    );
}

#[tokio::test]
async fn escapes_control_characters_and_keeps_single_null_csv_rows() {
    let output = execute("SELECT NULL AS empty", vec![], Limits::default())
        .await
        .unwrap();
    assert_eq!(
        output.render(Format::Csv, 100).unwrap().text,
        "empty\n\"\"\n"
    );
    assert!(matches!(
        output.render(Format::Json, 1),
        Err(Error::OutputLimit { max_bytes: 1 })
    ));
    let output = execute("SELECT 'A\nB|C' AS text", vec![], Limits::default())
        .await
        .unwrap();
    assert_eq!(
        output.render(Format::Display, 100).unwrap().text,
        "text\nA\\nB\\|C\n"
    );
}
