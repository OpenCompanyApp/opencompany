//! Typed, nullable PostgreSQL keyset ordering shared by the tables and lists repositories.

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use laravel::{
    Result,
    db::{Condition, Direction, Expr, IntoExpr},
    validation::InvalidInput,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use super::workspace_scope::{ScopedModel, ScopedQuery};

pub(crate) fn invalid_cursor() -> laravel::Error {
    InvalidInput::new()
        .with("cursor", "The cursor is invalid.")
        .into()
}

/// Read the opaque text that [`encode_cursor`] produced.
pub(crate) fn decode_cursor<C: DeserializeOwned>(encoded: &str) -> Result<C> {
    let bytes = URL_SAFE_NO_PAD
        .decode(encoded)
        .map_err(|_| invalid_cursor())?;
    serde_json::from_slice(&bytes).map_err(|_| invalid_cursor())
}

pub(crate) fn encode_cursor(cursor: &impl Serialize) -> Result<String> {
    Ok(URL_SAFE_NO_PAD.encode(serde_json::to_vec(cursor)?))
}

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
            return Err(invalid_cursor());
        }
        Ok(self)
    }
}

impl<K: DeserializeOwned, I: DeserializeOwned> PageRequest<K, I> {
    /// Decode before accessing the parent so an invalid cursor has its own field error.
    pub(crate) fn parse(limit: u32, encoded: Option<&str>) -> Result<Self> {
        let cursor = encoded.map(decode_cursor).transpose()?;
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
            return Err(invalid_cursor());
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

/// One key of a total order. PostgreSQL puts NULL last in ascending order and
/// first in descending order, so any other place needs its own sort key.
#[derive(Clone)]
pub(crate) struct OrderKey {
    pub expr: Expr,
    pub descending: bool,
    pub nulls_last: bool,
}

impl OrderKey {
    /// Order by a column with PostgreSQL's own place for NULL.
    pub(crate) fn new(expr: Expr, descending: bool) -> Self {
        Self {
            expr,
            descending,
            nulls_last: !descending,
        }
    }

    /// The same key read from the end of the collection.
    fn reversed(self) -> Self {
        Self {
            descending: !self.descending,
            nulls_last: !self.nulls_last,
            ..self
        }
    }

    fn sort<M: ScopedModel>(self, query: ScopedQuery<M>) -> ScopedQuery<M> {
        let direction = |descending| {
            if descending {
                Direction::Desc
            } else {
                Direction::Asc
            }
        };
        let query = if self.nulls_last == self.descending {
            let empty = self.expr.clone().is_null().into_expr();
            query.order_by(empty.order(direction(!self.nulls_last)))
        } else {
            query
        };
        query.order_by(self.expr.order(direction(self.descending)))
    }

    /// Match what follows `value`, or equals it and passes the `rest` of the keys.
    fn after(self, value: Option<Expr>, rest: Condition) -> Condition {
        let key = self.expr;
        let Some(value) = value else {
            let same = key.clone().is_null() & rest;
            return if self.nulls_last {
                same
            } else {
                same | key.is_not_null()
            };
        };
        // The first comparison repeats what the second one implies, because
        // PostgreSQL can start an index scan only at a plain comparison.
        let (from, beyond) = if self.descending {
            (key.clone().le(value.clone()), key.clone().lt(value))
        } else {
            (key.clone().ge(value.clone()), key.clone().gt(value))
        };
        let next = from & (beyond | rest);
        if self.nulls_last {
            next | key.is_null()
        } else {
            next
        }
    }
}

/// The place of a cursor in a total order.
pub(crate) struct Position {
    /// One value for each key.
    pub values: Vec<Option<Expr>>,
    pub backward: bool,
}

/// Read one page of a total order, whose last key must be unique. `encode`
/// makes the cursor at a row, reading backward when its flag is set.
pub(crate) async fn read_page<M: ScopedModel>(
    mut query: ScopedQuery<M>,
    keys: Vec<OrderKey>,
    position: Option<Position>,
    limit: usize,
    encode: impl Fn(&M, bool) -> Result<String>,
) -> Result<Page<M>> {
    let has_cursor = position.is_some();
    let backward = position.as_ref().is_some_and(|position| position.backward);
    let keys: Vec<_> = keys
        .into_iter()
        .map(|key| if backward { key.reversed() } else { key })
        .collect();
    if let Some(position) = position {
        // Nothing follows a row that is equal in every key.
        let end = Condition::from(false.into_expr());
        query = query.filter(
            keys.iter()
                .cloned()
                .zip(position.values)
                .rev()
                .fold(end, |rest, (key, value)| key.after(value, rest)),
        );
    }
    for key in keys {
        query = key.sort(query);
    }
    let mut data = query.limit(limit as u64 + 1).get().await?;
    let more = data.len() > limit;
    data.truncate(limit);
    if backward {
        data.reverse();
    }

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

/// Apply a total order by the selected column and primary key.
pub(crate) async fn page_by<M, K, I>(
    query: ScopedQuery<M>,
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
    read_page(
        query,
        vec![
            OrderKey::new(key, descending),
            OrderKey::new(id, descending),
        ],
        request.cursor.map(|cursor| Position {
            values: vec![
                cursor.key.map(IntoExpr::into_expr),
                Some(cursor.id.into_expr()),
            ],
            backward: cursor.backward,
        }),
        request.limit,
        |row, backward| {
            let (key, id) = keys(row);
            encode_cursor(&Cursor { key, id, backward })
        },
    )
    .await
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
        let key = cursor.key.ok_or_else(invalid_cursor)?;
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
        encode_cursor(&Cursor {
            key: Some(key),
            id,
            backward,
        })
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
