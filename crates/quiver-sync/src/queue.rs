//! The change queue: lets devices that are never on at the same time sync.
//!
//! The queue is a small server the user runs next to their relay (the
//! `quiver-queue` crate). It holds sealed entries in an inbox per device and
//! never reads or merges them. One round, [`sync_queue`]:
//!
//! 1. Fetch every entry waiting for this device, open it and merge it the way
//!    a direct sync would. Entries are acknowledged once applied; the server
//!    deletes one when every device it was for has acknowledged it.
//! 2. Tell the server to stop holding entries for removed devices.
//! 3. For each member, work out which sets and member records it has not had
//!    from this device yet, and send them sealed for it. Members that lack the
//!    same sets share one entry.
//!
//! An entry from a device this one does not know yet waits in the inbox
//! until a member's list vouches for it. Entries the server still holds after
//! its max age (90 days by default) are dropped.

mod seal;

use std::collections::BTreeMap;
use std::str::FromStr;
use std::time::Duration;

use data_encoding::BASE64;
use iroh::{EndpointId, SecretKey};
use quiver_core::{Clock, Member, Replica, Store};
use reqwest::StatusCode;
use rustls_platform_verifier::BuilderVerifierExt;
use serde::{Deserialize, Serialize};
use url::Url;
use uuid::Uuid;

pub use seal::{OpenError, SealError};

/// The largest entry the client opens, after decompressing.
const MAX_PLAIN: usize = 64 * 1024 * 1024;
/// The most devices one entry may be for, as the server allows.
const MAX_RECIPIENTS: usize = 256;

#[derive(Debug, thiserror::Error)]
pub enum QueueError {
    #[error("the queue URL must start with http:// or https://")]
    Scheme,
    #[error("the queue refused the token")]
    Token,
    #[error("cannot reach the queue: {0}")]
    Unreachable(String),
    #[error("the queue answered: {0}")]
    Server(String),
    #[error("cannot set up TLS: {0}")]
    Tls(String),
    #[error("cannot seal an entry: {0}")]
    Seal(#[from] SealError),
    #[error("store error: {0}")]
    Store(#[from] quiver_core::Error),
    /// The client could not be made from the settings; holds why.
    #[error("{0}")]
    Setup(String),
}

impl QueueError {
    /// A short reason for the queue's status.
    pub fn summary(&self) -> String {
        match self {
            Self::Unreachable(_) => "offline or out of reach".into(),
            other => other.to_string(),
        }
    }
}

/// This device, as the queue sees it.
#[derive(Debug, Clone)]
pub struct QueueDevice {
    /// The iroh endpoint key: entries are sealed from and to endpoint ids.
    pub key: SecretKey,
}

/// What one round with the queue did.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct QueueSynced {
    /// Entries sent.
    pub uploaded: usize,
    /// Sets from other devices that changed the local copy.
    pub applied: usize,
    /// Member records from other devices that changed the local list.
    pub members: usize,
    /// Entries or sets dropped as unreadable or invalid.
    pub rejected: usize,
    /// Entries left in the inbox because their sender is not a member yet.
    pub waiting: usize,
}

impl QueueSynced {
    /// Whether the queue changed anything here that the app shows.
    pub fn changed(&self) -> usize {
        self.applied + self.members
    }
}

/// Talks to one queue server.
#[derive(Debug, Clone)]
pub struct QueueClient {
    http: reqwest::Client,
    base: Url,
    token: String,
}

#[derive(Serialize)]
struct Upload<'a> {
    to: Vec<String>,
    body: &'a str,
}

#[derive(Deserialize)]
struct Uploaded {
    id: i64,
}

#[derive(Deserialize)]
struct Entry {
    id: i64,
    body: String,
}

