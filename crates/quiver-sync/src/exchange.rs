//! The sync exchange: how two devices bring each other up to date.
//!
//! Both sides run the same steps at once:
//!
//! 1. Send the stamp of every set, tombstones included, and read the peer's.
//! 2. Send each set the peer lacks or has an older copy of, and read the peer's.
//! 3. Merge what arrived: last write wins per set.
//! 4. Close the sending side and wait for the peer to close too. The peer
//!    closes only after step 3, so once this returns both sides are done.
//!    If the connection drops here instead, the merge has already happened:
//!    [`ExchangeError::Unconfirmed`] carries what it did.
//!
//! Stamps are a few dozen bytes per set, so even hundreds of sets cost a few KB.
//! Each message is a big-endian `u32` length followed by that much JSON.

use std::collections::HashMap;
use std::str::FromStr;

use chrono::DateTime;
use quiver_core::{BrowserKind, DeviceId, LaunchTarget, Stamp, Store, TabEntry, TabSet};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use url::Url;
use uuid::Uuid;

/// The largest message accepted: far above any real set list.
const MAX_MESSAGE: usize = 16 * 1024 * 1024;

/// The iroh protocol id for Quiver sync.
pub const ALPN: &[u8] = b"quiver/sync/1";

/// What one side of an exchange did.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Exchanged {
    /// Sets sent because the peer lacked them or had an older copy.
    pub sent: usize,
    /// Sets from the peer that won over the local copy.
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
    let ours = store.stamps().await?;
    let wire: Vec<WireStamp> = ours.iter().map(WireStamp::from).collect();
    let (wrote, theirs) = tokio::join!(
        write_message(&mut send, &wire),
        read_message::<_, Vec<WireStamp>>(&mut recv)
    );
    wrote?;
    let theirs: HashMap<Uuid, Stamp> = theirs?
        .into_iter()
        .map(|stamp| Ok((stamp.id, stamp.into_stamp()?)))
        .collect::<Result<_, ExchangeError>>()?;

    let mut outgoing = Vec::new();
    for stamp in &ours {
        if theirs.get(&stamp.id).is_none_or(|their| stamp > their)
            && let Some(set) = store.get(stamp.id).await?
        {
            outgoing.push(WireSet::from(&set));
        }
    }
    let (wrote, incoming) = tokio::join!(
        write_message(&mut send, &outgoing),
        read_message::<_, Vec<WireSet>>(&mut recv)
    );
    wrote?;

    let mut done = Exchanged {
        sent: outgoing.len(),
        ..Exchanged::default()
    };
    for set in incoming? {
        let Some(set) = set.into_set() else {
            done.rejected += 1;
            continue;
        };
        match store.merge(&set).await {
            Ok(true) => done.applied += 1,
            Ok(false) => {}
            Err(quiver_core::Error::EmptyName) => done.rejected += 1,
            Err(e) => return Err(e.into()),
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

#[derive(Serialize, Deserialize)]
struct WireStamp {
    id: Uuid,
    at: i64,
    by: Uuid,
}

impl From<&Stamp> for WireStamp {
    fn from(stamp: &Stamp) -> Self {
        Self {
            id: stamp.id,
            at: stamp.updated_at.timestamp_millis(),
            by: stamp.updated_by.0,
        }
    }
}

impl WireStamp {
    fn into_stamp(self) -> Result<Stamp, ExchangeError> {
        Ok(Stamp {
            updated_at: DateTime::from_timestamp_millis(self.at)
                .ok_or_else(|| ExchangeError::Decode(format!("time {}", self.at)))?,
            updated_by: DeviceId(self.by),
            id: self.id,
        })
    }
}

#[derive(Serialize, Deserialize)]
struct WireSet {
    id: Uuid,
    name: String,
    color: Option<String>,
    browser: Option<String>,
    profile: Option<String>,
    tabs: Vec<WireTab>,
    at: i64,
    by: Uuid,
    deleted: bool,
}

#[derive(Serialize, Deserialize)]
struct WireTab {
    url: String,
    title: Option<String>,
}

impl From<&TabSet> for WireSet {
    fn from(set: &TabSet) -> Self {
        Self {
            id: set.id,
            name: set.name.clone(),
            color: set.color.clone(),
            browser: set.target.browser.as_ref().map(ToString::to_string),
            profile: set.target.profile.clone(),
            tabs: set
                .tabs
                .iter()
                .map(|tab| WireTab {
                    url: tab.url.to_string(),
                    title: tab.title.clone(),
                })
                .collect(),
            at: set.updated_at.timestamp_millis(),
            by: set.updated_by.0,
            deleted: set.deleted,
        }
    }
}

impl WireSet {
    /// The set, or `None` if any part of it is invalid.
    fn into_set(self) -> Option<TabSet> {
        let tabs = self
            .tabs
            .into_iter()
            .map(|tab| {
                Some(TabEntry {
                    title: tab.title,
                    ..TabEntry::new(Url::parse(&tab.url).ok()?)
                })
            })
            .collect::<Option<Vec<_>>>()?;
        let browser = match self.browser {
            Some(browser) => Some(BrowserKind::from_str(&browser).ok()?),
            None => None,
        };
        Some(TabSet {
            id: self.id,
            name: self.name,
            color: self.color,
            tabs,
            target: LaunchTarget {
                browser,
                profile: self.profile,
            },
            updated_at: DateTime::from_timestamp_millis(self.at)?,
            updated_by: DeviceId(self.by),
            deleted: self.deleted,
        })
    }
}
