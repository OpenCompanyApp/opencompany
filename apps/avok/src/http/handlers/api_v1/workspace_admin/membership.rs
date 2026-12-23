//! Human membership administration, directed invitations and workspace profile.

use laravel::{
    Result,
    container::Inject,
    crypt::Encrypter,
    http::{Json, Request, Response, StatusCode},
    str::Uuid,
    time::ToSpan,
    validation::InvalidInput,
};
use opencompany_authz::facts::{Context, Facts, MemberRole, Resource, ResourceKind};
use serde_json::{Value, json};

use super::{Path, authorize, cursor, invalid, object, paged, uuid};
use crate::{
    domains::{events::EventAudience, workspace_admin as admin},
    http::{
        api_v1::{CursorPage, ErrorCode, problem},
        auth::{AuthorizedWorkspace, Principal},
        handlers::{
            api_v1::{identity, replay, workspaces},
            spa::Spa,
        },
    },
    models::{
        global_tables,
        workspace_admin::membership::{
            self, INVITATION_TTL_HOURS, Invitation, Member, ProfilePatch, RosterEntry,
        },
        workspace_scope::WorkspaceScope,
    },
};

/// Read the tenant roster. Viewers retain workspace read access.
pub(crate) async fn members(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    request: Request,
) -> Result<Json<CursorPage<RosterEntry>>> {
    authorize(&workspace, &principal, "workspace.read").await?;
    let (page, _) = cursor(&request)?;
    let mut page = membership::members(
        workspace.scope(),
        page.validated_limit()?,
        page.cursor.as_deref(),
    )
    .await?;
    let owner = workspace.facts().workspace.owner_id.as_deref();
    let mut data = Vec::with_capacity(page.data.len());
    for row in std::mem::take(&mut page.data) {
        data.push(membership::roster_entry(workspace.scope(), row, owner).await?);
    }
    Ok(paged(page, data))
}

/// Read one membership through the scoped roster.
pub(crate) async fn member(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    path: Path,
) -> Result<Json<RosterEntry>> {
    authorize(&workspace, &principal, "workspace.read").await?;
    let row = target(&workspace, uuid(&path, "member")?).await?;
    Ok(Json(
        membership::roster_entry(
            workspace.scope(),
            row,
            workspace.facts().workspace.owner_id.as_deref(),
        )
        .await?,
    ))
}

/// A membership resource must be resolved before running target-specific rules.
async fn target(workspace: &AuthorizedWorkspace, id: Uuid) -> Result<Member> {
    workspace
        .scope()
        .find(id)
        .await?
        .ok_or_else(|| laravel::abort(404))
}

/// Resolve the target against the workspace policy snapshot.
fn member_facts(workspace: &AuthorizedWorkspace, member: &Member) -> Facts {
    let mut facts = workspace.facts().clone();
    facts.resource = Some(Resource {
        id: member.id.to_string(),
        workspace_id: Some(member.workspace_id.to_string()),
        kind: ResourceKind::Member {
            user_id: Some(member.user_id.clone()),
            role: Some(role_value(&member.role).unwrap_or(MemberRole::Unknown)),
        },
    });
    facts
}

/// Validate a role accepted by the roster and invitation APIs. Ownership
/// belongs to the workspace root and cannot be assigned through either API.
fn role_value(value: &str) -> Option<MemberRole> {
    match value {
        "admin" => Some(MemberRole::Admin),
        "approver" => Some(MemberRole::Approver),
        "member" => Some(MemberRole::Member),
        "viewer" => Some(MemberRole::Viewer),
        _ => None,
    }
}

/// Apply a role change and its audit entry together. Read the previous role
/// while the mutation is serialized so the transition describes committed state.
pub(crate) async fn update_member(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    path: Path,
    request: Request,
) -> Result<Json<RosterEntry>> {
    let id = uuid(&path, "member")?;
    let body = object(&request)?;
    let value = body
        .get("role")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("role", "Choose a workspace member role."))?;
    let role =
        role_value(value).ok_or_else(|| invalid("role", "Choose a workspace member role."))?;
    let row = target(&workspace, id).await?;
    let mut facts = member_facts(&workspace, &row);
    facts.context = Context::MemberUpdateRole { role: Some(role) };
    admin::authorize(&workspace, &principal, "member.update_role", &facts).await?;
    let scope = workspace.scope();
    scope
        .serialize(async || {
            let before = target(&workspace, id).await?;
            let row = membership::set_role(scope, id, value).await?;
            admin::change(
                &workspace,
                &principal,
                "member.role.change",
                "member",
                &id.to_string(),
                json!({"user_id":before.user_id, "before":before.role, "after":value}),
            )
            .await?;
            Ok(Json(
                membership::roster_entry(
                    scope,
                    row,
                    workspace.facts().workspace.owner_id.as_deref(),
                )
                .await?,
            ))
        })
        .await
}

