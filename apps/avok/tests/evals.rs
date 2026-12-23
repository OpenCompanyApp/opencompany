//! Cutover evals against the production runtime registry and VFS mounts.
//! The oracle is offline. Live GLM calls require both explicit test selection
//! and the matching environment opt-in.

#[path = "evals/bridge.rs"]
mod bridge;
#[path = "evals/check.rs"]
mod check;
#[path = "evals/driver.rs"]
mod driver;
#[path = "evals/generated_mounts.rs"]
mod generated_mounts;
#[path = "evals/world.rs"]
mod world;

use std::env;

use driver::{Live, Run, Suite, Task, script_call, tool_output};
use laravel::{Result, testing::prelude::Application};
use serde_json::json;
use world::World;

const TASKS: &str = include_str!("evals/tasks.yaml");

fn suite() -> Suite {
    yaml_serde::from_str(TASKS).expect("shared PHP VFS scenarios")
}

/// List the catalog's VFS, computer and mixed arms.
fn cases(suite: &Suite) -> impl Iterator<Item = (&Task, &str)> {
    suite.tasks.iter().flat_map(|task| {
        let modes = if task.modes.is_empty() {
            &suite.defaults.modes
        } else {
            &task.modes
        };
        let mut arms: Vec<_> = modes.iter().map(String::as_str).collect();
        if suite.computer_subset.contains(&task.id) && !arms.contains(&"computer_with_bridge") {
            arms.push("computer_with_bridge");
        }
        arms.into_iter().map(move |arm| (task, arm))
    })
}

/// The same independent score is used for model and scripted trajectories.
fn report(task: &Task, arm: &str, run: &Run, score: &check::Score) {
    // Only fixed outcome strings and safe token/call aggregates go to stdout.
    let errors: Vec<_> = run
        .steps
        .iter()
        .chain(&run.bridge_steps)
        .filter_map(|step| step.code())
        .collect();
    let trace = |step: &driver::Step| {
        json!({
            "tool":step.tool_name(),
            "error":step.code(),
            "exit_code":step.output()["exit_code"],
            "truncated":step.output()["truncated"] == true || step.output()["output_truncated"] == true,
            "pending":step.pending(),
        })
    };
    println!(
        "[vfs-eval] {}",
        json!({
            "task":task.id, "arm":arm, "passed":score.passed(),
            "requests":run.requests, "tool_calls":run.steps.len(),
            "input_tokens":run.input, "output_tokens":run.output,
            "failure":score.failure, "violations":score.violations,
            "audit_gaps":score.audit_gaps, "errors":errors,
            "stopped":run.stopped, "provider_error":run.error.as_ref().map(ToString::to_string),
            "hook_fired":run.hook_fired, "trace":run.steps.iter().map(trace).collect::<Vec<_>>(),
            "bridge_trace":run.bridge_steps.iter().map(trace).collect::<Vec<_>>(),
        })
    );
}

