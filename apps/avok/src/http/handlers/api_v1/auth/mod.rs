//! Browser sign-in, registration, password recovery and email verification.

pub(crate) mod device;

use axum::extract::Extension;
use laravel::{
    auth::Auth,
    container::Inject,
    hash::Password,
    http::{Json, Redirect, Request, StatusCode},
    rate_limit::{self, Limit},
    routing::Params,
    session::Session,
    time::ToSpan,
    validation::InvalidInput,
};
use serde::Deserialize;
use sha1::{Digest, Sha1};
use sha2::Sha256;
use subtle::ConstantTimeEq;

use super::identity::{self, Me};
use crate::{
    http::{
        api_v1::{ApiError, ErrorCode, ErrorEnvelope, problem},
        auth::browser::ClientIp,
        handlers::spa::Spa,
    },
    models::{global_tables, user::Account},
};

/// Initialize the framework session and issue its XSRF cookie in middleware.
pub(crate) async fn csrf() -> StatusCode {
    StatusCode::NO_CONTENT
}

/// Credentials for a single browser sign-in.
#[derive(Deserialize, laravel::validation::Validate)]
#[serde(deny_unknown_fields)]
pub(crate) struct LoginInput {
    email: String,
    password: Password,
    #[serde(default)]
    remember: bool,
}

/// Reserve each attempt before checking the hash. Absent and incorrect
/// credentials use the same response and the guard's dummy-hash timing path.
pub(crate) async fn login(
    auth: Auth<Account>,
    Extension(ip): Extension<ClientIp>,
    Json(input): Json<LoginInput>,
) -> laravel::Result<Json<Me>> {
    ensure_guest(&auth).await?;
    let email = identity::email(&input.email, false)?;
    if input.password.as_str().is_empty() {
        return Err(InvalidInput::new()
            .with("password", "Enter your password.")
            .into());
    }
    let key = format!(
        "identity:login:{}:{}",
        ip.0,
        hex::encode(Sha256::digest(email.to_lowercase()))
    );
    rate_limit::attempt(&key, Limit::per_minute(5)).await??;
    let Some(account) = auth.validate(email, &input.password).await? else {
        return Err(ApiError {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            body: ErrorEnvelope {
                errors: Some(
                    [(
                        "email".into(),
                        vec!["These credentials do not match our records.".into()],
                    )]
                    .into(),
                ),
                ..ErrorEnvelope::new(
                    ErrorCode::InvalidCredentials,
                    "These credentials do not match our records.",
                )
            },
        }
        .into_laravel_error());
    };
    rate_limit::clear(&key).await?;
    auth.login(&account).remember(input.remember).await?;
    Ok(Json(Me::for_account(account).await?))
}

