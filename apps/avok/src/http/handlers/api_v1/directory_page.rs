//! HTTP adapter for the matching name and ID directory keysets.

use crate::{
    domains::chat::invalid,
    http::api_v1::{CursorMeta, CursorPage, CursorQuery},
    models::directory_page::DirectoryCursor,
};
use serde::Deserialize;

/// Accept a raw limit so malformed numbers also report the `limit` field.
#[derive(Deserialize)]
pub(crate) struct PageQuery {
    cursor: Option<String>,
    limit: Option<String>,
}

impl PageQuery {
    /// Decode both query parameters before calling a repository.
    pub fn validate(self) -> laravel::Result<(u32, Option<DirectoryCursor>)> {
        let limit = self
            .limit
            .as_deref()
            .map(str::parse)
            .transpose()
            .map_err(|_| invalid("limit", "Enter an integer from 1 to 100."))?;
        let query = CursorQuery {
            limit,
            cursor: self.cursor,
        };
        let limit = query.validated_limit()?;
        let cursor = query
            .cursor
            .as_deref()
            .map(|value| {
                DirectoryCursor::parse(value)
                    .ok_or_else(|| invalid("cursor", "The cursor does not match this list."))
            })
            .transpose()?;
        Ok((limit, cursor))
    }
}

/// Trim the lookahead row and expose cursors in canonical name and ID order.
pub(crate) fn page<T>(
    mut data: Vec<T>,
    cursor: Option<&DirectoryCursor>,
    limit: u32,
    key: impl Fn(&T) -> (&str, &str),
) -> laravel::Result<CursorPage<T>> {
    let extra = data.len() > limit as usize;
    data.truncate(limit as usize);
    let forward = cursor.is_none_or(|edge| edge.next);
    if !forward {
        data.reverse();
    }
    let next = if forward { extra } else { cursor.is_some() };
    let prev = if forward { cursor.is_some() } else { extra };
    let encode = |entry: &T, direction| {
        let (name, id) = key(entry);
        DirectoryCursor::encode(name, id, direction)
    };
    let next_cursor = data
        .last()
        .filter(|_| next)
        .map(|row| encode(row, true))
        .transpose()?;
    let prev_cursor = data
        .first()
        .filter(|_| prev)
        .map(|row| encode(row, false))
        .transpose()?;
    let has_more = next_cursor.is_some();
    Ok(CursorPage {
        data,
        meta: CursorMeta {
            next_cursor,
            prev_cursor,
            has_more,
        },
    })
}
