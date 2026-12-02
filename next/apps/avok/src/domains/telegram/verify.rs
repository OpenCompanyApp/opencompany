//! Select the connection solely from provider credentials, verify the original
//! update bytes, and persist the inbox before returning the Bot API response.

use axum::{
    body::{Body, to_bytes},
    extract::Request,
    response::Response,
};
use laravel::{container::Inject, http::StatusCode, time::Timestamp};
use opencompany_channels::{Adapter, Error, Webhook, telegram::SECRET_HEADER};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use super::{
    receipt,
    settings::{ChatAdapterSettings, StoredSettings, TelegramSettings},
};

/// Authenticate a provider webhook. Workspace identifiers in the body have no
/// effect on connection selection, including on malformed or duplicate events.
pub(crate) async fn webhook(
    config: Inject<TelegramSettings>,
    request: Request,
) -> laravel::Result<Response> {
    let header = request.headers().get_all(SECRET_HEADER);
    let mut values = header.iter();
    let presented = values
        .next()
        .filter(|value| !value.is_empty() && value.len() <= 256)
        .filter(|_| values.next().is_none())
        .ok_or_else(|| laravel::abort(401))?;
    let digest = Sha256::digest(presented.as_bytes());
    let mut matches = StoredSettings
        .candidates()
        .await?
        .into_iter()
        .filter_map(|row| {
            let matches = |secret: &str| {
                bool::from(
                    digest
                        .as_slice()
                        .ct_eq(Sha256::digest(secret.as_bytes()).as_slice()),
                )
            };
            let current = matches(&row.config.webhook_secret);
            let pending = row
                .config
                .pending_webhook_rotation
                .as_ref()
                .filter(|rotation| matches(&rotation.secret));
            let secret = if current {
                row.config.webhook_secret.clone()
            } else {
                pending?.secret.clone()
            };
            Some((row, secret))
        });
    let (row, secret) = matches
        .next()
        .filter(|_| matches.next().is_none())
        .ok_or_else(|| laravel::abort(401))?;
    let adapter = config
        .adapter_with_secret(&row, &secret)
        .map_err(|_| laravel::abort(401))?;
    let method = request.method().clone();
    let headers = request.headers().clone();
    let body = to_bytes(request.into_body(), 1024 * 1024)
        .await
        .map_err(|_| laravel::abort(413))?;
    let result = adapter
        .verify_and_parse(Webhook {
            method: &method,
            headers: &headers,
            body: &body,
            received_at: Timestamp::now().as_second(),
        })
        .await
        .map_err(|error| {
            laravel::abort(if error == Error::Unauthorized {
                401
            } else {
                400
            })
        })?;
    receipt::accept(&row, result.events, config.batch_seconds).await?;
    Ok(result.response.map(Body::from))
}

/// Keep old webhook registrations explicit and free of side effects.
pub(crate) async fn retired() -> laravel::http::Response {
    laravel::http::Response::new((
        StatusCode::GONE,
        "Legacy Telegram webhook retired; use /api/webhooks/chat/telegram.",
    ))
}
