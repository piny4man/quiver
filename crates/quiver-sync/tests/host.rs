//! The host runs the sync service only while the settings say sync is on.

use std::sync::Arc;
use std::time::Duration;

use iroh::{EndpointId, SecretKey};
use quiver_core::{NewTabSet, Peer, Store, SyncSettings};
use quiver_queue::{Config, Queue};
use quiver_sync::{Credentials, LoadCredentials, SyncActivity, SyncHost};
use tokio::time::timeout;
use url::Url;

mod common;

use common::{TOKEN, relay_server};

const WAIT: Duration = Duration::from_secs(20);

struct Device {
    store: Store,
    host: SyncHost,
    id: EndpointId,
}

async fn device() -> Device {
    let store = Store::open_in_memory().await.unwrap();
    let key = SecretKey::generate();
    let id = key.public();
    let credentials: LoadCredentials = Arc::new(move || {
        Ok(Credentials {
            key: key.clone(),
            token: Some(TOKEN.into()),
        })
    });
    let host = SyncHost::new(store.clone(), credentials, false, Duration::from_secs(3600));
    Device { store, host, id }
}

async fn turn_on(device: &Device, relay: &Url) {
    device
        .store
        .set_sync_settings(&SyncSettings {
            enabled: true,
            relay: Some(relay.clone()),
            queue: None,
        })
        .await
        .unwrap();
}

async fn trust(who: &Device, with: &Device) {
    who.store
        .add_peer(&Peer {
            endpoint_id: with.id.to_string(),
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
            ..Default::default()
        })
        .await
        .unwrap();
}

async fn names(store: &Store) -> Vec<String> {
    store
        .list()
        .await
        .unwrap()
        .into_iter()
        .map(|s| s.name)
        .collect()
}

