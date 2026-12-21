//! The change queue: devices that are never on at the same time still sync
//! through it.
//!
//! Each test runs the real queue server in process and plays devices with
//! in-memory stores. No iroh endpoint is involved.

use std::time::Duration;

use iroh::SecretKey;
use quiver_core::{Keep, NewTabSet, Peer, Store, TabEntry, TabSet};
use quiver_queue::{Config, Queue};
use quiver_sync::queue::{QueueClient, QueueDevice, QueueError, QueueSynced, sync_queue};
use url::Url;
use uuid::Uuid;

const TOKEN: &str = "queue-token";

struct Server {
    url: Url,
    queue: Queue,
}

async fn server() -> Server {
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
    Server { url, queue }
}

struct Device {
    name: String,
    store: Store,
    me: QueueDevice,
    client: QueueClient,
}

impl Device {
    fn id(&self) -> String {
        self.me.key.public().to_string()
    }

    /// Fetches what waits for this device, then sends what others lack.
    async fn sync(&self) -> QueueSynced {
        sync_queue(&self.store, &self.me, &self.client)
            .await
            .unwrap()
    }
}

async fn device(server: &Server, name: &str) -> Device {
    Device {
        name: name.into(),
        store: Store::open_in_memory().await.unwrap(),
        me: QueueDevice {
            key: SecretKey::generate(),
        },
        client: QueueClient::new(&server.url, TOKEN).unwrap(),
    }
}

/// `devices` all paired with each other.
async fn group(server: &Server, names: &[&str]) -> Vec<Device> {
    let mut devices = Vec::new();
    for name in names {
        devices.push(device(server, name).await);
    }
    for a in &devices {
        for b in &devices {
            if a.id() != b.id() {
                a.store
                    .add_peer(&Peer {
                        endpoint_id: b.id(),
                        name: Some(b.name.clone()),
                        relay: None,
                    })
                    .await
                    .unwrap();
            }
        }
    }
    devices
}

fn tab(url: &str) -> TabEntry {
    TabEntry::new(Url::parse(url).unwrap())
}

async fn create(store: &Store, name: &str) -> Uuid {
    store
        .create(NewTabSet {
            name: name.into(),
            tabs: vec![tab("https://secret.example/path")],
            ..Default::default()
        })
        .await
        .unwrap()
        .id
}

async fn edit(store: &Store, id: Uuid, change: impl FnOnce(&mut TabSet)) {
    let mut set = store.get(id).await.unwrap().unwrap();
    change(&mut set);
    store.update(&set).await.unwrap();
}

#[tokio::test]
async fn an_edit_made_while_the_other_device_is_off_shows_when_it_starts() {
    let server = server().await;
    let [a, b] = <[Device; 2]>::try_from(group(&server, &["A", "B"]).await)
        .ok()
        .unwrap();
    let id = create(&a.store, "Work").await;
    edit(&a.store, id, |set| set.name = "Work, renamed".into()).await;

    let pushed = a.sync().await;
    // A closes. B starts later.
    let pulled = b.sync().await;

    assert_eq!(pushed.uploaded, 1);
    assert_eq!(pulled.applied, 1);
    assert_eq!(
        b.store.get(id).await.unwrap(),
        a.store.get(id).await.unwrap()
    );
}

#[tokio::test]
async fn a_set_deleted_while_the_other_device_is_off_goes_when_it_starts() {
    let server = server().await;
    let [a, b] = <[Device; 2]>::try_from(group(&server, &["A", "B"]).await)
        .ok()
        .unwrap();
    let id = create(&a.store, "Work").await;
    a.sync().await;
    b.sync().await;
    assert!(b.store.get(id).await.unwrap().is_some());

    a.store.delete(id).await.unwrap();
    a.sync().await;
    b.sync().await;

    assert!(b.store.get(id).await.unwrap().unwrap().deleted);
    assert!(b.store.list().await.unwrap().is_empty());
}

#[tokio::test]
async fn edits_made_apart_merge() {
    let server = server().await;
    let [a, b] = <[Device; 2]>::try_from(group(&server, &["A", "B"]).await)
        .ok()
        .unwrap();
    let id = create(&a.store, "Work").await;
    a.sync().await;
    b.sync().await;

    edit(&a.store, id, |set| set.name = "Renamed on A".into()).await;
    a.sync().await;
    edit(&b.store, id, |set| set.tabs.push(tab("https://b.example/"))).await;
    b.sync().await;
    a.sync().await;

    let on_a = a.store.get(id).await.unwrap().unwrap();
    assert_eq!(on_a.name, "Renamed on A");
    assert_eq!(on_a.tabs.len(), 2);
    assert_eq!(b.store.get(id).await.unwrap().unwrap(), on_a);
}