/// Remove a scoped membership with its personal tokens and audit the removed
/// role atomically.
pub(crate) async fn remove_member(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    path: Path,
) -> Result<StatusCode> {
    let id = uuid(&path, "member")?;
    let row = target(&workspace, id).await?;
    admin::authorize(
        &workspace,
        &principal,
        "member.remove",
        &member_facts(&workspace, &row),
    )
    .await?;
    let scope = workspace.scope();
    scope
        .serialize(async || {
            let row = target(&workspace, id).await?;
            membership::remove(scope, id).await?;
            global_tables::revoke_member_tokens(scope, &row.user_id).await?;
            admin::change(
                &workspace,
                &principal,
                "member.remove",
                "member",
                &id.to_string(),
                json!({"user_id":row.user_id, "before":row.role}),
            )
            .await?;
            Ok(StatusCode::NO_CONTENT)
        })
        .await
}

/// Preserve the real issue time and expiry while keeping the bearer token private.
fn invitation(row: &Invitation) -> Result<Value> {
    Ok(json!({
        "id":row.id, "email":row.email, "role":row.role, "inviter_id":row.inviter_id,
        "created_at":row.created_at, "expires_at":row.created_at.checked_add(INVITATION_TTL_HOURS.hours())?,
    }))
}

/// Pending invitation list, without acceptance URLs or tokens.
pub(crate) async fn invitations(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    request: Request,
) -> Result<Json<CursorPage<Value>>> {
    authorize(&workspace, &principal, "settings.read").await?;
    let (page, _) = cursor(&request)?;
    let page = membership::invitations(
        workspace.scope(),
        page.validated_limit()?,
        page.cursor.as_deref(),
    )
    .await?;
    let data = page
        .data
        .iter()
        .map(invitation)
        .collect::<Result<Vec<_>>>()?;
    Ok(paged(page, data))
}

/// The requested role is an authorization fact for both issuance and revocation.
async fn invite_policy(
    workspace: &AuthorizedWorkspace,
    principal: &Principal,
    role: Option<MemberRole>,
) -> Result<()> {
    let mut facts = workspace.facts().clone();
    facts.context = Context::MemberUpdateRole { role };
    admin::authorize(workspace, principal, "member.invite", &facts).await
}

/// Issue one directed acceptance URL. Replay receipts retain only ciphertext.
pub(crate) async fn issue_invitation(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    spa: Inject<Spa>,
    request: Request,
) -> Result<Response> {
    let body = object(&request)?;
    let email = body
        .get("email")
        .and_then(Value::as_str)
        .and_then(|email| identity::email(email, false).ok());
    let role = body.get("role").map_or(Some("member"), Value::as_str);
    let parsed = role.and_then(role_value);
    let mut errors = InvalidInput::new();
    if email.is_none() {
        errors.add("email", "Enter a valid email address.");
    }
    if parsed.is_none() {
        errors.add("role", "Choose a workspace member role.");
    }
    let (Some(email), Some(role), Some(parsed)) = (email, role, parsed) else {
        return Err(errors.into());
    };
    let email = email.to_lowercase();
    invite_policy(&workspace, &principal, Some(parsed)).await?;
    let scope = workspace.scope();
    let encrypter = Encrypter::from_config(&laravel::config().app)?;
    let payload = json!({"email":email, "role":role});
    let (_, Json(receipt)) = replay::command(scope, principal.id(), &request, &payload, || {
        Box::pin(async {
            scope
                .serialize(async || {
                    if let Some(message) = membership::invitation_conflict(scope, &email).await? {
                        return Err(problem(StatusCode::CONFLICT, ErrorCode::Conflict, message));
                    }
                    let token = laravel::str::random(64);
                    let row =
                        membership::issue(scope, &email, role, principal.id(), &token).await?;
                    admin::change(
                        &workspace,
                        &principal,
                        "member.invitation.issue",
                        "invitation",
                        &row.id.to_string(),
                        json!({"role":role}),
                    )
                    .await?;
                    let mut resource = invitation(&row)?;
                    resource["acceptance_url"] = json!(format!(
                        "{}{}/invite/{token}",
                        laravel::config().app.url.trim_end_matches('/'),
                        spa.base_path().trim_end_matches('/')
                    ));
                    let encrypted =
                        encrypter
                            .encrypt_string(&resource.to_string())
                            .map_err(|_| {
                                laravel::Error::msg(
                                    "The invitation receipt could not be encrypted.",
                                )
                            })?;
                    Ok((
                        StatusCode::CREATED,
                        Json(json!({"encrypted_result":encrypted})),
                    ))
                })
                .await
        })
    })
    .await?;
    let plain = receipt["encrypted_result"]
        .as_str()
        .and_then(|value| encrypter.decrypt_string(value).ok())
        .ok_or_else(|| laravel::Error::msg("The invitation receipt could not be decrypted."))?;
    let data: Value = serde_json::from_str(&plain)?;
    use laravel::http::IntoResponse;
    Ok((
        StatusCode::CREATED,
        [("cache-control", "no-store")],
        Json(data),
    )
        .into_response())
}

