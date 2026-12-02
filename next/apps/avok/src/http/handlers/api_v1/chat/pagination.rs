//! Strict cursor validation for chat lists with scoped, deterministic order.

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use laravel::{
    pagination::CursorPaginator,
    str::Uuid,
    time::{Timestamp, civil::DateTime, tz::Offset},
};
use serde_json::{Value, json};

use crate::http::api_v1::CursorMeta;

use super::invalid;

/// Check Laravel's native history cursor before it reaches the query builder.
/// The builder otherwise silently treats an invalid token as the first page.
pub(crate) fn validate_history_cursor(encoded: Option<&str>) -> laravel::Result<()> {
    validate_timestamp_cursor(encoded, "messages", false)
}

/// Check an ordered runtime or message cursor, including its native ID type.
pub(crate) fn validate_timestamp_cursor(
    encoded: Option<&str>,
    table: &str,
    uuid_key: bool,
) -> laravel::Result<()> {
    validate_time_key_cursor(encoded, table, "created_at", uuid_key)
}

/// Validate an ordered timestamp field and its unique ID tiebreaker.
pub(crate) fn validate_time_key_cursor(
    encoded: Option<&str>,
    table: &str,
    time_key: &str,
    uuid_key: bool,
) -> laravel::Result<()> {
    let Some(encoded) = encoded else {
        return Ok(());
    };
    let value = decode(encoded)?;
    let timestamp = value
        .get(format!("{table}.{time_key}"))
        .and_then(Value::as_object);
    let id_key = format!("{table}.id");
    let valid_time = timestamp.is_some_and(|time| {
        time.len() == 1
            && (time
                .get("datetime")
                .and_then(Value::as_str)
                .and_then(|value| value.parse::<DateTime>().ok())
                .is_some_and(|value| value.year() > 0)
                || time
                    .get("timestamp")
                    .and_then(Value::as_str)
                    .and_then(|value| value.parse::<Timestamp>().ok())
                    .is_some_and(|value| Offset::UTC.to_datetime(value).year() > 0))
    });
    let valid_key = if uuid_key {
        value
            .get(&id_key)
            .and_then(|value| value.get("uuid"))
            .and_then(Value::as_str)
            .is_some_and(|id| Uuid::parse_str(id).is_ok())
    } else {
        key(&value, &id_key).is_some()
    };
    if value.as_object().is_some_and(|object| object.len() == 3)
        && valid_time
        && valid_key
        && direction(&value).is_some()
    {
        return Ok(());
    }
    Err(cursor_error())
}

/// Paginate an already-filtered snapshot by ID. The first and last keys
/// remain meaningful after a participant or conversation disappears.
pub(crate) fn page_by_id<T>(
    mut items: Vec<T>,
    id: impl Fn(&T) -> &str,
    limit: usize,
    cursor: Option<&str>,
) -> laravel::Result<(Vec<T>, CursorMeta)> {
    items.sort_unstable_by(|a, b| id(a).cmp(id(b)));
    let (start, end) = if let Some(cursor) = cursor {
        let value = decode(cursor)?;
        let edge = key(&value, "id").ok_or_else(cursor_error)?;
        let next = direction(&value).ok_or_else(cursor_error)?;
        if value.as_object().is_none_or(|object| object.len() != 2) {
            return Err(cursor_error());
        }
        if next {
            let start = items.partition_point(|item| id(item) <= edge);
            (start, (start + limit).min(items.len()))
        } else {
            let end = items.partition_point(|item| id(item) < edge);
            (end.saturating_sub(limit), end)
        }
    } else {
        (0, limit.min(items.len()))
    };

    let has_more = end < items.len();
    let next_cursor = if has_more && start < end {
        Some(encode(id(&items[end - 1]), true))
    } else {
        None
    };
    let prev_cursor = if start > 0 && start < end {
        Some(encode(id(&items[start]), false))
    } else {
        None
    };
    Ok((
        items.drain(start..end).collect(),
        CursorMeta {
            next_cursor,
            prev_cursor,
            has_more,
        },
    ))
}

/// Expose only the API v1 cursor metadata from the framework paginator.
pub(crate) fn metadata<T>(page: &CursorPaginator<T>) -> CursorMeta {
    CursorMeta {
        next_cursor: page.next_cursor(),
        prev_cursor: page.previous_cursor(),
        has_more: page.has_more_pages(),
    }
}

fn decode(encoded: &str) -> laravel::Result<Value> {
    URL_SAFE_NO_PAD
        .decode(encoded)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .ok_or_else(cursor_error)
}

fn encode(id: &str, next: bool) -> String {
    URL_SAFE_NO_PAD.encode(json!({"id": id, "_pointsToNextItems": next}).to_string())
}

fn key<'a>(value: &'a Value, name: &str) -> Option<&'a str> {
    value
        .get(name)?
        .as_str()
        .filter(|id| !id.is_empty() && id.chars().count() <= 255 && !id.contains('\0'))
}

fn direction(value: &Value) -> Option<bool> {
    value.get("_pointsToNextItems")?.as_bool()
}

fn cursor_error() -> laravel::Error {
    invalid("cursor", "The cursor does not match this list.")
}
