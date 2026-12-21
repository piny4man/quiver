//! The sync service: an iroh endpoint that runs while sync is on.
//!
//! It accepts the sync protocol only from devices in the peers table, and
//! dials each of them every so often and right after a local change (a nudge).
//! Every set it takes from a peer bumps a change counter, so the app knows to
//! reload.

use std::collections::HashMap;
use std::str::FromStr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, Utc};
use iroh::endpoint::{
    ConnectError, ConnectingError, Connection, ConnectionError, TransportErrorCode, VarInt, presets,
};
use iroh::protocol::{AcceptError, ProtocolHandler, Router};
use iroh::{Endpoint, EndpointAddr, EndpointId, RelayUrl, SecretKey};
use iroh_mdns_address_lookup::MdnsAddressLookup;
use quiver_core::{Peer, Store};
use tokio::sync::{Notify, watch};
use tokio::task::JoinHandle;
use url::Url;

use crate::exchange::{ALPN, ExchangeError, Exchanged, exchange};
use crate::pair::{Invite, PAIR_ALPN, Pairer, join};
use crate::relay::relay_mode;
use crate::ticket::PairTicket;

/// The close code for a device that is not in the peers table, or a ticket
/// that does not match an open invite.
pub(crate) const REFUSED: u32 = 1;
/// The close code after a finished exchange.
pub(crate) const DONE: u32 = 0;
/// The most one peer may take, from dialing to the end of the exchange.
pub(crate) const PEER_TIMEOUT: Duration = Duration::from_secs(30);
/// How long the accepting side waits for the dialer to close.
pub(crate) const CLOSE_TIMEOUT: Duration = Duration::from_secs(5);

/// How the service runs.
pub struct SyncConfig {
    /// This device's identity, from [`crate::EndpointKey`].
    pub key: SecretKey,
    /// The user's relay, also the hint for peers saved without one.
    pub relay: Option<Url>,
    pub token: Option<String>,
    /// Find peers on the local network with mDNS.
    pub lan: bool,
    /// How often to sync with every peer, nudges aside.
    pub every: Duration,
    /// The name other devices show for this one, see [`crate::device_name`].
    pub name: String,
}

