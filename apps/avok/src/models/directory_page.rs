//! Name and ID keysets for the two workspace directory lists.

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};

/// A strict, directional cursor. The ID resolves ties between duplicate names.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DirectoryCursor {
    pub name: String,
    pub id: String,
    #[serde(rename = "_pointsToNextItems")]
    pub next: bool,
}

impl DirectoryCursor {
    /// Validate both sort keys before they can be bound to a directory query.
    pub fn parse(cursor: &str) -> Option<Self> {
        let bytes = URL_SAFE_NO_PAD.decode(cursor).ok()?;
        let cursor: Self = serde_json::from_slice(&bytes).ok()?;
        (cursor.name.chars().count() <= 255
            && !cursor.name.contains('\0')
            && crate::domains::chat::valid_id(&cursor.id))
        .then_some(cursor)
    }

    /// Encode a boundary with the same keys understood by the PHP paginator.
    pub fn encode(name: &str, id: &str, next: bool) -> laravel::Result<String> {
        let cursor = Self {
            name: name.into(),
            id: id.into(),
            next,
        };
        Ok(URL_SAFE_NO_PAD.encode(serde_json::to_vec(&cursor)?))
    }
}
