//! Serve the compiled SPA distribution with an HTML fallback for navigation.

use std::{
    io,
    path::{Path, PathBuf},
};

use laravel::{
    config::{Env, app::App},
    container::Inject,
    http::{File, Redirect, Request, Response, StatusCode, header},
};
use percent_encoding::percent_decode_str;
use tower::ServiceExt;
use tower_http::services::ServeDir;

use crate::domains::agents::avatar;

/// The SPA build root and the path prefix configured when building its assets.
pub(crate) struct Spa {
    distribution: PathBuf,
    base_path: String,
}

impl Spa {
    /// Resolve SPA_DIST_DIR against APP_BASE_PATH when it is relative.
    pub(crate) fn from_env(env: &Env) -> io::Result<Self> {
        let base = App::from_env(env).base_path;
        let distribution = env
            .get::<PathBuf>("SPA_DIST_DIR")
            .unwrap_or_else(|| PathBuf::from("public"));
        let base_path = env.get::<String>("SPA_BASE_PATH").unwrap_or_else(|| "/".into());
        let base_path = if base_path == "/" {
            base_path
        } else {
            base_path.trim_end_matches('/').to_owned()
        };
        if !base_path.starts_with('/')
            || base_path.contains("//")
            || base_path.split('/').any(|segment| {
                segment == "."
                    || segment == ".."
                    || !segment
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
            })
            || matches!(base_path.split('/').nth(1), Some("api" | "up"))
        {
            return Err(io::Error::other(
                "SPA_BASE_PATH must be an absolute path outside /api and /up.",
            ));
        }
        Ok(Self {
            distribution: base.join(distribution),
            base_path,
        })
    }

    /// The public client navigation prefix.
    pub(crate) fn base_path(&self) -> &str {
        &self.base_path
    }

    fn relative_path<'a>(&self, path: &'a str) -> Option<&'a str> {
        if path == self.base_path {
            return Some("/");
        }
        if self.base_path == "/" {
            return Some(path);
        }
        path.strip_prefix(&self.base_path).filter(|path| path.starts_with('/'))
    }
}

/// Serve files from the build directory, falling back only for frontend navigation.
/// Laravel runs this fallback for GET and HEAD requests outside the /api prefix.
///
/// An HTML page names the scripts of one build. Without `no-cache` a browser may show its own copy
/// after a release and ask for scripts that are gone. An unchanged page still answers 304.
pub(crate) async fn serve(spa: Inject<Spa>, request: Request) -> laravel::Result<Response> {
    let path = request.uri().path();
    if path.starts_with("/up/") {
        return Err(laravel::abort(404));
    }
    if path == avatar::PREFIX
        || path
            .strip_prefix(avatar::PREFIX)
            .is_some_and(|tail| tail.starts_with('/'))
    {
        return Ok(Response::new(StatusCode::NOT_FOUND));
    }
    if path == "/telegram/mini-app" && spa.base_path() != "/" {
        let query = request
            .uri()
            .query()
            .map(|query| format!("?{query}"))
            .unwrap_or_default();
        return Ok(Response::new(Redirect::to(format!(
            "{}/telegram/mini-app{query}",
            spa.base_path()
        ))));
    }
    if spa.base_path() == "/" && (path == "/next" || path.starts_with("/next/")) {
        // Preserve the wire path and query. The absolute origin keeps a
        // double slash after /next from being interpreted as another host.
        let suffix = request
            .uri()
            .path_and_query()
            .map_or("", |uri| &uri.as_str()["/next".len()..]);
        let separator = if suffix.starts_with('/') { "" } else { "/" };
        return Ok(Response::new(
            Redirect::to(format!("{}{separator}{suffix}", request.origin())).permanent(),
        ));
    }
    let path = spa.relative_path(path).ok_or_else(|| laravel::abort(404))?;
    // A checkout upgraded in place can still have the old public storage
    // symlink. Historical avatars use the dedicated storage route.
    let decoded = percent_decode_str(path)
        .decode_utf8()
        .map_err(|_| laravel::abort(404))?;
    if Path::new(decoded.as_ref())
        .components()
        .nth(1)
        .is_some_and(|component| component.as_os_str() == "storage")
    {
        return Err(laravel::abort(404));
    }
    // Telegram has its own Vite entry and establishes a signed launch before
    // opening workspace data. Do not serve the ordinary SPA shell here.
    let path = if path == "/telegram/mini-app" {
        "/telegram.html"
    } else {
        path
    };
    let html_navigation = is_navigation(path, request.header("accept"));
    let mut file_request = axum::http::Request::builder()
        .method(request.method().clone())
        .uri(path)
        .body(axum::body::Body::empty())?;
    file_request.headers_mut().clone_from(request.headers());
    let response = ServeDir::new(&spa.distribution)
        .append_index_html_on_directories(false)
        .oneshot(file_request)
        .await?;
    if response.status() == StatusCode::NOT_FOUND && html_navigation {
        let page = Response::new(File::new(spa.distribution.join("index.html")));
        return Ok(page.with_header(header::CACHE_CONTROL, "no-cache"));
    }
    let response = Response::from_http(response.map(axum::body::Body::new));
    Ok(if path.ends_with(".html") {
        response.with_header(header::CACHE_CONTROL, "no-cache")
    } else {
        response
    })
}

fn is_navigation(path: &str, accept: Option<&str>) -> bool {
    path != "/assets"
        && !path.starts_with("/assets/")
        && path != "/app-assets"
        && !path.starts_with("/app-assets/")
        && !path
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or_default()
            .contains('.')
        && !path.contains('%')
        && accept.is_none_or(|value| value.contains("text/html") || value.contains("*/*"))
}
