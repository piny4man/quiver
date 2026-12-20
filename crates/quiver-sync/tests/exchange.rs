//! The sync exchange between two stores, over an in-memory pipe.

use quiver_core::{NewTabSet, Store, TabEntry, TabSet};
use quiver_sync::{ExchangeError, Exchanged, exchange};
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

/// Runs both sides of one exchange.
async fn sync(a: &Store, b: &Store) -> (Exchanged, Exchanged) {
    let (left, right) = duplex(64 * 1024);
    let (left_recv, left_send) = split(left);
    let (right_recv, right_send) = split(right);

    let (a_result, b_result) = tokio::join!(
        exchange(a, left_recv, left_send),
        exchange(b, right_recv, right_send)
    );
    (a_result.unwrap(), b_result.unwrap())
}

/// Every set, tombstones included, in id order.
async fn everything(store: &Store) -> Vec<TabSet> {
    let mut stamps = store.stamps().await.unwrap();
    stamps.sort_by_key(|s| s.id);
    let mut sets = Vec::new();
    for stamp in stamps {
        sets.push(store.get(stamp.id).await.unwrap().unwrap());
    }
    sets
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
            rejected: 0
        }
    );
    assert_eq!(
        on_b,
        Exchanged {
            sent: 1,
            applied: 1,
            rejected: 0
        }
    );
    assert_eq!(everything(&a).await, everything(&b).await);
    assert_eq!(a.list().await.unwrap().len(), 2);
}

#[tokio::test]
async fn the_later_edit_wins_on_both_sides() {
    let (a, b) = (store().await, store().await);
    let set = create(&a, "Work").await;
    sync(&a, &b).await;

    let mut on_a = set.clone();
    on_a.name = "Edited on A".into();
    a.update(&on_a).await.unwrap();
    let mut on_b = b.get(set.id).await.unwrap().unwrap();
    on_b.name = "Edited on B".into();
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    b.update(&on_b).await.unwrap();

    sync(&a, &b).await;

    assert_eq!(a.get(set.id).await.unwrap().unwrap().name, "Edited on B");
    assert_eq!(everything(&a).await, everything(&b).await);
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
    let (result, _right) = tokio::join!(exchange(&a, left_recv, left_send), peer);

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
    let (result, _right) = tokio::join!(exchange(&a, left_recv, left_send), peer);

    assert!(
        matches!(result, Err(ExchangeError::Decode(_))),
        "{result:?}"
    );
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

        let first = everything(&stores[0]).await;
        for other in &stores[1..] {
            assert_eq!(everything(other).await, first, "seed {seed}");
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
        exchange(&a, CutAtEnd(left_recv), left_send),
        exchange(&b, right_recv, right_send)
    );

    b_result.unwrap();
    let ExchangeError::Unconfirmed(done) = a_result.unwrap_err() else {
        panic!("a cut after the merge is reported as unconfirmed");
    };
    assert_eq!(done.applied, 1);
    assert_eq!(everything(&a).await.len(), 1);
}
