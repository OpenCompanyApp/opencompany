//! HTTP binding for the v1 realtime gateway. Auth and CSRF stay in the API
//! identity layer, with additional browser Origin checks for stream transport.

mod policy;

use std::{convert::Infallible, sync::Arc, time::Duration};

use axum::{
    body::{Body, to_bytes},
    extract::{
        Query, Request,
        ws::{
            CloseFrame, Message, WebSocket, WebSocketUpgrade, rejection::WebSocketUpgradeRejection,
        },
    },
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use futures_util::{
    SinkExt, StreamExt,
    stream::{SplitSink, SplitStream},
};
use laravel::{container::Inject, http::Json, routing::Params, str::Uuid};
use opencompany_stream::{
    ErrorCode as StreamError, EventPage, MAX_CLIENT_BYTES, VERSION, WEBSOCKET_SUBPROTOCOL,
    WireError, decode_client,
};
use serde::Deserialize;

use crate::{
    domains::events::{AccessLoss, Gateway, ReplayError, replay},
    domains::events::{
        gateway::{ControlError, Input, Session, error_frame},
        peer::MAX_PEER_BODY,
    },
    http::{
        api_v1::{ApiError, ErrorCode, ErrorEnvelope},
        auth::{Authentication, AuthorizedWorkspace, Principal},
    },
};
use policy::ApiStreamAuthorization;

const SEND_TIMEOUT: Duration = Duration::from_secs(10);

/// Negotiation parameters for the GET stream endpoint. Last-Event-ID is ignored.
#[derive(Deserialize)]
pub(crate) struct StreamQuery {
    protocol: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct WorkspacePath {
    workspace: String,
}

#[derive(Deserialize)]
pub(crate) struct ControlPath {
    workspace: String,
    connection_id: String,
}

#[derive(Deserialize)]
pub(crate) struct ReplayQuery {
    topic: String,
    after: String,
    through: String,
    limit: Option<usize>,
}

/// Negotiate a browser or native WebSocket upgrade, or start a named SSE stream.
pub(crate) async fn open(
    gateway: Inject<Gateway>,
    principal: Principal,
    Params(path): Params<WorkspacePath>,
    query: Result<Query<StreamQuery>, axum::extract::rejection::QueryRejection>,
    headers: HeaderMap,
    ws: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> laravel::Result<Response> {
    let workspace = authorized(&principal, &path.workspace).await?;
    let transport_ws =
        headers.contains_key(header::UPGRADE) || headers.contains_key(header::SEC_WEBSOCKET_KEY);
    check_origin(&principal, &headers, transport_ws)?;
    let policy = Arc::new(ApiStreamAuthorization {
        principal,
        scope: *workspace.scope(),
    });
    if transport_ws {
        if !has_token(
            &headers,
            header::SEC_WEBSOCKET_PROTOCOL,
            WEBSOCKET_SUBPROTOCOL,
        ) {
            return Err(unsupported());
        }
        let ws = ws.map_err(|_| {
            error(
                StatusCode::BAD_REQUEST,
                "invalid_frame",
                "Invalid WebSocket upgrade.",
            )
        })?;
        let session = gateway.connect(*workspace.scope(), policy, false)?;
        return Ok(ws
            .protocols([WEBSOCKET_SUBPROTOCOL])
            .max_message_size(MAX_CLIENT_BYTES)
            .max_frame_size(MAX_CLIENT_BYTES)
            .read_buffer_size(MAX_CLIENT_BYTES)
            .write_buffer_size(opencompany_stream::MAX_SERVER_BYTES)
            .max_write_buffer_size(256 * 1024)
            .on_upgrade(move |socket| websocket(socket, session)));
    }

    let Query(query) = query.map_err(|_| unsupported())?;
    if query.protocol.as_deref() != Some(VERSION) {
        return Err(unsupported());
    }
    if !has_token(&headers, header::ACCEPT, "text/event-stream") {
        return Err(error(
            StatusCode::NOT_ACCEPTABLE,
            "invalid_frame",
            "Expected text/event-stream.",
        ));
    }
    let session = gateway.connect(*workspace.scope(), policy, true)?;
    Ok(sse(session))
}

/// Submit one JSON command to the server instance with the opening connection.
pub(crate) async fn command(
    gateway: Inject<Gateway>,
    principal: Principal,
    Params(path): Params<ControlPath>,
    request: Request,
) -> laravel::Result<StatusCode> {
    let workspace = authorized(&principal, &path.workspace).await?;
    check_origin(&principal, request.headers(), true)?;
    let media = request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok());
    if !media.is_some_and(|value| {
        value
            .split(';')
            .next()
            .is_some_and(|value| value.trim().eq_ignore_ascii_case("application/json"))
    }) {
        return Err(error(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "unsupported_media_type",
            "Expected application/json.",
        ));
    }
    let id = path.connection_id.parse().map_err(|_| not_found())?;
    let body = to_bytes(request.into_body(), MAX_CLIENT_BYTES)
        .await
        .map_err(|_| {
            error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "frame_too_large",
                "Stream frame is too large.",
            )
        })?;
    let text = std::str::from_utf8(&body).map_err(|_| {
        error(
            StatusCode::BAD_REQUEST,
            "invalid_frame",
            "Invalid stream command.",
        )
    })?;
    serde_json::from_slice::<serde::de::IgnoredAny>(&body).map_err(|_| {
        error(
            StatusCode::BAD_REQUEST,
            "invalid_frame",
            "Invalid stream command.",
        )
    })?;
    let policy = ApiStreamAuthorization {
        principal,
        scope: *workspace.scope(),
    };
    gateway
        .command(*workspace.scope(), &id, &policy, decode(text))
        .map_err(|failure| match failure {
            ControlError::Missing => not_found(),
            ControlError::Full => error(
                StatusCode::TOO_MANY_REQUESTS,
                "rate_limited",
                "Stream command queue is full.",
            )
            .with_header(header::RETRY_AFTER, HeaderValue::from_static("1")),
        })?;
    Ok(StatusCode::ACCEPTED)
}

/// Private app-to-app ingress. Invalid or disabled peer credentials receive a
/// concealed response. The encrypted body is bounded before authentication.
pub(crate) async fn peer(
    gateway: Inject<Gateway>,
    request: Request,
) -> laravel::Result<StatusCode> {
    let bytes = to_bytes(request.into_body(), MAX_PEER_BODY)
        .await
        .map_err(|_| not_found())?;
    let payload = std::str::from_utf8(&bytes).map_err(|_| not_found())?;
    if !gateway.receive_peer(payload) {
        return Err(not_found());
    }
    Ok(StatusCode::ACCEPTED)
}

/// Replay an authorized durable lane through its exact subscribe fence.
pub(crate) async fn events(
    principal: Principal,
    Params(path): Params<WorkspacePath>,
    query: Result<Query<ReplayQuery>, axum::extract::rejection::QueryRejection>,
    headers: HeaderMap,
) -> laravel::Result<Response> {
    let workspace = authorized(&principal, &path.workspace).await?;
    check_origin(&principal, &headers, false)?;
    let Query(query) = query.map_err(|_| invalid_input())?;
    if query.topic.len() > MAX_CLIENT_BYTES {
        return Err(invalid_input());
    }
    let topic = serde_json::from_str::<opencompany_stream::Topic>(&query.topic)
        .map_err(|_| invalid_input())?;
    let limit = query.limit.unwrap_or(25);
    if !topic.is_durable() || !(1..=100).contains(&limit) {
        return Err(invalid_input());
    }
    let after = query
        .after
        .parse()
        .map_err(|_| replay_error(ReplayError::InvalidCursor))?;
    let through = query
        .through
        .parse()
        .map_err(|_| replay_error(ReplayError::InvalidCursor))?;
    let policy = ApiStreamAuthorization {
        principal,
        scope: *workspace.scope(),
    };
    let page: EventPage = replay(workspace.scope(), &policy, &topic, after, through, limit)
        .await
        .map_err(replay_error)?;
    let mut response = Json(page).into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    Ok(response)
}

/// GETs and SSE control POSTs both need workspace.read. The latter is a
/// subscription command with CSRF protection and no domain write authority.
async fn authorized(
    principal: &Principal,
    workspace: &str,
) -> laravel::Result<AuthorizedWorkspace> {
    let workspace = Uuid::parse_str(workspace).map_err(|_| not_found())?;
    AuthorizedWorkspace::read(principal, workspace).await
}

/// Check the browser origin against the trusted request origin, or the
/// explicitly configured API origins where the protocol permits cross-origin GETs.
fn check_origin(principal: &Principal, headers: &HeaderMap, strict: bool) -> laravel::Result<()> {
    let session = matches!(principal.authentication(), Authentication::Session);
    let config = laravel::config();
    let session_cookie = &config.session.cookie;
    let has_session_cookie = headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|header| header.to_str().ok())
        .flat_map(|header| header.split(';'))
        .any(|cookie| {
            cookie
                .trim()
                .split_once('=')
                .is_some_and(|(name, value)| name == session_cookie.as_str() && !value.is_empty())
        });
    if headers.get_all(header::AUTHORIZATION).iter().count() > 1 || (!session && has_session_cookie)
    {
        return Err(error(
            StatusCode::UNAUTHORIZED,
            "unauthenticated",
            "Ambiguous credential context.",
        ));
    }
    let request = url::Url::parse(&config.app.url)
        .ok()
        .map(|url| url.origin().ascii_serialization());
    let mut origins = headers.get_all(header::ORIGIN).iter();
    if let Some(origin) = origins.next() {
        let same = origin
            .to_str()
            .ok()
            .zip(request.as_deref())
            .is_some_and(|(origin, request)| origin == request);
        let allowed = (!strict || !session)
            && match &config.cors.origins {
                laravel::config::cors::Allowed::Only(allowed) => allowed.contains(origin),
                _ => false,
            };
        if origins.next().is_none() && (same || allowed) {
            return Ok(());
        }
    } else if !(session && strict)
        && !headers
            .get("sec-fetch-site")
            .is_some_and(|site| site == "cross-site" || site == "same-site")
    {
        return Ok(());
    }
    Err(error(
        StatusCode::FORBIDDEN,
        "forbidden",
        "Stream origin is not allowed.",
    ))
}

