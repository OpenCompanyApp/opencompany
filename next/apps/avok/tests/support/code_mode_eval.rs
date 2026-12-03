//! Opt-in GLM evaluation on the real Avok registry and workspace VFS.
//! The prompts, seed formulas and checks mirror CodeModeGlmEvalTest.php.

use app::{
    domains::{
        code_mode,
        events::EventLog,
        runtime::{
            approvals::WorkApprovalHook,
            providers::{CodexCredentials, ProviderDefaults, ProviderResolver, ResolvedProvider},
            tools::{RunBudgets, ToolRegistry},
            turns::{ProviderTurn, TurnIdentity, TurnLoop, TurnOutcome, TurnProvider},
        },
        vfs::register_tools,
    },
    models::workspace_scope::WorkspaceScope,
};
use async_trait::async_trait;
use laravel::{
    config::{Env, app::App},
    crypt::{Cipher, Encrypter},
    str::Uuid,
    testing::prelude::Application,
};
use net::{NetPolicy, SafeClient};
use opencompany_ai::{AiError, Catalog, ChatRequest, Credentials, Message, Usage};
use serde_json::{Value, json};
use std::{io::Write, os::unix::fs::OpenOptionsExt, sync::Mutex};

use super::{
    Admission, RunKind, RunState, fixtures,
    loop_tests::{CaptureDeltas, FakeGovernance, RubyProvider, failure},
    runtime,
};

struct Unlinked;

#[async_trait]
impl CodexCredentials for Unlinked {
    async fn credentials(&self, _: &WorkspaceScope) -> laravel::Result<Option<Credentials>> {
        Ok(None)
    }
}

/// Capture synthetic fixture transcripts only when an operator supplies a local
/// path. Provider credentials are never part of these request or result types.
struct TracedProvider<'a> {
    provider: &'a ResolvedProvider,
    file: Mutex<Option<std::fs::File>>,
}

impl TracedProvider<'_> {
    fn record(&self, value: &Value) -> laravel::Result<()> {
        if let Some(file) = self.file.lock().expect("eval trace mutex").as_mut() {
            writeln!(file, "{value}")?;
        }
        Ok(())
    }
}

#[async_trait]
impl TurnProvider for TracedProvider<'_> {
    fn identity(&self) -> TurnIdentity<'_> {
        self.provider.identity()
    }
    fn output_limit(&self) -> u32 {
        self.provider.output_limit()
    }
    fn supports_tools(&self) -> bool {
        self.provider.supports_tools()
    }
    fn estimate(&self, usage: Usage) -> Option<f64> {
        self.provider.estimate(usage)
    }
    async fn turn(&self, request: &ChatRequest) -> Result<ProviderTurn, AiError> {
        self.record(&json!({"messages": request.messages}))
            .expect("write fixture trace");
        self.provider.turn(request).await
    }
}

