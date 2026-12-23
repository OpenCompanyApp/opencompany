//! Work tasks as browseable Markdown projections. Only structured patches to
//! tasks assigned to the acting agent enter the private change-set journal.

use async_trait::async_trait;
use laravel::{str::Uuid, time::Timestamp};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use vfs_shell::{Content, Entry, FileKind, ShellError};

use crate::{
    domains::work::agent_tasks::{AgentTasks, STATES, TaskSelection, patch_status},
    models::{runtime::RunTask, workspaces::Participant},
};

use super::{
    Binding,
    mounts::{
        Changed, Mount, Reach, ReachWrite, Write, content, domain_error, entry, not_found,
        not_readable, not_writable, slug,
    },
};

/// Work owns task state and authorization. This adapter owns only VFS names
/// and projections.
pub(super) struct TasksMount;

const ROOT: &[(&str, &[&str])] = &[
    ("open", &["browse", "read", "search"]),
    ("completed", &["browse", "read", "search"]),
    ("by-id", &["browse", "read"]),
    ("by-status", &["browse"]),
    ("by-agent", &["browse"]),
    ("recent.md", &["read"]),
    ("counts.json", &["read"]),
];

enum Target<'a> {
    Root,
    Recent,
    Counts,
    Statuses,
    Agents,
    Collection(TaskSelection<'a>, Option<&'a str>, bool),
    Task(&'a str),
}

/// File-shaped names under an agent distinguish a task from a status folder.
fn target<'a>(path: &str, relative: &'a str) -> Result<Target<'a>, ShellError> {
    let parts: Vec<_> = relative.split('/').collect();
    use Target::{Agents, Collection, Counts, Recent, Root, Statuses, Task};
    match parts.as_slice() {
        [""] => Ok(Root),
        ["recent.md"] => Ok(Recent),
        ["counts.json"] => Ok(Counts),
        ["by-id"] => Ok(Collection(TaskSelection::All, None, true)),
        ["open"] => Ok(Collection(TaskSelection::Open, None, false)),
        ["completed"] => Ok(Collection(TaskSelection::Status("completed"), None, false)),
        ["by-status"] => Ok(Statuses),
        ["by-status", status] => Ok(Collection(TaskSelection::Status(status), None, false)),
        ["by-agent"] => Ok(Agents),
        ["by-agent", agent] => Ok(Collection(TaskSelection::All, Some(agent), false)),
        ["by-agent", _, file] if looks_like_task(file) => Ok(Task(file)),
        ["by-agent", agent, status] => Ok(Collection(
            TaskSelection::Status(status),
            Some(agent),
            false,
        )),
        ["by-id", file] => Ok(Task(file)),
        ["open" | "completed", file] | ["by-status", _, file] | ["by-agent", _, _, file]
            if looks_like_task(file) =>
        {
            Ok(Task(file))
        }
        _ => Err(not_found(path)),
    }
}

fn bare(token: &str) -> &str {
    match token
        .len()
        .checked_sub(3)
        .and_then(|index| token.split_at_checked(index))
    {
        Some((head, tail)) if tail.eq_ignore_ascii_case(".md") => head,
        _ => token,
    }
}

fn id_suffix(token: &str) -> Option<&str> {
    let (_, suffix) = token.rsplit_once("--")?;
    (!suffix.is_empty() && suffix.len() <= 8 && suffix.bytes().all(|ch| ch.is_ascii_hexdigit()))
        .then_some(suffix)
}

fn looks_like_task(token: &str) -> bool {
    let name = bare(token);
    name != token || Uuid::parse_str(name).is_ok() || id_suffix(name).is_some()
}

async fn access<'a>(actor: &'a Binding<'_>, path: &str) -> Result<AgentTasks<'a>, ShellError> {
    AgentTasks::new(actor.scope(), actor.agent, actor.represented())
        .await
        .map_err(|error| domain_error(path, error))
}

/// Resolve a full ID or a unique visible suffix, then use the invocation's
/// latest draft for point reads and stat.
async fn resolve(
    actor: &Binding<'_>,
    tasks: &AgentTasks<'_>,
    path: &str,
    token: &str,
) -> Result<RunTask, ShellError> {
    let token = bare(token);
    let task = if let Ok(id) = Uuid::parse_str(token) {
        tasks
            .task(id)
            .await
            .map_err(|error| domain_error(path, error))?
    } else if let Some(suffix) = id_suffix(token) {
        let mut matches = tasks
            .by_suffix(&suffix.to_ascii_lowercase())
            .await
            .map_err(|error| domain_error(path, error))?;
        if matches.len() == 1 {
            matches.pop()
        } else {
            None
        }
    } else {
        None
    };
    let task = task.ok_or_else(|| ShellError::new(
        "not_found", format!("Path not found: {path}"),
        json!({"path":path, "hint":"Task files are named as listed (`{title}--{id8}.md`) or by id: /tasks/by-id/{id}."}),
    ))?;
    if let Some(journal) = &actor.record_drafts
        && let Some(draft) = journal.lock().await.task(task.id)
    {
        return Ok(draft.clone());
    }
    Ok(task)
}

