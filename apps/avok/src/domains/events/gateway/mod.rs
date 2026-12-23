//! Connection registry, committed scans and the common WS/SSE state machine.

mod connection;

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, OnceLock},
};

use laravel::{context::Context, str::Uuid};
use opencompany_stream::{
    ClientFrame, Ephemeral, ErrorCode, Id, RecoveryAction, ServerFrame, Topic,
};
use tokio::{
    sync::{mpsc, watch},
    task::AbortHandle,
};
use url::Url;

use super::{
    EventAudience,
    ephemeral::{EphemeralBus, EphemeralError, PresenceChange},
    peer::{Peer, Signal},
    replay::{AccessLoss, ReplayError, StreamAuthorization},
};
use crate::models::workspace_scope::{WorkspaceScope, event_store};

pub(crate) use connection::Session;

/// The process-local realtime service. Credentials remain in the identity
/// adapter. The listener only invalidates a coalescing change signal.
#[derive(Clone)]
pub struct Gateway(Arc<Inner>);

struct Inner {
    database: Url,
    listener: OnceLock<AbortHandle>,
    wake: watch::Sender<()>,
    controls: Mutex<HashMap<(Uuid, Id), Control>>,
    bus: EphemeralBus,
    peer: Option<Peer>,
    publish_lock: Mutex<()>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        if let Some(listener) = self.listener.get() {
            listener.abort();
        }
    }
}

/// Accepted commands from already authenticated transports.
pub(crate) enum Input {
    Command(ClientFrame),
    Invalid(ErrorCode),
}

struct Control {
    auth: Arc<dyn StreamAuthorization>,
    tx: mpsc::Sender<Input>,
}

/// POST acceptance is separate from semantic response frames.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ControlError {
    Missing,
    Full,
}

impl Gateway {
    /// Construct the app singleton before opening connections. The listener
    /// starts with the first connection and lives for the process.
    pub(crate) fn new(database: Url, peer: Option<Peer>) -> Self {
        Self(Arc::new(Inner {
            database,
            listener: OnceLock::new(),
            wake: watch::channel(()).0,
            controls: Mutex::new(HashMap::new()),
            bus: EphemeralBus::default(),
            peer,
            publish_lock: Mutex::new(()),
        }))
    }

    /// Publish a bounded typing, reply or computer update without persistence.
    pub fn publish(
        &self,
        scope: &WorkspaceScope,
        topic: Topic,
        producer_key: Id,
        audience: EventAudience,
        update: Ephemeral,
    ) -> Result<(), EphemeralError> {
        if let Some(peer) = &self.0.peer {
            let _guard = self
                .0
                .publish_lock
                .lock()
                .map_err(|_| EphemeralError::Unavailable)?;
            let origin = self.0.bus.publish(
                scope,
                topic.clone(),
                producer_key,
                audience.clone(),
                update.clone(),
            )?;
            peer.forward(
                scope,
                Signal::Update {
                    topic,
                    origin,
                    audience,
                    update,
                },
            );
            Ok(())
        } else {
            self.0
                .bus
                .publish(scope, topic, producer_key, audience, update)
                .map(|_| ())
        }
    }

    /// Update the current presence view and queue its volatile change atomically.
    pub fn presence(
        &self,
        scope: &WorkspaceScope,
        change: PresenceChange,
    ) -> Result<(), EphemeralError> {
        if let Some(peer) = &self.0.peer {
            let _guard = self
                .0
                .publish_lock
                .lock()
                .map_err(|_| EphemeralError::Unavailable)?;
            self.0.bus.presence(scope, change.clone())?;
            peer.forward(scope, Signal::Presence { change });
            Ok(())
        } else {
            self.0.bus.presence(scope, change)
        }
    }

    /// Admit a freshly authenticated peer message without forwarding it again.
    pub(crate) fn receive_peer(&self, body: &str) -> bool {
        self.0
            .peer
            .as_ref()
            .is_some_and(|peer| peer.accept(&self.0.bus, body))
    }

