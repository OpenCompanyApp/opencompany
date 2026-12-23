//! Exercise shell data commands through the persisted run, registry and
//! overlay rather than bypassing runtime write policy.

use super::*;
use app::domains::{events::EventLog, files, vfs::register_tools};
use laravel::{config::Env, storage::Disk};
use std::sync::Mutex;

static PDF: &[u8] = include_bytes!("../../../../tests/conformance/extract/documents/hello.pdf");
static WORKBOOK: &[u8] =
    include_bytes!("../../../../tests/conformance/extract/documents/budget.xlsx");
static SCAN: &[u8] = include_bytes!("../../../../tests/conformance/extract/documents/scan.pdf");

fn vfs_data_app() -> Application {
    let mut env: Env = app::testing::environment();
    env.set(vec![
        ("APP_ENV".into(), "testing".into()),
        ("APP_URL".into(), "http://localhost".into()),
        ("APP_KEY".into(), Encrypter::generate_key(Cipher::Aes256Cbc)),
        ("CACHE_STORE".into(), "memory".into()),
        ("QUEUE_CONNECTION".into(), "sync".into()),
        (
            "VFS_WORKER_BINARY".into(),
            env!("CARGO_BIN_EXE_avok").into(),
        ),
        ("VFS_SQL_ROWS".into(), "2".into()),
        ("VFS_SQL_SOURCES".into(), "2".into()),
    ]);
    app::app::configure(env)
        .unwrap()
        .refresh_database()
        .create()
}

/// A provider supplies only commands and records the actual guarded responses.
pub(super) struct Program {
    pub(super) commands: Vec<Value>,
    pub(super) outcomes: Mutex<Vec<Value>>,
    pub(super) next: AtomicUsize,
}

#[async_trait]
impl TurnProvider for Program {
    fn identity(&self) -> TurnIdentity<'_> {
        TurnIdentity {
            requested_provider: "fake",
            requested_model: "fake",
            resolved_provider: "fake",
            resolved_model: "fake",
        }
    }

    fn output_limit(&self) -> u32 {
        2048
    }

    fn supports_tools(&self) -> bool {
        true
    }

    fn estimate(&self, _: Usage) -> Option<f64> {
        None
    }

    async fn turn(&self, request: &ChatRequest) -> Result<ProviderTurn, AiError> {
        if let Some(Message::Tool { results }) = request.messages.last() {
            self.outcomes
                .lock()
                .unwrap()
                .push(results[0].output["data"].clone());
        }
        let index = self.next.fetch_add(1, Ordering::SeqCst);
        let events = if let Some(args) = self.commands.get(index) {
            vec![
                Ok(Event::ToolCallEnd {
                    index: 0,
                    call: ToolCall {
                        id: format!("vfs_data_{index}"),
                        name: "vfs_exec".into(),
                        arguments: args.clone(),
                        signature: None,
                    },
                }),
                Ok(Event::Stop {
                    reason: StopReason::ToolCalls,
                }),
            ]
        } else {
            vec![
                Ok(Event::TextDelta {
                    index: 0,
                    delta: "Done.".into(),
                }),
                Ok(Event::Stop {
                    reason: StopReason::Stop,
                }),
            ]
        };
        Ok(ProviderTurn::Streaming(Box::pin(
            futures_util::stream::iter(events),
        )))
    }
}

/// Store test bytes with real scoped disk keys. The SQL fixtures intentionally
/// include corrupt data outside the granted subtree.
async fn input(
    disk: &Disk,
    workspace: Uuid,
    id: &str,
    parent: Option<&str>,
    name: &str,
    bytes: &[u8],
) -> laravel::Result<()> {
    let key = format!("{workspace}/fixtures/{id}");
    let size = i64::try_from(bytes.len()).unwrap();
    disk.put(&key, bytes.to_vec()).await?;
    laravel::db::query!(
        "INSERT INTO public.workspace_files
          (id, workspace_id, name, parent_id, owner_id, storage_disk, storage_path, size, is_folder)
         VALUES ({id}, {workspace}, {name}, {parent}, 'runtime-human', 'local', {key}, {size}, false)"
    ).statement().await?;
    Ok(())
}

