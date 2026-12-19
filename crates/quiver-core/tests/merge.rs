//! Last-write-wins merge of sets from other devices, and the peer list.

use chrono::{DateTime, Duration, Utc};
use quiver_core::{DeviceId, NewTabSet, Peer, Store, TabEntry, TabSet};
use url::Url;
use uuid::Uuid;

fn tab(url: &str) -> TabEntry {
    TabEntry::new(Url::parse(url).unwrap())
}

fn at(millis: i64) -> DateTime<Utc> {
    DateTime::from_timestamp_millis(millis).unwrap()
}

/// A set as another device would send it.
fn remote(id: Uuid, name: &str, updated_at: DateTime<Utc>, by: DeviceId) -> TabSet {
    TabSet {
        id,
        name: name.into(),
        color: Some("teal".into()),
        tabs: vec![tab("https://a.example/"), tab("https://b.example/")],
        target: Default::default(),
        updated_at,
        updated_by: by,
        deleted: false,
    }
}

async fn local_set(store: &Store, name: &str) -> TabSet {
    store
        .create(NewTabSet {
            name: name.into(),
            tabs: vec![tab("https://local.example/")],
            ..Default::default()
        })
        .await
        .unwrap()
}

#[tokio::test]
async fn an_unknown_set_is_added_with_its_stamps() {
    let store = Store::open_in_memory().await.unwrap();
    let other = DeviceId::new();
    let incoming = remote(Uuid::now_v7(), "Work", at(1_000), other);

    let applied = store.merge(&incoming).await.unwrap();

    assert!(applied);
    let mut tabs = incoming.tabs.clone();
    tabs[1].position = 1;
    let expected = TabSet {
        tabs,
        ..incoming.clone()
    };
    assert_eq!(store.get(incoming.id).await.unwrap(), Some(expected));
}

#[tokio::test]
async fn a_newer_set_replaces_the_local_one() {
    let store = Store::open_in_memory().await.unwrap();
    let mine = local_set(&store, "Mine").await;
    let incoming = remote(
        mine.id,
        "Theirs",
        mine.updated_at + Duration::seconds(1),
        DeviceId::new(),
    );

    assert!(store.merge(&incoming).await.unwrap());

    let saved = store.get(mine.id).await.unwrap().unwrap();
    assert_eq!(saved.name, "Theirs");
    assert_eq!(saved.tabs.len(), 2);
    assert_eq!(saved.updated_by, incoming.updated_by);
}

#[tokio::test]
async fn an_older_set_is_ignored() {
    let store = Store::open_in_memory().await.unwrap();
    let mine = local_set(&store, "Mine").await;
    let incoming = remote(
        mine.id,
        "Stale",
        mine.updated_at - Duration::seconds(1),
        DeviceId::new(),
    );

    assert!(!store.merge(&incoming).await.unwrap());

    assert_eq!(store.get(mine.id).await.unwrap(), Some(mine));
}

#[tokio::test]
async fn the_same_set_twice_is_applied_once() {
    let store = Store::open_in_memory().await.unwrap();
    let incoming = remote(Uuid::now_v7(), "Work", at(1_000), DeviceId::new());

    assert!(store.merge(&incoming).await.unwrap());
    assert!(!store.merge(&incoming).await.unwrap());
}

#[tokio::test]
async fn on_equal_times_the_higher_device_id_wins() {
    let store = Store::open_in_memory().await.unwrap();
    let id = Uuid::now_v7();
    let low = DeviceId(Uuid::from_u128(1));
    let high = DeviceId(Uuid::from_u128(2));

    store
        .merge(&remote(id, "Low", at(5_000), low))
        .await
        .unwrap();
    let applied = store
        .merge(&remote(id, "High", at(5_000), high))
        .await
        .unwrap();
    let ignored = store
        .merge(&remote(id, "Low", at(5_000), low))
        .await
        .unwrap();

    assert!(applied);
    assert!(!ignored);
    assert_eq!(store.get(id).await.unwrap().unwrap().name, "High");
}

#[tokio::test]
async fn a_newer_tombstone_deletes_the_local_set() {
    let store = Store::open_in_memory().await.unwrap();
    let mine = local_set(&store, "Mine").await;
    let tombstone = TabSet {
        tabs: Vec::new(),
        deleted: true,
        ..remote(
            mine.id,
            "Mine",
            mine.updated_at + Duration::seconds(1),
            DeviceId::new(),
        )
    };

    assert!(store.merge(&tombstone).await.unwrap());

    assert!(store.list().await.unwrap().is_empty());
    let saved = store.get(mine.id).await.unwrap().unwrap();
    assert!(saved.deleted);
    assert!(saved.tabs.is_empty());
}

