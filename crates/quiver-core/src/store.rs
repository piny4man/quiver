//! Local SQLite store (sqlx).
//!
//! Every write stamps `updated_at` (unix millis, strictly increasing per set)
//! and `updated_by` (this store's device id), for display. Each set also keeps
//! its merge state, a [`Replica`], which sync merges by. Deletes leave a
//! tombstone with its tabs.

use std::path::Path;
use std::str::FromStr;
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Utc};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions, SqliteRow};
use sqlx::{ConnectOptions, Row, SqliteConnection, SqlitePool};
use url::Url;
use uuid::Uuid;

use crate::model::{
    BrowserKind, DeviceId, GroupKey, LaunchSettings, LaunchTarget, Member, NewTabSet, Peer,
    SyncSettings, TabEntry, TabSet,
};
use crate::replica::{Clock, Conflict, Delivered, Keep, Replica};

static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

const SYNC_ENABLED: &str = "sync.enabled";
const SYNC_RELAY_URL: &str = "sync.relay_url";
const SYNC_QUEUE_URL: &str = "sync.queue_url";
const LAUNCH_XDG_OPEN_FALLBACK: &str = "launch.xdg_open_fallback";

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("database error: {0}")]
    Db(#[from] sqlx::Error),
    #[error("migration error: {0}")]
    Migrate(#[from] sqlx::migrate::MigrateError),
    #[error("tab set {0} not found")]
    NotFound(Uuid),
    #[error("tab set {0} is deleted")]
    Deleted(Uuid),
    #[error("tab set name must not be empty")]
    EmptyName,
    #[error("corrupt row: {0}")]
    Corrupt(String),
    #[error("tab set {0} has no conflicts")]
    NoConflicts(Uuid),
    #[error("relay URL must start with http:// or https://")]
    RelayScheme,
    #[error("queue URL must start with http:// or https://")]
    QueueScheme,
}

/// A set as this device shows it, and what still waits to be settled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetConflicts {
    pub set: TabSet,
    pub conflicts: Vec<Conflict>,
}

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone)]
pub struct Store {
    pool: SqlitePool,
    device: DeviceId,
    /// Keeps an in-memory database alive, see [`Store::open_in_memory`].
    _memory: Option<Arc<Keeper>>,
}

/// A `peers` row as `members` reads it: id, name, relay, version, removed.
type MemberRow = (String, Option<String>, Option<String>, i64, bool);

/// An idle connection to an in-memory database. SQLite drops such a database
/// with its last connection, and sqlx closes a pooled connection whose query
/// was cancelled, as when a sync task stops mid-query.
struct Keeper(#[allow(dead_code)] Mutex<SqliteConnection>);

impl std::fmt::Debug for Keeper {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Keeper")
    }
}

impl Store {
    /// Opens (or creates) the database file and runs pending migrations.
    pub async fn open(path: &Path) -> Result<Self> {
        let options = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .foreign_keys(true);
        let pool = SqlitePoolOptions::new().connect_with(options).await?;
        Self::connect(pool, None).await
    }

    /// A private in-memory database, for tests and previews.
    pub async fn open_in_memory() -> Result<Self> {
        // A named, shared-cache database: the pool's connection and the
        // keeper see the same one, and it lasts as long as the keeper.
        let name = format!(
            "sqlite:file:quiver-{}?mode=memory&cache=shared",
            Uuid::now_v7()
        );
        let options = SqliteConnectOptions::from_str(&name)?.foreign_keys(true);
        let keeper = options.connect().await?;
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await?;
        Self::connect(pool, Some(Arc::new(Keeper(Mutex::new(keeper))))).await
    }

    async fn connect(pool: SqlitePool, memory: Option<Arc<Keeper>>) -> Result<Self> {
        MIGRATOR.run(&pool).await?;
        let device = load_or_create_device_id(&pool).await?;
        backfill_replicas(&pool).await?;
        Ok(Self {
            pool,
            device,
            _memory: memory,
        })
    }

