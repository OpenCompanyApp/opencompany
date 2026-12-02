//! Routine API projections. Related agents are loaded inside the same tenant.

use laravel::time::Timestamp;
use serde_json::{Value, json};

use crate::{
    config::code::RUNTIME,
    models::{
        agents,
        routines::{RevisionSummary, Routine, ScriptRevision},
        runtime::RunTask,
        workspace_scope::WorkspaceScope,
    },
};

/// Definition including the PHP-compatible source version and schedule fields.
pub(super) async fn routine(scope: &WorkspaceScope, row: &Routine) -> laravel::Result<Value> {
    let agent = match row.agent_id.as_deref() {
        Some(id) => agents::find_agent(scope, id)
            .await?
            .map(|agent| json!({"id": agent.id, "name": agent.name})),
        None => None,
    };
    Ok(json!({
        "id": row.id, "name": row.name, "description": row.description, "kind": row.kind,
        "built_in_key": row.built_in_key, "agent": agent, "instructions": row.instructions,
        "script": row.script, "script_runtime": row.script_runtime,
        "script_requires_validation": row.kind == "script" && row.script_runtime.as_deref() != Some(RUNTIME),
        "script_digest": row.script_digest, "script_engine_digest": row.script_engine_digest,
        "script_validated_at": time(row.script_validated_at), "version": row.version,
        "mode": row.mode, "notify": row.notify, "cron_expression": row.cron_expression,
        "timezone": row.timezone, "is_active": row.is_active, "last_run_at": time(row.last_run_at),
        "next_run_at": time(row.next_run_at), "run_count": row.run_count,
        "consecutive_failures": row.consecutive_failures, "keep_history": row.keep_history,
        "last_error": row.last_result.as_ref().and_then(|value| value["error"].as_str())
    }))
}

/// Run history includes completed imported PHP rows and queued Avok work.
pub(super) async fn run(scope: &WorkspaceScope, row: &RunTask) -> laravel::Result<Value> {
    let agent_name = match row.agent_id.as_deref() {
        Some(id) => agents::find_agent(scope, id).await?.map(|agent| agent.name),
        None => None,
    };
    let context = row.context.as_ref().unwrap_or(&Value::Null);
    let result = row.result.as_ref().map(|value| {
        let duration = ["execution_time_ms", "generation_time_ms"]
            .into_iter()
            .find_map(|key| {
                value[key].as_f64().or_else(|| {
                    value[key]
                        .as_str()
                        .and_then(|text| text.parse::<f64>().ok())
                })
            });
        json!({
            "error": value["error"].as_str().or_else(|| value["error"]["message"].as_str()),
            "output": value["output"].as_str().or_else(|| value["response"].as_str()),
            "duration_ms": duration,
        })
    });
    let created_at =
        time(row.created_at).ok_or_else(|| laravel::Error::msg("Missing run timestamp."))?;
    Ok(json!({
        "id": row.id, "title": row.title, "status": row.status,
        "run_number": context["run_number"].as_i64(), "routine_version": context["routine_version"].as_i64(),
        "agent_name": agent_name, "started_at": time(row.started_at), "completed_at": time(row.completed_at),
        "created_at": created_at, "result": result,
    }))
}

/// List immutable metadata without selecting source text.
pub(super) fn revision_summary(row: &RevisionSummary) -> Value {
    json!({
        "id": row.id, "runtime": row.runtime, "source_digest": row.source_digest,
        "engine_digest": row.engine_digest, "status": row.status,
        "created_at": row.created_at.to_string(),
    })
}

/// Expose exact original bytes through the scoped individual revision endpoint.
pub(super) fn revision(row: &ScriptRevision) -> Value {
    json!({
        "id": row.id, "runtime": row.runtime, "source_digest": row.source_digest,
        "engine_digest": row.engine_digest, "status": row.status,
        "created_at": row.created_at.to_string(), "source": row.source,
    })
}

fn time(value: Option<Timestamp>) -> Option<String> {
    value.map(|time| time.to_string())
}
