//! Versioned tables and lists HTTP adapters.

use std::{
    collections::{BTreeMap, BTreeSet},
    str::FromStr,
};

use laravel::{
    Result,
    http::{Json, Request, StatusCode},
    routing::Params,
    str::Uuid,
};
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::{
    domains::tables_lists::invalid,
    http::api_v1::{CursorMeta, CursorPage, CursorQuery},
    models::tables_lists_page::{Page, PageRequest},
};

pub(crate) mod lists;
use super::replay;
pub(crate) mod tables;
pub(crate) mod transfer;

type Path = Params<BTreeMap<String, String>>;
type Body = (StatusCode, Json<Value>);

fn response(value: Value) -> Body {
    (StatusCode::OK, Json(value))
}

fn created(value: Value) -> Body {
    (StatusCode::CREATED, Json(value))
}

fn key<'a>(path: &'a Path, name: &str) -> Result<&'a str> {
    path.0
        .get(name)
        .map(String::as_str)
        .filter(|value| !value.is_empty() && value.len() <= 255 && !value.contains('\0'))
        .ok_or_else(|| laravel::abort(404))
}

fn uuid(path: &Path, name: &str) -> Result<Uuid> {
    let id = key(path, name)?;
    if id.len() != 36 {
        return Err(laravel::abort(404));
    }
    Uuid::parse_str(id).map_err(|_| laravel::abort(404))
}

fn query_fields(request: &Request) -> BTreeMap<String, String> {
    url::form_urlencoded::parse(request.uri().query().unwrap_or_default().as_bytes())
        .into_owned()
        .collect()
}

fn page_params(query: &BTreeMap<String, String>) -> Result<CursorQuery> {
    Ok(CursorQuery {
        cursor: query.get("cursor").cloned(),
        limit: query
            .get("limit")
            .map(|value| {
                value
                    .parse()
                    .map_err(|_| invalid("limit", "Enter an integer from 1 to 100."))
            })
            .transpose()?,
    })
}

fn parse_page<K: DeserializeOwned, I: DeserializeOwned>(
    query: &BTreeMap<String, String>,
) -> Result<PageRequest<K, I>> {
    let params = page_params(query)?;
    PageRequest::parse(params.validated_limit()?, params.cursor.as_deref())
}

fn json_page<T>(page: Page<T>, map: impl FnMut(T) -> Value) -> Json<CursorPage<Value>> {
    Json(CursorPage {
        data: page.data.into_iter().map(map).collect(),
        meta: CursorMeta {
            has_more: page.next.is_some(),
            next_cursor: page.next,
            prev_cursor: page.previous,
        },
    })
}

fn choice<'a>(field: &str, value: &'a str, choices: &[&str]) -> Result<&'a str> {
    if choices.contains(&value) {
        Ok(value)
    } else {
        Err(invalid(field, "Choose a supported value."))
    }
}

fn bounded(field: &str, value: &str, max: usize) -> Result<String> {
    if !value.trim().is_empty() && value.chars().count() <= max && !value.contains('\0') {
        Ok(value.to_owned())
    } else {
        Err(invalid(
            field,
            "Enter nonempty text within the field length limit.",
        ))
    }
}

/// Validate only declared fields. Nullable patches preserve the distinction
/// between a missing key and one explicitly cleared by the caller.
struct Input {
    value: Value,
    path: String,
}

impl Input {
    fn request(request: &Request) -> Result<Self> {
        Self::object(request.json()?, "")
    }

    fn object(value: Value, field: &str) -> Result<Self> {
        match value {
            Value::Object(_) => Ok(Self {
                value,
                path: field.into(),
            }),
            // PHP decodes an empty object and array to the same input.
            Value::Array(values) if values.is_empty() && !field.is_empty() => Ok(Self {
                value: Value::Object(Default::default()),
                path: field.into(),
            }),
            _ => Err(invalid(
                if field.is_empty() { "body" } else { field },
                "Enter a JSON object.",
            )),
        }
    }

    fn payload(&self) -> &Value {
        &self.value
    }

    fn field(&self, field: &str) -> String {
        if self.path.is_empty() {
            field.into()
        } else {
            format!("{}.{field}", self.path)
        }
    }

    fn error(&self, field: &str, message: &str) -> laravel::Error {
        invalid(&self.field(field), message)
    }

    fn text(&self, field: &str, required: bool, max: usize) -> Result<Option<String>> {
        match self.value.get(field) {
            Some(Value::String(value)) => bounded(&self.field(field), value, max).map(Some),
            None if !required => Ok(None),
            _ => Err(self.error(field, "Enter nonempty text.")),
        }
    }

    fn nullable_text(&self, field: &str, max: usize) -> Result<Option<Option<String>>> {
        match self.value.get(field) {
            Some(Value::String(value)) if value.chars().count() <= max && !value.contains('\0') => {
                Ok(Some(Some(value.clone())))
            }
            Some(Value::Null) => Ok(Some(None)),
            None => Ok(None),
            _ => Err(self.error(field, "Enter text within the field length limit or null.")),
        }
    }

    fn nullable_value<T: DeserializeOwned>(&self, field: &str) -> Result<Option<Option<T>>> {
        self.value
            .get(field)
            .map(|value| {
                serde_json::from_value::<Option<T>>(value.clone())
                    .map_err(|_| self.error(field, "The field has an invalid value."))
            })
            .transpose()
    }

    fn optional<T: DeserializeOwned>(&self, field: &str) -> Result<Option<T>> {
        self.value
            .get(field)
            .map(|value| {
                serde_json::from_value(value.clone())
                    .map_err(|_| self.error(field, "The field has an invalid value."))
            })
            .transpose()
    }

    fn array(&self, field: &str, required: bool, min: usize, max: usize) -> Result<Vec<Value>> {
        match self.value.get(field) {
            Some(Value::Array(values)) if (min..=max).contains(&values.len()) => Ok(values.clone()),
            None if !required => Ok(Vec::new()),
            _ => Err(self.error(field, "Enter an array within the item limit.")),
        }
    }

    fn position(&self, field: &str) -> Result<Option<i32>> {
        match self.optional::<i32>(field)? {
            Some(value) if value < 0 => Err(self.error(field, "Enter a nonnegative position.")),
            value => Ok(value),
        }
    }

    fn positions<I: FromStr + Ord + Clone>(&self, item_status: bool) -> Result<Vec<Position<I>>> {
        let mut seen = BTreeSet::new();
        self.array("positions", true, 1, 100)?
            .into_iter()
            .enumerate()
            .map(|(index, value)| {
                let item = Self::object(value, &format!("positions.{index}"))?;
                let id = item
                    .text("id", true, 255)?
                    .and_then(|id| id.parse::<I>().ok())
                    .ok_or_else(|| item.error("id", "Enter a valid ID."))?;
                if !seen.insert(id.clone()) {
                    return Err(item.error("id", "Use each ID only once."));
                }
                let position = item
                    .position("position")?
                    .ok_or_else(|| item.error("position", "Enter a position."))?;
                let status = if item_status {
                    item.text("status", false, 50)?
                } else {
                    None
                };
                Ok(Position {
                    id,
                    position,
                    status,
                })
            })
            .collect()
    }
}

struct Position<I> {
    id: I,
    position: i32,
    status: Option<String>,
}

fn timestamp(value: Option<laravel::time::civil::DateTime>) -> Option<String> {
    value.map(|time| format!("{time}Z"))
}
