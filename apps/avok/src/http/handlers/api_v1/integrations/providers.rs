//! Settings and credential aliases for the AI, web and chat provider catalogs.

use crate::domains::integrations::{codex::Codex, other_providers};
use laravel::{
    container::Inject,
    http::{Json, Request, StatusCode},
    routing::Params,
};
use opencompany_ai::AuthMode;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    domains::integrations::{
        authorize, invalid,
        providers::{self, AiSettings, Definition},
    },
    http::{
        api_v1::CursorPage,
        auth::{AuthorizedWorkspace, Principal},
    },
    models::integrations::settings,
};

use super::{input, page::page, parse};

#[derive(Deserialize)]
pub(crate) struct Target {
    provider: String,
}

#[derive(Deserialize)]
pub(crate) struct AliasTarget {
    provider: String,
    alias: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewAccount {
    alias: String,
}

#[derive(Clone, Copy)]
enum Kind {
    Ai,
    Web,
    Chat,
}

impl Kind {
    fn from_request(request: &Request) -> laravel::Result<Self> {
        match request
            .path()
            .split('/')
            .filter(|part| !part.is_empty())
            .nth(4)
        {
            Some("ai-providers") => Ok(Self::Ai),
            Some("web-providers") => Ok(Self::Web),
            Some("chat-providers") => Ok(Self::Chat),
            _ => Err(laravel::abort(404)),
        }
    }

    fn definitions(self, ai: &AiSettings) -> Vec<Definition<'_>> {
        match self {
            Self::Ai => ai.catalog.providers().map(providers::definition).collect(),
            Self::Web => ai
                .web
                .entries()
                .filter_map(other_providers::web_definition)
                .collect(),
            Self::Chat => ai.chat.definitions().collect(),
        }
    }

    fn find<'a>(self, ai: &'a AiSettings, id: &str) -> laravel::Result<Definition<'a>> {
        self.definitions(ai)
            .into_iter()
            .find(|definition| definition.id == id)
            .ok_or_else(|| laravel::abort(404))
    }
}

/// List canonical provider IDs in the selected catalog, with a stable cursor.
pub(crate) async fn index(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    ai: Inject<AiSettings>,
    codex: Inject<Codex>,
    request: Request,
) -> laravel::Result<Json<CursorPage<Value>>> {
    authorize(&workspace, &principal, "settings.read")?;
    let kind = Kind::from_request(&request)?;
    let entries = page(
        &request,
        kind.definitions(&ai),
        |definition| definition.id.to_owned(),
        |id| kind.find(&ai, id).is_ok(),
    )?;
    let mut data = Vec::with_capacity(entries.data.len());
    for definition in entries.data {
        let row = settings::provider_settings(workspace.scope(), definition.id).await?;
        data.push(describe(kind, &ai, &definition, row.as_ref(), &codex).await?);
    }
    Ok(Json(CursorPage {
        data,
        meta: entries.meta,
    }))
}

/// Describe one provider and its selected workspace account.
pub(crate) async fn show(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    ai: Inject<AiSettings>,
    codex: Inject<Codex>,
    Params(target): Params<Target>,
    request: Request,
) -> laravel::Result<Json<Value>> {
    authorize(&workspace, &principal, "settings.read")?;
    let kind = Kind::from_request(&request)?;
    let definition = kind.find(&ai, &target.provider)?;
    let alias = query_alias(&request)?;
    let row = providers::selected(workspace.scope(), definition.id, alias.as_deref()).await?;
    Ok(Json(
        describe(kind, &ai, &definition, row.as_ref(), &codex).await?,
    ))
}

/// Apply only the fields declared by this provider.
pub(crate) async fn patch(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    ai: Inject<AiSettings>,
    codex: Inject<Codex>,
    Params(target): Params<Target>,
    request: Request,
) -> laravel::Result<Json<Value>> {
    authorize(&workspace, &principal, "settings.update")?;
    let kind = Kind::from_request(&request)?;
    let definition = kind.find(&ai, &target.provider)?;
    let alias = query_alias(&request)?;
    let row = providers::save(
        workspace.scope(),
        &definition,
        alias.as_deref(),
        parse(input(&request, false)?)?,
    )
    .await?;
    Ok(Json(
        describe(kind, &ai, &definition, Some(&row), &codex).await?,
    ))
}

/// List the aliases belonging to this provider and workspace.
pub(crate) async fn accounts(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    ai: Inject<AiSettings>,
    Params(target): Params<Target>,
    request: Request,
) -> laravel::Result<Json<CursorPage<Value>>> {
    authorize(&workspace, &principal, "settings.read")?;
    let definition = Kind::from_request(&request)?.find(&ai, &target.provider)?;
    let rows = page(
        &request,
        settings::accounts(workspace.scope(), definition.id).await?,
        |row| row.account_alias.clone(),
        |alias| providers::valid_alias(alias, true),
    )?;
    let data = rows
        .data
        .iter()
        .map(providers::account_resource)
        .collect::<laravel::Result<_>>()?;
    Ok(Json(CursorPage {
        data,
        meta: rows.meta,
    }))
}

