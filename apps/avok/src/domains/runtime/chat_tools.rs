//! Built-in chat tools reuse the messenger's authorization and writes. Their
//! arguments never control the workspace, effective principal, or channel.

use std::sync::Arc;

use async_trait::async_trait;
use opencompany_ai::ToolDefinition;
use opencompany_authz::policy::ActionClass;
use serde_json::{Value, json};

use super::tools::{Tool, ToolContext, ToolRegistry, ToolSource, ToolSpec};

/// Scoped operations on the run's active chat. Implementations recheck
/// channel access for both the agent and its principal and use the messenger's
/// normal event-producing persistence path. Sending here is limited to
/// internal channels; external sends need their own governance class.
#[async_trait]
pub trait ChatToolAccess: Send + Sync {
    async fn read_current_channel(&self, context: &ToolContext<'_>) -> laravel::Result<Value>;
    async fn send_current_channel(
        &self,
        context: &ToolContext<'_>,
        text: &str,
    ) -> laravel::Result<Value>;
}

/// Register built-in chat commands in the same catalog as dynamically loaded
/// tools. The registry still validates inputs and executes each governance gate.
pub fn register_chat_tools(
    registry: &mut ToolRegistry,
    access: Arc<dyn ChatToolAccess>,
) -> laravel::Result<()> {
    registry.register(Arc::new(ReadChannel(Arc::clone(&access))))?;
    registry.register(Arc::new(SendMessage(access)))
}

struct ReadChannel(Arc<dyn ChatToolAccess>);

#[async_trait]
impl Tool for ReadChannel {
    fn spec(&self) -> ToolSpec {
        read_channel_spec()
    }

    async fn execute(&self, context: &ToolContext<'_>, _: Value) -> laravel::Result<Value> {
        self.0.read_current_channel(context).await
    }
}

struct SendMessage(Arc<dyn ChatToolAccess>);

#[async_trait]
impl Tool for SendMessage {
    fn spec(&self) -> ToolSpec {
        send_message_spec()
    }

    async fn execute(&self, context: &ToolContext<'_>, arguments: Value) -> laravel::Result<Value> {
        let text = arguments["text"]
            .as_str()
            .ok_or_else(|| laravel::Error::msg("Message text is required."))?;
        self.0.send_current_channel(context, text).await
    }
}

fn read_channel_spec() -> ToolSpec {
    ToolSpec {
        definition: ToolDefinition {
            name: "read_channel".into(),
            description: "Read the recent messages in the current conversation.".into(),
            parameters: json!({"type": "object", "additionalProperties": false}),
        },
        action_class: ActionClass::Read,
        source: ToolSource::BuiltIn,
        model_visible: true,
        definition_revision: None,
    }
}

fn send_message_spec() -> ToolSpec {
    ToolSpec {
        definition: ToolDefinition {
            name: "send_message".into(),
            description: "Send a message to the current internal conversation.".into(),
            parameters: json!({
                "type": "object",
                "properties": {"text": {"type": "string", "minLength": 1, "maxLength": 12000}},
                "required": ["text"],
                "additionalProperties": false,
            }),
        },
        action_class: ActionClass::ReversibleEdit,
        source: ToolSource::BuiltIn,
        model_visible: true,
        definition_revision: None,
    }
}

/// Expose the built-in chat tool specifications without creating an executable
/// registry or resolving host credentials for an agent settings read.
pub(crate) fn chat_tool_specs() -> [ToolSpec; 2] {
    [read_channel_spec(), send_message_spec()]
}
