//! Tab set data model (Spec v0, section 5).

use std::fmt;
use std::str::FromStr;

use chrono::{DateTime, Utc};
use url::Url;
use uuid::Uuid;

/// Identifies a machine. Each device counts its own writes to a set.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(transparent)]
pub struct DeviceId(pub Uuid);

impl DeviceId {
    pub fn new() -> Self {
        Self(Uuid::now_v7())
    }
}

impl Default for DeviceId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for DeviceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// Browser family a set is pinned to. `Other` holds the `.desktop` id or binary name.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum BrowserKind {
    Brave,
    Zen,
    Firefox,
    Other(String),
}

impl fmt::Display for BrowserKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Brave => f.write_str("brave"),
            Self::Zen => f.write_str("zen"),
            Self::Firefox => f.write_str("firefox"),
            Self::Other(name) => write!(f, "other:{name}"),
        }
    }
}

impl FromStr for BrowserKind {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "brave" => Ok(Self::Brave),
            "zen" => Ok(Self::Zen),
            "firefox" => Ok(Self::Firefox),
            _ => match s.strip_prefix("other:") {
                Some(name) if !name.is_empty() => Ok(Self::Other(name.to_owned())),
                _ => Err(format!("unknown browser kind: {s:?}")),
            },
        }
    }
}

/// Where a set opens. Both `None` = the system default browser, default profile.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LaunchTarget {
    pub browser: Option<BrowserKind>,
    /// Brave profile directory or Firefox/Zen profile name.
    pub profile: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabEntry {
    pub url: Url,
    pub title: Option<String>,
    /// Zero-based order inside the set. The store derives it from `Vec` order.
    pub position: u32,
}

impl TabEntry {
    pub fn new(url: Url) -> Self {
        Self {
            url,
            title: None,
            position: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabSet {
    /// UUID v7.
    pub id: Uuid,
    pub name: String,
    /// For the Quiver UI only.
    pub color: Option<String>,
    pub tabs: Vec<TabEntry>,
    pub target: LaunchTarget,
    /// Millisecond precision, strictly increasing per set. For display only:
    /// sync merges by version counters, so a wrong clock cannot pick a winner.
    pub updated_at: DateTime<Utc>,
    pub updated_by: DeviceId,
    /// Tombstone for sync. A deleted set keeps its tabs, so a conflict can
    /// bring it back.
    pub deleted: bool,
}

/// Another device this one syncs with. Filled in by pairing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Peer {
    /// The peer's iroh endpoint id.
    pub endpoint_id: String,
    pub name: Option<String>,
    /// The relay the peer was last seen on, if it differs from ours.
    pub relay: Option<Url>,
}

/// A device's record in the sync group's member list, as members pass it on.
///
/// The record with the higher `version` wins. At the same version a removal
/// wins, so a device removed on one member cannot come back from another
/// member's older list.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Member {
    pub endpoint_id: String,
    /// The name the sender shows. Used only for a device not yet known here.
    pub name: Option<String>,
    pub relay: Option<Url>,
    pub version: u64,
    pub removed: bool,
}

/// The key every member of a sync group shares. Neither the relay nor the
/// change queue sees it.
///
/// Members keep the greatest key by `(epoch, key)`. Removing a member makes a
/// new key with a higher epoch, which the removed device never receives.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub struct GroupKey {
    pub epoch: u64,
    pub key: [u8; 32],
}

impl GroupKey {
    /// A new random key for `epoch`.
    pub fn generate(epoch: u64) -> Self {
        let mut key = [0; 32];
        getrandom::fill(&mut key).expect("the system has a random source");
        Self { epoch, key }
    }
}

impl fmt::Debug for GroupKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GroupKey")
            .field("epoch", &self.epoch)
            .finish_non_exhaustive()
    }
}

/// Input for [`crate::Store::create`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NewTabSet {
    pub name: String,
    pub color: Option<String>,
    pub tabs: Vec<TabEntry>,
    pub target: LaunchTarget,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_kind_round_trips_through_its_string_form() {
        for kind in [
            BrowserKind::Brave,
            BrowserKind::Zen,
            BrowserKind::Firefox,
            BrowserKind::Other("vivaldi".into()),
        ] {
            assert_eq!(kind.to_string().parse::<BrowserKind>(), Ok(kind));
        }
    }

    #[test]
    fn browser_kind_rejects_unknown_and_empty_other() {
        assert!("opera".parse::<BrowserKind>().is_err());
        assert!("other:".parse::<BrowserKind>().is_err());
    }
}

/// Per-machine sync settings. Never synced: they live in the local `meta` table.
///
/// The relay token is not here: it is a secret and lives in the system keyring.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncSettings {
    /// Off by default: with sync off, Quiver makes no network connections.
    pub enabled: bool,
    /// The user's own iroh relay. `None` means devices sync only on the same network.
    pub relay: Option<Url>,
    /// The user's own change queue, which holds encrypted changes for devices
    /// that are off. `None` means devices sync only while both are on.
    pub queue: Option<Url>,
}

/// Per-machine launch settings. Never synced: they live in the local `meta` table.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LaunchSettings {
    /// Off by default. When on, a set whose browser Quiver does not support
    /// opens through `xdg-open`, one call per URL, instead of in the first
    /// installed browser Quiver supports.
    pub xdg_open_fallback: bool,
}
