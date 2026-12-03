//! Keyset pagination for computed or filtered calendar and Files snapshots.

use crate::http::api_v1::{CursorMeta, CursorPage, CursorQuery};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursor<K> {
    key: K,
    backward: bool,
}

/// Page by a unique typed ordering key. Both directions use the same order.
pub(super) fn page<T, K>(
    mut items: Vec<T>,
    query: &CursorQuery,
    key: impl Fn(&T) -> K,
    valid: impl Fn(&K) -> bool,
) -> laravel::Result<CursorPage<T>>
where
    K: Ord + Serialize + serde::de::DeserializeOwned,
{
    let limit = query.validated_limit()? as usize;
    let cursor = query
        .cursor
        .as_deref()
        .map(|value| {
            URL_SAFE_NO_PAD
                .decode(value)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Cursor<K>>(&bytes).ok())
                .filter(|cursor| valid(&cursor.key))
                .ok_or_else(|| super::invalid("cursor", "The cursor does not match this list."))
        })
        .transpose()?;
    items.sort_unstable_by_key(&key);
    let (start, end) = match cursor {
        Some(Cursor {
            key: edge,
            backward: true,
        }) => {
            let end = items.partition_point(|item| key(item) < edge);
            (end.saturating_sub(limit), end)
        }
        Some(Cursor {
            key: edge,
            backward: false,
        }) => {
            let start = items.partition_point(|item| key(item) <= edge);
            (start, (start + limit).min(items.len()))
        }
        None => (0, limit.min(items.len())),
    };
    let encode = |item: &T, backward| -> laravel::Result<String> {
        Ok(URL_SAFE_NO_PAD.encode(serde_json::to_vec(&Cursor {
            key: key(item),
            backward,
        })?))
    };
    let has_more = end < items.len();
    let next_cursor = (has_more && end > start)
        .then(|| encode(&items[end - 1], false))
        .transpose()?;
    let prev_cursor = (start > 0 && end > start)
        .then(|| encode(&items[start], true))
        .transpose()?;
    Ok(CursorPage {
        data: items.drain(start..end).collect(),
        meta: CursorMeta {
            next_cursor,
            prev_cursor,
            has_more,
        },
    })
}