/// Use the same scoped roster as /agents, keeping the PHP task alias naming.
async fn agents(actor: &Binding<'_>, path: &str) -> Result<Vec<(Participant, String)>, ShellError> {
    let mut roster = super::agents::agents(actor, path).await?;
    roster.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
    let mut counts = std::collections::BTreeMap::new();
    for agent in &roster {
        *counts.entry(slug(&agent.name)).or_insert(0_u32) += 1;
    }
    Ok(roster
        .into_iter()
        .map(|agent| {
            let mut token = slug(&agent.name);
            if counts.get(&token).copied().unwrap_or_default() > 1 {
                token.push_str("--");
                token.extend(
                    agent
                        .id
                        .chars()
                        .rev()
                        .take(8)
                        .collect::<Vec<_>>()
                        .into_iter()
                        .rev(),
                );
            }
            (agent, token)
        })
        .collect())
}

async fn assigned_agent(
    actor: &Binding<'_>,
    path: &str,
    token: Option<&str>,
) -> Result<Option<String>, ShellError> {
    let Some(token) = token else { return Ok(None) };
    let roster = agents(actor, path).await?;
    if let Some((agent, _)) = roster
        .iter()
        .find(|(agent, name)| agent.id == token || name == token)
    {
        return Ok(Some(agent.id.clone()));
    }
    let mut matches = roster.into_iter().filter(|(agent, _)| agent.name == token);
    match (matches.next(), matches.next()) {
        (Some((agent, _)), None) => Ok(Some(agent.id)),
        _ => Err(not_found(path)),
    }
}

/// Staged status changes can move a task into or out of a listing. Merge
/// those sparse rows before taking the requested prefix.
async fn collection(
    actor: &Binding<'_>,
    tasks: &AgentTasks<'_>,
    path: &str,
    selection: TaskSelection<'_>,
    assigned: Option<&str>,
    limit: usize,
) -> Result<Vec<RunTask>, ShellError> {
    let mut drafts = match &actor.record_drafts {
        Some(journal) => journal
            .lock()
            .await
            .tasks()
            .map(|change| change.after.clone())
            .collect(),
        None => Vec::new(),
    };
    if !drafts.is_empty() {
        let mut visible = Vec::new();
        for row in drafts {
            if tasks
                .task(row.id)
                .await
                .map_err(|error| domain_error(path, error))?
                .is_some()
            {
                visible.push(row);
            }
        }
        drafts = visible;
    }
    let mut rows = tasks
        .recent(selection, assigned, limit.saturating_add(drafts.len()))
        .await
        .map_err(|error| domain_error(path, error))?;
    if !drafts.is_empty() {
        let modified: std::collections::BTreeSet<_> = drafts.iter().map(|row| row.id).collect();
        rows.retain(|row| !modified.contains(&row.id));
        rows.extend(drafts.into_iter().filter(|row| {
            selection.matches(row) && assigned.is_none_or(|id| row.agent_id.as_deref() == Some(id))
        }));
        rows.sort_by(|a, b| {
            (b.updated_at.is_none(), b.updated_at, b.id).cmp(&(
                a.updated_at.is_none(),
                a.updated_at,
                a.id,
            ))
        });
    }
    rows.truncate(limit);
    Ok(rows)
}

async fn count(
    actor: &Binding<'_>,
    tasks: &AgentTasks<'_>,
    path: &str,
    selection: TaskSelection<'_>,
) -> Result<u64, ShellError> {
    let total = tasks
        .count(selection)
        .await
        .map_err(|error| domain_error(path, error))?;
    let Some(journal) = &actor.record_drafts else {
        return Ok(total);
    };
    Ok(journal.lock().await.tasks().fold(total, |total, change| {
        total
            .saturating_sub(u64::from(selection.matches(&change.before)))
            .saturating_add(u64::from(selection.matches(&change.after)))
    }))
}

