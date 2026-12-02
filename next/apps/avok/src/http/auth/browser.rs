//! Strict SPA XSRF middleware over the framework's encrypted session cookie.

use std::net::IpAddr;

use laravel::{
    cookie::Cookie,
    http::{Method, Middleware, Next, Request, Response},
};
use subtle::ConstantTimeEq;
use url::Url;

const XSRF_COOKIE: &str = "XSRF-TOKEN";

/// Require the SPA header for unsafe cookie requests even on same-origin
/// browsers. The token must match the value stored in the browser's session.
pub(crate) struct VerifyXsrf;

/// Client IP resolved by Laravel after the installation's trusted-proxy checks.
#[derive(Clone, Copy)]
pub(crate) struct ClientIp(pub IpAddr);

impl Middleware for VerifyXsrf {
    async fn handle(&self, mut request: Request, next: Next) -> laravel::Result<Response> {
        // Bearer calls never get ambient session authority. Only the scoped
        // area routes opt in, including connection controls. Browser-only
        // commands such as login and account deletion always require XSRF.
        if request.path().starts_with("/api/v1/workspaces/")
            && let Some(auth) = request.header("authorization")
        {
            let principal = super::Principal::bearer(auth).await?;
            request
                .extensions_mut()
                .remove::<laravel::session::Session>();
            request.extensions_mut().insert(principal);
            return Ok(next.run(request).await);
        }
        let session = request.session()?.clone();
        let config = laravel::config();
        if !matches!(
            *request.method(),
            Method::GET | Method::HEAD | Method::OPTIONS
        ) {
            let session_token = session.token();
            let valid = request.header("x-xsrf-token").is_some_and(|header| {
                bool::from(header.as_bytes().ct_eq(session_token.as_bytes()))
            });
            if !valid || !same_origin(&request, &config.app.url) {
                return Err(laravel::abort(419));
            }
        }

        let ip = request.ip();
        request.extensions_mut().insert(ClientIp(ip));
        let response = next.run(request).await;
        let settings = &config.session;
        let mut cookie = Cookie::new(XSRF_COOKIE, session.token())
            .path("/")
            .http_only(false)
            .secure(laravel_core::cookie::secure(&config))
            .same_site(settings.same_site);
        if let Some(domain) = &settings.domain {
            cookie = cookie.domain(domain);
        }
        Ok(response.with_cookie(cookie))
    }
}

/// Origin and Referer are additional defenses when the browser sends them.
/// Compare parsed origins so a sibling domain cannot impersonate the app.
fn same_origin(request: &Request, app_url: &str) -> bool {
    if request.header("sec-fetch-site") == Some("cross-site") {
        return false;
    }
    let Some(source) = request
        .header("origin")
        .or_else(|| request.header("referer"))
    else {
        return true;
    };
    Url::parse(source)
        .ok()
        .zip(Url::parse(app_url).ok())
        .is_some_and(|(source, app)| source.origin() == app.origin())
}
