//! Settings commands and platform diagnostics. Database effects and their
//! outcome audit are committed with the HTTP replay receipt.

use std::{
    io::{Read, Seek, SeekFrom},
    time::Duration,
};

use laravel::{
    Result,
    http::StatusCode,
    time::{Timestamp, civil::DateTime, tz::TimeZone},
};
use serde_json::{Value, json};

use super::change;
use crate::{
    domains::{
        events::{Actor, ActorType, EventAudience, EventEnvelope, EventLog, EventRoute},
        memory,
    },
    http::auth::{AuthorizedWorkspace, Principal},
    models::{
        runtime::provider_settings,
        workspace_admin::operations::{self, AgentCommand, AgentStatusChange},
    },
};

/// Public command name and the exact operation policy key.
pub(crate) fn command_action(name: &str) -> Option<String> {
    let name = name.replace('-', "_");
    let action = format!("settings.command.{name}");
    opencompany_authz::actions()
        .any(|known| known == action)
        .then_some(action)
}

/// Execute a command after the caller records the authorization decision.
/// Business failures are returned as outcomes so their audit survives.
pub(crate) async fn execute(
    workspace: &AuthorizedWorkspace,
    principal: &Principal,
    action: &str,
) -> Result<(StatusCode, String)> {
    // The Telegram health probe is read-only. Keep its replay claim but
    // leave the workspace root unlocked while waiting for the network.
    if action == "settings.command.test_telegram" {
        return execute_inner(workspace, principal, action).await;
    }
    workspace
        .scope()
        .serialize(async || execute_inner(workspace, principal, action).await)
        .await
}

/// Run the named operation under the replay transaction and audit its result.
async fn execute_inner(
    workspace: &AuthorizedWorkspace,
    principal: &Principal,
    action: &str,
) -> Result<(StatusCode, String)> {
    let scope = workspace.scope();
    let command = action.trim_start_matches("settings.command.");
    let (status, message) = match command {
        "pause_agents" | "resume_agents" | "reset_agents" => {
            let mode = match command {
                "pause_agents" => AgentCommand::Pause,
                "resume_agents" => AgentCommand::Resume,
                _ => AgentCommand::Reset,
            };
            let (agents, tasks) = operations::change_agents(scope, mode).await?;
            for agent in &agents {
                agent_status(workspace, principal, agent).await?;
            }
            let count = agents.len();
            (
                StatusCode::OK,
                match mode {
                    AgentCommand::Pause => format!("{count} agent(s) and {tasks} task(s) paused."),
                    AgentCommand::Resume => {
                        format!("{count} agent(s) and {tasks} task(s) resumed.")
                    }
                    AgentCommand::Reset => {
                        format!("{count} agent(s) reset to idle, {tasks} task(s) cancelled.")
                    }
                },
            )
        }
        "retry_failed_jobs" => (
            StatusCode::OK,
            format!(
                "{} failed workspace run(s) queued as new logical runs.",
                operations::retry_failures(scope).await?
            ),
        ),
        "flush_failed_jobs" => (
            StatusCode::OK,
            format!(
                "{} failed workspace run alert(s) dismissed; audit history was retained.",
                operations::dismiss_failures(scope).await?
            ),
        ),
        "reset_embeddings" => (
            StatusCode::OK,
            format!(
                "{} chunk(s) and embedding cache cleared.",
                memory::reset_index(scope).await?
            ),
        ),
        "clear_embedding_cache" => (
            StatusCode::OK,
            format!(
                "{} cache entries cleared.",
                operations::clear_cache(scope).await?
            ),
        ),
        "clear_conversation_summaries" => (
            StatusCode::OK,
            format!(
                "{} conversation summary(ies) cleared.",
                operations::clear_summaries(scope).await?
            ),
        ),
        "reset_memory" => {
            Box::pin(memory::reset_memory(scope)).await?;
            (StatusCode::OK, "Agent memory has been reset.".into())
        }
        "reindex_documents" | "reindex_documents_fresh" => {
            let fresh = command.ends_with("_fresh");
            let count = Box::pin(memory::reindex(scope, fresh)).await?;
            let prefix = if fresh { "Fresh reindex" } else { "Reindex" };
            let message = if count == 0 {
                "No documents to index.".into()
            } else {
                format!("{prefix}: {count} document(s) queued for indexing.")
            };
            (StatusCode::OK, message)
        }
        "refresh_mcp_tools" if !operations::enabled_mcp(scope).await? => {
            (StatusCode::OK, "No enabled MCP servers found.".into())
        }
        "test_telegram" => telegram(workspace).await?,
        // Connector discovery reports unavailable until its application service is bound.
        _ => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "This operation is unavailable on this installation.".into(),
        ),
    };
    change(
        workspace,
        principal,
        action,
        "workspace",
        &scope.id().to_string(),
        json!({"command":command,"status":status.as_u16(),"message":message}),
    )
    .await?;
    Ok((status, message))
}

/// Publish the SPA's workspace agent-status topic without including private run data.
async fn agent_status(
    workspace: &AuthorizedWorkspace,
    principal: &Principal,
    agent: &AgentStatusChange,
) -> Result<()> {
    let mut event = EventEnvelope::new(
        "agent.status.updated".parse()?,
        "internal".parse()?,
        Actor {
            kind: ActorType::Human,
            id: Some(principal.id().parse()?),
        },
        EventAudience::Workspace,
    );
    event.subject = Some(format!("agent:{}", agent.id));
    event.route = Some(EventRoute::AgentStatus);
    event.public_payload =
        Some(json!({"id":agent.id, "status":agent.status, "current_task":agent.current_task}));
    laravel::resolve::<EventLog>()
        .await?
        .append_current(workspace.scope(), event)
        .await?;
    Ok(())
}