    pub fn device_id(&self) -> DeviceId {
        self.device
    }

    pub async fn create(&self, new: NewTabSet) -> Result<TabSet> {
        let set = TabSet {
            id: Uuid::now_v7(),
            name: validated_name(&new.name)?,
            color: new.color,
            tabs: numbered(new.tabs),
            target: new.target,
            updated_at: now_millis(),
            updated_by: self.device,
            deleted: false,
        };

        let mut tx = self.pool.begin().await?;
        save(&mut tx, &set, &Replica::create(&set)).await?;
        tx.commit().await?;
        Ok(set)
    }

    /// Returns the set even if it is a tombstone (`deleted == true`).
    pub async fn get(&self, id: Uuid) -> Result<Option<TabSet>> {
        let mut conn = self.pool.acquire().await?;
        fetch(&mut conn, id).await
    }

    /// Live sets, sorted by name (case-insensitive).
    pub async fn list(&self) -> Result<Vec<TabSet>> {
        let mut conn = self.pool.acquire().await?;
        let rows = sqlx::query(
            "SELECT * FROM tab_sets WHERE deleted = 0 ORDER BY name COLLATE NOCASE, id",
        )
        .fetch_all(&mut *conn)
        .await?;

        let mut sets = Vec::with_capacity(rows.len());
        for row in &rows {
            let mut set = set_from_row(row)?;
            set.tabs = fetch_tabs(&mut conn, set.id).await?;
            sets.push(set);
        }
        Ok(sets)
    }

    /// Saves name, color, tabs and target. Tab positions follow `Vec` order.
    pub async fn update(&self, set: &TabSet) -> Result<TabSet> {
        let name = validated_name(&set.name)?;
        let mut tx = self.pool.begin().await?;
        let current = live(&mut tx, set.id).await?;
        let replica = load_replica(&mut tx, set.id).await?;

        let next = TabSet {
            name,
            tabs: numbered(set.tabs.clone()),
            ..set.clone()
        };
        let at = next_stamp(current.updated_at);
        let replica = replica.edit(&current, &next, self.device, at);
        let saved = replica.materialize(Some(&next))?;
        save(&mut tx, &saved, &replica).await?;
        tx.commit().await?;
        Ok(saved)
    }

    /// Marks the set deleted. The row stays as a tombstone, tabs included.
    pub async fn delete(&self, id: Uuid) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        let current = live(&mut tx, id).await?;
        let replica = load_replica(&mut tx, id)
            .await?
            .delete(self.device, next_stamp(current.updated_at));
        let saved = replica.materialize(Some(&current))?;
        save(&mut tx, &saved, &replica).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Every set's clock, tombstones included. What a peer compares against.
    pub async fn clocks(&self) -> Result<Vec<(Uuid, Clock)>> {
        let rows: Vec<(String, String)> =
            sqlx::query_as("SELECT id, clock FROM tab_sets WHERE clock IS NOT NULL")
                .fetch_all(&self.pool)
                .await?;
        rows.iter()
            .map(|(id, clock)| Ok((parse_uuid(id)?, from_json(clock)?)))
            .collect()
    }

    /// The merge state of a set, tombstones included, to send to another device.
    pub async fn replica(&self, id: Uuid) -> Result<Option<Replica>> {
        let json: Option<Option<String>> =
            sqlx::query_scalar("SELECT replica FROM tab_sets WHERE id = ?")
                .bind(id.to_string())
                .fetch_optional(&self.pool)
                .await?;
        json.flatten().map(|json| from_json(&json)).transpose()
    }

    /// Merges a copy of a set from another device. Returns whether anything
    /// changed here. Values both devices changed differently stay as
    /// conflicts, and this device keeps showing its own until they are
    /// settled with [`Store::resolve`].
    pub async fn merge(&self, remote: &Replica) -> Result<bool> {
        remote.validate()?;
        let mut tx = self.pool.begin().await?;
        let (replica, shown) = match fetch(&mut tx, remote.id).await? {
            Some(shown) => {
                let local = load_replica(&mut tx, remote.id).await?;
                let merged = local.merge(remote);
                if merged == local {
                    return Ok(false);
                }
                (merged, Some(shown))
            }
            None => (remote.clone(), None),
        };
        let set = replica.materialize(shown.as_ref())?;
        save(&mut tx, &set, &replica).await?;
        tx.commit().await?;
        Ok(true)
    }

