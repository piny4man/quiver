//! Quiver change queue: holds sealed changes for devices that are off.
//!
//! A device uploads an entry for the other members of its sync group. Each
//! member fetches the entries waiting for it and acknowledges the ones it
//! applied. An entry is deleted once every member it was for has
//! acknowledged it, when those members are forgotten, or when it is older
//! than the max age.
//!
//! The server never reads an entry: devices seal them with the group key,
//! which the server never has. It sees only which devices an entry is for.

use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::extract::{DefaultBodyLimit, Path as UrlPath, Query, Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use data_encoding::BASE64;
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

/// The most one entry may hold, sealed. Matches the sync message cap.
pub const MAX_ENTRY: usize = 16 * 1024 * 1024;
/// The most entries one inbox request returns. Ask again with `after`.
pub const PAGE: i64 = 64;
/// The longest device id accepted. Endpoint ids are 64 hex characters.
const MAX_DEVICE: usize = 128;
/// The most devices one entry may be for.
const MAX_RECIPIENTS: usize = 256;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Database(#[from] sqlx::Error),
    #[error(transparent)]
    Migrate(#[from] sqlx::migrate::MigrateError),
}

/// How the server runs.
#[derive(Clone)]
pub struct Config {
    /// The token every request must carry. The same one as the relay.
    pub token: String,
    /// Entries older than this are deleted even if a device never fetched them.
    pub max_age: Duration,
}

/// The queue: its database and its settings.
#[derive(Clone)]
pub struct Queue {
    pool: SqlitePool,
    token: blake3::Hash,
    max_age: Duration,
}

impl Queue {
    /// Opens the queue stored at `path`, making it if needed.
    pub async fn open(path: &Path, config: Config) -> Result<Self, Error> {
        let options = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .journal_mode(sqlx::sqlite::SqliteJournalMode::Wal)
            .foreign_keys(true);
        let pool = SqlitePoolOptions::new().connect_with(options).await?;
        Self::with_pool(pool, config).await
    }

    /// A queue that lives only in memory, for tests.
    pub async fn open_in_memory(config: Config) -> Result<Self, Error> {
        let options = SqliteConnectOptions::new()
            .in_memory(true)
            .foreign_keys(true);
        // One connection: each in-memory connection is its own database.
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await?;
        Self::with_pool(pool, config).await
    }

    async fn with_pool(pool: SqlitePool, config: Config) -> Result<Self, Error> {
        sqlx::migrate!("./migrations").run(&pool).await?;
        Ok(Self {
            pool,
            token: blake3::hash(config.token.as_bytes()),
            max_age: config.max_age,
        })
    }

    /// The HTTP routes. All are behind the token, except `/healthz`, which
    /// health checks call without one. It says only that the server is up.
    pub fn router(&self) -> Router {
        let open = Router::new().route("/healthz", get(async || "ok"));
        Router::new()
            .route("/v1/ping", get(ping))
            .route("/v1/entries", post(upload))
            .route("/v1/inbox/{device}", get(inbox))
            .route("/v1/inbox/{device}/ack", post(ack))
            .route("/v1/forget", post(forget))
            .layer(DefaultBodyLimit::max(MAX_ENTRY * 4 / 3 + 64 * 1024))
            .route_layer(middleware::from_fn_with_state(self.clone(), authorize))
            .with_state(self.clone())
            .merge(open)
    }

    /// How many entries the queue holds.
    pub async fn entries(&self) -> Result<i64, Error> {
        Ok(sqlx::query_scalar("SELECT COUNT(*) FROM entries")
            .fetch_one(&self.pool)
            .await?)
    }

    /// Deletes the entries older than the max age at `now`. Returns how many.
    pub async fn purge(&self, now: SystemTime) -> Result<u64, Error> {
        let cutoff = unix(now).saturating_sub(self.max_age.as_secs() as i64);
        let done = sqlx::query("DELETE FROM entries WHERE created < ?")
            .bind(cutoff)
            .execute(&self.pool)
            .await?;
        Ok(done.rows_affected())
    }
}

fn unix(time: SystemTime) -> i64 {
    time.duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs() as i64)
}

async fn authorize(State(queue): State<Queue>, request: Request, next: Next) -> Response {
    let given = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "));
    // blake3::Hash compares in constant time.
    match given {
        Some(token) if blake3::hash(token.as_bytes()) == queue.token => next.run(request).await,
        _ => StatusCode::UNAUTHORIZED.into_response(),
    }
}

/// A failed request: a bad request from the device, or a server fault.
enum Failure {
    BadRequest(&'static str),
    Internal(Error),
}

impl From<sqlx::Error> for Failure {
    fn from(error: sqlx::Error) -> Self {
        Self::Internal(error.into())
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        match self {
            Self::BadRequest(why) => (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": why })),
            )
                .into_response(),
            Self::Internal(error) => {
                eprintln!("quiver-queue: {error}");
                StatusCode::INTERNAL_SERVER_ERROR.into_response()
            }
        }
    }
}

fn check_device(device: &str) -> Result<(), Failure> {
    if device.is_empty() || device.len() > MAX_DEVICE {
        return Err(Failure::BadRequest("bad device id"));
    }
    Ok(())
}

async fn ping() -> StatusCode {
    StatusCode::NO_CONTENT
}

#[derive(Deserialize)]
struct Upload {
    to: Vec<String>,
    body: String,
}

#[derive(Serialize)]
struct Uploaded {
    id: i64,
}

async fn upload(
    State(queue): State<Queue>,
    Json(upload): Json<Upload>,
) -> Result<Json<Uploaded>, Failure> {
    if upload.to.is_empty() || upload.to.len() > MAX_RECIPIENTS {
        return Err(Failure::BadRequest("an entry is for 1 to 256 devices"));
    }
    for device in &upload.to {
        check_device(device)?;
    }
    let body = BASE64
        .decode(upload.body.as_bytes())
        .map_err(|_| Failure::BadRequest("body is not base64"))?;
    if body.len() > MAX_ENTRY {
        return Err(Failure::BadRequest("entry is too large"));
    }

    let mut tx = queue.pool.begin().await?;
    let id: i64 =
        sqlx::query_scalar("INSERT INTO entries (body, created) VALUES (?, ?) RETURNING id")
            .bind(body)
            .bind(unix(SystemTime::now()))
            .fetch_one(&mut *tx)
            .await?;
    for device in &upload.to {
        sqlx::query("INSERT OR IGNORE INTO pending (entry_id, device) VALUES (?, ?)")
            .bind(id)
            .bind(device)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(Json(Uploaded { id }))
}

#[derive(Deserialize)]
struct Page {
    #[serde(default)]
    after: i64,
}

#[derive(Serialize)]
struct Entry {
    id: i64,
    body: String,
}

async fn inbox(
    State(queue): State<Queue>,
    UrlPath(device): UrlPath<String>,
    Query(page): Query<Page>,
) -> Result<Json<Vec<Entry>>, Failure> {
    check_device(&device)?;
    let rows: Vec<(i64, Vec<u8>)> = sqlx::query_as(
        "SELECT entries.id, entries.body FROM pending
         JOIN entries ON entries.id = pending.entry_id
         WHERE pending.device = ? AND pending.entry_id > ?
         ORDER BY pending.entry_id LIMIT ?",
    )
    .bind(&device)
    .bind(page.after)
    .bind(PAGE)
    .fetch_all(&queue.pool)
    .await?;
    Ok(Json(
        rows.into_iter()
            .map(|(id, body)| Entry {
                id,
                body: BASE64.encode(&body),
            })
            .collect(),
    ))
}

#[derive(Deserialize)]
struct Ack {
    ids: Vec<i64>,
}

async fn ack(
    State(queue): State<Queue>,
    UrlPath(device): UrlPath<String>,
    Json(ack): Json<Ack>,
) -> Result<StatusCode, Failure> {
    check_device(&device)?;
    let mut tx = queue.pool.begin().await?;
    for id in ack.ids {
        sqlx::query("DELETE FROM pending WHERE device = ? AND entry_id = ?")
            .bind(&device)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        delete_if_done(&mut tx, id).await?;
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct Forget {
    devices: Vec<String>,
}

async fn forget(
    State(queue): State<Queue>,
    Json(forget): Json<Forget>,
) -> Result<StatusCode, Failure> {
    let mut tx = queue.pool.begin().await?;
    for device in &forget.devices {
        check_device(device)?;
        sqlx::query("DELETE FROM pending WHERE device = ?")
            .bind(device)
            .execute(&mut *tx)
            .await?;
    }
    sqlx::query("DELETE FROM entries WHERE id NOT IN (SELECT entry_id FROM pending)")
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn delete_if_done(conn: &mut sqlx::SqliteConnection, id: i64) -> Result<(), sqlx::Error> {
    sqlx::query(
        "DELETE FROM entries WHERE id = ? AND NOT EXISTS (SELECT 1 FROM pending WHERE entry_id = ?)",
    )
    .bind(id)
    .bind(id)
    .execute(&mut *conn)
    .await?;
    Ok(())
}