/// Find an exact token in a comma-separated upgrade or Accept header.
fn has_token(headers: &HeaderMap, name: header::HeaderName, expected: &str) -> bool {
    headers
        .get_all(name)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .any(|part| part.trim() == expected)
}

/// Return the canonical SSE record with no transport event IDs.
fn sse(session: Session) -> Response {
    let records = futures_util::stream::unfold(session, |mut session| async move {
        let frame = session.next().await?;
        Some((
            Ok::<_, Infallible>(format!("event: oc_stream\ndata: {}\n\n", frame.text)),
            session,
        ))
    });
    let mut response = Response::new(Body::from_stream(records));
    for (name, value) in [
        (header::CONTENT_TYPE, "text/event-stream"),
        (header::CACHE_CONTROL, "private, no-store, no-transform"),
        (header::HeaderName::from_static("x-accel-buffering"), "no"),
    ] {
        response
            .headers_mut()
            .insert(name, HeaderValue::from_static(value));
    }
    response
}

/// Keep the entire writer future alive while receiving commands. Selecting
/// directly on individual reads and writes could cancel an in-flight authorized
/// dispatch and skip a committed event.
async fn websocket(socket: WebSocket, mut session: Session) {
    let (mut writer, reader) = socket.split();
    let commands = session.commands.clone();
    let result = tokio::select! {
        result = write_frames(&mut writer, &mut session) => result,
        result = read_commands(reader, commands) => result,
    };
    if let Some((code, close_code)) = result {
        if let Some(code) = code
            && let Ok(text) = opencompany_stream::encode_server(&error_frame(code, None))
        {
            let _ = tokio::time::timeout(
                Duration::from_millis(100),
                writer.send(Message::Text(text.into())),
            )
            .await;
        }
        let _ = tokio::time::timeout(
            Duration::from_millis(100),
            writer.send(Message::Close(Some(CloseFrame {
                code: close_code,
                reason: "".into(),
            }))),
        )
        .await;
    }
}

