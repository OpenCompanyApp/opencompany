//! Serialize lane fences, delivery, commands and heartbeat state for one connection.

use std::{
    collections::{HashMap, HashSet},
    num::NonZeroU32,
    sync::Arc,
    time::Duration,
};

use laravel::{context::Context, str::Uuid};
use opencompany_stream::{
    ClientFrame, Cursor, Ephemeral, ErrorCode, Id, Protocol, ServerFrame, Topic, encode_server,
};
use tokio::{
    sync::{broadcast, mpsc, watch},
    time::{Instant, sleep_until, timeout},
};

use super::{Control, Gateway, Input, error_frame, loss_code, new_id, replay_code};
use crate::domains::events::{
    EventAudience,
    ephemeral::Update,
    replay::{self, ReplayError, StreamAuthorization},
};
use crate::models::workspace_scope::{
    WorkspaceScope,
    event_store::{self, StoredEvent},
};

const MAX_SUBSCRIPTIONS: usize = 128;
const MAX_VOLATILE_KEYS: usize = 256;
const INBOUND_FRAMES: usize = 40;
// Let adjacent reply frames queue while dispatch rechecks access to the
// previous frame. Eight frame-sized items fit below the v1 byte limit.
const OUTBOUND_FRAMES: usize = 8;
const OUTBOUND_TIMEOUT: Duration = Duration::from_secs(10);
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(20);
const HEARTBEAT_TIMEOUT: Duration = Duration::from_secs(10);
const PERIODIC_SCAN: Duration = Duration::from_secs(5);

/// A bounded text frame ready for WS or SSE transport framing. A terminal frame
/// is followed by connection close and is never placed behind queued data.
pub(crate) struct Dispatch {
    pub(crate) text: String,
    pub(crate) terminal: Option<ErrorCode>,
}

enum Outbound {
    Control(ServerFrame),
    Durable {
        lane: Id,
        topic: Topic,
        cursor: Cursor,
        event: Box<StoredEvent>,
    },
    Volatile {
        frame: ServerFrame,
        topic: Topic,
        audience: EventAudience,
        run: Option<Id>,
    },
}

/// The transport end of a shared session. Durable candidates are authorized
/// here, after queueing, immediately before dispatch.
pub(crate) struct Session {
    pub(crate) commands: mpsc::Sender<Input>,
    output: mpsc::Receiver<Outbound>,
    terminal: watch::Receiver<Option<ErrorCode>>,
    context: Context,
    auth: Arc<dyn StreamAuthorization>,
    closed: bool,
    presence: HashMap<Id, DeliveredPresence>,
}

struct DeliveredPresence {
    stream: Id,
    last: u32,
    visible: HashSet<Id>,
}

impl Session {
    /// Consume the next eligible frame. Leave filtered positions to a later
    /// checkpoint and close atomically on workspace or credential loss.
    pub(crate) async fn next(&mut self) -> Option<Dispatch> {
        if self.closed {
            return None;
        }
        loop {
            let next = tokio::select! {
                biased;
                terminal = async {
                    self.terminal.wait_for(|code| code.is_some()).await.ok().and_then(|code| *code)
                } => {
                    if let Some(code) = terminal {
                        return self.fail(code);
                    }
                    self.output.recv().await
                }
                next = self.output.recv() => next,
            }?;
            let auth = Arc::clone(&self.auth);
            let dispatch = self
                .context
                .clone()
                .scope(async move {
                    match next {
                        Outbound::Control(frame) => {
                            if !matches!(frame, ServerFrame::Hello { .. }) {
                                auth.revalidate().await?;
                            }
                            Ok(Some(frame))
                        }
                        Outbound::Durable {
                            lane,
                            topic,
                            cursor,
                            event,
                        } => {
                            if !event.removes_target() && !auth.topic(&topic).await? {
                                return Ok(None);
                            }
                            let Some(event) = event.project(auth.as_ref()).await? else {
                                return Ok(None);
                            };
                            Ok(Some(ServerFrame::Event {
                                subscription_id: lane,
                                cursor,
                                event: Box::new(event),
                            }))
                        }
                        Outbound::Volatile {
                            frame,
                            topic,
                            audience,
                            run,
                        } => {
                            auth.revalidate().await?;
                            if !auth.topic(&topic).await? || !auth.audience(&audience).await? {
                                return Ok(None);
                            }
                            if let Some(run_id) = run
                                && !auth.topic(&Topic::RunUpdated { run_id }).await?
                            {
                                return Ok(None);
                            }
                            Ok(Some(frame))
                        }
                    }
                })
                .await;
            match dispatch {
                Ok(Some(mut frame)) => match self.presence_dispatch(&mut frame) {
                    Ok(false) => continue,
                    Ok(true) => match encode_dispatch(frame) {
                        Ok(text) => {
                            return Some(Dispatch {
                                text,
                                terminal: None,
                            });
                        }
                        Err(code) => return self.fail(code),
                    },
                    Err(code) => return self.fail(code),
                },
                Ok(None) => continue,
                Err(error) => return self.fail(loss_code(error)),
            }
        }
    }