    /// Sets with conflicts, tombstones included: a set deleted here and
    /// edited elsewhere is listed so it can be brought back.
    pub async fn conflicts(&self) -> Result<Vec<SetConflicts>> {
        let mut conn = self.pool.acquire().await?;
        let ids: Vec<String> = sqlx::query_scalar(
            "SELECT id FROM tab_sets WHERE conflicted = 1 ORDER BY name COLLATE NOCASE, id",
        )
        .fetch_all(&mut *conn)
        .await?;

        let mut out = Vec::with_capacity(ids.len());
        for id in ids {
            let id = parse_uuid(&id)?;
            let Some(set) = fetch(&mut conn, id).await? else {
                continue;
            };
            let conflicts = load_replica(&mut conn, id).await?.conflicts(&set);
            if !conflicts.is_empty() {
                out.push(SetConflicts { set, conflicts });
            }
        }
        Ok(out)
    }

    /// Settles every conflict of a set, for every device it syncs with. With
    /// [`Keep::Both`], their version is also saved as a new set, returned here.
    pub async fn resolve(&self, id: Uuid, keep: Keep) -> Result<Option<TabSet>> {
        let mut tx = self.pool.begin().await?;
        let shown = fetch(&mut tx, id).await?.ok_or(Error::NotFound(id))?;
        let replica = load_replica(&mut tx, id).await?;
        if !replica.has_conflicts() {
            return Err(Error::NoConflicts(id));
        }
        let (replica, copy) =
            replica.resolve(&shown, keep, self.device, next_stamp(shown.updated_at));
        let saved = replica.materialize(Some(&shown))?;
        save(&mut tx, &saved, &replica).await?;
        tx.commit().await?;

        match copy {
            Some(copy) => Ok(Some(
                self.create(NewTabSet {
                    name: copy.name,
                    color: copy.color,
                    tabs: copy.tabs,
                    target: copy.target,
                })
                .await?,
            )),
            None => Ok(None),
        }
    }

    /// The devices this one syncs with: the group's members, removed ones
    /// left out.
    pub async fn peers(&self) -> Result<Vec<Peer>> {
        Ok(self
            .members()
            .await?
            .into_iter()
            .filter(|member| !member.removed)
            .map(|member| Peer {
                endpoint_id: member.endpoint_id,
                name: member.name,
                relay: member.relay,
            })
            .collect())
    }

    /// The group's member list as this device knows it, removed devices
    /// included. What sync passes to the other members.
    pub async fn members(&self) -> Result<Vec<Member>> {
        let rows: Vec<MemberRow> = sqlx::query_as(
            "SELECT endpoint_id, name, relay_url, version, removed FROM peers
             ORDER BY endpoint_id",
        )
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter()
            .map(|(endpoint_id, name, relay, version, removed)| {
                Ok(Member {
                    endpoint_id,
                    name,
                    relay: parse_relay(relay)?,
                    version: version as u64,
                    removed,
                })
            })
            .collect()
    }

