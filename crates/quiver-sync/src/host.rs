//! Runs the sync service while the settings say sync is on.
//!
//! The app calls [`SyncHost::apply`] at start and after the settings change.
//! The host stops the old service and starts a new one when sync is on. Its
//! change counter outlives each service, so the app watches one receiver.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use iroh::{EndpointId, SecretKey};
use quiver_core::{Peer, Store};
use tokio::sync::{Mutex, watch};
use tokio::task::JoinHandle;

use crate::service::{PeerStatus, SyncConfig, SyncService};
use crate::ticket::PairTicket;
use crate::{EndpointKey, KeyringTokens};

/// What the service needs from the keyring.
pub struct Credentials {
    pub key: SecretKey,
    pub token: Option<String>,
}

/// Loads the credentials. It blocks, so the host calls it on a blocking thread.
pub type LoadCredentials = Arc<dyn Fn() -> Result<Credentials, String> + Send + Sync>;

/// How often a running service syncs with every peer, nudges aside.
pub const DEFAULT_EVERY: Duration = Duration::from_secs(30);

#[derive(Clone)]
pub struct SyncHost {
    inner: Arc<Inner>,
}

struct Inner {
    store: Store,
    credentials: LoadCredentials,
    lan: bool,
    every: Duration,
    running: Mutex<Option<Running>>,
    changes: watch::Sender<u64>,
    statuses: watch::Sender<HashMap<String, PeerStatus>>,
}

struct Running {
    service: SyncService,
    forward: JoinHandle<()>,
    forward_statuses: JoinHandle<()>,
}

/// The answer to pairing while no service runs.
const SYNC_OFF: &str = "sync is off";

impl SyncHost {
    /// A host that reads the endpoint key and relay token from the system
    /// keyring and finds peers on the local network too.
    pub fn system(store: Store) -> Self {
        let credentials: LoadCredentials = Arc::new(|| {
            let key = EndpointKey::open()
                .and_then(|key| key.load_or_create())
                .map_err(|e| e.to_string())?;
            let token = KeyringTokens::open()
                .and_then(|tokens| tokens.get())
                .map_err(|e| e.to_string())?;
            Ok(Credentials { key, token })
        });
        Self::new(store, credentials, true, DEFAULT_EVERY)
    }

    pub fn new(store: Store, credentials: LoadCredentials, lan: bool, every: Duration) -> Self {
        Self {
            inner: Arc::new(Inner {
                store,
                credentials,
                lan,
                every,
                running: Mutex::new(None),
                changes: watch::Sender::new(0),
                statuses: watch::Sender::new(HashMap::new()),
            }),
        }
    }

    /// Stops the running service, then starts one if sync is on. Resolves to
    /// the id of the new service, or `None` when sync is off.
    pub async fn apply(&self) -> Result<Option<EndpointId>, String> {
        let mut running = self.inner.running.lock().await;
        if let Some(old) = running.take() {
            old.stop().await;
        }
        let settings = self
            .inner
            .store
            .sync_settings()
            .await
            .map_err(|e| e.to_string())?;
        if !settings.enabled {
            return Ok(None);
        }
        let load = self.inner.credentials.clone();
        let Credentials { key, token } = tokio::task::spawn_blocking(move || load())
            .await
            .map_err(|e| format!("keyring crashed: {e}"))??;
        let config = SyncConfig {
            key,
            relay: settings.relay,
            token,
            lan: self.inner.lan,
            every: self.inner.every,
            name: crate::device_name(),
        };
        let service = SyncService::start(self.inner.store.clone(), config)
            .await
            .map_err(|e| e.to_string())?;
        let id = service.id();
        let forward = tokio::spawn(forward(service.changes(), self.inner.changes.clone()));
        let forward_statuses = tokio::spawn(forward_statuses(
            service.statuses(),
            self.inner.statuses.clone(),
        ));
        *running = Some(Running {
            service,
            forward,
            forward_statuses,
        });
        Ok(Some(id))
    }

    /// Stops the running service, if any.
    pub async fn stop(&self) {
        if let Some(old) = self.inner.running.lock().await.take() {
            old.stop().await;
        }
    }

    /// Asks the running service to sync soon, after a local change. While the
    /// service restarts the nudge is dropped: a new service syncs at start.
    pub fn nudge(&self) {
        if let Ok(running) = self.inner.running.try_lock()
            && let Some(running) = running.as_ref()
        {
            running.service.nudge();
        }
    }

    /// Makes a one-time pairing ticket. Fails while sync is off.
    pub async fn invite(&self) -> Result<PairTicket, String> {
        match self.inner.running.lock().await.as_ref() {
            Some(running) => Ok(running.service.invite()),
            None => Err(SYNC_OFF.into()),
        }
    }

    /// Pairs with the device that made `ticket`. Fails while sync is off.
    pub async fn join(&self, ticket: &PairTicket) -> Result<Peer, String> {
        match self.inner.running.lock().await.as_ref() {
            Some(running) => running
                .service
                .join(ticket)
                .await
                .map_err(|e| e.to_string()),
            None => Err(SYNC_OFF.into()),
        }
    }

    /// How the last sync with each peer went, kept across restarts.
    pub fn statuses(&self) -> watch::Receiver<HashMap<String, PeerStatus>> {
        self.inner.statuses.subscribe()
    }

    /// Counts the sets taken from peers, across restarts of the service.
    pub fn changes(&self) -> watch::Receiver<u64> {
        self.inner.changes.subscribe()
    }
}

impl Running {
    async fn stop(self) {
        self.forward.abort();
        self.forward_statuses.abort();
        self.service.shutdown().await;
    }
}

/// Adds each service's new arrivals to the host's counter.
async fn forward(mut from: watch::Receiver<u64>, to: watch::Sender<u64>) {
    let mut seen = *from.borrow_and_update();
    while from.changed().await.is_ok() {
        let now = *from.borrow_and_update();
        to.send_modify(|count| *count += now - seen);
        seen = now;
    }
}

/// Copies each service's statuses into the host's, so a restart keeps them.
async fn forward_statuses(
    mut from: watch::Receiver<HashMap<String, PeerStatus>>,
    to: watch::Sender<HashMap<String, PeerStatus>>,
) {
    loop {
        let now = from.borrow_and_update().clone();
        to.send_if_modified(|all| {
            let mut changed = false;
            for (id, status) in now {
                if all.get(&id) != Some(&status) {
                    all.insert(id, status);
                    changed = true;
                }
            }
            changed
        });
        if from.changed().await.is_err() {
            return;
        }
    }
}
