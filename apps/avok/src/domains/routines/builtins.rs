//! Registry for installation-owned routine adapters. The application binds
//! available adapters when it configures its services.

use std::{collections::BTreeMap, sync::Arc};

use async_trait::async_trait;

use crate::{
    domains::events::Causality,
    models::{routines::Routine, workspace_scope::WorkspaceScope},
};

use super::invalid;

/// App-owned code may stage a built-in run in the current transaction. An
/// adapter owns its own durable job and publication recovery. A slot never
/// grants it permission to send or to act for a human.
#[async_trait]
pub(crate) trait BuiltinRoutine: Send + Sync {
    async fn stage(
        &self,
        scope: &WorkspaceScope,
        routine: &Routine,
        causality: Causality,
    ) -> laravel::Result<()>;
}

/// Trusted app bindings populate this registry at boot. An imported row with
/// an unavailable key cannot select an executable or a fallback handler.
#[derive(Default)]
pub(crate) struct BuiltinRegistry(BTreeMap<&'static str, Arc<dyn BuiltinRoutine>>);

impl BuiltinRegistry {
    /// Build the app-owned registry from configured adapters.
    pub(crate) fn new(
        adapters: impl IntoIterator<Item = (&'static str, Arc<dyn BuiltinRoutine>)>,
    ) -> Self {
        Self(adapters.into_iter().collect())
    }

    /// Stage only through the trusted adapter for this stored definition.
    pub(crate) async fn stage(
        &self,
        scope: &WorkspaceScope,
        routine: &Routine,
        causality: Causality,
    ) -> laravel::Result<()> {
        let adapter = routine
            .built_in_key
            .as_deref()
            .and_then(|key| self.0.get(key))
            .ok_or_else(|| {
                invalid(
                    "routine",
                    "This built-in routine has no registered adapter.",
                )
            })?;
        adapter.stage(scope, routine, causality).await
    }
}
