//! An isolated Acme fixture for one case. Setup uses PostgreSQL; every agent
//! operation subsequently goes through the real, workspace-scoped registry.

use std::collections::BTreeMap;

use app::{
    domains::{
        events::EventLog,
        runtime::{
            approvals::WorkApprovalHook,
            tools::{
                CallSlot, Invocation, RunBudgets, Surface, ToolContext, ToolGuard, ToolPolicy,
                ToolRegistry, ToolSpec,
            },
        },
        vfs,
    },
    models::{
        runtime::{self, Admission, AgentRun, Lease},
        workspace_scope::WorkspaceScope,
    },
};
use async_trait::async_trait;
use laravel::{Result, crypt::Encrypter, str::Uuid};
use opencompany_ai::{ToolCall, ToolResult};
use serde::Deserialize;
use serde_json::{Value, json};

pub const BUDGETS: RunBudgets = RunBudgets {
    max_steps: 10,
    max_tool_calls: 10,
    max_output_tokens: 4096,
    max_delegation_depth: 0,
};

/// An admitted actor, with independent run state and tool slots.
pub struct Actor {
    pub run: AgentRun,
    lease: Lease,
    sequence: i32,
}

/// Only the registry owns policy and executable dispatch.
#[derive(Clone, Copy)]
struct EvalPolicy;

#[async_trait]
impl ToolPolicy for EvalPolicy {
    async fn context(
        &self,
        _: &ToolContext<'_>,
        _: &ToolSpec,
        _: &ToolCall,
    ) -> Result<opencompany_authz::facts::ToolContext> {
        Ok(Default::default())
    }
}

/// Acme data and its fixture ID aliases. Each arm gets a fresh workspace.
pub struct World {
    pub scope: WorkspaceScope,
    pub ids: BTreeMap<String, String>,
    pub atlas: Actor,
    pub forge: Actor,
    pub registry: ToolRegistry,
    encryption: Encrypter,
    columns: BTreeMap<String, BTreeMap<String, Uuid>>,
    human: String,
}

#[derive(Deserialize)]
struct DocFixture {
    key: String,
    title: String,
    parent: Option<String>,
    folder: bool,
    content: String,
}

impl World {
    /// Create an empty, isolated workspace with two admitted evaluation actors.
    pub async fn empty() -> Result<Self> {
        let workspace = Uuid::new_v4();
        let scope = WorkspaceScope::new(workspace);
        let slug = format!("eval-{workspace}");
        let human = format!("human-{workspace}");
        let atlas = format!("atlas-{workspace}");
        let forge = format!("forge-{workspace}");
        let nova = format!("nova-{workspace}");
        laravel::db::query!(
            "INSERT INTO workspaces (id, name, slug) VALUES ({workspace}, 'Acme', {slug})"
        )
        .statement()
        .await?;
        laravel::db::query!(
            "INSERT INTO users (id, name, type, status, workspace_id, agent_type) VALUES
             ({human}, 'Rutger', 'human', 'idle', NULL, NULL),
             ({atlas}, 'Atlas', 'agent', 'idle', {workspace}, 'manager'),
             ({forge}, 'Forge', 'agent', 'idle', {workspace}, 'manager'),
             ({nova}, 'Nova', 'agent', 'idle', {workspace}, 'manager')"
        )
        .statement()
        .await?;
        laravel::db::query!(
            "INSERT INTO workspace_members (id, workspace_id, user_id, role)
             VALUES (gen_random_uuid(), {workspace}, {human}, 'admin')"
        )
        .statement()
        .await?;
        let encryption = Encrypter::from_config(&laravel::config().app)?;
        let mut registry = ToolRegistry::new(scope);
        vfs::register_tools(&mut registry, EventLog::default(), encryption.clone())?;
        Ok(Self {
            scope,
            ids: BTreeMap::new(),
            atlas: start(&scope, &atlas, &human).await?,
            forge: start(&scope, &forge, &human).await?,
            registry,
            encryption,
            columns: BTreeMap::new(),
            human,
        })
    }