#[tokio::test]
async fn the_same_field_changed_apart_shows_a_conflict() {
    let server = server().await;
    let [a, b] = <[Device; 2]>::try_from(group(&server, &["A", "B"]).await)
        .ok()
        .unwrap();
    let id = create(&a.store, "Work").await;
    a.sync().await;
    b.sync().await;

    edit(&a.store, id, |set| set.name = "Name from A".into()).await;
    a.sync().await;
    edit(&b.store, id, |set| set.name = "Name from B".into()).await;
    b.sync().await;

    let conflicts = b.store.conflicts().await.unwrap();
    assert_eq!(conflicts.len(), 1, "{conflicts:?}");
    b.store.resolve(id, Keep::Mine).await.unwrap();
    b.sync().await;
    a.sync().await;
    assert_eq!(a.store.get(id).await.unwrap().unwrap().name, "Name from B");
    assert!(a.store.conflicts().await.unwrap().is_empty());
}

#[tokio::test]
async fn the_queue_never_sees_names_urls_or_devices() {
    let server = server().await;
    let [a, b] = <[Device; 2]>::try_from(group(&server, &["Laptop A", "Laptop B"]).await)
        .ok()
        .unwrap();
    create(&a.store, "Payroll").await;

    a.sync().await;

    let entries = b.client.inbox(&b.me.key.public(), 0).await.unwrap();
    assert_eq!(entries.len(), 1);
    let body = &entries[0].1;
    for plain in ["Payroll", "secret.example", "https://", "Laptop"] {
        assert!(
            !body.windows(plain.len()).any(|w| w == plain.as_bytes()),
            "the queue can read {plain:?}"
        );
    }
}

#[tokio::test]
async fn nothing_new_uploads_nothing() {
    let server = server().await;
    let [a, _b] = <[Device; 2]>::try_from(group(&server, &["A", "B"]).await)
        .ok()
        .unwrap();
    create(&a.store, "Work").await;

    assert_eq!(a.sync().await.uploaded, 1);
    assert_eq!(a.sync().await.uploaded, 0);
}

#[tokio::test]
async fn one_entry_serves_every_member_missing_the_same_sets() {
    let server = server().await;
    let devices = group(&server, &["A", "B", "C"]).await;
    create(&devices[0].store, "Work").await;

    assert_eq!(devices[0].sync().await.uploaded, 1);
    assert_eq!(server.queue.entries().await.unwrap(), 1);
}

#[tokio::test]
async fn an_entry_is_gone_once_every_member_applied_it() {
    let server = server().await;
    let devices = group(&server, &["A", "B", "C"]).await;
    create(&devices[0].store, "Work").await;
    devices[0].sync().await;
    assert_eq!(server.queue.entries().await.unwrap(), 1);

    devices[1].sync().await;
    // B sent C its member list; A's entry still waits for C.
    assert_eq!(server.queue.entries().await.unwrap(), 2);
    devices[2].sync().await;

    assert_eq!(server.queue.entries().await.unwrap(), 0);
}

#[tokio::test]
async fn a_device_that_received_a_set_does_not_send_it_back() {
    let server = server().await;
    let [a, b] = <[Device; 2]>::try_from(group(&server, &["A", "B"]).await)
        .ok()
        .unwrap();
    create(&a.store, "Work").await;
    a.sync().await;

    let pulled = b.sync().await;

    assert_eq!(pulled.applied, 1);
    assert_eq!(pulled.uploaded, 0);
}

#[tokio::test]
async fn a_removal_reaches_a_device_that_was_off() {
    let server = server().await;
    let devices = group(&server, &["A", "B", "C"]).await;
    let c = devices[2].id();

    devices[0].store.remove_peer(&c).await.unwrap();
    devices[0].sync().await;
    devices[1].sync().await;

    let on_b = devices[1].store.members().await.unwrap();
    assert!(on_b.iter().any(|m| m.endpoint_id == c && m.removed));
}

#[tokio::test]
async fn a_removed_device_gets_nothing_new() {
    let server = server().await;
    let devices = group(&server, &["A", "B", "C"]).await;
    let c = devices[2].id();
    devices[0].store.remove_peer(&c).await.unwrap();

    let id = create(&devices[0].store, "After removal").await;
    devices[0].sync().await;
    devices[2].sync().await;

    assert_eq!(devices[2].store.get(id).await.unwrap(), None);
    assert!(
        devices[2]
            .client
            .inbox(&devices[2].me.key.public(), 0)
            .await
            .unwrap()
            .is_empty(),
        "the queue stopped holding entries for C"
    );
}