    /// Sequence the final authorized roster view and suppress removals of
    /// entries filtered at dispatch time, even if they were previously queued.
    fn presence_dispatch(&mut self, frame: &mut ServerFrame) -> Result<bool, ErrorCode> {
        match frame {
            ServerFrame::Unsubscribed { subscription_id }
            | ServerFrame::Error {
                subscription_id: Some(subscription_id),
                code: ErrorCode::Forbidden | ErrorCode::CursorExpired | ErrorCode::InvalidCursor,
                ..
            } => {
                self.presence.remove(subscription_id);
            }
            ServerFrame::Ephemeral {
                subscription_id,
                stream_id,
                seq,
                update,
            } if matches!(
                update,
                Ephemeral::PresenceSnapshot { .. }
                    | Ephemeral::PresenceUpsert { .. }
                    | Ephemeral::PresenceRemove { .. }
            ) =>
            {
                let view = self
                    .presence
                    .entry(subscription_id.clone())
                    .or_insert_with(|| DeliveredPresence {
                        stream: stream_id.clone(),
                        last: 0,
                        visible: HashSet::new(),
                    });
                if view.stream != *stream_id {
                    view.stream = stream_id.clone();
                    view.last = 0;
                    if matches!(update, Ephemeral::PresenceSnapshot { .. }) {
                        view.visible.clear();
                    }
                }
                match update {
                    Ephemeral::PresenceSnapshot { members, .. } => {
                        view.visible
                            .extend(members.iter().map(|member| member.user_id.clone()));
                    }
                    Ephemeral::PresenceUpsert { member } => {
                        view.visible.insert(member.user_id.clone());
                    }
                    Ephemeral::PresenceRemove { user_id } => {
                        if !view.visible.remove(user_id) {
                            return Ok(false);
                        }
                    }
                    _ => return Err(ErrorCode::Unavailable),
                }
                view.last = view.last.checked_add(1).ok_or(ErrorCode::Unavailable)?;
                *seq = NonZeroU32::new(view.last).ok_or(ErrorCode::Unavailable)?;
            }
            _ => {}
        }
        Ok(true)
    }

    /// Stop draining queued data even if it was authorized earlier.
    fn fail(&mut self, code: ErrorCode) -> Option<Dispatch> {
        self.closed = true;
        self.output.close();
        encode_server(&error_frame(code, None))
            .ok()
            .map(|text| Dispatch {
                text,
                terminal: Some(code),
            })
    }
}

/// Keep ID/cursor and the safe reference when a large projection exceeds v1.
fn encode_dispatch(mut frame: ServerFrame) -> Result<String, ErrorCode> {
    match encode_server(&frame) {
        Ok(text) => Ok(text),
        Err(opencompany_stream::WireError::TooLarge) => {
            if let ServerFrame::Event { event, .. } = &mut frame {
                event.payload = None;
                return encode_server(&frame).map_err(|_| ErrorCode::Unavailable);
            }
            Err(ErrorCode::Unavailable)
        }
        Err(_) => Err(ErrorCode::Unavailable),
    }
}

/// Remove this exact SSE registry entry when its actor exits.
struct Lease {
    gateway: Gateway,
    workspace: WorkspaceScope,
    id: Id,
}

