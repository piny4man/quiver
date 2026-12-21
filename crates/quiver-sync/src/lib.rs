//! Quiver sync: talks to the user's own iroh relay.
//!
//! Nothing here runs unless the user asks for it: with sync off, Quiver makes no
//! network connections.

pub mod exchange;
mod group;
pub mod host;
pub mod key;
pub mod pair;
pub mod queue;
pub mod relay;
pub mod service;
pub mod ticket;
pub mod token;

pub use exchange::{ALPN, ExchangeError, Exchanged, exchange};
pub use host::{Credentials, DEFAULT_EVERY, LoadCredentials, SyncActivity, SyncHost};
pub use iroh::EndpointId;
pub use key::EndpointKey;
pub use pair::{INVITE_TTL, PAIR_ALPN, device_name};
pub use relay::{RelayTestError, relay_mode, test_relay};
pub use service::{PeerStatus, PeerSync, QueueStatus, SyncConfig, SyncError, SyncService};
pub use ticket::{PairSecret, PairTicket, TicketError};

pub use token::{KeyringTokens, TokenError};
