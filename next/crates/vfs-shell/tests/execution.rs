//! Exercise the executor entry point with already-ported PHP shell scenarios.

use serde_json::{Value, json};
use std::collections::BTreeMap;
use vfs_shell::{
    Content, CursorBinding, CursorPayload, Entry, FileKind, Filesystem, Limits, PageLimits,
    ReadPage, Session, ShellError, WriteAuthorization, execute, execute_with_cursor, parse,
    reference,
};

#[derive(Default)]
struct Memory {
    nodes: BTreeMap<String, Option<Vec<u8>>>,
    events: Vec<Value>,
    needs_approval: bool,
    preview_enabled: bool,
    preview_base: Option<BTreeMap<String, Option<Vec<u8>>>>,
    preview_changes: Vec<vfs_shell::IntendedChange>,
    item_key: Option<String>,
    write_items: Vec<Option<String>>,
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

    fn read_page(
        &mut self,
        path: &str,
        limits: PageLimits,
        cursor: Option<&str>,
    ) -> Result<ReadPage, ShellError> {
        let mut bytes = self.read_content(path, limits.content)?.bytes;
        if path != "/files/paged.ndjson" {
            if cursor.is_some() {
                return Err(invalid_fixture_cursor());
            }
            let length = bytes.len();
            bytes.truncate(limits.bytes);
            return Ok(ReadPage {
                bytes,
                total_bytes: Some(length),
                clipped: length > limits.bytes,
                next_cursor: None,
                seen_before: 0,
                returned: 1,
            });
        }
        // The fixture uses serializable payloads in place of random ciphertext.
        // The production adapter authenticates the opaque token before decode.
        let binding = CursorBinding {
            path,
            adapter: "fixture-ndjson-v1",
            scope: "9aade1bc3d4a939e232d3b676ac5477e89d49a64dcf68ddc6469450d8b102d48",
        };
        let (offset, seen_before) = if let Some(cursor) = cursor {
            let value: Value =
                serde_json::from_str(cursor).map_err(|_| invalid_fixture_cursor())?;
            let payload = CursorPayload::decode(value)?;
            let (state, seen) = payload.bind(&binding)?;
            (
                state["offset"].as_u64().expect("fixture offset") as usize,
                seen as usize,
            )
        } else {
            (0, 0)
        };
        let records = bytes.split_inclusive(|&byte| byte == b'\n');
        let total = records.clone().count();
        let chunk: Vec<_> = records.skip(offset).take(limits.entries).collect();
        let returned = chunk.len();
        let offset = offset + returned;
        let next_cursor = if offset < total {
            let payload = CursorPayload::new(
                &binding,
                json!({ "offset": offset }),
                (seen_before + returned) as u64,
            )?;
            Some(serde_json::to_string(&payload).expect("fixture token"))
        } else {
            None
        };
        Ok(ReadPage {
            bytes: chunk.concat(),
            next_cursor,
            seen_before,
            returned,
            total_bytes: None,
            clipped: false,
        })
    }

    fn begin_execution(&mut self, mode: vfs_shell::ExecutionMode) -> Result<(), ShellError> {
        if mode == vfs_shell::ExecutionMode::DryRun {
            if !self.preview_enabled {
                return Err(ShellError::unsupported("Fixture preview disabled."));
            }
            self.preview_base = Some(self.nodes.clone());
        }
        Ok(())
    }

    fn intended_changes(&mut self) -> Result<Vec<vfs_shell::IntendedChange>, ShellError> {
        Ok(std::mem::take(&mut self.preview_changes))
    }

    fn discard_preview(&mut self) {
        self.nodes = self.preview_base.take().expect("preview exists");
    }

    fn set_item_key(&mut self, key: Option<&str>) {
        self.item_key = key.map(str::to_owned);
    }

    fn authorize_write(&mut self, request: WriteAuthorization<'_>) -> Result<(), ShellError> {
        assert_eq!(request.item_key, self.item_key.as_deref());
        if request.mode == vfs_shell::ExecutionMode::DryRun {
            assert!(self.preview_base.is_some());
            return Ok(());
        }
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
        let old = self
            .nodes
            .insert(path.into(), Some(bytes.to_vec()))
            .flatten();
        if self.preview_base.is_some() {
            self.preview_changes.push(vfs_shell::IntendedChange {
                path: path.into(),
                operation: "overwrite".into(),
                item_key: self.item_key.clone(),
                detail: vfs_shell::ChangeDetail::BeforeAfter {
                    old,
                    new: Some(bytes.to_vec()),
                },
            });
            return Ok(());
        }
        self.write_items.push(self.item_key.clone());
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
        let old = self.preview_base.is_some().then(|| entry.clone());
        let body = std::str::from_utf8(entry).expect("text file");
        *entry = body
            .replacen(
                changes["search"].as_str().expect("search"),
                changes["replace"].as_str().expect("replacement"),
                1,
            )
            .into_bytes();
        if let Some(old) = old {
            self.preview_changes.push(vfs_shell::IntendedChange {
                path: path.into(),
                operation: "patch".into(),
                item_key: self.item_key.clone(),
                detail: vfs_shell::ChangeDetail::BeforeAfter {
                    old: Some(old),
                    new: Some(entry.clone()),
                },
            });
            return Ok(());
        }
        self.events.push(
            json!({ "operation": "patch", "path": path, "patch": patch, "version": version }),
        );
        Ok(())
    }
}

