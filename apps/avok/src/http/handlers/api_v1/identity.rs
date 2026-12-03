//! Input checks and resources shared by the human identity operations.

use laravel::{hash::Password, validation::InvalidInput};
use serde::Serialize;

use crate::models::{
    accounts::{Account, User},
    global_tables::{self, Membership, WorkspaceSummary},
};

/// A current identity and all memberships visible to that identity.
#[derive(Serialize)]
pub(crate) struct Me {
    user: User,
    memberships: Vec<Membership>,
}

impl Me {
    /// Build the wire response without selecting a session workspace.
    pub(crate) async fn for_account(account: Account) -> laravel::Result<Self> {
        let memberships = global_tables::memberships(&account.id).await?;
        Ok(Self {
            user: account.into(),
            memberships,
        })
    }
    /// Limit a token's account projection to its one workspace context.
    pub(crate) fn restrict_workspace(&mut self, workspace: laravel::str::Uuid) {
        let id = workspace.to_string();
        self.memberships.retain(|member| member.workspace.id == id);
    }
}

/// A successful transition into a particular workspace.
#[derive(Serialize)]
pub(crate) struct WorkspaceEntry {
    pub me: Me,
    pub workspace: WorkspaceSummary,
}

/// Validate human-facing names and labels by character count after trimming.
pub(crate) fn name<'a>(field: &str, value: &'a str, max: usize) -> laravel::Result<&'a str> {
    let value = value.trim();
    if !(1..=max).contains(&value.chars().count()) {
        return Err(InvalidInput::new()
            .with(field, format!("Enter between 1 and {max} characters."))
            .into());
    }
    Ok(value)
}

/// Validate email syntax and optionally enforce the account registration convention.
pub(crate) fn email(value: &str, require_lowercase: bool) -> laravel::Result<&str> {
    let value = value.trim();
    if value.chars().count() > 255
        || !email_address::EmailAddress::is_valid(value)
        || (require_lowercase && value != value.to_lowercase())
    {
        return Err(InvalidInput::new()
            .with("email", "Enter a valid email address.")
            .into());
    }
    Ok(value)
}

/// Refuse passwords bcrypt would truncate, and validate confirmation before hashing.
pub(crate) fn new_password(password: &Password, confirmation: &Password) -> laravel::Result<()> {
    let value = password.as_str();
    if value.chars().count() < 8
        || value.len() > laravel::hash::MAX_PASSWORD_BYTES
        || value.contains('\0')
    {
        return Err(InvalidInput::new()
            .with(
                "password",
                "Use at least eight characters and at most 72 bytes.",
            )
            .into());
    }
    if value != confirmation.as_str() {
        return Err(InvalidInput::new()
            .with("password", "The password confirmation does not match.")
            .into());
    }
    Ok(())
}
