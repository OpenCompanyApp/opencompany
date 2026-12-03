//! Admission and execution through the pinned subprocess client.
//! The developer console never receives capabilities or workspace data.

use bowerbird_ruby_engine::{
    AsyncHost, Client, HostError,
    protocol::{Completion, Request},
};
use laravel::{str::Uuid, time::Timestamp};
use serde::Serialize;
use serde_json::{Value, json};

use crate::{
    config::code::{Code, RUNTIME},
    models::routines::Routine,
};

use super::{digest, invalid};

pub(crate) const SOURCE_LIMIT: usize = 512 * 1024;

/// Metadata attesting that a specific source compiled under the configured engine.
pub(crate) struct Admission {
    pub source: String,
    pub source_digest: String,
    pub engine_digest: String,
    pub validated_at: Timestamp,
}

impl Admission {
    /// Compile without callbacks before making the source eligible to run.
    pub(crate) async fn validate(source: String) -> laravel::Result<Self> {
        let engine = laravel::resolve::<Code>().await?;
        let (client, engine_digest) = engine
            .verified()
            .await
            .map_err(|_| invalid("script", "The configured Ruby engine is unavailable."))?;
        let result = execute(&client, request(source.clone(), true), &NoCapabilities).await;
        if let Some(error) = result.error {
            return Err(invalid("script", error.message));
        }
        Ok(Self {
            source_digest: digest(source.as_bytes()),
            source,
            engine_digest,
            validated_at: Timestamp::now(),
        })
    }
}

/// The receipt binds the active source as well as the engine used to compile it.
pub(crate) fn matches(routine: &Routine, engine: &str) -> bool {
    routine.kind == "script"
        && routine.script_runtime.as_deref() == Some(RUNTIME)
        && routine.script_validated_at.is_some()
        && routine.script_engine_digest.as_deref() == Some(engine)
        && routine.script.as_ref().is_some_and(|source| {
            routine.script_digest.as_deref() == Some(digest(source.as_bytes()).as_str())
        })
}

/// Safe diagnostic projection. Engine transport details never reach the caller.
#[derive(Serialize)]
pub(crate) struct Diagnostic {
    r#type: String,
    pub message: String,
    line: Option<i32>,
    column: Option<i32>,
    suggestion: Option<String>,
    retryable: bool,
    effect_status: &'static str,
}

/// Wire-compatible console result. Script runs keep this measurement internally.
#[derive(Serialize)]
pub(crate) struct Outcome {
    pub id: String,
    validated_only: bool,
    pub output: String,
    output_truncated: bool,
    pub return_value: Value,
    pub execution_time_ms: f64,
    cpu_time_ms: Option<f64>,
    peak_memory_bytes: Option<usize>,
    pub error: Option<Diagnostic>,
}

impl Outcome {
    fn new(request: &Request) -> Self {
        Self {
            id: request.execution_id.clone(),
            validated_only: request.validate_only,
            output: String::new(),
            output_truncated: false,
            return_value: Value::Null,
            execution_time_ms: 0.0,
            cpu_time_ms: None,
            peak_memory_bytes: None,
            error: None,
        }
    }

    fn failure(mut self, message: &str, effects: &'static str) -> Self {
        self.error = Some(Diagnostic {
            r#type: "unavailable".into(),
            message: message.into(),
            line: None,
            column: None,
            suggestion: None,
            retryable: false,
            effect_status: effects,
        });
        self
    }

    /// Keep terminal output readable for the routine channel and task history.
    pub(crate) fn summary(&self) -> String {
        if !self.output.trim().is_empty() {
            self.output.trim().to_owned()
        } else if self.return_value.is_null() {
            String::new()
        } else if let Some(text) = self.return_value.as_str() {
            text.to_owned()
        } else {
            self.return_value.to_string()
        }
    }
}

struct NoCapabilities;
impl AsyncHost for NoCapabilities {
    async fn call(&self, _: &str, _: Vec<Value>) -> Result<Value, HostError> {
        Err(HostError::private())
    }
}

/// Make a request with the shared console and source-admission limits.
pub(crate) fn request(source: String, validate: bool) -> Request {
    let mut request = Request::new(Uuid::new_v4().to_string(), source);
    request.validate_only = validate;
    request.filename = "console-code.rb".into();
    request.limits.source_bytes = SOURCE_LIMIT;
    request.limits.calls = 0;
    request.limits.result_bytes = 2 * 1024 * 1024;
    request.limits.log_bytes = 128 * 1024;
    request
}

/// Report compile and runtime diagnostics in a successful console envelope.
pub(crate) async fn console(source: String, validate: bool) -> laravel::Result<Outcome> {
    let code = laravel::resolve::<Code>().await?;
    let request = request(source, validate);
    let Ok((client, _)) = code.verified().await else {
        return Ok(
            Outcome::new(&request).failure("The configured Ruby engine is unavailable.", "none")
        );
    };
    Ok(execute(&client, request, &NoCapabilities).await)
}