fn invalid_fixture_cursor() -> ShellError {
    CursorPayload::decode(Value::Null).expect_err("invalid cursor")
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
        include_str!("../../../../tests/conformance/vfs-shell/limits-paging.json"),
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
    let mut expected = case.clone();
    if let Some(overrides) = case["expected_fix"]["expected"].as_object() {
        let target = expected.as_object_mut().expect("case object");
        for (field, value) in overrides {
            target.insert(field.clone(), value.clone());
        }
    }
    let case = &expected;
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
    let mut limits = Limits::default();
    if let Some(bytes) = case["budget"]["maxBytes"].as_u64() {
        limits.read_bytes = bytes as usize;
    }
    if let Some(entries) = case["budget"]["maxEntries"].as_u64() {
        limits.max_entries = entries as usize;
    }
    if let Some(bytes) = case["budget"]["maxOutputBytes"].as_i64() {
        limits.output_bytes = Some(bytes);
    }
    let cursor = match &case["cursor"] {
        Value::String(token) => Some(token.clone()),
        token @ Value::Object(_) => Some(token.to_string()),
        _ => None,
    };
    let result = execute_with_cursor(
        &mut fs,
        command,
        &mut Session::new(case["cwd"].as_str().expect("cwd")),
        limits,
        cursor.as_deref(),
    );
    match result {
        Ok(execution) => {
            let mut actual = serde_json::to_value(execution).expect("result JSON");
            if let Some(token) = actual["next_cursor"].as_str() {
                let stdout = actual["stdout"].as_str().expect("stdout").replace(
                    &format!("pass cursor \"{token}\""),
                    &format!("pass cursor {token}"),
                );
                actual["next_cursor"] = serde_json::from_str(token).expect("decoded fixture token");
                actual["stdout"] = json!(stdout);
            }
            assert_eq!(actual["next_cursor"], case["next_cursor"], "{name}, cursor");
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
        &mut Session::new("/files"),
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
        &mut Session::new("/files"),
        Limits::default(),
    )
    .expect_err("recognized command is refused");
    assert_eq!(error.code, "unsupported");
    assert!(fs.events.is_empty());
    assert!(fs.nodes.is_empty());
}

#[test]
fn persists_session_and_resolves_app_commands_in_bin() {
    struct Report;

    impl vfs_shell::Command for Report {
        fn run(
            &self,
            context: &mut vfs_shell::CommandContext<'_, '_>,
        ) -> Result<vfs_shell::CommandOutput, ShellError> {
            context.session().variables.insert(
                "REPORT_SENT".to_owned(),
                vfs_shell::Variable {
                    value: "yes".to_owned(),
                    exported: true,
                },
            );
            Ok(vfs_shell::CommandOutput {
                stdout: context.stdin().to_vec(),
                ..vfs_shell::CommandOutput::default()
            })
        }
    }

    let report = Report;
    let mut registry = vfs_shell::CommandRegistry::default();
    registry
        .register(
            "report",
            vfs_shell::CommandHelp {
                summary: "Collect the provided stdin.".to_owned(),
                usage: "report".to_owned(),
                markdown: "Collect the provided stdin.\n".to_owned(),
            },
            &report,
        )
        .expect("register app command");
    assert!(registry.lookup("/bin/report").is_some());
    assert!(registry.names().contains(&"report"));

    let mut fs = Memory::new(&json!({ "/files": null, "/files/sub": null }));
    let mut session = Session::new("/files");
    execute(&mut fs, "cd sub; false", &mut session, Limits::default()).expect("first call");
    let stored = serde_json::to_string(&session).expect("saved session");
    let mut session = serde_json::from_str(&stored).expect("rehydrated session");
    let result = vfs_shell::execute_registered(
        &mut fs,
        "echo $? | /bin/report; which /bin/report",
        &mut session,
        Limits::default(),
        None,
        &registry,
    )
    .expect("second call");
    assert_eq!(result.stdout, "1\nreport\n");
    assert_eq!(result.cwd, "/files/sub");
    assert!(session.variables["REPORT_SENT"].exported);
}

#[test]
fn stops_at_the_execution_budget_before_the_next_mutation() {
    // The limit is shared across the full list and applies before storage.
    let mut fs = Memory::default();
    let mut session = Session::new("/files");
    let error = execute(
        &mut fs,
        "echo first; echo never > target",
        &mut session,
        Limits {
            max_steps: 1,
            ..Limits::default()
        },
    )
    .expect_err("step budget prevents the second command");
    assert_eq!(
        error.message,
        "VFS script exceeded its execution step budget."
    );
    assert_eq!(error.context["stdout"], "first\n");
    assert_eq!(session.last_status, 2);
    assert!(fs.events.is_empty());
}

#[test]
fn previews_changes_with_read_your_writes_and_discards_them_on_exit() {
    use vfs_shell::{ExecutionMode, ExecutionOptions, execute_with_options};
    let mut fs = Memory::new(&json!({ "/files": null, "/files/target": "old\n" }));
    fs.preview_enabled = true;
    fs.needs_approval = true;
    let mut session = Session::new("/");
    let options = ExecutionOptions {
        mode: ExecutionMode::DryRun,
        ..ExecutionOptions::default()
    };
    let run = execute_with_options(
        &mut fs,
        "cd files; echo new >> target; cat target",
        &mut session,
        Limits::default(),
        &Default::default(),
        options,
    )
    .expect("preview can read its own append");
    assert_eq!(run.stdout, "old\nnew\n");
    assert_eq!(run.exit_code, 0);
    let changes = run.intended_changes.expect("preview change set");
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].path, "/files/target");
    assert!(matches!(&changes[0].detail,
        vfs_shell::ChangeDetail::BeforeAfter { old: Some(old), new: Some(new) }
            if old == b"old\n" && new == b"old\nnew\n"
    ));
    assert_eq!(
        fs.nodes["/files/target"].as_deref(),
        Some(b"old\n".as_slice())
    );
    assert_eq!(session.cwd, "/");
    assert!(fs.events.is_empty());

    let error = execute_with_options(
        &mut fs,
        "echo temporary >/files/new; cat /missing",
        &mut session,
        Limits::default(),
        &Default::default(),
        options,
    )
    .expect_err("missing input");
    assert_eq!(error.context["intended_changes"][0]["path"], "/files/new");
    assert!(!fs.nodes.contains_key("/files/new"));
}

