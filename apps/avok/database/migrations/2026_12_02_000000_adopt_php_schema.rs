//! Adopt the frozen PHP schema before any Rust-owned forward changes.

use std::collections::BTreeSet;

use laravel::db::AnyTransaction;

const CATALOG: &str = include_str!("../baseline/catalog.sql");
const PHP_DDL: &str = include_str!("../baseline/initial.sql");
const PHP_CATALOG: &str = include_str!("../baseline/php-catalog.tsv");
const PHP_HISTORY: &str = include_str!("../../tests/fixtures/php-history.tsv");
const RUNTIME_DDL: &str = include_str!("../baseline/runtime.sql");
const PHP_TRASH_MIGRATION: &str = "2026_12_03_180000_add_governed_trash_approvals";
const APPROVAL_TYPE_CONSTRAINT: &str = "constraint\tpublic\tapproval_requests\t[\"approval_requests_type_check\"";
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
    // Operators often pre-install the baseline's extensions, because `vector`
    // is not a trusted extension and an application role without superuser
    // cannot create it. The baseline DDL uses `CREATE EXTENSION IF NOT EXISTS`,
    // so a fresh database may already hold any of the baseline's own extension
    // entries: the extension itself and its namespace dependency. Any other
    // object still makes the database non-empty.
    let is_baseline_extension = |entry: &&str| {
        let mut fields = entry.splitn(4, '\t');
        let extension = match (fields.next(), fields.nth(2)) {
            (Some("extension"), _) => true,
            (Some("named object"), Some(definition)) => definition.starts_with("[\"extension\", "),
            _ => false,
        };
        extension && PHP_CATALOG.lines().any(|line| line == *entry)
    };
    let empty_schema = catalog
        .iter()
        .map(String::as_str)
        .filter(|entry| !is_baseline_extension(entry))
        .eq(PHP_CATALOG.lines().filter(is_repository));
    let php_schema = catalog.iter().map(String::as_str).eq(PHP_CATALOG.lines());
    // Installations can still be on the immediately preceding PHP revision.
    // The catalog must match exactly except for the known trash type CHECK.
    let legacy_php_schema = catalog.iter().map(String::as_str).eq(PHP_CATALOG.lines().map(|line| {
        if line.starts_with(APPROVAL_TYPE_CONSTRAINT) {
            line.replace(", 'trash'::character varying]", "]").into()
        } else {
            std::borrow::Cow::Borrowed(line)
        }
    }));
    if !empty_schema && !php_schema && !legacy_php_schema {
        return Err(laravel::Error::msg(MISMATCH));
    }

    let history = tx
        .query("SELECT migration, batch::bigint AS batch FROM public.migrations")
        .select()
        .await?;
    if empty_schema && history.is_empty() {
        // `COMMENT ON EXTENSION` requires owning the extension, which fails for
        // an extension the operator pre-installed under another role. The
        // frozen comments repeat each extension's default and the catalog
        // check does not compare them, so skip those statements.
        let ddl = PHP_DDL
            .lines()
            .filter(|line| !line.starts_with("COMMENT ON EXTENSION "))
            .collect::<Vec<_>>()
            .join("\n");
        tx.query(laravel::db::sqlx::AssertSqlSafe(ddl))
            .unprepared()
            .await?;
    } else {
        let mut expected: BTreeSet<_> = PHP_HISTORY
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
        let current = actual.contains(PHP_TRASH_MIGRATION);
        if !current {
            expected.remove(PHP_TRASH_MIGRATION);
        }
        let matching_catalog = if current { php_schema } else { legacy_php_schema };
        if !matching_catalog || !actual.iter().map(String::as_str).eq(expected) {
            return Err(laravel::Error::msg(MISMATCH));
        }
    }

    tx.query(RUNTIME_DDL).unprepared().await?;
    Ok(())
}