    /// Open an authorized session. SSE control entries last as long as their
    /// session actor and bind to the exact opening credentials.
    pub(crate) fn connect(
        &self,
        scope: WorkspaceScope,
        auth: Arc<dyn StreamAuthorization>,
        sse: bool,
    ) -> laravel::Result<Session> {
        let context = Context::current()
            .ok_or_else(|| laravel::Error::msg("Missing stream request context."))?;
        self.0.listener.get_or_init(|| {
            tokio::spawn(event_store::listen(
                self.0.database.clone(),
                self.0.wake.clone(),
            ))
            .abort_handle()
        });
        connection::start(self.clone(), scope, auth, sse, context)
    }

    /// Look up the exact connection without leaking another credential's
    /// existence. Enqueue order is the order in which POST acceptance occurs.
    pub(crate) fn command(
        &self,
        scope: WorkspaceScope,
        id: &Id,
        auth: &dyn StreamAuthorization,
        frame: Input,
    ) -> Result<(), ControlError> {
        let controls = self.0.controls.lock().map_err(|_| ControlError::Missing)?;
        let control = controls
            .get(&(scope.id(), id.clone()))
            .ok_or(ControlError::Missing)?;
        if !control.auth.same_credential(auth) {
            return Err(ControlError::Missing);
        }
        control.tx.try_send(frame).map_err(|error| {
            if matches!(error, mpsc::error::TrySendError::Full(_)) {
                ControlError::Full
            } else {
                ControlError::Missing
            }
        })
    }
}

/// UUID IDs have the v1 grammar. Propagate conversion failure without panicking.
fn new_id() -> laravel::Result<Id> {
    Uuid::new_v4()
        .to_string()
        .parse()
        .map_err(|_| laravel::Error::msg("Failed to make a stream ID."))
}

/// Stable public recovery actions for all transports.
pub(crate) fn error_frame(code: ErrorCode, subscription_id: Option<Id>) -> ServerFrame {
    let (message, action) = match code {
        ErrorCode::UnsupportedVersion => {
            ("Unsupported stream version.", RecoveryAction::UpgradeClient)
        }
        ErrorCode::InvalidFrame => ("Invalid stream command.", RecoveryAction::None),
        ErrorCode::FrameTooLarge => ("Stream frame is too large.", RecoveryAction::None),
        ErrorCode::Unauthorized => (
            "Stream credentials expired.",
            RecoveryAction::RefreshCredentials,
        ),
        ErrorCode::Forbidden => ("Stream access denied.", RecoveryAction::None),
        ErrorCode::InvalidCursor => ("Invalid stream cursor.", RecoveryAction::Resnapshot),
        ErrorCode::CursorExpired => ("Stream cursor has expired.", RecoveryAction::Resnapshot),
        ErrorCode::DuplicateSubscription => {
            ("Subscription ID is already in use.", RecoveryAction::None)
        }
        ErrorCode::UnknownSubscription => ("Unknown subscription.", RecoveryAction::None),
        ErrorCode::SubscriptionLimit => ("Subscription limit reached.", RecoveryAction::None),
        ErrorCode::RateLimited => ("Stream command limit reached.", RecoveryAction::None),
        ErrorCode::SlowConsumer => ("Stream delivery stalled.", RecoveryAction::Reconnect),
        ErrorCode::Gap => (
            "Stream delivery is discontinuous.",
            RecoveryAction::Reconnect,
        ),
        ErrorCode::HeartbeatTimeout => ("Stream heartbeat timed out.", RecoveryAction::Reconnect),
        ErrorCode::Unavailable => (
            "Stream service is temporarily unavailable.",
            RecoveryAction::Reconnect,
        ),
    };
    ServerFrame::Error {
        subscription_id,
        code,
        message: message.into(),
        action,
    }
}

/// Map workspace/credential loss to a terminal stream error.
fn loss_code(loss: AccessLoss) -> ErrorCode {
    match loss {
        AccessLoss::Unauthenticated => ErrorCode::Unauthorized,
        AccessLoss::Forbidden => ErrorCode::Forbidden,
        AccessLoss::Unavailable => ErrorCode::Unavailable,
    }
}

/// Translate cursor/fence failures into lane-scoped or terminal stream errors.
fn replay_code(error: ReplayError) -> ErrorCode {
    match error {
        ReplayError::InvalidCursor => ErrorCode::InvalidCursor,
        ReplayError::CursorExpired => ErrorCode::CursorExpired,
        ReplayError::Forbidden => ErrorCode::Forbidden,
        ReplayError::Access(loss) => loss_code(loss),
        ReplayError::Unavailable => ErrorCode::Unavailable,
    }
}
