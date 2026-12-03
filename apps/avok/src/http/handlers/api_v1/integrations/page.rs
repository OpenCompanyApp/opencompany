//! Stable cursors over bounded catalog and workspace settings collections.

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use laravel::http::Request;
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::{
    domains::integrations::invalid,
    http::api_v1::{CursorMeta, CursorPage, CursorQuery},
};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Seek<K> {
    key: K,
    previous: bool,
}

/// Page using the supplied unique sort key and preserve position after deletion.
pub(super) fn page<T, K: Ord + Serialize + DeserializeOwned>(
    request: &Request,
    mut rows: Vec<T>,
    key: impl Fn(&T) -> K,
    valid: impl Fn(&K) -> bool,
) -> laravel::Result<CursorPage<T>> {
    let query = request.uri().query().unwrap_or_default();
    let mut options = CursorQuery {
        cursor: None,
        limit: None,
    };
    for (field, value) in url::form_urlencoded::parse(query.as_bytes()) {
        match field.as_ref() {
            "limit" => {
                options.limit = Some(
                    value
                        .parse()
                        .map_err(|_| invalid("limit", "Enter an integer from 1 to 100."))?,
                )
            }
            "cursor" => options.cursor = Some(value.into_owned()),
            _ => {}
        }
    }
    let limit = options.validated_limit()? as usize;
    let seek = options
        .cursor
        .map(|cursor| {
            URL_SAFE_NO_PAD
                .decode(cursor)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Seek<K>>(&bytes).ok())
                .filter(|seek| valid(&seek.key))
                .ok_or_else(|| invalid("cursor", "Supply a cursor returned by this list."))
        })
        .transpose()?;
    rows.sort_by_key(&key);
    let mut start = 0;
    let mut end = limit.min(rows.len());
    if let Some(seek) = seek {
        let position = rows
            .partition_point(|row| key(row) < seek.key || (!seek.previous && key(row) == seek.key));
        (start, end) = if seek.previous {
            (position.saturating_sub(limit), position)
        } else {
            (position, (position + limit).min(rows.len()))
        };
    }
    let encode = |row: &T, previous| -> laravel::Result<String> {
        Ok(URL_SAFE_NO_PAD.encode(serde_json::to_vec(&Seek {
            key: key(row),
            previous,
        })?))
    };
    let has_more = end < rows.len() && start < end;
    let data = rows
        .into_iter()
        .skip(start)
        .take(end - start)
        .collect::<Vec<_>>();
    Ok(CursorPage {
        meta: CursorMeta {
            next_cursor: data
                .last()
                .filter(|_| has_more)
                .map(|row| encode(row, false))
                .transpose()?,
            prev_cursor: data
                .first()
                .filter(|_| start > 0)
                .map(|row| encode(row, true))
                .transpose()?,
            has_more,
        },
        data,
    })
}
