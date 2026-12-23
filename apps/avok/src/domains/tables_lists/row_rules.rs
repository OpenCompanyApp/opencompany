//! Filter and sort rules for table rows, as clients send them and as saved
//! views store them.
//!
//! A rule names a column, and only this module turns it into a query. It looks
//! the column up in the table's own definition and refuses an operator or a
//! value that the column's type does not support.

use std::{collections::BTreeSet, str::FromStr};

use laravel::{Result, str::Uuid, time::civil::Date};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

use super::{invalid, rows};
use crate::models::{
    tables::{
        DataTableColumn,
        repository::{self, ViewFields},
        row_query::{CellTest, Comparison, RowFilter, RowQuery, RowSort, SortKind, is_number},
    },
    workspace_scope::WorkspaceScope,
};

const MAX_FILTERS: usize = 20;
const MAX_SORTS: usize = 3;
const MAX_OPTIONS: usize = 50;
const MAX_TEXT: usize = 255;

/// What a request asks for. `sorts` replaces the order of the view and
/// `filters` adds to its filters.
pub(crate) struct RowSelection {
    pub trashed: bool,
    pub search: Option<String>,
    pub view: Option<Uuid>,
    pub filters: Vec<FilterRule>,
    pub sorts: Option<Vec<SortRule>>,
}

impl RowSelection {
    /// Resolve the saved view and check every rule against the table's columns.
    pub(crate) async fn resolve(self, scope: &WorkspaceScope, table: Uuid) -> Result<RowQuery> {
        let columns = repository::columns(scope, table).await?;
        let mut filters = check_filters("filter", &self.filters, &columns)?;
        let mut sorts = self
            .sorts
            .map(|rules| check_sorts("sort", &rules, &columns))
            .transpose()?;
        if let Some(id) = self.view {
            let view = repository::view(scope, table, id).await?;
            let saved = SavedRules::read(view.filters.as_ref(), view.sorts.as_ref())
                .and_then(|rules| rules.check(&columns))
                .map_err(|_| {
                    invalid(
                        "view",
                        "This view has a filter or sort that no longer fits the table. Save the view again.",
                    )
                })?;
            filters.extend(saved.0);
            sorts = sorts.or(Some(saved.1));
        }
        Ok(RowQuery {
            trashed: self.trashed,
            search: self.search,
            filters,
            sorts: sorts.unwrap_or_default(),
        })
    }
}

/// The rules that a saved view stores as JSON.
pub(super) struct SavedRules {
    filters: Vec<FilterRule>,
    sorts: Vec<SortRule>,
}

impl SavedRules {
    pub(super) fn read(filters: Option<&Value>, sorts: Option<&Value>) -> Result<Self> {
        Ok(Self {
            filters: read_rules("filters", filters)?,
            sorts: read_rules("sorts", sorts)?,
        })
    }

    pub(super) fn check(
        &self,
        columns: &[DataTableColumn],
    ) -> Result<(Vec<RowFilter>, Vec<RowSort>)> {
        Ok((
            check_filters("filters", &self.filters, columns)?,
            check_sorts("sorts", &self.sorts, columns)?,
        ))
    }
}

/// Drop the rules of a view that no longer fit after a column changed, so the
/// view keeps opening. Returns whether it dropped any.
pub(super) fn prune(view: &mut ViewFields, columns: &[DataTableColumn]) -> bool {
    let filters = retain(&mut view.filters, |rule: FilterRule| {
        rule.check(columns).is_ok()
    });
    let sorts = retain(&mut view.sorts, |rule: SortRule| {
        rule.check(columns).is_ok()
    });
    filters || sorts
}

fn retain<T: DeserializeOwned>(rules: &mut Option<Value>, fits: impl Fn(T) -> bool) -> bool {
    let Some(Value::Array(rules)) = rules else {
        return false;
    };
    let before = rules.len();
    rules.retain(|rule| read_rule(rule).is_some_and(&fits));
    rules.len() < before
}

fn read_rules<T: DeserializeOwned>(field: &str, rules: Option<&Value>) -> Result<Vec<T>> {
    rules
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|rule| {
            read_rule(rule).ok_or_else(|| invalid(field, "Replace the rules in an unknown form."))
        })
        .collect()
}

fn read_rule<T: DeserializeOwned>(rule: &Value) -> Option<T> {
    serde_json::from_value(Value::Object(rows::snake_keys(rule))).ok()
}

fn check_filters(
    field: &str,
    rules: &[FilterRule],
    columns: &[DataTableColumn],
) -> Result<Vec<RowFilter>> {
    if rules.len() > MAX_FILTERS {
        return Err(invalid(field, "Use at most 20 filters."));
    }
    check_each(field, rules, |rule| rule.check(columns))
}

fn check_sorts(
    field: &str,
    rules: &[SortRule],
    columns: &[DataTableColumn],
) -> Result<Vec<RowSort>> {
    let unique: BTreeSet<_> = rules.iter().map(|rule| rule.column_id).collect();
    if rules.len() > MAX_SORTS || unique.len() < rules.len() {
        return Err(invalid(
            field,
            "Sort by at most 3 columns, and by each column only once.",
        ));
    }
    check_each(field, rules, |rule| rule.check(columns))
}

/// Report a misfit under the position of its rule, such as `filter.0.value`.
fn check_each<R, T>(field: &str, rules: &[R], check: impl Fn(&R) -> Checked<T>) -> Result<Vec<T>> {
    rules
        .iter()
        .enumerate()
        .map(|(index, rule)| {
            check(rule).map_err(|misfit| {
                invalid(&format!("{field}.{index}.{}", misfit.field), misfit.reason)
            })
        })
        .collect()
}
/// One test of one column. Saved views store the column key in camel case.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FilterRule {
    #[serde(rename(serialize = "columnId"))]
    pub column_id: Uuid,
    operator: Operator,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    value: Option<Value>,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Operator {
    IsEmpty,
    IsNotEmpty,
    Equals,
    NotEquals,
    Contains,
    NotContains,
    LessThan,
    AtMost,
    GreaterThan,
    AtLeast,
    AnyOf,
    AllOf,
    NoneOf,
}

