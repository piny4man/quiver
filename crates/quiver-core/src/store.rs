//! Local SQLite store (sqlx).
//!
//! Every write stamps `updated_at` (unix millis, strictly increasing per set)
//! and `updated_by` (this store's device id). Deletes leave a tombstone, so a
//! later sync layer can do last-write-wins per set.

use std::path::Path;
use std::str::FromStr;
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Utc};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions, SqliteRow};
use sqlx::{ConnectOptions, Row, SqliteConnection, SqlitePool};
use url::Url;
use uuid::Uuid;

use crate::model::{
    BrowserKind, DeviceId, LaunchSettings, LaunchTarget, NewTabSet, Peer, Stamp, SyncSettings,
    TabEntry, TabSet,
};

static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

const SYNC_ENABLED: &str = "sync.enabled";
const SYNC_RELAY_URL: &str = "sync.relay_url";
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
    #[error("relay URL must start with http:// or https://")]
    RelayScheme,
}

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone)]
pub struct Store {
    pool: SqlitePool,
    device: DeviceId,
    /// Keeps an in-memory database alive, see [`Store::open_in_memory`].
    _memory: Option<Arc<Keeper>>,
}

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
        sqlx::query(
            "INSERT INTO tab_sets (id, name, color, browser, profile, updated_at, updated_by, deleted)
             VALUES (?, ?, ?, ?, ?, ?, ?, 0)",
        )
        .bind(set.id.to_string())
        .bind(&set.name)
        .bind(&set.color)
        .bind(set.target.browser.as_ref().map(ToString::to_string))
        .bind(&set.target.profile)
        .bind(set.updated_at.timestamp_millis())
        .bind(set.updated_by.to_string())
        .execute(&mut *tx)
        .await?;
        insert_tabs(&mut tx, set.id, &set.tabs).await?;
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

        let saved = TabSet {
            id: set.id,
            name,
            color: set.color.clone(),
            tabs: numbered(set.tabs.clone()),
            target: set.target.clone(),
            updated_at: next_stamp(current.updated_at),
            updated_by: self.device,
            deleted: false,
        };
        sqlx::query(
            "UPDATE tab_sets SET name = ?, color = ?, browser = ?, profile = ?, updated_at = ?, updated_by = ?
             WHERE id = ?",
        )
        .bind(&saved.name)
        .bind(&saved.color)
        .bind(saved.target.browser.as_ref().map(ToString::to_string))
        .bind(&saved.target.profile)
        .bind(saved.updated_at.timestamp_millis())
        .bind(saved.updated_by.to_string())
        .bind(saved.id.to_string())
        .execute(&mut *tx)
        .await?;
        delete_tabs(&mut tx, saved.id).await?;
        insert_tabs(&mut tx, saved.id, &saved.tabs).await?;
        tx.commit().await?;
        Ok(saved)
    }

    /// Marks the set deleted and drops its tabs. The row stays as a tombstone.
    pub async fn delete(&self, id: Uuid) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        let current = live(&mut tx, id).await?;
        sqlx::query("UPDATE tab_sets SET deleted = 1, updated_at = ?, updated_by = ? WHERE id = ?")
            .bind(next_stamp(current.updated_at).timestamp_millis())
            .bind(self.device.to_string())
            .bind(id.to_string())
            .execute(&mut *tx)
            .await?;
        delete_tabs(&mut tx, id).await?;
        tx.commit().await?;
        Ok(())
    }

    /// The stamp of every set, tombstones included. What a peer compares against.
    pub async fn stamps(&self) -> Result<Vec<Stamp>> {
        let rows = sqlx::query("SELECT id, updated_at, updated_by FROM tab_sets")
            .fetch_all(&self.pool)
            .await?;
        rows.iter()
            .map(|row| {
                let id: String = row.try_get("id")?;
                let updated_by: String = row.try_get("updated_by")?;
                Ok(Stamp {
                    updated_at: millis(row.try_get("updated_at")?)?,
                    updated_by: DeviceId(parse_uuid(&updated_by)?),
                    id: parse_uuid(&id)?,
                })
            })
            .collect()
    }

    /// Applies a set from another device if it wins over the local copy.
    ///
    /// Returns whether it was applied. The set keeps the other device's stamps,
    /// and a tombstone keeps no tabs.
    pub async fn merge(&self, remote: &TabSet) -> Result<bool> {
        let name = validated_name(&remote.name)?;
        let mut tx = self.pool.begin().await?;
        if let Some(local) = fetch(&mut tx, remote.id).await?
            && local.stamp() >= remote.stamp()
        {
            return Ok(false);
        }

        sqlx::query(
            "INSERT INTO tab_sets (id, name, color, browser, profile, updated_at, updated_by, deleted)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT (id) DO UPDATE SET
                 name = excluded.name, color = excluded.color, browser = excluded.browser,
                 profile = excluded.profile, updated_at = excluded.updated_at,
                 updated_by = excluded.updated_by, deleted = excluded.deleted",
        )
        .bind(remote.id.to_string())
        .bind(name)
        .bind(&remote.color)
        .bind(remote.target.browser.as_ref().map(ToString::to_string))
        .bind(&remote.target.profile)
        .bind(remote.updated_at.timestamp_millis())
        .bind(remote.updated_by.to_string())
        .bind(i64::from(remote.deleted))
        .execute(&mut *tx)
        .await?;
        delete_tabs(&mut tx, remote.id).await?;
        if !remote.deleted {
            insert_tabs(&mut tx, remote.id, &numbered(remote.tabs.clone())).await?;
        }
        tx.commit().await?;
        Ok(true)
    }

    /// The devices this one syncs with.
    pub async fn peers(&self) -> Result<Vec<Peer>> {
        let rows: Vec<(String, Option<String>, Option<String>)> =
            sqlx::query_as("SELECT endpoint_id, name, relay_url FROM peers ORDER BY endpoint_id")
                .fetch_all(&self.pool)
                .await?;
        rows.into_iter()
            .map(|(endpoint_id, name, relay)| {
                let relay = relay
                    .map(|url| {
                        Url::parse(&url).map_err(|e| Error::Corrupt(format!("peer relay: {e}")))
                    })
                    .transpose()?;
                Ok(Peer {
                    endpoint_id,
                    name,
                    relay,
                })
            })
            .collect()
    }

    /// Adds a peer, or updates its name and relay if it is already known.
    pub async fn add_peer(&self, peer: &Peer) -> Result<()> {
        sqlx::query(
            "INSERT INTO peers (endpoint_id, name, relay_url) VALUES (?, ?, ?)
             ON CONFLICT (endpoint_id) DO UPDATE SET
                 name = excluded.name, relay_url = excluded.relay_url",
        )
        .bind(&peer.endpoint_id)
        .bind(&peer.name)
        .bind(peer.relay.as_ref().map(Url::as_str))
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Sets the name this device shows for a peer. Returns whether the peer
    /// was known.
    pub async fn rename_peer(&self, endpoint_id: &str, name: Option<&str>) -> Result<bool> {
        let done = sqlx::query("UPDATE peers SET name = ? WHERE endpoint_id = ?")
            .bind(name)
            .bind(endpoint_id)
            .execute(&self.pool)
            .await?;
        Ok(done.rows_affected() > 0)
    }

    /// Returns whether the peer was known.
    pub async fn remove_peer(&self, endpoint_id: &str) -> Result<bool> {
        let done = sqlx::query("DELETE FROM peers WHERE endpoint_id = ?")
            .bind(endpoint_id)
            .execute(&self.pool)
            .await?;
        Ok(done.rows_affected() > 0)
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
            sqlx::query_as("SELECT key, value FROM meta WHERE key IN (?, ?)")
                .bind(SYNC_ENABLED)
                .bind(SYNC_RELAY_URL)
                .fetch_all(&self.pool)
                .await?;

        let mut settings = SyncSettings::default();
        for (key, value) in rows {
            match key.as_str() {
                SYNC_ENABLED => settings.enabled = value == "1",
                _ => {
                    let url = Url::parse(&value)
                        .map_err(|e| Error::Corrupt(format!("{SYNC_RELAY_URL}: {e}")))?;
                    settings.relay = Some(url);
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

        let mut tx = self.pool.begin().await?;
        sqlx::query("INSERT OR REPLACE INTO meta (key, value) VALUES (?, ?)")
            .bind(SYNC_ENABLED)
            .bind(if settings.enabled { "1" } else { "0" })
            .execute(&mut *tx)
            .await?;
        match &settings.relay {
            Some(relay) => {
                sqlx::query("INSERT OR REPLACE INTO meta (key, value) VALUES (?, ?)")
                    .bind(SYNC_RELAY_URL)
                    .bind(relay.as_str())
                    .execute(&mut *tx)
                    .await?;
            }
            None => {
                sqlx::query("DELETE FROM meta WHERE key = ?")
                    .bind(SYNC_RELAY_URL)
                    .execute(&mut *tx)
                    .await?;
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
