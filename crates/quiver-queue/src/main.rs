//! `quiver-queue`: runs the change queue next to your relay.
//!
//! Settings come from the environment:
//!
//! - `QUIVER_QUEUE_TOKEN` (required): the token devices send. Use the relay's.
//! - `QUIVER_QUEUE_BIND`: where to listen. Default `0.0.0.0:3341`.
//! - `QUIVER_QUEUE_DB`: the database file. Default `quiver-queue.db`.
//! - `QUIVER_QUEUE_MAX_AGE_DAYS`: when unfetched entries expire. Default 90.

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, SystemTime};

use quiver_queue::{Config, Queue};

const DAY: Duration = Duration::from_secs(24 * 60 * 60);
const PURGE_EVERY: Duration = Duration::from_secs(60 * 60);

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("quiver-queue: {message}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), String> {
    let token = std::env::var("QUIVER_QUEUE_TOKEN")
        .ok()
        .filter(|token| !token.is_empty())
        .ok_or("set QUIVER_QUEUE_TOKEN to the token your relay uses")?;
    let bind = std::env::var("QUIVER_QUEUE_BIND").unwrap_or_else(|_| "0.0.0.0:3341".into());
    let db = std::env::var_os("QUIVER_QUEUE_DB")
        .map_or_else(|| PathBuf::from("quiver-queue.db"), PathBuf::from);
    let days: u64 = match std::env::var("QUIVER_QUEUE_MAX_AGE_DAYS") {
        Ok(days) => days
            .parse()
            .map_err(|_| format!("QUIVER_QUEUE_MAX_AGE_DAYS is not a number: {days}"))?,
        Err(_) => 90,
    };

    let queue = Queue::open(
        &db,
        Config {
            token,
            max_age: DAY * days as u32,
        },
    )
    .await
    .map_err(|e| format!("open {}: {e}", db.display()))?;

    let purger = queue.clone();
    tokio::spawn(async move {
        let mut every = tokio::time::interval(PURGE_EVERY);
        loop {
            every.tick().await;
            match purger.purge(SystemTime::now()).await {
                Ok(0) => {}
                Ok(gone) => eprintln!("quiver-queue: {gone} expired entries deleted"),
                Err(e) => eprintln!("quiver-queue: purge: {e}"),
            }
        }
    });

    let listener = tokio::net::TcpListener::bind(&bind)
        .await
        .map_err(|e| format!("listen on {bind}: {e}"))?;
    eprintln!("quiver-queue: listening on {bind}, entries expire after {days} days");
    axum::serve(listener, queue.router())
        .with_graceful_shutdown(stopped())
        .await
        .map_err(|e| e.to_string())
}

/// Ctrl-C, or SIGTERM from a container runtime.
async fn stopped() {
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .expect("SIGTERM handler");
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = term.recv() => {}
    }
}