    /// Seed the same documents, grants and data distributions as PHP EvalWorld.
    pub async fn seed(extras: &[String]) -> Result<Self> {
        let mut world = Self::empty().await?;
        let workspace = world.scope.id();
        let atlas = world.atlas.run.agent_id.clone().expect("Atlas");
        let forge = world.forge.run.agent_id.clone().expect("Forge");
        let nova = format!("nova-{workspace}");
        for doc in serde_json::from_str::<Vec<DocFixture>>(include_str!("docs.json"))? {
            let parent = doc.parent.as_ref().map(|key| world.ids[key].clone());
            let id = world
                .doc(&doc.title, parent.as_deref(), &doc.content, doc.folder)
                .await?;
            world.ids.insert(doc.key, id);
        }
        let handbook = world.ids["folder.handbook"].clone();
        for agent in [&atlas, &forge] {
            grant(agent, "folder", &handbook, false).await?;
            grant(agent, "file_folder", "*", false).await?;
        }
        if has(extras, "pricing_gated") {
            grant(&atlas, "tool", "update_table_row", true).await?;
            laravel::db::query!(
                "UPDATE users SET must_wait_for_approval = true WHERE id = {atlas}"
            )
            .statement()
            .await?;
        }
        if has(extras, "docs40") {
            let policies = world.doc("Policies", Some(&handbook), "", true).await?;
            for i in 1..=39 {
                world
                    .doc(
                        &format!("Policy {i:02}"),
                        Some(&policies),
                        &format!("# Policy {i}\n\nThis policy covers topic {i}. Review yearly.\n"),
                        false,
                    )
                    .await?;
            }
            world.doc("Disputes and Chargebacks", Some(&policies), "# Disputes and Chargebacks\n\nOur chargeback window: 45 days from the statement date.\nEvidence goes to finance.\n", false).await?;
        }
        if has(extras, "archive130") {
            let archive = world.doc("Archive", Some(&handbook), "", true).await?;
            for i in 1..=130 {
                world
                    .doc(
                        &format!("Archived Note {i:03}"),
                        Some(&archive),
                        &format!("Archived note {i}.\n"),
                        false,
                    )
                    .await?;
            }
        }
        world.seed_tables(extras).await?;
        app::domains::files::create_folder(&world.scope, &world.human, "notes", None, None).await?;
        if has(extras, "todo_exists") {
            let created = world.call(true, &super::driver::script_call("vfs_write", json!({
                "path":"/files/notes/todo.md", "content":"- call the bank\n- renew domain\n",
            }), 0)).await?;
            assert_eq!(super::driver::tool_output(&created)["status"], "created");
        }
        for (alias, agent, title) in [
            ("task.t12", &atlas, "T-12: Renew SSL certificate"),
            ("task.t13", &nova, "T-13: Rotate API keys"),
        ] {
            let id = Uuid::new_v4();
            let requester = &world.human;
            laravel::db::query!(
                "INSERT INTO tasks (id, workspace_id, agent_id, requester_id, title, type, status, priority, source)
                 VALUES ({id}, {workspace}, {agent}, {requester}, {title}, 'custom', 'pending', 'medium', 'manual')"
            ).statement().await?;
            world.ids.insert(alias.into(), id.to_string());
        }
        Ok(world)
    }

    /// Persist one document in the fixture tree.
    pub async fn doc(
        &self,
        title: &str,
        parent: Option<&str>,
        content: &str,
        folder: bool,
    ) -> Result<String> {
        let id = Uuid::new_v4().to_string();
        let workspace = self.scope.id();
        let author = &self.human;
        laravel::db::query!(
            "INSERT INTO documents (id, workspace_id, author_id, parent_id, title, content, is_folder)
             VALUES ({id}, {workspace}, {author}, {parent}, {title}, {content}, {folder})"
        ).statement().await?;
        Ok(id)
    }

    /// Create a table with the PHP catalog's named and ordered columns.
    pub async fn table(&mut self, name: &str, columns: &[(&str, &str)]) -> Result<Uuid> {
        let id = Uuid::new_v4();
        let workspace = self.scope.id();
        let human = &self.human;
        laravel::db::query!(
            "INSERT INTO data_tables (id, workspace_id, name, created_by)
             VALUES ({id}, {workspace}, {name}, {human})"
        )
        .statement()
        .await?;
        let mut keys = BTreeMap::new();
        for (i, &(name, kind)) in columns.iter().enumerate() {
            let key = Uuid::new_v4();
            let order = i as i32;
            laravel::db::query!(
                "INSERT INTO data_table_columns (id, table_id, name, type, \"order\")
                 VALUES ({key}, {id}, {name}, {kind}, {order})"
            )
            .statement()
            .await?;
            keys.insert(name.to_owned(), key);
        }
        self.columns.insert(name.into(), keys);
        Ok(id)
    }

