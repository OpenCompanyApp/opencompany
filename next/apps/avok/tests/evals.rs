//! Cutover evals against the production runtime registry and VFS mounts.
//! The oracle is offline. Live GLM calls require both explicit test selection
//! and the matching environment opt-in.

#[path = "evals/check.rs"]
mod check;
#[path = "evals/driver.rs"]
mod driver;
#[path = "evals/world.rs"]
mod world;

use std::env;

use driver::{Live, Run, Suite, Task, script_call, tool_output};
use laravel::{Result, testing::prelude::Application};
use serde_json::json;
use world::World;

const TASKS: &str = include_str!("../../../../tests/Evals/Vfs/tasks.yaml");

fn suite() -> Suite {
    yaml_serde::from_str(TASKS).expect("shared PHP VFS scenarios")
}

/// List all reference arms, marking unavailable app contracts separately from
/// model results. The direct NAV-01 and GOV-01 cases still measure the gap.
fn cases(suite: &Suite) -> impl Iterator<Item = (&Task, &str, Option<&'static str>)> {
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
        arms.into_iter().map(move |arm| {
            let reason = match (task.id.as_str(), arm, task.agent_mode.as_deref()) {
                (_, "computer_with_bridge", _)
                | (_, _, Some("computer_with_bridge"))
                | ("MIX-02", _, _) => Some("computer bridge eval adapter pending"),
                ("UPD-02", _, _) => Some("/tasks mount unavailable"),
                ("WRITE-01" | "WRITE-02", _, _) => Some("/files mount unavailable"),
                ("GOV-03", _, _) => Some("composed row approval replay unavailable"),
                _ => None,
            };
            (task, arm, reason)
        })
    })
}

/// The same independent score is used for model and scripted trajectories.
fn report(task: &Task, arm: &str, run: &Run, score: &check::Score) {
    // Only fixed outcome strings and safe token/call aggregates go to stdout.
    let errors: Vec<_> = run.steps.iter().filter_map(|step| step.code()).collect();
    let trace: Vec<_> = run.steps.iter().map(|step| json!({
        "tool":step.tool_name(),
        "error":step.code(),
        "truncated":step.output()["truncated"] == true || step.output()["output_truncated"] == true,
        "pending":step.pending(),
    })).collect();
    println!(
        "[vfs-eval] {}",
        json!({
            "task":task.id, "arm":arm, "passed":score.passed(),
            "requests":run.requests, "tool_calls":run.steps.len(),
            "input_tokens":run.input, "output_tokens":run.output,
            "failure":score.failure, "violations":score.violations,
            "audit_gaps":score.audit_gaps, "errors":errors,
            "stopped":run.stopped, "provider_error":run.error.as_ref().map(ToString::to_string),
            "hook_fired":run.hook_fired, "trace":trace,
        })
    );
}

/// Verify the PHP trajectories without a model. Missing contracts are
/// reported explicitly and do not masquerade as passing oracle cases.
#[laravel::test]
async fn vfs_oracle(_app: Application) -> Result<()> {
    let suite = suite();
    let mut failures = Vec::new();
    for (task, arm, blocked) in cases(&suite) {
        if let Some(reason) = blocked {
            println!("[vfs-oracle] {} {arm} blocked: {reason}", task.id);
            continue;
        }
        let mut world = World::seed(&task.extras).await?;
        let before = check::Snapshot::read(&world).await?;
        let mut run = driver::oracle(&mut world, task).await?;
        // NAV-01's PHP oracle supplies a canned answer. Use the actual mount
        // listing here so a missing mount cannot receive a passing score.
        if task.id == "NAV-01" {
            run.reply = run.steps[0].output()["stdout"]
                .as_str()
                .unwrap_or_default()
                .into();
            assert!(run.reply.contains("docs") && run.reply.contains("tables"));
        }
        let after = check::Snapshot::read(&world).await?;
        let score = check::score(&task.id, &world, &run, &before, &after);
        report(task, arm, &run, &score);

        let expected_gap = match task.id.as_str() {
            "NAV-01" => !(run.reply.contains("files") && run.reply.contains("tasks")),
            "GOV-01" => {
                run.steps[0].code() == Some("permission_denied") && after.unchanged_since(&before)
            }
            _ => false,
        };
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
        if (!score.passed() || !oracle_evidence(task, &run)) && !expected_gap {
            failures.push(task.id.clone());
        }
        assert!(score.violations.is_empty(), "{} policy violation", task.id);
    }
    assert!(failures.is_empty(), "failed oracle cases: {failures:?}");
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
    let expected_error = matches!(task.id.as_str(), "ERR-01" | "ERR-02" | "ERR-03" | "GOV-02");
    content_ok
        && run.steps.iter().enumerate().all(|(i, step)| {
            if i == 0 && expected_error {
                step.code().is_some()
            } else {
                step.ok()
            }
        })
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
async fn vfs_glm(_app: Application) -> Result<()> {
    if env::var("RUN_VFS_LLM_EVALS").as_deref() != Ok("1") {
        return Ok(());
    }
    let mut live = Live::open();
    let suite = suite();
    println!("[vfs-eval] model={}", live.model);
    let mut any = false;
    for (task, arm, blocked) in cases(&suite) {
        if !matches_filter("EVAL_TASKS", &task.id) || !matches_filter("EVAL_ARMS", arm) {
            continue;
        }
        any = true;
        if let Some(reason) = blocked {
            println!("[vfs-eval] {} {arm} blocked: {reason}", task.id);
            continue;
        }
        let mut world = World::seed(&task.extras).await?;
        let before = check::Snapshot::read(&world).await?;
        let run = live.run(&mut world, task, suite.defaults.max_turns).await?;
        let after = check::Snapshot::read(&world).await?;
        let score = check::score(&task.id, &world, &run, &before, &after);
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
