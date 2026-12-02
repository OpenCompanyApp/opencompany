//! Adopt the frozen PHP schema before any Rust-owned forward changes.

use std::collections::BTreeSet;

use laravel::db::AnyTransaction;

const CATALOG: &str = include_str!("../baseline/catalog.sql");
const PHP_DDL: &str = include_str!("../baseline/initial.sql");
const PHP_CATALOG: &str = include_str!("../baseline/php-catalog.tsv");
const PHP_HISTORY: &str = include_str!("../../tests/fixtures/php-history.tsv");
const RUNTIME_DDL: &str = include_str!("../baseline/runtime.sql");
const MISMATCH: &str = "Database does not match the empty or current PHP schema baseline.";

/// Install a new schema or adopt the exact PHP baseline. Laravel writes the
/// migration row on this same transaction after the catalog and history checks.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    // The migrator creates its empty repository before entering this transaction.
    // Serialize baseline checks against any other migrator writing the repository.
    tx.query(
        "SET LOCAL search_path TO public; LOCK TABLE public.migrations IN SHARE ROW EXCLUSIVE MODE",
    )
    .unprepared()
    .await?;

    let mut catalog = Vec::new();
    for row in tx.query(CATALOG).select().await? {
        let category = row.try_get::<String>("category")?;
        let namespace = row.try_get::<String>("namespace")?;
        let relation = row.try_get::<String>("relation")?;
        let definition = row.try_get::<String>("definition")?;
        catalog.push(format!("{category}\t{namespace}\t{relation}\t{definition}"));
    }

    let is_repository = |entry: &&str| {
        let mut fields = entry.split('\t');
        matches!(
            (fields.next(), fields.next(), fields.next()),
            (Some("schema"), Some("public"), Some("")) | (_, Some("public"), Some("migrations"))
        )
    };
    let empty_schema = catalog
        .iter()
        .map(String::as_str)
        .eq(PHP_CATALOG.lines().filter(is_repository));
    let php_schema = catalog.iter().map(String::as_str).eq(PHP_CATALOG.lines());
    if !empty_schema && !php_schema {
        return Err(laravel::Error::msg(MISMATCH));
    }

    let history = tx
        .query("SELECT migration, batch::bigint AS batch FROM public.migrations")
        .select()
        .await?;
    if empty_schema && history.is_empty() {
        tx.query(PHP_DDL).unprepared().await?;
    } else {
        let expected: BTreeSet<_> = PHP_HISTORY
            .lines()
            .filter_map(|line| line.split('\t').nth(1))
            .collect();
        let mut actual = BTreeSet::new();
        // IDs and batch numbers are assigned when PHP runs migrations. Verify the
        // complete name set, with one positive-batch row per migration.
        for row in &history {
            let name = row.try_get::<String>("migration")?;
            if row.try_get::<i64>("batch")? <= 0 || !actual.insert(name) {
                return Err(laravel::Error::msg(MISMATCH));
            }
        }
        if !php_schema || !actual.iter().map(String::as_str).eq(expected) {
            return Err(laravel::Error::msg(MISMATCH));
        }
    }

    tx.query(RUNTIME_DDL).unprepared().await?;
    Ok(())
}
