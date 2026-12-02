//! Routine definition editing, versioning and governed trash. Mutations
//! compose with the caller's workspace transaction and event log.

use laravel::{http::StatusCode, str::Uuid, time::Timestamp, validation::InvalidInput};
use opencompany_authz::{
    Effect,
    policy::{ActionClass, Preset, preset_gate},
};
use serde_json::{Map, Value};

use crate::{
    config::code::{Code, RUNTIME},
    http::api_v1::{ErrorCode, problem},
    models::{
        agents, global_tables,
        routines::{self, Routine},
        workspace_scope::{ScopedChanges, WorkspaceScope},
    },
};

use super::{event, invalid, ruby, schedule::occurrences};

/// A validated JSON change that preserves omitted fields and explicit nulls.
pub(crate) struct Change(Map<String, Value>);

impl Change {
    /// Validate the shape and report field errors before resolving assignments.
    pub(crate) fn parse(input: Value, creating: bool) -> laravel::Result<Self> {
        let Value::Object(input) = input else {
            return Err(invalid("body", "Supply the documented JSON object."));
        };
        let mut errors = InvalidInput::new();
        for (field, value) in &input {
            let valid = match field.as_str() {
                "description" => {
                    value.is_null()
                        || value
                            .as_str()
                            .is_some_and(|s| !s.contains('\0') && s.chars().count() <= 10000)
                }
                "name" | "agent_id" => text(value, 255),
                "cron_expression" => {
                    text(value, 255)
                        && value
                            .as_str()
                            .is_some_and(|cron| calendar::RecurrenceRule::parse(cron).is_ok())
                }
                "timezone" => {
                    text(value, 255)
                        && value
                            .as_str()
                            .is_some_and(|zone| jiff::tz::TimeZone::get(zone).is_ok())
                }
                "instructions" => text(value, 10_000),
                "script" => value
                    .as_str()
                    .is_some_and(|s| !s.trim().is_empty() && s.len() <= ruby::SOURCE_LIMIT),
                "mode" => matches!(value.as_str(), Some("act" | "read_only")),
                "notify" => matches!(value.as_str(), Some("always" | "if_new" | "on_failure")),
                "kind" => matches!(value.as_str(), Some("agent" | "script")),
                "keep_history" => value.is_boolean(),
                "is_active" => !creating && value.is_boolean(),
                _ => false,
            };
            if !valid {
                errors.add(
                    field.as_str(),
                    "The field does not match the documented input.",
                );
            }
        }
        let change = Self(input);
        if creating {
            for field in ["name", "agent_id", "cron_expression"] {
                if !change.0.contains_key(field) {
                    errors.add(field, "This field is required.");
                }
            }
        }
        let source = match change.string("kind").or(creating.then_some("agent")) {
            Some("agent") => Some("instructions"),
            Some("script") => Some("script"),
            _ => None,
        };
        if let Some(field) = source
            && !change.0.contains_key(field)
        {
            errors.add(
                field,
                "This field is required for the selected routine kind.",
            );
        }
        if errors.is_empty() {
            Ok(change)
        } else {
            Err(errors.into())
        }
    }

    fn string(&self, field: &str) -> Option<&str> {
        self.0.get(field).and_then(Value::as_str)
    }

    fn boolean(&self, field: &str) -> Option<bool> {
        self.0.get(field).and_then(Value::as_bool)
    }

    /// Validate the assignment before looking up an idempotency receipt.
    pub(crate) async fn validate_agent(&self, scope: &WorkspaceScope) -> laravel::Result<()> {
        if let Some(id) = self.string("agent_id")
            && agents::find_agent(scope, id).await?.is_none()
        {
            return Err(laravel::abort(404));
        }
        Ok(())
    }
}

fn text(value: &Value, max: usize) -> bool {
    value
        .as_str()
        .is_some_and(|s| !s.trim().is_empty() && !s.contains('\0') && s.chars().count() <= max)
}

/// Reject writes to registry-managed definitions even when visible.
pub(crate) fn editable(routine: &Routine) -> laravel::Result<()> {
    if routine.kind == "builtin" {
        return Err(invalid(
            "routine",
            "Built-in routines are managed by OpenCompany.",
        ));
    }
    Ok(())
}