/// Waits until the device has taken a set from a peer.
async fn a_change(changes: &mut tokio::sync::watch::Receiver<u64>) {
    timeout(WAIT, changes.changed())
        .await
        .expect("no set arrived in time")
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn sync_off_starts_nothing() {
    let device = device().await;

    assert_eq!(device.host.apply().await, Ok(None));
    assert_eq!(*device.host.activity().borrow(), SyncActivity::Off);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_nudge_after_a_change_reaches_the_peer() {
    let (_relay, url) = relay_server().await;
    let a = device().await;
    let b = device().await;
    trust(&a, &b).await;
    trust(&b, &a).await;
    turn_on(&a, &url).await;
    turn_on(&b, &url).await;
    let mut b_changes = b.host.changes();
    assert!(a.host.apply().await.unwrap().is_some());
    assert!(b.host.apply().await.unwrap().is_some());

    create(&a.store, "Work").await;
    a.host.nudge();

    a_change(&mut b_changes).await;
    assert_eq!(names(&b.store).await, ["Work"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn changes_keep_coming_after_a_restart() {
    let (_relay, url) = relay_server().await;
    let a = device().await;
    let b = device().await;
    trust(&a, &b).await;
    trust(&b, &a).await;
    turn_on(&a, &url).await;
    turn_on(&b, &url).await;
    let mut b_changes = b.host.changes();
    b.host.apply().await.unwrap();
    // Settings saved again: the service restarts.
    b.host.apply().await.unwrap();

    create(&a.store, "Work").await;
    a.host.apply().await.unwrap();

    a_change(&mut b_changes).await;
    assert_eq!(names(&b.store).await, ["Work"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn turning_sync_off_stops_the_service() {
    let (_relay, url) = relay_server().await;
    let a = device().await;
    let b = device().await;
    trust(&a, &b).await;
    trust(&b, &a).await;
    turn_on(&a, &url).await;
    turn_on(&b, &url).await;
    b.host.apply().await.unwrap();
    b.store
        .set_sync_settings(&SyncSettings {
            enabled: false,
            relay: Some(url.clone()),
            queue: None,
        })
        .await
        .unwrap();
    assert_eq!(b.host.apply().await, Ok(None));

    create(&a.store, "Work").await;
    a.host.apply().await.unwrap();
    tokio::time::sleep(Duration::from_secs(2)).await;

    assert!(
        names(&b.store).await.is_empty(),
        "b is off and took nothing"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn missing_credentials_are_reported() {
    let store = Store::open_in_memory().await.unwrap();
    store
        .set_sync_settings(&SyncSettings {
            enabled: true,
            relay: None,
            queue: None,
        })
        .await
        .unwrap();
    let credentials: LoadCredentials = Arc::new(|| Err("no keyring".into()));
    let host = SyncHost::new(store, credentials, false, Duration::from_secs(3600));

    assert_eq!(host.apply().await, Err("no keyring".into()));
    assert_eq!(
        *host.activity().borrow(),
        SyncActivity::Failed("no keyring".into())
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn pairing_needs_sync_on() {
    let device = device().await;
    device.host.apply().await.unwrap();

    assert_eq!(device.host.invite().await, Err("sync is off".into()));
}

#[tokio::test(flavor = "multi_thread")]
async fn hosts_pair_and_keep_statuses_across_a_restart() {
    let (_relay, url) = relay_server().await;
    let a = device().await;
    let b = device().await;
    turn_on(&a, &url).await;
    turn_on(&b, &url).await;
    a.host.apply().await.unwrap();
    b.host.apply().await.unwrap();
    let mut b_statuses = b.host.statuses();
    let a_id = a.id.to_string();

    let ticket = a.host.invite().await.unwrap();
    let peer = timeout(WAIT, b.host.join(&ticket)).await.unwrap().unwrap();
    assert_eq!(peer.endpoint_id, a_id);
    timeout(
        WAIT,
        b_statuses.wait_for(|all| all.get(&a_id).is_some_and(|s| s.last_sync.is_some())),
    )
    .await
    .unwrap()
    .unwrap();
    // Settings saved again: the service restarts and the status stays.
    b.host.apply().await.unwrap();

    assert!(b.host.statuses().borrow()[&a_id].last_sync.is_some());
}

#[tokio::test(flavor = "multi_thread")]
async fn activity_shows_a_running_sync_until_sync_is_off() {
    let (_relay, url) = relay_server().await;
    let a = device().await;
    // B is paired but never online, so A keeps trying to reach it.
    let b = device().await;
    trust(&a, &b).await;
    turn_on(&a, &url).await;
    let mut activity = a.host.activity();

    a.host.apply().await.unwrap();

    timeout(WAIT, activity.wait_for(|now| *now == SyncActivity::Syncing))
        .await
        .expect("the sync never showed")
        .unwrap();
    a.host.stop().await;
    assert_eq!(*a.host.activity().borrow(), SyncActivity::Off);
}

#[tokio::test(flavor = "multi_thread")]
async fn activity_is_idle_between_syncs() {
    let (_relay, url) = relay_server().await;
    let a = device().await;
    turn_on(&a, &url).await;

    a.host.apply().await.unwrap();

    let mut activity = a.host.activity();
    timeout(WAIT, activity.wait_for(|now| *now == SyncActivity::Idle))
        .await
        .expect("no peers, so nothing runs")
        .unwrap();
}

/// A queue server in process that wants `TOKEN`, as the relay does.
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

async fn turn_on_with_queue(device: &Device, queue: Option<&Url>) {
    device
        .store
        .set_sync_settings(&SyncSettings {
            enabled: true,
            relay: None,
            queue: queue.cloned(),
        })
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn the_queue_status_outlives_a_restart_and_clears_without_a_queue() {
    let queue = queue_server().await;
    let a = device().await;
    turn_on_with_queue(&a, Some(&queue)).await;
    let mut status = a.host.queue_status();
    assert_eq!(*status.borrow(), None);

    a.host.apply().await.unwrap();
    let first = timeout(
        WAIT,
        status.wait_for(|s| s.as_ref().is_some_and(|s| s.last_sync.is_some())),
    )
    .await
    .unwrap()
    .unwrap()
    .clone()
    .unwrap();
    assert_eq!(first.error, None);

    // The restarted service has not synced yet, but the host keeps the time.
    a.host.apply().await.unwrap();
    assert!(a.host.queue_status().borrow().as_ref().unwrap().last_sync >= first.last_sync);

    turn_on_with_queue(&a, None).await;
    a.host.apply().await.unwrap();
    assert_eq!(*a.host.queue_status().borrow(), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_queue_round_brings_changes_through_the_host() {
    let queue = queue_server().await;
    let a = device().await;
    let b = device().await;
    trust(&a, &b).await;
    trust(&b, &a).await;
    turn_on_with_queue(&a, Some(&queue)).await;
    turn_on_with_queue(&b, Some(&queue)).await;

    create(&a.store, "Work").await;
    a.host.apply().await.unwrap();
    let mut status = a.host.queue_status();
    timeout(
        WAIT,
        status.wait_for(|s| s.as_ref().is_some_and(|s| s.last_sync.is_some())),
    )
    .await
    .unwrap()
    .unwrap();
    a.host.stop().await;

    let mut changes = b.host.changes();
    b.host.apply().await.unwrap();
    a_change(&mut changes).await;
    assert_eq!(names(&b.store).await, ["Work"]);
}