#[tokio::test]
async fn changes_from_a_removed_device_are_dropped() {
    let server = server().await;
    let devices = group(&server, &["A", "B", "C"]).await;
    devices[1]
        .store
        .remove_peer(&devices[2].id())
        .await
        .unwrap();

    // C has not heard it was removed and still sends to B.
    let id = create(&devices[2].store, "From C").await;
    devices[2].sync().await;
    let pulled = devices[1].sync().await;

    assert_eq!(pulled.applied, 0);
    assert_eq!(devices[1].store.get(id).await.unwrap(), None);
}

#[tokio::test]
async fn a_sender_not_yet_known_waits_until_a_member_vouches_for_it() {
    let server = server().await;
    let a = device(&server, "A").await;
    let b = device(&server, "B").await;
    let c = device(&server, "C").await;
    let peer = |d: &Device| Peer {
        endpoint_id: d.id(),
        name: Some(d.name.clone()),
        relay: None,
    };
    // A and B are paired. C paired with A while B was off, and learned of B.
    a.store.add_peer(&peer(&b)).await.unwrap();
    b.store.add_peer(&peer(&a)).await.unwrap();
    a.store.add_peer(&peer(&c)).await.unwrap();
    c.store.add_peer(&peer(&a)).await.unwrap();
    c.store.add_peer(&peer(&b)).await.unwrap();
    let id = create(&c.store, "From C").await;

    c.sync().await;
    let first = b.sync().await;
    assert_eq!(first.waiting, 1, "B does not know C yet");
    assert_eq!(b.store.get(id).await.unwrap(), None);

    // A tells B that C is a member.
    a.sync().await;
    let second = b.sync().await;

    assert_eq!(second.applied, 1);
    assert!(b.store.get(id).await.unwrap().is_some());
}

#[tokio::test]
async fn an_entry_from_a_stranger_is_never_applied() {
    let server = server().await;
    let [_a, b] = <[Device; 2]>::try_from(group(&server, &["A", "B"]).await)
        .ok()
        .unwrap();
    let stranger = device(&server, "Stranger").await;
    stranger
        .store
        .add_peer(&Peer {
            endpoint_id: b.id(),
            name: None,
            relay: None,
        })
        .await
        .unwrap();
    create(&stranger.store, "Spam").await;
    stranger.sync().await;

    let pulled = b.sync().await;

    assert_eq!(pulled.applied, 0);
    assert_eq!(pulled.waiting, 1);
    assert!(b.store.list().await.unwrap().is_empty());
}

#[tokio::test]
async fn after_a_direct_sync_nothing_is_queued_for_that_peer() {
    let server = server().await;
    let [a, b] = <[Device; 2]>::try_from(group(&server, &["A", "B"]).await)
        .ok()
        .unwrap();
    create(&a.store, "Work").await;
    create(&b.store, "Home").await;

    let (a_side, b_side) = tokio::io::duplex(64 * 1024);
    let (a_recv, a_send) = tokio::io::split(a_side);
    let (b_recv, b_send) = tokio::io::split(b_side);
    let (a_id, b_id) = (a.id(), b.id());
    let (on_a, on_b) = tokio::join!(
        quiver_sync::exchange(&a.store, &a_id, &b_id, a_recv, a_send),
        quiver_sync::exchange(&b.store, &b_id, &a_id, b_recv, b_send),
    );
    on_a.unwrap();
    on_b.unwrap();

    assert_eq!(
        a.sync().await.uploaded,
        0,
        "A sent Work and got Home directly"
    );
    assert_eq!(b.sync().await.uploaded, 0);
}

#[tokio::test]
async fn a_wrong_token_is_refused() {
    let server = server().await;

    let client = QueueClient::new(&server.url, "wrong").unwrap();

    assert!(matches!(client.ping().await, Err(QueueError::Token)));
    QueueClient::new(&server.url, TOKEN)
        .unwrap()
        .ping()
        .await
        .unwrap();
}

#[tokio::test]
async fn an_unreachable_queue_is_an_error_not_a_hang() {
    // Nothing listens on port 9 here.
    let url = Url::parse("http://127.0.0.1:9/").unwrap();

    let result = QueueClient::new(&url, TOKEN).unwrap().ping().await;

    assert!(
        matches!(result, Err(QueueError::Unreachable(_))),
        "{result:?}"
    );
}
