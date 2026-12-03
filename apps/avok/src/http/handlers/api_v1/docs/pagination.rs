//! Cursor handling for policy-filtered document lists and ranked search.

use std::collections::BTreeMap;

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use laravel::{http::Request, validation::InvalidInput};
use serde::{Deserialize, Serialize};

use crate::http::api_v1::{CursorMeta, CursorQuery};

/// Validated list options and area-specific query fields.
pub(super) struct Page {
    limit: usize,
    seek: Option<Cursor>,
    pub fields: BTreeMap<String, String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    id: String,
    previous: bool,
}

impl Page {
    /// Decode the opaque position and reject malformed keys before querying.
    pub fn from_request(request: &Request) -> laravel::Result<Self> {
        let mut fields =
            url::form_urlencoded::parse(request.uri().query().unwrap_or_default().as_bytes())
                .into_owned()
                .collect::<BTreeMap<_, _>>();
        let query = CursorQuery {
            cursor: fields.remove("cursor"),
            limit: fields
                .remove("limit")
                .map(|limit| limit.parse())
                .transpose()
                .map_err(|_| {
                    InvalidInput::new().with("limit", "Enter an integer from 1 to 100.")
                })?,
        };
        let limit = query.validated_limit()? as usize;
        let seek = query.cursor.as_deref().map(decode).transpose()?;
        Ok(Self {
            limit,
            seek,
            fields,
        })
    }

    /// Page an ID-ordered collection even if its anchor was removed or moved.
    pub fn ordered<T>(
        self,
        mut rows: Vec<T>,
        id: impl Fn(&T) -> &str,
    ) -> laravel::Result<(Vec<T>, CursorMeta)> {
        rows.sort_by(|left, right| id(left).cmp(id(right)));
        let position = self.seek.as_ref().map(|cursor| {
            rows.partition_point(|row| {
                id(row) < cursor.id.as_str() || (!cursor.previous && id(row) == cursor.id)
            })
        });
        self.window(rows, id, position)
    }

    /// Take one page in the domain's order. A deleted or reranked anchor
    /// invalidates that cursor without surfacing an inaccessible row.
    pub fn slice<T>(
        self,
        rows: Vec<T>,
        id: impl Fn(&T) -> &str,
    ) -> laravel::Result<(Vec<T>, CursorMeta)> {
        let position = if let Some(cursor) = &self.seek {
            let Some(index) = rows.iter().position(|row| id(row) == cursor.id) else {
                return Ok((
                    Vec::new(),
                    CursorMeta {
                        next_cursor: None,
                        prev_cursor: None,
                        has_more: false,
                    },
                ));
            };
            Some(index + usize::from(!cursor.previous))
        } else {
            None
        };
        self.window(rows, id, position)
    }

    fn window<T>(
        self,
        rows: Vec<T>,
        id: impl Fn(&T) -> &str,
        position: Option<usize>,
    ) -> laravel::Result<(Vec<T>, CursorMeta)> {
        let start = position.unwrap_or(0);
        let (start, end) = if self.seek.is_some_and(|cursor| cursor.previous) {
            (start.saturating_sub(self.limit), start)
        } else {
            (start, (start + self.limit).min(rows.len()))
        };

        let has_more = end < rows.len() && end > start;
        let data = rows
            .into_iter()
            .skip(start)
            .take(end - start)
            .collect::<Vec<_>>();
        let meta = CursorMeta {
            next_cursor: data
                .last()
                .filter(|_| has_more)
                .map(|row| encode(id(row), false))
                .transpose()?,
            prev_cursor: data
                .first()
                .filter(|_| start > 0)
                .map(|row| encode(id(row), true))
                .transpose()?,
            has_more,
        };
        Ok((data, meta))
    }
}

fn encode(id: &str, previous: bool) -> laravel::Result<String> {
    Ok(URL_SAFE_NO_PAD.encode(serde_json::to_vec(&Cursor {
        id: id.into(),
        previous,
    })?))
}

fn decode(cursor: &str) -> laravel::Result<Cursor> {
    let invalid = || InvalidInput::new().with("cursor", "Supply a cursor returned by this list.");
    let input = URL_SAFE_NO_PAD.decode(cursor).map_err(|_| invalid())?;
    let cursor: Cursor = serde_json::from_slice(&input).map_err(|_| invalid())?;
    if !(1..=255).contains(&cursor.id.chars().count()) {
        return Err(invalid().into());
    }
    Ok(cursor)
}