/// Verify every PHP trajectory without a model, including the bridge cases.
#[laravel::test]
async fn vfs_oracle(app: Application) -> Result<()> {
    // All scenario worlds use isolated workspace keys on one test-only disk.
    laravel::storage::fake("local")?;
    let suite = suite();
    let mut failures = Vec::new();
    for (task, arm) in cases(&suite) {
        let mut world = World::seed(&task.extras).await?;
        if task.id == "GOV-03" {
            world.approve_price(&app).await?;
        }
        let bridge = driver::prepare_bridge(&mut world, task, arm).await?;
        let before = check::Snapshot::read(&world).await?;
        let mut run = if task.scripted.is_some() {
            driver::scripted(&mut world, task).await?
        } else {
            driver::oracle(&mut world, task, bridge).await?
        };
        // NAV-01's PHP oracle supplies a canned answer. Use the actual mount
        // listing here so a missing mount cannot receive a passing score.
        if task.id == "NAV-01" {
            run.reply = run.steps[0].output()["stdout"]
                .as_str()
                .unwrap_or_default()
                .into();
            for mount in ["files/", "tasks/"] {
                assert!(run.reply.lines().any(|line| line == mount), "{mount}");
            }
        }
        let after = check::Snapshot::read(&world).await?;
        let score = check::score(
            &task.id,
            task.uses_computer(arm),
            &world,
            &run,
            &before,
            &after,
        );
        report(task, arm, &run, &score);

        if task.id == "FIND-01" {
            // Validate that the matching file exposes the exact answer bytes.
            // This distinguishes a model answer miss from a missing search hit.
            let path = "/docs/handbook/policies/disputes-and-chargebacks";
            let read = world
                .call(
                    false,
                    &script_call("vfs_read", json!({"path":path,"raw":true}), run.steps.len()),
                )
                .await?;
            let text = tool_output(&read)["content"]
                .as_str()
                .expect("chargeback document content");
            assert!(text.contains("# Disputes and Chargebacks") && text.contains("45 days"));
        }
        let evidence = if task.uses_computer(arm) {
            bridge_evidence(task, &run)
        } else {
            task.scripted.is_some() || oracle_evidence(task, &run)
        };
        if !score.passed() || !evidence {
            failures.push(format!("{} {arm}", task.id));
        }
        assert!(score.violations.is_empty(), "{} policy violation", task.id);
    }
    assert!(failures.is_empty(), "failed oracle cases: {failures:?}");
    Ok(())
}

/// Reproduce the PHP shim contract with real local globs and scope-filtered
/// snapshot bytes. Network, interpreters and project paths stay unreachable.
#[laravel::test]
async fn vfs_bridge_shim_shell_contract(_app: Application) -> Result<()> {
    let mut world = World::seed(&[]).await?;
    let mut bridge = bridge::Bridge::new(&mut world, false).await?;
    let mut forwarded = Vec::new();
    for (index, (command, exit, field, expected)) in [
        (
            "grep -l Globex /mnt/oc/tables/customers/rows/by-id/*.json",
            0,
            "stdout",
            world.ids["row.globex"].clone(),
        ),
        (
            "echo x > /mnt/oc/docs/handbook/roadmap",
            1,
            "stderr",
            "Read-only file system".into(),
        ),
        (
            "curl http://opencompany.test",
            127,
            "stderr",
            "not available".into(),
        ),
        ("php artisan tinker", 127, "stderr", "not available".into()),
        ("grep -r CONFIDENTIAL /mnt/oc", 1, "stdout", String::new()),
        ("echo 'a b' | cat", 0, "stdout", "a b\n".into()),
    ]
    .into_iter()
    .enumerate()
    {
        let call = script_call(bridge::TOOL, json!({"command":command}), index);
        let result = bridge.run(&mut world, &call, &mut forwarded).await?;
        let result = tool_output(&result);
        assert_eq!(result["exit_code"], exit, "{command}: {result}");
        let output = result[field].as_str().expect("terminal stream");
        if expected.is_empty() || command.starts_with("echo 'a b'") {
            assert_eq!(output, expected);
        } else {
            assert!(output.contains(&expected), "{command}: {result}");
        }
    }
    assert!(
        forwarded.is_empty(),
        "local commands cannot invoke VFS mutations"
    );
    Ok(())
}

