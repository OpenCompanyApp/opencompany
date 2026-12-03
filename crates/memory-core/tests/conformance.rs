//! Runs the PHP conformance vectors through the public API.
//!
//! The vectors in `tests/conformance/memory/` are recorded by
//! `tests/Feature/Conformance/MemoryConformanceTest.php` and must pass here
//! unchanged. Every value is compared exactly, except floats, which round-trip
//! through JSON and are compared with an absolute tolerance of `1e-12`.

use std::{collections::BTreeMap, error::Error, fs, path::Path};

use chrono::{DateTime, Duration, Utc};
use memory_core::{
    budget, chunking, compaction,
    config::{
        ChunkingConfig, CompactionConfig, ContextWindowConfig, MemoryConfig, PruningConfig,
        ScopeMode, SearchConfig, ToolResultConfig,
    },
    context_window::{self, ContextCatalog, ModelWindow, ProviderWindows},
    dedup, flush,
    messages::Message,
    php, prompt_frame, pruning, rerank, scope, search, tokens, truncation,
};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

const DIR: &str = "../../../tests/conformance/memory";

/// Absolute tolerance for floats, which PHP and Rust compute with the same
/// IEEE operations but print through different shortest-formatters.
const FLOAT_TOLERANCE: f64 = 1e-12;

type TestResult = Result<(), Box<dyn Error>>;

fn load(name: &str) -> Result<Value, Box<dyn Error>> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(DIR)
        .join(format!("{name}.json"));
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}

/// Compare two JSON documents as the files record them. Floats are compared
/// with [`FLOAT_TOLERANCE`]; everything else must be identical.
fn same(expected: &Value, actual: &Value, path: &str, failures: &mut Vec<String>) {
    match (expected, actual) {
        (Value::Object(expected), Value::Object(actual)) => {
            for (key, value) in expected {
                match actual.get(key) {
                    Some(other) => same(value, other, &format!("{path}.{key}"), failures),
                    None => failures.push(format!("{path}.{key}: missing, expected {value}")),
                }
            }
            for key in actual.keys().filter(|key| !expected.contains_key(*key)) {
                failures.push(format!("{path}.{key}: unexpected {}", actual[key]));
            }
        }
        (Value::Array(expected), Value::Array(actual)) => {
            for (index, (value, other)) in expected.iter().zip(actual).enumerate() {
                same(value, other, &format!("{path}[{index}]"), failures);
            }
            if expected.len() != actual.len() {
                failures.push(format!(
                    "{path}: {} entries expected, {} actual",
                    expected.len(),
                    actual.len()
                ));
            }
        }
        (Value::Number(expected), Value::Number(actual)) => {
            let equal = match (expected.as_i64(), actual.as_i64()) {
                (Some(a), Some(b)) => a == b,
                _ => match (expected.as_f64(), actual.as_f64()) {
                    (Some(a), Some(b)) => (a - b).abs() <= FLOAT_TOLERANCE,
                    _ => false,
                },
            };
            if !equal {
                failures.push(format!("{path}: expected {expected}, got {actual}"));
            }
        }
        _ if expected == actual => {}
        _ => failures.push(format!("{path}: expected {expected}, got {actual}")),
    }
}

fn check<T: serde::Serialize>(expected: &Value, actual: T, path: &str, failures: &mut Vec<String>) {
    same(
        expected,
        &serde_json::to_value(actual).unwrap(),
        path,
        failures,
    );
}

fn strings(value: &Value) -> Vec<String> {
    string_list(value.as_array().unwrap())
}

fn string_list(items: &[Value]) -> Vec<String> {
    items
        .iter()
        .map(|item| item.as_str().unwrap().to_owned())
        .collect()
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The synthetic AI catalog every context-window section shares.
fn catalog(fixture: &Value) -> ContextCatalog {
    ContextCatalog {
        providers: fixture["catalog"]["providers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|provider| ProviderWindows {
                id: provider["id"].as_str().unwrap().to_owned(),
                aliases: strings(&provider["aliases"]),
                default_context_window: provider["default_context_window"].as_i64().unwrap(),
                models: provider["models"]
                    .as_object()
                    .unwrap()
                    .iter()
                    .map(|(id, window)| ModelWindow {
                        id: id.clone(),
                        context_window: window["context_window"].as_i64().unwrap(),
                    })
                    .collect(),
            })
            .collect(),
    }
}