#[laravel::test(app = vfs_data_app)]
async fn data_commands_obey_folder_and_workspace_scope_and_publish_once(
    _app: Application,
) -> laravel::Result<()> {
    let (scope, foreign, task, _) = fixtures().await?;
    let workspace = scope.id();
    let other = foreign.id();
    let disk = laravel::storage::fake("local")?;
    laravel::db::query!(
        "INSERT INTO public.workspace_files (id, workspace_id, name, owner_id, is_folder)
         VALUES ('vfs-data-allowed', {workspace}, 'Shared', 'runtime-human', true),
                ('vfs-data-denied', {workspace}, 'Private', 'runtime-human', true),
                ('vfs-data-other', {other}, 'Foreign', 'runtime-human', true)"
    )
    .statement()
    .await?;
    laravel::db::query!(
        "INSERT INTO public.agent_permissions (id, agent_id, scope_type, scope_key, permission)
         VALUES ('vfs-data-allow', 'runtime-agent', 'file_folder', 'vfs-data-allowed', 'allow')"
    )
    .statement()
    .await?;
    for (id, name, bytes) in [
        (
            "vfs-data-csv",
            "sales.csv",
            b"label,n\na,1\nb,2\na,3\n".as_slice(),
        ),
        ("vfs-data-pdf", "hello.pdf", PDF),
        ("vfs-data-scan", "scan.pdf", SCAN),
        ("vfs-data-xlsx", "budget.xlsx", WORKBOOK),
    ] {
        input(&disk, workspace, id, Some("vfs-data-allowed"), name, bytes).await?;
    }
    input(
        &disk,
        workspace,
        "vfs-data-secret",
        Some("vfs-data-denied"),
        "secret.json",
        b"secret non-JSON",
    )
    .await?;
    input(
        &disk,
        other,
        "vfs-data-foreign",
        Some("vfs-data-other"),
        "foreign.csv",
        b"secret\n9000\n",
    )
    .await?;
    let table = Uuid::new_v4();
    let column = Uuid::new_v4();
    let foreign_table = Uuid::new_v4();
    laravel::db::query!(
        "INSERT INTO public.data_tables (id, workspace_id, name)
         VALUES ({table}, {workspace}, 'Totals'), ({foreign_table}, {other}, 'Foreign')"
    )
    .statement()
    .await?;
    laravel::db::query!(
        "INSERT INTO public.data_table_columns (id, table_id, name, type)
         VALUES ({column}, {table}, 'Total', 'number')"
    )
    .statement()
    .await?;

    let file_name = opencompany_sql::table_name_for_path("/files/by-id/vfs-data-csv");
    let xlsx = opencompany_sql::table_name_for_path("/files/by-id/vfs-data-xlsx");
    let hidden = opencompany_sql::table_name_for_path("/files/by-id/vfs-data-secret");
    let relation = opencompany_sql::table_name_for_path(&format!("/tables/by-id/{table}"));
    let forbidden = opencompany_sql::table_name_for_path(&format!("/tables/by-id/{foreign_table}"));
    let provider = Program {
        commands: vec![
            json!({"command":"sql --sources"}),
            json!({"command":format!(r#"sql --format csv "SELECT label, SUM(n) AS total FROM {file_name} GROUP BY label ORDER BY label""#)}),
            json!({"command":format!(r#"sql --into totals 'SELECT SUM(n) AS "Total" FROM {file_name}'"#)}),
            json!({"command":format!("sql --format json 'SELECT * FROM {relation}'")}),
            json!({"command":format!("sql 'SELECT * FROM {hidden}'")}),
            json!({"command":format!("sql 'SELECT * FROM {forbidden}'")}),
            json!({"command":"cat /files/by-id/vfs-data-secret"}),
            json!({"command":"cat /files/by-id/vfs-data-foreign"}),
            json!({"command":"cat /files/Shared/hello.pdf; cat /files/Shared/scan.pdf; cat /files/Shared/budget.xlsx/1.csv"}),
            json!({"command":"rg 'Hello from OpenCompany' /files/Shared"}),
            json!({"command":format!("sql --into totals 'SELECT n AS total FROM {file_name}'")}),
            json!({"command":"printf '%s' '= Rendered by Avok' | render pdf > /files/Shared/report.pdf; cat /files/Shared/report.pdf"}),
            json!({"command":"printf '%s' '= Preview' | render pdf --out /files/Shared/preview.pdf", "dry_run":true}),
            json!({"command":"printf '%s' '= Private' | render pdf > /files/Private/denied.pdf"}),
            json!({"command":format!("sql 'SELECT * FROM {relation} CROSS JOIN {file_name} CROSS JOIN {xlsx}'")}),
        ],
        outcomes: Mutex::default(),
        next: AtomicUsize::new(0),
    };

    let run = runtime::ensure_run(&scope, task, RunKind::AssignedTask, Uuid::new_v4()).await?;
    let Admission::Acquired(lease) = runtime::admit(&scope, run).await? else {
        panic!("run admission");
    };
    let key = Encrypter::from_config(&App {
        key: Some(Encrypter::generate_key(Cipher::Aes256Cbc)),
        ..App::default()
    })?;
    let mut registry = ToolRegistry::new(scope);
    register_tools(&mut registry, EventLog::default(), key.clone())?;
    let runner = TurnLoop {
        provider: &provider,
        tools: &registry,
        policy: &FakeGovernance,
        approvals: &WorkApprovalHook,
        deltas: &CaptureDeltas::default(),
        encrypter: &key,
        budgets: RunBudgets {
            max_steps: 30,
            max_tool_calls: 30,
            max_output_tokens: 2048,
            max_delegation_depth: 2,
        },
    };
    assert!(matches!(
        runner.execute(&scope, lease, ChatRequest::new("fake", vec![Message::user("Work with files.")]))
            .await.map_err(failure)?,
        TurnOutcome::Ready(text) if text == "Done."
    ));
    let results = provider.outcomes.into_inner().unwrap();
    let stdout = |index: usize| results[index]["stdout"].as_str().unwrap();
    assert!(stdout(0).contains(&file_name) && stdout(0).contains(&relation));
    assert!(!stdout(0).contains(&hidden) && !stdout(0).contains(&forbidden));
    assert_eq!(stdout(1), "label,total\na,4\nb,2\n");
    assert_eq!(results[2]["ok"], true, "{}", results[2]);
    assert_eq!(
        serde_json::from_str::<Value>(stdout(3))?["rows"][0][0].as_f64(),
        Some(6.0)
    );
    assert_eq!(results[4]["ok"], false, "{}", results[4]);
    assert_eq!(results[5]["ok"], false, "{}", results[5]);
    assert_eq!(results[6]["error"]["code"], "permission_denied");
    assert_eq!(results[7]["error"]["code"], "not_found");
    assert!(
        stdout(8).contains("Hello from OpenCompany")
            && stdout(8).contains("needs_ocr")
            && stdout(8).contains("Subscriptions"),
        "{}",
        results[8]
    );
    assert!(stdout(9).contains("hello.pdf"), "{}", results[9]);
    assert_eq!(results[10]["error"]["code"], "sql_limit", "{}", results[10]);
    assert!(stdout(11).contains("Rendered by Avok"), "{}", results[11]);
    assert_eq!(results[12]["intended_changes"].as_array().unwrap().len(), 1);
    assert_eq!(
        results[13]["error"]["code"], "permission_denied",
        "{}",
        results[13]
    );

    assert_eq!(results[14]["error"]["code"], "sql_limit", "{}", results[14]);
    assert!(
        results[14]["error"]["message"]
            .as_str()
            .unwrap()
            .contains("source count")
    );

    let file = files::resolve_path(&scope, &["Shared", "report.pdf"]).await?;
    assert!(
        files::resolve_path(&scope, &["Shared", "preview.pdf"])
            .await
            .is_err()
    );
    let id = file.id;
    let receipt = laravel::db::query!(
        "SELECT count(*) AS total FROM public.workspace_events AS mutation
           JOIN public.workspace_events AS receipt
             ON receipt.workspace_id = mutation.workspace_id AND receipt.run_id = mutation.run_id
            AND receipt.payload->>'change_set_id' = mutation.payload->>'change_set_id'
          WHERE mutation.workspace_id = {workspace} AND mutation.run_id = {run}
            AND mutation.payload->'subject'->>'backend_id' = {id}
            AND mutation.type = 'vfs.file.created'
            AND receipt.type = 'vfs.change_set.applied'
            AND receipt.payload->>'mutation_count' = '1'"
    )
    .select_one()
    .await?
    .unwrap()
    .try_get::<i64>("total")?;
    assert_eq!(receipt, 1, "the rendered file is in exactly one change set");
    Ok(())
}

#[laravel::test(app = vfs_data_app)]
async fn approval_publishes_frozen_render_bytes(app: Application) -> laravel::Result<()> {
    reviewed_render(app, false).await
}

#[laravel::test(app = vfs_data_app)]
async fn changed_file_base_aborts_approved_render_set(app: Application) -> laravel::Result<()> {
    reviewed_render(app, true).await
}

/// Park two file writes, then remove the template. Approval must publish the
/// original bytes, or abort both items if a human changes the observed slot.
async fn reviewed_render(app: Application, conflict: bool) -> laravel::Result<()> {
    use app::domains::runtime::worker::ProcessAgentRun;
    use laravel::testing::MakesHttpRequests;

    let (scope, _, task, _) = fixtures().await?;
    let workspace = scope.id();
    let disk = laravel::storage::fake("local")?;
    laravel::db::query!(
        "UPDATE workspace_members SET role = 'approver'
         WHERE workspace_id = {workspace} AND user_id = 'runtime-human'"
    )
    .statement()
    .await?;
    laravel::db::query!(
        "INSERT INTO public.workspace_files (id, workspace_id, name, owner_id, is_folder)
         VALUES ('vfs-review-files', {workspace}, 'Shared', 'runtime-human', true)"
    )
    .statement()
    .await?;
    laravel::db::query!(
        "INSERT INTO agent_permissions (id, agent_id, scope_type, scope_key, permission, requires_approval)
         VALUES ('review-files', 'runtime-agent', 'file_folder', 'vfs-review-files', 'allow', false),
                ('review-render', 'runtime-agent', 'tool', 'vfs_write', 'allow', true)"
    ).statement().await?;
    input(
        &disk,
        workspace,
        "vfs-render-template",
        Some("vfs-review-files"),
        "report.typ",
        b"= Frozen report",
    )
    .await?;
    let settings = laravel::resolve::<app::config::files::FileSettings>().await?;
    if conflict {
        input(
            &disk,
            workspace,
            "vfs-render-base",
            Some("vfs-review-files"),
            "report.pdf",
            PDF,
        )
        .await?;
        laravel::db::query!(
            "UPDATE public.workspace_files SET mime_type = 'application/pdf'
             WHERE workspace_id = {workspace} AND id = 'vfs-render-base'"
        )
        .statement()
        .await?;
    }
    let provider = Program {
        commands: vec![json!({"command": concat!(
            "render pdf /files/Shared/report.typ > /files/Shared/report.pdf; ",
            "render pdf /files/Shared/report.typ > /files/Shared/copy.pdf"
        )})],
        outcomes: Mutex::default(),
        next: AtomicUsize::new(0),
    };
    let run = runtime::ensure_run(&scope, task, RunKind::AssignedTask, Uuid::new_v4()).await?;
    let Admission::Acquired(first) = runtime::admit(&scope, run).await? else {
        panic!("run admission");
    };
    let key = Encrypter::from_config(&App {
        key: Some(Encrypter::generate_key(Cipher::Aes256Cbc)),
        ..App::default()
    })?;
    let mut registry = ToolRegistry::new(scope);
    register_tools(&mut registry, EventLog::default(), key.clone())?;
    let runner = TurnLoop {
        provider: &provider,
        tools: &registry,
        policy: &FakeGovernance,
        approvals: &WorkApprovalHook,
        deltas: &CaptureDeltas::default(),
        encrypter: &key,
        budgets: RunBudgets {
            max_steps: 8,
            max_tool_calls: 8,
            max_output_tokens: 2048,
            max_delegation_depth: 2,
        },
    };
    let frame = ChatRequest::new("fake", vec![Message::user("Render the report.")]);
    let TurnOutcome::Parked(ids) = runner
        .execute(&scope, first, frame.clone())
        .await
        .map_err(failure)?
    else {
        panic!("the rendered files should wait for review");
    };
    assert_eq!(ids.len(), 1);
    let id = ids[0].to_string();
    let stored = scope
        .find::<runtime::RuntimeApproval>(id.clone())
        .await?
        .unwrap()
        .tool_execution_context
        .unwrap();
    let items = stored["vfs_change_set"]["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert!(
        items
            .iter()
            .all(|item| item["operation"] == "render" && item["object_type"] == "workspace_file")
    );
    assert!(
        files::resolve_path(&scope, &["Shared", "copy.pdf"])
            .await
            .is_err()
    );
    let pending = files::resolve_path(&scope, &["Shared", "report.pdf"]).await;
    if conflict {
        assert_eq!(files::contents(&scope, &settings, &pending?).await?, PDF);
    } else {
        assert!(pending.is_err());
    }
    assert!(runtime::settle(&scope, first, RunState::Waiting, Some("approval_required")).await?);
    laravel::storage::Disk::delete(&disk, &format!("{workspace}/fixtures/vfs-render-template"))
        .await?;
    if conflict {
        files::replace_contents(
            &scope,
            &settings,
            "vfs-render-base",
            "runtime-human",
            &files::content_hash(PDF),
            SCAN,
        )
        .await?;
    }

    let path = format!("/api/v1/workspaces/{workspace}/approvals/{id}");
    let card = app
        .get(&path)
        .with_session(app::testing::acting_as("runtime-human"))
        .await;
    card.assert_status(200);
    let card = card.json();
    let details = card["details"].as_str().unwrap();
    assert_eq!(details.lines().count(), 2);
    for item in items {
        assert!(details.contains(item["object_id"].as_str().unwrap()));
    }
    assert!(!card.to_string().contains("ciphertext"));

    let queue = laravel::queue::fake().only::<ProcessAgentRun>();
    app.post(format!("{path}/decide"))
        .with_session(app::testing::acting_as("runtime-human"))
        .with_session(json!({"_token": "vfs-render-xsrf"}))
        .header("x-xsrf-token", "vfs-render-xsrf")
        .json(json!({"decision": "approved"}))
        .await
        .assert_status(200);
    queue.assert_pushed_times::<ProcessAgentRun>(1);
    let Admission::Acquired(resumed) = runtime::admit(&scope, run).await? else {
        panic!("resume reviewed render");
    };
    assert!(matches!(
        runner.execute(&scope, resumed, frame).await.map_err(failure)?,
        TurnOutcome::Ready(text) if text == "Done."
    ));
    let outcomes = provider.outcomes.into_inner().unwrap();
    let output = &outcomes[0];
    assert_eq!(output["ok"], !conflict, "{output}");
    let receipts = output["change_set"]["receipts"].as_array().unwrap();
    assert_eq!(receipts.len(), items.len());
    for (receipt, item) in receipts.iter().zip(items) {
        assert_eq!(receipt["object_id"], item["object_id"]);
        assert_eq!(
            receipt["status"],
            if conflict { "aborted" } else { "applied" }
        );
        assert_eq!(
            receipt["error_code"],
            if conflict {
                json!("conflict")
            } else {
                Value::Null
            }
        );
    }
    let report = files::resolve_path(&scope, &["Shared", "report.pdf"]).await?;
    if conflict {
        assert_eq!(report.id, "vfs-render-base");
        assert_eq!(files::contents(&scope, &settings, &report).await?, SCAN);
        assert!(
            files::resolve_path(&scope, &["Shared", "copy.pdf"])
                .await
                .is_err()
        );
    } else {
        let copy = files::resolve_path(&scope, &["Shared", "copy.pdf"]).await?;
        assert_eq!(report.id, items[0]["object_id"]);
        assert_eq!(copy.id, items[1]["object_id"]);
        let report = files::contents(&scope, &settings, &report).await?;
        assert!(report.starts_with(b"%PDF-"));
        assert_eq!(report, files::contents(&scope, &settings, &copy).await?);
    }
    Ok(())
}
