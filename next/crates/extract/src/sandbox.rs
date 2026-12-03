//! The server side: extraction through the sandbox.
//!
//! [`Extractor`] owns a [`Sandbox`] with the extraction payload registered and is the
//! only way the server process should reach the parsers. One call runs one child, adds
//! the identity fields the cache needs, and maps every failure to an [`ExtractError`].
//!
//! The child is never trusted for anything the server can compute: the content hash
//! comes from the bytes the caller holds, not from a field the child could invent, and
//! a child that answers with something that is not an extraction is a protocol failure.
//!
//! Calls block for the duration of the run (a fork, a parse, a pipe round trip). An
//! async host wraps them in its blocking task pool.

use crate::child::{PAYLOAD, payload};
use crate::error::{DocumentError, ExtractError};
use crate::hash::{EXTRACTOR_VERSION, cache_key, content_hash};
use crate::kind::DocumentKind;
use crate::model::{Extraction, ExtractionBody};
use opencompany_sandbox::protocol::codes;
use opencompany_sandbox::{
    ChildContext, Limits, PayloadError, Registry, Sandbox, SandboxError, Worker,
    is_child_invocation, run_child,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

/// Extracts documents in sandboxed children.
#[derive(Clone, Debug)]
pub struct Extractor {
    sandbox: Sandbox,
}

impl Extractor {
    /// An extractor that spawns `worker` as its sandbox child.
    pub fn new(worker: Worker) -> Self {
        Self {
            sandbox: Sandbox::new(worker).with_payload(PAYLOAD, child_only),
        }
    }

    /// Projects `bytes` under `limits`, assuming `kind` ([`DocumentKind::Auto`] detects
    /// the kind from content inside the child).
    pub fn extract(
        &self,
        bytes: &[u8],
        kind: DocumentKind,
        limits: &Limits,
    ) -> Result<Extraction, ExtractError> {
        let body: ExtractionBody = self.run(bytes, &json!({ "kind": kind }), limits)?;
        let content_hash = content_hash(bytes);
        Ok(Extraction {
            kind: body.kind,
            extractor_version: EXTRACTOR_VERSION,
            cache_key: cache_key(&content_hash, body.kind),
            content_hash,
            output: body.output,
            warnings: body.warnings,
        })
    }

    fn run<T: DeserializeOwned>(
        &self,
        bytes: &[u8],
        args: &Value,
        limits: &Limits,
    ) -> Result<T, ExtractError> {
        self.sandbox
            .run(PAYLOAD, args, bytes, limits)
            .map_err(|error| match error {
                // The child sent its own error as JSON; restore the typed value.
                SandboxError::Payload(payload) if payload.code == "document" => {
                    serde_json::from_value::<DocumentError>(payload.data)
                        .map(ExtractError::Document)
                        .unwrap_or_else(|error| ExtractError::Protocol {
                            detail: format!("a document error that does not decode: {error}"),
                        })
                }
                // The child's panic guard did not catch it (an aborting panic
                // profile); the sandbox still reports the panic text.
                SandboxError::Payload(payload) if payload.code == codes::PANIC => {
                    ExtractError::Document(DocumentError::ParserPanicked {
                        message: payload.message,
                    })
                }
                // The same cap, whichever side of the pipe noticed it.
                SandboxError::OutputTooLarge { limit } => {
                    ExtractError::Document(DocumentError::OutputTooLarge { limit })
                }
                other => ExtractError::Sandbox(other),
            })
    }
}

/// Register the name for supervisor validation without retaining an in-process
/// path to parsing. Executables attach the actual child entry separately.
fn child_only(_: &Value, _: &[u8], _: &ChildContext) -> Result<Value, PayloadError> {
    Err(PayloadError::new(
        "worker",
        "Extraction requires the sandbox child.",
    ))
}

/// Extracts `bytes` with the running binary as its own sandbox child.
///
/// The binary must route the hidden sandbox subcommand to [`run_sandbox_child`] from
/// the first line of its `main`. Deployments using a separate helper construct an
/// [`Extractor`] with `Worker::Binary`.
pub fn extract_in_sandbox(
    bytes: &[u8],
    kind: DocumentKind,
    limits: &Limits,
) -> Result<Extraction, ExtractError> {
    Extractor::new(Worker::CurrentExe).extract(bytes, kind, limits)
}

/// Whether this process was started as the extraction sandbox child.
pub fn is_sandbox_invocation() -> bool {
    is_child_invocation()
}

/// Runs one extraction request as the sandbox child and exits. Never returns.
pub fn run_sandbox_child() -> ! {
    let mut registry = Registry::new();
    register_payload(&mut registry);
    run_child(&registry)
}

/// Add extraction to a host binary that also handles other sandbox jobs.
pub fn register_payload(registry: &mut Registry) {
    registry.register(PAYLOAD, payload);
}