/// Run explicitly on a disposable test database with the approved GLM endpoint.
/// Output includes one pass/fail line per PHP scenario and a final score only.
#[laravel::test]
#[ignore = "requires a disposable PostgreSQL test database, the pinned Ruby engine, and GLM credentials"]
async fn live_glm_code_mode_matches_php(_app: Application) -> laravel::Result<()> {
    let missing = || {
        laravel::Error::msg("Set GLM_API_KEY, GLM_URL and RUBY_ENGINE_BINARY for the live eval.")
    };
    let key = std::env::var("GLM_API_KEY").map_err(|_| missing())?;
    let url = std::env::var("GLM_URL").map_err(|_| missing())?;
    if key.is_empty() || std::env::var_os("RUBY_ENGINE_BINARY").is_none() {
        return Err(missing());
    }
    let catalog = Catalog::bundled()?;
    // Only the catalog's coding-plan endpoint receives the operator's key.
    let provider = catalog.provider("z").ok_or_else(missing)?;
    if provider
        .default_url
        .as_deref()
        .map(|url| url.trim_end_matches('/'))
        != Some(url.trim_end_matches('/'))
    {
        return Err(laravel::Error::msg(
            "GLM_URL must match the configured coding-plan endpoint.",
        ));
    }
    let env = Env::from_iter([
        ("AI_DEFAULT_FOR_AGENTS", provider.id.as_str()),
        ("ZAI_API_KEY", key.as_str()),
        ("Z_URL", url.as_str()),
        ("AI_REQUEST_TIMEOUT", "90"),
    ]);
    let (scope, _, _, _) = fixtures().await?;
    let signup = seed(&scope).await?;
    let encrypter = Encrypter::from_config(&App {
        key: Some(Encrypter::generate_key(Cipher::Aes256Cbc)),
        ..App::default()
    })?;
    let resolver = ProviderResolver {
        catalog: &catalog,
        defaults: &ProviderDefaults::from_env(&env),
        encrypter: &encrypter,
        network: &SafeClient::new(NetPolicy::new())?,
        codex: &Unlinked,
    };
    let provider = resolver
        .resolve(&scope, None)
        .await
        .map_err(|_| laravel::Error::msg("Could not resolve GLM for the live eval."))?;
    let mut registry = ToolRegistry::new(scope);
    register_tools(&mut registry, EventLog::default(), encrypter.clone())?;
    code_mode::register(&mut registry, EventLog::default(), encrypter.clone())?;

    let cases: std::collections::BTreeMap<String, String> = serde_json::from_str(include_str!(
        "../../../../../tests/conformance/code-mode/glm-prompts.json"
    ))?;
    let order = [
        "table_aggregate",
        "table_group_by_owner",
        "docs_search",
        "create_followup_tasks",
        "large_table_paging",
        "update_table_row",
    ];
    let traced = TracedProvider {
        provider: &provider,
        file: Mutex::new(
            std::env::var_os("OC_CODE_EVAL_TRACE")
                .map(|path| {
                    std::fs::OpenOptions::new()
                        .create_new(true)
                        .write(true)
                        .mode(0o600)
                        .open(path)
                })
                .transpose()?,
        ),
    };
    let runner = TurnLoop {
        provider: &traced,
        tools: &registry,
        policy: &FakeGovernance,
        approvals: &WorkApprovalHook,
        deltas: &CaptureDeltas::default(),
        encrypter: &encrypter,
        budgets: RunBudgets {
            max_steps: 20,
            max_output_tokens: 4096,
            max_delegation_depth: 0,
        },
    };
    let mut passed = 0;
    let selected = std::env::var("OC_CODE_EVAL_CASES").unwrap_or_default();
    let mut total = 0;
    for case in order {
        if !selected.is_empty() && !selected.split(',').any(|name| case == name) {
            continue;
        }
        total += 1;
        traced.record(&json!({"case": case}))?;
        let prompt = &cases[case];
        let workspace = scope.id();
        let task = Uuid::new_v4();
        laravel::db::query!(
            "INSERT INTO tasks (id, workspace_id, title, priority, agent_id, requester_id)
             VALUES ({task}, {workspace}, {prompt}, 'medium', 'runtime-agent', 'runtime-human')"
        )
        .statement()
        .await?;
        let run = runtime::ensure_run(&scope, task, RunKind::AssignedTask, Uuid::new_v4()).await?;
        let Admission::Acquired(lease) = runtime::admit(&scope, run).await? else {
            return Err(laravel::Error::msg(
                "Live eval run could not acquire its lease.",
            ));
        };
        let request = ChatRequest::new(provider.model.clone(), vec![
            Message::System { text: "Use Code Mode for workspace work. Read code_read_doc for the relevant namespace (app.tables, app.docs, or app.lists) before writing Ruby. Use the structured functions for tables, documents, and list items. JSON.parse and JSON.generate are built in. Use the Follow ups project for follow-up tasks.".into() },
            Message::user(prompt),
        ]);
        let outcome = runner
            .execute(&scope, lease, request)
            .await
            .map_err(failure);
        let (ok, used_code) = if let Ok(TurnOutcome::Ready(reply)) = &outcome {
            let code = laravel::db::query!(
                "SELECT EXISTS(SELECT 1 FROM agent_tool_executions WHERE agent_run_id = {run}
                    AND workspace_id = {workspace} AND tool_name = 'code_exec' AND status = 'completed') AS used_code"
            ).select_one().await?.expect("code execution evidence");
            let used_code = code.try_get::<bool>("used_code")?;
            (score(&scope, signup, case, reply).await?, used_code)
        } else {
            (false, false)
        };
        if std::env::var_os("OC_CODE_EVAL_TRACE").is_some() {
            let callbacks = laravel::db::query!(
                "SELECT tool_name, result_payload FROM agent_tool_executions
                 WHERE workspace_id = {workspace} AND agent_run_id = {run}
                   AND surface = 'code' AND status = 'completed' ORDER BY sequence"
            )
            .select()
            .await?;
            for callback in callbacks {
                let name: String = callback.try_get("tool_name")?;
                let encrypted: String = callback.try_get("result_payload")?;
                let result = encrypter.decrypt_string(&encrypted)?;
                traced.record(
                    &json!({"callback": name, "result": serde_json::from_str::<Value>(&result)?}),
                )?;
            }
            if let Ok(TurnOutcome::Ready(reply)) = &outcome {
                traced.record(&json!({"reply": reply, "passed": ok}))?;
            } else {
                traced.record(&json!({"runtime_finished": false}))?;
            }
        }
        // Raw replies and provider errors can contain arbitrary content.
        eprintln!(
            "{case} {} code_exec={used_code}",
            if ok { "PASS" } else { "FAIL" }
        );
        passed += usize::from(ok);
        runtime::settle(&scope, lease, RunState::Completed, None).await?;
    }
    assert!(total > 0, "Select a known Code Mode eval case.");
    eprintln!("Avok GLM Code Mode {passed}/{total}, PHP baseline 6/6");
    assert_eq!(passed, total);
    Ok(())
}

