//! Human account projection and Laravel web-guard integration.

use laravel::{
    auth::{Authenticatable, UserProvider},
    hash::PasswordHash,
};
use serde::Serialize;

use super::global_tables;

/// Installation-wide human account with credentials kept out of its wire projection.
#[derive(Clone, laravel::db::FromRow)]
pub(crate) struct Account {
    pub id: String,
    pub name: String,
    pub email: Option<String>,
    pub avatar: Option<String>,
    pub verified: Option<String>,
    pub created: String,
    password: Option<PasswordHash>,
    remember_token: Option<String>,
}

/// Public fields for the v1 User schema. Account hashes never enter this type.
#[derive(Serialize)]
pub(crate) struct User {
    pub id: String,
    #[serde(rename = "type")]
    kind: &'static str,
    name: String,
    email: Option<String>,
    avatar_url: Option<String>,
    email_verified_at: Option<String>,
    created_at: String,
}

impl From<Account> for User {
    fn from(account: Account) -> Self {
        Self {
            id: account.id,
            kind: "human",
            name: account.name,
            email: account.email,
            avatar_url: account.avatar,
            email_verified_at: account.verified,
            created_at: account.created,
        }
    }
}

impl Authenticatable for Account {
    type Id = String;

    fn auth_id(&self) -> String {
        self.id.clone()
    }

    fn auth_password(&self) -> Option<&PasswordHash> {
        self.password.as_ref()
    }

    fn remember_token(&self) -> Option<&str> {
        self.remember_token.as_deref()
    }
}

/// The web guard rechecks that each session or remember cookie belongs to a
/// current human account. Service and agent rows cannot sign in.
pub(crate) struct Accounts;

impl UserProvider for Accounts {
    type User = Account;

    async fn find(&self, id: &String) -> laravel::Result<Option<Account>> {
        global_tables::account(id).await
    }

    async fn find_for_login(&self, login: &str) -> laravel::Result<Option<Account>> {
        global_tables::account_by_email(login).await
    }

    async fn update_password(
        &self,
        account: &Account,
        password: &PasswordHash,
    ) -> laravel::Result<()> {
        global_tables::set_password(&account.id, password.as_str()).await
    }

    async fn update_remember_token(&self, account: &Account, token: &str) -> laravel::Result<()> {
        global_tables::set_remember_token(&account.id, token).await
    }
}