#[tokio::test]
async fn a_tombstone_carries_no_tabs_even_if_sent_some() {
    let store = Store::open_in_memory().await.unwrap();
    let tombstone = TabSet {
        deleted: true,
        ..remote(Uuid::now_v7(), "Gone", at(1_000), DeviceId::new())
    };

    store.merge(&tombstone).await.unwrap();

    assert!(
        store
            .get(tombstone.id)
            .await
            .unwrap()
            .unwrap()
            .tabs
            .is_empty()
    );
}

#[tokio::test]
async fn a_local_edit_after_a_merge_wins_over_it_even_with_a_clock_ahead() {
    let store = Store::open_in_memory().await.unwrap();
    let ahead = Utc::now() + Duration::hours(1);
    let ahead = at(ahead.timestamp_millis());
    let incoming = remote(Uuid::now_v7(), "From the future", ahead, DeviceId::new());
    store.merge(&incoming).await.unwrap();

    let mut edited = store.get(incoming.id).await.unwrap().unwrap();
    edited.name = "Edited here".into();
    let saved = store.update(&edited).await.unwrap();

    assert!(saved.stamp() > incoming.stamp());
}

#[tokio::test]
async fn a_set_with_an_empty_name_is_refused() {
    let store = Store::open_in_memory().await.unwrap();
    let incoming = remote(Uuid::now_v7(), "  ", at(1_000), DeviceId::new());

    assert!(store.merge(&incoming).await.is_err());
    assert_eq!(store.get(incoming.id).await.unwrap(), None);
}

#[tokio::test]
async fn stamps_cover_every_set_including_tombstones() {
    let store = Store::open_in_memory().await.unwrap();
    let kept = local_set(&store, "Kept").await;
    let gone = local_set(&store, "Gone").await;
    store.delete(gone.id).await.unwrap();
    let gone = store.get(gone.id).await.unwrap().unwrap();

    let mut stamps = store.stamps().await.unwrap();
    stamps.sort_by_key(|s| s.id);

    let mut expected = vec![kept.stamp(), gone.stamp()];
    expected.sort_by_key(|s| s.id);
    assert_eq!(stamps, expected);
}

fn peer(id: &str, name: Option<&str>) -> Peer {
    Peer {
        endpoint_id: id.into(),
        name: name.map(Into::into),
        relay: None,
    }
}

#[tokio::test]
async fn there_are_no_peers_at_first() {
    let store = Store::open_in_memory().await.unwrap();

    assert!(store.peers().await.unwrap().is_empty());
}

#[tokio::test]
async fn peers_are_added_updated_and_removed() {
    let store = Store::open_in_memory().await.unwrap();
    let laptop = Peer {
        relay: Some(Url::parse("https://relay.example.com/").unwrap()),
        ..peer("aaaa", Some("Laptop"))
    };

    store.add_peer(&laptop).await.unwrap();
    store.add_peer(&peer("bbbb", None)).await.unwrap();
    store
        .add_peer(&peer("aaaa", Some("Old laptop")))
        .await
        .unwrap();

    let mut peers = store.peers().await.unwrap();
    peers.sort_by(|a, b| a.endpoint_id.cmp(&b.endpoint_id));
    assert_eq!(
        peers,
        vec![peer("aaaa", Some("Old laptop")), peer("bbbb", None)]
    );

    assert!(store.remove_peer("aaaa").await.unwrap());
    assert!(!store.remove_peer("aaaa").await.unwrap());
    assert_eq!(store.peers().await.unwrap(), vec![peer("bbbb", None)]);
}

#[tokio::test]
async fn a_peer_is_renamed_and_keeps_its_relay() {
    let store = Store::open_in_memory().await.unwrap();
    let relay = Some(Url::parse("https://relay.example.com/").unwrap());
    store
        .add_peer(&Peer {
            relay: relay.clone(),
            ..peer("aaaa", Some("Laptop"))
        })
        .await
        .unwrap();

    assert!(
        store
            .rename_peer("aaaa", Some("Work laptop"))
            .await
            .unwrap()
    );
    assert!(!store.rename_peer("zzzz", Some("Nobody")).await.unwrap());

    assert_eq!(
        store.peers().await.unwrap(),
        vec![Peer {
            relay,
            ..peer("aaaa", Some("Work laptop"))
        }]
    );
}
