//! Exercises the unchanged PHP vectors through the public Rust API.

use std::{collections::BTreeSet, fs, path::Path};

use opencompany_authz::{Effect, Request, actions, decide, policy::Preset, vectors};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
struct File {
    format: String,
    facts: Value,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    name: String,
    #[serde(default)]
    facts: Value,
    request: Request,
    expect: Expected,
}

#[derive(Deserialize)]
struct Expected {
    effect: Effect,
    reason: String,
}

/// Loads the shared suite without depending on the order of directory entries.
fn vector_files() -> Result<Vec<(std::path::PathBuf, File)>, Box<dyn std::error::Error>> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/conformance/authorization");
    let mut files = Vec::new();
    for file in fs::read_dir(path)? {
        let path = file?.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
            continue;
        }
        let file: File = serde_json::from_slice(&fs::read(&path)?)?;
        assert_eq!(file.format, vectors::FORMAT, "{}", path.display());
        files.push((path, file));
    }
    Ok(files)
}

#[test]
fn shared_vectors_match_effect_and_reason() -> Result<(), Box<dyn std::error::Error>> {
    let mut failures = Vec::new();
    let mut count = 0;
    for (path, file) in vector_files()? {
        for case in file.cases {
            count += 1;
            let name = format!("{}: {}", path.display(), case.name);
            let facts = vectors::facts(&case.request, file.facts.clone(), case.facts)
                .unwrap_or_else(|error| panic!("{name}: {error}"));
            let decision = decide(&case.request, &facts);
            if decision.effect != case.expect.effect || decision.reason_code != case.expect.reason {
                failures.push(format!(
                    "{name}: expected {:?}/{}, got {decision:?}",
                    case.expect.effect, case.expect.reason
                ));
            }
        }
    }
    assert!(count >= 197, "read only {count} shared vectors");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    Ok(())
}

/// A preset is only the last default for a tool call. Isolation, the hard
/// floor, the represented person's access, "a trigger is never consent" and
/// "an agent never approves" decide before it, so no preset can change them.
#[test]
fn a_preset_changes_nothing_but_its_own_defaults() -> Result<(), Box<dyn std::error::Error>> {
    let mut decided = BTreeSet::new();
    for (path, file) in vector_files()? {
        for case in file.cases {
            if case.expect.reason.starts_with("preset_") {
                continue;
            }
            let name = format!("{}: {}", path.display(), case.name);
            let mut facts = vectors::facts(&case.request, file.facts.clone(), case.facts)?;
            for preset in [Preset::Personal, Preset::Team, Preset::Company] {
                facts.workspace.preset = preset;
                let decision = decide(&case.request, &facts);
                assert_eq!(
                    (decision.effect, decision.reason_code),
                    (case.expect.effect, case.expect.reason.as_str()),
                    "{name} in {preset:?}"
                );
            }
            decided.insert(case.expect.reason);
        }
    }
    // The invariants themselves must stay part of the shared vectors.
    for reason in [
        "workspace_boundary",
        "actor_not_in_workspace",
        "floor",
        "floor_self_governance",
        "tool_explicitly_denied",
        "on_behalf_of_denied",
        "on_behalf_of_not_member",
        "on_behalf_of_requires_admin",
        "trigger_is_not_consent",
        "approval_agent_cannot_resolve",
        "approval_self_resolution_forbidden",
    ] {
        assert!(decided.contains(reason), "no vector for {reason}");
    }
    Ok(())
}

#[test]
fn every_known_action_is_covered() -> Result<(), Box<dyn std::error::Error>> {
    let mut covered: BTreeSet<_> = vector_files()?
        .into_iter()
        .flat_map(|(_, file)| file.cases)
        .map(|case| case.request.action)
        .collect();

    // PHP's coverage check treats settings commands as a family. Exercise the
    // individual commands missing from the shared files without editing them.
    for (command, admin_allowed) in [
        ("resume_agents", true),
        ("reset_agents", true),
        ("flush_failed_jobs", true),
        ("refresh_mcp_tools", true),
        ("test_telegram", true),
        ("reindex_documents", true),
        ("clear_embedding_cache", true),
        ("reindex_documents_fresh", false),
    ] {
        let action = format!("settings.command.{command}");
        let mut request = Request {
            action: action.clone(),
            workspace: Some("ws1".into()),
            actor: Some("admin".into()),
            on_behalf_of: None,
        };
        let facts = vectors::facts(
            &request,
            json!({
                "workspace": {"id": "ws1", "owner_id": "owner"},
                "actors": {
                    "admin": {"kind": "human", "workspace_role": "admin"},
                    "owner": {"kind": "human", "workspace_role": null}
                }
            }),
            Value::Null,
        )?;
        let expected = if admin_allowed {
            (Effect::Allow, "capability")
        } else {
            (Effect::Deny, "capability_required")
        };
        let decision = decide(&request, &facts);
        assert_eq!(
            (decision.effect, decision.reason_code),
            expected,
            "{action}"
        );
        request.actor = Some("owner".into());
        let decision = decide(&request, &facts);
        assert_eq!(
            (decision.effect, decision.reason_code),
            (Effect::Allow, "capability"),
            "{action}"
        );
        covered.insert(action);
    }
    let uncovered: Vec<_> = actions()
        .filter(|action| !covered.contains(action))
        .collect();
    assert!(uncovered.is_empty(), "no vector for {uncovered:?}");
    Ok(())
}

#[test]
fn legacy_agent_without_workspace_has_no_workspace_authority()
-> Result<(), Box<dyn std::error::Error>> {
    // The PHP facts loader can still encounter agents with no workspace.
    // They fail membership and are refused as approval responders.
    let mut request = Request {
        action: "channel.read".into(),
        workspace: Some("ws1".into()),
        actor: Some("agent".into()),
        on_behalf_of: None,
    };
    let base = json!({
        "workspace": {"id": "ws1"},
        "actors": {"agent": {"kind": "agent", "workspace_id": null}},
    });
    let facts = vectors::facts(&request, base.clone(), Value::Null)?;
    let decision = decide(&request, &facts);
    assert_eq!(
        (decision.effect, decision.reason_code),
        (Effect::Deny, "actor_not_in_workspace")
    );

    request.action = "approval.resolve".into();
    let facts = vectors::facts(&request, base, Value::Null)?;
    let decision = decide(&request, &facts);
    assert_eq!(
        (decision.effect, decision.reason_code),
        (Effect::Deny, "approval_agent_cannot_resolve")
    );
    Ok(())
}
