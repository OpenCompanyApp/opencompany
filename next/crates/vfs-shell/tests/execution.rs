//! Replay the PHP shell corpus against the executor and its filesystem boundary.

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};
use vfs_shell::{
    Content, CursorBinding, CursorPayload, Entry, FileKind, Filesystem, Limits, ListPage, Mutation,
    MutationResult, PageLimits, ReadPage, Session, ShellError, WriteAuthorization, classify_effect,
    execute, execute_with_cursor, parse,
};

#[derive(Default)]
struct Memory {
    nodes: BTreeMap<String, Option<Vec<u8>>>,
    events: Vec<Value>,
    needs_approval: bool,
    denied: bool,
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
            let bytes = match node {
                Value::Null => None,
                Value::String(body) => Some(body.as_bytes().to_vec()),
                binary => Some(
                    STANDARD
                        .decode(binary["base64"].as_str().expect("binary fixture"))
                        .expect("base64"),
                ),
            };
            memory.nodes.insert(path.to_owned(), bytes);
        }
        memory
    }

    fn subtree(&self, path: &str) -> Vec<String> {
        let prefix = format!("{}/", path.trim_end_matches('/'));
        self.nodes
            .keys()
            .filter(|key| **key == path || key.starts_with(&prefix))
            .cloned()
            .collect()
    }

    fn stage_node(&mut self, path: &str, node: Option<Option<Vec<u8>>>, operation: &str) {
        let new = node.clone().flatten();
        let old = match node {
            Some(node) => self.nodes.insert(path.into(), node),
            None => self.nodes.remove(path),
        }
        .flatten();
        if self.preview_base.is_some() {
            self.preview_changes.push(vfs_shell::IntendedChange {
                path: path.into(),
                operation: operation.into(),
                item_key: self.item_key.clone(),
                detail: vfs_shell::ChangeDetail::BeforeAfter { old, new },
            });
        }
    }

    fn version(&self, path: &str) -> Option<String> {
        self.nodes
            .get(path)
            .and_then(Option::as_ref)
            .map(|bytes| format!("{:x}", Sha256::digest(bytes)))
    }

    fn check_version(&self, path: &str, given: Option<&str>) -> Result<(), ShellError> {
        if let Some(given) = given {
            let current = self.version(path);
            if current.as_deref() != Some(given) {
                return Err(ShellError::new(
                    "conflict",
                    format!("Version conflict for {path}: it changed since your read."),
                    json!({"path": path, "current_version": current, "given_version": given}),
                ));
            }
        }
        Ok(())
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
                format!("Path is not readable as text: {path}"),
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
            version: self.version(path),
            capabilities: if node.is_some() {
                vec!["read".into(), "write".into()]
            } else {
                vec!["browse".into(), "read".into()]
            },
            metadata: if let Some(bytes) = node {
                let mime = match path.rsplit_once('.').map(|(_, ext)| ext) {
                    Some("bin") => "application/octet-stream",
                    Some("json") => "application/json",
                    Some("csv") => "text/csv",
                    Some("ndjson") => "application/x-ndjson",
                    _ => "text/plain",
                };
                json!({"size":bytes.len(),"mime_type":mime,"updated_at":"2026-01-02T03:04:05+00:00"})
                    .as_object().cloned().expect("metadata object")
            } else {
                Default::default()
            },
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

    fn now(&self) -> std::time::SystemTime {
        std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_767_409_445)
    }

    fn shell_identity(&self) -> Option<(&str, &str)> {
        Some(("workspace-1", "agent-1"))
    }

    fn open_cursor(&mut self, token: &str) -> Result<CursorPayload, ShellError> {
        CursorPayload::decode(serde_json::from_str(token).map_err(|_| invalid_fixture_cursor())?)
    }

    fn seal_cursor(&mut self, payload: &CursorPayload) -> Result<String, ShellError> {
        Ok(serde_json::to_string(payload).expect("fixture token"))
    }

    fn list_page(
        &mut self,
        path: &str,
        limits: PageLimits,
        cursor: Option<&str>,
    ) -> Result<ListPage, ShellError> {
        let binding = CursorBinding {
            path,
            adapter: "compatibility-offset-v1",
            scope: "9aade1bc3d4a939e232d3b676ac5477e89d49a64dcf68ddc6469450d8b102d48",
        };
        let (offset, seen_before) = if let Some(token) = cursor {
            let payload = self.open_cursor(token)?;
            let (state, seen) = payload.bind(&binding)?;
            (
                state["offset"]
                    .as_u64()
                    .ok_or_else(invalid_fixture_cursor)? as usize,
                seen as usize,
            )
        } else {
            (0, 0)
        };
        let request = offset.saturating_add(limits.entries).saturating_add(1);
        let mut entries: Vec<_> = self
            .list_bounded(path, request, request)?
            .into_iter()
            .skip(offset)
            .collect();
        let next_cursor = if entries.len() > limits.entries {
            entries.truncate(limits.entries);
            let next = CursorPayload::new(
                &binding,
                json!({"offset":offset+entries.len()}),
                (seen_before + entries.len()) as u64,
            )?;
            Some(self.seal_cursor(&next)?)
        } else {
            None
        };
        Ok(ListPage {
            entries,
            next_cursor,
            seen_before,
        })
    }

    fn read_content(&mut self, path: &str, _: usize) -> Result<Content, ShellError> {
        match self.nodes.get(path) {
            Some(Some(bytes)) => Ok(Content {
                bytes: bytes.clone(),
                version: self.version(path),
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
                poll_cursor: None,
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
            poll_cursor: None,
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
            "action_class": request.action_class,
        }));
        if self.denied {
            let reason = "fixture policy denied this operation";
            let subject = request.subject;
            return Err(ShellError::new(
                "permission_denied",
                format!("Permission denied for {subject}: {reason}"),
                json!({"path": subject, "reason": reason}),
            ));
        }
        if self.needs_approval {
            return Err(ShellError::new(
                "approval_required",
                "Fixture approval required.",
                json!({ "approval_id": "approval-1" }),
            ));
        }
        Ok(())
    }

    // Structural operations use the same staged view as regular writes.
    fn mutate(&mut self, operation: Mutation<'_>) -> Result<MutationResult, ShellError> {
        let (path, status, event) = match operation {
            Mutation::Directory(path) => {
                let mut missing_parents = Vec::new();
                let mut parent = path;
                while !self.nodes.contains_key(parent) {
                    missing_parents.push(parent);
                    parent = parent_path(parent);
                }
                self.check_directory(parent)?;
                for directory in missing_parents.into_iter().rev() {
                    self.stage_node(directory, Some(None), "mkdir");
                }
                (path, "created", json!({"operation":"mkdir", "path":path}))
            }
            Mutation::Create(path) => {
                self.check_directory(parent_path(path))?;
                if self.nodes.contains_key(path) {
                    return Err(ShellError::new(
                        "conflict",
                        "Path already exists.",
                        json!({"path": path}),
                    ));
                }
                self.stage_node(path, Some(Some(Vec::new())), "create");
                (
                    path,
                    "created",
                    json!({"operation":"write", "path":path, "mode":"create", "version":null,
                    "permission_already_checked":true, "content":""}),
                )
            }
            Mutation::Touch(path) => {
                self.check_directory(parent_path(path))?;
                let old = self.nodes.get(path).cloned();
                self.stage_node(path, old.clone().or(Some(Some(Vec::new()))), "touch");
                (
                    path,
                    if old.is_some() { "touched" } else { "created" },
                    json!({"operation":"touch","path":path}),
                )
            }
            Mutation::Copy {
                source,
                destination,
            } => {
                let node = self
                    .nodes
                    .get(source)
                    .cloned()
                    .ok_or_else(|| missing(source))?;
                self.check_directory(parent_path(destination))?;
                self.stage_node(destination, Some(node), "copy");
                (
                    destination,
                    "copied",
                    json!({"operation":"copy","source":source,"destination":destination}),
                )
            }
            Mutation::Move {
                source,
                destination,
                replace,
            } => {
                self.stat(source)?;
                if source == destination {
                    return Ok(MutationResult {
                        status: "unchanged".into(),
                        path: source.into(),
                    });
                }
                self.check_directory(parent_path(destination))?;
                if replace && self.nodes.contains_key(destination) {
                    self.stage_node(destination, None, "remove");
                    if self.preview_base.is_none() {
                        self.events
                            .push(json!({"operation":"remove","path":destination}));
                    }
                }
                for path in self.subtree(source) {
                    let node = self.nodes.get(&path).cloned();
                    self.stage_node(
                        &format!("{destination}{}", &path[source.len()..]),
                        node,
                        "move",
                    );
                    self.stage_node(&path, None, "move");
                }
                (
                    destination,
                    "moved",
                    json!({"operation":"move","source":source,"destination":destination}),
                )
            }
            Mutation::Remove { path, recursive } => {
                self.stat(path)?;
                let subtree = self.subtree(path);
                assert!(recursive || subtree.len() == 1);
                for node in subtree {
                    self.stage_node(&node, None, "remove");
                }
                (path, "deleted", json!({"operation":"remove","path":path}))
            }
            Mutation::Truncate(path) => {
                self.stat(path)?;
                self.stage_node(path, Some(Some(Vec::new())), "truncate");
                (path, "updated", json!({"operation":"truncate","path":path}))
            }
        };
        if self.preview_base.is_none() {
            self.events.push(event);
        }
        Ok(MutationResult {
            status: status.into(),
            path: path.into(),
        })
    }

    fn temporary_name_component(&mut self, length: usize) -> Result<String, ShellError> {
        Ok("r".repeat(length))
    }

    fn overwrite(
        &mut self,
        path: &str,
        bytes: &[u8],
        version: Option<&str>,
    ) -> Result<(), ShellError> {
        let parent =
            path.rsplit_once('/').map_or(
                "/",
                |(parent, _)| {
                    if parent.is_empty() { "/" } else { parent }
                },
            );
        match self.nodes.get(parent) {
            Some(None) => {}
            Some(Some(_)) => {
                return Err(ShellError::new(
                    "not_writable",
                    format!("Path is not writable through VFS: {path}"),
                    json!({"path": path}),
                ));
            }
            None => return Err(missing(parent)),
        }
        self.check_version(path, version)?;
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
        let content = match std::str::from_utf8(bytes) {
            _ if matches!(
                path,
                "/files/fixture.tar" | "/files/fixture.tgz" | "/files/fixture.zip"
            ) =>
            {
                json!({"archive":path.rsplit('.').next()})
            }
            Ok(text) if !text.contains('\0') => json!(text),
            _ => json!({"base64": STANDARD.encode(bytes)}),
        };
        self.events.push(json!({
            "operation": "write", "path": path, "mode": "overwrite", "version": version,
            "permission_already_checked": true, "content": content,
        }));
        Ok(())
    }
    fn patch_text(
        &mut self,
        path: &str,
        patch: &str,
        version: Option<&str>,
    ) -> Result<(), ShellError> {
        self.check_version(path, version)?;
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

fn parent_path(path: &str) -> &str {
    path.rsplit_once('/')
        .map(|(parent, _)| parent)
        .filter(|parent| !parent.is_empty())
        .unwrap_or("/")
}

fn missing(path: &str) -> ShellError {
    ShellError::new(
        "not_found",
        format!("Path not found: {path}"),
        json!({ "path": path }),
    )
}

#[test]
fn transform_programs_share_shell_limits() {
    // An empty awk loop and a jq generator both consume the script budget.
    for command in ["awk 'BEGIN { for (;;) {} }'", "jq -n '[range(100000)?]'"] {
        let limits = Limits {
            max_steps: 10,
            ..Limits::default()
        };
        let error = execute(
            &mut Memory::new(&json!({})),
            command,
            &mut Session::new("/"),
            limits,
        )
        .expect_err("engine work must debit the shell meter");
        assert!(error.message.contains("step budget"), "{error}");
    }
}

#[test]
fn jq_select_combines_comparisons_and_booleans() {
    // Exercise comparisons inside select, including not on a piped predicate.
    let result = execute(
        &mut Memory::new(&json!({})),
        "jq -nc '[range(6) | select(. >= 1 and . <= 4 and (. == 2 | not) or . > 4)]'",
        &mut Session::new("/"),
        Limits::default(),
    )
    .expect("valid jq filter");
    assert_eq!(result.stdout, "[1,3,4,5]\n");
}

#[test]
fn jq_preserves_integer_precision_and_large_integer_inputs() {
    // Preserve PHP's signed integers and bigint-as-string behavior with
    // either serde_json number representation in the workspace.
    let result = execute(
        &mut Memory::new(&json!({})),
        r#"jq -c '[.a + 1, .b, .c, .d]' <<< '{"a":9007199254740993,"b":18446744073709551616,"c":-9223372036854775809,"d":{"$serde_json::private::Number":"5"}}'"#,
        &mut Session::new("/"),
        Limits::default(),
    )
    .expect("valid JSON");
    assert_eq!(
        result.stdout,
        "[9007199254740994,\"18446744073709551616\",\"-9223372036854775809\",{\"$serde_json::private::Number\":\"5\"}]\n"
    );
}

#[test]
fn shell_conformance_ratchet() {
    // Replay the complete corpus. Keep the empty file as an explicit lock
    // against reintroducing a deferred parity list.
    let directory =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../tests/conformance/vfs-shell");
    let pending = fs::read(directory.join("pending.txt")).expect("pending vectors");
    assert!(pending.is_empty(), "pending.txt must be empty");
    let mut suites: Vec<_> = fs::read_dir(&directory)
        .expect("conformance directory")
        .map(|entry| entry.expect("directory entry").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .collect();
    suites.sort_unstable();
    let mut problems = Vec::new();
    let mut identities = BTreeSet::new();
    let mut total_pass = 0;
    let mut total_failed = 0;
    for path in suites {
        let family = path
            .file_stem()
            .and_then(|name| name.to_str())
            .expect("suite name");
        let suite: Value = serde_json::from_slice(&fs::read(path.as_path()).expect("vectors file"))
            .expect("vectors JSON");
        if suite["format"] == "opencompany.vfs-reference/v1" {
            continue;
        }
        assert_eq!(
            suite["format"], "opencompany.vfs-shell/v1",
            "{family} format"
        );
        let mut pass = 0;
        let mut failed = 0;
        for case in suite["cases"].as_array().expect("cases") {
            let name = case["name"].as_str().expect("name");
            let id = format!("{family}: {name}");
            assert!(identities.insert(id.clone()), "duplicate vector {id}");
            let differences = replay_case(&suite["fixture_fs"], case);
            if differences.is_empty() {
                pass += 1;
            } else {
                failed += 1;
                problems.push(format!("MISMATCH {id} | {}", differences.join(", ")));
            }
        }
        println!("{family}: {pass} pass, {failed} failed");
        total_pass += pass;
        total_failed += failed;
    }
    println!("total: {total_pass} pass, {total_failed} failed, 0 pending");
    assert!(
        problems.is_empty(),
        "conformance ratchet changes:\n{}",
        problems.join("\n")
    );
}

fn replay_case(fixture: &Value, case: &Value) -> Vec<String> {
    let mut expected = case.clone();
    if let Some(overrides) = case["expected_fix"]["expected"].as_object() {
        let target = expected.as_object_mut().expect("case object");
        for (field, value) in overrides {
            target.insert(field.clone(), value.clone());
        }
    }
    let case = &expected;
    let cwd = case["cwd"].as_str().expect("cwd");
    let command = case["command"].as_str().expect("command");
    let mut fs = Memory::new(fixture);
    if case["fixture_fs"].is_object() {
        fs.nodes.extend(Memory::new(&case["fixture_fs"]).nodes);
    }
    fs.needs_approval = case["policy"] == "approval";
    fs.denied = case["policy"] == "deny";

    let budget = &case["budget"];
    let mut limits = Limits::default();
    for (key, limit) in [
        ("maxBytes", &mut limits.read_bytes),
        ("maxEntries", &mut limits.max_entries),
        ("maxDepth", &mut limits.max_depth),
        ("maxFiles", &mut limits.max_files),
        ("maxMatches", &mut limits.max_matches),
    ] {
        if let Some(value) = budget[key].as_u64() {
            *limit = usize::try_from(value).expect("fixture budget fits usize");
        }
    }
    limits.output_bytes = budget["maxOutputBytes"].as_i64();
    let mut differences = Vec::new();
    let cursor = if let Some(command) = case["cursor_from"].as_str() {
        match execute(&mut fs, command, &mut Session::new(cwd), limits) {
            Ok(first) if first.next_cursor.is_some() => {
                let cursor = first.next_cursor.expect("cursor");
                if decode_fixture_cursor(&cursor) != case["cursor"] {
                    differences.push("cursor_from payload".into());
                }
                Some(cursor)
            }
            _ => {
                differences.push("cursor_from did not produce a cursor".into());
                None
            }
        }
    } else {
        match &case["cursor"] {
            Value::String(token) => Some(token.clone()),
            token @ Value::Object(_) => Some(token.to_string()),
            _ => None,
        }
    };

    let result = execute_with_cursor(
        &mut fs,
        command,
        &mut Session::new(cwd),
        limits,
        cursor.as_deref(),
    );
    let mut actual = match result {
        Ok(execution) => {
            let mut actual = serde_json::to_value(execution).expect("result JSON");
            let output = actual.as_object_mut().expect("execution object");
            let cwd = output.remove("cwd").expect("execution cwd");
            output.insert("final_cwd".into(), cwd);
            normalize_cursor(output);
            actual
        }
        Err(error) => {
            let mut context = error.context;
            let mut stdout = json!("");
            let mut stderr = json!(error.message);
            let mut exit = if error.code == "approval_required" {
                Value::Null
            } else {
                json!(2)
            };
            if let Some(map) = context.as_object_mut() {
                normalize_cursor(map);
                stdout = map.remove("stdout").unwrap_or(stdout);
                stderr = map.remove("stderr").unwrap_or(stderr);
                exit = map.remove("exit_code").unwrap_or(exit);
                if map.is_empty() {
                    context = json!([]);
                }
            }
            json!({
                "ok": false,
                "stdout": stdout,
                "stderr": stderr,
                "exit_code": exit,
                "error": {"code": error.code, "message": error.message, "context": context}
            })
        }
    };

    if case.get("syntax").is_some() || case.get("syntax_error").is_some() {
        match parse(command) {
            Ok(groups) => actual["syntax"] = json!(groups),
            Err(error) => actual["syntax_error"] = json!(error),
        }
    }
    actual["effect"] = json!(classify_effect(command));
    actual["events"] = json!(fs.events);
    for key in [
        "ok",
        "exit_code",
        "class",
        "final_cwd",
        "stdout",
        "stderr",
        "truncated",
        "output_truncated",
        "next_cursor",
        "result",
        "error",
        "syntax",
        "syntax_error",
        "effect",
        "events",
    ] {
        if actual.get(key) != case.get(key) {
            differences.push(key.to_owned());
        }
    }
    differences
}

fn decode_fixture_cursor(token: &str) -> Value {
    serde_json::from_str(token).expect("fixture-produced cursor JSON")
}

fn normalize_cursor(output: &mut serde_json::Map<String, Value>) {
    if let Some(token) = output
        .get("next_cursor")
        .and_then(Value::as_str)
        .map(str::to_owned)
    {
        output.insert("next_cursor".into(), decode_fixture_cursor(&token));
    }
    for key in ["stdout", "stderr"] {
        let Some(text) = output.get_mut(key) else {
            continue;
        };
        let Some(mut remaining) = text.as_str() else {
            continue;
        };
        // A script can display more than one continuation, even though its
        // envelope only returns the first token.
        let mut normalized = String::new();
        const PREFIX: &str = "pass cursor \"";
        while let Some((before, after)) = remaining.split_once(PREFIX) {
            normalized.push_str(before);
            let mut parser = serde_json::Deserializer::from_str(after).into_iter::<Value>();
            let value = parser.next().and_then(Result::ok);
            let end = parser.byte_offset();
            if value.is_some_and(|value| CursorPayload::decode(value).is_ok())
                && after.as_bytes().get(end) == Some(&b'"')
            {
                normalized.push_str("pass cursor ");
                normalized.push_str(&after[..end]);
                remaining = &after[end + 1..];
            } else {
                normalized.push_str(PREFIX);
                remaining = after;
            }
        }
        normalized.push_str(remaining);
        *text = json!(normalized);
    }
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

#[test]
fn xargs_mutations_stage_and_resume_with_item_receipts() {
    // Both the structural write and the following listing use the same
    // overlay. Preview evidence is isolated and only durable apply receipts
    // are eligible to skip the corresponding virtual command.
    use vfs_shell::{ExecutionMode, ExecutionOptions, ItemOutcome, execute_with_options};
    let mut fs = Memory::new(&json!({"/files":null}));
    fs.preview_enabled = true;
    let script = "printf 'one\\ntwo\\n' | xargs -n1 mkdir; ls";
    let registry = Default::default();
    let mut session = Session::new("/files");
    let preview = execute_with_options(
        &mut fs,
        script,
        &mut session,
        Limits::default(),
        &registry,
        ExecutionOptions {
            mode: ExecutionMode::DryRun,
            ..ExecutionOptions::default()
        },
    )
    .expect("preview sees staged directories");
    assert_eq!(
        preview.stdout,
        "created /files/one\ncreated /files/two\none/\ntwo/\n"
    );
    let changes = preview.intended_changes.expect("staged directories");
    assert_eq!(changes.len(), 2);
    assert_eq!(preview.receipts.len(), 2);
    for (change, receipt) in changes.iter().zip(&preview.receipts) {
        assert_eq!(change.item_key.as_deref(), Some(receipt.key.as_str()));
        assert_eq!(receipt.outcome, ItemOutcome::Ok);
        assert!(!fs.nodes.contains_key(&change.path));
    }
    let apply = execute_with_options(
        &mut fs,
        script,
        &mut session,
        Limits::default(),
        &registry,
        ExecutionOptions {
            resume: &preview.receipts,
            ..ExecutionOptions::default()
        },
    )
    .expect("preview receipts do not skip apply");
    assert_eq!(apply.stdout, preview.stdout);
    let events = fs.events.len();
    let replay = execute_with_options(
        &mut fs,
        script,
        &mut session,
        Limits::default(),
        &registry,
        ExecutionOptions {
            resume: &apply.receipts,
            ..ExecutionOptions::default()
        },
    )
    .expect("resume skips successful items");
    assert_eq!(replay.stdout, "one/\ntwo/\n");
    assert_eq!(fs.events.len(), events);
    assert!(replay.receipts.iter().all(|receipt| matches!(
        receipt.outcome,
        ItemOutcome::Skipped {
            previously_succeeded: true
        }
    )));
}

#[test]
fn archive_extraction_reads_complete_files_even_with_a_short_display_limit() {
    // A display read clips these archives at maxBytes. Extraction must still
    // validate the full inputs and write exactly the original member bytes.
    let mut fs = Memory::new(&json!({
        "/files": null, "/files/out": null, "/files/other": null, "/files/a": "alpha\nbeta\n"
    }));
    let limits = Limits {
        read_bytes: 32,
        ..Limits::default()
    };
    let mut session = Session::new("/files");
    for command in [
        "tar -cf a.tar a; tar -xf a.tar -C out",
        "zip -q a.zip a; unzip -q -d other a.zip",
    ] {
        execute(&mut fs, command, &mut session, limits).expect("complete archive read");
    }
    for path in ["/files/out/a", "/files/other/a"] {
        assert_eq!(
            fs.nodes.get(path).and_then(Option::as_deref),
            Some(&b"alpha\nbeta\n"[..])
        );
    }
}

#[test]
fn truncated_archives_never_stage_even_the_complete_members() {
    // A valid first member must stay unwritten when a later member or the
    // ZIP directory is truncated. Exercise both path and pipeline inputs.
    let mut fs = Memory::new(&json!({
        "/files": null, "/files/out": null, "/files/a": "alpha\n", "/files/b": "beta\n"
    }));
    let limits = Limits::default();
    let mut session = Session::new("/files");
    execute(
        &mut fs,
        "tar -cf a.tar a b; zip -q a.zip a b",
        &mut session,
        limits,
    )
    .expect("create fixtures");
    fs.nodes
        .get_mut("/files/a.tar")
        .and_then(Option::as_mut)
        .expect("tar")
        .truncate(3 * 512 + 2);
    let prefix = fs.nodes["/files/a.tar"].as_ref().expect("tar bytes")[..1024].to_vec();
    fs.nodes.insert("/files/prefix.tar".into(), Some(prefix));
    let zip = fs
        .nodes
        .get_mut("/files/a.zip")
        .and_then(Option::as_mut)
        .expect("zip");
    zip.truncate(zip.len() - 10);
    for command in [
        "tar -xf a.tar -C out",
        "cat a.tar | tar -xf - -C out",
        "tar -xf prefix.tar -C out",
        "unzip -d out a.zip",
        "cat a.zip | unzip -d out -",
    ] {
        fs.events.clear();
        let error = execute(&mut fs, command, &mut session, limits).expect_err("truncated archive");
        assert_eq!(error.code, "invalid_request", "{command}");
        assert!(fs.events.is_empty(), "{command}: {:?}", fs.events);
    }
}

#[test]
fn archive_extraction_prechecks_member_count() {
    // All member quotas apply before the extraction write gate, including
    // when the first member would be valid on its own.
    let mut fs = Memory::new(&json!({
        "/files": null, "/files/out": null, "/files/a": "alpha", "/files/b": "beta"
    }));
    let mut session = Session::new("/files");
    execute(
        &mut fs,
        "tar -cf a.tar a b; zip -q a.zip a b",
        &mut session,
        Limits::default(),
    )
    .expect("create archive fixtures");
    let limits = Limits {
        max_files: 1,
        ..Limits::default()
    };
    for command in ["tar -xf a.tar -C out", "unzip -d out a.zip"] {
        fs.events.clear();
        let error = execute(&mut fs, command, &mut session, limits).expect_err("member limit");
        assert!(error.message.contains("maxFiles (1)"), "{command}: {error}");
        assert!(fs.events.is_empty(), "{command}: {:?}", fs.events);
    }
}

#[test]
fn archive_extraction_caps_compression_ratio_and_rejects_traversal() {
    // Check quotas even when the absolute byte ceiling is high enough, and
    // ensure unsafe member paths fail before write authorization.
    use std::io::{Cursor, Write};
    let mut fs = Memory::new(&json!({
        "/files": null, "/files/out": null, "/files/repetitive": "a".repeat(100_000)
    }));
    let limits = Limits::default();
    let mut session = Session::new("/files");
    execute(
        &mut fs,
        "gzip repetitive > data.gz; zip -q data.zip repetitive",
        &mut session,
        limits,
    )
    .expect("create compressed fixtures");
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    zip.start_file("../outside", zip::write::SimpleFileOptions::default())
        .expect("zip member");
    zip.write_all(b"member").expect("zip body");
    fs.nodes.insert(
        "/files/unsafe.zip".into(),
        Some(zip.finish().expect("zip").into_inner()),
    );
    for (command, diagnostic) in [
        ("gzip -d data.gz", "compression ratio"),
        ("unzip -d out data.zip", "compression ratio"),
        ("unzip -d out unsafe.zip", "unsafe"),
    ] {
        fs.events.clear();
        let error = execute(&mut fs, command, &mut session, limits).expect_err("archive rejected");
        assert!(error.message.contains(diagnostic), "{command}: {error}");
        assert!(fs.events.is_empty(), "{command}: {:?}", fs.events);
    }
}

#[test]
fn recursive_search_spends_its_file_budget_breadth_first() {
    // A deeply nested match must not displace a file from a shallower sibling.
    let mut fs = Memory::new(&json!({
        "/docs": null, "/docs/a": null, "/docs/a/deep": null, "/docs/b": null,
        "/docs/a/deep/first": "refund\n",
        "/docs/b/second": "refund\n"
    }));
    let result = execute(
        &mut fs,
        "rg -il refund /docs",
        &mut Session::default(),
        Limits {
            max_files: 1,
            max_depth: 4,
            ..Limits::default()
        },
    )
    .expect("search");
    assert_eq!(
        result.stdout,
        "/docs/b/second\n[truncated: searched 1 files without finishing the walk — raise maxFiles/maxDepth or narrow the path]\n"
    );
}