/// Lock the pending invitation before deleting so a successful concurrent
/// acceptance cannot be revoked. The lock order matches identity redemption.
pub(crate) async fn revoke_invitation(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    path: Path,
) -> Result<StatusCode> {
    let scope = workspace.scope();
    let id = uuid(&path, "invitation")?;
    let row = membership::pending(scope, id).await?;
    invite_policy(&workspace, &principal, role_value(&row.role)).await?;
    WorkspaceScope::transaction(|| {
        Box::pin(async {
            membership::revoke(scope, id).await?;
            admin::change(
                &workspace,
                &principal,
                "member.invitation.revoke",
                "invitation",
                &id.to_string(),
                Value::Null,
            )
            .await?;
            Ok(StatusCode::NO_CONTENT)
        })
    })
    .await
}

/// Return both the nullable override and the effective policy preset.
pub(crate) async fn profile(
    workspace: AuthorizedWorkspace,
    principal: Principal,
) -> Result<Json<Value>> {
    authorize(&workspace, &principal, "settings.read").await?;
    Ok(Json(membership::profile(workspace.scope()).await?))
}

/// Update profile metadata and audit only real preset changes. Existing grants
/// are independent policy inputs and untouched when default gates change.
pub(crate) async fn update_profile(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    request: Request,
) -> Result<Json<Value>> {
    authorize(&workspace, &principal, "settings.update").await?;
    let mut body = object(&request)?;
    let mut field = |key, max| -> Result<Option<String>> {
        body.remove(key)
            .map(|value| {
                let value = value
                    .as_str()
                    .ok_or_else(|| invalid(key, "Enter a string."))?;
                Ok(identity::name(key, value, max)?.to_owned())
            })
            .transpose()
    };
    let patch = ProfilePatch {
        name: field("name", 255)?,
        slug: field("slug", 255)?,
        icon: field("icon", 100)?,
        color: field("color", 100)?,
        preset: body
            .remove("governance_preset")
            .map(|value| match value {
                Value::Null => Ok(None),
                Value::String(preset)
                    if matches!(preset.as_str(), "personal" | "team" | "company") =>
                {
                    Ok(Some(preset))
                }
                _ => Err(invalid(
                    "governance_preset",
                    "Choose personal, team or company.",
                )),
            })
            .transpose()?,
    };
    if let Some(slug) = &patch.slug
        && slug.split('-').any(|part| {
            part.is_empty()
                || !part
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        })
    {
        return Err(invalid(
            "slug",
            "Use lowercase letters, digits and hyphens.",
        ));
    }
    let scope = workspace.scope();
    scope
        .serialize(async || {
            let before = membership::profile_row(scope).await?.governance_preset;
            let change = patch.preset.clone().filter(|after| *after != before);
            membership::update_profile(scope, patch)
                .await
                .map_err(workspaces::workspace_conflict)?;
            if let Some(after) = change {
                let action = "workspace.governance_preset_changed";
                let details = json!({"from":before, "to":after});
                admin::change(
                    &workspace,
                    &principal,
                    action,
                    "workspace",
                    &scope.id().to_string(),
                    details.clone(),
                )
                .await?;
                admin::event(
                    &workspace,
                    &principal,
                    action,
                    details,
                    EventAudience::Internal,
                )
                .await?;
            }
            Ok(Json(membership::profile(scope).await?))
        })
        .await
}
