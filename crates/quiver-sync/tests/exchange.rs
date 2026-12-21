//! The sync exchange between two stores, over an in-memory pipe.

use iroh::SecretKey;
use quiver_core::{Conflict, GroupKey, Keep, NewTabSet, Peer, Replica, Store, TabEntry, TabSet};
use quiver_sync::{ALPN, ExchangeError, Exchanged, exchange};
use std::pin::Pin;
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, AsyncWriteExt, ReadBuf, duplex, split};
use url::Url;

async fn store() -> Store {
    Store::open_in_memory().await.unwrap()
}

async fn create(store: &Store, name: &str) -> TabSet {
    store
        .create(NewTabSet {
            name: name.into(),
            tabs: vec![TabEntry::new(Url::parse("https://example.com/").unwrap())],
            ..Default::default()
        })
        .await
        .unwrap()
}

/// The endpoint ids the plain tests run as. Only member records need real ids.
const A: &str = "a";
const B: &str = "b";

fn new_id() -> String {
    SecretKey::generate().public().to_string()
}

/// Runs both sides of one exchange.
async fn sync(a: &Store, b: &Store) -> (Exchanged, Exchanged) {
    let (on_a, on_b) = sync_as((a, A), (b, B)).await;
    (on_a.unwrap(), on_b.unwrap())
}

type Outcome = Result<Exchanged, ExchangeError>;

async fn sync_as((a, a_id): (&Store, &str), (b, b_id): (&Store, &str)) -> (Outcome, Outcome) {
    let (left, right) = duplex(64 * 1024);
    let (left_recv, left_send) = split(left);
    let (right_recv, right_send) = split(right);

    let (a_result, b_result) = tokio::join!(
        exchange(a, a_id, b_id, left_recv, left_send),
        exchange(b, b_id, a_id, right_recv, right_send)
    );
    (a_result, b_result)
}

/// The merge state of every set, tombstones included, in id order.
async fn everything(store: &Store) -> Vec<Replica> {
    let mut clocks = store.clocks().await.unwrap();
    clocks.sort_by_key(|(id, _)| *id);
    let mut replicas = Vec::new();
    for (id, _) in clocks {
        replicas.push(store.replica(id).await.unwrap().unwrap());
    }
    replicas
}

/// Every set as shown, tombstones included, in id order.
async fn shown(store: &Store) -> Vec<TabSet> {
    let mut sets = Vec::new();
    for replica in everything(store).await {
        sets.push(store.get(replica.id).await.unwrap().unwrap());
    }
    sets
}

#[test]
fn the_protocol_says_it_passes_the_group_first() {
    assert_eq!(ALPN, b"quiver/sync/3");
}

#[tokio::test]
async fn each_side_gets_the_sets_it_lacks() {
    let (a, b) = (store().await, store().await);
    create(&a, "From A").await;
    create(&b, "From B").await;

    let (on_a, on_b) = sync(&a, &b).await;

    assert_eq!(
        on_a,
        Exchanged {
            sent: 1,
            applied: 1,
            rejected: 0,
            members: 0,
        }
    );
    assert_eq!(
        on_b,
        Exchanged {
            sent: 1,
            applied: 1,
            rejected: 0,
            members: 0,
        }
    );
    assert_eq!(shown(&a).await, shown(&b).await);
    assert_eq!(a.list().await.unwrap().len(), 2);
}

#[tokio::test]
async fn an_edit_made_after_seeing_the_other_wins_whatever_the_times() {
    let (a, b) = (store().await, store().await);
    let set = create(&a, "Work").await;
    sync(&a, &b).await;

    let mut on_a = set.clone();
    on_a.name = "Edited on A".into();
    a.update(&on_a).await.unwrap();
    sync(&a, &b).await;
    let mut on_b = b.get(set.id).await.unwrap().unwrap();
    on_b.name = "Edited on B".into();
    b.update(&on_b).await.unwrap();

    sync(&a, &b).await;

    assert_eq!(a.get(set.id).await.unwrap().unwrap().name, "Edited on B");
    assert!(a.conflicts().await.unwrap().is_empty());
    assert_eq!(shown(&a).await, shown(&b).await);
}