impl Drop for Lease {
    fn drop(&mut self) {
        if let Ok(mut controls) = self.gateway.0.controls.lock() {
            controls.remove(&(self.workspace.id(), self.id.clone()));
        }
    }
}

/// Create one actor with a bounded outbound queue. Authorization and database
/// reads preserve the opening app context.
pub(super) fn start(
    gateway: Gateway,
    scope: WorkspaceScope,
    auth: Arc<dyn StreamAuthorization>,
    sse: bool,
    context: Context,
) -> laravel::Result<Session> {
    let (commands, input) = mpsc::channel(INBOUND_FRAMES);
    let (out, output) = mpsc::channel(OUTBOUND_FRAMES);
    let (closed, terminal) = watch::channel(None);
    let id = new_id()?;
    let workspace_id = scope
        .id()
        .to_string()
        .parse()
        .map_err(|_| laravel::Error::msg("Invalid stream workspace ID."))?;
    let receiver = gateway.0.bus.subscribe();
    let wake = gateway.0.wake.subscribe();
    let lease = if sse {
        gateway
            .0
            .controls
            .lock()
            .map_err(|_| laravel::Error::msg("Stream registry unavailable."))?
            .insert(
                (scope.id(), id.clone()),
                Control {
                    auth: Arc::clone(&auth),
                    tx: commands.clone(),
                },
            );
        Some(Lease {
            gateway: gateway.clone(),
            workspace: scope,
            id: id.clone(),
        })
    } else {
        None
    };
    let mut actor = Actor {
        scope,
        auth: Arc::clone(&auth),
        out,
        lanes: HashMap::new(),
    };
    let hello = ServerFrame::Hello {
        protocol: Protocol::V1,
        workspace_id,
        connection_id: id,
        heartbeat_interval_ms: NonZeroU32::new(20_000).unwrap_or(NonZeroU32::MIN),
        heartbeat_timeout_ms: NonZeroU32::new(10_000).unwrap_or(NonZeroU32::MIN),
    };
    tokio::spawn(context.clone().scope(async move {
        let _lease = lease;
        let result = async {
            actor.send(Outbound::Control(hello)).await?;
            actor.run(gateway, input, receiver, wake).await
        }
        .await;
        if let Err(code) = result {
            closed.send_replace(Some(code));
        }
    }));
    Ok(Session {
        commands,
        output,
        terminal,
        context,
        auth,
        closed: false,
        presence: HashMap::new(),
    })
}

struct Actor {
    scope: WorkspaceScope,
    auth: Arc<dyn StreamAuthorization>,
    out: mpsc::Sender<Outbound>,
    lanes: HashMap<Id, Lane>,
}

struct Lane {
    topic: Topic,
    cursor: Option<Cursor>,
    streams: HashMap<Uuid, Sequence>,
    presence: Option<PresenceView>,
}

struct PresenceView {
    revision: u64,
    visible: HashSet<Id>,
    sequence: Sequence,
}

/// Each eligible update consumes a position even when the volatile queue is full.
struct Sequence {
    id: Id,
    last: u32,
    last_source: Option<u32>,
}

impl Sequence {
    fn new() -> Result<Self, ErrorCode> {
        Ok(Self {
            id: new_id().map_err(|_| ErrorCode::Unavailable)?,
            last: 0,
            last_source: None,
        })
    }

    fn frame(&mut self, lane: &Id, update: Ephemeral) -> Result<ServerFrame, ErrorCode> {
        if self.last == u32::MAX {
            *self = Self::new()?;
        }
        self.last += 1;
        let seq = NonZeroU32::new(self.last).ok_or(ErrorCode::Unavailable)?;
        Ok(ServerFrame::Ephemeral {
            subscription_id: lane.clone(),
            stream_id: self.id.clone(),
            seq,
            update,
        })
    }
}

/// Token bucket holding at most one burst, with monotonic time refills.
struct Budget {
    slots: f64,
    updated: Instant,
}

impl Budget {
    fn accept(&mut self) -> bool {
        self.accept_at(Instant::now())
    }

    /// Apply the monotonic refill for one accepted command.
    fn accept_at(&mut self, now: Instant) -> bool {
        self.slots = (self.slots + 20.0 * now.duration_since(self.updated).as_secs_f64()).min(40.0);
        self.updated = now;
        if self.slots < 1.0 {
            return false;
        }
        self.slots -= 1.0;
        true
    }
}

