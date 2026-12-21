//! A sync group of three devices over a local relay: pairing once adds a
//! device to the whole group, and removing one removes it everywhere.

use std::time::Duration;

use iroh::SecretKey;
use quiver_core::{NewTabSet, Peer, Store, TabEntry};
use quiver_sync::{SyncConfig, SyncService};
use tokio::time::timeout;
use url::Url;

mod common;

use common::{TOKEN, relay_server};

const WAIT: Duration = Duration::from_secs(20);

/// A device whose sync service can be stopped and started again, the way a
/// laptop is closed and opened.
struct Device {
    store: Store,
    key: SecretKey,
    name: &'static str,
    relay: Url,
}

impl Device {
    async fn new(relay: &Url, name: &'static str) -> Self {
        Self {
            store: Store::open_in_memory().await.unwrap(),
            key: SecretKey::generate(),
            name,
            relay: relay.clone(),
        }
    }

    fn id(&self) -> String {
        self.key.public().to_string()
    }

    async fn start(&self) -> SyncService {
        let config = SyncConfig {
            key: self.key.clone(),
            relay: Some(self.relay.clone()),
            token: Some(TOKEN.into()),
            lan: false,
            every: Duration::from_secs(3600),
            name: self.name.into(),
            queue: None,
        };
        let sync = SyncService::start(self.store.clone(), config)
            .await
            .unwrap();
        timeout(WAIT, sync.online()).await.unwrap();
        sync
    }
}

/// Pairs `joiner` with `inviter` through a ticket, as `quiver pair` does.
async fn pair(inviter: &SyncService, joiner: &SyncService) {
    let ticket = inviter.invite();
    timeout(WAIT, joiner.join(&ticket)).await.unwrap().unwrap();
}

async fn peers(store: &Store) -> Vec<(String, Option<String>)> {
    let mut peers: Vec<_> = store
        .peers()
        .await
        .unwrap()
        .into_iter()
        .map(|p| (p.endpoint_id, p.name))
        .collect();
    peers.sort();
    peers
}

fn sorted(mut peers: Vec<(String, Option<String>)>) -> Vec<(String, Option<String>)> {
    peers.sort();
    peers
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

async fn has_set(store: &Store, name: &str) -> bool {
    store.list().await.unwrap().iter().any(|s| s.name == name)
}

/// Syncs `sync` with every member and fails the test if `with` did not sync.
async fn sync_with(sync: &SyncService, with: &Device) {
    let report = timeout(WAIT * 2, sync.sync_now()).await.unwrap();
    let id = with.id();
    let result = report
        .iter()
        .find(|r| r.endpoint_id == id)
        .unwrap_or_else(|| panic!("{} was not dialed: {report:?}", with.name));
    assert!(result.result.is_ok(), "{}: {report:?}", with.name);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_device_joins_the_whole_group() {
    let (_relay, url) = relay_server().await;
    let a = Device::new(&url, "A").await;
    let b = Device::new(&url, "B").await;
    let c = Device::new(&url, "C").await;
    let (a_sync, b_sync, c_sync) = (a.start().await, b.start().await, c.start().await);
    pair(&a_sync, &b_sync).await;

    pair(&a_sync, &c_sync).await;

    assert_eq!(
        peers(&c.store).await,
        sorted(vec![(a.id(), Some("A".into())), (b.id(), Some("B".into()))])
    );
    assert_eq!(
        c.store.group_key().await.unwrap(),
        a.store.group_key().await.unwrap()
    );
    for sync in [a_sync, b_sync, c_sync] {
        sync.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_member_that_was_off_syncs_with_the_new_device_directly() {
    let (_relay, url) = relay_server().await;
    let a = Device::new(&url, "A").await;
    let b = Device::new(&url, "B").await;
    let c = Device::new(&url, "C").await;
    let (a_sync, b_sync) = (a.start().await, b.start().await);
    pair(&a_sync, &b_sync).await;
    sync_with(&b_sync, &a).await;
    b_sync.shutdown().await;

    // C pairs with A while B is off, then A goes off too.
    let c_sync = c.start().await;
    pair(&a_sync, &c_sync).await;
    a_sync.shutdown().await;
    create(&c.store, "From C").await;

    let b_sync = b.start().await;
    let mut b_changes = b_sync.changes();
    // Not sync_now: that would also wait out the dial to A, which is off.
    c_sync.nudge();
    timeout(WAIT, b_changes.wait_for(|n| *n > 0))
        .await
        .unwrap()
        .unwrap();

    assert!(has_set(&b.store, "From C").await);
    assert!(
        peers(&b.store).await.contains(&(c.id(), Some("C".into()))),
        "B lists C"
    );
    for sync in [b_sync, c_sync] {
        sync.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_removed_device_is_dropped_everywhere_and_loses_the_key() {
    let (_relay, url) = relay_server().await;
    let a = Device::new(&url, "A").await;
    let b = Device::new(&url, "B").await;
    let c = Device::new(&url, "C").await;
    let (a_sync, b_sync, c_sync) = (a.start().await, b.start().await, c.start().await);
    pair(&a_sync, &b_sync).await;
    pair(&a_sync, &c_sync).await;
    sync_with(&b_sync, &a).await;
    let old_key = c.store.group_key().await.unwrap();

    assert!(a.store.remove_peer(&c.id()).await.unwrap());
    sync_with(&a_sync, &b).await;

    assert_eq!(peers(&b.store).await, [(a.id(), Some("A".into()))]);
    let key = b.store.group_key().await.unwrap();
    assert_eq!(key, a.store.group_key().await.unwrap());
    assert_ne!(key, old_key);

    create(&a.store, "After C left").await;
    let report = timeout(WAIT * 2, c_sync.sync_now()).await.unwrap();
    assert!(report.iter().all(|r| r.result.is_err()), "{report:?}");
    assert!(!has_set(&c.store, "After C left").await);
    assert_eq!(c.store.group_key().await.unwrap(), old_key);
    for sync in [a_sync, b_sync, c_sync] {
        sync.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn devices_paired_before_groups_form_one_on_their_first_sync() {
    let (_relay, url) = relay_server().await;
    let a = Device::new(&url, "A").await;
    let b = Device::new(&url, "B").await;
    // Paired the old way: each only lists the other, and each has its own key.
    for (who, with) in [(&a, &b), (&b, &a)] {
        who.store
            .add_peer(&Peer {
                endpoint_id: with.id(),
                name: Some(with.name.into()),
                relay: None,
            })
            .await
            .unwrap();
    }
    let (a_sync, b_sync) = (a.start().await, b.start().await);

    sync_with(&a_sync, &b).await;

    assert_eq!(
        a.store.group_key().await.unwrap(),
        b.store.group_key().await.unwrap()
    );
    for sync in [a_sync, b_sync] {
        sync.shutdown().await;
    }
}
