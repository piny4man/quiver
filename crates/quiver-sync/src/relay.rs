//! Relay configuration and the "Test connection" check.

use std::time::Duration;

use iroh::endpoint::presets;
use iroh::{Endpoint, RelayConfig, RelayMap, RelayMode, Watcher};
use n0_future::StreamExt;
use tokio::net::TcpStream;
use tokio::time::Instant;
use url::Url;

/// Why a relay test failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RelayTestError {
    #[error("the relay rejected the token: {0}")]
    Denied(String),
    #[error("the relay speaks a different protocol version; update the relay or Quiver")]
    Incompatible,
    #[error("could not reach the relay{}", .0.as_ref().map(|e| format!(": {e}")).unwrap_or_default())]
    Unreachable(Option<String>),
    #[error("could not start the network endpoint: {0}")]
    Endpoint(String),
}

/// Only `relay`, with its token, or no relay at all. Never the public n0 relays.
///
/// QUIC address discovery stays off, so the relay needs only HTTPS.
pub fn relay_mode(relay: Option<&Url>, token: Option<String>) -> RelayMode {
    let Some(url) = relay else {
        return RelayMode::Disabled;
    };
    let config = RelayConfig::new(url.clone().into(), None);
    let config = match token {
        Some(token) => config.with_auth_token(token),
        None => config,
    };
    RelayMode::Custom(RelayMap::from(config))
}

/// Connects to `relay` and reports how long the handshake took.
///
/// Uses a throwaway endpoint that knows only this relay: no n0 relays, no DNS
/// address lookup.
pub async fn test_relay(
    relay: &Url,
    token: Option<String>,
    timeout: Duration,
) -> Result<Duration, RelayTestError> {
    let started = Instant::now();
    reach(relay, timeout).await?;

    let endpoint = Endpoint::builder(presets::Minimal)
        .relay_mode(relay_mode(Some(relay), token))
        .bind()
        .await
        .map_err(|e| RelayTestError::Endpoint(e.to_string()))?;

    let mut last_error = None;
    let remaining = timeout.saturating_sub(started.elapsed());
    let result = tokio::time::timeout(remaining, first_verdict(&endpoint, &mut last_error)).await;
    endpoint.close().await;

    match result {
        Ok(Ok(())) => Ok(started.elapsed()),
        Ok(Err(error)) => Err(error),
        Err(_elapsed) => Err(RelayTestError::Unreachable(last_error)),
    }
}

/// A plain TCP connect to the relay's host and port.
///
/// iroh never reports a home relay it cannot reach, so without this an
/// unreachable relay would only time out with no reason.
async fn reach(relay: &Url, timeout: Duration) -> Result<(), RelayTestError> {
    let unreachable = |reason: String| RelayTestError::Unreachable(Some(reason));
    let host = relay
        .host_str()
        .ok_or_else(|| unreachable("the URL has no host".into()))?;
    let port = relay
        .port_or_known_default()
        .ok_or_else(|| unreachable("the URL has no port".into()))?;

    match tokio::time::timeout(timeout, TcpStream::connect((host, port))).await {
        Ok(Ok(_stream)) => Ok(()),
        Ok(Err(error)) => Err(unreachable(format!("{host}:{port}: {error}"))),
        Err(_elapsed) => Err(unreachable(format!("{host}:{port}: timed out"))),
    }
}

/// Waits until the relay either accepts us or gives a reason it never will.
///
/// Connection errors are retried by iroh, so they only become the verdict on
/// timeout; the last one is kept in `last_error` to explain it.
async fn first_verdict(
    endpoint: &Endpoint,
    last_error: &mut Option<String>,
) -> Result<(), RelayTestError> {
    let mut statuses = endpoint.home_relay_status().stream();
    while let Some(statuses) = statuses.next().await {
        for status in &statuses {
            if status.is_connected() {
                return Ok(());
            }
            if let Some(reason) = status.auth_denied_reason() {
                return Err(RelayTestError::Denied(reason.to_owned()));
            }
            if status.is_protocol_incompatible() {
                return Err(RelayTestError::Incompatible);
            }
            if let Some(error) = status.last_error() {
                *last_error = Some(error.to_string());
            }
        }
    }
    Err(RelayTestError::Unreachable(last_error.take()))
}