impl Actor {
    /// Keep scans interruptible between bounded batches. Fresh and resumed
    /// lanes use the same post-fence catch-up, regardless of notification timing.
    async fn run(
        &mut self,
        gateway: Gateway,
        mut input: mpsc::Receiver<Input>,
        mut volatile: broadcast::Receiver<Arc<Update>>,
        mut wake: watch::Receiver<()>,
    ) -> Result<(), ErrorCode> {
        let mut budget = Budget {
            slots: 40.0,
            updated: Instant::now(),
        };
        let mut ping_at = Instant::now() + HEARTBEAT_INTERVAL;
        let mut pending = None;
        let mut scan_at = Instant::now() + PERIODIC_SCAN;
        let mut catching_up = false;
        loop {
            let deadline = pending.as_ref().map_or(ping_at, |(_, deadline)| *deadline);
            tokio::select! {
                _ = self.out.closed() => return Ok(()),
                _ = sleep_until(deadline) => {
                    self.auth.revalidate().await.map_err(loss_code)?;
                    if pending.is_some() {
                        return Err(ErrorCode::HeartbeatTimeout);
                    }
                    let nonce = new_id().map_err(|_| ErrorCode::Unavailable)?;
                    self.send(Outbound::Control(ServerFrame::Ping { nonce: nonce.clone() })).await?;
                    let now = Instant::now();
                    pending = Some((nonce, now + HEARTBEAT_TIMEOUT));
                    ping_at = now + HEARTBEAT_INTERVAL;
                }
                command = input.recv() => {
                    let Some(command) = command else { return Ok(()); };
                    self.auth.revalidate().await.map_err(loss_code)?;
                    if !budget.accept() {
                        self.control_error(ErrorCode::RateLimited, command_id(&command)).await?;
                        continue;
                    }
                    match command {
                        Input::Invalid(code) => self.control_error(code, None).await?,
                        Input::Command(ClientFrame::Pong { nonce }) => {
                            if pending.as_ref().is_some_and(|(outstanding, _)| nonce == *outstanding) {
                                pending = None;
                            } else {
                                self.control_error(ErrorCode::InvalidFrame, None).await?;
                            }
                        }
                        Input::Command(ClientFrame::Subscribe { subscription_id, topic, after }) => {
                            catching_up |= self.subscribe(&gateway, subscription_id, topic, after).await?;
                        }
                        Input::Command(ClientFrame::Unsubscribe { subscription_id }) => {
                            if self.lanes.remove(&subscription_id).is_some() {
                                self.send(Outbound::Control(ServerFrame::Unsubscribed { subscription_id })).await?;
                            } else {
                                self.control_error(ErrorCode::UnknownSubscription, Some(subscription_id)).await?;
                            }
                        }
                    }
                }
                _ = sleep_until(scan_at), if !catching_up => {
                    self.revalidate_ephemerals().await?;
                    catching_up = true;
                    scan_at = Instant::now() + PERIODIC_SCAN;
                }
                result = wake.changed(), if !catching_up => {
                    if result.is_err() { return Err(ErrorCode::Unavailable); }
                    catching_up = true;
                }
                result = volatile.recv(), if !catching_up => match result {
                    Ok(update) => self.volatile(&update).await?,
                    Err(broadcast::error::RecvError::Lagged(_)) => self.lagged(&gateway).await?,
                    Err(broadcast::error::RecvError::Closed) => return Err(ErrorCode::Unavailable),
                },
                _ = std::future::ready(()), if catching_up => {
                    catching_up = self.scan().await?;
                }
            }
        }
    }