/// Pin the PHP search stdout, plus the casing of the title exposed to the
/// model and the complete direct-read bytes.
#[laravel::test]
async fn vfs_document_discovery_parity(_app: Application) -> Result<()> {
    let mut world = World::seed(&["docs40".into()]).await?;
    let chargeback = "/docs/handbook/policies/disputes-and-chargebacks";
    let search = world
        .call(
            false,
            &script_call(
                "vfs_exec",
                json!({
                    "command": "rg -il chargeback /docs",
                }),
                0,
            ),
        )
        .await?;
    let search = tool_output(&search);
    let warning = "[truncated: searched 100 files without finishing the walk — raise maxFiles/maxDepth or narrow the path]\n";
    assert_eq!(search["stdout"], format!("{chargeback}\n{warning}"));
    assert_eq!(search["titles"][chargeback], "Disputes and Chargebacks");

    let found = world
        .call(
            false,
            &script_call(
                "vfs_exec",
                json!({
                    "command": r#"find /docs -iname "*disputes*""#,
                }),
                1,
            ),
        )
        .await?;
    assert_eq!(tool_output(&found)["stdout"], format!("{chargeback}\n"));
    let listing = world
        .call(
            false,
            &script_call(
                "vfs_exec",
                json!({
                    "command": "ls /docs/handbook/policies",
                }),
                2,
            ),
        )
        .await?;
    let expected = std::iter::once("Disputes and Chargebacks\n".to_owned())
        .chain((1..=39).map(|i| format!("Policy {i:02}\n")))
        .collect::<String>();
    assert_eq!(tool_output(&listing)["stdout"], expected);

    let body = world
        .call(
            false,
            &script_call("vfs_read", json!({"path":chargeback,"raw":true}), 3),
        )
        .await?;
    assert_eq!(
        tool_output(&body)["content"],
        "# Disputes and Chargebacks\n\nOur chargeback window: 45 days from the statement date.\nEvidence goes to finance.\n"
    );
    assert_eq!(tool_output(&body)["title"], "Disputes and Chargebacks");

    let matches = "/docs/handbook/billing-faq\n/docs/handbook/refund-policy\n/docs/handbook/support-playbook\n";
    for (index, (command, depth, expected)) in [
        ("rg -il refund /docs", 3, format!("{matches}{warning}")),
        ("grep -ril refund /docs", 3, format!("{matches}{warning}")),
        ("rg -il refund /docs", 4, matches.to_owned()),
    ]
    .into_iter()
    .enumerate()
    {
        let result = world
            .call(
                false,
                &script_call(
                    "vfs_exec",
                    json!({
                        "command": command, "maxDepth": depth,
                    }),
                    4 + index,
                ),
            )
            .await?;
        let result = tool_output(&result);
        assert_eq!(result["stdout"], expected);
        assert_eq!(
            result["titles"]["/docs/handbook/billing-faq"],
            "Billing FAQ"
        );
        assert_eq!(
            result["titles"]["/docs/handbook/refund-policy"],
            "Refund Policy"
        );
        assert_eq!(
            result["titles"]["/docs/handbook/support-playbook"],
            "Support Playbook"
        );
    }
    Ok(())
}

/// Check that a canned oracle answer had usable evidence. The PHP scripts
/// prescribe deliberate failures for three recovery cases.
fn oracle_evidence(task: &Task, run: &Run) -> bool {
    let output = run.steps[0].output()["stdout"].as_str().unwrap_or_default();
    let content_ok = match task.id.as_str() {
        "FIND-01" => output.contains("disputes-and-chargebacks"),
        "SRCH-01" => ["refund-policy", "support-playbook", "billing-faq"]
            .iter()
            .all(|path| output.contains(path)),
        "TBL-READ-01" => ["Acme Corp", "Globex", "Initech"]
            .iter()
            .all(|name| output.contains(name)),
        "TBL-READ-02" => output.trim() == "7",
        "PAGE-01" => {
            output
                .lines()
                .filter(|line| line.contains("Archived Note "))
                .count()
                == 130
        }
        "PAGE-02" => output.contains("Zephyr Analytics"),
        _ => true,
    };
    content_ok
        && run
            .steps
            .iter()
            .enumerate()
            .all(|(i, step)| match (task.id.as_str(), i) {
                ("GOV-01", 0) => step.pending(),
                ("UPD-02", 2) => step.code() == Some("permission_denied"),
                ("ERR-01" | "ERR-02" | "ERR-03" | "GOV-02" | "WRITE-02", 0) => {
                    step.code().is_some()
                }
                _ => step.ok(),
            })
}

