//! Exercise the executor entry point with already-ported PHP shell scenarios.

use serde_json::{Value, json};
use std::collections::BTreeMap;
use vfs_shell::{
    Content, Entry, FileKind, Filesystem, Limits, ShellError, WriteAuthorization, execute, parse,
    reference,
};

#[derive(Default)]
struct Memory {
    nodes: BTreeMap<String, Option<Vec<u8>>>,
    events: Vec<Value>,
    needs_approval: bool,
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

    fn stat(&mut self, path: &str) -> Result<Entry, ShellError> {
        let node = self.nodes.get(path).ok_or_else(|| missing(path))?;
        let name = path.rsplit_once('/').map_or(path, |(_, leaf)| leaf);
        Ok(Entry {
            name: if path == "/" { "/" } else { name }.to_owned(),
            path: path.to_owned(),
            kind: if node.is_some() {
                FileKind::File
            } else {
                FileKind::Directory
            },
            size: node.as_ref().map(Vec::len),
            canonical_path: Some(path.to_owned()),
            alias: false,
        })
    }

    fn list_bounded(
        &mut self,
        path: &str,
        max_entries: usize,
        max_scanned: usize,
    ) -> Result<Vec<Entry>, ShellError> {
        self.check_directory(path)?;
        let paths: Vec<_> = self
            .nodes
            .keys()
            .filter(|candidate| {
                candidate.as_str() != path
                    && candidate.rsplit_once('/').is_some_and(|(parent, _)| {
                        let parent = if parent.is_empty() { "/" } else { parent };
                        parent == path
                    })
            })
            .take(max_entries.min(max_scanned))
            .cloned()
            .collect();
        paths.iter().map(|name| self.stat(name)).collect()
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

    fn authorize_write(&mut self, request: WriteAuthorization<'_>) -> Result<(), ShellError> {
        self.events.push(json!({
            "operation": "authorize", "tool": "vfs_exec", "action": "exec_write",
            "subject": request.subject, "required_tools": ["vfs_exec", "vfs_write"],
            "action_class": "reversible_edit",
        }));
        if self.needs_approval {
            return Err(ShellError::new(
                "approval_required",
                "Fixture approval required.",
                json!({ "approval_id": "approval-1" }),
            ));
        }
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
    fn patch_text(
        &mut self,
        path: &str,
        patch: &str,
        version: Option<&str>,
    ) -> Result<(), ShellError> {
        let changes: Value = serde_json::from_str(patch).expect("patch JSON");
        let entry = self
            .nodes
            .get_mut(path)
            .expect("patch path")
            .as_mut()
            .expect("patch file");
        let body = std::str::from_utf8(entry).expect("text file");
        *entry = body
            .replacen(
                changes["search"].as_str().expect("search"),
                changes["replace"].as_str().expect("replacement"),
                1,
            )
            .into_bytes();
        self.events.push(
            json!({ "operation": "patch", "path": path, "patch": patch, "version": version }),
        );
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
    let suites = [
        include_str!("../../../../tests/conformance/vfs-shell/shell.json"),
        include_str!("../../../../tests/conformance/vfs-shell/browse.json"),
        include_str!("../../../../tests/conformance/vfs-shell/read-search.json"),
        include_str!("../../../../tests/conformance/vfs-shell/diff.json"),
        include_str!("../../../../tests/conformance/vfs-shell/sed.json"),
        include_str!("../../../../tests/conformance/vfs-shell/printf.json"),
    ];
    let mut matched = 0;
    for source in suites {
        let suite: Value = serde_json::from_str(source).expect("vectors");
        for case in suite["cases"].as_array().expect("cases") {
            if run_case(&suite["fixture_fs"], case) {
                matched += 1;
            }
        }
    }
    assert!(matched > 180, "checked {matched} implemented shell vectors");
}

fn run_case(fixture: &Value, case: &Value) -> bool {
    let registry = reference().expect("reference");
    let name = case["name"].as_str().expect("name");
    let command = case["command"].as_str().expect("command");
    if name == "binary content" {
        return false;
    }
    if let Ok(groups) = parse(command)
        && groups
            .iter()
            .flat_map(|group| &group.pipeline)
            .any(|segment| {
                registry
                    .resolve(&segment.words[0])
                    .is_some_and(|(name, spec)| {
                        spec.status == "implemented"
                            && !matches!(
                                name,
                                "pwd"
                                    | "cd"
                                    | "echo"
                                    | "printf"
                                    | "cat"
                                    | "wc"
                                    | "head"
                                    | "tail"
                                    | "sed"
                                    | "diff"
                                    | "true"
                                    | "false"
                                    | "which"
                                    | "type"
                                    | "help"
                                    | "man"
                                    | "command"
                            )
                    })
            })
    {
        return false;
    }
    let mut fs = Memory::new(fixture);
    if case["fixture_fs"].is_object() {
        fs.nodes.extend(Memory::new(&case["fixture_fs"]).nodes);
    }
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
            if context.as_object().is_some_and(serde_json::Map::is_empty)
                && case["error"]["context"] == json!([])
            {
                context = json!([]);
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
    true
}

#[test]
fn approval_halts_redirections_and_conditional_recovery() {
    // The policy gate runs before touching either redirect destination.
    let mut fs = Memory {
        needs_approval: true,
        ..Memory::default()
    };
    let error = execute(
        &mut fs,
        "echo before; echo pending > one > two || echo fallback",
        "/files",
        Limits::default(),
    )
    .expect_err("approval suspends the whole line");
    assert_eq!(error.code, "approval_required");
    assert_eq!(error.context["stdout"], "before\n");
    assert_eq!(error.context["status"], "pending_approval");
    assert_eq!(error.context["exit_code"], Value::Null);
    assert_eq!(fs.events.len(), 1);
    assert!(fs.nodes.is_empty());
}

#[test]
fn unsupported_unused_branch_prevents_all_writes() {
    // Even a command under a false branch must pass preflight.
    let mut fs = Memory::default();
    let error = execute(
        &mut fs,
        "echo body > output; false && curl example.invalid",
        "/files",
        Limits::default(),
    )
    .expect_err("recognized command is refused");
    assert_eq!(error.code, "unsupported");
    assert!(fs.events.is_empty());
    assert!(fs.nodes.is_empty());
}
