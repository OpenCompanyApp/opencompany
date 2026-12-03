//! Optional private peer transport for volatile signals between Avok processes.
//! The operator configures a distinct installation peer key and exact internal
//! destinations. No request-derived URL or credential reaches the HTTP client.

use std::{
    collections::HashMap,
    sync::{Mutex, OnceLock},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use laravel::{
    config::{Env, app::App},
    crypt::{Cipher, Encrypter},
    str::Uuid,
};
use opencompany_stream::{Ephemeral, Topic};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;
use url::{Host, Url};

use super::{
    EventAudience,
    ephemeral::{EphemeralBus, OriginSequence, PresenceChange},
};
use crate::models::workspace_scope::WorkspaceScope;

const PURPOSE: &str = "opencompany-realtime-peer/v1";
const QUEUE: usize = 32;
const MAX_NONCES: usize = 4096;
const MAX_PEERS: usize = 16;
const MAX_AGE: u64 = 20;
const MAX_SKEW: u64 = 5;
pub(crate) const MAX_PEER_BODY: usize = 112 * 1024;
pub(crate) const PEER_PATH: &str = "/_internal/realtime/forward";

/// A scoped signal from an app process. The receiving peer subjects it to the
/// same bounds and topic/kind checks before serving any subscriber.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum Signal {
    Update {
        topic: Topic,
        origin: OriginSequence,
        audience: EventAudience,
        update: Ephemeral,
    },
    Presence {
        change: PresenceChange,
    },
}

#[derive(Deserialize, Serialize)]
struct Packet {
    purpose: String,
    issued_at: u64,
    nonce: Uuid,
    workspace: Uuid,
    signal: Signal,
}

/// Validated optional peer settings. The encrypter never appears in logs.
pub(crate) struct Peer {
    encrypter: Encrypter,
    client: reqwest::Client,
    endpoints: Vec<Url>,
    sender: OnceLock<mpsc::Sender<String>>,
    seen: Mutex<HashMap<Uuid, u64>>,
}

impl Peer {
    /// A process with a shared key may receive without configuring destinations.
    pub(crate) fn from_env(env: &Env) -> Result<Option<Self>, Box<dyn std::error::Error>> {
        let peers = env.get::<String>("REALTIME_PEERS").unwrap_or_default();
        let endpoints = peers
            .split(',')
            .map(str::trim)
            .filter(|site| !site.is_empty())
            .map(peer_url)
            .collect::<Result<Vec<_>, _>>()?;
        if endpoints.len() > MAX_PEERS {
            return Err("REALTIME_PEERS has too many destinations.".into());
        }
        let Some(key) = env.get::<String>("REALTIME_PEER_KEY") else {
            if endpoints.is_empty() {
                return Ok(None);
            }
            return Err("REALTIME_PEERS requires REALTIME_PEER_KEY.".into());
        };
        let encrypter = Encrypter::from_config(&App {
            key: Some(key),
            cipher: Cipher::Aes256Gcm,
            ..App::default()
        })
        .map_err(|_| "REALTIME_PEER_KEY must be a valid AES-256 key.")?;
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(2))
            .build()?;
        Ok(Some(Self {
            encrypter,
            client,
            endpoints,
            sender: OnceLock::new(),
            seen: Mutex::new(HashMap::new()),
        }))
    }

    /// Enqueue best-effort delivery locally. A full queue or down peer loses
    /// volatile signals. No peer can delay app writes or the durable scanner.
    pub(crate) fn forward(&self, scope: &WorkspaceScope, signal: Signal) {
        if self.endpoints.is_empty() || tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        let Some(issued_at) = unix_seconds() else {
            return;
        };
        let Ok(permit) = self.sender().try_reserve() else {
            return;
        };
        let packet = Packet {
            purpose: PURPOSE.into(),
            issued_at,
            nonce: Uuid::new_v4(),
            workspace: scope.id(),
            signal,
        };
        if let Ok(body) = self.encrypter.encrypt(packet)
            && body.len() <= MAX_PEER_BODY
        {
            permit.send(body);
        }
    }

    /// One bounded FIFO serves all destinations and preserves per-sender order.
    fn sender(&self) -> &mpsc::Sender<String> {
        self.sender.get_or_init(|| {
            let client = self.client.clone();
            let endpoints = self.endpoints.clone();
            let (tx, mut rx) = mpsc::channel::<String>(QUEUE);
            tokio::spawn(async move {
                while let Some(body) = rx.recv().await {
                    let jobs = endpoints.iter().map(|endpoint| {
                        let request = client
                            .post(endpoint.clone())
                            .header("content-type", "application/octet-stream")
                            .body(body.clone());
                        async move {
                            let _ = request.send().await;
                        }
                    });
                    futures_util::future::join_all(jobs).await;
                }
            });
            tx
        })
    }

    /// Validate authenticity, freshness and nonce before joining the app bus.
    pub(crate) fn accept(&self, bus: &EphemeralBus, body: &str) -> bool {
        if body.len() > MAX_PEER_BODY {
            return false;
        }
        let Some(now) = unix_seconds() else {
            return false;
        };
        let Ok(packet) = self.encrypter.decrypt::<Packet>(body) else {
            return false;
        };
        if packet.purpose != PURPOSE
            || packet.issued_at > now.saturating_add(MAX_SKEW)
            || now.saturating_sub(packet.issued_at) > MAX_AGE
        {
            return false;
        }
        let Ok(mut seen) = self.seen.lock() else {
            return false;
        };
        seen.retain(|_, expiry| *expiry >= now);
        if seen.len() >= MAX_NONCES || seen.contains_key(&packet.nonce) {
            return false;
        }
        seen.insert(packet.nonce, packet.issued_at.saturating_add(MAX_AGE));
        // Release replay bookkeeping before taking any bus locks.
        drop(seen);
        let scope = WorkspaceScope::new(packet.workspace);
        match packet.signal {
            Signal::Update {
                topic,
                origin,
                audience,
                update,
            } => bus.publish_forwarded(&scope, topic, audience, update, origin),
            Signal::Presence { change } => bus.presence(&scope, change),
        }
        .is_ok()
    }
}

