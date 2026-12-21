//! The sync exchange: how two devices bring each other up to date.
//!
//! Both sides run the same steps at once:
//!
//! 1. Send the version counters of every set, tombstones included, and read
//!    the peer's.
//! 2. Send each set the peer lacks or has not seen every change of, and read
//!    the peer's.
//! 3. Merge what arrived. Changes made apart are combined; values both sides
//!    changed differently stay as conflicts until someone settles them.
//! 4. Close the sending side and wait for the peer to close too. The peer
//!    closes only after step 3, so once this returns both sides are done.
//!    If the connection drops here instead, the merge has already happened:
//!    [`ExchangeError::Unconfirmed`] carries what it did.
//!
//! Counters are one entry per device that edited a set, so even hundreds of
//! sets cost a few KB. Each message is a big-endian `u32` length followed by
//! that much JSON.

use std::collections::HashMap;

use quiver_core::{Clock, Replica, Store};
use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use uuid::Uuid;

/// The largest message accepted: far above any real set list.
const MAX_MESSAGE: usize = 16 * 1024 * 1024;

/// The iroh protocol id for Quiver sync. Version 2 merges by version
/// counters; builds that speak version 1 cannot connect to it.
pub const ALPN: &[u8] = b"quiver/sync/2";

/// What one side of an exchange did.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Exchanged {
    /// Sets sent because the peer lacked them or missed some of their changes.
    pub sent: usize,
    /// Sets from the peer that changed the local copy.
    pub applied: usize,
    /// Sets from the peer that were invalid, such as an empty name.
    pub rejected: usize,
}

#[derive(Debug, thiserror::Error)]
pub enum ExchangeError {
    #[error("connection error: {0}")]
    Io(#[from] std::io::Error),
    #[error("the peer sent {0} bytes in one message, more than allowed")]
    TooLarge(usize),
    #[error("the peer sent something unreadable: {0}")]
    Decode(String),
    #[error("store error: {0}")]
    Store(#[from] quiver_core::Error),
    /// The sets were merged, but the connection dropped before the peer
    /// confirmed it was done too.
    #[error("the connection dropped before the device confirmed the sync")]
    Unconfirmed(Exchanged),
}

/// Runs one exchange with a peer over `recv` and `send`. See the module docs.
pub async fn exchange<R, W>(
    store: &Store,
    mut recv: R,
    mut send: W,
) -> Result<Exchanged, ExchangeError>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let ours = store.clocks().await?;
    let (wrote, theirs) = tokio::join!(
        write_message(&mut send, &ours),
        read_message::<_, Vec<(Uuid, Clock)>>(&mut recv)
    );
    wrote?;
    let theirs: HashMap<Uuid, Clock> = theirs?.into_iter().collect();

    let mut outgoing = Vec::new();
    for (id, clock) in &ours {
        if theirs.get(id).is_none_or(|their| !clock.le(their))
            && let Some(replica) = store.replica(*id).await?
        {
            outgoing.push(replica);
        }
    }
    // Each set is read on its own, so one bad set does not spoil the rest.
    let (wrote, incoming) = tokio::join!(
        write_message(&mut send, &outgoing),
        read_message::<_, Vec<serde_json::Value>>(&mut recv)
    );
    wrote?;

    let mut done = Exchanged {
        sent: outgoing.len(),
        ..Exchanged::default()
    };
    for value in incoming? {
        let Some(replica) = serde_json::from_value::<Replica>(value)
            .ok()
            .filter(|replica| replica.validate().is_ok())
        else {
            done.rejected += 1;
            continue;
        };
        if store.merge(&replica).await? {
            done.applied += 1;
        }
    }

    let confirmed = async {
        send.shutdown().await?;
        let mut rest = [0u8; 64];
        while recv.read(&mut rest).await? > 0 {}
        Ok::<_, std::io::Error>(())
    }
    .await;
    confirmed
        .map(|()| done)
        .map_err(|_| ExchangeError::Unconfirmed(done))
}

pub(crate) async fn write_message<W, T>(send: &mut W, value: &T) -> Result<(), ExchangeError>
where
    W: AsyncWrite + Unpin,
    T: Serialize,
{
    let bytes = serde_json::to_vec(value).map_err(|e| ExchangeError::Decode(e.to_string()))?;
    let len = u32::try_from(bytes.len()).map_err(|_| ExchangeError::TooLarge(bytes.len()))?;
    send.write_all(&len.to_be_bytes()).await?;
    send.write_all(&bytes).await?;
    send.flush().await?;
    Ok(())
}

pub(crate) async fn read_message<R, T>(recv: &mut R) -> Result<T, ExchangeError>
where
    R: AsyncRead + Unpin,
    T: DeserializeOwned,
{
    let len = recv.read_u32().await? as usize;
    if len > MAX_MESSAGE {
        return Err(ExchangeError::TooLarge(len));
    }
    let mut bytes = vec![0; len];
    recv.read_exact(&mut bytes).await?;
    serde_json::from_slice(&bytes).map_err(|e| ExchangeError::Decode(e.to_string()))
}