/// How the last sync with one peer went.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PeerStatus {
    /// When the last sync with this peer finished.
    pub last_sync: Option<DateTime<Utc>>,
    /// Why the last try failed, if it did. Cleared by the next good sync.
    pub error: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum SyncError {
    #[error("could not start the sync endpoint: {0}")]
    Bind(String),
    #[error("not a device id: {0}")]
    BadPeer(String),
    #[error("could not reach the device: {0}")]
    Connect(String),
    #[error("the device does not know this one; pair again")]
    Refused,
    #[error("the device runs another version of Quiver; update Quiver on both")]
    OtherVersion,
    #[error("the device did not answer in time")]
    Timeout,
    #[error("this ticket has expired or was used already; make a new one")]
    TicketRejected,
    #[error("this ticket is from this device; paste it on the other one")]
    OwnTicket,
    #[error(transparent)]
    Exchange(#[from] ExchangeError),
    #[error(transparent)]
    Store(#[from] quiver_core::Error),
}

impl SyncError {
    /// A short reason for a device's sync status.
    pub fn summary(&self) -> String {
        match self {
            Self::Connect(_) => "offline or out of reach".into(),
            Self::Timeout => "did not answer in time".into(),
            other => other.to_string(),
        }
    }
}

/// One peer's result from [`SyncService::sync_now`].
#[derive(Debug)]
pub struct PeerSync {
    pub endpoint_id: String,
    pub result: Result<Exchanged, SyncError>,
}

pub struct SyncService {
    router: Router,
    shared: Arc<Shared>,
    nudge: Arc<Notify>,
    timer: JoinHandle<()>,
}

/// What both the accepting and the dialing side use.
#[derive(Debug)]
pub(crate) struct Shared {
    pub(crate) store: Store,
    /// The user's relay, as set.
    pub(crate) home: Option<Url>,
    pub(crate) relay: Option<RelayUrl>,
    pub(crate) name: String,
    pub(crate) changes: watch::Sender<u64>,
    pub(crate) statuses: watch::Sender<HashMap<String, PeerStatus>>,
    /// How many syncs with peers run right now, either side.
    pub(crate) syncing: watch::Sender<usize>,
    pub(crate) invites: Mutex<Vec<Invite>>,
}

impl SyncService {
    /// Binds the endpoint and starts accepting and dialing peers.
    pub async fn start(store: Store, config: SyncConfig) -> Result<Self, SyncError> {
        let mut builder = Endpoint::builder(presets::Minimal)
            .secret_key(config.key)
            .relay_mode(relay_mode(config.relay.as_ref(), config.token));
        if config.lan {
            builder = builder.address_lookup(MdnsAddressLookup::builder());
        }
        let endpoint = builder
            .bind()
            .await
            .map_err(|e| SyncError::Bind(e.to_string()))?;

        let shared = Arc::new(Shared {
            store,
            relay: config.relay.clone().map(RelayUrl::from),
            home: config.relay,
            name: config.name,
            changes: watch::Sender::new(0),
            statuses: watch::Sender::new(HashMap::new()),
            syncing: watch::Sender::new(0),
            invites: Mutex::new(Vec::new()),
        });
        let router = Router::builder(endpoint.clone())
            .accept(ALPN, Acceptor(shared.clone()))
            .accept(PAIR_ALPN, Pairer(shared.clone()))
            .spawn();
        let nudge = Arc::new(Notify::new());
        let timer = tokio::spawn(run_timer(
            endpoint,
            shared.clone(),
            nudge.clone(),
            config.every,
        ));
        Ok(Self {
            router,
            shared,
            nudge,
            timer,
        })
    }

    /// This device's id, which peers add to trust it.
    pub fn id(&self) -> EndpointId {
        self.router.endpoint().id()
    }

    /// Waits until the endpoint can be reached through its relay.
    pub async fn online(&self) {
        self.router.endpoint().online().await;
    }

    /// Syncs with every peer now and reports how each went.
    pub async fn sync_now(&self) -> Vec<PeerSync> {
        sync_all(self.router.endpoint(), &self.shared).await
    }

    /// Asks for a sync soon, after a local change.
    pub fn nudge(&self) {
        self.nudge.notify_one();
    }

    /// Counts the sets taken from peers. It changes whenever one arrives.
    pub fn changes(&self) -> watch::Receiver<u64> {
        self.shared.changes.subscribe()
    }

    /// Makes a one-time ticket that lets another device pair with this one
    /// within [`crate::INVITE_TTL`].
    pub fn invite(&self) -> PairTicket {
        self.invite_for(crate::INVITE_TTL)
    }

    /// Makes a one-time ticket that works for `ttl`.
    pub fn invite_for(&self, ttl: Duration) -> PairTicket {
        PairTicket {
            id: self.id(),
            relay: self.shared.home.clone(),
            secret: self.shared.open_invite(ttl),
        }
    }

    /// Pairs with the device that made `ticket`: both add each other, then sync.
    pub async fn join(&self, ticket: &PairTicket) -> Result<Peer, SyncError> {
        if ticket.id == self.id() {
            return Err(SyncError::OwnTicket);
        }
        let peer = tokio::time::timeout(
            PEER_TIMEOUT,
            join(self.router.endpoint(), &self.shared, ticket),
        )
        .await
        .unwrap_or(Err(SyncError::Timeout))?;
        self.nudge();
        Ok(peer)
    }

    /// How the last sync with each peer went, by endpoint id.
    pub fn statuses(&self) -> watch::Receiver<HashMap<String, PeerStatus>> {
        self.shared.statuses.subscribe()
    }

    /// How many syncs with peers run right now, dialed or answered.
    pub fn syncing(&self) -> watch::Receiver<usize> {
        self.shared.syncing.subscribe()
    }

    /// Stops accepting and dialing and closes the endpoint.
    pub async fn shutdown(self) {
        self.timer.abort();
        // An error here only means a protocol task panicked; we are done anyway.
        let _ = self.router.shutdown().await;
    }
}

/// Syncs at start, then every `every` and after each nudge.
async fn run_timer(endpoint: Endpoint, shared: Arc<Shared>, nudge: Arc<Notify>, every: Duration) {
    loop {
        sync_all(&endpoint, &shared).await;
        tokio::select! {
            _ = tokio::time::sleep(every) => {}
            _ = nudge.notified() => {}
        }
    }
}

async fn sync_all(endpoint: &Endpoint, shared: &Shared) -> Vec<PeerSync> {
    let peers = match shared.store.peers().await {
        Ok(peers) => peers,
        Err(e) => {
            return vec![PeerSync {
                endpoint_id: String::new(),
                result: Err(e.into()),
            }];
        }
    };
    let mut report = Vec::with_capacity(peers.len());
    for peer in peers {
        let _running = shared.running();
        let result = tokio::time::timeout(PEER_TIMEOUT, dial(endpoint, shared, &peer))
            .await
            .unwrap_or(Err(SyncError::Timeout));
        shared.synced(&peer.endpoint_id, result.as_ref().map(|_| ()));
        report.push(PeerSync {
            endpoint_id: peer.endpoint_id,
            result,
        });
    }
    report
}

async fn dial(endpoint: &Endpoint, shared: &Shared, peer: &Peer) -> Result<Exchanged, SyncError> {
    let id = EndpointId::from_str(&peer.endpoint_id)
        .map_err(|_| SyncError::BadPeer(peer.endpoint_id.clone()))?;
    let mut addr = EndpointAddr::new(id);
    if let Some(relay) = peer
        .relay
        .clone()
        .map(RelayUrl::from)
        .or(shared.relay.clone())
    {
        addr = addr.with_relay_url(relay);
    }
    let conn = endpoint.connect(addr, ALPN).await.map_err(|e| {
        if other_version(&e) {
            SyncError::OtherVersion
        } else {
            SyncError::Connect(e.to_string())
        }
    })?;
    let result = async {
        let (send, recv) = conn.open_bi().await.map_err(std::io::Error::from)?;
        exchange(&shared.store, recv, send).await
    }
    .await;
    match result {
        Ok(exchanged) => {
            // We read the peer's end, which it sends after merging: it is done.
            conn.close(VarInt::from_u32(DONE), b"done");
            shared.record(exchanged);
            Ok(exchanged)
        }
        Err(e) => {
            if let ExchangeError::Unconfirmed(done) = e {
                // The store changed even though the peer did not confirm.
                shared.record(done);
            }
            Err(refusal(&conn).unwrap_or(e.into()))
        }
    }
}

/// The TLS alert a device sends when it speaks none of the offered protocols.
const NO_APPLICATION_PROTOCOL: u8 = 120;

/// Whether the device refused the connection because it speaks another
/// version of the sync protocol.
fn other_version(error: &ConnectError) -> bool {
    let closed = match error {
        ConnectError::Connection { source, .. }
        | ConnectError::Connecting {
            source: ConnectingError::ConnectionError { source, .. },
            ..
        } => source,
        _ => return false,
    };
    matches!(
        closed,
        ConnectionError::ConnectionClosed(close)
            if close.error_code == TransportErrorCode::crypto(NO_APPLICATION_PROTOCOL)
    )
}

/// Whether the peer closed the connection because the exchange was done.
fn closed_done(conn: &Connection) -> bool {
    matches!(
        conn.close_reason(),
        Some(ConnectionError::ApplicationClosed(close)) if close.error_code == VarInt::from_u32(DONE)
    )
}

/// `Refused` when the peer closed the connection because it does not know us.
pub(crate) fn refusal(conn: &Connection) -> Option<SyncError> {
    match conn.close_reason()? {
        ConnectionError::ApplicationClosed(close)
            if close.error_code == VarInt::from_u32(REFUSED) =>
        {
            Some(SyncError::Refused)
        }
        _ => None,
    }
}

impl Shared {
    /// Notes how a sync with `id` went.
    pub(crate) fn synced(&self, id: &str, result: Result<(), &SyncError>) {
        self.statuses.send_modify(|all| {
            let status = all.entry(id.to_owned()).or_default();
            match result {
                Ok(()) => {
                    status.last_sync = Some(Utc::now());
                    status.error = None;
                }
                Err(e) => status.error = Some(e.summary()),
            }
        });
    }

    /// Lists a new peer that has not synced yet.
    pub(crate) fn paired(&self, id: &str) {
        self.statuses.send_modify(|all| {
            all.entry(id.to_owned()).or_default();
        });
    }

    /// Counts a sync as running until the guard drops, however it ends.
    fn running(&self) -> Running<'_> {
        self.syncing.send_modify(|count| *count += 1);
        Running(&self.syncing)
    }

    fn record(&self, exchanged: Exchanged) {
        if exchanged.applied > 0 {
            self.changes
                .send_modify(|count| *count += exchanged.applied as u64);
        }
    }
}

/// One sync counted in [`Shared::syncing`].
struct Running<'a>(&'a watch::Sender<usize>);

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.0.send_modify(|count| *count -= 1);
    }
}