#[test]
fn receipts_skip_only_prior_successes_and_survive_approval() {
    use vfs_shell::{
        Command, CommandContext, CommandHelp, CommandOutput, CommandRegistry, ExecutionMode,
        ExecutionOptions, ItemOutcome, ItemReceipt, execute_with_options,
    };
    struct Batch;
    impl Command for Batch {
        fn run(&self, cx: &mut CommandContext<'_, '_>) -> Result<CommandOutput, ShellError> {
            for key in cx.argv().to_vec() {
                let item = cx.run_item(&key, |cx| {
                    let path = format!("/files/{key}");
                    if key == "failed" {
                        return Err(ShellError::invalid("Fixture item failed."));
                    }
                    if key == "approval" {
                        return Err(ShellError::new(
                            "approval_required",
                            "Fixture approval.",
                            json!({}),
                        ));
                    }
                    cx.authorize_write(&path)?;
                    cx.filesystem().overwrite(&path, b"done\n", None)
                });
                if let Err(error) = item
                    && error.code == "approval_required"
                {
                    return Err(error);
                }
            }
            Ok(CommandOutput::default())
        }
    }

    let mut registry = CommandRegistry::default();
    registry
        .register(
            "batch",
            CommandHelp {
                summary: "Fixture batch".into(),
                usage: "batch ITEM ...".into(),
                markdown: String::new(),
            },
            &Batch,
        )
        .expect("register batch");
    let resume = [
        ItemReceipt {
            key: "done".into(),
            mode: ExecutionMode::Apply,
            outcome: ItemOutcome::Ok,
            error_code: None,
        },
        ItemReceipt {
            key: "preview".into(),
            mode: ExecutionMode::DryRun,
            outcome: ItemOutcome::Ok,
            error_code: None,
        },
    ];
    let mut fs = Memory::new(&json!({ "/files": null }));
    let preview_error = execute_with_options(
        &mut fs,
        "echo staged >/files/first; batch preview",
        &mut Session::new("/files"),
        Limits::default(),
        &registry,
        ExecutionOptions {
            mode: ExecutionMode::DryRun,
            ..ExecutionOptions::default()
        },
    )
    .expect_err("app commands must opt into previews before any writes");
    assert_eq!(
        preview_error.message,
        "This command cannot run in dry-run mode."
    );
    assert!(!fs.nodes.contains_key("/files/first"));

    let result = execute_with_options(
        &mut fs,
        "batch done preview failed approval",
        &mut Session::new("/files"),
        Limits::default(),
        &registry,
        ExecutionOptions {
            resume: &resume,
            ..ExecutionOptions::default()
        },
    )
    .expect_err("pending batch approval");
    let receipts: Vec<ItemReceipt> = serde_json::from_value(result.context["receipts"].clone())
        .expect("typed receipts survive the error envelope");
    assert_eq!(
        receipts.iter().map(|r| r.outcome).collect::<Vec<_>>(),
        [
            ItemOutcome::Skipped {
                previously_succeeded: true
            },
            ItemOutcome::Ok,
            ItemOutcome::Failed,
            ItemOutcome::NeedsApproval,
        ]
    );
    assert_eq!(fs.write_items, [Some("preview".into())]);
    assert!(fs.item_key.is_none());
}