#[derive(Clone, Copy)]
struct Signups {
    table: Uuid,
    email: Uuid,
    status: Uuid,
}

/// Seed PHP's deterministic deals, 260 signups, four documents and a follow-up list.
async fn seed(scope: &WorkspaceScope) -> laravel::Result<Signups> {
    let workspace = scope.id();
    let deals = Uuid::new_v4();
    let signups = Signups {
        table: Uuid::new_v4(),
        email: Uuid::new_v4(),
        status: Uuid::new_v4(),
    };
    let Signups {
        table,
        email,
        status,
    } = signups;
    let [company, stage, amount, owner] = std::array::from_fn::<_, 4, _>(|_| Uuid::new_v4());
    laravel::db::query!(
        "INSERT INTO data_tables (id, workspace_id, name) VALUES
         ({deals}, {workspace}, 'Deals'), ({table}, {workspace}, 'Signups')"
    )
    .statement()
    .await?;
    laravel::db::query!(
        r#"INSERT INTO data_table_columns (id, table_id, name, type, "order") VALUES
         ({company}, {deals}, 'Company', 'text', 0), ({stage}, {deals}, 'Stage', 'text', 1),
         ({amount}, {deals}, 'Amount', 'number', 2), ({owner}, {deals}, 'Owner', 'text', 3),
         ({email}, {table}, 'Email', 'text', 0), ({status}, {table}, 'Status', 'text', 1)"#
    )
    .statement()
    .await?;
    laravel::db::query!(
        "INSERT INTO data_table_rows (id, table_id, data, created_by)
         SELECT gen_random_uuid(), {deals}, json_build_object(
            {company}::text, 'Company ' || i, {stage}::text,
            (ARRAY['lead','proposal','negotiation','won','lost'])[(i * 7) % 5 + 1],
            {owner}::text, (ARRAY['Sam','Priya','Jonas'])[(i * 5) % 3 + 1],
            {amount}::text, 1000 + (i * 137) % 9000), 'runtime-human'
         FROM generate_series(1, 36) AS i"
    )
    .statement()
    .await?;
    laravel::db::query!(
        "INSERT INTO data_table_rows (id, table_id, data, created_by)
         SELECT gen_random_uuid(), {table}, json_build_object({email}::text, 'user' || i || '@example.com',
            {status}::text, CASE WHEN i % 6 = 0 THEN 'churned' WHEN i % 4 = 1 THEN 'trial' ELSE 'active' END),
            'runtime-human' FROM generate_series(1, 260) AS i"
    ).statement().await?;
    laravel::db::query!(
        "INSERT INTO documents (id, workspace_id, title, content, author_id, parent_id, is_folder) VALUES
            ('glm-root', {workspace}, 'Knowledge', '', 'runtime-human', NULL, true),
            ('glm-refund', {workspace}, 'Customer Refund Policy', 'Our refund window is 30 days.', 'runtime-human', 'glm-root', false),
            ('glm-support', {workspace}, 'Support Playbook', 'Follow the refund policy.', 'runtime-human', 'glm-root', false),
            ('glm-onboarding', {workspace}, 'Onboarding Guide', 'Set up your laptop and accounts.', 'runtime-human', 'glm-root', false),
            ('glm-pricing', {workspace}, 'Pricing Notes', 'Annual plans get two months free.', 'runtime-human', 'glm-root', false)"
    ).statement().await?;
    laravel::db::query!(
        "INSERT INTO agent_permissions (id, agent_id, scope_type, scope_key, permission, requires_approval)
         VALUES ('glm-doc-grant', 'runtime-agent', 'folder', 'glm-root', 'allow', false)"
    ).statement().await?;
    laravel::db::query!(
        "INSERT INTO list_statuses (id, name, slug, color, icon, is_default, workspace_id)
         VALUES ('glm-backlog', 'Backlog', 'backlog', 'gray', 'circle', true, {workspace})"
    )
    .statement()
    .await?;
    laravel::db::query!(
        "INSERT INTO list_items (id, workspace_id, title, description, creator_id, is_folder)
         VALUES ('glm-followups', {workspace}, 'Follow ups', '', 'runtime-human', true)"
    )
    .statement()
    .await?;
    Ok(signups)
}