impl QueueClient {
    /// A client for the queue at `base`, which may carry a path prefix.
    pub fn new(base: &Url, token: &str) -> Result<Self, QueueError> {
        if !matches!(base.scheme(), "http" | "https") {
            return Err(QueueError::Scheme);
        }
        let mut base = base.clone();
        if !base.path().ends_with('/') {
            base.set_path(&format!("{}/", base.path()));
        }
        let tls = rustls::ClientConfig::builder_with_provider(iroh_relay::tls::default_provider())
            .with_safe_default_protocol_versions()
            .map_err(|e| QueueError::Tls(e.to_string()))?
            .with_platform_verifier()
            .map_err(|e| QueueError::Tls(e.to_string()))?
            .with_no_client_auth();
        let http = reqwest::Client::builder()
            .tls_backend_preconfigured(tls)
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(120))
            .user_agent(concat!("quiver/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| QueueError::Tls(chain(&e)))?;
        Ok(Self {
            http,
            base,
            token: token.to_owned(),
        })
    }

    /// Checks the queue answers and takes the token.
    pub async fn ping(&self) -> Result<(), QueueError> {
        self.send(self.http.get(self.url("v1/ping")?)).await?;
        Ok(())
    }

    /// The entries waiting for `device` after entry `after`, oldest first, as
    /// `(id, sealed body)`. One page; ask again after the last id.
    pub async fn inbox(
        &self,
        device: &EndpointId,
        after: i64,
    ) -> Result<Vec<(i64, Vec<u8>)>, QueueError> {
        let mut url = self.url(&format!("v1/inbox/{device}"))?;
        url.query_pairs_mut()
            .append_pair("after", &after.to_string());
        let response = self.send(self.http.get(url)).await?;
        let entries: Vec<Entry> = response
            .json()
            .await
            .map_err(|e| QueueError::Server(chain(&e)))?;
        entries
            .into_iter()
            .map(|entry| {
                BASE64
                    .decode(entry.body.as_bytes())
                    .map(|body| (entry.id, body))
                    .map_err(|_| QueueError::Server("an entry is not base64".into()))
            })
            .collect()
    }

    async fn upload(&self, to: &[EndpointId], body: &[u8]) -> Result<i64, QueueError> {
        let body = BASE64.encode(body);
        let upload = Upload {
            to: to.iter().map(ToString::to_string).collect(),
            body: &body,
        };
        let response = self
            .send(self.http.post(self.url("v1/entries")?).json(&upload))
            .await?;
        let uploaded: Uploaded = response
            .json()
            .await
            .map_err(|e| QueueError::Server(chain(&e)))?;
        Ok(uploaded.id)
    }

    async fn ack(&self, device: &EndpointId, ids: &[i64]) -> Result<(), QueueError> {
        let url = self.url(&format!("v1/inbox/{device}/ack"))?;
        self.send(self.http.post(url).json(&serde_json::json!({ "ids": ids })))
            .await?;
        Ok(())
    }

    async fn forget(&self, devices: &[String]) -> Result<(), QueueError> {
        let url = self.url("v1/forget")?;
        self.send(
            self.http
                .post(url)
                .json(&serde_json::json!({ "devices": devices })),
        )
        .await?;
        Ok(())
    }

    fn url(&self, path: &str) -> Result<Url, QueueError> {
        self.base
            .join(path)
            .map_err(|e| QueueError::Server(e.to_string()))
    }

    async fn send(
        &self,
        request: reqwest::RequestBuilder,
    ) -> Result<reqwest::Response, QueueError> {
        let response = request
            .bearer_auth(&self.token)
            .send()
            .await
            .map_err(|e| QueueError::Unreachable(chain(&e)))?;
        match response.status() {
            status if status.is_success() => Ok(response),
            StatusCode::UNAUTHORIZED => Err(QueueError::Token),
            status => {
                let text = response.text().await.unwrap_or_default();
                let text: String = text.chars().take(200).collect();
                Err(QueueError::Server(format!("{status} {text}").trim().into()))
            }
        }
    }
}

/// An error and its causes, on one line: reqwest hides the cause otherwise.
fn chain(error: &dyn std::error::Error) -> String {
    let mut out = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        out.push_str(": ");
        out.push_str(&cause.to_string());
        source = cause.source();
    }
    out
}