type Close = Option<(Option<StreamError>, u16)>;

/// Serialize all writes, including the final advisory failure and close frame.
async fn write_frames(writer: &mut SplitSink<WebSocket, Message>, session: &mut Session) -> Close {
    while let Some(frame) = session.next().await {
        match tokio::time::timeout(SEND_TIMEOUT, writer.send(Message::Text(frame.text.into())))
            .await
        {
            Ok(Ok(())) => {}
            Ok(Err(_)) => return None,
            Err(_) => return Some((Some(StreamError::SlowConsumer), 1013)),
        }
        if let Some(code) = frame.terminal {
            let close = match code {
                StreamError::Unauthorized | StreamError::Forbidden => 1008,
                StreamError::InvalidFrame | StreamError::FrameTooLarge => 1002,
                _ => 1013,
            };
            return Some((None, close));
        }
    }
    Some((None, 1000))
}

/// Commands enter one bounded FIFO. Malformed transport messages close the socket.
async fn read_commands(
    mut reader: SplitStream<WebSocket>,
    commands: tokio::sync::mpsc::Sender<Input>,
) -> Close {
    while let Some(message) = reader.next().await {
        match message {
            Ok(Message::Text(text)) => {
                if commands.send(decode(&text)).await.is_err() {
                    return None;
                }
            }
            Ok(Message::Ping(_) | Message::Pong(_)) => {}
            Ok(Message::Close(_)) => return None,
            Ok(Message::Binary(_)) => return Some((Some(StreamError::InvalidFrame), 1002)),
            Err(error) => {
                let code = if matches!(
                    error
                        .into_inner()
                        .downcast_ref::<tokio_tungstenite::tungstenite::Error>(),
                    Some(tokio_tungstenite::tungstenite::Error::Capacity(_))
                ) {
                    StreamError::FrameTooLarge
                } else {
                    StreamError::InvalidFrame
                };
                return Some((Some(code), 1002));
            }
        }
    }
    None
}

