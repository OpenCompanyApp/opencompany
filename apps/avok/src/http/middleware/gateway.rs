//! Authenticate the OpenAI-compatible routes before decoding inference input.

use laravel::{
    config::Env,
    errors::Errors,
    http::{Json, Middleware, Next, Request, Response, StatusCode},
    rate_limit::{self, Limit, TooManyAttempts},
    str::Uuid,
    time::Timestamp,
};
use serde_json::{Value, json};

use crate::{
    domains::integrations::gateway::hash,
    models::{global_tables, integrations::gateway, workspace_scope::WorkspaceScope},
};

/// A gateway key's request-local authentication, never supplied by a client.
#[derive(Clone, Copy)]
pub(crate) struct Session {
    pub scope: WorkspaceScope,
    pub key: Uuid,
}

/// Keep authentication failures and inference budgets in the installation's
/// shared rate-limit backend so workers enforce the same counters.
#[derive(Clone, Copy)]
pub(crate) struct Authenticate {
    failures: Limit,
    calls: Limit,
}

impl Authenticate {
    /// Preserve the PHP rate-limit environment names and defaults.
    pub fn from_env(env: &Env) -> Self {
        Self {
            failures: Limit::per_minute(
                env.get::<u32>("RATE_LIMIT_AI_GATEWAY_AUTH_FAILURES_PER_MINUTE")
                    .unwrap_or(20)
                    .max(1),
            ),
            calls: Limit::per_minute(
                env.get::<u32>("RATE_LIMIT_AI_GATEWAY_PER_MINUTE")
                    .unwrap_or(120)
                    .max(1),
            ),
        }
    }

    async fn authenticate(&self, request: &Request) -> laravel::Result<Result<Session, Response>> {
        let failures = format!("ai-gateway-auth-failures:{}", request.ip());
        // Check before looking up any bearer, even if a blocked IP presents a
        // valid key. A valid key does not reset a prior guessing run.
        rate_limit::check(&failures, self.failures).await??;
        let candidate = match request
            .bearer_token()
            .filter(|token| !token.is_empty() && token.len() <= 512)
        {
            Some(token) => global_tables::gateway_key_scope(&hash(token)).await?,
            None => None,
        };
        if let Some((scope, id)) = candidate
            && let Some(row) = gateway::load_key(&scope, id).await?
            && row.revoked_at.is_none()
            && row.expires_at.is_some_and(|ts| ts > Timestamp::now())
        {
            rate_limit::attempt(&format!("ai-gateway-key:{id}"), self.calls).await??;
            gateway::touch(&scope, id).await?;
            return Ok(Ok(Session { scope, key: id }));
        }
        rate_limit::hit(&failures, self.failures).await?;
        Ok(Err(problem(
            StatusCode::UNAUTHORIZED,
            "invalid_request_error",
            "invalid_api_key",
            "Missing or invalid API key.",
        )))
    }
}

impl Middleware for Authenticate {
    async fn handle(&self, mut request: Request, next: Next) -> laravel::Result<Response> {
        match self.authenticate(&request).await {
            Ok(Ok(session)) => {
                request.extensions_mut().insert(session);
                Ok(next.run(request).await)
            }
            Ok(Err(response)) => Ok(response),
            Err(error) if error.downcast_ref::<TooManyAttempts>().is_some() => Err(error),
            Err(_) => Ok(internal()),
        }
    }
}

/// Render rate limits on the gateway in the OpenAI error shape. Laravel adds
/// the retry and rate-limit headers.
pub(crate) fn register_errors(errors: &mut Errors) {
    errors.render(|_: &TooManyAttempts, request, status| {
        request
            .uri()
            .path()
            .starts_with("/api/ai-gateway/")
            .then(|| {
                problem(
                    status,
                    "rate_limit_error",
                    "rate_limit_exceeded",
                    "Too many requests. Retry later.",
                )
            })
    });
}

pub(crate) fn body(kind: &str, code: &str, message: &str) -> Value {
    json!({"error": {"message": message, "type": kind, "code": code}})
}

pub(crate) fn problem(status: StatusCode, kind: &str, code: &str, message: &str) -> Response {
    Response::new((status, Json(body(kind, code, message))))
}

pub(crate) fn internal() -> Response {
    problem(
        StatusCode::INTERNAL_SERVER_ERROR,
        "server_error",
        "server_error",
        "The gateway request could not be completed.",
    )
}
