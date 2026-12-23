//! Shared API v1 wire types and the Laravel error adapter.

use std::{collections::BTreeMap, fmt};

use laravel::{
    errors::Errors,
    http::{IntoResponse, Json, Request, Response, StatusCode, header},
    routing::RouteHandler,
    time::{Timestamp, ToSpan},
    url::RouteParams,
    validation::InvalidInput,
};
use serde::{Deserialize, Serialize};

/// IDs always serialize as JSON strings, including IDs backed by integer columns.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(transparent)]
pub struct Id(pub String);

/// Query parameters for all ordinary cursor-based lists.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct CursorQuery {
    pub cursor: Option<String>,
    pub limit: Option<u32>,
}

impl CursorQuery {
    /// Apply the shared cursor length, limit range and default. The area must
    /// validate the opaque cursor's ordering keys before querying its list.
    pub fn validated_limit(&self) -> Result<u32, InvalidInput> {
        let limit = self.limit.unwrap_or(25);
        let mut errors = InvalidInput::new();
        if self
            .cursor
            .as_ref()
            .is_some_and(|cursor| !(1..=2048).contains(&cursor.chars().count()))
        {
            errors.add(
                "cursor",
                "The cursor must contain between 1 and 2048 characters.",
            );
        }
        if !(1..=100).contains(&limit) {
            errors.add("limit", "The limit must be between 1 and 100.");
        }
        if errors.is_empty() {
            Ok(limit)
        } else {
            Err(errors)
        }
    }
}

/// Cursor-based list response. Single resources are returned directly.
#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct CursorPage<T> {
    pub data: Vec<T>,
    pub meta: CursorMeta,
}

/// Cursor metadata. Cursors are opaque to the client and scoped to the list.
#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct CursorMeta {
    pub next_cursor: Option<String>,
    pub prev_cursor: Option<String>,
    pub has_more: bool,
}

/// Issue a five-minute, private credential after the area checks read access.
/// Parameters include the issuer as `actor` and the authorized resource selectors.
pub(crate) fn download_grant<H, T>(
    handler: H,
    params: impl RouteParams,
) -> laravel::Result<Response>
where
    H: RouteHandler<T>,
{
    let expires = Timestamp::now().checked_add(5.minutes())?;
    let url = laravel::url::temporary_signed_route(handler, expires, params)?;
    Ok((
        [(header::CACHE_CONTROL, "private, no-store")],
        Json(serde_json::json!({"url": url, "expires_at": expires.to_string()})),
    )
        .into_response())
}

/// Authenticate the complete temporary URL before exposing its issuer ID.
/// The area must still authorize current access to the named resource.
pub(crate) fn download_grant_actor(request: &Request) -> laravel::Result<String> {
    let query = url::form_urlencoded::parse(request.uri().query().unwrap_or_default().as_bytes())
        .collect::<BTreeMap<_, _>>();
    if !query
        .get("expires")
        .is_some_and(|value| value.parse::<u64>().is_ok())
        || !request.has_valid_signature()
    {
        return Err(laravel::abort(403));
    }
    query
        .get("actor")
        .filter(|actor| !actor.is_empty())
        .map(ToString::to_string)
        .ok_or_else(|| laravel::abort(403))
}

/// Stable machine-readable codes for framework and application errors.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    BadRequest,
    ValidationFailed,
    Unauthenticated,
    Forbidden,
    NotFound,
    MethodNotAllowed,
    Conflict,
    RateLimited,
    ApprovalRequired,
    CsrfMismatch,
    InvalidCredentials,
    SetupComplete,
    RegistrationClosed,
    EmailVerificationRequired,
    AuthorizationPending,
    SlowDown,
    AccessDenied,
    ExpiredToken,
    PreconditionFailed,
    PreconditionRequired,
    PayloadTooLarge,
    UnsupportedMediaType,
    ServiceUnavailable,
    ServerError,
    HttpError,
    #[serde(untagged)]
    AuthorizationReason(String),
}