#[tokio::test]
async fn edits_apart_are_merged_and_clashes_wait_until_resolved() {
    let (a, b) = (store().await, store().await);
    let set = create(&a, "Work").await;
    sync(&a, &b).await;

    let mut on_a = set.clone();
    on_a.name = "Edited on A".into();
    on_a.tabs
        .push(TabEntry::new(Url::parse("https://a.example/").unwrap()));
    a.update(&on_a).await.unwrap();
    let mut on_b = b.get(set.id).await.unwrap().unwrap();
    on_b.name = "Edited on B".into();
    on_b.color = Some("plum".into());
    b.update(&on_b).await.unwrap();

    sync(&a, &b).await;

    let here = a.get(set.id).await.unwrap().unwrap();
    assert_eq!(here.name, "Edited on A");
    assert_eq!(here.color.as_deref(), Some("plum"));
    assert_eq!(here.tabs.len(), 2);
    assert_eq!(
        a.conflicts().await.unwrap()[0].conflicts,
        vec![Conflict::Name {
            mine: "Edited on A".into(),
            theirs: "Edited on B".into(),
        }]
    );

    b.resolve(set.id, Keep::Mine).await.unwrap();
    sync(&a, &b).await;

    assert_eq!(a.get(set.id).await.unwrap().unwrap().name, "Edited on B");
    assert!(a.conflicts().await.unwrap().is_empty());
    assert_eq!(shown(&a).await, shown(&b).await);
}

#[tokio::test]
async fn a_delete_reaches_the_other_side() {
    let (a, b) = (store().await, store().await);
    let set = create(&a, "Old").await;
    sync(&a, &b).await;

    b.delete(set.id).await.unwrap();
    sync(&a, &b).await;

    assert!(a.list().await.unwrap().is_empty());
    assert!(a.get(set.id).await.unwrap().unwrap().deleted);
}

#[tokio::test]
async fn nothing_moves_once_both_sides_agree() {
    let (a, b) = (store().await, store().await);
    create(&a, "One").await;
    create(&b, "Two").await;
    sync(&a, &b).await;

    let (on_a, on_b) = sync(&a, &b).await;

    assert_eq!(on_a, Exchanged::default());
    assert_eq!(on_b, Exchanged::default());
}

#[tokio::test]
async fn a_huge_frame_is_refused() {
    let a = store().await;
    let (left, mut right) = duplex(1024);
    let (left_recv, left_send) = split(left);

    let peer = async {
        right.write_all(&u32::MAX.to_be_bytes()).await.unwrap();
        right
    };
    let (result, _right) = tokio::join!(exchange(&a, A, B, left_recv, left_send), peer);

    assert!(
        matches!(result, Err(ExchangeError::TooLarge(_))),
        "{result:?}"
    );
}

#[tokio::test]
async fn garbage_is_an_error_not_a_panic() {
    let a = store().await;
    let (left, mut right) = duplex(1024);
    let (left_recv, left_send) = split(left);

    let peer = async {
        right.write_all(&5u32.to_be_bytes()).await.unwrap();
        right.write_all(b"nope!").await.unwrap();
        right
    };
    let (result, _right) = tokio::join!(exchange(&a, A, B, left_recv, left_send), peer);

    assert!(
        matches!(result, Err(ExchangeError::Decode(_))),
        "{result:?}"
    );
}

#[tokio::test]
async fn one_bad_set_is_rejected_and_the_rest_still_merge() {
    let (a, b) = (store().await, store().await);
    let good = create(&b, "Good").await;
    let replica = b.replica(good.id).await.unwrap().unwrap();
    let sets = serde_json::to_vec(&serde_json::json!([{ "id": "not a set" }, replica])).unwrap();

    let (left, mut right) = duplex(64 * 1024);
    let (left_recv, left_send) = split(left);
    let key = serde_json::to_vec(&GroupKey::generate(1)).unwrap();
    let peer = async {
        // Members, key, clocks, sets.
        for frame in [&b"[]"[..], &key, b"[]", &sets] {
            right
                .write_all(&(frame.len() as u32).to_be_bytes())
                .await
                .unwrap();
            right.write_all(frame).await.unwrap();
        }
        right.shutdown().await.unwrap();
        right
    };
    let (result, _right) = tokio::join!(exchange(&a, A, B, left_recv, left_send), peer);

    assert_eq!(
        result.unwrap(),
        Exchanged {
            sent: 0,
            applied: 1,
            rejected: 1,
            members: 0,
        }
    );
    assert_eq!(a.get(good.id).await.unwrap().unwrap().name, "Good");
}

/// A tiny deterministic generator, so a failure always replays the same way.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

#[tokio::test]
async fn random_edits_and_syncs_always_converge() {
    for seed in 1..=20u64 {
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let stores = [store().await, store().await, store().await];

        for step in 0..40 {
            let here = &stores[rng.below(3)];
            let live = here.list().await.unwrap();
            match rng.below(4) {
                0 => {
                    create(here, &format!("set {step}")).await;
                }
                1 if !live.is_empty() => {
                    let mut set = live[rng.below(live.len())].clone();
                    set.name = format!("edit {step}");
                    here.update(&set).await.unwrap();
                }
                2 if !live.is_empty() => {
                    here.delete(live[rng.below(live.len())].id).await.unwrap();
                }
                _ => {
                    let (i, j) = (rng.below(3), rng.below(3));
                    if i != j {
                        sync(&stores[i], &stores[j]).await;
                    }
                }
            }
        }

        // Two rounds over every pair reach every store.
        for _ in 0..2 {
            for (i, j) in [(0, 1), (1, 2), (0, 2)] {
                sync(&stores[i], &stores[j]).await;
            }
        }

        // Every store holds the same merge state; sets without a conflict
        // also show the same everywhere.
        let first = everything(&stores[0]).await;
        for other in &stores[1..] {
            assert_eq!(everything(other).await, first, "seed {seed}");
        }
        for replica in first.iter().filter(|r| !r.has_conflicts()) {
            let set = stores[0].get(replica.id).await.unwrap();
            for other in &stores[1..] {
                assert_eq!(other.get(replica.id).await.unwrap(), set, "seed {seed}");
            }
        }
    }
}

