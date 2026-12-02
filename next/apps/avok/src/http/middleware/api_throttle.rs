//! Per-user SPA and guest IP budgets for the v1 API.

use laravel::{
    config::Env,
    http::{Middleware, Next, Request, Response, middleware::Throttle},
};

/// Match Laravel's first-party API budgets. Authenticated pages poll and
/// fan out several requests at once. Guests share the tighter IP budget.
#[derive(Clone, Copy)]
pub(crate) struct ApiThrottle {
    user_per_minute: u32,
    guest_per_minute: u32,
}

impl ApiThrottle {
    /// Read the existing installation knobs once at startup.
    pub(crate) fn from_env(env: &Env) -> Self {
        Self {
            user_per_minute: env.get("RATE_LIMIT_API_PER_MINUTE").unwrap_or(600).max(1),
            guest_per_minute: env
                .get("RATE_LIMIT_API_GUEST_PER_MINUTE")
                .unwrap_or(60)
                .max(1),
        }
    }
}

impl Middleware for ApiThrottle {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        // StartSession precedes this middleware. The framework caches the
        // authenticated user per request and uses the same identity for the key.
        let limit = if request.authenticated().await? {
            self.user_per_minute
        } else {
            self.guest_per_minute
        };
        Throttle::per_minute(limit)
            .bucket("api-v1")
            .handle(request, next)
            .await
    }
}
