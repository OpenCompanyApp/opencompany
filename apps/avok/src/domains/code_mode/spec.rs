//! Model-facing agent tools. Callback authorization is independent from the
//! read-class admission to Code Mode, which does not itself mutate data.

use opencompany_ai::ToolDefinition;
use serde_json::{Value, json};

/// Stable slugs used by the runtime and policy catalog.
#[derive(Clone, Copy)]
pub enum Operation {
    Execute,
    ReadDoc,
    SearchDocs,
}

impl Operation {
    pub const ALL: [Self; 3] = [Self::Execute, Self::ReadDoc, Self::SearchDocs];

    /// Build the Laravel-compatible JSON Schema shown to the model.
    pub fn definition(self) -> ToolDefinition {
        let (name, description, required, properties) = match self {
            Self::Execute => (
                "code_exec",
                "Validate or execute bounded Ruby with permission-scoped app.* capabilities. Inspect code_read_doc first. Use keyword arguments, bounded reads, puts for logs, and the final expression as the result. Host records support string or symbol []/fetch access and are frozen. Never blindly repeat succeeded or unknown write effects. Gems, require, eval, ambient filesystem/network/process/environment access and unmanaged concurrency are unavailable.",
                "code",
                json!({
                    "code": property("string", "Bounded Ruby script. The final expression is returned; use puts for logs. No imports, gems or ambient I/O."),
                    "mode": property("string", "\"validate\" compiles without running or exposing app.*; \"execute\" runs under the fixed agent profile. Default: execute."),
                }),
            ),
            Self::ReadDoc => (
                "code_read_doc",
                "Read Code Mode documentation for a namespace, function, or supplementary guide.\n\n- Namespace (e.g. \"chat\") → full API reference with all functions and parameters\n- Function (e.g. \"chat.send\") → detailed single-function docs\n- Guide (e.g. \"context\", \"errors\", \"examples\") → supplementary documentation",
                "page",
                json!({
                    "page": property("string", "Page to read: namespace name (e.g. \"chat\", \"docs\"), function path (e.g. \"chat.send\"), or guide name (e.g. \"context\", \"errors\", \"examples\", \"overview\")."),
                }),
            ),
            Self::SearchDocs => (
                "code_search_docs",
                "Search Code Mode docs by intent, function, parameter, or provider term. Read the selected function page before execution.",
                "query",
                json!({
                    "query": property("string", "The search query (e.g. \"send message\", \"calendar\", \"create task\")."),
                    "limit": property("integer", "Maximum number of results. Default: 10."),
                }),
            ),
        };
        ToolDefinition {
            name: name.into(),
            description: description.into(),
            parameters: json!({"type": "object", "required": [required], "properties": properties}),
        }
    }
}

fn property(kind: &str, description: &str) -> Value {
    json!({"type": kind, "description": description})
}

#[cfg(test)]
mod tests {
    use super::{Operation, Value, json};

    #[test]
    fn definitions_match_php_tool_schemas() {
        let snapshot: Value = serde_json::from_str(include_str!(
            "../../../../../tests/conformance/code-mode/tools.json"
        ))
        .expect("recorded PHP schema");
        let definitions = [
            Operation::Execute,
            Operation::ReadDoc,
            Operation::SearchDocs,
        ]
        .map(Operation::definition);
        assert_eq!(json!(definitions), snapshot);
    }
}
