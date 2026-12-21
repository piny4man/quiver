//! The sync service with a change queue: devices that are never on together.
//!
//! Each test runs the real queue server in process. Endpoints have no relay, so
//! devices can only meet through the queue.

use std::time::Duration;

use iroh::SecretKey;
use quiver_core::{NewTabSet, Peer, Store, TabEntry};
use quiver_queue::{Config, Queue};
use quiver_sync::{QueueStatus, SyncConfig, SyncService};
use tokio::time::timeout;
use url::Url;

const TOKEN: &str = "queue-token";
const WAIT: Duration = Duration::from_secs(20);

async fn queue_server() -> Url {
    let queue = Queue::open_in_memory(Config {
        token: TOKEN.into(),
        max_age: Duration::from_secs(90 * 24 * 60 * 60),
    })
    .await
    .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    let router = queue.router();
    tokio::spawn(async move { axum::serve(listener, router).await });
    url
}

/// A device that is not running: its store and its key.
struct Device {
    store: Store,
    key: SecretKey,
}

impl Device {
    async fn new() -> Self {
        Self {
            store: Store::open_in_memory().await.unwrap(),
            key: SecretKey::generate(),
        }
    }

    fn id(&self) -> String {
        self.key.public().to_string()
    }

    async fn trust(&self, other: &Device) {
        self.store
            .add_peer(&Peer {
                endpoint_id: other.id(),
                name: None,
                relay: None,
            })
            .await
            .unwrap();
    }

    async fn start(&self, queue: Option<&Url>) -> SyncService {
        let config = SyncConfig {
            key: self.key.clone(),
            relay: None,
            token: Some(TOKEN.into()),
            lan: false,
            every: Duration::from_secs(3600),
            name: "test".into(),
            queue: queue.cloned(),
        };
        SyncService::start(self.store.clone(), config)
            .await
            .unwrap()
    }
}

async fn pair() -> (Device, Device) {
    let a = Device::new().await;
    let b = Device::new().await;
    a.trust(&b).await;
    b.trust(&a).await;
    (a, b)
}

async fn create(store: &Store, name: &str) {
    store
        .create(NewTabSet {
            name: name.into(),
            tabs: vec![TabEntry::new(Url::parse("https://example.com/").unwrap())],
            ..Default::default()
        })
        .await
        .unwrap();
}

async fn names(store: &Store) -> Vec<String> {
    let mut names: Vec<_> = store
        .list()
        .await
        .unwrap()
        .into_iter()
        .map(|s| s.name)
        .collect();
    names.sort();
    names
}

/// Waits until the queue status matches `done`.
async fn status_until(sync: &SyncService, done: impl Fn(&QueueStatus) -> bool) -> QueueStatus {
    let mut status = sync.queue_status();
    let found = timeout(WAIT, status.wait_for(|s| s.as_ref().is_some_and(&done)))
        .await
        .expect("queue status never matched")
        .unwrap();
    found.clone().unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn an_edit_reaches_a_device_that_starts_after_the_first_one_closed() {
    let url = queue_server().await;
    let (a, b) = pair().await;

    let sync_a = a.start(Some(&url)).await;
    // The round at start, with nothing to send yet.
    status_until(&sync_a, |s| s.last_sync.is_some()).await;
    create(&a.store, "Work").await;
    let sent = sync_a.sync_queue_now().await.unwrap().unwrap();
    assert_eq!(sent.uploaded, 1);
    sync_a.shutdown().await;

    let sync_b = b.start(Some(&url)).await;
    let mut changes = sync_b.changes();
    timeout(WAIT, changes.wait_for(|n| *n > 0))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(names(&b.store).await, ["Work"]);
    sync_b.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_nudge_uploads_a_local_change() {
    let url = queue_server().await;
    let (a, b) = pair().await;

    let sync_a = a.start(Some(&url)).await;
    let first = status_until(&sync_a, |s| s.last_sync.is_some()).await;
    create(&a.store, "Work").await;
    sync_a.nudge();
    status_until(&sync_a, |s| s.last_sync > first.last_sync).await;
    sync_a.shutdown().await;

    let sync_b = b.start(Some(&url)).await;
    let mut changes = sync_b.changes();
    timeout(WAIT, changes.wait_for(|n| *n > 0))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(names(&b.store).await, ["Work"]);
    sync_b.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_status_shows_the_last_round_with_the_queue() {
    let url = queue_server().await;
    let (a, _b) = pair().await;
    let sync = a.start(Some(&url)).await;

    let status = status_until(&sync, |s| s.last_sync.is_some()).await;
    assert_eq!(status.error, None);
    sync.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unreachable_queue_shows_an_error() {
    // A port nothing listens on.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    drop(listener);
    let (a, _b) = pair().await;
    let sync = a.start(Some(&url)).await;

    let status = status_until(&sync, |s| s.error.is_some()).await;
    assert_eq!(status.error.as_deref(), Some("offline or out of reach"));
    assert_eq!(status.last_sync, None);
    assert!(sync.sync_queue_now().await.unwrap().is_err());
    sync.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wrong_token_shows_an_error() {
    let url = queue_server().await;
    let (a, _b) = pair().await;
    let config = SyncConfig {
        key: a.key.clone(),
        relay: None,
        token: Some("wrong".into()),
        lan: false,
        every: Duration::from_secs(3600),
        name: "test".into(),
        queue: Some(url),
    };
    let sync = SyncService::start(a.store.clone(), config).await.unwrap();

    let status = status_until(&sync, |s| s.error.is_some()).await;
    assert_eq!(status.error.as_deref(), Some("the queue refused the token"));
    sync.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_queue_there_is_no_queue_status() {
    let (a, _b) = pair().await;
    let sync = a.start(None).await;

    assert!(sync.sync_queue_now().await.is_none());
    assert_eq!(*sync.queue_status().borrow(), None);
    sync.shutdown().await;
}