/// Invalidate the current framework session and any remember credential.
pub(crate) async fn logout(auth: Auth<Account>) -> laravel::Result<StatusCode> {
    required_account(&auth).await?;
    auth.logout().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Initial account fields, shared with first-run setup.
#[derive(Deserialize, laravel::validation::Validate)]
#[serde(deny_unknown_fields)]
pub(crate) struct RegistrationInput {
    pub name: String,
    pub email: String,
    pub password: Password,
    pub password_confirmation: Password,
}

/// Sign in a newly created human only while direct registration is open.
pub(crate) async fn register(
    auth: Auth<Account>,
    request: Request,
) -> laravel::Result<(StatusCode, Json<Me>)> {
    ensure_guest(&auth).await?;
    if !global_tables::account_flags().await?.1 {
        return Err(registration_closed());
    }
    let input: RegistrationInput = request.json()?;
    let name = identity::name("name", &input.name, 255)?;
    let email = identity::email(&input.email, true)?;
    identity::new_password(&input.password, &input.password_confirmation)?;
    let hash = laravel::hash::make(&input.password).await?;
    let account = global_tables::register_account(name, email, hash.as_str())
        .await
        .map_err(account_email_error)?
        .ok_or_else(registration_closed)?;
    send_verification(&account).await?;
    auth.login(&account).await?;
    Ok((StatusCode::CREATED, Json(Me::for_account(account).await?)))
}

/// Normalize repeated email collisions to the contract's field error.
pub(crate) fn account_email_error(error: laravel::Error) -> laravel::Error {
    if global_tables::unique_violation(&error) {
        InvalidInput::new()
            .with("email", "This email address is already in use.")
            .into()
    } else {
        error
    }
}

/// Reject session replacement by inputs intended for guests.
pub(crate) async fn ensure_guest(auth: &Auth<Account>) -> laravel::Result<()> {
    if auth.user().await?.is_some() {
        return Err(laravel::abort(409));
    }
    Ok(())
}

/// Require a browser-authenticated human without the framework's web redirect.
pub(crate) async fn required_account(auth: &Auth<Account>) -> laravel::Result<Account> {
    auth.user().await?.ok_or_else(|| laravel::abort(401))
}

fn registration_closed() -> laravel::Error {
    problem(
        StatusCode::FORBIDDEN,
        ErrorCode::RegistrationClosed,
        "Registration is invite-only.",
    )
}

/// Input accepted by authenticated password confirmation.
#[derive(Deserialize, laravel::validation::Validate)]
#[serde(deny_unknown_fields)]
pub(crate) struct ConfirmInput {
    pub password: Password,
}

/// Recheck the current password and record the time in the browser session.
pub(crate) async fn confirm(
    auth: Auth<Account>,
    session: Session,
    Json(input): Json<ConfirmInput>,
) -> laravel::Result<StatusCode> {
    required_account(&auth).await?;
    verify_password(&auth, "password", &input.password).await?;
    session.put(
        "auth.password_confirmed_at",
        laravel::now().timestamp().as_second(),
    );
    Ok(StatusCode::NO_CONTENT)
}

/// Do not distinguish a missing password hash from a mismatched password.
pub(crate) async fn verify_password(
    auth: &Auth<Account>,
    field: &str,
    password: &Password,
) -> laravel::Result<()> {
    if password.as_str().is_empty() || !auth.check_password(password).await? {
        return Err(InvalidInput::new()
            .with(field, "The password is incorrect.")
            .into());
    }
    Ok(())
}

/// Send another verification mail only for a currently unverified address.
pub(crate) async fn verification_notice(auth: Auth<Account>) -> laravel::Result<StatusCode> {
    let account = required_account(&auth).await?;
    rate_limit::attempt(
        &format!("identity:verification:{}", account.id),
        Limit::per_minute(6),
    )
    .await??;
    send_verification(&account).await?;
    Ok(StatusCode::ACCEPTED)
}

/// Verify an authenticated, signed email link and redirect into the SPA.
pub(crate) async fn verify_email(
    Params((id, hash)): Params<(String, String)>,
    auth: Auth<Account>,
    spa: Inject<Spa>,
    request: Request,
) -> laravel::Result<Redirect> {
    let account = required_account(&auth).await?;
    let email = account
        .email
        .as_deref()
        .ok_or_else(|| laravel::abort(403))?;
    if !request.has_valid_signature()
        || account.id != id
        || !bool::from(hash.as_bytes().ct_eq(email_hash(email).as_bytes()))
        || !global_tables::verify_account(&id, email).await?
    {
        return Err(laravel::abort(403));
    }
    Ok(Redirect::to(format!(
        "{}/?verified=1",
        spa.base_path().trim_end_matches('/')
    )))
}

/// Dispatch the signed-link message through the configured sensitive mail transport.
pub(crate) async fn send_verification(account: &Account) -> laravel::Result<()> {
    let Some(email) = account
        .email
        .as_deref()
        .filter(|_| account.verified.is_none())
    else {
        return Ok(());
    };
    let hash = email_hash(email);
    let link =
        laravel::url::temporary_signed_route(verify_email, 60.minutes(), (&account.id, &hash))?;
    send_link(email, "Verify your email address", link).await
}

fn email_hash(email: &str) -> String {
    hex::encode(Sha1::digest(email.as_bytes()))
}

/// Format a mail message at one seam. The log driver receives a redacted
/// message so reset tokens and verification signatures cannot enter logs.
async fn send_link(email: &str, subject: &str, link: String) -> laravel::Result<()> {
    let body = if laravel::config().mail.default == "log" {
        "A one-time link was requested. Configure a delivery mailer to receive it.".into()
    } else {
        link
    };
    laravel::mail::send(
        laravel::mail::Message::new()
            .to(email)
            .subject(subject)
            .text(body),
    )
    .await?;
    Ok(())
}

/// Request a reset link for an email address.
#[derive(Deserialize, laravel::validation::Validate)]
#[serde(deny_unknown_fields)]
pub(crate) struct ForgotInput {
    email: String,
}

/// Valid email syntax always yields 202. The result does not disclose whether
/// an account exists, email delivery succeeded, or the cooldown was active.
pub(crate) async fn forgot(
    auth: Auth<Account>,
    spa: Inject<Spa>,
    Json(input): Json<ForgotInput>,
) -> laravel::Result<StatusCode> {
    ensure_guest(&auth).await?;
    let email = identity::email(&input.email, false)?;
    let _ = issue_reset(email, &spa).await;
    Ok(StatusCode::ACCEPTED)
}

/// Persist only the reset token's hash. Use the same bcrypt format as PHP's
/// broker so a reset link issued before cutover can still be consumed.
async fn issue_reset(email: &str, spa: &Spa) -> laravel::Result<()> {
    // Spend the same hash work on known and unknown accounts.
    let token = laravel_core::str::try_random(64)?;
    let hash = laravel::hash::make(&token).await?;
    let Some(account) = global_tables::account_by_email(email).await? else {
        return Ok(());
    };
    let Some(email) = account.email.as_deref() else {
        return Ok(());
    };
    if global_tables::save_reset_token(&account.id, email, hash.as_str()).await? {
        let path = format!(
            "{}/reset-password/{token}",
            spa.base_path().trim_end_matches('/')
        );
        let mut link = url::Url::parse(&laravel::url::to(&path))?;
        link.query_pairs_mut().append_pair("email", email);
        send_link(email, "Reset your password", link.into()).await?;
    }
    Ok(())
}

/// Token and replacement credentials for password recovery.
#[derive(Deserialize, laravel::validation::Validate)]
#[serde(deny_unknown_fields)]
pub(crate) struct ResetInput {
    token: String,
    email: String,
    password: Password,
    password_confirmation: Password,
}

/// Complete a password reset without identifying invalid/unknown accounts.
pub(crate) async fn reset(
    auth: Auth<Account>,
    Json(input): Json<ResetInput>,
) -> laravel::Result<StatusCode> {
    ensure_guest(&auth).await?;
    let email = identity::email(&input.email, false)?;
    let token = identity::name("token", &input.token, 255)?;
    identity::new_password(&input.password, &input.password_confirmation)?;
    let hash = laravel::hash::make(&input.password).await?;
    if !global_tables::reset_password(email, token, hash.as_str()).await? {
        return Err(InvalidInput::new()
            .with("token", "This password reset token is invalid.")
            .into());
    }
    Ok(StatusCode::NO_CONTENT)
}
