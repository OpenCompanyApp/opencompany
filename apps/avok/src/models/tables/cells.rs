//! Typed SQL expressions over the JSON cells of a table row.
//!
//! A cell is stored by column ID in one `json` document, so comparing it as a
//! number or a date needs native casts that the query builder does not have.
//! These functions only build expressions for a scoped query. They run nothing,
//! and they bind the column ID and every value as a parameter.
//!
//! Each read of a cell parses the whole document. An expression that needs the
//! cell more than once reads it in a subquery, and `OFFSET 0` keeps PostgreSQL
//! from copying the read into each use.

use laravel::{
    Result,
    db::{self, Condition, Expr},
    str::Uuid,
};

/// Text that PostgreSQL can cast to a number together with [`SORT_LENGTH`].
/// A longer or malformed cell is not a number and never fails the query.
pub(super) const NUMBER: &str = "^-?[0-9]+([.][0-9]+)?([eE][+-]?[0-9]{1,3})?$";
/// An ISO date, alone or at the start of a timestamp.
pub(super) const DATE: &str = "^[0-9]{4}-[0-9]{2}-[0-9]{2}";
/// Sorting compares this many characters. A page cursor repeats them for each
/// sorted column, and it has to stay within the API's cursor length.
pub(super) const SORT_LENGTH: i32 = 75;

/// The cell as text. An empty cell is NULL: missing, null, "" or an empty list.
pub(super) fn text(column: Uuid) -> Expr {
    let column = column.to_string();
    db::raw!("nullif(nullif(data ->> {column}::text, ''), '[]')").into()
}

/// The cell as text without its case, for comparing with [`fold`].
pub(super) fn folded(column: Uuid) -> Expr {
    let column = column.to_string();
    db::raw!("lower(nullif(nullif(data ->> {column}::text, ''), '[]'))").into()
}

/// The start of the cell without its case, for ordering against [`fold`].
pub(super) fn sort_text(column: Uuid) -> Expr {
    let column = column.to_string();
    db::raw!("lower(left(nullif(nullif(data ->> {column}::text, ''), '[]'), {SORT_LENGTH}::int))")
        .into()
}

/// The first option of a list cell, for ordering against [`fold`]. An import
/// can store an option as plain text.
pub(super) fn sort_option(column: Uuid) -> Expr {
    let column = column.to_string();
    db::raw!(
        "(SELECT lower(left(nullif(nullif(
                 CASE json_typeof(cell) WHEN 'array' THEN cell ->> 0
                      ELSE cell #>> ARRAY[]::text[] END, ''), '[]'), {SORT_LENGTH}::int))
          FROM (SELECT data -> {column}::text OFFSET 0) AS value(cell))"
    )
    .into()
}

/// Drop the case of a compared value the way PostgreSQL does it for the cell.
pub(super) fn fold(value: &str) -> Expr {
    db::raw!("lower({value}::text)").into()
}

/// The cell as an exact number, or NULL when it does not hold one.
pub(super) fn number(column: Uuid) -> Expr {
    let column = column.to_string();
    db::raw!(
        "(SELECT CASE WHEN length(cell) <= {SORT_LENGTH}::int AND cell ~ {NUMBER}::text
                      THEN cell::numeric END
          FROM (SELECT data ->> {column}::text OFFSET 0) AS value(cell))"
    )
    .into()
}

/// The cell's day as `YYYY-MM-DD`, or NULL when it does not hold one.
pub(super) fn date(column: Uuid) -> Expr {
    let column = column.to_string();
    db::raw!(
        "(SELECT CASE WHEN cell ~ {DATE}::text THEN left(cell, 10) END
          FROM (SELECT data ->> {column}::text OFFSET 0) AS value(cell))"
    )
    .into()
}

/// Whether the box is checked. An empty cell is an unchecked box.
pub(super) fn checked(column: Uuid) -> Expr {
    let column = column.to_string();
    db::raw!("coalesce(data ->> {column}::text, '') IN ('true', '1')").into()
}

/// Whether a list of options contains this one.
pub(super) fn has_option(column: Uuid, option: &str) -> Result<Condition> {
    let column = column.to_string();
    let option = serde_json::to_string(option)?;
    Ok(
        db::raw!("coalesce((data -> {column}::text)::jsonb @> {option}::text::jsonb, false)")
            .into(),
    )
}
