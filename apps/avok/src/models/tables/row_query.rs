//! Filtered and sorted pages of the rows of one table.
//!
//! The domain checks every rule against the table's own columns first, so a
//! query here holds only column IDs and comparisons that fit. Empty cells sort
//! last in both directions. Rows with equal cells keep the default order:
//! newest first, then by ID.

use std::sync::LazyLock;

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use laravel::{
    Result,
    db::{Condition, Expr, IntoExpr},
    str::Uuid,
    time::civil::DateTime,
    validation::InvalidInput,
};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::{DataTableRow, cells, repository};
use crate::models::{
    tables_lists_page::{OrderKey, Page, Position, encode_cursor, read_page},
    workspace_scope::{ScopedQuery, WorkspaceScope},
};

/// The rows to read and their order. The default is every live row.
#[derive(Default, Serialize)]
pub(crate) struct RowQuery {
    pub trashed: bool,
    pub search: Option<String>,
    /// A row must pass all of these.
    pub filters: Vec<RowFilter>,
    pub sorts: Vec<RowSort>,
}

/// One test of one cell.
#[derive(Serialize)]
pub(crate) struct RowFilter {
    pub column: Uuid,
    pub test: CellTest,
    /// Keep the rows that fail the test, which includes the empty cells.
    pub negated: bool,
}

#[derive(Serialize)]
pub(crate) enum CellTest {
    Empty,
    /// Text ignores case.
    TextIs(String),
    TextContains(String),
    /// A number in the notation of [`is_number`].
    Number(Comparison, String),
    /// A day as `YYYY-MM-DD`.
    Date(Comparison, String),
    Checked,
    OneOf(Vec<String>),
    HasAny(Vec<String>),
    HasAll(Vec<String>),
}

#[derive(Clone, Copy, Serialize)]
pub(crate) enum Comparison {
    Equal,
    Less,
    AtMost,
    Greater,
    AtLeast,
}

/// Order by one column.
#[derive(Serialize)]
pub(crate) struct RowSort {
    pub column: Uuid,
    pub kind: SortKind,
    pub descending: bool,
}

/// How the cells of a column compare with each other.
#[derive(Clone, Copy, Serialize)]
pub(crate) enum SortKind {
    Text,
    /// A list, by its first option.
    List,
    Number,
    Date,
    Checkbox,
}

/// The place of one row, valid only for the query that produced it.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RowCursor {
    query: String,
    /// The compared part of each sorted cell, as text.
    cells: Vec<Option<String>>,
    created_at: Option<DateTime>,
    id: Uuid,
    backward: bool,
}

/// Whether a cell or a compared value is a number that PostgreSQL can cast.
pub(crate) fn is_number(text: &str) -> bool {
    static NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(cells::NUMBER).unwrap());
    text.len() <= cells::SORT_LENGTH as usize && NUMBER.is_match(text)
}

impl Comparison {
    fn apply(self, cell: Expr, value: Expr) -> Condition {
        match self {
            Self::Equal => cell.eq(value),
            Self::Less => cell.lt(value),
            Self::AtMost => cell.le(value),
            Self::Greater => cell.gt(value),
            Self::AtLeast => cell.ge(value),
        }
    }
}

impl RowFilter {
    fn condition(&self) -> Result<Condition> {
        let column = self.column;
        // Comparing an empty cell gives NULL, which passes neither the test nor
        // its negation. `nullable` is the cell a negated test must check for that.
        let (test, nullable) = match &self.test {
            CellTest::Empty => (cells::text(column).is_null(), None),
            CellTest::TextIs(value) => {
                let cell = cells::folded(column);
                (cell.clone().eq(cells::fold(value)), Some(cell))
            }
            CellTest::TextContains(value) => {
                let cell = cells::text(column);
                (cell.clone().contains(value), Some(cell))
            }
            CellTest::Number(comparison, value) => {
                let cell = cells::number(column);
                (
                    comparison.apply(cell.clone(), value.into_expr()),
                    Some(cell),
                )
            }
            CellTest::Date(comparison, value) => {
                let cell = cells::date(column);
                (
                    comparison.apply(cell.clone(), value.into_expr()),
                    Some(cell),
                )
            }
            CellTest::Checked => (cells::checked(column).into(), None),
            CellTest::OneOf(options) => {
                let cell = cells::text(column);
                (cell.clone().is_in(options), Some(cell))
            }
            CellTest::HasAny(options) => (has_options(column, options, |a, b| a | b)?, None),
            CellTest::HasAll(options) => (has_options(column, options, |a, b| a & b)?, None),
        };
        Ok(match nullable {
            _ if !self.negated => test,
            Some(cell) => !test | cell.is_null(),
            None => !test,
        })
    }
}

/// Test each option of a list cell and join the results.
fn has_options(
    column: Uuid,
    options: &[String],
    join: fn(Condition, Condition) -> Condition,
) -> Result<Condition> {
    let tests = options
        .iter()
        .map(|option| cells::has_option(column, option))
        .collect::<Result<Vec<_>>>()?;
    tests
        .into_iter()
        .reduce(join)
        .ok_or_else(|| laravel::Error::msg("A list filter needs an option."))
}

impl RowSort {
    fn key(&self) -> OrderKey {
        let column = self.column;
        OrderKey {
            expr: match self.kind {
                SortKind::Text => cells::sort_text(column),
                SortKind::List => cells::sort_option(column),
                SortKind::Number => cells::number(column),
                SortKind::Date => cells::date(column),
                SortKind::Checkbox => cells::checked(column),
            },
            descending: self.descending,
            nulls_last: true,
        }
    }

