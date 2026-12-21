//! Two devices, each with its own store and sync service, over a local relay.

use std::time::Duration;

use iroh::SecretKey;
use quiver_core::{NewTabSet, Peer, Store, TabEntry};
use quiver_sync::{SyncConfig, SyncError, SyncService};
use tokio::time::timeout;
use url::Url;

mod common;

use common::{TOKEN, relay_server};

const WAIT: Duration = Duration::from_secs(20);

struct Device {
    store: Store,
    sync: SyncService,
}

async fn device(relay: &Url) -> Device {
    let store = Store::open_in_memory().await.unwrap();
    let config = SyncConfig {
        key: SecretKey::generate(),
        relay: Some(relay.clone()),
        token: Some(TOKEN.into()),
        lan: false,
        every: Duration::from_secs(3600),
        name: "test".into(),
        queue: None,
    };
    let sync = SyncService::start(store.clone(), config).await.unwrap();
    timeout(WAIT, sync.online()).await.unwrap();
    Device { store, sync }
}

/// Lets `who` sync with `with`. Saved without a relay: our own is the hint.
async fn trust(who: &Device, with: &Device) {
    who.store
        .add_peer(&Peer {
            endpoint_id: with.sync.id().to_string(),
            name: None,
            relay: None,
        })
        .await
        .unwrap();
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

#[tokio::test(flavor = "multi_thread")]
async fn paired_devices_swap_their_sets() {
    let (_relay, url) = relay_server().await;
    let a = device(&url).await;
    let b = device(&url).await;
    trust(&a, &b).await;
    trust(&b, &a).await;
    create(&a.store, "Work").await;
    create(&b.store, "Home").await;
    let mut b_changes = b.sync.changes();

    let report = timeout(WAIT, a.sync.sync_now()).await.unwrap();

    assert_eq!(report.len(), 1);
    let exchanged = report[0].result.as_ref().unwrap();
    assert_eq!((exchanged.sent, exchanged.applied), (1, 1));
    assert_eq!(names(&a.store).await, ["Home", "Work"]);
    assert_eq!(names(&b.store).await, ["Home", "Work"]);
    // b signals once its side of the exchange ends, which can be just after
    // a has read b's answer and returned.
    timeout(WAIT, b_changes.changed())
        .await
        .expect("b is told to reload")
        .unwrap();
    assert_eq!(*a.sync.changes().borrow(), 1);

    a.sync.shutdown().await;
    b.sync.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_device_that_is_not_a_peer_is_refused() {
    let (_relay, url) = relay_server().await;
    let a = device(&url).await;
    let b = device(&url).await;
    trust(&a, &b).await;
    create(&a.store, "Work").await;

    let report = timeout(WAIT, a.sync.sync_now()).await.unwrap();

    let result = &report[0].result;
    assert!(matches!(result, Err(SyncError::Refused)), "{result:?}");
    assert!(names(&b.store).await.is_empty());
    assert_eq!(*b.sync.changes().borrow(), 0);

    a.sync.shutdown().await;
    b.sync.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_nudge_syncs_without_waiting_for_the_timer() {
    let (_relay, url) = relay_server().await;
    let a = device(&url).await;
    let b = device(&url).await;
    trust(&a, &b).await;
    trust(&b, &a).await;
    let mut b_changes = b.sync.changes();

    create(&a.store, "Work").await;
    a.sync.nudge();

    timeout(WAIT, b_changes.changed()).await.unwrap().unwrap();
    assert_eq!(names(&b.store).await, ["Work"]);

    a.sync.shutdown().await;
    b.sync.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn no_peers_means_nothing_to_do() {
    let (_relay, url) = relay_server().await;
    let a = device(&url).await;

    assert!(a.sync.sync_now().await.is_empty());

    a.sync.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sync_counts_as_running_until_it_ends() {
    let (_relay, url) = relay_server().await;
    let a = device(&url).await;
    let b = device(&url).await;
    trust(&a, &b).await;
    trust(&b, &a).await;
    let mut syncing = a.sync.syncing();
    syncing.borrow_and_update();

    timeout(WAIT, a.sync.sync_now()).await.unwrap();

    assert!(syncing.has_changed().unwrap(), "the sync was counted");
    assert_eq!(*syncing.borrow(), 0, "and it is over");

    a.sync.shutdown().await;
    b.sync.shutdown().await;
}
