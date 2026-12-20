//! Tab set data model (Spec v0, section 5).

use std::fmt;
use std::str::FromStr;

use chrono::{DateTime, Utc};
use url::Url;
use uuid::Uuid;

/// Identifies the machine that last changed a record. Used for last-write-wins sync.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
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
    /// Millisecond precision, strictly increasing per set.
    pub updated_at: DateTime<Utc>,
    pub updated_by: DeviceId,
    /// Tombstone for sync. A deleted set keeps its id and stamps but no tabs.
    pub deleted: bool,
}

impl TabSet {
    /// What last-write-wins compares.
    pub fn stamp(&self) -> Stamp {
        Stamp {
            updated_at: self.updated_at,
            updated_by: self.updated_by,
            id: self.id,
        }
    }
}

/// The version of a set. A higher stamp wins: later `updated_at` first, then the
/// higher device id, so every device picks the same winner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Stamp {
    pub updated_at: DateTime<Utc>,
    pub updated_by: DeviceId,
    pub id: Uuid,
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
}

/// Per-machine launch settings. Never synced: they live in the local `meta` table.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LaunchSettings {
    /// Off by default. When on, a set whose browser Quiver does not support
    /// opens through `xdg-open`, one call per URL, instead of in the first
    /// installed browser Quiver supports.
    pub xdg_open_fallback: bool,
}
