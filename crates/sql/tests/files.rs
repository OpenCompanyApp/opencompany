//! Decoders receive byte buffers only. Fixtures are generated in memory so the
//! tests exercise the same interface used for authorized VFS files.

use opencompany_sql::arrow::array::{Int64Array, RecordBatch};
use opencompany_sql::{Error, FileFormat, Format, Limits, Source, execute};
use parquet::arrow::ArrowWriter;
use std::{
    io::{Cursor, Write},
    sync::Arc,
};
use zip::{ZipWriter, write::SimpleFileOptions};

#[tokio::test]
async fn joins_csv_to_a_named_worksheet() {
    // Strings contain shared XLSX storage and CSV quoting. Missing cells stay null.
    let sources = vec![
        Source::file(
            "sales",
            FileFormat::Csv,
            b"id,amount\n1,6\n2,9\n".as_slice(),
        ),
        Source::file(
            "labels",
            FileFormat::Xlsx {
                sheet: Some("Catalog".into()),
            },
            workbook(),
        ),
    ];
    let result = execute(
        "SELECT label, amount FROM sales JOIN labels USING (id) ORDER BY id",
        sources,
        Limits::default(),
    )
    .await
    .unwrap();
    assert_eq!(
        result.render(Format::Csv, 100).unwrap().text,
        "label,amount\n\"coffee, tea\",6\n,9\n"
    );
}

#[tokio::test]
async fn reads_parquet_bytes() {
    // Parquet retains the physical integer type through aggregation.
    let batch =
        RecordBatch::try_from_iter([("amount", Arc::new(Int64Array::from(vec![6, 9])) as _)])
            .unwrap();
    let mut bytes = Vec::new();
    let mut writer = ArrowWriter::try_new(&mut bytes, batch.schema(), None).unwrap();
    writer.write(&batch).unwrap();
    writer.close().unwrap();
    let result = execute(
        "SELECT SUM(amount) AS total FROM ledger",
        vec![Source::file("ledger", FileFormat::Parquet, bytes)],
        Limits::default(),
    )
    .await
    .unwrap();
    assert_eq!(result.render(Format::Csv, 100).unwrap().text, "total\n15\n");
}

#[tokio::test]
async fn reads_json_and_ndjson_with_exact_i64s() {
    // Number tokens must remain numbers under serde_json/arbitrary_precision.
    for raw in [
        br#"[{"b":9007199254740993,"a":null}, {"a":"tag","b":1}]"#.as_slice(),
        b"{\"b\":9007199254740993,\"a\":null}\n{\"a\":\"tag\",\"b\":1}\n",
    ] {
        let sources = vec![Source::file("ledger", FileFormat::Json, raw)];
        let result = execute(
            "SELECT * FROM ledger ORDER BY b DESC",
            sources,
            Limits::default(),
        )
        .await
        .unwrap();
        assert_eq!(
            result.render(Format::Json, 200).unwrap().text,
            r#"{"columns":["a","b"],"rows":[[null,9007199254740993],["tag",1]]}"#
        );
        let output = result.render(Format::Json, 50).unwrap();
        assert!(output.truncation.is_some());
        assert!(output.text.len() <= 50);
        serde_json::from_str::<serde_json::Value>(&output.text).unwrap();
    }
}

#[tokio::test]
async fn rejects_invalid_and_oversized_sources() {
    // Report failed admission before any SQL can reference the sources.
    let sources = vec![Source::file(
        "sample",
        FileFormat::Csv,
        b"a,a\n1,2".as_slice(),
    )];
    assert!(matches!(
        execute("SELECT 1", sources, Limits::default()).await,
        Err(Error::Source { .. })
    ));

    let bytes = workbook();
    let limits = Limits {
        memory_bytes: bytes.len() + 10,
        ..Limits::default()
    };
    let sources = vec![Source::file(
        "sample",
        FileFormat::Xlsx { sheet: None },
        bytes,
    )];
    assert!(matches!(
        execute("SELECT * FROM sample", sources, limits).await,
        Err(Error::MemoryLimit { .. })
    ));
}

/// Minimal XLSX with a cached shared string, a blank cell, and a distant blank
/// row to verify the sparse reader skips gaps without materializing them.
fn workbook() -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let parts = [
        (
            "[Content_Types].xml",
            r#"<?xml version="1.0"?>
          <Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
            <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
            <Default Extension="xml" ContentType="application/xml"/>
            <Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>
            <Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
            <Override PartName="/xl/sharedStrings.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml"/>
          </Types>"#,
        ),
        (
            "_rels/.rels",
            r#"
          <Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
            <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>
          </Relationships>"#,
        ),
        (
            "xl/workbook.xml",
            r#"
          <workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"
                    xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
            <sheets><sheet name="Catalog" sheetId="1" r:id="rId1"/></sheets>
          </workbook>"#,
        ),
        (
            "xl/_rels/workbook.xml.rels",
            r#"
          <Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
            <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
            <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/sharedStrings" Target="sharedStrings.xml"/>
          </Relationships>"#,
        ),
        (
            "xl/sharedStrings.xml",
            r#"
          <sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" count="1" uniqueCount="1">
            <si><t>coffee, tea</t></si>
          </sst>"#,
        ),
        (
            "xl/worksheets/sheet1.xml",
            r#"
          <worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
            <dimension ref="A1:B1048576"/>
            <sheetData>
              <row r="1"><c r="A1" t="inlineStr"><is><t>id</t></is></c><c r="B1" t="inlineStr"><is><t>label</t></is></c></row>
              <row r="2"><c r="A2"><v>1</v></c><c r="B2" t="s"><v>0</v></c></row>
              <row r="1048576"><c r="A1048576"><v>2</v></c></row>
            </sheetData>
          </worksheet>"#,
        ),
    ];
    for (name, xml) in parts {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(xml.trim().as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}