async fn agent_name(
    actor: &Binding<'_>,
    path: &str,
    row: &RunTask,
) -> Result<Option<String>, ShellError> {
    let Some(agent) = row.agent_id.as_deref() else {
        return Ok(None);
    };
    crate::models::workspaces::participant(actor.scope(), agent)
        .await
        .map(|participant| participant.map(|participant| participant.name))
        .map_err(|error| domain_error(path, error))
}

fn version(row: &RunTask) -> String {
    let seed = hex::encode(Sha256::digest(row.status.as_bytes()));
    let updated = row
        .updated_at
        .map(|time| time.to_string())
        .unwrap_or_default();
    hex::encode(Sha256::digest(format!("{updated}|{seed}")))
}

/// Keep the advertised patch capability consistent with assignment and the
/// two runtime tool gates without making a review request during discovery.
#[derive(Clone, Copy)]
enum PatchAccess {
    Allowed,
    Review(&'static str),
    Denied(&'static str),
}

async fn patch_access(actor: &Binding<'_>, path: &str) -> PatchAccess {
    let mut permission = PatchAccess::Allowed;
    for tool in ["vfs_patch", "vfs_write"] {
        match actor.check_domain_tool(tool, path).await {
            Err(_) => return PatchAccess::Denied(tool),
            Ok(true) if matches!(permission, PatchAccess::Allowed) => {
                permission = PatchAccess::Review(tool);
            }
            Ok(_) => {}
        }
    }
    let Ok(facts) = actor.editor_facts(path).await else {
        return PatchAccess::Denied("vfs_patch");
    };
    if actor
        .mount_editor(&facts)
        .authorize(
            actor.scope().id().to_string(),
            opencompany_authz::policy::ActionClass::ReversibleEdit,
        )
        .is_err()
    {
        return PatchAccess::Denied("vfs_patch");
    }
    permission
}

fn describe_patch(item: &mut Entry, assigned: bool, access: PatchAccess) {
    let hint = "Patch this task with vfs_patch; only the supported task fields may be changed.";
    let (permission, tool, reason) = if !assigned {
        (
            "denied",
            None,
            Some("Only the agent assigned to a task can patch it through VFS."),
        )
    } else {
        match access {
            PatchAccess::Allowed => ("allowed", None, None),
            PatchAccess::Review(tool) => ("requires_approval", Some(tool), None),
            PatchAccess::Denied(tool) => ("denied", Some(tool), None),
        }
    };
    let review = permission == "requires_approval";
    let mut patch = json!({
        "tool":"vfs_patch", "required_tools":["vfs_patch"], "hint":hint,
        "permission":permission, "requires_approval":review, "action_class":"reversible_edit",
    });
    if permission != "denied" {
        item.capabilities.push("patch".into());
    }
    if let Some(tool) = tool {
        if review {
            patch["approval_tool"] = json!(tool);
            patch["approval_tools"] = json!([tool]);
        } else {
            patch["denied_tool"] = json!(tool);
        }
    }
    if let Some(reason) = reason {
        patch["denied_reason"] = json!(reason);
    }
    if let Some(fields) = patch.as_object() {
        item.metadata.extend(
            fields
                .iter()
                .map(|(key, value)| (format!("mutation_{key}"), value.clone())),
        );
    }
    item.metadata
        .insert("mutation_actions".into(), json!({"patch":patch}));
}

fn task_entry(
    actor: &Binding<'_>,
    path: &str,
    name: String,
    row: &RunTask,
    agent: Option<String>,
    access: PatchAccess,
) -> Entry {
    let mut item = entry(path, FileKind::File);
    item.name = name;
    item.canonical_path = Some(format!("/tasks/by-id/{}", row.id));
    item.version = Some(version(row));
    describe_patch(
        &mut item,
        row.agent_id.as_deref() == Some(actor.agent),
        access,
    );
    item.metadata.extend([
        ("backend_type".into(), json!("task")),
        ("backend_id".into(), json!(row.id)),
        ("title".into(), json!(row.title)),
        ("status".into(), json!(row.status)),
        ("priority".into(), json!(row.priority)),
        ("agent".into(), json!(agent)),
        ("updated_at".into(), json!(row.updated_at)),
        ("channel_id".into(), json!(row.channel_id)),
    ]);
    item
}

fn root_entry(parent: &str, name: &str, capabilities: &[&str]) -> Entry {
    let kind = if name.contains('.') {
        FileKind::File
    } else {
        FileKind::Directory
    };
    let mut item = entry(&format!("{parent}/{name}"), kind);
    item.capabilities = capabilities.iter().map(ToString::to_string).collect();
    item
}

#[async_trait]
impl Mount for TasksMount {
    fn description(&self) -> &'static str {
        "Task records by ID, status and assigned agent."
    }

    fn reach(&self) -> Reach {
        Reach {
            label: "Tasks",
            scope: "Agent tasks. The agent edits only tasks assigned to it.",
            reads: &[],
            writes: vec![ReachWrite::edit("edit", "vfs_patch")],
        }
    }

    async fn stat(
        &self,
        actor: &Binding<'_>,
        path: &str,
        relative: &str,
    ) -> Result<Entry, ShellError> {
        match target(path, relative)? {
            Target::Task(token) => {
                let tasks = access(actor, path).await?;
                let row = resolve(actor, &tasks, path, token).await?;
                Ok(task_entry(
                    actor,
                    path,
                    format!("{}.md", row.id),
                    &row,
                    agent_name(actor, path, &row).await?,
                    patch_access(actor, path).await,
                ))
            }
            Target::Collection(_, Some(agent), _) => {
                assigned_agent(actor, path, Some(agent)).await?;
                Ok(entry(path, FileKind::Directory))
            }
            _ => Ok(ROOT.iter().find(|(name, _)| *name == relative).map_or_else(
                || entry(path, FileKind::Directory),
                |(name, capabilities)| root_entry("/tasks", name, capabilities),
            )),
        }
    }

    async fn list(
        &self,
        actor: &Binding<'_>,
        path: &str,
        relative: &str,
        limit: usize,
    ) -> Result<Vec<Entry>, ShellError> {
        let tasks = access(actor, path).await?;
        match target(path, relative)? {
            Target::Root => Ok(ROOT
                .iter()
                .take(limit)
                .map(|(name, caps)| root_entry(path, name, caps))
                .collect()),
            Target::Statuses => {
                let mut entries = Vec::new();
                for status in STATES {
                    if entries.len() == limit {
                        break;
                    }
                    if count(actor, &tasks, path, TaskSelection::Status(status)).await? != 0 {
                        entries.push(entry(&format!("{path}/{status}"), FileKind::Directory));
                    }
                }
                Ok(entries)
            }
            Target::Agents => Ok(agents(actor, path)
                .await?
                .into_iter()
                .take(limit)
                .map(|(agent, token)| {
                    let mut item = entry(&format!("{path}/{token}"), FileKind::Directory);
                    item.metadata.extend([
                        ("name".into(), json!(agent.name)),
                        ("agent_id".into(), json!(agent.id)),
                    ]);
                    item
                })
                .collect()),
            Target::Collection(selection, agent, by_id) => {
                let agent = assigned_agent(actor, path, agent).await?;
                let rows =
                    collection(actor, &tasks, path, selection, agent.as_deref(), limit).await?;
                let names: std::collections::BTreeMap<_, _> = agents(actor, path)
                    .await?
                    .into_iter()
                    .map(|(agent, _)| (agent.id, agent.name))
                    .collect();
                let permission = patch_access(actor, path).await;
                Ok(rows
                    .iter()
                    .map(|row| {
                        let id = row.id.simple().to_string();
                        let name = if by_id {
                            format!("{}.md", row.id)
                        } else {
                            format!("{}--{}.md", slug(&row.title), &id[id.len() - 8..])
                        };
                        let child = format!("{path}/{name}");
                        let agent = row.agent_id.as_ref().and_then(|id| names.get(id)).cloned();
                        task_entry(actor, &child, name, row, agent, permission)
                    })
                    .collect())
            }
            Target::Task(token) => {
                resolve(actor, &tasks, path, token).await?;
                Err(not_readable(path))
            }
            _ => Err(not_readable(path)),
        }
    }

    async fn read(
        &self,
        actor: &Binding<'_>,
        path: &str,
        relative: &str,
        ceiling: usize,
    ) -> Result<Content, ShellError> {
        let tasks = access(actor, path).await?;
        let (text, version) = match target(path, relative)? {
            Target::Counts => {
                let all = count(actor, &tasks, path, TaskSelection::All).await?;
                let open = count(actor, &tasks, path, TaskSelection::Open).await?;
                let done = count(actor, &tasks, path, TaskSelection::Status("completed")).await?;
                (
                    format!(
                        "{{\n    \"total\": {all},\n    \"open\": {open},\n    \"completed\": {done}\n}}"
                    ),
                    None,
                )
            }
            Target::Recent => {
                let rows = collection(actor, &tasks, path, TaskSelection::All, None, 25).await?;
                (
                    rows.iter()
                        .map(|row| format!("- [{}] {} ({})", row.status, row.title, row.id))
                        .collect::<Vec<_>>()
                        .join("\n"),
                    None,
                )
            }
            Target::Task(token) => {
                let task = resolve(actor, &tasks, path, token).await?;
                let name = agent_name(actor, path, &task).await?;
                let mut text = format!(
                    "# {}\n\n- ID: {}\n- Status: {}\n- Priority: {}\n- Type: {}\n- Agent: {}\n\n## Description\n\n{}",
                    task.title,
                    task.id,
                    task.status,
                    task.priority,
                    task.r#type,
                    name.as_deref().unwrap_or("Unassigned"),
                    task.description.as_deref().unwrap_or_default()
                );
                let steps = tasks
                    .steps(&task)
                    .await
                    .map_err(|error| domain_error(path, error))?;
                if !steps.is_empty() {
                    text.push_str("\n\n## Steps");
                    for step in steps {
                        text.push_str(if step.completed_at.is_some() {
                            "\n- [x] "
                        } else {
                            "\n- [ ] "
                        });
                        text.push_str(&step.description);
                    }
                }
                (text, Some(version(&task)))
            }
            _ => return Err(not_readable(path)),
        };
        content(path, text.into_bytes(), version, ceiling)
    }

    async fn write(
        &self,
        actor: &Binding<'_>,
        path: &str,
        relative: &str,
        write: &Write,
    ) -> Result<Changed, ShellError> {
        let (
            Target::Task(token),
            Write::Patch {
                source,
                version: base_version,
            },
        ) = (target(path, relative)?, write)
        else {
            return Err(not_writable(path));
        };
        let tasks = access(actor, path).await?;
        let before = resolve(actor, &tasks, path, token).await?;
        if before.agent_id.as_deref() != Some(actor.agent) {
            return Err(ShellError::new(
                "permission_denied",
                "Only the agent assigned to a task can patch it through VFS.",
                json!({"path":path}),
            ));
        }
        if base_version
            .as_ref()
            .is_some_and(|base| *base != version(&before))
        {
            return Err(ShellError::new(
                "conflict",
                "The task changed. Read it again before writing.",
                json!({"path":path}),
            ));
        }
        let patch: Value = serde_json::from_str(source)
            .map_err(|_| ShellError::invalid("Task patches require JSON object fields."))?;
        let fields = patch
            .get("fields")
            .unwrap_or(&patch)
            .as_object()
            .filter(|fields| !fields.is_empty())
            .ok_or_else(|| ShellError::invalid("Patch fields are required."))?;
        let facts = actor.editor_facts(path).await?;
        actor
            .mount_editor(&facts)
            .authorize(
                before.id.to_string(),
                opencompany_authz::policy::ActionClass::ReversibleEdit,
            )
            .map_err(|error| domain_error(path, error))?;
        let now = Timestamp::now();
        let mut after = before.clone();
        after.updated_at = Some(now);
        let mut changed = Vec::new();
        let mut status_changed = false;
        for (field, value) in fields {
            let text = || {
                value
                    .as_str()
                    .ok_or_else(|| ShellError::invalid(format!("{field} must be a string.")))
            };
            match field.as_str() {
                "title" => after.title = text()?.into(),
                "description" if value.is_null() => after.description = None,
                "description" => after.description = Some(text()?.into()),
                "priority" => after.priority = text()?.into(),
                "status" => {
                    let status = text()?;
                    if !STATES.contains(&status) {
                        return Err(ShellError::invalid(format!(
                            "Unsupported task status: {status}."
                        )));
                    }
                    patch_status(&mut after, status, now);
                    status_changed = true;
                }
                _ => {
                    return Err(ShellError::invalid(format!(
                        "Unsupported patch field: {field}."
                    )));
                }
            }
            changed.push(field.as_str());
        }
        if status_changed {
            changed.push("completed_at");
        }
        let name = agent_name(actor, path, &after).await?;
        let item = task_entry(
            actor,
            path,
            format!("{}.md", after.id),
            &after,
            name,
            PatchAccess::Allowed,
        );
        let journal = actor
            .record_drafts
            .as_ref()
            .ok_or_else(|| not_writable(path))?;
        journal
            .lock()
            .await
            .stage_task(before, after, status_changed)?;
        Ok(Changed {
            entry: item,
            status: "updated",
            detail: json!({"fields":changed}),
        })
    }
}