/// Check model answers and committed mutations, matching the PHP seed.
async fn score(
    scope: &WorkspaceScope,
    signups: Signups,
    case: &str,
    reply: &str,
) -> laravel::Result<bool> {
    let text = reply.replace(',', "");
    let number = |expected: i64| {
        text.split(|c: char| !c.is_ascii_digit())
            .any(|term| term.parse().ok() == Some(expected))
    };
    let deal = |i: i64| (i * 7 % 5, i * 5 % 3, 1000 + i * 137 % 9000);
    let ok = match case {
        "table_aggregate" => {
            let won: Vec<_> = (1..=36)
                .map(deal)
                .filter(|(stage, _, _)| *stage == 3)
                .collect();
            number(won.len() as i64) && number(won.iter().map(|(_, _, amount)| amount).sum())
        }
        "table_group_by_owner" => {
            ["Sam", "Priya", "Jonas"]
                .iter()
                .enumerate()
                .all(|(index, owner)| {
                    number(
                        (1..=36)
                            .map(deal)
                            .filter(|(stage, who, _)| {
                                matches!(stage, 1 | 2) && *who == index as i64
                            })
                            .map(|(_, _, amount)| amount)
                            .sum(),
                    ) && text.contains(owner)
                })
        }
        "docs_search" => {
            ["Customer Refund Policy", "Support Playbook"]
                .iter()
                .all(|title| text.contains(title))
                && !["Onboarding Guide", "Pricing Notes"].iter().any(|title| {
                    text.lines().any(|line| {
                        line.contains(title)
                            && !["not", "no", "don't", "doesn't", "without", "neither", "nor"]
                                .iter()
                                .any(|word| {
                                    line.to_ascii_lowercase()
                                        .split(|c: char| !c.is_ascii_alphabetic() && c != '\'')
                                        .any(|token| token == *word)
                                })
                    })
                })
        }
        "create_followup_tasks" => {
            let workspace = scope.id();
            let rows = laravel::db::query!(
                "SELECT title FROM list_items WHERE workspace_id = {workspace} AND title LIKE 'Follow up: %'
                 AND deleted_at IS NULL ORDER BY title"
            ).select().await?;
            let actual: Vec<String> = rows
                .iter()
                .map(|row| row.try_get("title"))
                .collect::<laravel::Result<_>>()?;
            let mut expected: Vec<_> = (1..=36)
                .filter(|&i| matches!(deal(i), (2, 0, _)))
                .map(|i| format!("Follow up: Company {i}"))
                .collect();
            expected.sort();
            actual == expected
        }
        "update_table_row" | "large_table_paging" => {
            let Signups {
                table,
                email,
                status,
            } = signups;
            let workspace = scope.id();
            let row = laravel::db::query!(
                "SELECT count(*) FILTER (WHERE r.data->>{status}::text = 'churned') AS churned,
                   count(*) FILTER (WHERE r.data->>{email}::text = 'user13@example.com'
                       AND r.data->>{status}::text = 'churned') AS target
                 FROM data_table_rows r JOIN data_tables t ON t.id = r.table_id
                 WHERE t.id = {table} AND t.workspace_id = {workspace} AND r.deleted_at IS NULL"
            )
            .select_one()
            .await?
            .expect("signup counts");
            let churned: i64 = row.try_get("churned")?;
            if case == "update_table_row" {
                churned == 44 && row.try_get::<i64>("target")? == 1
            } else {
                churned == 43 && number(43)
            }
        }
        _ => false,
    };
    Ok(ok)
}

