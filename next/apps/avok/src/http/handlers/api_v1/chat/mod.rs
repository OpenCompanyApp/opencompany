//! Request adapters for the OpenAPI chat area.

pub(crate) mod pagination;
mod resources;
mod runtime;
mod typing;

pub(crate) use runtime::{approval_cards, cancel_response_task, response_tasks, status};
pub(crate) use typing::typing;

use std::collections::BTreeMap;

use axum::{
    Json as RawJson,
    extract::{
        Query,
        rejection::{JsonRejection, QueryRejection},
    },
};
use laravel::{
    container::Inject,
    http::{
        Created, HeaderMap, HeaderValue, Json, NoContent, Request, StatusCode, UploadedFile, header,
    },
    routing::Params,
    storage::{self, FileResponse},
    str::Uuid,
    time::{Span, Timestamp},
    validation::Valid,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    domains::{
        chat::{self, ChatAccess, MessageActor, MessageDraft, invalid, not_found},
        events::EventLog,
        runtime as agent_runtime,
    },
    http::{
        api_v1::{CursorPage, CursorQuery},
        auth::{AuthorizedWorkspace, Principal},
    },
    models::{chat::ChannelKind, workspaces::list_participants},
};

#[derive(Deserialize)]
pub(crate) struct ChannelPath {
    channel: String,
}

#[derive(Deserialize)]
pub(crate) struct MessagePath {
    channel: String,
    message: String,
}

#[derive(Deserialize)]
pub(crate) struct MemberPath {
    channel: String,
    participant: String,
}

#[derive(Deserialize)]
pub(crate) struct ParticipantPath {
    participant: String,
}

#[derive(Deserialize)]
pub(crate) struct ReactionPath {
    channel: String,
    message: String,
    reaction: String,
}

#[derive(Deserialize)]
pub(crate) struct AttachmentPath {
    workspace: Uuid,
    channel: String,
    attachment: String,
}

#[derive(Deserialize)]
pub(crate) struct PageQuery {
    cursor: Option<String>,
    limit: Option<String>,
}

impl PageQuery {
    fn limit(&self) -> laravel::Result<u32> {
        let limit = self
            .limit
            .as_deref()
            .map(str::parse)
            .transpose()
            .map_err(|_| invalid("limit", "Enter an integer from 1 to 100."))?;
        Ok(CursorQuery {
            cursor: self.cursor.clone(),
            limit,
        }
        .validated_limit()?)
    }
}