    /// Store the fixture in the same column-ID representation as production.
    pub async fn row(&self, table: &str, id: Uuid, values: Value) -> Result<Uuid> {
        let key = Uuid::now_v7();
        let human = &self.human;
        let data = Value::Object(self.cells(table, &values));
        laravel::db::query!(
            "INSERT INTO data_table_rows (id, table_id, data, created_by)
             VALUES ({key}, {id}, {data}, {human})"
        )
        .statement()
        .await?;
        Ok(key)
    }

    /// Key named values by column ID.
    fn cells(&self, table: &str, values: &Value) -> serde_json::Map<String, Value> {
        values
            .as_object()
            .expect("fixture row")
            .iter()
            .map(|(name, value)| (self.columns[table][name].to_string(), value.clone()))
            .collect()
    }

    /// Change cells of a fixture row as the workspace's person.
    pub async fn human_edit(&self, table: &str, alias: &str, values: Value) -> Result<()> {
        use app::{
            domains::tables_lists::{
                Editor,
                rows::{CellEdit, RowBase, update_row},
            },
            http::auth::AuthorizedWorkspace,
        };
        let id: Uuid = self.ids[alias].parse().expect("fixture row ID");
        let row =
            laravel::db::query!("SELECT table_id, version FROM data_table_rows WHERE id = {id}")
                .select_one()
                .await?
                .expect("fixture row");
        let access = AuthorizedWorkspace::read_for_human(&self.human, self.scope.id()).await?;
        let log = EventLog::default();
        update_row(
            &Editor::human(&access, &self.human, &log),
            row.try_get("table_id")?,
            id,
            self.cells(table, &values),
            CellEdit::Merge,
            RowBase::Version(row.try_get("version")?),
        )
        .await?;
        Ok(())
    }

    /// Read a fixture row by column name, without the VFS.
    pub async fn saved_row(&self, table: &str, alias: &str) -> Result<Value> {
        let id: Uuid = self.ids[alias].parse().expect("fixture row ID");
        let data = laravel::db::query!("SELECT data::text FROM data_table_rows WHERE id = {id}")
            .scalar::<String>()
            .await?
            .expect("fixture row");
        Ok(self.named_row(table, &serde_json::from_str(&data)?))
    }

    /// Decode fixture state independently of the model-facing VFS.
    pub fn named_row(&self, table: &str, data: &Value) -> Value {
        Value::Object(
            self.columns[table]
                .iter()
                .map(|(name, key)| (name.clone(), data[key.to_string()].clone()))
                .collect(),
        )
    }

    async fn seed_tables(&mut self, extras: &[String]) -> Result<()> {
        let customers = self
            .table(
                "Customers",
                &[
                    ("Name", "text"),
                    ("Status", "text"),
                    ("Plan", "text"),
                    ("MRR", "number"),
                ],
            )
            .await?;
        for (alias, name, status, plan, mrr) in [
            ("acme", "Acme Corp", "active", "pro", 500),
            ("globex", "Globex", "active", "team", 290),
            ("initech", "Initech", "active", "starter", 490),
            ("umbrella", "Umbrella", "churned", "pro", 300),
        ] {
            let row = self
                .row(
                    "Customers",
                    customers,
                    json!({"Name":name,"Status":status,"Plan":plan,"MRR":mrr}),
                )
                .await?;
            self.ids.insert(format!("row.{alias}"), row.to_string());
        }
        let pricing = self
            .table("Pricing", &[("Plan", "text"), ("Price", "number")])
            .await?;
        for (plan, price) in [("starter", 29), ("pro", 99), ("team", 199)] {
            let row = self
                .row("Pricing", pricing, json!({"Plan":plan,"Price":price}))
                .await?;
            self.ids
                .insert(format!("row.price_{plan}"), row.to_string());
        }
        if has(extras, "leads250") {
            let leads = self
                .table(
                    "Leads",
                    &[
                        ("Name", "text"),
                        ("Email", "text"),
                        ("Company", "text"),
                        ("Source", "text"),
                    ],
                )
                .await?;
            let sources = ["Website", "Referral", "Ads", "Event"];
            for i in 1..=250 {
                let source = if [17, 48, 90, 133, 176, 201, 244].contains(&i) {
                    "Webinar"
                } else {
                    sources[i as usize % 4]
                };
                let (email, company) = if i == 231 {
                    ("zoe@example.test".into(), "Zephyr Analytics".into())
                } else {
                    (format!("lead{i}@example.test"), format!("Company {i}"))
                };
                self.row("Leads", leads, json!({"Name":format!("Lead {i}"),"Email":email,"Company":company,"Source":source})).await?;
            }
        }
        Ok(())
    }