/// What an entry holds, before sealing.
#[derive(Serialize)]
struct Payload<'a> {
    /// The sender's member list.
    members: &'a [Member],
    /// The sender's clock for every set, so the recipient knows what it has.
    clocks: &'a [(Uuid, Clock)],
    /// The sets the recipients lack.
    sets: &'a [Replica],
}

/// A payload as read: records are checked one by one, as in a direct sync.
#[derive(Deserialize)]
struct Incoming {
    #[serde(default)]
    members: Vec<serde_json::Value>,
    #[serde(default)]
    clocks: Vec<(Uuid, Clock)>,
    #[serde(default)]
    sets: Vec<serde_json::Value>,
}

fn encode(payload: &Payload<'_>) -> Vec<u8> {
    let json = serde_json::to_vec(payload).expect("payloads serialize");
    lz4_flex::compress_prepend_size(&json)
}

fn decode(plain: &[u8]) -> Option<Incoming> {
    let size = plain.get(..4)?;
    let size = u32::from_le_bytes(size.try_into().ok()?) as usize;
    if size > MAX_PLAIN {
        return None;
    }
    let json = lz4_flex::decompress_size_prepended(plain).ok()?;
    serde_json::from_slice(&json).ok()
}

/// One round with the queue: fetch and merge, then send. See the module docs.
pub async fn sync_queue(
    store: &Store,
    me: &QueueDevice,
    client: &QueueClient,
) -> Result<QueueSynced, QueueError> {
    let mut done = QueueSynced::default();
    pull(store, me, client, &mut done).await?;
    forget(store, client).await?;
    push(store, me, client, &mut done).await?;
    Ok(done)
}

enum Sender {
    Member,
    Removed,
    Unknown,
}

async fn sender(store: &Store, me: &EndpointId, from: &EndpointId) -> Result<Sender, QueueError> {
    if from == me {
        return Ok(Sender::Removed);
    }
    let from = from.to_string();
    Ok(
        match store
            .members()
            .await?
            .into_iter()
            .find(|member| member.endpoint_id == from)
        {
            Some(member) if member.removed => Sender::Removed,
            Some(_) => Sender::Member,
            None => Sender::Unknown,
        },
    )
}

async fn pull(
    store: &Store,
    me: &QueueDevice,
    client: &QueueClient,
    done: &mut QueueSynced,
) -> Result<(), QueueError> {
    let id = me.key.public();
    let mut entries = Vec::new();
    let mut after = 0;
    loop {
        let page = client.inbox(&id, after).await?;
        let Some((last, _)) = page.last() else { break };
        after = *last;
        entries.extend(page);
    }

    let mut acked = Vec::new();
    let mut waiting = Vec::new();
    for (entry, body) in entries {
        let opened = seal::open(&me.key, &body)
            .ok()
            .and_then(|(from, plain)| Some((from, decode(&plain)?)));
        let Some((from, payload)) = opened else {
            done.rejected += 1;
            acked.push(entry);
            continue;
        };
        waiting.push((entry, from, payload));
    }

    // A member's entry may vouch for a sender not known yet, so go round
    // until a pass applies nothing new.
    loop {
        let before = waiting.len();
        let mut unknown = Vec::new();
        for (entry, from, payload) in waiting {
            match sender(store, &id, &from).await? {
                Sender::Member => {
                    apply(store, &id.to_string(), &from.to_string(), payload, done).await?;
                    acked.push(entry);
                }
                Sender::Removed => acked.push(entry),
                Sender::Unknown => unknown.push((entry, from, payload)),
            }
        }
        waiting = unknown;
        if waiting.len() == before {
            break;
        }
    }
    done.waiting = waiting.len();

    if !acked.is_empty() {
        client.ack(&id, &acked).await?;
    }
    Ok(())
}