    /// Authorize before observing the committed fence. The first catch-up
    /// scan is scheduled immediately after the acknowledgement is queued.
    async fn subscribe(
        &mut self,
        gateway: &Gateway,
        id: Id,
        topic: Topic,
        after: Option<Cursor>,
    ) -> Result<bool, ErrorCode> {
        let rejection = if self.lanes.contains_key(&id) {
            Some(ErrorCode::DuplicateSubscription)
        } else if self.lanes.len() == MAX_SUBSCRIPTIONS {
            Some(ErrorCode::SubscriptionLimit)
        } else if !topic.is_durable() && after.is_some() {
            Some(ErrorCode::InvalidFrame)
        } else if !self.auth.topic(&topic).await.map_err(loss_code)? {
            Some(ErrorCode::Forbidden)
        } else {
            None
        };
        if let Some(code) = rejection {
            self.control_error(code, Some(id)).await?;
            return Ok(false);
        }
        let through = if topic.is_durable() {
            let state = event_store::state(&self.scope)
                .await
                .map_err(|_| ErrorCode::Unavailable)?;
            if let Some(cursor) = after
                && let Err(error) = replay::validate(&self.scope, state, cursor).await
            {
                if error == ReplayError::Unavailable {
                    return Err(ErrorCode::Unavailable);
                }
                self.control_error(replay_code(error), Some(id)).await?;
                return Ok(false);
            }
            Some(state.high)
        } else {
            None
        };
        let presence = topic == Topic::WorkspacePresence;
        self.lanes.insert(
            id.clone(),
            Lane {
                topic,
                cursor: through,
                streams: HashMap::new(),
                presence: None,
            },
        );
        self.send(Outbound::Control(ServerFrame::Subscribed {
            subscription_id: id.clone(),
            through,
        }))
        .await?;
        if presence {
            self.snapshot(gateway, &id).await?;
        }
        Ok(through.is_some())
    }

