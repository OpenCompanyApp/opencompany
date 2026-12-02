//! Bounded Ollama NDJSON pull progress. Only explicit success completes a pull.

use std::{collections::VecDeque, pin::Pin};

use futures_core::Stream;
use reqwest::Response;
use serde::Deserialize;
use serde_json::Value;

use crate::{AiError, framing::Framing};

/// Upstream progress projected without provider error text.
#[derive(Deserialize)]
pub struct PullProgress {
    pub status: String,
    pub total: Option<u64>,
    pub completed: Option<u64>,
}

/// A cancellable stream of progress in provider order.
pub type PullStream = Pin<Box<dyn Stream<Item = Result<PullProgress, AiError>> + Send>>;

struct Pull {
    response: Response,
    framing: Framing,
    pending: VecDeque<Vec<u8>>,
    done: bool,
    eof: bool,
}

/// Normalize partial HTTP chunks and stop at the first terminal record.
pub(crate) fn progress(response: Response) -> PullStream {
    Box::pin(futures_util::stream::unfold(
        Pull {
            response,
            framing: Framing::with_limit(true, 64 * 1024),
            pending: VecDeque::new(),
            done: false,
            eof: false,
        },
        |mut pull| async {
            if pull.done {
                return None;
            }
            let event = pull.next().await;
            pull.done = !matches!(&event, Ok(progress) if progress.status != "success");
            Some((event, pull))
        },
    ))
}

impl Pull {
    async fn next(&mut self) -> Result<PullProgress, AiError> {
        loop {
            if let Some(frame) = self.pending.pop_front() {
                let invalid = || AiError::Protocol("invalid Ollama pull progress");
                let record: Value = serde_json::from_slice(&frame).map_err(|_| invalid())?;
                if record.get("error").is_some_and(|error| !error.is_null()) {
                    return Err(AiError::Protocol("Ollama model pull failed"));
                }
                return Ok(PullProgress {
                    status: record["status"].as_str().ok_or_else(invalid)?.to_owned(),
                    completed: record["completed"].as_u64(),
                    total: record["total"].as_u64(),
                });
            }
            if self.eof {
                return Err(AiError::Interrupted);
            }
            match self.response.chunk().await.map_err(AiError::transport)? {
                Some(chunk) => self.pending.extend(self.framing.push(&chunk)?),
                None => {
                    self.eof = true;
                    self.pending.extend(self.framing.finish()?);
                }
            }
        }
    }
}