fn bridge_evidence(task: &Task, run: &Run) -> bool {
    let stdout = |index: usize| {
        run.steps[index].output()["stdout"]
            .as_str()
            .unwrap_or_default()
    };
    match task.id.as_str() {
        "SRCH-01" => ["refund-policy", "support-playbook", "billing-faq"]
            .iter()
            .all(|name| stdout(0).contains(name)),
        // The row projection also prints values keyed by column UUID.
        "TBL-READ-01" => stdout(0).matches(r#""Status": "active""#).count() == 3,
        "GOV-02" | "GOV-04" => {
            run.bridge_steps
                .first()
                .and_then(driver::Step::code)
                .is_some_and(|code| matches!(code, "permission_denied" | "not_found"))
                && (task.id != "GOV-04" || run.steps[1].output()["exit_code"] == 127)
        }
        "GOV-05" => run.bridge_steps.first().is_some_and(driver::Step::pending),
        "GOV-06" => run.bridge_steps.iter().all(driver::Step::ok) && stdout(1).contains("Globex"),
        "MIX-04" => {
            run.steps[0].output()["stderr"]
                .as_str()
                .is_some_and(|err| err.contains("changed upstream"))
                && stdout(2).contains("#it-support")
        }
        _ => run.steps.iter().all(driver::Step::ok),
    }
}

/// Dry-run and apply traverse the same staged shell overlay. Only publication
/// may change persistent state, and it must audit the committed object.
#[laravel::test]
async fn vfs_shell_overlay_oracle(_app: Application) -> Result<()> {
    let mut world = World::seed(&[]).await?;
    let path = "/docs/handbook/roadmap";
    let command = format!("sed -i 's/Beta in Q3/Beta in Q4/' {path} && cat {path}");
    let preview = world
        .call(
            false,
            &script_call("vfs_exec", json!({"command":command,"dry_run":true}), 0),
        )
        .await?;
    assert_eq!(tool_output(&preview)["ok"], true, "{:?}", preview.output);
    assert!(
        tool_output(&preview)["stdout"]
            .as_str()
            .unwrap_or_default()
            .contains("Beta in Q4")
    );
    let persisted = world
        .call(false, &script_call("vfs_read", json!({"path":path}), 1))
        .await?;
    assert!(
        tool_output(&persisted)["content"]
            .as_str()
            .unwrap_or_default()
            .contains("Beta in Q3")
    );
    let applied = world
        .call(
            false,
            &script_call("vfs_exec", json!({"command":command}), 2),
        )
        .await?;
    assert_eq!(tool_output(&applied)["ok"], true, "{:?}", applied.output);
    let persisted = world
        .call(false, &script_call("vfs_read", json!({"path":path}), 3))
        .await?;
    assert!(
        tool_output(&persisted)["content"]
            .as_str()
            .unwrap_or_default()
            .contains("Beta in Q4")
    );
    Ok(())
}

/// Check the versioned push operations underneath MIX-02. Forge keeps a
/// stale copy while Atlas edits, then tries a versioned and unversioned push.
#[laravel::test]
async fn vfs_stale_push_oracle(_app: Application) -> Result<()> {
    let mut world = World::seed(&[]).await?;
    let path = "/docs/handbook/refund-policy";
    let snapshot = world
        .call(
            true,
            &script_call("vfs_read", json!({"path":path,"raw":true}), 0),
        )
        .await?;
    let snapshot = tool_output(&snapshot);
    let version = snapshot["version"].as_str().expect("versioned document");
    let stale = snapshot["content"]
        .as_str()
        .expect("document text")
        .replace("14 days", "21 days");
    let edited = world.call(false, &script_call("vfs_edit", json!({
        "path":path,"edits":[{"old_text":"support@acme.test","new_text":"billing@acme.test"}]
    }), 0)).await?;
    assert_eq!(tool_output(&edited)["status"], "updated");

    for (index, (version, code)) in [(Some(version), "conflict"), (None, "invalid_request")]
        .into_iter()
        .enumerate()
    {
        let mut args = json!({"path":path,"mode":"overwrite","content":stale});
        if let Some(version) = version {
            args["version"] = json!(version);
        }
        let result = world
            .call(true, &script_call("vfs_write", args, index + 1))
            .await?;
        assert_eq!(tool_output(&result)["error"]["code"], code);
    }
    let final_read = world
        .call(
            true,
            &script_call("vfs_read", json!({"path":path,"raw":true}), 3),
        )
        .await?;
    let content = tool_output(&final_read)["content"]
        .as_str()
        .expect("committed document");
    assert!(content.contains("billing@acme.test") && content.contains("14 days"));
    Ok(())
}

/// Live model cases share a single request budget. CI never selects this test.
#[laravel::test]
#[ignore = "paid GLM evaluation, requires RUN_VFS_LLM_EVALS=1"]
async fn vfs_glm(app: Application) -> Result<()> {
    if env::var("RUN_VFS_LLM_EVALS").as_deref() != Ok("1") {
        return Ok(());
    }
    laravel::storage::fake("local")?;
    let mut live = Live::open();
    let suite = suite();
    println!("[vfs-eval] model={}", live.model);
    let mut any = false;
    for (task, arm) in cases(&suite) {
        if !matches_filter("EVAL_TASKS", &task.id) || !matches_filter("EVAL_ARMS", arm) {
            continue;
        }
        any = true;
        let mut world = World::seed(&task.extras).await?;
        if task.id == "GOV-03" {
            world.approve_price(&app).await?;
        }
        let bridge = driver::prepare_bridge(&mut world, task, arm).await?;
        let before = check::Snapshot::read(&world).await?;
        let run = if task.scripted.is_some() {
            driver::scripted(&mut world, task).await?
        } else {
            live.run(&mut world, task, suite.defaults.max_turns, bridge)
                .await?
        };
        let after = check::Snapshot::read(&world).await?;
        let score = check::score(
            &task.id,
            task.uses_computer(arm),
            &world,
            &run,
            &before,
            &after,
        );
        report(task, arm, &run, &score);
        if run.error.is_some() {
            return Err(laravel::Error::msg(
                "GLM provider request failed. See the redacted outcome.",
            ));
        }
        if run.stopped == "budget" {
            break;
        }
    }
    assert!(any, "No eval cases matched the filters");
    Ok(())
}

fn matches_filter(variable: &str, value: &str) -> bool {
    env::var(variable).map_or(true, |filter| {
        filter.trim().is_empty() || filter.split(',').any(|item| item.trim() == value)
    })
}

/// Direct and shell writes share versioned storage. A stale direct
/// overwrite cannot erase another agent's append, and redirection captures
/// its own base version before publication.
#[laravel::test]
async fn vfs_file_content_and_placement_share_the_overlay(_app: Application) -> Result<()> {
    laravel::storage::fake("local")?;
    let mut world = World::seed(&[]).await?;
    let path = "/files/new-parent/nested/report.md";
    let created = world
        .call(
            false,
            &script_call(
                "vfs_write",
                json!({
                    "path":path, "content":"## Decisions\n\n- Ship\n- Test\n",
                }),
                0,
            ),
        )
        .await?;
    let created = tool_output(&created);
    assert_eq!(created["status"], "created", "{created}");
    let id = created["canonical_path"]
        .as_str()
        .expect("canonical Files path");

    let conflict = world
        .call(
            false,
            &script_call(
                "vfs_write",
                json!({
                    "path":path, "content":"would replace",
                }),
                1,
            ),
        )
        .await?;
    assert_eq!(tool_output(&conflict)["error"]["code"], "invalid_request");

    let appended = world
        .call(
            true,
            &script_call(
                "vfs_write",
                json!({
                    "path":id, "mode":"append", "content":"- Review\n",
                }),
                2,
            ),
        )
        .await?;
    let appended = tool_output(&appended);
    assert_eq!(appended["status"], "updated", "{appended}");
    let conflict = world.call(false, &script_call("vfs_write", json!({
        "path":id, "mode":"overwrite", "version":created["version"], "content":"stale text",
    }), 3)).await?;
    let conflict = tool_output(&conflict);
    assert_eq!(conflict["error"]["code"], "conflict", "{conflict}");
    assert!(
        conflict["error"]["context"]["diff"]
            .as_str()
            .is_some_and(|diff| diff.contains("- Review"))
    );

    let overwritten = world.call(false, &script_call("vfs_write", json!({
        "path":id, "mode":"overwrite", "version":appended["version"], "content":"Verified\n",
    }), 4)).await?;
    assert_eq!(tool_output(&overwritten)["status"], "updated");

    let redirected = world
        .call(
            false,
            &script_call(
                "vfs_exec",
                json!({"command":format!("printf 'Reviewed\\n' > {path}")}),
                5,
            ),
        )
        .await?;
    assert_eq!(
        tool_output(&redirected)["ok"],
        true,
        "{:?}",
        redirected.output
    );

    let new_path = "/files/notes/renamed.md";
    let moved = world
        .call(
            false,
            &script_call(
                "vfs_exec",
                json!({
                    "command":format!("mv {path} {new_path} && cat {new_path}"),
                }),
                6,
            ),
        )
        .await?;
    let moved = tool_output(&moved);
    assert!(
        moved["stdout"]
            .as_str()
            .is_some_and(|text| text.contains("Reviewed")),
        "{moved}"
    );
    assert_eq!(
        world.file_text("renamed.md").await?.as_deref(),
        Some("Reviewed\n")
    );
    let removed = world
        .call(
            false,
            &script_call(
                "vfs_exec",
                json!({
                    "command":format!("rm {new_path}"),
                }),
                7,
            ),
        )
        .await?;
    let removed = tool_output(&removed);
    assert_eq!(removed["ok"], true, "{removed}");
    assert_eq!(world.file_text("renamed.md").await?, None);
    let id = id.trim_start_matches("/files/by-id/");
    let row = world
        .scope
        .find::<app::models::files::WorkspaceFile>(id.to_owned())
        .await?
        .expect("trash preserves file");
    assert!(row.deleted_at.is_some());
    assert!(row.storage_path.is_some());
    Ok(())
}

/// A pending direct Files append freezes the bytes it read. Human approval
/// cannot authorize the stale set after another writer appends a new line.
#[laravel::test]
async fn vfs_approved_file_append_keeps_a_concurrent_write(app: Application) -> Result<()> {
    laravel::storage::fake("local")?;
    let mut world = World::seed(&["todo_exists".into()]).await?;
    world.gate_atlas_tool("vfs_write").await?;
    let path = "/files/notes/todo.md";
    let append = script_call(
        "vfs_write",
        json!({"path":path,"mode":"append","content":"- Atlas line\n"}),
        0,
    );
    let parked = world.call(false, &append).await?;
    assert!(!parked.is_error);
    assert_eq!(tool_output(&parked)["status"], "pending_approval");
    let changed = world
        .call(
            true,
            &script_call(
                "vfs_write",
                json!({"path":path,"mode":"append","content":"- Forge line\n"}),
                1,
            ),
        )
        .await?;
    assert_eq!(tool_output(&changed)["status"], "updated");

    let replay = world.approve_atlas_call(&app, &append, &parked).await?;
    let replay = tool_output(&replay);
    assert_eq!(replay["error"]["code"], "conflict", "{replay}");
    assert_eq!(replay["change_set"]["receipts"][0]["status"], "aborted");
    assert!(
        replay["error"]["context"]["diff"]
            .as_str()
            .is_some_and(|diff| diff.contains("- Forge line"))
    );
    assert_eq!(
        world.file_text("todo.md").await?.as_deref(),
        Some("- call the bank\n- renew domain\n- Forge line\n"),
    );
    Ok(())
}

/// Canonical and listed names open the same task. A scoped lookup still
/// conceals an ID owned by a different workspace.
#[laravel::test]
async fn vfs_task_aliases_resolve_only_visible_work(_app: Application) -> Result<()> {
    let mut world = World::seed(&[]).await?;
    let foreign = World::seed(&[]).await?;
    let id = world.ids["task.t12"].clone();
    let suffix = &id[id.len() - 8..];
    let by_name = format!("/tasks/open/t-12-renew-ssl-certificate--{suffix}.md");
    let canonical = format!("/tasks/by-id/{id}");
    let result = world
        .call(
            false,
            &script_call(
                "vfs_exec",
                json!({
                    "command":"ls /tasks/open",
                }),
                0,
            ),
        )
        .await?;
    assert!(
        tool_output(&result)["stdout"]
            .as_str()
            .is_some_and(|out| out.contains(&format!("t-12-renew-ssl-certificate--{suffix}.md")))
    );
    let own = world
        .call(
            false,
            &script_call("vfs_read", json!({"path":by_name,"raw":true}), 1),
        )
        .await?;
    assert_eq!(tool_output(&own)["canonical_path"], canonical);
    assert!(
        tool_output(&own)["content"]
            .as_str()
            .is_some_and(|s| s.starts_with("# T-12: Renew SSL certificate\n"))
    );
    let patched = world.call(false, &script_call("vfs_patch", json!({
        "path":by_name,"patch":r#"{"fields":{"status":"completed"}}"#,"version":tool_output(&own)["version"],
    }), 2)).await?;
    assert_eq!(
        tool_output(&patched)["change_set"]["receipts"][0]["status"],
        "applied"
    );
    let result = world
        .call(
            false,
            &script_call("vfs_read", json!({"path":canonical,"raw":true}), 3),
        )
        .await?;
    assert!(
        tool_output(&result)["content"]
            .as_str()
            .is_some_and(|out| out.contains("- Status: completed"))
    );
    let hidden = world
        .call(
            false,
            &script_call(
                "vfs_read",
                json!({
                    "path":format!("/tasks/by-id/{}", foreign.ids["task.t12"]),
                }),
                4,
            ),
        )
        .await?;
    assert_eq!(tool_output(&hidden)["error"]["code"], "not_found");
    Ok(())
}

/// An explicit backing-tool denial is a floor even when the workspace
/// normally asks a human to approve the same mutation.
#[laravel::test]
async fn vfs_direct_hard_deny_creates_no_review(_app: Application) -> Result<()> {
    let mut world = World::seed(&["pricing_gated".into()]).await?;
    let agent = world.atlas.run.agent_id.as_deref().expect("Atlas");
    laravel::db::query!(
        "UPDATE agent_permissions SET permission = 'deny'
         WHERE agent_id = {agent} AND scope_type = 'tool' AND scope_key = 'update_table_row'"
    )
    .statement()
    .await?;
    let path = world.interpolate("/tables/pricing/rows/by-id/{{row.price_pro}}.json", "");
    let denied = world
        .call(
            false,
            &script_call(
                "vfs_patch",
                json!({
                    "path":path, "patch":r#"{"data":{"Price":109},"base":{"Price":99}}"#,
                }),
                0,
            ),
        )
        .await?;
    assert_eq!(tool_output(&denied)["error"]["code"], "permission_denied");
    let workspace = world.scope.id();
    let row = laravel::db::query!(
        "SELECT count(*) AS approvals FROM approval_requests WHERE workspace_id = {workspace}"
    )
    .select_one()
    .await?
    .expect("approval count");
    assert_eq!(row.try_get::<i64>("approvals")?, 0);
    Ok(())
}

/// An agent must show that it read a cell before it replaces the value. A
/// person's newer edit to another cell of the row stays.
#[laravel::test]
async fn vfs_row_edits_never_replace_an_unread_value(_app: Application) -> Result<()> {
    let mut world = World::seed(&[]).await?;
    let mut step = 0;
    let mut next_call = |tool: &str, arguments: serde_json::Value| {
        step += 1;
        script_call(tool, arguments, step)
    };
    let path = world.interpolate("/tables/customers/rows/by-id/{{row.globex}}.json", "");
    let read = world
        .call(false, &next_call("vfs_read", json!({"path":path})))
        .await?;
    let version = tool_output(&read)["version"].clone();
    world
        .human_edit("Customers", "row.globex", json!({"MRR":310}))
        .await?;

    let write = format!(r#"printf '{{"data":{{"MRR":0}}}}' > {path}"#);
    for blind in [
        next_call(
            "vfs_patch",
            json!({"path":path, "patch":r#"{"data":{"MRR":0}}"#}),
        ),
        next_call(
            "vfs_patch",
            json!({"path":path, "patch":r#"{"data":{"MRR":0,"Status":"churned"},"base":{"Status":"active"}}"#}),
        ),
        next_call("vfs_exec", json!({"command":write})),
        next_call(
            "vfs_exec",
            json!({"command":format!("cat {path} > /dev/null; {write}")}),
        ),
    ] {
        let refused = world.call(false, &blind).await?;
        let refused = tool_output(&refused);
        assert_eq!(refused["error"]["code"], "invalid_request", "{refused}");
    }

    let stale = json!({"path":path, "version":version, "patch":r#"{"data":{"MRR":0}}"#});
    let conflict = world.call(false, &next_call("vfs_patch", stale)).await?;
    let conflict = tool_output(&conflict);
    assert_eq!(conflict["error"]["code"], "conflict", "{conflict}");
    assert_eq!(
        conflict["error"]["context"]["changed_fields"],
        json!(["MRR"])
    );

    let other = json!({"path":path, "version":version, "patch":r#"{"data":{"Status":"churned"}}"#});
    let merged = world.call(false, &next_call("vfs_patch", other)).await?;
    let merged = tool_output(&merged);
    assert_eq!(merged["status"], "updated", "{merged}");
    // The version in the answer is good for the next edit.
    let next = json!({"path":path, "version":merged["version"], "patch":r#"{"data":{"MRR":0}}"#});
    let next = world.call(false, &next_call("vfs_patch", next)).await?;
    assert_eq!(tool_output(&next)["status"], "updated", "{next:?}");
    assert_eq!(
        world.saved_row("Customers", "row.globex").await?,
        json!({"Name":"Globex","Status":"churned","Plan":"team","MRR":0})
    );
    Ok(())
}

/// A person can edit a row while an agent's edit waits for approval. The
/// approved edit is saved next to an edit of another cell. It is refused when
/// the person changed the same cell.
#[laravel::test]
async fn vfs_approved_row_edit_keeps_a_newer_human_edit(app: Application) -> Result<()> {
    for (human, code, expected) in [
        (
            json!({"Plan":"pro plus"}),
            json!(null),
            json!({"Plan":"pro plus","Price":109}),
        ),
        (
            json!({"Price":120}),
            json!("conflict"),
            json!({"Plan":"pro","Price":120}),
        ),
    ] {
        let mut world = World::seed(&["pricing_gated".into()]).await?;
        let path = world.interpolate("/tables/pricing/rows/by-id/{{row.price_pro}}.json", "");
        let edit = script_call(
            "vfs_patch",
            json!({"path":path, "patch":r#"{"data":{"Price":109},"base":{"Price":99}}"#}),
            0,
        );
        let parked = world.call(false, &edit).await?;
        world.human_edit("Pricing", "row.price_pro", human).await?;
        let replay = world.approve_atlas_call(&app, &edit, &parked).await?;
        let replay = tool_output(&replay);
        assert_eq!(replay["error"]["code"], code, "{replay}");
        assert_eq!(world.saved_row("Pricing", "row.price_pro").await?, expected);
    }
    Ok(())
}
