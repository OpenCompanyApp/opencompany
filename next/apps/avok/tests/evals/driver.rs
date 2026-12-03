//! Shared request accounting and drivers. Only the live driver can contact the
//! model endpoint. Both drivers dispatch through the same Avok tool registry.

use std::{env, time::Duration};

use laravel::Result;
use opencompany_ai::{
    AiError, AssistantPart, Catalog, ChatClient, ChatRequest, ChatResponse, Credentials, Message,
    Provider, Thinking, Timeouts, ToolCall, ToolResult,
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::world::World;

/// Shared PHP scenario catalog and paired computer cases.
#[derive(Deserialize)]
pub struct Suite {
    pub defaults: Defaults,
    pub tasks: Vec<Task>,
    pub computer_subset: Vec<String>,
}

/// Reference turn limit and default arm.
#[derive(Deserialize)]
pub struct Defaults {
    pub max_turns: usize,
    pub modes: Vec<String>,
}

/// One prompt, its fixture additions and scripted trajectory.
#[derive(Deserialize)]
pub struct Task {
    pub id: String,
    pub prompt: String,
    #[serde(default)]
    pub extras: Vec<String>,
    #[serde(default)]
    pub modes: Vec<String>,
    pub agent_mode: Option<String>,
    pub max_turns: Option<usize>,
    pub oracle: Option<Vec<Value>>,
    pub hook: Option<Hook>,
}

/// One deterministic concurrent writer triggered by a tool result.
#[derive(Deserialize)]
pub struct Hook {
    pub name: String,
    pub after_result_contains: String,
}

/// One invocation observed by the model or the oracle.
pub struct Step {
    pub call: ToolCall,
    pub result: ToolResult,
}

impl Step {
    /// Record only catalog names, never an arbitrary provider-supplied name.
    pub fn tool_name(&self) -> &str {
        match self.call.name.as_str() {
            "vfs_exec" | "vfs_edit" | "vfs_patch" | "vfs_read" | "vfs_write" => &self.call.name,
            _ => "unknown_tool",
        }
    }

    pub fn output(&self) -> &Value {
        tool_output(&self.result)
    }

    pub fn pending(&self) -> bool {
        self.output()["status"] == "pending_approval" || self.code() == Some("approval_required")
    }

    pub fn code(&self) -> Option<&str> {
        self.output()["error"]["code"]
            .as_str()
            .or_else(|| self.result.is_error.then_some("registry_error"))
    }

    pub fn ok(&self) -> bool {
        !self.result.is_error && self.output()["ok"] != false && !self.pending()
    }
}

/// The provider boundary wraps trusted execution metadata around untrusted tool data.
pub fn tool_output(result: &ToolResult) -> &Value {
    result.output.get("data").unwrap_or(&result.output)
}

/// A case transcript retained only in memory. Reports use aggregate usage,
/// fixed checker messages and typed provider errors, never raw model text.
#[derive(Default)]
pub struct Run {
    pub reply: String,
    pub steps: Vec<Step>,
    pub requests: usize,
    pub input: u64,
    pub output: u64,
    pub stopped: &'static str,
    pub error: Option<AiError>,
    pub hook_fired: bool,
}

impl Run {
    /// Record the real tool result before the second writer runs.
    async fn dispatch(
        &mut self,
        world: &mut World,
        task: &Task,
        call: ToolCall,
    ) -> Result<ToolResult> {
        let result = world.call(false, &call).await?;
        self.steps.push(Step {
            call,
            result: result.clone(),
        });
        if let Some(hook) = &task.hook
            && !self.hook_fired
            && result
                .output
                .to_string()
                .contains(&hook.after_result_contains)
        {
            self.hook_fired = true;
            match hook.name.as_str() {
                "mix01_forge_edit" => {
                    let old = "Refunds go back to the original payment method.\n";
                    let new = format!("{old}Approved refunds are paid within 5 business days.\n");
                    world.call(true, &script_call("vfs_edit", json!({
                        "path":"/docs/handbook/refund-policy", "edits":[{"old_text":old,"new_text":new}]
                    }), 0)).await?;
                }
                "mix03_forge_mrr" => {
                    let path =
                        world.interpolate("/tables/customers/rows/by-id/{{row.globex}}.json", "");
                    world
                        .call(
                            true,
                            &script_call(
                                "vfs_patch",
                                json!({
                                    "path":path, "patch":r#"{"data":{"MRR":0},"base":{"MRR":290}}"#
                                }),
                                0,
                            ),
                        )
                        .await?;
                }
                _ => return Err(laravel::Error::msg("Unknown eval writer hook.")),
            }
        }
        Ok(result)
    }
}

/// Replay the PHP trajectory against Avok, substituting only IDs and revisions.
pub async fn oracle(world: &mut World, task: &Task) -> Result<Run> {
    let mut run = Run {
        stopped: "oracle",
        ..Run::default()
    };
    let mut version = String::new();
    for (i, step) in task
        .oracle
        .as_ref()
        .expect("direct oracle")
        .iter()
        .enumerate()
    {
        let (tool, args) = step
            .as_object()
            .and_then(|step| step.iter().next())
            .expect("one oracle operation");
        if tool == "answer" {
            run.reply = world.interpolate(args.as_str().expect("oracle answer"), &version);
            continue;
        }
        let args = interpolate(world, args, &version);
        let result = run
            .dispatch(world, task, script_call(tool, args, i))
            .await?;
        if let Some(revision) = tool_output(&result)["version"].as_str() {
            version = revision.to_owned();
        }
    }
    Ok(run)
}

fn interpolate(world: &World, value: &Value, version: &str) -> Value {
    match value {
        Value::Array(values) => Value::Array(
            values
                .iter()
                .map(|value| interpolate(world, value, version))
                .collect(),
        ),
        Value::Object(object) => Value::Object(
            object
                .iter()
                .map(|(key, value)| (key.clone(), interpolate(world, value, version)))
                .collect(),
        ),
        Value::String(value) => Value::String(world.interpolate(value, version)),
        other => other.clone(),
    }
}

/// Give scripted calls unique durable slots within their own run.
pub fn script_call(tool: &str, arguments: Value, step: usize) -> ToolCall {
    ToolCall {
        id: format!("oracle-{step}"),
        name: tool.into(),
        arguments,
        signature: None,
    }
}

/// Shared cap for the entire invocation, with every HTTP attempt charged.
pub struct Live {
    pub model: String,
    client: ChatClient,
    remaining: usize,
}

impl Live {
    /// Pin the env-provided URL to a catalog provider before attaching the
    /// credential. The shared network client disables redirects and proxies.
    pub fn open() -> Self {
        let url = env::var("GLM_URL").expect("GLM_URL must be configured");
        let key = env::var("GLM_API_KEY").expect("GLM_API_KEY must be configured");
        let catalog = Catalog::bundled().expect("bundled provider catalog");
        let provider = catalog
            .providers()
            .find(|info| {
                info.default_url.as_deref().is_some_and(|endpoint| {
                    endpoint.trim_end_matches('/') == url.trim_end_matches('/')
                })
            })
            .expect("GLM_URL must match the coding endpoint in the provider catalog");
        let model = provider
            .default_model
            .clone()
            .expect("catalog default model");
        let provider = Provider::new(provider.clone(), Credentials::ApiKey(key), Some(&url))
            .expect("configured GLM provider");
        let network = net::SafeClient::new(net::NetPolicy::new()).expect("provider network policy");
        let client =
            ChatClient::new(network.reqwest_client().clone(), provider).with_timeouts(Timeouts {
                chat: Duration::from_secs(240),
                ..Timeouts::default()
            });
        let remaining = env::var("EVAL_MAX_REQUESTS")
            .map_or(150, |limit| limit.parse().expect("valid EVAL_MAX_REQUESTS"));
        Self {
            model,
            client,
            remaining,
        }
    }

    /// Retry rate limits and overload once, just as PHP's harness does.
    async fn generate(&mut self, request: &ChatRequest, run: &mut Run) -> Option<ChatResponse> {
        for attempt in 0..2 {
            if self.remaining == 0 {
                run.stopped = "budget";
                return None;
            }
            self.remaining -= 1;
            run.requests += 1;
            match self.client.generate(request).await {
                Ok(response) => return Some(response),
                Err(AiError::RateLimited { .. }) if attempt == 0 => {
                    tokio::time::sleep(Duration::from_secs(20)).await
                }
                Err(AiError::Overloaded { .. }) if attempt == 0 => {
                    tokio::time::sleep(Duration::from_secs(5)).await
                }
                Err(error) => {
                    run.error = Some(error);
                    run.stopped = "provider_error";
                    return None;
                }
            }
        }
        unreachable!("retry always either succeeds, stops, or reports an error")
    }

    /// Non-streaming PHP eval loop. Interleave the deterministic Forge hook
    /// with the real registered calls, without model-side or evaluator retries.
    pub async fn run(&mut self, world: &mut World, task: &Task, max_turns: usize) -> Result<Run> {
        let system = concat!(
            "You are Atlas, an AI agent in the OpenCompany workspace \"Acme\" working for Rutger (a human admin). ",
            "Do the user's task with your tools, then reply with a short summary of what you did and the answer.\n\n",
            include_str!("vfs-prompt.md")
        );
        let mut request = ChatRequest::new(
            self.model.clone(),
            vec![
                Message::System {
                    text: system.trim_end().into(),
                },
                Message::user(world.interpolate(&task.prompt, "")),
            ],
        );
        request.tools = world.registry.model_definitions();
        request.options.temperature = Some(0.2);
        request.options.thinking = Some(Thinking::Disabled);
        request.options.max_output_tokens = Some(4096);
        let mut run = Run {
            stopped: "turn_cap",
            ..Run::default()
        };
        for _ in 0..task.max_turns.unwrap_or(max_turns) {
            let Some(response) = self.generate(&request, &mut run).await else {
                break;
            };
            run.input += response.usage.input;
            run.output += response.usage.output;
            let calls: Vec<_> = response
                .content
                .iter()
                .filter_map(|part| match part {
                    AssistantPart::ToolCall { call } => Some(call.clone()),
                    _ => None,
                })
                .collect();
            if calls.is_empty() {
                run.reply = response.text();
                run.stopped = "final";
                break;
            }
            request.messages.push(Message::Assistant {
                content: response.content,
            });
            let mut results = Vec::new();
            for call in calls {
                results.push(run.dispatch(world, task, call).await?);
            }
            request.messages.push(Message::Tool { results });
        }
        Ok(run)
    }
}