#[derive(Deserialize)]
pub(crate) struct ChannelQuery {
    #[serde(flatten)]
    page: PageQuery,
    r#type: Option<String>,
    provider: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct ParticipantQuery {
    #[serde(flatten)]
    page: PageQuery,
    r#type: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct HistoryQuery {
    #[serde(flatten)]
    page: PageQuery,
    before: Option<String>,
    after: Option<String>,
    reply_to_id: Option<String>,
    pinned: Option<bool>,
}

#[derive(Deserialize, laravel::validation::Validate)]
pub(crate) struct ChannelInput {
    name: String,
    description: Option<String>,
    r#type: Option<String>,
    #[serde(default)]
    member_ids: Vec<String>,
}

#[derive(Deserialize)]
pub(crate) struct PostInput {
    content: String,
    reply_to_id: Option<String>,
    #[serde(default)]
    attachment_ids: Vec<String>,
}

#[derive(Deserialize, laravel::validation::Validate)]
pub(crate) struct ReactionInput {
    emoji: String,
}

#[laravel::input]
#[validate(anyone)]
pub(crate) struct UploadInput {
    #[validate(required)]
    file: UploadedFile,
}

/// List workspace chat participants, preserving type filters across pages.
pub(crate) async fn list_people(
    workspace: AuthorizedWorkspace,
    query: Result<Query<ParticipantQuery>, QueryRejection>,
) -> laravel::Result<Json<CursorPage<Value>>> {
    let query = parse_query(query)?;
    let limit = query.page.limit()? as usize;
    if query
        .r#type
        .as_deref()
        .is_some_and(|kind| !matches!(kind, "human" | "agent"))
    {
        return Err(invalid("type", "Choose human or agent."));
    }
    let people = list_participants(workspace.scope())
        .await?
        .into_iter()
        .filter(|person| {
            query
                .r#type
                .as_ref()
                .is_none_or(|kind| kind == &person.kind)
        })
        .collect();
    let (people, meta) = pagination::page_by_id(
        people,
        |person| &person.id,
        limit,
        query.page.cursor.as_deref(),
    )?;
    Ok(Json(CursorPage {
        data: people.iter().map(resources::person).collect(),
        meta,
    }))
}

/// Page only the caller's readable conversations.
pub(crate) async fn list_channels(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    query: Result<Query<ChannelQuery>, QueryRejection>,
) -> laravel::Result<Json<CursorPage<Value>>> {
    let query = parse_query(query)?;
    let limit = query.page.limit()? as usize;
    let kind = query.r#type.as_deref().map(parse_kind).transpose()?;
    if query
        .provider
        .as_deref()
        .is_some_and(|value| !valid_reference(value))
    {
        return Err(invalid(
            "provider",
            "Enter an external provider of at most 255 characters.",
        ));
    }
    let access = ChatAccess::human(&workspace, principal.id());
    let rows = access
        .readable_channels(kind, query.provider.as_deref())
        .await?;
    let (rows, meta) =
        pagination::page_by_id(rows, |row| &row.id, limit, query.page.cursor.as_deref())?;
    let mut data = Vec::with_capacity(rows.len());
    for row in rows {
        data.push(resources::channel(&access, &row).await?);
    }
    Ok(Json(CursorPage { data, meta }))
}

/// Create a public or private channel and return its resource.
pub(crate) async fn create_channel(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Json(input): Json<ChannelInput>,
) -> laravel::Result<Created<Value>> {
    let kind = parse_kind(input.r#type.as_deref().unwrap_or("public"))?;
    let access = ChatAccess::human(&workspace, principal.id());
    let row = chat::create_channel(
        &access,
        &input.name,
        kind,
        input.description.as_deref(),
        &input.member_ids,
    )
    .await?;
    Ok(Created(resources::channel(&access, &row).await?))
}

/// Read one conversation without disclosing inaccessible IDs.
pub(crate) async fn get_channel(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(path): Params<ChannelPath>,
) -> laravel::Result<Json<Value>> {
    let access = ChatAccess::human(&workspace, principal.id());
    let row = access.readable_channel(&path.channel).await?;
    Ok(Json(resources::channel(&access, &row).await?))
}

/// Open the canonical conversation with the named workspace participant.
pub(crate) async fn open_direct(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(path): Params<ParticipantPath>,
) -> laravel::Result<Json<Value>> {
    let access = ChatAccess::human(&workspace, principal.id());
    let row = chat::open_direct(&access, &path.participant).await?;
    Ok(Json(resources::channel(&access, &row).await?))
}

/// Ensure membership through the governed join or invite operation.
pub(crate) async fn add_member(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(path): Params<MemberPath>,
) -> laravel::Result<Json<Value>> {
    let access = ChatAccess::human(&workspace, principal.id());
    let row = chat::join_channel(&access, &path.channel, &path.participant).await?;
    Ok(Json(json!({"user_id": row.user_id, "role": row.role})))
}

/// Remove the participant if authorized and present.
pub(crate) async fn remove_member(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(path): Params<MemberPath>,
) -> laravel::Result<NoContent> {
    let access = ChatAccess::human(&workspace, principal.id());
    chat::leave_channel(&access, &path.channel, &path.participant).await?;
    Ok(NoContent)
}

/// Store the caller's read marker.
pub(crate) async fn mark_read(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(path): Params<ChannelPath>,
) -> laravel::Result<NoContent> {
    let access = ChatAccess::human(&workspace, principal.id());
    chat::mark_read(&access, &path.channel).await?;
    Ok(NoContent)
}

/// List history, a reply thread, pins, or one side of a message anchor.
pub(crate) async fn list_messages(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(path): Params<ChannelPath>,
    query: Result<Query<HistoryQuery>, QueryRejection>,
) -> laravel::Result<Json<CursorPage<Value>>> {
    let query = parse_query(query)?;
    let limit = u64::from(query.page.limit()?);
    let cursor = query.page.cursor.as_deref();
    pagination::validate_history_cursor(cursor)?;
    if query.before.is_some() && query.after.is_some() {
        return Err(invalid("before", "Use before or after, rather than both."));
    }
    let anchor = query
        .before
        .as_deref()
        .map(|anchor| (anchor, true))
        .or_else(|| query.after.as_deref().map(|anchor| (anchor, false)));
    let access = ChatAccess::human(&workspace, principal.id());
    let page = chat::history(
        &access,
        &path.channel,
        query.reply_to_id.as_deref(),
        query.pinned,
        anchor,
        (limit, cursor),
    )
    .await?;
    let meta = pagination::metadata(&page);
    let mut data = Vec::with_capacity(page.items().len());
    for message in page.into_items() {
        data.push(resources::message(access.scope(), &message).await?);
    }
    Ok(Json(CursorPage { data, meta }))
}

/// Return one message after applying both parent scopes.
pub(crate) async fn get_message(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(path): Params<MessagePath>,
) -> laravel::Result<Json<Value>> {
    let access = ChatAccess::human(&workspace, principal.id());
    let row = chat::get_message(&access, &path.channel, &path.message).await?;
    Ok(Json(resources::message(access.scope(), &row).await?))
}

/// Post on behalf of the authenticated principal and claim staged attachments.
pub(crate) async fn post_message(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    events: Inject<EventLog>,
    Params(path): Params<ChannelPath>,
    body: Result<RawJson<PostInput>, JsonRejection>,
) -> laravel::Result<Created<Value>> {
    // Laravel normalizes blank strings to missing fields. Preserve exact
    // markdown here because an empty content string is valid with an upload.
    let RawJson(input) = body.map_err(|error| {
        let status = error.status();
        if status == StatusCode::UNPROCESSABLE_ENTITY {
            invalid("body", "Invalid message body.")
        } else {
            laravel::abort(status)
        }
    })?;
    let draft = MessageDraft::new(
        &input.content,
        input.reply_to_id.as_deref(),
        &input.attachment_ids,
    )
    .map_err(|error| invalid(error.field(), error.to_string()))?;
    let scope = workspace.scope();
    // Take workspace before channel, matching cancellation and completion.
    // A committed human post and its response tasks share one transaction.
    let (body, runs) = scope
        .serialize(async || {
            let row = Box::pin(chat::post_message(
                &events,
                MessageActor::Human {
                    workspace: &workspace,
                    principal: &principal,
                },
                &path.channel,
                draft,
            ))
            .await?;
            let runs = Box::pin(agent_runtime::plan_message_replies(
                &workspace, &principal, &row,
            ))
            .await?;
            let body = Box::pin(resources::message(scope, &row)).await?;
            Ok((body, runs))
        })
        .await?;
    for run in runs {
        // Reconciliation retries an unavailable queue from the committed run.
        let _ = agent_runtime::worker::ProcessAgentRun::publish(scope, run).await;
    }
    Ok(Created(body))
}

/// Compact an authorized channel using the same persisted state as runtime prompts.
pub(crate) async fn compact(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(path): Params<ChannelPath>,
) -> laravel::Result<Json<Value>> {
    let results = Box::pin(agent_runtime::compact_channel(
        &workspace,
        &principal,
        &path.channel,
    ))
    .await?;
    Ok(Json(json!({ "results": results })))
}

/// Move one authorized message into trash.
pub(crate) async fn delete_message(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    events: Inject<EventLog>,
    Params(path): Params<MessagePath>,
) -> laravel::Result<NoContent> {
    let access = ChatAccess::human(&workspace, principal.id());
    chat::delete_message(&events, &access, &path.channel, &path.message).await?;
    Ok(NoContent)
}

/// Create or return the duplicate-safe reaction on this message.
pub(crate) async fn add_reaction(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    events: Inject<EventLog>,
    Params(path): Params<MessagePath>,
    Json(input): Json<ReactionInput>,
) -> laravel::Result<Created<Value>> {
    let access = ChatAccess::human(&workspace, principal.id());
    let row =
        chat::add_reaction(&events, &access, &path.channel, &path.message, &input.emoji).await?;
    Ok(Created(resources::reaction(&row)))
}

/// Remove a reaction from the exact message in the path.
pub(crate) async fn remove_reaction(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    events: Inject<EventLog>,
    Params(path): Params<ReactionPath>,
) -> laravel::Result<NoContent> {
    let access = ChatAccess::human(&workspace, principal.id());
    chat::remove_reaction(
        &events,
        &access,
        &path.channel,
        &path.message,
        &path.reaction,
    )
    .await?;
    Ok(NoContent)
}

/// Pin one message and return its new resource state.
pub(crate) async fn pin_message(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    events: Inject<EventLog>,
    Params(path): Params<MessagePath>,
) -> laravel::Result<Json<Value>> {
    let access = ChatAccess::human(&workspace, principal.id());
    let row = chat::pin_message(&events, &access, &path.channel, &path.message, true).await?;
    Ok(Json(resources::message(access.scope(), &row).await?))
}

/// Remove the pin with an empty success response.
pub(crate) async fn unpin_message(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    events: Inject<EventLog>,
    Params(path): Params<MessagePath>,
) -> laravel::Result<NoContent> {
    let access = ChatAccess::human(&workspace, principal.id());
    chat::pin_message(&events, &access, &path.channel, &path.message, false).await?;
    Ok(NoContent)
}

/// Stage one file for the uploader in this channel.
pub(crate) async fn upload_attachment(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(path): Params<ChannelPath>,
    settings: Inject<crate::config::files::FileSettings>,
    Valid(input): Valid<UploadInput>,
) -> laravel::Result<Created<Value>> {
    let access = ChatAccess::human(&workspace, principal.id());
    let (row, file) = chat::stage_upload(&access, &path.channel, &input.file, &settings).await?;
    Ok(Created(resources::attachment(access.scope(), &row, &file)?))
}

/// Sign the precise download route and issuer after a current access check.
pub(crate) async fn attachment_link(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(path): Params<AttachmentPath>,
) -> laravel::Result<Json<Value>> {
    let access = ChatAccess::human(&workspace, principal.id());
    chat::resolve_attachment(&access, &path.channel, &path.attachment).await?;
    let expires = Timestamp::now() + Span::new().minutes(5);
    let url = laravel::url::temporary_signed_route(
        download_attachment,
        expires,
        [
            ("workspace", path.workspace.to_string()),
            ("channel", path.channel),
            ("attachment", path.attachment),
            ("issued_to", principal.id().to_owned()),
        ],
    )?;
    Ok(Json(json!({"url": url, "expires_at": expires.to_string()})))
}

/// Stream the attachment through a current channel check. A signed request
/// carries the subject and route within its signature, including the expiry.
pub(crate) async fn download_attachment(
    Params(path): Params<AttachmentPath>,
    settings: Inject<crate::config::files::FileSettings>,
    principal: Result<Principal, laravel::Error>,
    request: Request,
) -> laravel::Result<(HeaderMap, FileResponse)> {
    let query: BTreeMap<_, _> =
        url::form_urlencoded::parse(request.uri().query().unwrap_or_default().as_bytes()).collect();
    let (issuer, workspace) = if query.contains_key("signature") {
        if !query.contains_key("expires") || !request.has_valid_signature() {
            return Err(laravel::abort(403));
        }
        let issuer = query
            .get("issued_to")
            .ok_or_else(|| laravel::abort(403))?
            .to_string();
        let workspace = AuthorizedWorkspace::read_for_human(&issuer, path.workspace).await?;
        (issuer, workspace)
    } else {
        let principal = principal?;
        let workspace = AuthorizedWorkspace::read(&principal, path.workspace).await?;
        (principal.id().to_owned(), workspace)
    };
    let file = chat::resolve_attachment(
        &ChatAccess::human(&workspace, &issuer),
        &path.channel,
        &path.attachment,
    )
    .await?;
    let path = file.storage_path.as_deref().ok_or_else(not_found)?;
    let recorded = file.storage_disk.as_deref().ok_or_else(not_found)?;
    let disk = if file.workspace_disk_id.is_some() {
        crate::domains::files::file_disk(workspace.scope(), &settings, &file).await?
    } else {
        let disk = crate::domains::files::attachments::legacy_disk(
            workspace.scope(),
            crate::domains::files::attachments::Placement::Message,
            path,
            recorded,
        )
        .await?;
        storage::disk(&disk)?
    };
    let download = disk
        .download(path)?
        .name(file.name)
        .content_type("application/octet-stream");
    let headers = HeaderMap::from_iter([(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    )]);
    Ok((headers, download))
}

fn parse_query<T>(query: Result<Query<T>, QueryRejection>) -> laravel::Result<T> {
    query
        .map(|Query(query)| query)
        .map_err(|_| invalid("query", "One or more query parameters are invalid."))
}

fn parse_kind(kind: &str) -> laravel::Result<ChannelKind> {
    ChannelKind::from_storage(kind)
        .map_err(|_| invalid("type", "Choose a valid conversation type."))
}

fn valid_reference(value: &str) -> bool {
    !value.is_empty() && value.chars().count() <= 255 && !value.contains('\0')
}
