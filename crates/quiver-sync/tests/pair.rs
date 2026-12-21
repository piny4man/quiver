//! Pairing two devices with a one-time ticket, over a local relay.

use std::time::Duration;

use iroh::SecretKey;
use quiver_core::{NewTabSet, Peer, Store, TabEntry};
use quiver_sync::{PairSecret, SyncConfig, SyncError, SyncService};
use tokio::time::timeout;
use url::Url;

mod common;

use common::{TOKEN, relay_server};

const WAIT: Duration = Duration::from_secs(20);

struct Device {
    store: Store,
    sync: SyncService,
}

async fn device(relay: &Url, name: &str) -> Device {
    let store = Store::open_in_memory().await.unwrap();
    let config = SyncConfig {
        key: SecretKey::generate(),
        relay: Some(relay.clone()),
        token: Some(TOKEN.into()),
        lan: false,
        every: Duration::from_secs(3600),
        name: name.into(),
        queue: None,
    };
    let sync = SyncService::start(store.clone(), config).await.unwrap();
    timeout(WAIT, sync.online()).await.unwrap();
    Device { store, sync }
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

async fn peers(store: &Store) -> Vec<(String, Option<String>)> {
    store
        .peers()
        .await
        .unwrap()
        .into_iter()
        .map(|p| (p.endpoint_id, p.name))
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_ticket_pairs_both_devices_by_name() {
    let (_relay, url) = relay_server().await;
    let a = device(&url, "Laptop A").await;
    let b = device(&url, "Laptop B").await;

    let ticket = a.sync.invite();
    let peer = timeout(WAIT, b.sync.join(&ticket)).await.unwrap().unwrap();

    assert_eq!(peer.endpoint_id, a.sync.id().to_string());
    assert_eq!(peer.name.as_deref(), Some("Laptop A"));
    assert_eq!(
        peers(&b.store).await,
        [(a.sync.id().to_string(), Some("Laptop A".into()))]
    );
    assert_eq!(
        peers(&a.store).await,
        [(b.sync.id().to_string(), Some("Laptop B".into()))]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn paired_devices_sync_right_away() {
    let (_relay, url) = relay_server().await;
    let a = device(&url, "A").await;
    let b = device(&url, "B").await;
    create(&a.store, "Work").await;
    let mut b_changes = b.sync.changes();

    let ticket = a.sync.invite();
    timeout(WAIT, b.sync.join(&ticket)).await.unwrap().unwrap();

    timeout(WAIT, b_changes.wait_for(|n| *n > 0))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(b.store.list().await.unwrap()[0].name, "Work");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_ticket_works_once() {
    let (_relay, url) = relay_server().await;
    let a = device(&url, "A").await;
    let b = device(&url, "B").await;
    let c = device(&url, "C").await;

    let ticket = a.sync.invite();
    timeout(WAIT, b.sync.join(&ticket)).await.unwrap().unwrap();
    let again = timeout(WAIT, c.sync.join(&ticket)).await.unwrap();

    assert!(matches!(again, Err(SyncError::TicketRejected)), "{again:?}");
    assert!(peers(&c.store).await.is_empty());
    assert_eq!(peers(&a.store).await.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_expired_ticket_is_refused() {
    let (_relay, url) = relay_server().await;
    let a = device(&url, "A").await;
    let b = device(&url, "B").await;

    let ticket = a.sync.invite_for(Duration::from_millis(10));
    tokio::time::sleep(Duration::from_millis(50)).await;
    let joined = timeout(WAIT, b.sync.join(&ticket)).await.unwrap();

    assert!(
        matches!(joined, Err(SyncError::TicketRejected)),
        "{joined:?}"
    );
    assert!(peers(&a.store).await.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_made_up_secret_is_refused() {
    let (_relay, url) = relay_server().await;
    let a = device(&url, "A").await;
    let b = device(&url, "B").await;

    let mut ticket = a.sync.invite();
    ticket.secret = PairSecret::generate();
    let joined = timeout(WAIT, b.sync.join(&ticket)).await.unwrap();

    assert!(
        matches!(joined, Err(SyncError::TicketRejected)),
        "{joined:?}"
    );
    assert!(peers(&a.store).await.is_empty());
    assert!(peers(&b.store).await.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_device_cannot_redeem_its_own_ticket() {
    let (_relay, url) = relay_server().await;
    let a = device(&url, "A").await;

    let ticket = a.sync.invite();
    let joined = a.sync.join(&ticket).await;

    assert!(matches!(joined, Err(SyncError::OwnTicket)), "{joined:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn statuses_show_the_last_sync_on_both_sides() {
    let (_relay, url) = relay_server().await;
    let a = device(&url, "A").await;
    let b = device(&url, "B").await;
    let mut a_statuses = a.sync.statuses();
    let mut b_statuses = b.sync.statuses();
    let a_id = a.sync.id().to_string();
    let b_id = b.sync.id().to_string();

    let ticket = a.sync.invite();
    timeout(WAIT, b.sync.join(&ticket)).await.unwrap().unwrap();

    let synced = |id: &str, all: &std::collections::HashMap<_, quiver_sync::PeerStatus>| {
        all.get(id)
            .is_some_and(|s| s.last_sync.is_some() && s.error.is_none())
    };
    timeout(WAIT, a_statuses.wait_for(|all| synced(&b_id, all)))
        .await
        .unwrap()
        .unwrap();
    timeout(WAIT, b_statuses.wait_for(|all| synced(&a_id, all)))
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn statuses_say_why_a_sync_failed() {
    let (_relay, url) = relay_server().await;
    let a = device(&url, "A").await;
    let b = device(&url, "B").await;
    let b_id = b.sync.id().to_string();
    // A trusts B, but B never paired with A.
    a.store
        .add_peer(&Peer {
            endpoint_id: b_id.clone(),
            name: None,
            relay: None,
        })
        .await
        .unwrap();

    a.sync.sync_now().await;

    let status = a.sync.statuses().borrow().get(&b_id).cloned().unwrap();
    assert_eq!(status.last_sync, None);
    assert_eq!(
        status.error.as_deref(),
        Some("the device does not know this one; pair again")
    );
}

/// Accepts connections and does nothing with them.
#[derive(Debug, Clone)]
struct Idle;

impl iroh::protocol::ProtocolHandler for Idle {
    async fn accept(
        &self,
        _conn: iroh::endpoint::Connection,
    ) -> Result<(), iroh::protocol::AcceptError> {
        Ok(())
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_device_on_another_protocol_version_is_named_as_such() {
    let (_relay, url) = relay_server().await;
    let a = device(&url, "A").await;
    // An older build: it speaks only the first sync protocol.
    let old = iroh::Endpoint::builder(iroh::endpoint::presets::Minimal)
        .secret_key(SecretKey::generate())
        .relay_mode(quiver_sync::relay_mode(Some(&url), Some(TOKEN.into())))
        .bind()
        .await
        .unwrap();
    timeout(WAIT, old.online()).await.unwrap();
    let old_id = old.id().to_string();
    let _router = iroh::protocol::Router::builder(old)
        .accept(b"quiver/sync/1", Idle)
        .spawn();
    a.store
        .add_peer(&Peer {
            endpoint_id: old_id.clone(),
            name: None,
            relay: None,
        })
        .await
        .unwrap();

    a.sync.sync_now().await;

    let status = a.sync.statuses().borrow().get(&old_id).cloned().unwrap();
    assert_eq!(
        status.error.as_deref(),
        Some("the device runs another version of Quiver; update Quiver on both")
    );
}
