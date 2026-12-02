//! Scoped storage for workspace administration. Identity retains token redemption
//! and the append-only audit writer.

pub mod grants;
pub mod ledger;
pub mod membership;
pub mod operations;
pub mod settings;

use laravel::{Result, db::Expr, validation::InvalidInput};
use serde::{Serialize, de::DeserializeOwned};

use super::{
    tables_lists_page::{Page, PageRequest, page_by},
    workspace_scope::{ScopedModel, ScopedQuery},
};

/// Page on a unique, non-null ordering column. The existing keyset helper
/// takes two keys for non-unique sorts, so the primary key remains a tie breaker.
async fn page<M, K>(
    query: ScopedQuery<M>,
    limit: u32,
    cursor: Option<&str>,
    ordering: Expr,
    descending: bool,
    key: impl Fn(&M) -> (K, M::Key),
) -> Result<Page<M>>
where
    M: ScopedModel,
    M::Key: Serialize + DeserializeOwned,
    K: Serialize + DeserializeOwned + laravel::db::IntoExpr + Clone,
{
    let request = PageRequest::parse_required(limit, cursor)?;
    page_by(
        query,
        request,
        ordering,
        M::META.key.expr(),
        descending,
        |row| {
            let (sort, id) = key(row);
            (Some(sort), id)
        },
    )
    .await
}

/// Report a field-specific contract error.
pub(crate) fn invalid(field: &str, message: &str) -> laravel::Error {
    InvalidInput::new().with(field, message).into()
}

/// Treat user-supplied LIKE metacharacters as literal text in PostgreSQL.
fn escape_like(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}
