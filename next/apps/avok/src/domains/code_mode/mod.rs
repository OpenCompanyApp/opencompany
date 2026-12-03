//! Agent Code Mode. The shared engine owns process isolation, Ruby admission,
//! and framing. Avok owns the invocation profile and the host capability boundary.

pub mod sandbox;

pub mod spec;

pub(crate) mod catalog;
mod host;

use std::sync::Arc;

use async_trait::async_trait;
use laravel::{Result, crypt::Encrypter};
use opencompany_authz::policy::ActionClass;
use serde_json::{Value, json};

use crate::{
    config::code::Code,
    domains::{
        events::EventLog,
        runtime::tools::{RegistryCall, Tool, ToolContext, ToolRegistry, ToolSource, ToolSpec},
        vfs::CodeStage,
    },
};

use spec::Operation;

/// Expose the three Code Mode operations through the same provider registry
/// as direct tools. Each application run gets its own permission snapshot.
pub fn register(
    registry: &mut ToolRegistry,
    events: EventLog,
    encryption: Encrypter,
) -> Result<()> {
    for operation in [
        Operation::Execute,
        Operation::ReadDoc,
        Operation::SearchDocs,
    ] {
        registry.register(Arc::new(CodeTool {
            operation,
            events,
            encryption: encryption.clone(),
        }))?;
    }
    Ok(())
}

struct CodeTool {
    operation: Operation,
    events: EventLog,
    encryption: Encrypter,
}

#[async_trait]
impl Tool for CodeTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            definition: self.operation.definition(),
            action_class: ActionClass::Read,
            model_visible: true,
            source: ToolSource::BuiltIn,
            definition_revision: None,
        }
    }

    fn stages_approval(&self, args: &Value) -> bool {
        matches!(self.operation, Operation::Execute)
            && args["mode"].as_str().unwrap_or("execute") == "execute"
    }

    async fn execute(&self, _: &ToolContext<'_>, _: Value) -> Result<Value> {
        Err(laravel::Error::msg(
            "Code Mode must execute inside the tool registry.",
        ))
    }

    async fn execute_registered(
        &self,
        context: &ToolContext<'_>,
        args: Value,
        call: RegistryCall<'_>,
    ) -> Result<Value> {
        match self.operation {
            Operation::Execute => Box::pin(self.execute_code(context, args, &call)).await,
            operation => {
                let definitions = call.discover().await?;
                let catalog = catalog::build(&definitions, |slug| call.read_only(slug))?;
                let result = match operation {
                    Operation::ReadDoc => {
                        catalog::read(&catalog, args["page"].as_str().unwrap_or_default())
                    }
                    Operation::SearchDocs => catalog::search(
                        &catalog,
                        args["query"].as_str().unwrap_or_default(),
                        args["limit"].as_u64().unwrap_or(10).min(100) as usize,
                    ),
                    Operation::Execute => String::new(),
                };
                Ok(json!(result))
            }
        }
    }
}

impl CodeTool {
    /// A pending card contains the exact frozen batch. A resumed run starts
    /// no guest and cannot reinterpret the source or acquire new effects.
    async fn execute_code(
        &self,
        context: &ToolContext<'_>,
        args: Value,
        call: &RegistryCall<'_>,
    ) -> Result<Value> {
        if let Some(approval) = call.approved_change_set().await? {
            return Box::pin(CodeStage::resume(
                context,
                self.events,
                &self.encryption,
                call,
                approval,
            ))
            .await;
        }
        let source = args["code"].as_str().unwrap_or_default();
        if source.trim().is_empty() {
            return Ok(
                json!({"error": {"code": "invalid_source", "message": "Provide a Ruby script to validate or execute."}}),
            );
        }
        let validate = match args["mode"].as_str().unwrap_or("execute") {
            "validate" => true,
            "execute" => false,
            _ => {
                return Ok(
                    json!({"error": {"code": "invalid_mode", "message": "Use validate or execute."}}),
                );
            }
        };
        let engine = laravel::resolve::<Code>().await?;
        let Ok((client, _)) = engine.verified().await else {
            return Ok(
                json!({"error": {"code": "engine_unavailable", "message": "The configured Ruby engine is unavailable."}}),
            );
        };
        let definitions = if validate {
            Vec::new()
        } else {
            call.discover().await?
        };
        let catalog = catalog::build(&definitions, |slug| call.read_only(slug))?;
        let host = host::Host::new(context, call, &catalog, self.events, source);
        let output = host.execute(&client, source.into(), validate).await;
        if validate || !output["error"].is_null() {
            return Ok(output);
        }
        Box::pin(
            host.stage
                .finish(context, self.events, &self.encryption, call, output),
        )
        .await
    }
}