    /// Adds a peer, or updates its name and relay if it is already known.
    /// Adding a removed device brings it back into the group.
    pub async fn add_peer(&self, peer: &Peer) -> Result<()> {
        sqlx::query(
            "INSERT INTO peers (endpoint_id, name, relay_url) VALUES (?, ?, ?)
             ON CONFLICT (endpoint_id) DO UPDATE SET
                 name = excluded.name,
                 relay_url = excluded.relay_url,
                 version = CASE WHEN removed THEN version + 1 ELSE version END,
                 removed = 0",
        )
        .bind(&peer.endpoint_id)
        .bind(&peer.name)
        .bind(peer.relay.as_ref().map(Url::as_str))
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Sets the name this device shows for a peer. The name stays on this
    /// device. Returns whether the peer is a member.
    pub async fn rename_peer(&self, endpoint_id: &str, name: Option<&str>) -> Result<bool> {
        let done = sqlx::query("UPDATE peers SET name = ? WHERE endpoint_id = ? AND NOT removed")
            .bind(name)
            .bind(endpoint_id)
            .execute(&self.pool)
            .await?;
        Ok(done.rows_affected() > 0)
    }

    /// Removes a device from the group and changes the group key, so the
    /// device cannot read what the group writes next. Returns whether the
    /// device was a member.
    pub async fn remove_peer(&self, endpoint_id: &str) -> Result<bool> {
        let mut tx = self.pool.begin().await?;
        let done = sqlx::query(
            "UPDATE peers SET removed = 1, version = version + 1
             WHERE endpoint_id = ? AND NOT removed",
        )
        .bind(endpoint_id)
        .execute(&mut *tx)
        .await?;
        let removed = done.rows_affected() > 0;
        if removed {
            rotate_group_key(&mut tx).await?;
        }
        tx.commit().await?;
        Ok(removed)
    }

    /// Merges another member's list into this one, skipping this device's own
    /// record (`me`). A record wins with a higher version, or at the same
    /// version when it removes the device. A device's name changes only
    /// where it is new. Learning of a removal changes the group key.
    ///
    /// Returns how many records changed here.
    pub async fn merge_members(&self, members: &[Member], me: &str) -> Result<usize> {
        let mut tx = self.pool.begin().await?;
        let mut changed = 0;
        let mut removals = false;
        for member in members.iter().filter(|member| member.endpoint_id != me) {
            let ours: Option<(i64, bool)> =
                sqlx::query_as("SELECT version, removed FROM peers WHERE endpoint_id = ?")
                    .bind(&member.endpoint_id)
                    .fetch_optional(&mut *tx)
                    .await?;
            let version = i64::try_from(member.version)
                .map_err(|_| Error::Corrupt(format!("member version {}", member.version)))?;
            let relay = member.relay.as_ref().map(Url::as_str);
            match ours {
                None => {
                    sqlx::query(
                        "INSERT INTO peers (endpoint_id, name, relay_url, version, removed)
                         VALUES (?, ?, ?, ?, ?)",
                    )
                    .bind(&member.endpoint_id)
                    .bind(&member.name)
                    .bind(relay)
                    .bind(version)
                    .bind(member.removed)
                    .execute(&mut *tx)
                    .await?;
                }
                Some((our_version, our_removed))
                    if version > our_version
                        || (version == our_version && member.removed && !our_removed) =>
                {
                    sqlx::query(
                        "UPDATE peers SET relay_url = ?, version = ?, removed = ?
                         WHERE endpoint_id = ?",
                    )
                    .bind(relay)
                    .bind(version)
                    .bind(member.removed)
                    .bind(&member.endpoint_id)
                    .execute(&mut *tx)
                    .await?;
                    removals |= member.removed && !our_removed;
                }
                Some(_) => continue,
            }
            changed += 1;
        }
        if removals {
            rotate_group_key(&mut tx).await?;
        }
        tx.commit().await?;
        Ok(changed)
    }

    /// The key this device's sync group shares. Made the first time it is
    /// asked for.
    pub async fn group_key(&self) -> Result<GroupKey> {
        let mut tx = self.pool.begin().await?;
        let key = match load_group_key(&mut tx).await? {
            Some(key) => key,
            None => {
                let key = GroupKey::generate(1);
                save_group_key(&mut tx, &key).await?;
                key
            }
        };
        tx.commit().await?;
        Ok(key)
    }

    /// Takes `other` if it beats this device's key: a higher epoch, or the
    /// greater key at the same epoch, so every member ends with the same one.
    /// Returns whether it was taken.
    pub async fn merge_group_key(&self, other: &GroupKey) -> Result<bool> {
        let mut tx = self.pool.begin().await?;
        let take = match load_group_key(&mut tx).await? {
            Some(ours) => *other > ours,
            None => true,
        };
        if take {
            save_group_key(&mut tx, other).await?;
        }
        tx.commit().await?;
        Ok(take)
    }

    /// What `member` already has from this device. Empty for a member never
    /// sent anything.
    pub async fn delivered(&self, member: &str) -> Result<Delivered> {
        let row: Option<(String, Option<String>)> =
            sqlx::query_as("SELECT clocks, members FROM queue_delivered WHERE endpoint_id = ?")
                .bind(member)
                .fetch_optional(&self.pool)
                .await?;
        let Some((clocks, members)) = row else {
            return Ok(Delivered::default());
        };
        let clocks = serde_json::from_str(&clocks)
            .map_err(|e| Error::Corrupt(format!("delivered clocks for {member}: {e}")))?;
        let members = members
            .map(|members| serde_json::from_str(&members))
            .transpose()
            .map_err(|e| Error::Corrupt(format!("delivered members for {member}: {e}")))?
            .unwrap_or_default();
        Ok(Delivered { clocks, members })
    }

    /// Replaces what `member` is known to have.
    pub async fn save_delivered(&self, member: &str, delivered: &Delivered) -> Result<()> {
        let clocks = serde_json::to_string(&delivered.clocks)
            .map_err(|e| Error::Corrupt(format!("delivered clocks for {member}: {e}")))?;
        let members = serde_json::to_string(&delivered.members)
            .map_err(|e| Error::Corrupt(format!("delivered members for {member}: {e}")))?;
        sqlx::query(
            "INSERT INTO queue_delivered (endpoint_id, clocks, members) VALUES (?, ?, ?)
             ON CONFLICT (endpoint_id) DO UPDATE SET clocks = excluded.clocks, members = excluded.members",
        )
        .bind(member)
        .bind(clocks)
        .bind(members)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// This machine's launch settings. The `xdg-open` fallback is off when
    /// never saved.
    pub async fn launch_settings(&self) -> Result<LaunchSettings> {
        let fallback: Option<String> = sqlx::query_scalar("SELECT value FROM meta WHERE key = ?")
            .bind(LAUNCH_XDG_OPEN_FALLBACK)
            .fetch_optional(&self.pool)
            .await?;
        Ok(LaunchSettings {
            xdg_open_fallback: fallback.as_deref() == Some("1"),
        })
    }

    /// Saves this machine's launch settings.
    pub async fn set_launch_settings(&self, settings: &LaunchSettings) -> Result<()> {
        sqlx::query("INSERT OR REPLACE INTO meta (key, value) VALUES (?, ?)")
            .bind(LAUNCH_XDG_OPEN_FALLBACK)
            .bind(if settings.xdg_open_fallback { "1" } else { "0" })
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// This machine's sync settings. Off when never saved.
    pub async fn sync_settings(&self) -> Result<SyncSettings> {
        let rows: Vec<(String, String)> =
            sqlx::query_as("SELECT key, value FROM meta WHERE key IN (?, ?, ?)")
                .bind(SYNC_ENABLED)
                .bind(SYNC_RELAY_URL)
                .bind(SYNC_QUEUE_URL)
                .fetch_all(&self.pool)
                .await?;

        let mut settings = SyncSettings::default();
        for (key, value) in rows {
            match key.as_str() {
                SYNC_ENABLED => settings.enabled = value == "1",
                _ => {
                    let url =
                        Url::parse(&value).map_err(|e| Error::Corrupt(format!("{key}: {e}")))?;
                    if key == SYNC_QUEUE_URL {
                        settings.queue = Some(url);
                    } else {
                        settings.relay = Some(url);
                    }
                }
            }
        }
        Ok(settings)
    }

    /// Saves this machine's sync settings. The relay must be http or https.
    pub async fn set_sync_settings(&self, settings: &SyncSettings) -> Result<()> {
        if let Some(relay) = &settings.relay
            && !matches!(relay.scheme(), "http" | "https")
        {
            return Err(Error::RelayScheme);
        }
        if let Some(queue) = &settings.queue
            && !matches!(queue.scheme(), "http" | "https")
        {
            return Err(Error::QueueScheme);
        }

        let mut tx = self.pool.begin().await?;
        sqlx::query("INSERT OR REPLACE INTO meta (key, value) VALUES (?, ?)")
            .bind(SYNC_ENABLED)
            .bind(if settings.enabled { "1" } else { "0" })
            .execute(&mut *tx)
            .await?;
        for (key, url) in [
            (SYNC_RELAY_URL, &settings.relay),
            (SYNC_QUEUE_URL, &settings.queue),
        ] {
            match url {
                Some(url) => {
                    sqlx::query("INSERT OR REPLACE INTO meta (key, value) VALUES (?, ?)")
                        .bind(key)
                        .bind(url.as_str())
                        .execute(&mut *tx)
                        .await?;
                }
                None => {
                    sqlx::query("DELETE FROM meta WHERE key = ?")
                        .bind(key)
                        .execute(&mut *tx)
                        .await?;
                }
            }
        }
        tx.commit().await?;
        Ok(())
    }
}

async fn load_or_create_device_id(pool: &SqlitePool) -> Result<DeviceId> {
    let candidate = DeviceId::new();
    // Insert-or-keep, then read back: the first open wins.
    sqlx::query("INSERT OR IGNORE INTO meta (key, value) VALUES ('device_id', ?)")
        .bind(candidate.to_string())
        .execute(pool)
        .await?;
    let value: String = sqlx::query_scalar("SELECT value FROM meta WHERE key = 'device_id'")
        .fetch_one(pool)
        .await?;
    parse_uuid(&value).map(DeviceId)
}

/// Gives every set saved before version counters its merge state.
async fn backfill_replicas(pool: &SqlitePool) -> Result<()> {
    let mut tx = pool.begin().await?;
    let ids: Vec<String> = sqlx::query_scalar("SELECT id FROM tab_sets WHERE replica IS NULL")
        .fetch_all(&mut *tx)
        .await?;
    for id in ids {
        if let Some(set) = fetch(&mut tx, parse_uuid(&id)?).await? {
            save(&mut tx, &set, &Replica::legacy(&set)).await?;
        }
    }
    tx.commit().await?;
    Ok(())
}

async fn load_replica(conn: &mut SqliteConnection, id: Uuid) -> Result<Replica> {
    let json: Option<String> = sqlx::query_scalar("SELECT replica FROM tab_sets WHERE id = ?")
        .bind(id.to_string())
        .fetch_optional(conn)
        .await?
        .flatten();
    from_json(&json.ok_or(Error::NotFound(id))?)
}

/// Writes the set as shown, its tabs and its merge state.
async fn save(conn: &mut SqliteConnection, set: &TabSet, replica: &Replica) -> Result<()> {
    sqlx::query(
        "INSERT INTO tab_sets
             (id, name, color, browser, profile, updated_at, updated_by, deleted, replica, clock, conflicted)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT (id) DO UPDATE SET
             name = excluded.name, color = excluded.color, browser = excluded.browser,
             profile = excluded.profile, updated_at = excluded.updated_at,
             updated_by = excluded.updated_by, deleted = excluded.deleted,
             replica = excluded.replica, clock = excluded.clock,
             conflicted = excluded.conflicted",
    )
    .bind(set.id.to_string())
    .bind(&set.name)
    .bind(&set.color)
    .bind(set.target.browser.as_ref().map(ToString::to_string))
    .bind(&set.target.profile)
    .bind(set.updated_at.timestamp_millis())
    .bind(set.updated_by.to_string())
    .bind(i64::from(set.deleted))
    .bind(to_json(replica)?)
    .bind(to_json(replica.clock())?)
    .bind(i64::from(replica.has_conflicts()))
    .execute(&mut *conn)
    .await?;
    delete_tabs(conn, set.id).await?;
    insert_tabs(conn, set.id, &set.tabs).await
}

fn to_json<T: serde::Serialize>(value: &T) -> Result<String> {
    serde_json::to_string(value).map_err(|e| Error::Corrupt(format!("json: {e}")))
}

fn from_json<T: serde::de::DeserializeOwned>(json: &str) -> Result<T> {
    serde_json::from_str(json).map_err(|e| Error::Corrupt(format!("json: {e}")))
}

/// The set, which must exist and not be a tombstone.
async fn live(conn: &mut SqliteConnection, id: Uuid) -> Result<TabSet> {
    match fetch(conn, id).await? {
        None => Err(Error::NotFound(id)),
        Some(set) if set.deleted => Err(Error::Deleted(id)),
        Some(set) => Ok(set),
    }
}

async fn fetch(conn: &mut SqliteConnection, id: Uuid) -> Result<Option<TabSet>> {
    let Some(row) = sqlx::query("SELECT * FROM tab_sets WHERE id = ?")
        .bind(id.to_string())
        .fetch_optional(&mut *conn)
        .await?
    else {
        return Ok(None);
    };
    let mut set = set_from_row(&row)?;
    set.tabs = fetch_tabs(conn, id).await?;
    Ok(Some(set))
}

async fn fetch_tabs(conn: &mut SqliteConnection, id: Uuid) -> Result<Vec<TabEntry>> {
    let rows = sqlx::query(
        "SELECT position, url, title FROM tab_entries WHERE set_id = ? ORDER BY position",
    )
    .bind(id.to_string())
    .fetch_all(conn)
    .await?;

    rows.iter()
        .map(|row| {
            let url: String = row.try_get("url")?;
            let position: i64 = row.try_get("position")?;
            Ok(TabEntry {
                url: Url::parse(&url).map_err(|e| Error::Corrupt(format!("url {url:?}: {e}")))?,
                title: row.try_get("title")?,
                position: u32::try_from(position)
                    .map_err(|_| Error::Corrupt(format!("position {position}")))?,
            })
        })
        .collect()
}

async fn insert_tabs(conn: &mut SqliteConnection, id: Uuid, tabs: &[TabEntry]) -> Result<()> {
    for tab in tabs {
        sqlx::query("INSERT INTO tab_entries (set_id, position, url, title) VALUES (?, ?, ?, ?)")
            .bind(id.to_string())
            .bind(i64::from(tab.position))
            .bind(tab.url.as_str())
            .bind(&tab.title)
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}

async fn delete_tabs(conn: &mut SqliteConnection, id: Uuid) -> Result<()> {
    sqlx::query("DELETE FROM tab_entries WHERE set_id = ?")
        .bind(id.to_string())
        .execute(conn)
        .await?;
    Ok(())
}

fn set_from_row(row: &SqliteRow) -> Result<TabSet> {
    let id: String = row.try_get("id")?;
    let browser: Option<String> = row.try_get("browser")?;
    let updated_at: i64 = row.try_get("updated_at")?;
    let updated_by: String = row.try_get("updated_by")?;
    Ok(TabSet {
        id: parse_uuid(&id)?,
        name: row.try_get("name")?,
        color: row.try_get("color")?,
        tabs: Vec::new(),
        target: LaunchTarget {
            browser: browser
                .map(|b| BrowserKind::from_str(&b).map_err(Error::Corrupt))
                .transpose()?,
            profile: row.try_get("profile")?,
        },
        updated_at: millis(updated_at)?,
        updated_by: DeviceId(parse_uuid(&updated_by)?),
        deleted: row.try_get::<i64, _>("deleted")? != 0,
    })
}

fn millis(value: i64) -> Result<DateTime<Utc>> {
    DateTime::from_timestamp_millis(value)
        .ok_or_else(|| Error::Corrupt(format!("updated_at {value}")))
}

fn parse_uuid(s: &str) -> Result<Uuid> {
    Uuid::parse_str(s).map_err(|e| Error::Corrupt(format!("uuid {s:?}: {e}")))
}

fn validated_name(name: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() {
        return Err(Error::EmptyName);
    }
    Ok(name.to_owned())
}

fn numbered(mut tabs: Vec<TabEntry>) -> Vec<TabEntry> {
    for (i, tab) in tabs.iter_mut().enumerate() {
        tab.position = u32::try_from(i).expect("more than u32::MAX tabs");
    }
    tabs
}

/// Now, truncated to the millisecond precision the database stores.
fn now_millis() -> DateTime<Utc> {
    let now = Utc::now();
    DateTime::from_timestamp_millis(now.timestamp_millis()).unwrap_or(now)
}

/// A stamp strictly after `previous`, even within the same millisecond.
fn next_stamp(previous: DateTime<Utc>) -> DateTime<Utc> {
    now_millis().max(previous + chrono::Duration::milliseconds(1))
}

fn parse_relay(relay: Option<String>) -> Result<Option<Url>> {
    relay
        .map(|url| Url::parse(&url).map_err(|e| Error::Corrupt(format!("peer relay: {e}"))))
        .transpose()
}

async fn load_group_key(conn: &mut SqliteConnection) -> Result<Option<GroupKey>> {
    let row: Option<(i64, Vec<u8>)> = sqlx::query_as("SELECT epoch, key FROM group_key")
        .fetch_optional(&mut *conn)
        .await?;
    row.map(|(epoch, key)| {
        Ok(GroupKey {
            epoch: epoch as u64,
            key: key
                .try_into()
                .map_err(|_| Error::Corrupt("group key is not 32 bytes".into()))?,
        })
    })
    .transpose()
}

async fn save_group_key(conn: &mut SqliteConnection, key: &GroupKey) -> Result<()> {
    let epoch = i64::try_from(key.epoch)
        .map_err(|_| Error::Corrupt(format!("group key epoch {}", key.epoch)))?;
    sqlx::query(
        "INSERT INTO group_key (id, epoch, key) VALUES (1, ?, ?)
         ON CONFLICT (id) DO UPDATE SET epoch = excluded.epoch, key = excluded.key",
    )
    .bind(epoch)
    .bind(key.key.as_slice())
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Replaces the group key with a new one that beats every key seen so far.
async fn rotate_group_key(conn: &mut SqliteConnection) -> Result<()> {
    let epoch = load_group_key(conn).await?.map_or(0, |key| key.epoch);
    save_group_key(conn, &GroupKey::generate(epoch + 1)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A store holding one set as a build from before version counters saved it.
    async fn store_with_legacy_set(id: Uuid, by: DeviceId) -> Store {
        let store = Store::open_in_memory().await.unwrap();
        sqlx::query(
            "INSERT INTO tab_sets (id, name, color, browser, profile, updated_at, updated_by, deleted)
             VALUES (?, 'Work', NULL, 'zen', NULL, 5000, ?, 0)",
        )
        .bind(id.to_string())
        .bind(by.to_string())
        .execute(&store.pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO tab_entries (set_id, position, url, title) VALUES (?, 0, 'https://a.example/', 'A')")
            .bind(id.to_string())
            .execute(&store.pool)
            .await
            .unwrap();
        backfill_replicas(&store.pool).await.unwrap();
        store
    }

    #[tokio::test]
    async fn sets_from_before_version_counters_get_one_on_open_and_match_across_devices() {
        let id = Uuid::now_v7();
        let by = DeviceId::new();
        let here = store_with_legacy_set(id, by).await;
        let there = store_with_legacy_set(id, by).await;

        assert_eq!(here.clocks().await.unwrap(), there.clocks().await.unwrap());
        let replica = there.replica(id).await.unwrap().expect("a replica");
        assert!(!here.merge(&replica).await.unwrap());
        assert_eq!(here.get(id).await.unwrap().unwrap().tabs.len(), 1);
    }
}