    /// Send a tool call through the runtime's lease, validation, policy,
    /// approval and write paths. The harness never executes host commands.
    pub async fn call(&mut self, forge: bool, call: &ToolCall) -> Result<ToolResult> {
        self.call_at_surface(forge, false, call).await
    }

    /// Computer calls use the identical lease and approval path with the
    /// audit origin supplied by the bridge instead of the model.
    pub async fn computer_call(&mut self, forge: bool, call: &ToolCall) -> Result<ToolResult> {
        self.call_at_surface(forge, true, call).await
    }

    async fn call_at_surface(
        &mut self,
        forge: bool,
        computer: bool,
        call: &ToolCall,
    ) -> Result<ToolResult> {
        let actor = if forge {
            &mut self.forge
        } else {
            &mut self.atlas
        };
        actor.sequence += 1;
        self.invoke_at(forge, computer, call).await
    }

    /// Require human review for Atlas while Forge remains a separate writer.
    pub async fn gate_atlas_tool(&self, name: &str) -> Result<()> {
        let atlas = self.atlas.run.agent_id.as_deref().expect("Atlas");
        grant(atlas, "tool", name, true).await
    }

    async fn invoke_at(&self, forge: bool, computer: bool, call: &ToolCall) -> Result<ToolResult> {
        let actor = if forge { &self.forge } else { &self.atlas };
        let context = ToolContext::for_run(
            &actor.run,
            &self.scope,
            actor.lease,
            BUDGETS,
            &WorkApprovalHook,
        );
        let context = if computer {
            context.with_computer_origin()
        } else {
            context
        };
        let guard = ToolGuard {
            context: &context,
            lease: actor.lease,
            policy: &EvalPolicy,
            encrypter: &self.encryption,
        };
        let slot = CallSlot {
            // Snapshot discovery uses a hidden, read-only registry helper.
            // The local shell never forwards this slug for the model.
            surface: if computer && call.name == "vfs_ls" {
                Surface::Script
            } else {
                Surface::Provider
            },
            sequence: actor.sequence,
        };
        match self.registry.invoke(&guard, slot, call).await? {
            Invocation::Result(result) => Ok(result),
            Invocation::Parked(id) => Ok(ToolResult {
                name: call.name.clone(),
                call_id: call.id.clone(),
                is_error: false,
                output: json!({"ok":true,"status":"pending_approval","approval_id":id,
                    "message": format!("Pending approval {id}.")}),
            }),
            Invocation::Inactive => Err(laravel::Error::msg("Eval run lost its lease.")),
        }
    }

    /// Reproduce the PHP GOV-03 precondition through a real human Work
    /// decision and the same provider slot, before the model sees the prompt.
    pub async fn approve_price(&mut self, app: &laravel::Application) -> Result<()> {
        let target = self.interpolate("/tables/pricing/rows/by-id/{{row.price_pro}}.json", "");
        let mut call = super::driver::script_call(
            "vfs_patch",
            json!({
                "path": target, "patch": r#"{"data":{"Price":109},"base":{"Price":99}}"#,
                "idempotency_key":"eval-price-approval",
            }),
            0,
        );
        call.id = "price-before-approval".into();
        let parked = self.call(false, &call).await?;
        let replay = self.approve_atlas_call(app, &call, &parked).await?;
        let output = super::driver::tool_output(&replay);
        assert_eq!(output["status"], "updated", "{output}");
        assert_eq!(output["change_set"]["receipts"][0]["status"], "applied");
        // A second invocation of the same keyed request cannot commit again.
        call.id = "price-idempotent-retry".into();
        let retry = self.call(false, &call).await?;
        assert_eq!(super::driver::tool_output(&retry), output);
        Ok(())
    }

