//! Relay transient model output through the workspace event gateway. Durable
//! messages and run transitions remain the source of truth after reconnect.

use std::sync::Mutex;

use laravel::str::Uuid;
use opencompany_stream::{Ephemeral, Id, Topic};

use crate::{
    domains::events::{EventAudience, Gateway},
    models::{runtime::AgentRun, workspace_scope::WorkspaceScope},
};

use super::turns::{DeltaKind, DeltaSink};

struct Route {
    topic: Topic,
    audience: EventAudience,
    agent: Id,
    run: Id,
    producer: Id,
}

#[derive(Default)]
struct Preview {
    active: bool,
    text: Option<(u32, Id)>,
}

/// One reply preview per admitted worker. Segment changes follow model turns.
/// A lost or closed preview never affects the durable run or its tool claims.
pub(super) struct ReplyStream<'a> {
    gateway: &'a Gateway,
    scope: &'a WorkspaceScope,
    route: Option<Route>,
    preview: Mutex<Preview>,
    observer: &'a dyn DeltaSink,
    telegram_draft: Option<&'a crate::domains::telegram::drafts::DraftSink>,
}

impl<'a> ReplyStream<'a> {
    pub(super) fn new(
        gateway: &'a Gateway,
        scope: &'a WorkspaceScope,
        run: &AgentRun,
        observer: &'a dyn DeltaSink,
        telegram_draft: Option<&'a crate::domains::telegram::drafts::DraftSink>,
    ) -> Self {
        let route = (|| {
            if run.workspace_id != scope.id() {
                return None;
            }
            let channel_id: Id = run.channel_id.as_deref()?.parse().ok()?;
            Some(Route {
                topic: Topic::ChatReplyStream {
                    channel_id: channel_id.clone(),
                },
                audience: EventAudience::Channel { channel_id },
                agent: run.agent_id.as_deref()?.parse().ok()?,
                run: run.id.to_string().parse().ok()?,
                // A stale worker's close cannot terminate a replacement
                // worker's preview of the same durable run.
                producer: Uuid::new_v4().to_string().parse().ok()?,
            })
        })();
        Self {
            gateway,
            scope,
            route,
            preview: Mutex::default(),
            observer,
            telegram_draft,
        }
    }

    fn send(&self, route: &Route, update: Ephemeral) {
        let _ = self.gateway.publish(
            self.scope,
            route.topic.clone(),
            route.producer.clone(),
            route.audience.clone(),
            update,
        );
    }

    /// Close a preview that was opened by a visible delta. A normal stop can
    /// deliver a response or yield control to the durable run state.
    pub(super) fn close(&self, normal_stop: bool) {
        let (Some(route), Ok(mut preview)) = (&self.route, self.preview.lock()) else {
            return;
        };
        if !preview.active {
            return;
        }
        if let Some((_, segment_id)) = preview.text.take() {
            self.send(route, Ephemeral::TextEnd { segment_id });
        }
        self.send(
            route,
            if normal_stop {
                Ephemeral::StreamEnd
            } else {
                Ephemeral::StreamFailed
            },
        );
        preview.active = false;
    }
}

impl DeltaSink for ReplyStream<'_> {
    fn publish(&self, run: &AgentRun, turn: u32, kind: DeltaKind, delta: &str) {
        self.observer.publish(run, turn, kind, delta);
        if matches!(kind, DeltaKind::Text)
            && let Some(sink) = self.telegram_draft
        {
            sink.push(turn, delta);
        }
        let (Some(route), Ok(mut preview)) = (&self.route, self.preview.lock()) else {
            return;
        };
        if delta.is_empty() {
            return;
        }
        let Ok(segment_id) = format!("turn-{turn}").parse::<Id>() else {
            return;
        };
        if !preview.active {
            self.send(
                route,
                Ephemeral::StreamStart {
                    run_id: route.run.clone(),
                    agent_id: route.agent.clone(),
                },
            );
            preview.active = true;
        }
        if let Some((previous, _)) = preview.text.as_ref()
            && *previous != turn
            && let Some((_, segment_id)) = preview.text.take()
        {
            self.send(route, Ephemeral::TextEnd { segment_id });
        }
        if matches!(kind, DeltaKind::Text) && preview.text.is_none() {
            self.send(
                route,
                Ephemeral::TextStart {
                    segment_id: segment_id.clone(),
                },
            );
            preview.text = Some((turn, segment_id.clone()));
        }
        // Even worst-case JSON escaping fits under the gateway's frame cap.
        let mut remaining = delta;
        while !remaining.is_empty() {
            let split = remaining.floor_char_boundary(4096);
            let (chunk, rest) = remaining.split_at(split);
            let update = match kind {
                DeltaKind::Text => Ephemeral::TextDelta {
                    segment_id: segment_id.clone(),
                    delta: chunk.into(),
                },
                DeltaKind::Reasoning => Ephemeral::ReasoningDelta {
                    segment_id: segment_id.clone(),
                    delta: chunk.into(),
                },
            };
            self.send(route, update);
            remaining = rest;
        }
    }
}

impl Drop for ReplyStream<'_> {
    fn drop(&mut self) {
        self.close(false);
    }
}
