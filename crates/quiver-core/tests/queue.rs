//! What the change queue needs from the store: what each member already
//! has, and where the queue is.

use quiver_core::{Delivered, Error, Member, NewTabSet, Store, SyncSettings, TabEntry};
use url::Url;

async fn store() -> Store {
    Store::open_in_memory().await.unwrap()
}

fn url(value: &str) -> Option<Url> {
    Some(Url::parse(value).unwrap())
}

async fn work_set(store: &Store) -> uuid::Uuid {
    store
        .create(NewTabSet {
            name: "Work".into(),
            tabs: vec![TabEntry::new(Url::parse("https://a.example/").unwrap())],
            ..Default::default()
        })
        .await
        .unwrap()
        .id
}

#[tokio::test]
async fn the_queue_is_off_by_default() {
    let store = store().await;

    assert_eq!(store.sync_settings().await.unwrap().queue, None);
}

#[tokio::test]
async fn the_queue_url_is_saved_and_cleared() {
    let store = store().await;
    let with_queue = SyncSettings {
        enabled: true,
        relay: url("https://relay.example.com/"),
        queue: url("https://queue.example.com/"),
    };

    store.set_sync_settings(&with_queue).await.unwrap();
    assert_eq!(store.sync_settings().await.unwrap(), with_queue);

    let without = SyncSettings {
        queue: None,
        ..with_queue
    };
    store.set_sync_settings(&without).await.unwrap();
    assert_eq!(store.sync_settings().await.unwrap(), without);
}

#[tokio::test]
async fn the_queue_url_must_be_http_or_https() {
    let store = store().await;

    let result = store
        .set_sync_settings(&SyncSettings {
            enabled: true,
            relay: None,
            queue: url("ftp://queue.example.com/"),
        })
        .await;

    assert!(matches!(result, Err(Error::QueueScheme)), "{result:?}");
    assert_eq!(
        store.sync_settings().await.unwrap(),
        SyncSettings::default()
    );
}

#[tokio::test]
async fn a_member_starts_with_nothing_delivered() {
    let store = store().await;

    assert_eq!(store.delivered("bbbb").await.unwrap(), Delivered::default());
}

#[tokio::test]
async fn delivered_covers_a_set_until_it_changes() {
    let store = store().await;
    let id = work_set(&store).await;
    let before = store.clocks().await.unwrap();
    let mut delivered = Delivered::default();
    assert!(!delivered.covers(id, &before[0].1));

    delivered.note(&before);
    assert!(delivered.covers(id, &before[0].1));

    let mut set = store.get(id).await.unwrap().unwrap();
    set.name = "Home".into();
    store.update(&set).await.unwrap();
    let after = store.clocks().await.unwrap();
    assert!(!delivered.covers(id, &after[0].1));
}

#[tokio::test]
async fn noting_an_older_clock_keeps_the_newer_one() {
    let store = store().await;
    let id = work_set(&store).await;
    let old = store.clocks().await.unwrap();
    let mut set = store.get(id).await.unwrap().unwrap();
    set.name = "Home".into();
    store.update(&set).await.unwrap();
    let new = store.clocks().await.unwrap();
    let mut delivered = Delivered::default();

    delivered.note(&new);
    delivered.note(&old);

    assert!(delivered.covers(id, &new[0].1));
}

#[tokio::test]
async fn delivered_reads_back_per_member() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sets.db");
    let store = Store::open(&path).await.unwrap();
    let id = work_set(&store).await;
    let mut delivered = Delivered::default();
    delivered.note(&store.clocks().await.unwrap());
    delivered.note_members(&[member("aaaa", 2, false)]);

    store.save_delivered("bbbb", &delivered).await.unwrap();
    drop(store);

    let store = Store::open(&path).await.unwrap();
    let back = store.delivered("bbbb").await.unwrap();
    assert_eq!(back, delivered);
    assert!(back.covers(id, &store.clocks().await.unwrap()[0].1));
    assert_eq!(store.delivered("cccc").await.unwrap(), Delivered::default());
}

fn member(id: &str, version: u64, removed: bool) -> Member {
    Member {
        endpoint_id: id.into(),
        name: None,
        relay: None,
        version,
        removed,
    }
}

#[test]
fn delivered_has_a_member_record_until_it_changes() {
    let mut delivered = Delivered::default();
    assert!(!delivered.has_member(&member("aaaa", 1, false)));

    delivered.note_members(&[member("aaaa", 1, false)]);

    assert!(delivered.has_member(&member("aaaa", 1, false)));
    assert!(
        !delivered.has_member(&member("aaaa", 1, true)),
        "removed since"
    );
    assert!(
        !delivered.has_member(&member("aaaa", 2, false)),
        "added back since"
    );
    assert!(!delivered.has_member(&member("bbbb", 1, false)));
}

#[test]
fn noting_an_older_member_record_keeps_the_newer_one() {
    let mut delivered = Delivered::default();

    delivered.note_members(&[member("aaaa", 1, true)]);
    delivered.note_members(&[member("aaaa", 1, false)]);

    assert!(delivered.has_member(&member("aaaa", 1, true)));
}