fn decode(text: &str) -> Input {
    match decode_client(text) {
        Ok(frame) => Input::Command(frame),
        Err(WireError::TooLarge) => Input::Invalid(StreamError::FrameTooLarge),
        Err(_) => Input::Invalid(StreamError::InvalidFrame),
    }
}

fn unsupported() -> laravel::Error {
    with_next(
        StatusCode::BAD_REQUEST,
        "unsupported_version",
        "Unsupported stream version.",
        "upgrade_client",
    )
}

fn invalid_input() -> laravel::Error {
    error(
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation_failed",
        "Invalid replay parameters.",
    )
}

fn not_found() -> laravel::Error {
    error(StatusCode::NOT_FOUND, "not_found", "Not found.")
}

fn replay_error(failure: ReplayError) -> laravel::Error {
    match failure {
        ReplayError::InvalidCursor => with_next(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid_cursor",
            "Invalid stream cursor.",
            "resnapshot",
        ),
        ReplayError::CursorExpired => with_next(
            StatusCode::GONE,
            "cursor_expired",
            "Stream cursor has expired.",
            "resnapshot",
        ),
        ReplayError::Forbidden => not_found(),
        ReplayError::Access(AccessLoss::Unauthenticated) => error(
            StatusCode::UNAUTHORIZED,
            "unauthenticated",
            "Unauthenticated.",
        ),
        ReplayError::Access(AccessLoss::Forbidden) => not_found(),
        ReplayError::Access(AccessLoss::Unavailable) | ReplayError::Unavailable => error(
            StatusCode::SERVICE_UNAVAILABLE,
            "unavailable",
            "Stream service is temporarily unavailable.",
        ),
    }
}

fn error(status: StatusCode, code: &str, message: &'static str) -> laravel::Error {
    ApiError {
        status,
        body: ErrorEnvelope::new(ErrorCode::AuthorizationReason(code.into()), message),
    }
    .into_laravel_error()
}

fn with_next(
    status: StatusCode,
    code: &str,
    message: &'static str,
    action: &str,
) -> laravel::Error {
    let mut body = ErrorEnvelope::new(ErrorCode::AuthorizationReason(code.into()), message);
    body.next = Some(action.into());
    ApiError { status, body }.into_laravel_error()
}
