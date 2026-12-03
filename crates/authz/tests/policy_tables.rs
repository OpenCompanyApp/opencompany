//! Exercises policy data that the decision vectors supply as resolved facts.

use opencompany_authz::{
    Effect, audit_mode,
    policy::{ActionClass::*, AuditMode, Preset::*, ToolMetadata, classify, preset_gate},
};

#[test]
fn classification_respects_trust_boundaries() {
    // Bridge tools cannot advertise themselves as read-only, even if a
    // declaration reaches the classifier. The install floor wins over both.
    let metadata = ToolMetadata {
        declared_class: Some(Read),
        read_only: true,
    };
    assert_eq!(classify("mcp_drive__get", metadata, &[]), ExternalSend);
    assert_eq!(classify("mcp____get", metadata, &[]), ExternalSend);
    assert_eq!(
        classify("mcp_drive__get", metadata, &["mcp_drive__get".into()]),
        Floor
    );
    assert_eq!(classify("create_document", metadata, &[]), Read);

    let defaults = ToolMetadata::default();
    for (tool, class) in [
        ("vfs_rm", Delete),
        ("delete_file", Purge),
        ("write_file", ReversibleEdit),
        ("create_table", Structural),
        ("update_agent_channel_access", Governance),
        ("add_mcp_server", ExposureWidening),
        ("leave_external_channel", ExternalSend),
        ("code_exec", Read),
        ("unclassified", ExternalSend),
    ] {
        assert_eq!(classify(tool, defaults, &[]), class, "{tool}");
    }
    assert_eq!(
        classify(
            "registry_read",
            ToolMetadata {
                read_only: true,
                ..defaults
            },
            &[]
        ),
        Read
    );
}

#[test]
fn floor_and_audit_defaults_are_independent_of_grants() {
    for preset in [Personal, Team, Company] {
        assert_eq!(preset_gate(Floor, preset), Effect::Deny);
        assert_eq!(preset_gate(ExternalSend, preset), Effect::ApprovalRequired);
        assert_eq!(preset_gate(Unknown, preset), Effect::ApprovalRequired);
    }
    assert_eq!(audit_mode("unknown"), AuditMode::Always);
    assert!(audit_mode("policy.edit").records(Effect::Allow));
    assert!(!audit_mode("workspace.write").records(Effect::Allow));
    assert!(audit_mode("workspace.write").records(Effect::Deny));
    assert!(!audit_mode("workspace.read").records(Effect::Deny));
}

#[test]
fn preset_quorums_preserve_reversibility_and_require_distinct_reviewers_for_high_risk() {
    use opencompany_authz::policy::approval_requirement;

    let vectors: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../tests/conformance/authorization/preset-quorum.fixture"
    ))
    .unwrap();
    let presets = vectors["columns"].as_array().unwrap();
    for (class, counts) in vectors["quorums"].as_object().unwrap() {
        let action = serde_json::from_value(serde_json::Value::String(class.clone())).unwrap();
        let admin = vectors["admin_required"][class].as_array();
        for (preset, count) in presets.iter().zip(counts.as_array().unwrap()) {
            let rule =
                approval_requirement(action, serde_json::from_value(preset.clone()).unwrap());
            assert_eq!(
                Some(i64::from(rule.count)),
                count.as_i64(),
                "{class} {preset}"
            );
            assert_eq!(
                rule.requires_admin,
                admin.is_some_and(|required| required.contains(preset))
            );
        }
    }
}
