//! Exercise the SQL command's pure shell adapter before app wiring.

use vfs_shell::{SqlArgs, SqlOutputFormat, parse, sql_segment};

#[test]
fn shell_keeps_a_quoted_query_as_one_argument() {
    // SQL quoting and separators belong to SQL after the shell removes its quotes.
    let groups = parse(r#"sql --format json "SELECT 'a|b; c' AS label""#).unwrap();
    let words = &groups[0].pipeline[0].words;
    let args = SqlArgs::parse(&words[1..]).unwrap();
    assert_eq!(args.format, SqlOutputFormat::Json);
    assert_eq!(args.query, "SELECT 'a|b; c' AS label");

    let defaults = ["SELECT 1".into()];
    let args = SqlArgs::parse(&defaults).unwrap();
    assert_eq!(args.format, SqlOutputFormat::Display);
    for args in [
        vec![],
        vec!["SELECT", "1"],
        vec!["--format=toml", "SELECT 1"],
        vec!["--format", "csv"],
        vec![" "],
        vec!["--into-table", "sales", "SELECT 1"],
    ] {
        let args = args.into_iter().map(str::to_owned).collect::<Vec<_>>();
        assert!(SqlArgs::parse(&args).is_err());
    }
}

#[test]
fn truncation_stays_out_of_stdout() {
    // Pipelines and redirects need the intact machine-readable bytes.
    let segment = sql_segment("x\n1\n".into(), true);
    assert_eq!(segment.stdout, b"x\n1\n");
    assert_eq!(segment.status, 0);
    assert!(segment.truncated);
    assert!(!segment.stderr.is_empty());
    assert!(sql_segment("x\n".into(), false).stderr.is_empty());
}
