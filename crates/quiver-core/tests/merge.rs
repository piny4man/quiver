//! Merging sets from other devices, and the peer list.

use quiver_core::{Conflict, Keep, NewTabSet, Peer, Store, TabEntry};
use url::Url;
use uuid::Uuid;

fn tab(url: &str) -> TabEntry {
    TabEntry::new(Url::parse(url).unwrap())
}

/// Sends every set `from` has to `to`, as one exchange would.
async fn send(from: &Store, to: &Store) -> usize {
    let mut applied = 0;
    for (id, _) in from.clocks().await.unwrap() {
        let replica = from.replica(id).await.unwrap().unwrap();
        if to.merge(&replica).await.unwrap() {
            applied += 1;
        }
    }
    applied
}

async fn meet(a: &Store, b: &Store) {
    send(a, b).await;
    send(b, a).await;
}

/// Two devices sharing one set named Work with two tabs.
async fn pair() -> (Store, Store, Uuid) {
    let a = Store::open_in_memory().await.unwrap();
    let b = Store::open_in_memory().await.unwrap();
    let set = a
        .create(NewTabSet {
            name: "Work".into(),
            tabs: vec![tab("https://a.example/"), tab("https://b.example/")],
            ..Default::default()
        })
        .await
        .unwrap();
    send(&a, &b).await;
    (a, b, set.id)
}

async fn edit(store: &Store, id: Uuid, change: impl FnOnce(&mut quiver_core::TabSet)) {
    let mut set = store.get(id).await.unwrap().unwrap();
    change(&mut set);
    store.update(&set).await.unwrap();
}

#[tokio::test]
async fn an_unknown_set_is_added() {
    let (a, b, id) = pair().await;

    assert_eq!(b.get(id).await.unwrap(), a.get(id).await.unwrap());
}

#[tokio::test]
async fn the_same_set_twice_is_applied_once() {
    let (a, b, _) = pair().await;

    assert_eq!(send(&a, &b).await, 0);
    assert_eq!(send(&b, &a).await, 0);
}

#[tokio::test]
async fn tabs_added_apart_are_both_kept() {
    let (a, b, id) = pair().await;
    edit(&a, id, |s| s.tabs.push(tab("https://from-a.example/"))).await;
    edit(&b, id, |s| s.tabs.push(tab("https://from-b.example/"))).await;

    meet(&a, &b).await;

    let here = a.get(id).await.unwrap().unwrap();
    assert_eq!(here.tabs.len(), 4);
    assert_eq!(here.tabs, b.get(id).await.unwrap().unwrap().tabs);
    assert!(a.conflicts().await.unwrap().is_empty());
    assert!(b.conflicts().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_rename_and_a_color_change_apart_are_both_kept() {
    let (a, b, id) = pair().await;
    edit(&a, id, |s| s.name = "Job".into()).await;
    edit(&b, id, |s| s.color = Some("plum".into())).await;

    meet(&a, &b).await;

    for store in [&a, &b] {
        let set = store.get(id).await.unwrap().unwrap();
        assert_eq!(set.name, "Job");
        assert_eq!(set.color.as_deref(), Some("plum"));
    }
}

#[tokio::test]
async fn different_renames_wait_as_one_conflict_until_resolved() {
    let (a, b, id) = pair().await;
    edit(&a, id, |s| s.name = "Job".into()).await;
    edit(&b, id, |s| s.name = "Office".into()).await;

    meet(&a, &b).await;

    let listed = a.conflicts().await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].set.id, id);
    assert_eq!(
        listed[0].conflicts,
        vec![Conflict::Name {
            mine: "Job".into(),
            theirs: "Office".into(),
        }]
    );

    a.resolve(id, Keep::Theirs).await.unwrap();
    meet(&a, &b).await;

    for store in [&a, &b] {
        assert_eq!(store.get(id).await.unwrap().unwrap().name, "Office");
        assert!(store.conflicts().await.unwrap().is_empty());
    }
}

#[tokio::test]
async fn keep_both_saves_their_version_as_a_new_set() {
    let (a, b, id) = pair().await;
    edit(&a, id, |s| s.name = "Job".into()).await;
    edit(&b, id, |s| s.name = "Office".into()).await;
    meet(&a, &b).await;

    let copy = a.resolve(id, Keep::Both).await.unwrap().expect("a copy");

    let mut names: Vec<String> = a
        .list()
        .await
        .unwrap()
        .into_iter()
        .map(|s| s.name)
        .collect();
    names.sort();
    assert_eq!(names, ["Job", "Office"]);
    assert_eq!(a.get(copy.id).await.unwrap(), Some(copy));
}

#[tokio::test]
async fn a_delete_against_an_edit_is_a_conflict_and_keep_theirs_restores_the_set() {
    let (a, b, id) = pair().await;
    a.delete(id).await.unwrap();
    edit(&b, id, |s| s.tabs.push(tab("https://more.example/"))).await;

    meet(&a, &b).await;

    assert!(a.list().await.unwrap().is_empty());
    let listed = a.conflicts().await.unwrap();
    assert_eq!(listed[0].conflicts, vec![Conflict::Deleted { here: true }]);

    a.resolve(id, Keep::Theirs).await.unwrap();

    let restored = a.list().await.unwrap();
    assert_eq!(restored.len(), 1);
    assert_eq!(restored[0].tabs.len(), 3);
}

#[tokio::test]
async fn resolving_a_set_without_conflicts_is_refused() {
    let (a, _, id) = pair().await;

    assert!(a.resolve(id, Keep::Mine).await.is_err());
}

#[tokio::test]
async fn a_merge_with_an_empty_name_is_refused() {
    let (a, b, id) = pair().await;
    let mut bad = a.replica(id).await.unwrap().unwrap();
    let shown = a.get(id).await.unwrap().unwrap();
    let mut next = shown.clone();
    next.name = " ".into();
    bad = bad.edit(&shown, &next, a.device_id(), shown.updated_at);

    assert!(b.merge(&bad).await.is_err());
    assert_eq!(b.get(id).await.unwrap().unwrap().name, "Work");
}

#[tokio::test]
async fn clocks_cover_every_set_including_tombstones() {
    let store = Store::open_in_memory().await.unwrap();
    let kept = store
        .create(NewTabSet {
            name: "Kept".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    let gone = store
        .create(NewTabSet {
            name: "Gone".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    store.delete(gone.id).await.unwrap();

    let mut ids: Vec<Uuid> = store
        .clocks()
        .await
        .unwrap()
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    ids.sort();

    let mut expected = vec![kept.id, gone.id];
    expected.sort();
    assert_eq!(ids, expected);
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