/// Use the engine watchdog and bounded transport even when no callbacks exist.
pub(crate) async fn execute(client: &Client, request: Request, host: &impl AsyncHost) -> Outcome {
    let mut result = Outcome::new(&request);
    let effects = if request.catalog.is_empty() || request.validate_only {
        "none"
    } else {
        "unknown"
    };
    match client.execute_async(request, host).await {
        Ok(execution) => {
            result.execution_time_ms = execution.wall_time.as_secs_f64() * 1000.0;
            let Completion {
                result: value,
                error,
                usage,
                ..
            } = execution.completion;
            result.return_value = value;
            result.cpu_time_ms = usage.as_ref().and_then(|usage| usage.cpu_ms);
            result.peak_memory_bytes = usage.as_ref().map(|usage| usage.peak_memory_bytes);
            let effect_status = if usage.is_some_and(|usage| usage.calls == 0) {
                "none"
            } else {
                effects
            };
            result.error = error.map(|error| Diagnostic {
                suggestion: (error.kind == "syntax_error" && effect_status == "none").then(|| {
                    "Check the highlighted source and validate again before running.".into()
                }),
                r#type: error.kind,
                message: error.message,
                line: error.line.filter(|position| *position >= 0),
                column: error.column.filter(|position| *position >= 0),
                retryable: false,
                effect_status,
            });
            for args in execution.logs {
                for arg in args {
                    let line = arg.as_str().map_or_else(|| arg.to_string(), str::to_owned);
                    if result.output.len() + line.len() + 1 > 128 * 1024 {
                        result.output_truncated = true;
                        break;
                    }
                    result.output.push_str(&line);
                    result.output.push('\n');
                }
                if result.output_truncated {
                    break;
                }
            }
            result
        }
        Err(_) => result.failure("The isolated Ruby invocation did not complete.", effects),
    }
}

/// Describe the available routine bridge and bundled Code Mode guides without
/// resolving credentials or executing any commands.
pub(crate) fn catalog(with_agents: bool) -> Value {
    if !with_agents {
        return json!({"groups": [], "static_docs": []});
    }
    let group = json!({
        "name": "Routines", "description": "Tools for the current routine run.",
        "icon": "ph:clock", "logo": null, "is_integration": false, "enabled": true,
        "code_namespace": "routine", "script_docs": null,
        "tools": [{
            "slug": "routine_context", "name": "Routine context",
            "description": "Read the current run's routine metadata.",
            "full_description": null, "type": "read", "icon": "ph:clock",
            "code_function": "context", "returns": {"type": "object"}, "parameters": []
        }]
    });
    // Embed the same Markdown that PHP ships so the production binary needs
    // no checkout to serve its documentation.
    let docs: Vec<_> = [
        (
            "overview",
            include_str!("../../../../../../resources/code-docs/_overview.md"),
        ),
        (
            "context",
            include_str!("../../../../../../resources/code-docs/context.md"),
        ),
        (
            "errors",
            include_str!("../../../../../../resources/code-docs/errors.md"),
        ),
        (
            "examples",
            include_str!("../../../../../../resources/code-docs/examples.md"),
        ),
        (
            "vfs",
            include_str!("../../../../../../resources/code-docs/vfs.md"),
        ),
        (
            "web",
            include_str!("../../../../../../resources/code-docs/web.md"),
        ),
    ]
    .into_iter()
    .map(|(slug, content)| {
        let title = content
            .lines()
            .find_map(|line| line.strip_prefix("# "))
            .unwrap_or(slug);
        json!({"slug": slug, "title": title, "content": content})
    })
    .collect();
    json!({"groups": [group], "static_docs": docs})
}

#[cfg(test)]
mod tests {
    use super::{Client, NoCapabilities, execute, json, request};

    #[tokio::test]
    async fn subprocess_compiles_and_evaluates_without_capabilities() {
        let Some(binary) = std::env::var_os("RUBY_ENGINE_BINARY") else {
            return;
        };
        let client = Client::new(std::path::PathBuf::from(binary)).unwrap();
        let source = "puts 'hello'; 6 * 7";
        let checked = execute(&client, request(source.into(), true), &NoCapabilities).await;
        assert!(checked.error.is_none());
        assert!(checked.output.is_empty());
        let run = execute(&client, request(source.into(), false), &NoCapabilities).await;
        assert!(run.error.is_none());
        assert_eq!(run.return_value, json!(42));
        assert_eq!(run.output.trim(), "hello");
        let denied = execute(
            &client,
            request("app.routine.context()".into(), false),
            &NoCapabilities,
        )
        .await;
        assert_eq!(denied.error.unwrap().effect_status, "none");
    }
}