/// Create one replayable named credential slot.
pub(crate) async fn create_account(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    ai: Inject<AiSettings>,
    Params(target): Params<Target>,
    request: Request,
) -> laravel::Result<(StatusCode, Json<Value>)> {
    authorize(&workspace, &principal, "settings.update")?;
    let definition = Kind::from_request(&request)?.find(&ai, &target.provider)?;
    let NewAccount { alias } = parse(input(&request, false)?)?;
    if !providers::valid_alias(&alias, false) {
        return Err(invalid(
            "alias",
            "Use 1 to 32 lowercase letters, digits or underscores.",
        ));
    }
    let scope = workspace.scope();
    let result = super::idempotent(
        scope,
        &principal,
        &request,
        &json!({"alias": alias}),
        (StatusCode::CREATED, 86400),
        async || providers::create_account(scope, definition.id, &alias).await,
    )
    .await?;
    Ok((StatusCode::CREATED, Json(result)))
}

/// Remove only a named credential in the active workspace.
pub(crate) async fn remove_account(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    ai: Inject<AiSettings>,
    Params(target): Params<AliasTarget>,
    request: Request,
) -> laravel::Result<StatusCode> {
    authorize(&workspace, &principal, "settings.update")?;
    let definition = Kind::from_request(&request)?.find(&ai, &target.provider)?;
    providers::change_account(workspace.scope(), definition.id, &target.alias, true).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Promote a workspace-local named credential.
pub(crate) async fn set_default(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    ai: Inject<AiSettings>,
    Params(target): Params<AliasTarget>,
    request: Request,
) -> laravel::Result<StatusCode> {
    authorize(&workspace, &principal, "settings.update")?;
    let definition = Kind::from_request(&request)?.find(&ai, &target.provider)?;
    providers::change_account(workspace.scope(), definition.id, &target.alias, false).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Expose only installation connection presence in the ordinary directory.
async fn describe(
    kind: Kind,
    ai: &AiSettings,
    definition: &Definition<'_>,
    row: Option<&settings::ProviderSettings>,
    codex: &Codex,
) -> laravel::Result<Value> {
    let installation = match kind {
        Kind::Ai => {
            let provider = ai
                .catalog
                .provider(definition.id)
                .ok_or_else(|| laravel::abort(404))?;
            ai.installation(provider, row)?
        }
        Kind::Web | Kind::Chat => Default::default(),
    };
    let mut resource = providers::resource(definition, row, installation)?;
    if definition
        .fields
        .iter()
        .any(|field| field.kind == "oauth_connect")
    {
        let (configured, enabled) = codex.presence().await?;
        resource["configured"] = json!(configured);
        resource["enabled"] = json!(enabled);
        resource["credentials"]["oauth"] = json!(configured);
    }
    Ok(resource)
}

fn query_alias(request: &Request) -> laravel::Result<Option<String>> {
    let query = request.uri().query().unwrap_or_default();
    let alias = url::form_urlencoded::parse(query.as_bytes())
        .find(|(key, _)| key == "account")
        .map(|(_, value)| value.into_owned());
    if alias
        .as_deref()
        .is_some_and(|alias| !providers::valid_alias(alias, false))
    {
        return Err(invalid(
            "account",
            "Use 1 to 32 lowercase letters, digits or underscores.",
        ));
    }
    Ok(alias)
}

/// Check a provider with request-local draft values and fixed upstream errors.
pub(crate) async fn check(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    ai: Inject<AiSettings>,
    codex: Inject<Codex>,
    Params(target): Params<Target>,
    request: Request,
) -> laravel::Result<StatusCode> {
    authorize(&workspace, &principal, "settings.update")?;
    let kind = Kind::from_request(&request)?;
    let definition = kind.find(&ai, &target.provider)?;
    let alias = query_alias(&request)?;
    let patch: providers::Patch = parse(input(&request, true)?)?;
    let scope = workspace.scope();
    match kind {
        Kind::Ai => {
            let provider = ai
                .catalog
                .provider(definition.id)
                .ok_or_else(|| laravel::abort(404))?;
            if provider.auth == AuthMode::Oauth {
                codex.authorize(&workspace, &principal).await?;
            }
            ai.check(scope, provider, alias.as_deref(), patch, &*codex)
                .await?;
        }
        Kind::Web | Kind::Chat => {
            let row = providers::selected(scope, definition.id, alias.as_deref()).await?;
            let config = providers::merge(&definition, row.as_ref(), patch.config)?;
            if matches!(kind, Kind::Web) {
                other_providers::required(&definition, &config)?;
            } else {
                ai.chat.check(&definition, &config).await?;
            }
        }
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Discover provider models once for this intent and preserve the snapshot on retry.
pub(crate) async fn discover(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    ai: Inject<AiSettings>,
    codex: Inject<Codex>,
    Params(target): Params<Target>,
    request: Request,
) -> laravel::Result<Json<Value>> {
    authorize(&workspace, &principal, "settings.update")?;
    let provider = ai
        .catalog
        .provider(&target.provider)
        .filter(|provider| provider.id == target.provider)
        .ok_or_else(|| laravel::abort(404))?;
    if provider.auth == AuthMode::Oauth {
        codex.authorize(&workspace, &principal).await?;
    }
    let scope = workspace.scope();
    let output = super::idempotent(
        scope,
        &principal,
        &request,
        &json!({}),
        (StatusCode::OK, 86400),
        || async { providers::discover(&ai, &*codex, scope, provider).await },
    )
    .await?;
    Ok(Json(output))
}
