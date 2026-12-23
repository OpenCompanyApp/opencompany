//! Device sign-in: the operations of the waiting device and of the person who answers it.

use laravel::{
    container::Inject,
    http::{IntoResponse, Json, Request, Response, StatusCode},
    rate_limit::{self, Limit},
    validation::InvalidInput,
};
use serde::Deserialize;
use serde_json::json;

use crate::http::{
    api_v1::{ErrorCode, problem},
    auth::{
        AuthorizedWorkspace, Principal,
        device::{Answer, DeviceAuthorization, DevicePoll, PendingDevice, TOKEN_LIFETIME_SECONDS},
        tokens::personal_scope,
    },
    handlers::{api_v1::identity, spa::Spa},
};

/// Keep responses that carry a code or a token out of every cache.
const NO_STORE: [(&str, &str); 1] = [("cache-control", "no-store")];

/// How a device introduces itself, and the access it asks for.
#[derive(Deserialize, laravel::validation::Validate)]
#[serde(deny_unknown_fields)]
pub(crate) struct StartInput {
    device_name: String,
    scopes: Vec<String>,
}

/// Start a sign-in for a device that has no credential yet.
pub(crate) async fn start(
    spa: Inject<Spa>,
    Json(input): Json<StartInput>,
) -> laravel::Result<Response> {
    let name = identity::name("device_name", &input.device_name, 100)?;
    if name.chars().any(unsafe_in_name) {
        return Err(InvalidInput::new()
            .with("device_name", "Use a name without control characters.")
            .into());
    }
    let mut scopes = input.scopes;
    let requested = scopes.len();
    scopes.sort();
    scopes.dedup();
    if scopes.is_empty()
        || scopes.len() != requested
        || scopes.iter().any(|scope| personal_scope(scope).is_none())
    {
        return Err(InvalidInput::new()
            .with("scopes", "Supply one or more distinct, known scopes.")
            .into());
    }
    let grant = DeviceAuthorization::begin(name, &scopes).await?;
    // The page accepts an answer on the configured address only, so the link uses
    // that one and not the address of this request.
    let page = format!(
        "{}{}/device",
        laravel::config().app.url.trim_end_matches('/'),
        spa.base_path().trim_end_matches('/')
    );
    // A browser never sends the part after "#", so the filled-in code stays out
    // of the access logs between the person and the server.
    let filled_in = format!("{page}#{}", grant.user_code);
    Ok((
        StatusCode::CREATED,
        NO_STORE,
        Json(json!({
            "device_code": grant.device_code,
            "user_code": grant.user_code,
            "verification_uri": page,
            "verification_uri_complete": filled_in,
            "expires_in": grant.expires_in,
            "interval": grant.interval,
        })),
    )
        .into_response())
}

/// A device name reaches the approval page and the audit log. Refuse the
/// characters that could hide or reorder the text around it.
fn unsafe_in_name(letter: char) -> bool {
    letter.is_control()
        || matches!(letter, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// The secret half of a sign-in, known to the device only.
#[derive(Deserialize, laravel::validation::Validate)]
#[serde(deny_unknown_fields)]
pub(crate) struct DeviceCodeInput {
    device_code: String,
}

/// Tell the device how its sign-in stands, or hand over its token once. The
/// RFC 8628 errors keep their status of 400 and travel in the API's envelope.
pub(crate) async fn token(Json(input): Json<DeviceCodeInput>) -> laravel::Result<Response> {
    let code = identity::name("device_code", &input.device_code, 255)?;
    let (code, message) = match DeviceAuthorization::poll(code).await? {
        DevicePoll::Issued(issued) => {
            return Ok((
                NO_STORE,
                Json(json!({
                    "access_token": issued.token.secret,
                    "token_type": "Bearer",
                    "expires_in": TOKEN_LIFETIME_SECONDS,
                    "scopes": issued.token.metadata.scopes,
                    "workspace": issued.workspace,
                })),
            )
                .into_response());
        }
        DevicePoll::Pending => (
            ErrorCode::AuthorizationPending,
            "The person has not answered yet.",
        ),
        DevicePoll::SlowDown => (
            ErrorCode::SlowDown,
            "Wait 5 seconds longer between requests.",
        ),
        DevicePoll::Denied => (ErrorCode::AccessDenied, "The sign-in was refused."),
        DevicePoll::Expired => (
            ErrorCode::ExpiredToken,
            "This code is not valid or has expired. Start again.",
        ),
    };
    Err(problem(StatusCode::BAD_REQUEST, code, message))
}

/// The short code a person reads from their device.
#[derive(Deserialize, laravel::validation::Validate)]
#[serde(deny_unknown_fields)]
struct UserCodeInput {
    user_code: String,
}

/// Count one attempt at a code, then read it from the body. All three
/// operations on a user code share the counters, so guessing with one of them
/// uses up the others too.
async fn user_code(principal: &Principal, request: &Request) -> laravel::Result<String> {
    let person = format!("identity:device-code:person:{}", principal.id());
    let network = format!("identity:device-code:network:{}", request.ip_network());
    rate_limit::attempt(&person, Limit::per_minute(10)).await??;
    rate_limit::attempt(&network, Limit::per_minute(30)).await??;
    let input: UserCodeInput = request.json()?;
    Ok(identity::name("user_code", &input.user_code, 64)?.to_owned())
}

/// Show the signed-in person what a code asks for, before they answer.
pub(crate) async fn look_up(
    principal: Principal,
    request: Request,
) -> laravel::Result<Json<PendingDevice>> {
    let code = user_code(&principal, &request).await?;
    DeviceAuthorization::pending(&principal, &code)
        .await?
        .map(Json)
        .ok_or_else(|| laravel::abort(404))
}

/// Let the device act as this person in the workspace of the path.
pub(crate) async fn approve(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    request: Request,
) -> laravel::Result<StatusCode> {
    answer(workspace, principal, request, Answer::Approve).await
}

/// Refuse the device. The workspace of the path records the denial.
pub(crate) async fn deny(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    request: Request,
) -> laravel::Result<StatusCode> {
    answer(workspace, principal, request, Answer::Deny).await
}

async fn answer(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    request: Request,
    answer: Answer,
) -> laravel::Result<StatusCode> {
    let code = user_code(&principal, &request).await?;
    if DeviceAuthorization::answer(&principal, &workspace, &code, answer).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(laravel::abort(404))
    }
}
