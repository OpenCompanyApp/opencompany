//! Read agent identity and memory through the shell for different humans.

use super::{vfs_data::Program, *};
use app::{
    domains::{events::EventLog, vfs::register_tools},
    models::workspace_scope::WorkspaceScope,
};
use std::sync::Mutex;

const OWN: &str = "cat /me/identity/IDENTITY.md; cat /me/memory/MEMORY.md";
const REPORT: &str = "/agents/by-id/agent-files-report";

/// Run shell commands as `runtime-agent` for one human, or for the agent's own
/// work when nobody is represented.
async fn shell(
    scope: &WorkspaceScope,
    human: Option<&str>,
    commands: &[String],
) -> laravel::Result<Vec<Value>> {
    let workspace = scope.id();
    let task = Uuid::new_v4();
    laravel::db::query!(
        "INSERT INTO public.tasks (id, workspace_id, title, priority, agent_id, requester_id)
         VALUES ({task}, {workspace}, 'Read files', 'medium', 'runtime-agent', 'runtime-human')"
    )
    .statement()
    .await?;
    let run = runtime::ensure_run(scope, task, RunKind::AssignedTask, Uuid::new_v4()).await?;
    laravel::db::query!(
        "UPDATE public.agent_runs SET on_behalf_of_user_id = {human}
         WHERE workspace_id = {workspace} AND id = {run}"
    )
    .statement()
    .await?;
    let Admission::Acquired(lease) = runtime::admit(scope, run).await? else {
        panic!("run admission");
    };
    let key = Encrypter::from_config(&App {
        key: Some(Encrypter::generate_key(Cipher::Aes256Cbc)),
        ..App::default()
    })?;
    let mut registry = ToolRegistry::new(*scope);
    register_tools(&mut registry, EventLog::default(), key.clone())?;
    let provider = Program {
        commands: commands
            .iter()
            .map(|command| json!({"command": command}))
            .collect(),
        outcomes: Mutex::default(),
        next: AtomicUsize::new(0),
    };
    let runner = TurnLoop {
        provider: &provider,
        tools: &registry,
        policy: &FakeGovernance,
        approvals: &WorkApprovalHook,
        deltas: &CaptureDeltas::default(),
        encrypter: &key,
        budgets: RunBudgets {
            max_steps: 12,
            max_tool_calls: 12,
            max_output_tokens: 2048,
            max_delegation_depth: 2,
        },
    };
    let frame = ChatRequest::new("fake", vec![Message::user("Read the files.")]);
    let outcome = runner.execute(scope, lease, frame).await.map_err(failure)?;
    assert!(matches!(outcome, TurnOutcome::Ready(_)));
    assert!(runtime::settle(scope, lease, RunState::Completed, None).await?);
    Ok(provider.outcomes.into_inner().unwrap())
}

/// An agent always reads its own files. A colleague's files also need the
/// represented human to be that colleague's manager or a workspace admin.
#[laravel::test]
async fn colleague_files_need_the_represented_humans_access(
    _app: Application,
) -> laravel::Result<()> {
    let (scope, _, _, _) = fixtures().await?;
    let workspace = scope.id();
    laravel::db::query!(
        "INSERT INTO public.users (id, name, type, status, workspace_id, manager_id)
         VALUES ('agent-files-report', 'Report', 'agent', 'idle', {workspace}, 'runtime-agent')"
    )
    .statement()
    .await?;
    for agent in ["runtime-agent", "agent-files-report"] {
        let id = |name: &str| format!("{agent}-{name}");
        let (root, identity, memory) = (id("root"), id("identity"), id("memory"));
        let (persona, facts, topic) = (id("persona"), id("facts"), id("topic"));
        let words = format!("Notes of {agent}");
        laravel::db::query!(
            "INSERT INTO public.documents (id, workspace_id, title, content, author_id, parent_id, is_folder, is_system)
             VALUES ({root}, {workspace}, {agent}, '', {agent}, NULL, true, true),
                    ({identity}, {workspace}, 'identity', '', {agent}, {root}, true, true),
                    ({memory}, {workspace}, 'memory', '', {agent}, {root}, true, true),
                    ({persona}, {workspace}, 'IDENTITY.md', {words}, {agent}, {identity}, false, true),
                    ({facts}, {workspace}, 'MEMORY.md', {words}, {agent}, {memory}, false, true),
                    ({topic}, {workspace}, 'imported.md', {words}, {agent}, {memory}, false, false)"
        )
        .statement()
        .await?;
        laravel::db::query!("UPDATE public.users SET docs_folder_id = {root} WHERE id = {agent}")
            .statement()
            .await?;
    }
    let commands = [
        OWN.to_owned(),
        format!("cat {REPORT}/identity/IDENTITY.md"),
        format!("ls {REPORT}/memory"),
        // The Docs mount never serves agent files, flagged or imported.
        "cat /docs/by-id/agent-files-report-facts".to_owned(),
        "cat /docs/by-id/agent-files-report-topic".to_owned(),
    ];

    let member = shell(&scope, Some("runtime-human"), &commands).await?;
    let own = member[0]["stdout"].as_str().unwrap();
    assert_eq!(own.matches("Notes of runtime-agent").count(), 2, "{own}");
    for refused in &member[1..3] {
        assert_eq!(refused["error"]["code"], "permission_denied", "{refused}");
    }

    laravel::db::query!(
        "UPDATE public.workspace_members SET role = 'admin' WHERE user_id = 'runtime-human'"
    )
    .statement()
    .await?;
    let admin = shell(&scope, Some("runtime-human"), &commands).await?;
    let alone = shell(&scope, None, &commands).await?;
    for allowed in [&admin, &alone] {
        assert_eq!(allowed[0]["stdout"], own, "{}", allowed[0]);
        assert_eq!(allowed[1]["stdout"], "Notes of agent-files-report");
        assert!(allowed[2]["stdout"].as_str().unwrap().contains("MEMORY.md"));
    }
    for answers in [&member, &admin, &alone] {
        for refused in &answers[3..] {
            assert_eq!(refused["ok"], false, "{refused}");
            assert!(!refused.to_string().contains("Notes of"), "{refused}");
        }
    }
    Ok(())
}
