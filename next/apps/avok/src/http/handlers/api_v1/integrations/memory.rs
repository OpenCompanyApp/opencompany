//! Memory settings and catalog views, including Ollama's cancellable pull stream.

use std::convert::Infallible;

use axum::response::sse::{Event, Sse};
use futures_util::{StreamExt, stream};
use laravel::{
    container::Inject,
    http::{HeaderValue, Json, Request, Response},
};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::{
    domains::events::EventLog,
    domains::integrations::{
        authorize,
        codex::Codex,
        invalid,
        memory::{self, Memory, OllamaStatus},
        providers::AiSettings,
    },
    http::{
        api_v1::CursorPage,
        auth::{AuthorizedWorkspace, Principal},
    },
};

use super::{input, page::page, parse};

/// Return the effective, workspace-owned model choices.
pub(crate) async fn show(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    memory: Inject<Memory>,
) -> laravel::Result<Json<Map<String, Value>>> {
    authorize(&workspace, &principal, "settings.read")?;
    Ok(Json(memory.read(workspace.scope()).await?))
}

/// Apply memory settings, clearing incompatible old vectors in this tenant.
pub(crate) async fn patch(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    memory: Inject<Memory>,
    events: Inject<EventLog>,
    request: Request,
) -> laravel::Result<Json<Map<String, Value>>> {
    authorize(&workspace, &principal, "settings.update")?;
    Ok(Json(
        memory
            .save(
                workspace.scope(),
                parse(input(&request, false)?)?,
                principal.id(),
                &events,
            )
            .await?,
    ))
}

/// List the models that can generate summaries with their configured status.
pub(crate) async fn summaries(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    ai: Inject<AiSettings>,
    codex: Inject<Codex>,
    request: Request,
) -> laravel::Result<Json<CursorPage<Value>>> {
    authorize(&workspace, &principal, "settings.read")?;
    options(
        &request,
        memory::summary_providers(&ai, &codex, workspace.scope()).await?,
    )
}

/// List cloud and local embeddings without projecting connection information.
pub(crate) async fn embeddings(
    workspace: AuthorizedWorkspace,
    memory: Inject<Memory>,
    ai: Inject<AiSettings>,
    codex: Inject<Codex>,
    request: Request,
) -> laravel::Result<Json<CursorPage<Value>>> {
    options(
        &request,
        memory.models(&ai, &codex, workspace.scope(), false).await?,
    )
}

/// List native and general-purpose reranking models.
pub(crate) async fn rerank(
    workspace: AuthorizedWorkspace,
    memory: Inject<Memory>,
    ai: Inject<AiSettings>,
    codex: Inject<Codex>,
    request: Request,
) -> laravel::Result<Json<CursorPage<Value>>> {
    options(
        &request,
        memory.models(&ai, &codex, workspace.scope(), true).await?,
    )
}

fn options(request: &Request, rows: Vec<Value>) -> laravel::Result<Json<CursorPage<Value>>> {
    Ok(Json(page(
        request,
        rows,
        |row| row["id"].as_str().unwrap_or_default().to_owned(),
        |id| !id.is_empty() && id.chars().count() <= 255 && !id.contains('\0'),
    )?))
}

/// Probe the configured Ollama server and return available model names.
pub(crate) async fn status(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    ai: Inject<AiSettings>,
    codex: Inject<Codex>,
) -> laravel::Result<Json<OllamaStatus>> {
    authorize(&workspace, &principal, "settings.read")?;
    Ok(Json(
        memory::ollama_status(&ai, &codex, workspace.scope()).await,
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pull {
    #[serde(rename = "model")]
    model_id: String,
}

/// Relay progress until Ollama reports a completed pull or an upstream failure.
pub(crate) async fn pull(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    ai: Inject<AiSettings>,
    codex: Inject<Codex>,
    request: Request,
) -> laravel::Result<Response> {
    authorize(&workspace, &principal, "settings.update")?;
    let Pull { model_id } = parse(input(&request, false)?)?;
    if model_id.trim().is_empty()
        || model_id.len() > 200
        || !model_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.:/".contains(&byte))
        || model_id.contains("://")
    {
        return Err(invalid("model", "Enter a valid Ollama model name."));
    }
    let upstream = match memory::ollama_client(&ai, &codex, workspace.scope()).await {
        Ok(client) => client.pull_ollama_model(&model_id).await.ok(),
        Err(_) => None,
    };
    let stream = stream::unfold(Some(upstream), |state| async move {
        let Some(mut upstream) = state? else {
            return Some((Ok::<_, Infallible>(event(failed())), None));
        };
        let frame = match upstream.next().await {
            Some(Ok(progress)) => {
                let frame = progress_event(progress);
                let done = frame.get("done").is_some();
                return Some((
                    Ok::<_, Infallible>(event(frame)),
                    (!done).then_some(Some(upstream)),
                ));
            }
            _ => failed(),
        };
        Some((Ok(event(frame)), None))
    });
    let mut response = Response::from_http(axum::response::IntoResponse::into_response(Sse::new(
        stream,
    )));
    response
        .headers_mut()
        .insert("x-accel-buffering", HeaderValue::from_static("no"));
    Ok(response)
}

fn event(body: Value) -> Event {
    Event::default().data(body.to_string())
}

fn failed() -> Value {
    json!({"done": true, "success": false, "error": "Ollama could not complete the model pull."})
}

/// Pass only known phases and digests, never arbitrary upstream error text.
fn progress_event(progress: opencompany_ai::PullProgress) -> Value {
    let status = match progress.status.as_str() {
        "success"
        | "pulling manifest"
        | "verifying sha256 digest"
        | "writing manifest"
        | "removing any unused layers" => progress.status,
        status
            if status.strip_prefix("pulling ").is_some_and(|digest| {
                (8..=64).contains(&digest.len())
                    && digest.bytes().all(|byte| byte.is_ascii_hexdigit())
            }) =>
        {
            progress.status
        }
        _ => "downloading".into(),
    };
    let mut frame = json!({"status": status});
    if let Some((completed, total)) = progress
        .completed
        .zip(progress.total)
        .filter(|(_, total)| *total > 0)
    {
        frame["completed"] = json!(completed);
        frame["total"] = json!(total);
        frame["percent"] =
            json!(((completed as f64 / total as f64 * 100.0).round() as u8).min(100));
    }
    if status == "success" {
        frame["done"] = json!(true);
        frame["success"] = json!(true);
    }
    frame
}
