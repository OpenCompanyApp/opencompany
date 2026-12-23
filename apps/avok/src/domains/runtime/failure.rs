//! End a run that cannot continue: record it, log it and tell the person who
//! is waiting for an answer.

use opencompany_ai::AiError;

use crate::models::{
    runtime::{self, AgentRun, Lease},
    workspace_scope::WorkspaceScope,
};

use super::worker::RuntimeHost;

/// Why a run ended without an answer. `record` is the safe text kept on the run;
/// `reply` is what the agent says in the conversation.
pub(super) struct Failure<'a> {
    pub record: &'a str,
    pub reply: &'a str,
}

/// Setup of the agent, its model or its context failed before the first turn.
pub(super) const PREPARATION: Failure<'static> = Failure {
    record: "Run preparation failed.",
    reply: "I could not start on this. Ask an admin to check my AI model in Integrations. The \
            server log has the details.",
};

/// The runtime itself failed after the run had started.
pub(super) const RUNTIME: Failure<'static> = Failure {
    record: "Run failed before completion.",
    reply: "Something went wrong on my side, so I stopped before I was done. Please try again. \
            If it happens again, ask an admin to check the server log.",
};

/// Explain a provider failure without the provider's own response text.
pub(super) fn provider_reply(error: &AiError) -> &'static str {
    match error {
        AiError::Auth => {
            "My AI provider refused the saved credentials. Ask an admin to check them in \
             Integrations."
        }
        AiError::InsufficientCredits => {
            "My AI provider account is out of credit or over its spend limit. Ask an admin to \
             check it."
        }
        AiError::BudgetDenied => "This request is over the budget that is set for me.",
        AiError::ContentFilter => {
            "My AI provider refused this request because of its content policy."
        }
        AiError::ContextLength => {
            "This conversation is too long for my AI model. Please continue in a new thread."
        }
        AiError::RateLimited { .. }
        | AiError::Overloaded { .. }
        | AiError::Network
        | AiError::Timeout
        | AiError::Interrupted => {
            "My AI provider is not responding properly right now. Please try again in a few \
             minutes."
        }
        AiError::InvalidRequest(_) | AiError::Protocol(_) | AiError::Http(_) => {
            "My AI provider returned an error, so I could not finish this. Ask an admin to check \
             the server log."
        }
    }
}

/// Commit the failure and the agent's message together. When the message cannot
/// be posted, for example because the agent left the channel, the failure is
/// still recorded.
pub(super) async fn finish(
    scope: &WorkspaceScope,
    lease: Lease,
    run: &AgentRun,
    host: &dyn RuntimeHost,
    failure: Failure<'_>,
) -> laravel::Result<()> {
    // A routine reports its failures in its own history.
    if run.channel_id.is_some() && run.kind != "routine_agent" {
        let told = runtime::fail(scope, lease, failure.record, async |run| {
            host.deliver(scope, run, failure.reply).await?;
            Box::pin(crate::domains::telegram::deliver::record_reply(scope, run)).await
        })
        .await;
        match told {
            Ok(_) => return Ok(()),
            Err(error) => {
                tracing::warn!(run.id = %run.id, %error, "Failed agent run could not be reported");
            }
        }
    }
    runtime::fail(scope, lease, failure.record, async |_| Ok(())).await?;
    Ok(())
}
