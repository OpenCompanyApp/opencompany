//! Typed, nullable PostgreSQL keyset ordering shared by the tables and lists repositories.

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use laravel::{
    Result,
    db::{Expr, IntoExpr},
    validation::InvalidInput,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use super::workspace_scope::{ScopedModel, ScopedQuery};

/// Validated pagination request with the exact ordering types of this collection.
pub(crate) struct PageRequest<K, I> {
    limit: usize,
    cursor: Option<Cursor<K, I>>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Cursor<K, I> {
    key: Option<K>,
    id: I,
    backward: bool,
}

impl<K, I> PageRequest<K, I> {
    /// Apply collection-specific constraints after decoding the typed cursor.
    pub(crate) fn validate_keys(self, valid: impl FnOnce(Option<&K>, &I) -> bool) -> Result<Self> {
        if let Some(cursor) = &self.cursor
            && !valid(cursor.key.as_ref(), &cursor.id)
        {
            return Err(InvalidInput::new()
                .with("cursor", "The cursor is invalid.")
                .into());
        }
        Ok(self)
    }
}

impl<K: DeserializeOwned, I: DeserializeOwned> PageRequest<K, I> {
    /// Decode before accessing the parent so an invalid cursor has its own field error.
    pub(crate) fn parse(limit: u32, encoded: Option<&str>) -> Result<Self> {
        let invalid = || InvalidInput::new().with("cursor", "The cursor is invalid.");
        let cursor = encoded
            .map(|value| {
                let bytes = URL_SAFE_NO_PAD.decode(value).map_err(|_| invalid())?;
                serde_json::from_slice(&bytes).map_err(|_| invalid())
            })
            .transpose()?;
        Ok(Self {
            limit: limit as usize,
            cursor,
        })
    }

    /// Require a non-null cursor key for collections without nullable ordering.
    pub(crate) fn parse_required(limit: u32, encoded: Option<&str>) -> Result<Self> {
        let request = Self::parse(limit, encoded)?;
        request.check_cursor(|key, _| key.is_some())?;
        Ok(request)
    }

    /// Check the ordering values against the collection's ID and key constraints.
    pub(crate) fn check_cursor(&self, valid: impl Fn(&Option<K>, &I) -> bool) -> Result<()> {
        if self
            .cursor
            .as_ref()
            .is_some_and(|cursor| !valid(&cursor.key, &cursor.id))
        {
            return Err(InvalidInput::new()
                .with("cursor", "The cursor is invalid.")
                .into());
        }
        Ok(())
    }
}

/// One bounded repository page with backward navigation and a lookahead.
pub(crate) struct Page<T> {
    pub data: Vec<T>,
    pub next: Option<String>,
    pub previous: Option<String>,
}

/// Apply a total order by the selected column and primary key. PostgreSQL
/// orders NULL first in descending order and last in ascending order.
pub(crate) async fn page_by<M, K, I>(
    mut query: ScopedQuery<M>,
    request: PageRequest<K, I>,
    key: Expr,
    id: Expr,
    descending: bool,
    keys: impl Fn(&M) -> (Option<K>, I),
) -> Result<Page<M>>
where
    M: ScopedModel,
    K: Serialize + IntoExpr + Clone,
    I: Serialize + IntoExpr,
{
    let backward = request
        .cursor
        .as_ref()
        .is_some_and(|cursor| cursor.backward);
    let scan_descending = descending ^ backward;
    let order = |column: Expr| {
        if scan_descending {
            column.desc()
        } else {
            column.asc()
        }
    };
    let compare = |column: Expr, value: Expr| {
        if scan_descending {
            column.lt(value)
        } else {
            column.gt(value)
        }
    };

    let has_cursor = request.cursor.is_some();
    if let Some(cursor) = request.cursor {
        let tie = compare(id.clone(), cursor.id.into_expr());
        let next = match cursor.key {
            None if scan_descending => (key.clone().is_null() & tie) | key.clone().is_not_null(),
            None => key.clone().is_null() & tie,
            Some(value) => {
                let value = value.into_expr();
                let next = compare(key.clone(), value.clone()) | (key.clone().eq(value) & tie);
                if scan_descending {
                    next
                } else {
                    next | key.clone().is_null()
                }
            }
        };
        query = query.filter(next);
    }
    let mut data = query
        .order_by(order(key))
        .order_by(order(id))
        .limit(request.limit as u64 + 1)
        .get()
        .await?;
    let more = data.len() > request.limit;
    data.truncate(request.limit);
    if backward {
        data.reverse();
    }

    let encode = |row: &M, backward| -> Result<String> {
        let (key, id) = keys(row);
        let cursor = Cursor { key, id, backward };
        Ok(URL_SAFE_NO_PAD.encode(serde_json::to_vec(&cursor)?))
    };
    let next = data
        .last()
        .filter(|_| if backward { has_cursor } else { more })
        .map(|row| encode(row, false))
        .transpose()?;
    let previous = data
        .first()
        .filter(|_| if backward { more } else { has_cursor })
        .map(|row| encode(row, true))
        .transpose()?;
    Ok(Page {
        data,
        next,
        previous,
    })
}

/// Paginate directory projections after the existing facts loaders and access
/// checks have completed. Only these small reference collections use this path.
pub(crate) fn page_directory<T>(
    mut data: Vec<T>,
    request: PageRequest<String, String>,
    keys: impl Fn(&T) -> (String, String),
) -> Result<Page<T>> {
    data.sort_by_key(&keys);
    let backward = request
        .cursor
        .as_ref()
        .is_some_and(|cursor| cursor.backward);
    let has_cursor = request.cursor.is_some();
    if let Some(cursor) = request.cursor {
        let key = cursor
            .key
            .ok_or_else(|| InvalidInput::new().with("cursor", "The cursor is invalid."))?;
        let anchor = (key, cursor.id);
        data.retain(|row| {
            if backward {
                keys(row) < anchor
            } else {
                keys(row) > anchor
            }
        });
    }
    let more = data.len() > request.limit;
    if backward && more {
        data.drain(..data.len() - request.limit);
    } else {
        data.truncate(request.limit);
    }
    let encode = |row: &T, backward| -> Result<String> {
        let (key, id) = keys(row);
        Ok(URL_SAFE_NO_PAD.encode(serde_json::to_vec(&Cursor {
            key: Some(key),
            id,
            backward,
        })?))
    };
    let next = data
        .last()
        .filter(|_| if backward { has_cursor } else { more })
        .map(|row| encode(row, false))
        .transpose()?;
    let previous = data
        .first()
        .filter(|_| if backward { more } else { has_cursor })
        .map(|row| encode(row, true))
        .transpose()?;
    Ok(Page {
        data,
        next,
        previous,
    })
}