impl ErrorCode {
    fn for_status(status: StatusCode) -> Self {
        match status {
            StatusCode::UNAUTHORIZED => Self::Unauthenticated,
            StatusCode::FORBIDDEN => Self::Forbidden,
            StatusCode::NOT_FOUND => Self::NotFound,
            StatusCode::METHOD_NOT_ALLOWED => Self::MethodNotAllowed,
            StatusCode::CONFLICT => Self::Conflict,
            StatusCode::UNPROCESSABLE_ENTITY => Self::ValidationFailed,
            StatusCode::TOO_MANY_REQUESTS => Self::RateLimited,
            StatusCode::BAD_REQUEST => Self::BadRequest,
            StatusCode::PRECONDITION_FAILED => Self::PreconditionFailed,
            StatusCode::PRECONDITION_REQUIRED => Self::PreconditionRequired,
            StatusCode::PAYLOAD_TOO_LARGE => Self::PayloadTooLarge,
            StatusCode::UNSUPPORTED_MEDIA_TYPE => Self::UnsupportedMediaType,
            StatusCode::SERVICE_UNAVAILABLE => Self::ServiceUnavailable,
            status if status.as_u16() == 419 => Self::CsrfMismatch,
            status if status.is_server_error() => Self::ServerError,
            _ => Self::HttpError,
        }
    }
}

/// Public error response. Messages must be safe to display to the caller.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct ErrorEnvelope {
    pub message: String,
    pub code: ErrorCode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub errors: Option<BTreeMap<String, Vec<String>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trace_ref: Option<String>,
}

impl ErrorEnvelope {
    /// Create a general error without validation details or authorization metadata.
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            code,
            errors: None,
            next: None,
            trace_ref: None,
        }
    }

    /// Render field errors from the framework's validation and typed input decoders.
    pub fn validation(error: &InvalidInput) -> Self {
        Self {
            errors: Some(
                error
                    .errors()
                    .iter()
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect(),
            ),
            ..Self::new(ErrorCode::ValidationFailed, error.to_string())
        }
    }
}

/// An explicit public error with a status and a contract envelope. Using this as
/// a Laravel error leaves normal reporting and HTTP error headers in place.
#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub body: ErrorEnvelope,
}

impl fmt::Display for ApiError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(&self.body.message)
    }
}

impl std::error::Error for ApiError {}

impl ApiError {
    /// Preserve the public status for the framework's reporters and renderers.
    pub fn into_laravel_error(self) -> laravel::Error {
        laravel::Error::new(self.status, self)
    }
}

/// Adapt framework errors under /api/v1, independent of the Accept header.
/// Preserve headers such as Retry-After and Allow on the original response.
pub(crate) fn register_errors(errors: &mut Errors) {
    errors.respond(|response, error, request| {
        let path = request.uri().path();
        if !is_api(path) {
            return response;
        }
        let original = response.into_http();
        let invalid = error.downcast_ref::<InvalidInput>();
        // Laravel may render validation as a redirect when a session is present.
        // The API contract always reports field validation at 422.
        let status = if invalid.is_some() {
            StatusCode::UNPROCESSABLE_ENTITY
        } else {
            original.status()
        };
        let envelope = if status == StatusCode::NOT_FOUND {
            ErrorEnvelope::new(ErrorCode::NotFound, "Not found.")
        } else if let Some(error) = error.downcast_ref::<ApiError>() {
            error.body.clone()
        } else if let Some(invalid) = invalid {
            ErrorEnvelope::validation(invalid)
        } else {
            ErrorEnvelope::new(
                ErrorCode::for_status(status),
                match status {
                    StatusCode::UNAUTHORIZED => "Unauthenticated.",
                    _ => status.canonical_reason().unwrap_or("Request failed."),
                },
            )
        };
        let mut json = (status, Json(envelope)).into_response();
        for (name, value) in original.headers() {
            if !matches!(
                name.as_str(),
                "content-type" | "content-length" | "content-encoding" | "location"
            ) {
                json.headers_mut().append(name, value.clone());
            }
        }
        json
    });
}

fn is_api(path: &str) -> bool {
    path == "/api/v1" || path.starts_with("/api/v1/")
}

/// Build an expected API failure without exposing backend error text.
pub(crate) fn problem(
    status: StatusCode,
    code: ErrorCode,
    message: impl Into<String>,
) -> laravel::Error {
    ApiError {
        status,
        body: ErrorEnvelope::new(code, message),
    }
    .into_laravel_error()
}