/// Administrator overrides in their stored order.
fn overrides(value: &Value) -> Vec<(String, i64)> {
    value
        .as_object()
        .unwrap()
        .iter()
        .map(|(key, window)| (key.clone(), window.as_i64().unwrap()))
        .collect()
}

fn memory_config(value: &Value) -> MemoryConfig {
    serde_json::from_value(value.clone()).unwrap()
}

#[test]
fn token_estimates() -> TestResult {
    let fixture = load("tokens")?;
    let mut failures = Vec::new();
    for (index, case) in fixture["cases"].as_array().unwrap().iter().enumerate() {
        let text = case["text"].as_str().unwrap();
        let name = format!("tokens[{index}] {text:?}");
        check(
            &case["expect"]["words"],
            php::str_word_count(text),
            &format!("{name}.words"),
            &mut failures,
        );
        check(
            &case["expect"]["chars"],
            text.chars().count(),
            &format!("{name}.chars"),
            &mut failures,
        );
        check(
            &case["expect"]["tokens"],
            tokens::estimate(text),
            &format!("{name}.tokens"),
            &mut failures,
        );
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    Ok(())
}

#[test]
fn php_builtins() -> TestResult {
    let fixture = load("php-semantics")?;
    let mut failures = Vec::new();
    for (index, case) in fixture["round"].as_array().unwrap().iter().enumerate() {
        check(
            &case["expect"],
            php::round(case["value"].as_f64().unwrap()),
            &format!("round[{index}]"),
            &mut failures,
        );
    }
    for case in fixture["levenshtein"].as_array().unwrap() {
        let name = format!("levenshtein({:?}, {:?})", case["a"], case["b"]);
        check(
            &case["expect"],
            php::levenshtein(case["a"].as_str().unwrap(), case["b"].as_str().unwrap()),
            &name,
            &mut failures,
        );
    }
    for (index, case) in fixture["floats"].as_array().unwrap().iter().enumerate() {
        check(
            &case["expect"],
            php::format_float(case["value"].as_f64().unwrap()),
            &format!("floats[{index}]"),
            &mut failures,
        );
    }
    for (key, style) in [
        ("json", php::JsonStyle::Escaped),
        ("json_unescaped", php::JsonStyle::Unescaped),
    ] {
        for (index, case) in fixture[key].as_array().unwrap().iter().enumerate() {
            check(
                &case["expect"],
                php::json_encode(&case["value"], style),
                &format!("{key}[{index}]"),
                &mut failures,
            );
        }
    }
    for (index, case) in fixture["key_order"].as_array().unwrap().iter().enumerate() {
        let mut map = Map::new();
        for (position, key) in strings(&case["keys"]).into_iter().enumerate() {
            map.insert(key, json!(position));
        }
        check(
            &case["expect"],
            php::ksort(&map)
                .into_iter()
                .map(|(key, _)| key)
                .collect::<Vec<_>>(),
            &format!("key_order[{index}]"),
            &mut failures,
        );
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    Ok(())
}

#[test]
fn chunking_matches_php() -> TestResult {
    let fixture = load("chunking")?;
    let documents = fixture["documents"].as_object().unwrap();
    let mut failures = Vec::new();
    for case in fixture["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let text = documents[case["document"].as_str().unwrap()]
            .as_str()
            .unwrap();
        let config: ChunkingConfig = serde_json::from_value(case["config"].clone())?;
        let actual = chunking::chunk(text, &config)?;
        let expected = case.get("expected_fix").unwrap_or(&case["expect"]);
        check(expected, actual, name, &mut failures);
        if let Some(metadata) = case.get("index_metadata") {
            check(
                metadata,
                chunking::indexed_chunks(text, &config)?,
                name,
                &mut failures,
            );
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    Ok(())
}

#[test]
fn context_windows_resolve_like_php() -> TestResult {
    let fixture = load("context-windows")?;
    let catalog = catalog(&fixture);
    let mut failures = Vec::new();
    for case in fixture["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let overrides = overrides(&case["overrides"]);
        let config = ContextWindowConfig {
            default_window: case["config"]["default"]
                .as_i64()
                .unwrap_or_else(|| ContextWindowConfig::default().default_window),
            ..ContextWindowConfig::default()
        };
        check(
            &case["expect"],
            context_window::context_window(
                case["model"].as_str().unwrap(),
                case["provider"].as_str(),
                &catalog,
                &overrides,
                config.default_window,
            ),
            name,
            &mut failures,
        );
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    Ok(())
}

#[test]
fn budgets_match_php() -> TestResult {
    let fixture = load("budget")?;
    let catalog = catalog(&fixture);
    let mut failures = Vec::new();
    for case in fixture["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let config = memory_config(&case["config"]);
        let snapshot = budget::snapshot(
            case["provider"].as_str().unwrap(),
            case["model"].as_str().unwrap(),
            case["message_tokens"].as_i64().unwrap(),
            case["system_prompt"].as_str(),
            &catalog,
            &overrides(&case["overrides"]),
            &config,
        );
        let direct = budget::snapshot_for_window(
            &snapshot.provider,
            &snapshot.model,
            case["expect"]["context_window"].as_i64().unwrap(),
            case["message_tokens"].as_i64().unwrap(),
            case["system_prompt"].as_str(),
            &config,
        );
        assert_eq!(direct, snapshot, "{name}");
        check(&case["expect"], snapshot, name, &mut failures);
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    Ok(())
}

fn transcript(value: &Value) -> Vec<Message<Value>> {
    serde_json::from_value(value.clone()).unwrap()
}

#[test]
fn pruning_matches_php() -> TestResult {
    let fixture = load("pruning")?;
    let mut failures = Vec::new();
    for case in fixture["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let config: PruningConfig = serde_json::from_value(case["config"]["pruning"].clone())?;
        let tool_types: Map<String, Value> = serde_json::from_value(case["tool_types"].clone())?;
        let pruned = pruning::prune(transcript(&case["messages"]), &config, &tool_types);
        let actual = json!({
            "messages": pruned.messages,
            "pruned_results": pruned.pruned_results,
            "estimated_tokens_saved": pruned.estimated_tokens_saved,
        });
        check(&case["expect"], actual, name, &mut failures);
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    Ok(())
}

#[test]
fn deduplication_matches_php() -> TestResult {
    let fixture = load("deduplication")?;
    let mut failures = Vec::new();
    for case in fixture["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let tool_types: Map<String, Value> = serde_json::from_value(case["tool_types"].clone())?;
        let deduplicated = dedup::deduplicate(transcript(&case["messages"]), &tool_types);
        let actual = json!({
            "messages": deduplicated.messages,
            "deduplicated": deduplicated.deduplicated,
        });
        check(&case["expect"], actual, name, &mut failures);
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    Ok(())
}

#[test]
fn truncation_matches_php() -> TestResult {
    let fixture = load("truncation")?;
    let mut failures = Vec::new();
    for case in fixture["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let config: ToolResultConfig = serde_json::from_value(case["config"].clone())?;
        // PHP formats the frozen clock as Y/m/d in the application timezone (UTC).
        let date_path = case["now"].as_str().unwrap()[..10].replace('-', "/");
        let result = &case["result"];
        let (result, stored): (Value, Value) = match truncation::truncate(
            result,
            case["tool_call_id"].as_str().unwrap(),
            &date_path,
            &config,
            || "rrrrrrrrrrrr".to_owned(),
        ) {
            truncation::Truncation::Keep => (result.clone(), json!([])),
            truncation::Truncation::Truncate {
                storage_path,
                preview,
            } => (
                json!(preview),
                json!([{
                    "path": storage_path,
                    "bytes": result.as_str().unwrap().len(),
                    "sha256": sha256_hex(result.as_str().unwrap().as_bytes()),
                }]),
            ),
        };
        check(
            &case["expect"],
            json!({"result": result, "stored": stored}),
            name,
            &mut failures,
        );
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    Ok(())
}

fn instant(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap()
        .with_timezone(&Utc)
}

fn iso(value: Option<DateTime<Utc>>) -> Value {
    value.map_or(Value::Null, |time| {
        json!(time.format("%Y-%m-%dT%H:%M:%S+00:00").to_string())
    })
}

fn record_json(record: Option<&compaction::SummaryRecord>) -> Value {
    record.map_or(Value::Null, |record| {
        json!({
            "summary": record.summary,
            "tokens_before": record.tokens_before,
            "tokens_after": record.tokens_after,
            "compaction_count": record.compaction_count,
            "flush_count": record.flush_count,
            "messages_summarized": record.messages_summarized,
            "last_message_id": record.last_message_id,
            "failure_count": record.compaction_failure_count,
            "circuit_open_until": iso(record.compaction_circuit_open_until),
            "last_failed_at": iso(record.last_compaction_failed_at),
            "last_error": record.last_compaction_error,
        })
    })
}

fn compaction_messages(value: &Value) -> Vec<compaction::CompactionMessage<'_>> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|message| compaction::CompactionMessage {
            id: message["id"].as_str().unwrap(),
            content: message["content"].as_str().unwrap(),
            author_id: message["author_id"].as_str(),
            author_name: message["author_name"].as_str(),
        })
        .collect()
}

#[test]
fn compaction_matches_php() -> TestResult {
    let fixture = load("compaction")?;
    let catalog = catalog(&fixture);
    let mut failures = Vec::new();

    for case in fixture["plans"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let config: CompactionConfig =
            serde_json::from_value(case["config"]["compaction"].clone())?;
        let messages = compaction_messages(&case["messages"]);
        let actual = compaction::build_plan(&messages, &config).map_or(Value::Null, |plan| {
            json!({
                "split_index": plan.split_index(),
                "tokens_to_summarize": plan.tokens_to_summarize(),
                "tokens_to_keep": plan.tokens_to_keep(),
                "last_summarized_message_id": plan.last_summarized_message_id(),
                "summarize": plan.messages_to_summarize().iter().map(|message| message.id).collect::<Vec<_>>(),
                "keep": plan.messages_to_keep().iter().map(|message| message.id).collect::<Vec<_>>(),
            })
        });
        check(&case["expect"]["plan"], actual, name, &mut failures);
    }

    for case in fixture["runs"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let config = memory_config(&case["config"]);
        let agent_id = case["agent_id"].as_str().unwrap();
        let now = instant(case["now"].as_str().unwrap());
        let messages = compaction_messages(&case["messages"]);
        // The stored row of another agent is invisible to this agent.
        let mut existing: Option<compaction::SummaryRecord> = None;
        if let Some(row) = case["existing"].as_object()
            && row
                .get("agent_id")
                .is_none_or(|other| other.as_str() == Some(agent_id))
        {
            existing = Some(compaction::SummaryRecord {
                summary: row["summary"].as_str().unwrap().to_owned(),
                tokens_before: row["tokens_before"].as_i64().unwrap(),
                tokens_after: row["tokens_after"].as_i64().unwrap(),
                compaction_count: row["compaction_count"].as_i64().unwrap(),
                flush_count: row["flush_count"].as_i64().unwrap(),
                messages_summarized: row["messages_summarized"].as_i64().unwrap(),
                last_message_id: row["last_message_id"].as_str().map(str::to_owned),
                compaction_failure_count: row["failure_count"].as_i64().unwrap(),
                compaction_circuit_open_until: row["circuit_minutes"]
                    .as_i64()
                    .map(|minutes| now + Duration::minutes(minutes)),
                ..compaction::SummaryRecord::default()
            });
        }
        let answer = if case["response"] == "throws" {
            Err("The summary model is overloaded")
        } else {
            Ok(case["response"].as_str().unwrap())
        };
        let fresh = compaction::unsummarized_messages(existing.as_ref(), &messages);
        let actual = match compaction::prepare(
            existing.as_ref(),
            fresh,
            agent_id,
            &config.compaction,
            now,
        ) {
            compaction::PreparedCompaction::Skipped => json!({
                "skipped": true, "prompt": Value::Null, "record": record_json(existing.as_ref()), "memory_entries": [],
            }),
            compaction::PreparedCompaction::Summarize(prepared) => {
                let prompt = prepared.prompt.clone();
                match compaction::finish(
                    prepared,
                    existing.as_ref(),
                    answer,
                    &config.compaction,
                    now,
                ) {
                    compaction::CompactionOutcome::Summarized {
                        record,
                        memory_log_entry,
                    } => json!({
                        "skipped": false, "prompt": prompt, "record": record_json(Some(&record)),
                        "memory_entries": memory_log_entry.map_or_else(Vec::new, |entry| vec![entry]),
                    }),
                    // PHP returns null after persisting the failed attempt.
                    compaction::CompactionOutcome::Failed(record) => json!({
                        "skipped": true, "prompt": prompt, "record": record_json(Some(&record)), "memory_entries": [],
                    }),
                }
            }
        };
        check(&case["expect"], actual, name, &mut failures);
    }

    for case in fixture["extraction"].as_array().unwrap() {
        check(
            &case["expect"],
            compaction::extract_durable_memories(case["summary"].as_str().unwrap()),
            case["name"].as_str().unwrap(),
            &mut failures,
        );
    }

    for case in fixture["decisions"].as_array().unwrap() {
        let name = format!("{}: {}", case["kind"], case["name"].as_str().unwrap());
        let config = memory_config(&case["config"]);
        let circuit_open = case["circuit_minutes"]
            .as_i64()
            .is_some_and(|minutes| minutes > 0);
        let snapshot = (case["budget"] != "throws").then(|| {
            let input = &case["budget"];
            budget::snapshot(
                input["provider"].as_str().unwrap(),
                input["model"].as_str().unwrap(),
                input["message_tokens"].as_i64().unwrap(),
                input["system_prompt"].as_str(),
                &catalog,
                &overrides(&input["overrides"]),
                &config,
            )
        });
        let allowed = match case["kind"].as_str().unwrap() {
            "compaction" => {
                let enabled = case["setting"]
                    .as_bool()
                    .unwrap_or(config.compaction.enabled);
                compaction::needs_compaction(enabled, circuit_open, snapshot.as_ref())
            }
            "flush" => flush::should_flush(
                config.memory_flush.enabled,
                case["flush_count"].as_i64(),
                snapshot.as_ref(),
                &config.memory_flush,
            ),
            other => return Err(format!("unknown decision kind {other}").into()),
        };
        check(&case["expect"]["allowed"], allowed, &name, &mut failures);
    }

    check(
        &fixture["flush_prompt"],
        flush::FLUSH_PROMPT,
        "flush_prompt",
        &mut failures,
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    Ok(())
}

#[test]
fn prompt_frames_match_php() -> TestResult {
    let fixture = load("prompt-frame")?;
    let mut failures = Vec::new();
    for case in fixture["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let sections: Vec<prompt_frame::Section> =
            serde_json::from_value(case["sections"].clone())?;
        let labels = case["volatile_labels"]
            .as_array()
            .map(|items| string_list(items));
        let frame = prompt_frame::split_sections(&sections, labels.as_deref());
        let mut actual = serde_json::to_value(&frame).unwrap();
        actual["system_prompts"] = json!(frame.system_prompts());
        check(&case["expect"], actual, name, &mut failures);
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    Ok(())
}

#[test]
fn memory_scope_matches_php() -> TestResult {
    let fixture = load("scope")?;
    let mut failures = Vec::new();
    for case in fixture["cases"].as_array().unwrap() {
        check(
            &case["expect"]["allowed"],
            scope::can_use_memory_tools(
                ScopeMode::parse(case["scope"].as_str().unwrap()),
                case["channel_type"].as_str(),
            ),
            case["name"].as_str().unwrap(),
            &mut failures,
        );
    }
    for (tool, message) in fixture["denials"].as_object().unwrap() {
        check(message, scope::denial_message(tool), tool, &mut failures);
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    Ok(())
}

fn hits(value: &Value) -> Vec<search::ScoredHit> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|hit| search::ScoredHit {
            id: hit[0].as_str().unwrap().to_owned(),
            similarity: hit[1].as_f64().unwrap(),
        })
        .collect()
}

#[test]
fn hybrid_search_matches_php() -> TestResult {
    let fixture = load("search")?;
    let mut failures = Vec::new();
    for case in fixture["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let config: SearchConfig = serde_json::from_value(case["config"]["search"].clone())?;
        let results = search::fuse(
            hits(&case["vector"]),
            hits(&case["fts"]),
            case["limit"].as_u64().unwrap() as usize,
            &config,
        );
        let actual: Vec<Value> = results
            .iter()
            .map(|hit| json!({"id": hit.id, "similarity": hit.similarity}))
            .collect();
        check(&case["expect"], actual, name, &mut failures);
    }
    for case in fixture["ts_query"].as_array().unwrap() {
        check(
            &case["expect"],
            search::ts_query(case["query"].as_str().unwrap()),
            &format!("ts_query({:?})", case["query"]),
            &mut failures,
        );
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    Ok(())
}

#[test]
fn reranking_matches_php() -> TestResult {
    let fixture = load("rerank")?;
    let mut failures = Vec::new();
    for case in fixture["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let query = case["query"].as_str().unwrap();
        let documents = strings(&case["documents"]);
        let answers = case["answers"].as_array().unwrap();
        let top_k = case["top_k"]
            .as_u64()
            .map(|value| value as usize)
            .unwrap_or(10);
        // Disabled reranking, an unavailable reranker or an empty input all
        // degrade to the hybrid order; otherwise every document is judged.
        let results = if documents.is_empty() || case["enabled"] == false || case["probe"] == "down"
        {
            rerank::pass_through(&documents)
        } else {
            rerank::pointwise_rerank(query, &documents, top_k, |index, _| {
                Some(answers[index].as_str()?.to_owned())
            })
        };
        let actual: Vec<Value> = results
            .iter()
            .map(|document| json!({"index": document.index, "document": document.document, "score": document.score}))
            .collect();
        check(&case["expect"]["results"], actual, name, &mut failures);

        // The recorded HTTP requests pin the prompts the PHP service sends.
        let requests = case["expect"]["requests"].as_array().unwrap();
        // One connectivity probe precedes the judgements; it is the only
        // request when the reranker is down.
        let expected_requests = match () {
            _ if documents.is_empty() || case["enabled"] == false => 0,
            _ if case["probe"] == "down" => 1,
            _ => documents.len() + 1,
        };
        assert_eq!(requests.len(), expected_requests, "{name}: request count");
        for (index, request) in requests.iter().skip(1).enumerate() {
            let body = &request["body"];
            same(
                &json!(rerank::POINTWISE_SYSTEM_PROMPT),
                &body["messages"][0]["content"],
                &format!("{name}.system"),
                &mut failures,
            );
            same(
                &json!(rerank::pointwise_user_message(query, &documents[index])),
                &body["messages"][1]["content"],
                &format!("{name}.user[{index}]"),
                &mut failures,
            );
            same(
                &json!({"temperature": 0, "num_predict": 2}),
                &body["options"],
                &format!("{name}.options"),
                &mut failures,
            );
            same(
                &json!(false),
                &body["stream"],
                &format!("{name}.stream"),
                &mut failures,
            );
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    Ok(())
}

#[test]
fn every_fixture_file_is_run() -> TestResult {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join(DIR);
    let mut files: BTreeMap<String, ()> = fs::read_dir(directory)?
        .filter_map(|entry| entry.ok())
        .filter(|entry| {
            entry
                .path()
                .extension()
                .is_some_and(|extension| extension == "json")
        })
        .map(|entry| {
            (
                entry
                    .file_name()
                    .to_string_lossy()
                    .trim_end_matches(".json")
                    .to_owned(),
                (),
            )
        })
        .collect();
    for area in [
        "tokens",
        "php-semantics",
        "chunking",
        "context-windows",
        "budget",
        "pruning",
        "deduplication",
        "truncation",
        "compaction",
        "prompt-frame",
        "scope",
        "search",
        "rerank",
    ] {
        assert!(
            files.remove(area).is_some(),
            "fixture {area}.json is missing"
        );
    }
    assert!(
        files.is_empty(),
        "fixture files without a Rust runner: {:?}",
        files.keys().collect::<Vec<_>>()
    );
    Ok(())
}