/// Replay the PHP contracts through the real sandbox and runtime with authored
/// Ruby sources. The database assertions also verify publication and paging.
#[laravel::test]
async fn php_code_mode_scenarios_without_a_model(_app: Application) -> laravel::Result<()> {
    if std::env::var_os("RUBY_ENGINE_BINARY").is_none() {
        assert!(
            std::env::var_os("GITHUB_ACTIONS").is_none(),
            "Rust CI must provision Ruby"
        );
        return Ok(());
    }
    let (scope, _, _, _) = fixtures().await?;
    let signup = seed(&scope).await?;
    let key = Encrypter::from_config(&App {
        key: Some(Encrypter::generate_key(Cipher::Aes256Cbc)),
        ..App::default()
    })?;
    let mut registry = ToolRegistry::new(scope);
    register_tools(&mut registry, EventLog::default(), key.clone())?;
    code_mode::register(&mut registry, EventLog::default(), key.clone())?;
    let scripts = [
        (
            "table_group_by_owner",
            include_str!(
                "../../../../../tests/conformance/code-mode/scripts/table_group_by_owner.rb"
            ),
            json!([["Sam", 22029], ["Jonas", 17193], ["Priya", 13316]]),
        ),
        (
            "docs_search",
            include_str!("../../../../../tests/conformance/code-mode/scripts/docs_search.rb"),
            json!(["Customer Refund Policy", "Support Playbook"]),
        ),
        (
            "create_followup_tasks",
            include_str!(
                "../../../../../tests/conformance/code-mode/scripts/create_followup_tasks.rb"
            ),
            json!([
                "Follow up: Company 21",
                "Follow up: Company 36",
                "Follow up: Company 6"
            ]),
        ),
        (
            "large_table_paging",
            include_str!(
                "../../../../../tests/conformance/code-mode/scripts/large_table_paging.rb"
            ),
            json!([43, 260]),
        ),
        (
            "update_table_row",
            include_str!("../../../../../tests/conformance/code-mode/scripts/update_table_row.rb"),
            json!("churned"),
        ),
    ];
    for (case, source, expected) in scripts {
        let workspace = scope.id();
        let task = Uuid::new_v4();
        laravel::db::query!(
            "INSERT INTO tasks (id, workspace_id, title, priority, agent_id, requester_id)
             VALUES ({task}, {workspace}, {case}, 'medium', 'runtime-agent', 'runtime-human')"
        )
        .statement()
        .await?;
        let run = runtime::ensure_run(&scope, task, RunKind::AssignedTask, Uuid::new_v4()).await?;
        let Admission::Acquired(lease) = runtime::admit(&scope, run).await? else {
            panic!("acquire fixture")
        };
        let ruby = RubyProvider {
            source: source.into(),
            output: Value::Null.into(),
        };
        let runner = TurnLoop {
            provider: &ruby,
            tools: &registry,
            policy: &FakeGovernance,
            approvals: &WorkApprovalHook,
            deltas: &CaptureDeltas::default(),
            encrypter: &key,
            budgets: RunBudgets {
                max_steps: 8,
                max_output_tokens: 4096,
                max_delegation_depth: 0,
            },
        };
        let outcome = runner
            .execute(
                &scope,
                lease,
                ChatRequest::new("fixture", vec![Message::user(case)]),
            )
            .await
            .map_err(failure)?;
        assert!(matches!(outcome, TurnOutcome::Ready(_)), "{case}");
        let output = ruby.output.into_inner().unwrap();
        assert_eq!(output["error"], Value::Null, "{case}: {output}");
        assert_eq!(output["result"], expected, "{case}");
        if matches!(case, "create_followup_tasks" | "update_table_row") {
            assert!(score(&scope, signup, case, "").await?, "{case} must commit");
        }
        runtime::settle(&scope, lease, RunState::Completed, None).await?;
    }
    Ok(())
}
