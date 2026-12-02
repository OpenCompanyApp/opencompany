//! Exercise the executor entry point with already-ported PHP shell scenarios.

use serde_json::{Value, json};
use std::collections::BTreeMap;
use vfs_shell::{
    Content, Filesystem, Limits, RedirectAuthorization, ShellError, execute, parse, reference,
};

#[derive(Default)]
struct Memory {
    nodes: BTreeMap<String, Option<Vec<u8>>>,
    events: Vec<Value>,
}

impl Memory {
    fn new(fixture: &Value) -> Self {
        let mut memory = Self::default();
        memory.nodes.insert("/".to_owned(), None);
        for (path, node) in fixture.as_object().expect("fixture paths") {
            if node.is_null() || node.is_string() {
                memory.nodes.insert(
                    path.to_owned(),
                    node.as_str().map(|body| body.as_bytes().to_vec()),
                );
            }
        }
        memory
    }
}

impl Filesystem for Memory {
    fn assert_bound_workspace(&mut self) -> Result<(), ShellError> {
        Ok(())
    }

    fn check_directory(&mut self, path: &str) -> Result<(), ShellError> {
        match self.nodes.get(path) {
            Some(None) => Ok(()),
            Some(Some(_)) => Err(ShellError::new(
                "not_readable",
                "Fixture path is not a directory.",
                json!({ "path": path }),
            )),
            None => Err(missing(path)),
        }
    }

    fn read_content(&mut self, path: &str, _: usize) -> Result<Content, ShellError> {
        match self.nodes.get(path) {
            Some(Some(bytes)) => Ok(Content {
                bytes: bytes.clone(),
                version: Some("example-version".to_owned()),
            }),
            Some(None) => Err(ShellError::new(
                "not_readable",
                "Fixture path is a directory.",
                json!({ "path": path }),
            )),
            None => Err(missing(path)),
        }
    }

    fn authorize_redirect(&mut self, request: RedirectAuthorization<'_>) -> Result<(), ShellError> {
        self.events.push(json!({
            "operation": "authorize", "tool": "vfs_exec", "action": "exec_write",
            "subject": request.subject, "required_tools": ["vfs_exec", "vfs_write"],
            "action_class": "reversible_edit",
        }));
        Ok(())
    }

    fn overwrite(
        &mut self,
        path: &str,
        bytes: &[u8],
        version: Option<&str>,
    ) -> Result<(), ShellError> {
        self.nodes.insert(path.into(), Some(bytes.to_vec()));
        self.events.push(json!({
            "operation": "write", "path": path, "mode": "overwrite", "version": version,
            "permission_already_checked": true, "content": String::from_utf8_lossy(bytes),
        }));
        Ok(())
    }
}

fn missing(path: &str) -> ShellError {
    ShellError::new(
        "not_found",
        format!("Path not found: {path}"),
        json!({ "path": path }),
    )
}

#[test]
fn runs_implemented_shell_vectors_through_the_filesystem_boundary() {
    // Match full shell results and verify that failed preflight produces no
    // writes. The fixture's version token is opaque to the executor.
    let suite: Value = serde_json::from_str(include_str!(
        "../../../../tests/conformance/vfs-shell/shell.json"
    ))
    .expect("shell vectors");
    let registry = reference().expect("reference");
    let mut matched = 0;
    for case in suite["cases"].as_array().expect("cases") {
        let name = case["name"].as_str().expect("name");
        let command = case["command"].as_str().expect("command");
        if let Ok(groups) = parse(command)
            && groups
                .iter()
                .flat_map(|group| &group.pipeline)
                .any(|segment| {
                    registry
                        .resolve(&segment.words[0])
                        .is_some_and(|(name, spec)| {
                            spec.status == "implemented"
                                && (!matches!(
                                    name,
                                    "pwd"
                                        | "cd"
                                        | "echo"
                                        | "printf"
                                        | "cat"
                                        | "wc"
                                        | "true"
                                        | "false"
                                ) || matches!(name, "wc" | "cat")
                                    && segment.glob.iter().skip(1).any(|&active| active))
                        })
                })
        {
            continue;
        }
        let mut fs = Memory::new(&suite["fixture_fs"]);
        let result = execute(
            &mut fs,
            command,
            case["cwd"].as_str().expect("cwd"),
            Limits::default(),
        );
        match result {
            Ok(execution) => {
                let actual = serde_json::to_value(execution).expect("result JSON");
                assert_eq!(actual["cwd"], case["final_cwd"], "{name}, cwd");
                for key in [
                    "ok",
                    "exit_code",
                    "class",
                    "stdout",
                    "stderr",
                    "truncated",
                    "output_truncated",
                    "result",
                ] {
                    assert_eq!(actual[key], case[key], "{name}, {key}");
                }
            }
            Err(error) => {
                assert_eq!(case["ok"], false, "{name}");
                assert_eq!(error.code, case["error"]["code"], "{name}");
                assert_eq!(error.message, case["error"]["message"], "{name}");
                let mut context = error.context;
                if let Some(map) = context.as_object_mut() {
                    let stdout = map.remove("stdout").unwrap_or(json!(""));
                    let stderr = map.remove("stderr").unwrap_or(json!(error.message));
                    assert_eq!(stdout, case["stdout"], "{name}");
                    assert_eq!(stderr, case["stderr"], "{name}");
                    map.remove("exit_code");
                }
                assert_eq!(context, case["error"]["context"], "{name}");
            }
        }
        let mut expected = case["events"].as_array().expect("events").clone();
        for event in &mut expected {
            if event["version"].is_string() {
                event["version"] = json!("example-version");
            }
        }
        assert_eq!(fs.events, expected, "{name}, trace");
        matched += 1;
    }
    assert!(matched > 65, "checked {matched} implemented shell vectors");
}