/// A reader whose end of stream arrives as an error, the way a connection
/// the peer has already closed looks.
struct CutAtEnd<R>(R);

impl<R: AsyncRead + Unpin> AsyncRead for CutAtEnd<R> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        match Pin::new(&mut self.0).poll_read(cx, buf) {
            Poll::Ready(Ok(())) if buf.filled().len() == before && buf.remaining() > 0 => {
                Poll::Ready(Err(std::io::ErrorKind::ConnectionReset.into()))
            }
            other => other,
        }
    }
}

#[tokio::test]
async fn a_cut_after_the_merge_keeps_what_was_applied() {
    let (a, b) = (store().await, store().await);
    create(&b, "Home").await;
    let (left, right) = duplex(64 * 1024);
    let (left_recv, left_send) = split(left);
    let (right_recv, right_send) = split(right);

    let (a_result, b_result) = tokio::join!(
        exchange(&a, A, B, CutAtEnd(left_recv), left_send),
        exchange(&b, B, A, right_recv, right_send)
    );

    b_result.unwrap();
    let ExchangeError::Unconfirmed(done) = a_result.unwrap_err() else {
        panic!("a cut after the merge is reported as unconfirmed");
    };
    assert_eq!(done.applied, 1);
    assert_eq!(everything(&a).await.len(), 1);
}

async fn member(store: &Store, id: &str, name: &str) {
    store
        .add_peer(&Peer {
            endpoint_id: id.into(),
            name: Some(name.into()),
            relay: None,
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn the_member_list_and_key_pass_both_ways() {
    let (a, b) = (store().await, store().await);
    let (a_id, b_id, c_id) = (new_id(), new_id(), new_id());
    member(&a, &b_id, "B").await;
    member(&a, &c_id, "C").await;
    member(&b, &a_id, "A").await;

    let (on_a, on_b) = sync_as((&a, &a_id), (&b, &b_id)).await;

    assert_eq!(on_a.unwrap().members, 0);
    assert_eq!(on_b.unwrap().members, 1, "B learns of C, not of itself");
    let on_b: Vec<_> = b.peers().await.unwrap();
    assert_eq!(on_b.len(), 2);
    assert!(on_b.iter().any(|p| p.endpoint_id == c_id));
    assert_eq!(a.group_key().await.unwrap(), b.group_key().await.unwrap());
}

#[tokio::test]
async fn a_removed_device_gets_neither_the_key_nor_any_set() {
    let (a, b) = (store().await, store().await);
    let (a_id, b_id) = (new_id(), new_id());
    member(&a, &b_id, "B").await;
    member(&b, &a_id, "A").await;
    a.remove_peer(&b_id).await.unwrap();
    create(&a, "Secret").await;
    let b_key = b.group_key().await.unwrap();

    let (on_a, on_b) = sync_as((&a, &a_id), (&b, &b_id)).await;

    assert!(matches!(on_a, Err(ExchangeError::Removed(_))), "{on_a:?}");
    assert!(matches!(on_b, Err(ExchangeError::Removed(_))), "{on_b:?}");
    assert!(b.list().await.unwrap().is_empty());
    assert_eq!(b.group_key().await.unwrap(), b_key);
    assert_ne!(a.group_key().await.unwrap(), b_key);
}

#[tokio::test]
async fn a_removal_learned_mid_exchange_stops_it_before_the_key() {
    let (a, b) = (store().await, store().await);
    let (a_id, b_id, c_id) = (new_id(), new_id(), new_id());
    // B removed C; A still lists C and is the one C is syncing with.
    member(&b, &c_id, "C").await;
    member(&b, &a_id, "A").await;
    b.remove_peer(&c_id).await.unwrap();
    member(&a, &c_id, "C").await;
    let a_key = a.group_key().await.unwrap();

    let (on_a, on_b) = sync_as((&a, &a_id), (&b, &b_id)).await;
    on_a.unwrap();
    on_b.unwrap();

    assert!(
        a.peers()
            .await
            .unwrap()
            .iter()
            .all(|p| p.endpoint_id != c_id)
    );
    assert_ne!(
        a.group_key().await.unwrap(),
        a_key,
        "A made or took a new key"
    );
}
