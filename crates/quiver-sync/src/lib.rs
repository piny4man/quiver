//! Quiver sync: talks to the user's own iroh relay.
//!
//! Nothing here runs unless the user asks for it: with sync off, Quiver makes no
//! network connections.

pub mod exchange;
pub mod host;
pub mod key;
pub mod relay;
pub mod service;
pub mod token;

pub use exchange::{ALPN, ExchangeError, Exchanged, exchange};
pub use host::{Credentials, DEFAULT_EVERY, LoadCredentials, SyncHost};
pub use iroh::EndpointId;
pub use key::EndpointKey;
pub use relay::{RelayTestError, relay_mode, test_relay};
pub use service::{PeerSync, SyncConfig, SyncError, SyncService};

pub use token::{KeyringTokens, TokenError};
