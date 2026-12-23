//! Framework workflows.

use laravel::config::{self, Env, workflow::Workflow};

/// Avok registers no framework workflows and never writes to the native workflow
/// tables until a domain adopts and migrates them.
#[config::section]
fn workflow(env: &Env) -> Workflow {
    Workflow {
        default: "memory".into(),
        ..Workflow::from_env(env)
    }
}