async fn apply(
    store: &Store,
    me: &str,
    from: &str,
    payload: Incoming,
    done: &mut QueueSynced,
) -> Result<(), QueueError> {
    let members = crate::group::clean_members(payload.members);
    done.members += store.merge_members(&members, me).await?;
    let mut delivered = store.delivered(from).await?;
    delivered.note(&payload.clocks);
    delivered.note_members(&members);

    // A device that lists this one as removed sends nothing it should take.
    if !members.iter().any(|m| m.endpoint_id == me && m.removed) {
        for value in payload.sets {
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
    }
    store.save_delivered(from, &delivered).await?;
    Ok(())
}

async fn forget(store: &Store, client: &QueueClient) -> Result<(), QueueError> {
    let removed: Vec<String> = store
        .members()
        .await?
        .into_iter()
        .filter(|member| member.removed)
        .map(|member| member.endpoint_id)
        .collect();
    if !removed.is_empty() {
        client.forget(&removed).await?;
    }
    Ok(())
}

async fn push(
    store: &Store,
    me: &QueueDevice,
    client: &QueueClient,
    done: &mut QueueSynced,
) -> Result<(), QueueError> {
    let members = store.members().await?;
    let clocks = store.clocks().await?;

    // Members missing the same sets share an entry.
    let mut groups: BTreeMap<Vec<Uuid>, Vec<(EndpointId, quiver_core::Delivered)>> =
        BTreeMap::new();
    for member in members.iter().filter(|member| !member.removed) {
        let Ok(peer) = EndpointId::from_str(&member.endpoint_id) else {
            continue;
        };
        let delivered = store.delivered(&member.endpoint_id).await?;
        let missing: Vec<Uuid> = clocks
            .iter()
            .filter(|(id, clock)| !delivered.covers(*id, clock))
            .map(|(id, _)| *id)
            .collect();
        let news = members
            .iter()
            .any(|other| other.endpoint_id != member.endpoint_id && !delivered.has_member(other));
        if !missing.is_empty() || news {
            groups.entry(missing).or_default().push((peer, delivered));
        }
    }

    for (ids, recipients) in groups {
        let mut sets = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(replica) = store.replica(id).await? {
                sets.push(replica);
            }
        }
        let plain = encode(&Payload {
            members: &members,
            clocks: &clocks,
            sets: &sets,
        });
        for chunk in recipients.chunks(MAX_RECIPIENTS) {
            let to: Vec<EndpointId> = chunk.iter().map(|(peer, _)| *peer).collect();
            let sealed = seal::seal(&me.key, &to, &plain)?;
            client.upload(&to, &sealed).await?;
            done.uploaded += 1;
            for (peer, delivered) in chunk {
                let mut delivered = delivered.clone();
                delivered.note(&clocks);
                delivered.note_members(&members);
                store.save_delivered(&peer.to_string(), &delivered).await?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_payload_reads_back() {
        let plain = encode(&Payload {
            members: &[],
            clocks: &[],
            sets: &[],
        });

        let back = decode(&plain).unwrap();

        assert!(back.members.is_empty() && back.clocks.is_empty() && back.sets.is_empty());
    }

    #[test]
    fn a_payload_claiming_a_huge_size_is_refused_before_allocating() {
        let mut plain = u32::MAX.to_le_bytes().to_vec();
        plain.extend_from_slice(b"tiny");

        assert!(decode(&plain).is_none());
    }

    #[test]
    fn a_queue_url_must_be_http() {
        let url = Url::parse("ftp://queue.example.com/").unwrap();

        assert!(matches!(
            QueueClient::new(&url, "t"),
            Err(QueueError::Scheme)
        ));
    }

    #[test]
    fn a_path_prefix_is_kept() {
        let url = Url::parse("https://example.com/queue").unwrap();

        let client = QueueClient::new(&url, "t").unwrap();

        assert_eq!(
            client.url("v1/ping").unwrap().as_str(),
            "https://example.com/queue/v1/ping"
        );
    }
}
