//! A completed VFS mutation batch. Shell, future Code Mode adapters and
//! approval resumption share this publication boundary. Runtime adapters
//! stage through the mount contracts before constructing a completed set.

use laravel::{Result, str::Uuid};

use crate::domains::{
    docs::{Documents, overlay::Drafts},
    events::{EventEnvelope, EventLog},
};

use super::{Binding, audit, records::Journal};

/// Frozen draft and audit inputs. Construct this only after the invoking
/// program has finished successfully.
pub(super) struct ChangeSet {
    pub id: Uuid,
    pub docs: Drafts,
    pub records: Journal,
    pub mutations: Vec<EventEnvelope>,
}

impl ChangeSet {
    /// Recheck authority and base observations, then commit the edits, history
    /// and one receipt together. This method has no dependency on shell state.
    pub(super) async fn publish(self, actor: &Binding<'_>, events: EventLog) -> Result<()> {
        let count = self.mutations.len();
        actor
            .scope()
            .serialize(async || {
                if !actor.context.checkpoint().await? {
                    return Err(laravel::Error::msg("VFS run ownership was lost."));
                }
                actor.recheck_domain_tools().await?;
                Box::pin(self.records.validate(actor)).await?;
                let docs = Documents::for_agent(actor.scope(), actor.agent, actor.represented())
                    .await?
                    .for_run(actor.context.run.id, actor.causality());
                Box::pin(self.docs.publish(&docs)).await?;
                Box::pin(self.records.publish(actor)).await?;
                for event in self.mutations {
                    events.append_current(actor.scope(), event).await?;
                }
                events
                    .append_current(actor.scope(), audit::change_set(actor, self.id, count)?)
                    .await?;
                Ok(())
            })
            .await
    }
}
