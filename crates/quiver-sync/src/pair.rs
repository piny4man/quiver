//! Pairing: one device makes a one-time ticket, the other redeems it.
//!
//! The joining device dials the ticket's device on [`PAIR_ALPN`] and sends the
//! ticket's secret with its own name and relay. If the secret matches an open
//! invite, the inviting device saves the joiner as a peer, answers with its
//! own name, the sync group's member list and key, and forgets the invite.
//! The joiner then saves the inviting device and every member it lists, so it
//! joins the whole group at once. Both sync right after.

use std::sync::Arc;
use std::time::{Duration, Instant};

use iroh::endpoint::{Connection, VarInt};
use iroh::protocol::{AcceptError, ProtocolHandler};
use iroh::{Endpoint, EndpointAddr, RelayUrl};
use quiver_core::{GroupKey, Peer};
use serde::{Deserialize, Serialize};
use url::Url;

use crate::exchange::{read_message, write_message};
use crate::group::{clean_members, clean_name};
use crate::service::{CLOSE_TIMEOUT, DONE, REFUSED, Shared, SyncError, refusal};
use crate::ticket::{PairSecret, PairTicket};

/// The iroh protocol id for pairing. Version 2 hands over the sync group.
pub const PAIR_ALPN: &[u8] = b"quiver/pair/2";

/// How long a pairing ticket works.
pub const INVITE_TTL: Duration = Duration::from_secs(10 * 60);

/// The name other devices show for this one: the host name, or "Quiver
/// device" when there is none.
pub fn device_name() -> String {
    let name = gethostname::gethostname()
        .to_string_lossy()
        .trim()
        .to_owned();
    if name.is_empty() {
        "Quiver device".into()
    } else {
        name
    }
}

/// A ticket this device made that has not been used yet.
#[derive(Debug)]
pub(crate) struct Invite {
    secret: PairSecret,
    expires: Instant,
}

/// What the joining device sends.
#[derive(Serialize, Deserialize)]
struct Hello {
    secret: [u8; 16],
    name: String,
    relay: Option<String>,
}

/// What the inviting device answers when the ticket is good.
#[derive(Serialize, Deserialize)]
struct Welcome {
    name: String,
    /// The group's member list, removed devices included. Each record is
    /// checked on its own, so one bad record does not spoil the rest.
    members: Vec<serde_json::Value>,
    key: GroupKey,
}

impl Shared {
    /// Opens an invite that works once, for `ttl`.
    pub(crate) fn open_invite(&self, ttl: Duration) -> PairSecret {
        let secret = PairSecret::generate();
        let now = Instant::now();
        let mut invites = self.invites.lock().unwrap_or_else(|e| e.into_inner());
        invites.retain(|invite| invite.expires > now);
        invites.push(Invite {
            secret,
            expires: now + ttl,
        });
        secret
    }

    /// Uses up the open invite for `secret`. False if there is none.
    fn redeem(&self, secret: [u8; 16]) -> bool {
        let now = Instant::now();
        let mut invites = self.invites.lock().unwrap_or_else(|e| e.into_inner());
        invites.retain(|invite| invite.expires > now);
        let found = invites
            .iter()
            .position(|invite| same(&invite.secret.to_bytes(), &secret));
        found.map(|at| invites.remove(at)).is_some()
    }
}

/// Compares secrets in constant time.
fn same(a: &[u8; 16], b: &[u8; 16]) -> bool {
    a.iter().zip(b).fold(0, |diff, (x, y)| diff | (x ^ y)) == 0
}

/// Dials the ticket's device, redeems the ticket and saves that device and
/// the rest of its group.
pub(crate) async fn join(
    endpoint: &Endpoint,
    shared: &Shared,
    ticket: &PairTicket,
) -> Result<Peer, SyncError> {
    let mut addr = EndpointAddr::new(ticket.id);
    if let Some(relay) = ticket
        .relay
        .clone()
        .map(RelayUrl::from)
        .or(shared.relay.clone())
    {
        addr = addr.with_relay_url(relay);
    }
    let conn = endpoint
        .connect(addr, PAIR_ALPN)
        .await
        .map_err(|e| SyncError::Connect(e.to_string()))?;
    let welcome = async {
        let (mut send, mut recv) = conn.open_bi().await.map_err(std::io::Error::from)?;
        let hello = Hello {
            secret: ticket.secret.to_bytes(),
            name: shared.name.clone(),
            relay: shared.home.as_ref().map(Url::to_string),
        };
        write_message(&mut send, &hello).await?;
        send.finish().map_err(std::io::Error::other)?;
        read_message::<_, Welcome>(&mut recv).await
    }
    .await;
    let welcome = match welcome {
        Ok(welcome) => welcome,
        Err(e) => {
            return Err(match refusal(&conn) {
                Some(SyncError::Refused) => SyncError::TicketRejected,
                _ => e.into(),
            });
        }
    };
    conn.close(VarInt::from_u32(DONE), b"paired");
    let peer = Peer {
        endpoint_id: ticket.id.to_string(),
        name: clean_name(&welcome.name),
        relay: ticket.relay.clone(),
    };
    shared.store.add_peer(&peer).await?;
    let me = endpoint.id().to_string();
    shared
        .store
        .merge_members(&clean_members(welcome.members), &me)
        .await?;
    shared.store.merge_group_key(&welcome.key).await?;
    for member in shared.store.peers().await? {
        shared.paired(&member.endpoint_id);
    }
    Ok(peer)
}

/// Answers devices that redeem a ticket.
#[derive(Debug, Clone)]
pub(crate) struct Pairer(pub(crate) Arc<Shared>);

impl ProtocolHandler for Pairer {
    async fn accept(&self, conn: Connection) -> Result<(), AcceptError> {
        let shared = &self.0;
        let (mut send, mut recv) = conn.accept_bi().await.map_err(AcceptError::from_err)?;
        let hello: Hello = read_message(&mut recv)
            .await
            .map_err(AcceptError::from_err)?;
        if !shared.redeem(hello.secret) {
            conn.close(VarInt::from_u32(REFUSED), b"unknown ticket");
            return Ok(());
        }
        let peer = Peer {
            endpoint_id: conn.remote_id().to_string(),
            name: clean_name(&hello.name),
            relay: hello.relay.and_then(|relay| Url::parse(&relay).ok()),
        };
        shared
            .store
            .add_peer(&peer)
            .await
            .map_err(AcceptError::from_err)?;
        shared.paired(&peer.endpoint_id);
        let store_error = AcceptError::from_err;
        let members = shared.store.members().await.map_err(store_error)?;
        let welcome = Welcome {
            name: shared.name.clone(),
            members: members
                .iter()
                .map(serde_json::to_value)
                .collect::<Result<_, _>>()
                .map_err(AcceptError::from_err)?,
            key: shared.store.group_key().await.map_err(store_error)?,
        };
        write_message(&mut send, &welcome)
            .await
            .map_err(AcceptError::from_err)?;
        send.finish().map_err(AcceptError::from_err)?;
        // The joiner closes once it has read the welcome.
        let _ = tokio::time::timeout(CLOSE_TIMEOUT, conn.closed()).await;
        Ok(())
    }
}