    /// Submit a human decision through Work and resume the original slot.
    pub async fn approve_atlas_call(
        &mut self,
        app: &laravel::Application,
        call: &ToolCall,
        parked: &ToolResult,
    ) -> Result<ToolResult> {
        use app::domains::runtime::worker::ProcessAgentRun;
        use app::models::runtime::RunState;
        use laravel::testing::{MakesHttpRequests, TestRequest};

        let output = super::driver::tool_output(parked);
        assert_eq!(output["status"], "pending_approval", "{output}");
        let id = output["approval_id"].as_str().expect("approval ID");
        let run = self.atlas.run.id;
        let base = format!(
            "/api/v1/workspaces/{}/approvals/{id}/decide",
            self.scope.id()
        );

        let authenticated = |request: TestRequest, user: &str| {
            request
                .with_session(app::testing::acting_as(user))
                .with_session(json!({"_token":"eval-review-xsrf"}))
                .header("x-xsrf-token", "eval-review-xsrf")
                .json(json!({"decision":"approved"}))
        };
        let agent = self.atlas.run.agent_id.as_deref().expect("atlas");
        let rejected = authenticated(app.post(&base), agent).await;
        assert!(matches!(rejected.status().as_u16(), 401 | 403 | 404));
        assert!(
            runtime::settle(
                &self.scope,
                self.atlas.lease,
                RunState::Waiting,
                Some("approval_required"),
            )
            .await?
        );
        let queue = laravel::queue::fake().only::<ProcessAgentRun>();
        authenticated(app.post(base), &self.human)
            .await
            .assert_status(200);
        queue.assert_pushed_times::<ProcessAgentRun>(1);
        let Admission::Acquired(lease) = runtime::admit(&self.scope, run).await? else {
            panic!("human approval should resume the original invocation");
        };
        self.atlas.lease = lease;
        self.atlas.run = runtime::find_run(&self.scope, run)
            .await?
            .expect("resumed run");
        self.invoke_at(false, false, call).await
    }

    /// Read fixture bytes independently of the VFS adapter.
    pub async fn file_text(&self, name: &str) -> Result<Option<String>> {
        let row = match app::domains::files::resolve_path(&self.scope, &["notes", name]).await {
            Ok(row) => row,
            Err(error) if error.status().as_u16() == 404 => return Ok(None),
            Err(error) => return Err(error),
        };
        let settings = laravel::resolve::<app::config::files::FileSettings>().await?;
        let bytes = app::domains::files::contents(&self.scope, &settings, &row).await?;
        Ok(Some(String::from_utf8(bytes)?))
    }

    /// Expand the language-neutral oracle's stable fixture aliases.
    pub fn interpolate(&self, input: &str, version: &str) -> String {
        self.ids.iter().fold(
            input.replace("{{last_version}}", version),
            |text, (key, value)| text.replace(&format!("{{{{{key}}}}}"), value),
        )
    }
}

/// A dedicated test run must be admitted by runtime storage before invoking tools.
async fn start(scope: &WorkspaceScope, agent: &str, human: &str) -> Result<Actor> {
    let workspace = scope.id();
    let task = Uuid::new_v4();
    let id = Uuid::new_v4();
    laravel::db::query!(
        "INSERT INTO tasks (id, workspace_id, agent_id, requester_id, title, type, status, priority, source)
         VALUES ({task}, {workspace}, {agent}, {human}, 'VFS eval run', 'custom', 'pending', 'medium', 'manual')"
    ).statement().await?;
    laravel::db::query!(
        "INSERT INTO agent_runs (id, workspace_id, task_id, agent_id, kind, status)
         VALUES ({id}, {workspace}, {task}, {agent}, 'assigned_task', 'queued')"
    )
    .statement()
    .await?;
    let Admission::Acquired(lease) = runtime::admit(scope, id).await? else {
        return Err(laravel::Error::msg("Unable to admit the eval run."));
    };
    let run = runtime::find_run(scope, id).await?.expect("admitted run");
    Ok(Actor {
        run,
        lease,
        sequence: 0,
    })
}

/// Seed the historical permission representation consumed by runtime authz.
async fn grant(agent: &str, kind: &str, key: &str, approval: bool) -> Result<()> {
    laravel::db::query!(
        "INSERT INTO agent_permissions (id, agent_id, scope_type, scope_key, permission, requires_approval)
         VALUES (gen_random_uuid()::text, {agent}, {kind}, {key}, 'allow', {approval})"
    ).statement().await?;
    Ok(())
}

fn has(extras: &[String], name: &str) -> bool {
    extras.iter().any(|extra| extra == name)
}