/// Accept exact HTTPS origins and loopback HTTP for single-machine sidecars.
fn peer_url(value: &str) -> Result<Url, &'static str> {
    let invalid = "REALTIME_PEERS must contain HTTPS origins or loopback HTTP origins.";
    let mut url = Url::parse(value).map_err(|_| invalid)?;
    let loopback = match url.host() {
        Some(Host::Ipv4(address)) => address.is_loopback(),
        Some(Host::Ipv6(address)) => address.is_loopback(),
        _ => false,
    };
    if (url.scheme() != "https" && !(url.scheme() == "http" && loopback))
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path() != "/"
    {
        return Err(invalid);
    }
    url.set_path(PEER_PATH);
    Ok(url)
}

fn unix_seconds() -> Option<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|time| time.as_secs())
}

#[cfg(test)]
mod tests {
    use super::{
        App, Cipher, Encrypter, Ephemeral, EphemeralBus, EventAudience, HashMap, MAX_AGE, Mutex,
        OnceLock, PURPOSE, Packet, Peer, Signal, Topic, Uuid, unix_seconds,
    };
    use crate::domains::events::ephemeral::OriginSequence;
    use opencompany_stream::Id;

    /// A valid relay is volatile, scoped, and one-use in its freshness window.
    #[test]
    fn rejects_replayed_and_expired_peer_packets() {
        let encrypter = Encrypter::from_config(&App {
            key: Some(Encrypter::generate_key(Cipher::Aes256Gcm)),
            cipher: Cipher::Aes256Gcm,
            ..App::default()
        })
        .unwrap();
        let peer = Peer {
            encrypter,
            client: reqwest::Client::new(),
            endpoints: Vec::new(),
            sender: OnceLock::new(),
            seen: Mutex::new(HashMap::new()),
        };
        let bus = EphemeralBus::default();
        let mut published = bus.subscribe();
        let workspace = Uuid::new_v4();
        let channel: Id = "private".parse().unwrap();
        let member: Id = "member".parse().unwrap();
        let now = unix_seconds().unwrap();
        let packet = |issued_at| {
            peer.encrypter
                .encrypt(Packet {
                    purpose: PURPOSE.into(),
                    issued_at,
                    nonce: Uuid::new_v4(),
                    workspace,
                    signal: Signal::Update {
                        topic: Topic::ChatTyping {
                            channel_id: channel.clone(),
                        },
                        origin: OriginSequence {
                            stream: Uuid::new_v4(),
                            number: 7,
                            run: None,
                        },
                        audience: EventAudience::Channel {
                            channel_id: channel.clone(),
                        },
                        update: Ephemeral::Typing {
                            user_id: member.clone(),
                            user_name: "Member".into(),
                            is_typing: true,
                        },
                    },
                })
                .unwrap()
        };
        let valid = packet(now);
        assert!(peer.accept(&bus, &valid));
        let update = published.try_recv().unwrap();
        assert_eq!(update.workspace, workspace);
        assert_eq!(update.origin.unwrap().number, 7);
        assert!(!peer.accept(&bus, &valid));
        assert!(!peer.accept(&bus, &packet(now - MAX_AGE - 1)));
        assert!(!peer.accept(&bus, "invalid-message"));
        assert!(published.try_recv().is_err());
    }
}