    /// Scan one raw page for all active lanes, beginning at their lowest
    /// safe position. Fences and authorization are independent per lane.
    async fn scan(&mut self) -> Result<bool, ErrorCode> {
        let Some(after) = self
            .lanes
            .values()
            .filter_map(|lane| lane.cursor)
            .min_by_key(|cursor| cursor.position())
        else {
            return Ok(false);
        };
        let batch = event_store::scan(&self.scope, after, i64::MAX as u64)
            .await
            .map_err(|_| ErrorCode::Unavailable)?;
        let through = batch.state.high;
        let invalid: Vec<_> = self
            .lanes
            .iter()
            .filter(|(_, lane)| {
                lane.cursor.is_some_and(|cursor| {
                    cursor.namespace() != through.namespace()
                        || cursor.position() < batch.state.floor
                })
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in invalid {
            self.lanes.remove(&id);
            self.control_error(ErrorCode::CursorExpired, Some(id))
                .await?;
        }
        if after.namespace() != through.namespace() || after.position() < batch.state.floor {
            return Ok(self.lanes.values().any(|lane| lane.cursor.is_some()));
        }

        let mut end = after.position();
        for row in batch.rows {
            end = row.position;
            if let Some(event) = row.event {
                let cursor = Cursor::new(through.namespace(), row.position);
                for (id, lane) in &self.lanes {
                    if lane
                        .cursor
                        .is_some_and(|position| position.position() < row.position)
                        && event.matches(&lane.topic)
                    {
                        self.send(Outbound::Durable {
                            lane: id.clone(),
                            topic: lane.topic.clone(),
                            event: Box::new(event.clone()),
                            cursor,
                        })
                        .await?;
                    }
                }
            }
        }
        if batch.complete {
            end = through.position();
        }
        let end = Cursor::new(through.namespace(), end);
        let mut checkpoints = Vec::new();
        for (id, lane) in &mut self.lanes {
            if lane
                .cursor
                .is_some_and(|cursor| cursor.position() < end.position())
            {
                lane.cursor = Some(end);
                checkpoints.push(ServerFrame::Checkpoint {
                    subscription_id: id.clone(),
                    cursor: end,
                });
            }
        }
        for frame in checkpoints {
            self.send(Outbound::Control(frame)).await?;
        }
        Ok(!batch.complete)
    }

    /// Revoke ephemeral lanes even when their producer is quiet.
    async fn revalidate_ephemerals(&mut self) -> Result<(), ErrorCode> {
        let mut denied = Vec::new();
        for (id, lane) in &self.lanes {
            if lane.cursor.is_none() && !self.auth.topic(&lane.topic).await.map_err(loss_code)? {
                denied.push(id.clone());
            }
        }
        for id in denied {
            self.lanes.remove(&id);
            self.control_error(ErrorCode::Forbidden, Some(id)).await?;
        }
        Ok(())
    }

    /// Take a visibility-filtered roster at its captured revision and enqueue
    /// bounded pages before any change after that revision can be delivered.
    async fn snapshot(&mut self, gateway: &Gateway, id: &Id) -> Result<(), ErrorCode> {
        let (revision, roster) = gateway
            .0
            .bus
            .snapshot(&self.scope)
            .map_err(|_| ErrorCode::Unavailable)?;
        let mut view = PresenceView {
            revision,
            visible: HashSet::new(),
            sequence: Sequence::new()?,
        };
        for (user, (member, audience)) in roster {
            self.auth.revalidate().await.map_err(loss_code)?;
            if self.auth.audience(&audience).await.map_err(loss_code)? {
                view.visible.insert(user);
                let frame = view.sequence.frame(
                    id,
                    Ephemeral::PresenceSnapshot {
                        members: vec![member],
                        complete: false,
                    },
                )?;
                self.send(Outbound::Volatile {
                    frame,
                    topic: Topic::WorkspacePresence,
                    audience,
                    run: None,
                })
                .await?;
            }
        }
        let frame = view.sequence.frame(
            id,
            Ephemeral::PresenceSnapshot {
                members: Vec::new(),
                complete: true,
            },
        )?;
        self.send(Outbound::Control(frame)).await?;
        if let Some(lane) = self.lanes.get_mut(id) {
            lane.presence = Some(view);
        }
        Ok(())
    }

    /// Assign a sequence per lane and stream before dropping ordinary
    /// volatile updates. Presence changes keep roster ordering.
    async fn volatile(&mut self, msg: &Update) -> Result<(), ErrorCode> {
        if msg.workspace != self.scope.id() {
            return Ok(());
        }
        let out = self.out.clone();
        for (id, lane) in self
            .lanes
            .iter_mut()
            .filter(|(_, lane)| lane.topic.matches(&msg.topic))
        {
            self.auth.revalidate().await.map_err(loss_code)?;
            if !self.auth.topic(&lane.topic).await.map_err(loss_code)? {
                continue;
            }
            let eligible = self.auth.audience(&msg.audience).await.map_err(loss_code)?;
            if let Some(view) = &mut lane.presence {
                if msg.revision <= view.revision {
                    continue;
                }
                view.revision = msg.revision;
                let update = match &msg.update {
                    Ephemeral::PresenceUpsert { member } if eligible => {
                        view.visible.insert(member.user_id.clone());
                        msg.update.clone()
                    }
                    Ephemeral::PresenceUpsert { member }
                        if view.visible.remove(&member.user_id) =>
                    {
                        Ephemeral::PresenceRemove {
                            user_id: member.user_id.clone(),
                        }
                    }
                    Ephemeral::PresenceRemove { user_id } if view.visible.remove(user_id) => {
                        msg.update.clone()
                    }
                    _ => continue,
                };
                let removing = matches!(update, Ephemeral::PresenceRemove { .. });
                let frame = view.sequence.frame(id, update)?;
                let outbound = if removing {
                    Outbound::Control(frame)
                } else {
                    Outbound::Volatile {
                        frame,
                        topic: lane.topic.clone(),
                        audience: msg.audience.clone(),
                        run: None,
                    }
                };
                send(&out, outbound).await?;
            } else if let Some(origin) = msg.origin {
                if lane.streams.len() == MAX_VOLATILE_KEYS
                    && !lane.streams.contains_key(&origin.stream)
                {
                    lane.streams.clear();
                }
                if let std::collections::hash_map::Entry::Vacant(slot) =
                    lane.streams.entry(origin.stream)
                {
                    slot.insert(Sequence::new()?);
                }
                let sequence = lane
                    .streams
                    .get_mut(&origin.stream)
                    .ok_or(ErrorCode::Unavailable)?;
                if let Some(previous) = sequence.last_source {
                    if origin.number <= previous {
                        continue;
                    }
                    let gap = origin.number - previous - 1;
                    sequence.last = sequence.last.saturating_add(gap);
                }
                sequence.last_source = Some(origin.number);
                if eligible {
                    let frame = sequence.frame(id, msg.update.clone())?;
                    let run = origin
                        .run
                        .map(|id| id.to_string().parse())
                        .transpose()
                        .map_err(|_| ErrorCode::Unavailable)?;
                    // A preview retains the run permission for every delta.
                    if matches!(lane.topic, Topic::ChatReplyStream { .. }) && run.is_none() {
                        continue;
                    }
                    // This actor is the only sender. Leave a slot for the
                    // next durable frame or control acknowledgement.
                    if self.out.capacity() > 1 {
                        let _ = self.out.try_send(Outbound::Volatile {
                            frame,
                            topic: lane.topic.clone(),
                            audience: msg.audience.clone(),
                            run,
                        });
                    }
                }
                if matches!(
                    msg.update,
                    Ephemeral::StreamEnd
                        | Ephemeral::StreamFailed
                        | Ephemeral::Typing {
                            is_typing: false,
                            ..
                        }
                ) {
                    lane.streams.remove(&origin.stream);
                }
            }
        }
        Ok(())
    }

    /// Report continuity loss to active volatile consumers on the next update.
    /// Presence can be repaired immediately from the live roster.
    async fn lagged(&mut self, gateway: &Gateway) -> Result<(), ErrorCode> {
        let mut snapshots = Vec::new();
        for (id, lane) in &self.lanes {
            if lane.presence.is_some() {
                snapshots.push(id.clone());
            }
        }
        for id in snapshots {
            self.snapshot(gateway, &id).await?;
        }
        Ok(())
    }

    /// Durable matches and acknowledgements have a bounded wait. The terminal
    /// channel allows the overload error to bypass a completely stalled queue.
    async fn send(&self, frame: Outbound) -> Result<(), ErrorCode> {
        send(&self.out, frame).await
    }

    /// Put rejection in order with the rest of the connection's frames.
    async fn control_error(&self, code: ErrorCode, id: Option<Id>) -> Result<(), ErrorCode> {
        self.send(Outbound::Control(error_frame(code, id))).await
    }
}

/// Bound the connection's wait for the next available output slot.
async fn send(out: &mpsc::Sender<Outbound>, frame: Outbound) -> Result<(), ErrorCode> {
    timeout(OUTBOUND_TIMEOUT, out.send(frame))
        .await
        .map_err(|_| ErrorCode::SlowConsumer)?
        .map_err(|_| ErrorCode::Unavailable)
}

fn command_id(input: &Input) -> Option<Id> {
    match input {
        Input::Command(
            ClientFrame::Subscribe {
                subscription_id, ..
            }
            | ClientFrame::Unsubscribe { subscription_id },
        ) => Some(subscription_id.clone()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{Budget, Duration, Ephemeral, Id, Instant, Sequence, ServerFrame};

    /// Commands consume only a finite burst and refill at 20 per second.
    #[test]
    fn command_budget_refills_at_the_protocol_rate() {
        let now = Instant::now();
        let mut budget = Budget {
            slots: 40.0,
            updated: now,
        };
        for _ in 0..40 {
            assert!(budget.accept_at(now));
        }
        assert!(!budget.accept_at(now));
        assert!(budget.accept_at(now + Duration::from_millis(50)));
        assert!(!budget.accept_at(now + Duration::from_millis(50)));
    }

    /// The last positive sequence belongs to the old stream. The next update
    /// starts a new ID at one instead of wrapping to zero.
    #[test]
    fn volatile_sequence_rotates_before_wrapping() {
        let lane = "typing".parse::<Id>().unwrap();
        let mut sequence = Sequence::new().unwrap();
        let prior = sequence.id.clone();
        sequence.last = u32::MAX - 1;
        assert!(
            matches!(sequence.frame(&lane, Ephemeral::StreamEnd).unwrap(),
            ServerFrame::Ephemeral { stream_id, seq, .. } if stream_id == prior && seq.get() == u32::MAX)
        );
        assert!(
            matches!(sequence.frame(&lane, Ephemeral::StreamEnd).unwrap(),
            ServerFrame::Ephemeral { stream_id, seq, .. } if stream_id != prior && seq.get() == 1)
        );
    }
}