/// Test the scoped bot credential against Telegram's pinned origin. A
/// transport or decrypt error can include the credential so it is never returned.
async fn telegram(workspace: &AuthorizedWorkspace) -> Result<(StatusCode, String)> {
    let Some(setting) = provider_settings(workspace.scope(), "telegram").await? else {
        return Ok((
            StatusCode::OK,
            "Telegram is not configured. Add a bot token in integration settings.".into(),
        ));
    };
    let failed = || {
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            "Telegram connection test failed.".into(),
        )
    };
    let encrypter = laravel::crypt::Encrypter::from_config(&laravel::config().app)?;
    let Ok(config) = encrypter.decrypt_string(&setting.config) else {
        return Ok(failed());
    };
    let Ok(config) = serde_json::from_str::<Value>(&config) else {
        return Ok(failed());
    };
    let Some(token) = config["api_key"].as_str().filter(|token| !token.is_empty()) else {
        return Ok((
            StatusCode::OK,
            "Telegram is not configured. Add a bot token in integration settings.".into(),
        ));
    };
    if !token
        .bytes()
        .all(|c| c.is_ascii_alphanumeric() || b":_-".contains(&c))
    {
        return Ok(failed());
    }
    let Ok(client) = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(8))
        .build()
    else {
        return Ok(failed());
    };
    let Ok(response) = client
        .get(format!("https://api.telegram.org/bot{token}/getMe"))
        .send()
        .await
    else {
        return Ok(failed());
    };
    if !response.status().is_success() {
        return Ok(failed());
    }
    let Ok(result) = response.json::<Value>().await else {
        return Ok(failed());
    };
    if result["ok"] != true {
        return Ok(failed());
    }
    let bot = result["result"]["username"].as_str().unwrap_or("unknown");
    Ok((StatusCode::OK, format!("Connected to @{bot}.")))
}

/// Read only a bounded recent tail. Prefer Avok's configured daily file when
/// present and retain access to the pre-cutover Laravel log on adoption.
pub(crate) async fn recent_logs() -> Result<Vec<Value>> {
    let config = laravel::config();
    let date = TimeZone::UTC.to_datetime(Timestamp::now()).date();
    let daily = config
        .app
        .base_path
        .join(&config.logging.path)
        .join(format!("laravel.{date}.log"));
    let legacy = config.app.storage_path("logs/laravel.log");
    Ok(tokio::task::spawn_blocking(move || {
        tail(daily).or_else(|| tail(legacy)).unwrap_or_default()
    })
    .await?)
}

fn tail(path: std::path::PathBuf) -> Option<Vec<Value>> {
    let Ok(mut file) = std::fs::File::open(path) else {
        return None;
    };
    let Ok(length) = file.metadata().map(|metadata| metadata.len()) else {
        return None;
    };
    if file
        .seek(SeekFrom::Start(length.saturating_sub(65_536)))
        .is_err()
    {
        return None;
    }
    let mut tail = Vec::new();
    if file.take(65_536).read_to_end(&mut tail).is_err() {
        return None;
    }
    Some(
        String::from_utf8_lossy(&tail)
            .lines()
            .rev()
            .filter_map(log_entry)
            .take(30)
            .collect(),
    )
}

/// Project both Avok tracing lines and the legacy Laravel file format.
fn log_entry(line: &str) -> Option<Value> {
    if line.starts_with('{') {
        let entry: Value = serde_json::from_str(line).ok()?;
        return error_line(
            entry["time"].as_str()?,
            entry["level"].as_str()?,
            entry["message"].as_str()?,
        );
    }
    if let Some(legacy) = line.strip_prefix('[') {
        let (time, contents) = legacy.split_once("] ")?;
        let (level, message) = contents.split_once(": ")?;
        let (_, level) = level.split_once('.')?;
        return error_line(time, level, message);
    }
    let (time, contents) = line.split_once(' ')?;
    let (level, message) = contents.trim_start().split_once(' ')?;
    error_line(time, level, message)
}

/// Keep just the public contract fields visible to the authorized operator.
fn error_line(time: &str, level: &str, message: &str) -> Option<Value> {
    let level = match level {
        "error" | "ERROR" => "ERROR",
        "warning" | "WARN" | "WARNING" => "WARNING",
        "CRITICAL" => "CRITICAL",
        "EMERGENCY" => "EMERGENCY",
        _ => return None,
    };
    let time = time.parse::<Timestamp>().ok().or_else(|| {
        let local = time.parse::<DateTime>().ok()?;
        TimeZone::UTC.to_timestamp(local).ok()
    })?;
    Some(json!({
        "timestamp":time, "level":level, "message":message.chars().take(500).collect::<String>(),
    }))
}

#[cfg(test)]
mod tests {
    use super::{json, log_entry};

    #[test]
    fn legacy_log_times_are_normalized_and_info_lines_are_ignored() {
        let line = log_entry("[2026-12-02 18:30:01] production.ERROR: Unavailable").unwrap();
        assert_eq!(
            line,
            json!({
                "timestamp":"2026-12-02T18:30:01Z", "level":"ERROR", "message":"Unavailable"
            })
        );
        assert!(log_entry("[2026-12-02 18:30:01] production.INFO: Ready").is_none());
        let structured =
            json!({"time":"2026-12-02T18:30:01Z","level":"error","message":"Unavailable"});
        assert_eq!(log_entry(&structured.to_string()), Some(line));
    }
}
