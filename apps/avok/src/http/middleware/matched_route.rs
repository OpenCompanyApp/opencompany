//! Hands the matched route to extractors, which only see the request parts.

use laravel::{
    http::{Middleware, Next, Request, Response},
    routing::CurrentRoute,
};

/// Copy the matched route into the request's extensions. Laravel keeps it in the request context,
/// where only [`Request::current_route`] reads it. The workspace extractor needs its URI template
/// for the viewer exemptions and denies the write when the route is missing.
pub(crate) struct MatchedRoute;

impl Middleware for MatchedRoute {
    async fn handle(&self, mut request: Request, next: Next) -> laravel::Result<Response> {
        let route: Option<CurrentRoute> = request.current_route().cloned();
        if let Some(route) = route {
            request.extensions_mut().insert(route);
        }
        Ok(next.run(request).await)
    }
}