/// Order by one column. Saved views store the column key in camel case.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SortRule {
    #[serde(rename(serialize = "columnId"))]
    pub column_id: Uuid,
    direction: Direction,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Direction {
    Asc,
    Desc,
}

/// Why a rule does not fit the table, with the field of the rule to change.
#[derive(Clone, Copy, Debug)]
struct Misfit {
    field: &'static str,
    reason: &'static str,
}

type Checked<T> = std::result::Result<T, Misfit>;

impl FilterRule {
    /// Build the comparison for this column's type.
    fn check(&self, columns: &[DataTableColumn]) -> Checked<RowFilter> {
        use Operator::{
            AllOf, AnyOf, AtLeast, AtMost, Contains, Equals, GreaterThan, IsEmpty, IsNotEmpty,
            LessThan, NoneOf, NotContains, NotEquals,
        };

        let column = find(columns, self.column_id)?;
        let kind = column.r#type.as_str();
        let comparison = match self.operator {
            Equals | NotEquals => Some(Comparison::Equal),
            LessThan => Some(Comparison::Less),
            AtMost => Some(Comparison::AtMost),
            GreaterThan => Some(Comparison::Greater),
            AtLeast => Some(Comparison::AtLeast),
            _ => None,
        };
        let mut negated = matches!(self.operator, IsNotEmpty | NotEquals | NotContains | NoneOf);
        let test = match (kind, self.operator, comparison) {
            // A box without a value is an unchecked box, so it is never empty.
            ("checkbox", Equals, _) => {
                negated = !self.checked()?;
                CellTest::Checked
            }
            ("checkbox", ..) => return Err(unsupported()),
            (_, IsEmpty | IsNotEmpty, _) => {
                if self.value.is_some() {
                    return Err(misfit("value", "This operator takes no value."));
                }
                CellTest::Empty
            }
            ("text" | "url" | "email", Equals | NotEquals, _) => CellTest::TextIs(self.text()?),
            ("text" | "url" | "email", Contains | NotContains, _) => {
                CellTest::TextContains(self.text()?)
            }
            ("number", _, Some(comparison)) => CellTest::Number(comparison, self.number()?),
            ("date", _, Some(comparison)) => CellTest::Date(comparison, self.date()?),
            ("select" | "user", AnyOf | NoneOf, _) => CellTest::OneOf(self.options()?),
            ("multiselect", AnyOf | NoneOf, _) => CellTest::HasAny(self.options()?),
            ("multiselect", AllOf, _) => CellTest::HasAll(self.options()?),
            _ => return Err(unsupported()),
        };
        Ok(RowFilter {
            column: column.id,
            test,
            negated,
        })
    }

    fn text(&self) -> Checked<String> {
        self.value
            .as_ref()
            .and_then(short_text)
            .ok_or(misfit("value", "Supply 1 to 255 characters of text."))
    }

    fn number(&self) -> Checked<String> {
        match &self.value {
            Some(Value::Number(number)) if is_number(&number.to_string()) => Ok(number.to_string()),
            _ => Err(misfit("value", "Supply a number.")),
        }
    }

    fn date(&self) -> Checked<String> {
        self.value
            .as_ref()
            .and_then(Value::as_str)
            .filter(|text| text.len() == 10 && Date::from_str(text).is_ok())
            .map(str::to_owned)
            .ok_or(misfit("value", "Supply a date as YYYY-MM-DD."))
    }

    fn checked(&self) -> Checked<bool> {
        self.value
            .as_ref()
            .and_then(Value::as_bool)
            .ok_or(misfit("value", "Supply true or false."))
    }

    fn options(&self) -> Checked<Vec<String>> {
        self.value
            .as_ref()
            .and_then(Value::as_array)
            .filter(|options| (1..=MAX_OPTIONS).contains(&options.len()))
            .and_then(|options| options.iter().map(short_text).collect())
            .ok_or(misfit("value", "Supply a list of 1 to 50 options."))
    }
}

impl SortRule {
    fn check(&self, columns: &[DataTableColumn]) -> Checked<RowSort> {
        let column = find(columns, self.column_id)?;
        Ok(RowSort {
            column: column.id,
            kind: match column.r#type.as_str() {
                "number" => SortKind::Number,
                "date" => SortKind::Date,
                "checkbox" => SortKind::Checkbox,
                "multiselect" => SortKind::List,
                "attachment" => {
                    return Err(misfit("column_id", "Attachments have no order."));
                }
                _ => SortKind::Text,
            },
            descending: matches!(self.direction, Direction::Desc),
        })
    }
}

const fn misfit(field: &'static str, reason: &'static str) -> Misfit {
    Misfit { field, reason }
}

fn unsupported() -> Misfit {
    misfit(
        "operator",
        "This column type does not support the operator.",
    )
}

fn find(columns: &[DataTableColumn], id: Uuid) -> Checked<&DataTableColumn> {
    columns
        .iter()
        .find(|column| column.id == id)
        .ok_or(misfit("column_id", "Choose a column of this table."))
}

fn short_text(value: &Value) -> Option<String> {
    value
        .as_str()
        .filter(|text| !text.is_empty() && text.chars().count() <= MAX_TEXT && !text.contains('\0'))
        .map(str::to_owned)
}
