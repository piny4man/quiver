//! The sync service: an iroh endpoint that runs while sync is on.
//!
//! It accepts the sync protocol only from devices in the peers table, and
//! dials each of them every so often and right after a local change (a nudge).
//! Every set it takes from a peer bumps a change counter, so the app knows to
//! reload.

use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use iroh::endpoint::{Connection, ConnectionError, VarInt, presets};
use iroh::protocol::{AcceptError, ProtocolHandler, Router};
use iroh::{Endpoint, EndpointAddr, EndpointId, RelayUrl, SecretKey};
use iroh_mdns_address_lookup::MdnsAddressLookup;
use quiver_core::{Peer, Store};
use tokio::sync::{Notify, watch};
use tokio::task::JoinHandle;
use url::Url;

use crate::exchange::{ALPN, ExchangeError, Exchanged, exchange};
use crate::relay::relay_mode;

/// The close code for a device that is not in the peers table.
const REFUSED: u32 = 1;
/// The close code after a finished exchange.
const DONE: u32 = 0;
/// The most one peer may take, from dialing to the end of the exchange.
const PEER_TIMEOUT: Duration = Duration::from_secs(30);
/// How long the accepting side waits for the dialer to close.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(5);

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
}

#[derive(Debug, thiserror::Error)]
pub enum SyncError {
    #[error("could not start the sync endpoint: {0}")]
    Bind(String),
    #[error("not a device id: {0}")]
    BadPeer(String),
    #[error("could not reach the device: {0}")]
    Connect(String),
    #[error("the device does not know this one")]
    Refused,
    #[error("the device did not answer in time")]
    Timeout,
    #[error(transparent)]
    Exchange(#[from] ExchangeError),
    #[error(transparent)]
    Store(#[from] quiver_core::Error),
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
struct Shared {
    store: Store,
    relay: Option<RelayUrl>,
    changes: watch::Sender<u64>,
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
            relay: config.relay.map(RelayUrl::from),
            changes: watch::Sender::new(0),
        });
        let router = Router::builder(endpoint.clone())
            .accept(ALPN, Acceptor(shared.clone()))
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
        let result = tokio::time::timeout(PEER_TIMEOUT, dial(endpoint, shared, &peer))
            .await
            .unwrap_or(Err(SyncError::Timeout));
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
    let conn = endpoint
        .connect(addr, ALPN)
        .await
        .map_err(|e| SyncError::Connect(e.to_string()))?;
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
        Err(e) => Err(refusal(&conn).unwrap_or(e.into())),
    }
}

/// `Refused` when the peer closed the connection because it does not know us.
fn refusal(conn: &Connection) -> Option<SyncError> {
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
    fn record(&self, exchanged: Exchanged) {
        if exchanged.applied > 0 {
            self.changes
                .send_modify(|count| *count += exchanged.applied as u64);
        }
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
        let exchanged = exchange(&shared.store, recv, send)
            .await
            .map_err(AcceptError::from_err)?;
        shared.record(exchanged);
        // The dialer closes once it has read our end; dropping first could cut it off.
        let _ = tokio::time::timeout(CLOSE_TIMEOUT, conn.closed()).await;
        Ok(())
    }
}