    /// The part of the cell that SQL compares, as text for the cursor. It must
    /// be None exactly when the expression of [`Self::key`] is NULL.
    fn read(&self, row: &DataTableRow) -> Option<String> {
        static DATE: LazyLock<Regex> = LazyLock::new(|| Regex::new(cells::DATE).unwrap());
        let cell = match row.data.get(self.column.to_string()) {
            Some(Value::Array(options)) if matches!(self.kind, SortKind::List) => options.first(),
            cell => cell,
        };
        let text = match cell {
            None | Some(Value::Null) => String::new(),
            Some(Value::String(text)) => text.clone(),
            Some(cell) => cell.to_string(),
        };
        let start = |length| text.chars().take(length).collect();
        match self.kind {
            SortKind::Checkbox => Some(matches!(text.as_str(), "true" | "1").to_string()),
            SortKind::Number => is_number(&text).then_some(text),
            SortKind::Date => DATE.is_match(&text).then(|| start(10)),
            SortKind::Text | SortKind::List => {
                (!text.is_empty() && text != "[]").then(|| start(cells::SORT_LENGTH as usize))
            }
        }
    }

    /// Turn the text of [`Self::read`] back into a value of the sort key.
    fn value(&self, text: &str) -> Expr {
        match self.kind {
            SortKind::Text | SortKind::List => cells::fold(text),
            SortKind::Number | SortKind::Date => text.into_expr(),
            SortKind::Checkbox => (text == "true").into_expr(),
        }
    }
}

impl RowQuery {
    fn rows(&self, scope: &WorkspaceScope, table: Uuid) -> Result<ScopedQuery<DataTableRow>> {
        let mut query = repository::row_query(scope, table, self.trashed);
        if let Some(search) = &self.search {
            query = query.filter(DataTableRow::data.expr().contains(search));
        }
        for filter in &self.filters {
            query = query.filter(filter.condition()?);
        }
        Ok(query)
    }

    /// Count every matching row, whatever the page.
    pub(crate) async fn count(&self, scope: &WorkspaceScope, table: Uuid) -> Result<u64> {
        self.rows(scope, table)?.count().await
    }

    /// Read one page. A cursor is refused when it was made by another query,
    /// because its place means nothing in this order.
    pub(crate) async fn page(
        &self,
        scope: &WorkspaceScope,
        table: Uuid,
        cursor: Option<RowCursor>,
        limit: u32,
    ) -> Result<Page<DataTableRow>> {
        let fingerprint =
            URL_SAFE_NO_PAD.encode(&Sha256::digest(serde_json::to_vec(&(table, self))?)[..12]);
        let position = cursor
            .map(|cursor| self.position(cursor, &fingerprint))
            .transpose()?;
        let mut keys: Vec<_> = self.sorts.iter().map(RowSort::key).collect();
        keys.extend([
            OrderKey::new(DataTableRow::created_on.expr(), true),
            OrderKey::new(DataTableRow::id.expr(), true),
        ]);
        read_page(
            self.rows(scope, table)?,
            keys,
            position,
            limit as usize,
            |row, backward| {
                encode_cursor(&RowCursor {
                    query: fingerprint.clone(),
                    cells: self.sorts.iter().map(|sort| sort.read(row)).collect(),
                    created_at: row.created_on,
                    id: row.id,
                    backward,
                })
            },
        )
        .await
    }

    fn position(&self, cursor: RowCursor, fingerprint: &str) -> Result<Position> {
        // A client can edit its cursor, so check what SQL would fail to cast.
        let readable = |(sort, text): (&RowSort, &Option<String>)| {
            text.as_ref().is_none_or(|text| {
                !text.contains('\0') && (!matches!(sort.kind, SortKind::Number) || is_number(text))
            })
        };
        if cursor.query != fingerprint
            || cursor.cells.len() != self.sorts.len()
            || !self.sorts.iter().zip(&cursor.cells).all(readable)
            || cursor.created_at.is_some_and(|time| time.year() <= 0)
        {
            return Err(InvalidInput::new()
                .with(
                    "cursor",
                    "The cursor belongs to another filter or sort. Start from the first page.",
                )
                .into());
        }
        let mut values: Vec<_> = self
            .sorts
            .iter()
            .zip(&cursor.cells)
            .map(|(sort, text)| text.as_deref().map(|text| sort.value(text)))
            .collect();
        values.extend([
            cursor.created_at.map(IntoExpr::into_expr),
            Some(cursor.id.into_expr()),
        ]);
        Ok(Position {
            values,
            backward: cursor.backward,
        })
    }
}

#[cfg(test)]
mod tests {
    use laravel::{str::Uuid, time::civil::DateTime};

    use super::{RowCursor, cells, encode_cursor, is_number};

    #[test]
    fn the_longest_cursor_fits_the_api_limit() {
        // A control character takes six bytes, the most of any in JSON.
        let cell = "\u{1}".repeat(cells::SORT_LENGTH as usize);
        let cursor = encode_cursor(&RowCursor {
            query: "0123456789abcdef".into(),
            cells: vec![Some(cell); 3],
            created_at: Some(DateTime::MAX),
            id: Uuid::nil(),
            backward: false,
        })
        .unwrap();
        assert!(cursor.len() <= 2048, "{}", cursor.len());
    }

    #[test]
    fn only_numbers_that_postgres_can_cast_are_numbers() {
        for text in ["0", "-1.50", "1e3", "2.5E-10"] {
            assert!(is_number(text), "{text}");
        }
        for text in ["", " 1", "1,5", "NaN", "0x1F", "1e9999", ".5", "1\n"] {
            assert!(!is_number(text), "{text}");
        }
        assert!(!is_number(&"9".repeat(76)));
    }
}