/// Apply an initial definition or locked update. Syntax admission and immutable
/// history commit with the edited row. Schedule edits keep the source version.
pub(crate) async fn save(
    scope: &WorkspaceScope,
    actor: &str,
    change: &Change,
    id: Option<&str>,
) -> laravel::Result<Routine> {
    let current = if let Some(id) = id {
        let row = locked(scope, id, false).await?;
        editable(&row)?;
        Some(row)
    } else {
        None
    };
    change.validate_agent(scope).await?;
    let old = current.as_ref();
    let name = change
        .string("name")
        .or_else(|| old.map(|r| r.name.as_str()))
        .unwrap_or_default();
    let kind = change
        .string("kind")
        .or_else(|| old.map(|r| r.kind.as_str()))
        .unwrap_or("agent");
    let cron = change
        .string("cron_expression")
        .or_else(|| old.map(|r| r.cron_expression.as_str()))
        .unwrap_or_default();
    let zone = change
        .string("timezone")
        .or_else(|| old.map(|r| r.timezone.as_str()))
        .unwrap_or("UTC");
    let active = change
        .boolean("is_active")
        .or_else(|| old.map(|r| r.is_active))
        .unwrap_or(true);
    let next = if old.is_none()
        || change.0.contains_key("cron_expression")
        || change.0.contains_key("timezone")
        || (active && old.is_some_and(|r| !r.is_active))
    {
        let [next, ..] = occurrences::<5>(cron, zone, Timestamp::now())?;
        Some(next)
    } else {
        old.and_then(|r| r.next_run_at)
    };
    let mut changes = ScopedChanges::default()
        .set(Routine::name, name)?
        .set(Routine::kind, kind)?
        .set(Routine::cron_expression, cron)?
        .set(Routine::timezone, zone)?
        .set(Routine::is_active, active)?
        .set(Routine::next_run_at, next)?;
    if old.is_none() {
        changes = changes.set(Routine::created_by_id, actor)?;
    }
    if let Some(agent) = change.string("agent_id") {
        changes = changes.set(Routine::agent_id, agent)?;
        // A newly assigned agent should not inherit the previous agent's output history.
        if old.is_some_and(|r| r.agent_id.as_deref() != Some(agent)) {
            changes = changes.set(Routine::channel_id, None::<String>)?;
        }
    }
    if let Some(mode) = change.string("mode") {
        changes = changes.set(Routine::mode, mode)?;
    }
    if let Some(notify) = change.string("notify") {
        changes = changes.set(Routine::notify, notify)?;
    }
    if let Some(history) = change.boolean("keep_history") {
        changes = changes.set(Routine::keep_history, history)?;
    }
    if let Some(description) = change.0.get("description") {
        changes = changes.set(
            Routine::description,
            description.as_str().map(str::to_owned),
        )?;
    }
    if change.boolean("is_active") == Some(true) {
        changes = changes.set(Routine::consecutive_failures, 0)?;
    }
    let instructions = change
        .string("instructions")
        .or_else(|| old.and_then(|r| r.instructions.as_deref()));
    let source_changed = if kind == "script" {
        if let Some(source) = change.string("script") {
            let admitted = ruby::Admission::validate(source.to_owned()).await?;
            changes = changes
                .set(Routine::script, admitted.source)?
                .set(Routine::script_runtime, RUNTIME)?
                .set(Routine::script_digest, admitted.source_digest)?
                .set(Routine::script_engine_digest, admitted.engine_digest)?
                .set(Routine::script_validated_at, admitted.validated_at)?;
        } else if active {
            let engine = laravel::resolve::<Code>()
                .await?
                .verified()
                .await
                .ok()
                .map(|(_, hash)| hash);
            if !old
                .zip(engine.as_deref())
                .is_some_and(|(r, hash)| ruby::matches(r, hash))
            {
                return Err(invalid(
                    "script",
                    "Validate the Ruby body with the installed engine before enabling it.",
                ));
            }
        }
        change
            .string("script")
            .is_some_and(|source| old.and_then(|r| r.script.as_deref()) != Some(source))
    } else {
        if let Some(instructions) = instructions {
            changes = changes.set(Routine::instructions, instructions)?;
        } else {
            return Err(invalid(
                "instructions",
                "Instructions are required for an agent routine.",
            ));
        }
        changes = changes.set(Routine::script_runtime, None::<String>)?;
        old.and_then(|r| r.instructions.as_deref()) != instructions
    };
    if let Some(old) = old
        && (source_changed || old.kind != kind)
    {
        changes = changes.set(Routine::version, old.version.saturating_add(1))?;
    }
    let id = id.map_or_else(|| Uuid::new_v4().to_string(), str::to_owned);
    let saved = routines::save(scope, &id, changes, old.is_none()).await?;
    routines::archive_source(scope, &saved).await?;
    event(
        scope,
        if old.is_none() {
            "routine.created"
        } else {
            "routine.updated"
        },
        Some(actor),
        &id,
    )
    .await?;
    Ok(saved)
}

