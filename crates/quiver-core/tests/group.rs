//! The sync group: who is in it and the key its members share.
//!
//! Each test plays devices that pair, remove and merge member lists without a
//! network, the way sync passes them along.

use std::path::Path;

use quiver_core::{GroupKey, Member, Peer, Store};
use sqlx::sqlite::SqliteConnectOptions;
use url::Url;

async fn store() -> Store {
    Store::open_in_memory().await.unwrap()
}

fn peer(id: &str, name: Option<&str>) -> Peer {
    Peer {
        endpoint_id: id.into(),
        name: name.map(Into::into),
        relay: None,
    }
}

async fn ids(store: &Store) -> Vec<String> {
    store
        .peers()
        .await
        .unwrap()
        .into_iter()
        .map(|peer| peer.endpoint_id)
        .collect()
}

/// Passes `from`'s member list to `to`, as a sync does. `me` is `to`'s id.
async fn pass(from: &Store, to: &Store, me: &str) -> usize {
    to.merge_members(&from.members().await.unwrap(), me)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_new_device_has_no_members() {
    let store = store().await;

    assert!(store.members().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_member_list_from_another_device_adds_its_members() {
    let a = store().await;
    let b = store().await;
    a.add_peer(&peer("bbbb", Some("B"))).await.unwrap();
    a.add_peer(&peer("cccc", Some("C"))).await.unwrap();

    let changed = pass(&a, &b, "bbbb").await;

    assert_eq!(changed, 1, "B skips itself");
    assert_eq!(b.peers().await.unwrap(), [peer("cccc", Some("C"))]);
}

#[tokio::test]
async fn a_name_given_here_is_kept_when_the_list_comes_again() {
    let a = store().await;
    let b = store().await;
    a.add_peer(&peer("cccc", Some("C"))).await.unwrap();
    pass(&a, &b, "bbbb").await;
    b.rename_peer("cccc", Some("Work laptop")).await.unwrap();

    assert_eq!(pass(&a, &b, "bbbb").await, 0);

    assert_eq!(
        b.peers().await.unwrap(),
        [peer("cccc", Some("Work laptop"))]
    );
}

#[tokio::test]
async fn a_member_keeps_its_relay_across_devices() {
    let a = store().await;
    let b = store().await;
    let relay = Some(Url::parse("https://relay.example.com/").unwrap());
    a.add_peer(&Peer {
        relay: relay.clone(),
        ..peer("cccc", None)
    })
    .await
    .unwrap();

    pass(&a, &b, "bbbb").await;

    assert_eq!(b.peers().await.unwrap()[0].relay, relay);
}

#[tokio::test]
async fn a_removal_reaches_the_other_members() {
    let a = store().await;
    let b = store().await;
    a.add_peer(&peer("bbbb", None)).await.unwrap();
    a.add_peer(&peer("cccc", None)).await.unwrap();
    pass(&a, &b, "bbbb").await;

    assert!(a.remove_peer("cccc").await.unwrap());
    assert_eq!(pass(&a, &b, "bbbb").await, 1);

    assert!(ids(&b).await.is_empty());
    let tombstone = b.members().await.unwrap();
    assert_eq!(tombstone.len(), 1);
    assert!(tombstone[0].removed);
}

#[tokio::test]
async fn an_old_member_list_does_not_bring_a_removed_device_back() {
    let a = store().await;
    let b = store().await;
    a.add_peer(&peer("cccc", None)).await.unwrap();
    b.add_peer(&peer("cccc", None)).await.unwrap();

    a.remove_peer("cccc").await.unwrap();
    pass(&b, &a, "aaaa").await;

    assert!(ids(&a).await.is_empty());
}

#[tokio::test]
async fn a_removal_wins_over_an_add_made_apart() {
    let a = store().await;
    let b = store().await;
    a.add_peer(&peer("cccc", None)).await.unwrap();
    pass(&a, &b, "bbbb").await;

    // Apart: A removes C while B pairs with C again.
    a.remove_peer("cccc").await.unwrap();
    b.add_peer(&peer("cccc", None)).await.unwrap();
    pass(&a, &b, "bbbb").await;
    pass(&b, &a, "aaaa").await;

    assert!(ids(&a).await.is_empty());
    assert!(ids(&b).await.is_empty());
}

#[tokio::test]
async fn pairing_again_brings_a_removed_device_back_everywhere() {
    let a = store().await;
    let b = store().await;
    a.add_peer(&peer("cccc", None)).await.unwrap();
    a.remove_peer("cccc").await.unwrap();
    pass(&a, &b, "bbbb").await;

    a.add_peer(&peer("cccc", Some("C"))).await.unwrap();
    pass(&a, &b, "bbbb").await;

    assert_eq!(ids(&a).await, ["cccc"]);
    assert_eq!(ids(&b).await, ["cccc"]);
}

#[tokio::test]
async fn removing_a_device_that_is_not_a_member_does_nothing() {
    let store = store().await;
    store.add_peer(&peer("cccc", None)).await.unwrap();
    let key = store.group_key().await.unwrap();

    assert!(!store.remove_peer("zzzz").await.unwrap());
    assert!(store.remove_peer("cccc").await.unwrap());
    let after = store.group_key().await.unwrap();
    assert!(!store.remove_peer("cccc").await.unwrap(), "already removed");

    assert_ne!(key, after);
    assert_eq!(after, store.group_key().await.unwrap());
}

#[tokio::test]
async fn the_group_key_is_made_once_and_kept() {
    let store = store().await;

    let first = store.group_key().await.unwrap();
    let again = store.group_key().await.unwrap();

    assert_eq!(first, again);
    assert_ne!(
        first,
        Store::open_in_memory()
            .await
            .unwrap()
            .group_key()
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn members_end_up_with_the_same_key() {
    let a = store().await;
    let b = store().await;
    let a_key = a.group_key().await.unwrap();
    let b_key = b.group_key().await.unwrap();

    let a_took = a.merge_group_key(&b_key).await.unwrap();
    let b_took = b.merge_group_key(&a_key).await.unwrap();

    assert!(a_took != b_took, "exactly one side takes the other's key");
    assert_eq!(a.group_key().await.unwrap(), b.group_key().await.unwrap());
}

#[tokio::test]
async fn removing_a_device_changes_the_key_and_the_new_one_wins() {
    let a = store().await;
    let b = store().await;
    a.add_peer(&peer("cccc", None)).await.unwrap();
    b.merge_group_key(&a.group_key().await.unwrap())
        .await
        .unwrap();
    let old = a.group_key().await.unwrap();

    a.remove_peer("cccc").await.unwrap();
    let new = a.group_key().await.unwrap();
    assert!(new.epoch > old.epoch);

    assert!(b.merge_group_key(&new).await.unwrap());
    assert!(!a.merge_group_key(&old).await.unwrap(), "the old key loses");
    assert_eq!(b.group_key().await.unwrap(), new);
}

#[tokio::test]
async fn learning_of_a_removal_changes_the_key_too() {
    let a = store().await;
    let b = store().await;
    a.add_peer(&peer("cccc", None)).await.unwrap();
    pass(&a, &b, "bbbb").await;
    // Both start from the key C knows.
    let shared = a.group_key().await.unwrap();
    b.merge_group_key(&shared).await.unwrap();

    a.remove_peer("cccc").await.unwrap();
    pass(&a, &b, "bbbb").await;

    // B made a new key itself, so even a key from A that C saw cannot be the
    // one left: C never knows the key the group ends with.
    let b_key = b.group_key().await.unwrap();
    assert_ne!(b_key, shared);
    assert!(b_key.epoch > shared.epoch);
}

#[tokio::test]
async fn a_key_reads_back_after_reopening() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sets.db");
    let key = Store::open(&path).await.unwrap().group_key().await.unwrap();

    let again = Store::open(&path).await.unwrap().group_key().await.unwrap();

    assert_eq!(key, again);
}

#[test]
fn a_key_never_shows_its_bytes_in_logs() {
    let key = GroupKey::generate(1);

    assert_eq!(format!("{key:?}"), "GroupKey { epoch: 1, .. }");
}

#[test]
fn a_member_list_survives_the_wire() {
    let member = Member {
        endpoint_id: "cccc".into(),
        name: Some("C".into()),
        relay: Some(Url::parse("https://relay.example.com/").unwrap()),
        version: 3,
        removed: true,
    };

    let json = serde_json::to_string(&member).unwrap();

    assert_eq!(serde_json::from_str::<Member>(&json).unwrap(), member);
}

/// Opens `path` with only the migrations from before sync groups.
async fn open_before_groups(path: &Path) -> sqlx::SqlitePool {
    let old = tempfile::tempdir().unwrap();
    let migrations = Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
    for name in ["0001_init.sql", "0002_peers.sql", "0003_replicas.sql"] {
        std::fs::copy(migrations.join(name), old.path().join(name)).unwrap();
    }
    let options = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true);
    let pool = sqlx::SqlitePool::connect_with(options).await.unwrap();
    sqlx::migrate::Migrator::new(old.path())
        .await
        .unwrap()
        .run(&pool)
        .await
        .unwrap();
    pool
}

#[tokio::test]
async fn devices_paired_before_groups_become_members() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sets.db");
    let pool = open_before_groups(&path).await;
    sqlx::query("INSERT INTO peers (endpoint_id, name, relay_url) VALUES ('bbbb', 'B', NULL)")
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;

    let store = Store::open(&path).await.unwrap();

    assert_eq!(store.peers().await.unwrap(), [peer("bbbb", Some("B"))]);
    let members = store.members().await.unwrap();
    assert_eq!(members.len(), 1);
    assert!(!members[0].removed);
    assert!(members[0].version > 0);
}