/// Answers peers that dial us.
#[derive(Debug, Clone)]
struct Acceptor(Arc<Shared>);

impl ProtocolHandler for Acceptor {
    async fn accept(&self, conn: Connection) -> Result<(), AcceptError> {
        let shared = &self.0;
        let remote = conn.remote_id().to_string();
        let known = shared
            .store
            .peers()
            .await
            .map_err(AcceptError::from_err)?
            .iter()
            .any(|peer| peer.endpoint_id == remote);
        if !known {
            conn.close(VarInt::from_u32(REFUSED), b"unknown device");
            return Ok(());
        }
        let (send, recv) = conn.accept_bi().await.map_err(AcceptError::from_err)?;
        let running = shared.running();
        let exchanged = match exchange(&shared.store, recv, send).await {
            Ok(done) => done,
            // The dialer closes once it has read our end, and that close can
            // arrive before the end of its own stream.
            Err(ExchangeError::Unconfirmed(done)) if closed_done(&conn) => done,
            Err(e) => {
                if let ExchangeError::Unconfirmed(done) = e {
                    shared.record(done);
                }
                return Err(AcceptError::from_err(e));
            }
        };
        shared.record(exchanged);
        shared.synced(&remote, Ok(()));
        drop(running);
        // The dialer closes once it has read our end; dropping first could cut it off.
        let _ = tokio::time::timeout(CLOSE_TIMEOUT, conn.closed()).await;
        Ok(())
    }
}