/// Acquire the update lock before checking lifecycle, so edits, tick and trash
/// cannot operate on different versions of the same definition.
pub(crate) async fn locked(
    scope: &WorkspaceScope,
    id: &str,
    trashed: bool,
) -> laravel::Result<Routine> {
    routines::find(scope, id, true)
        .await?
        .filter(|r| r.deleted_at.is_some() == trashed)
        .ok_or_else(|| laravel::abort(404))
}

/// The supported lifecycle transitions, each with its own preset gate.
#[derive(Clone, Copy)]
pub(crate) enum TrashAction {
    Delete,
    Restore,
    Purge,
}

/// Mutate an authorized definition and record the result in the current transaction.
pub(crate) async fn mutate_trash(
    scope: &WorkspaceScope,
    actor: &str,
    preset: Preset,
    id: &str,
    action: TrashAction,
) -> laravel::Result<()> {
    let row = locked(scope, id, !matches!(action, TrashAction::Delete)).await?;
    editable(&row)?;
    let gate = match action {
        TrashAction::Delete => ActionClass::Delete,
        TrashAction::Restore => ActionClass::ReversibleEdit,
        TrashAction::Purge => ActionClass::Purge,
    };
    if preset_gate(gate, preset) != Effect::Allow {
        return Err(problem(
            StatusCode::FORBIDDEN,
            ErrorCode::ApprovalRequired,
            "This routine change requires approval.",
        ));
    }
    let changes = ScopedChanges::default();
    let kind = match action {
        TrashAction::Delete => {
            routines::save(
                scope,
                id,
                changes.set(Routine::deleted_at, Timestamp::now())?,
                false,
            )
            .await?;
            "routine.delete"
        }
        TrashAction::Restore => {
            let [next] = occurrences(&row.cron_expression, &row.timezone, Timestamp::now())?;
            routines::save(
                scope,
                id,
                changes
                    .set(Routine::deleted_at, None::<Timestamp>)?
                    .set(Routine::next_run_at, next)?,
                false,
            )
            .await?;
            "routine.restore"
        }
        TrashAction::Purge => {
            routines::purge(scope, id).await?;
            "routine.purge"
        }
    };
    event(scope, kind, Some(actor), id).await
}

/// Apply automatic retention only where the current preset permits purge.
/// Lock and recheck a candidate against concurrent restoration.
pub(crate) async fn purge_expired() -> laravel::Result<()> {
    let cutoff = Timestamp::from_second(Timestamp::now().as_second() - 30 * 86_400)?;
    for workspace in global_tables::routine_retention_workspaces(cutoff).await? {
        let scope = WorkspaceScope::new(workspace);
        let policy = global_tables::scoped_workspace_policy(&scope).await?;
        if preset_gate(ActionClass::Purge, policy.preset) != Effect::Allow {
            continue;
        }
        for id in routines::expired(&scope, cutoff).await? {
            scope
                .serialize(async || {
                    let Some(row) = routines::find(&scope, &id, true).await? else {
                        return Ok(());
                    };
                    let policy = global_tables::scoped_workspace_policy(&scope).await?;
                    if row.kind != "builtin"
                        && row.deleted_at.is_some_and(|date| date <= cutoff)
                        && preset_gate(ActionClass::Purge, policy.preset) == Effect::Allow
                    {
                        routines::purge(&scope, &id).await?;
                        event(&scope, "routine.purge", None, &id).await?;
                    }
                    Ok(())
                })
                .await?;
        }
    }
    Ok(())
}
