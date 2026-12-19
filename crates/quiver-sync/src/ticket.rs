//! Pairing tickets: what one device shows and the other pastes to pair.
//!
//! A ticket holds the showing device's id, its relay and a one-time secret.
//! Its text is `QUIVER-` and then base32, so it uses only characters that fit
//! a QR code's alphanumeric mode.

use std::fmt;
use std::str::FromStr;

use data_encoding::{BASE32_NOPAD, DecodeKind};
use iroh::EndpointId;
use url::Url;

const PREFIX: &str = "QUIVER-";
/// The layout below; a newer layout gets a new number.
const VERSION: u8 = 1;
const ID_LEN: usize = 32;
const SECRET_LEN: usize = 16;
/// Version, id, secret and the relay's length, before the relay itself.
const HEAD_LEN: usize = 1 + ID_LEN + SECRET_LEN + 2;

/// The secret that proves the paster got the ticket from the showing device.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct PairSecret([u8; SECRET_LEN]);

impl PairSecret {
    /// A new random secret.
    pub fn generate() -> Self {
        let mut bytes = [0; SECRET_LEN];
        getrandom::fill(&mut bytes).expect("the OS has no random source");
        Self(bytes)
    }

    pub fn to_bytes(self) -> [u8; SECRET_LEN] {
        self.0
    }

    pub fn from_bytes(bytes: [u8; SECRET_LEN]) -> Self {
        Self(bytes)
    }
}

impl fmt::Debug for PairSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PairSecret(..)")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairTicket {
    pub id: EndpointId,
    pub relay: Option<Url>,
    pub secret: PairSecret,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TicketError {
    #[error("this is not a Quiver pairing ticket")]
    NotATicket,
    #[error("this ticket is from a newer version of Quiver")]
    Version,
    #[error("this ticket is damaged; copy it again")]
    Damaged,
}

/// The bytes are: version, id, secret, the relay's length as a big-endian
/// `u16`, then the relay URL. The length lets a cut ticket be told apart.
impl fmt::Display for PairTicket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let relay = self.relay.as_ref().map_or("", Url::as_str).as_bytes();
        let relay_len = u16::try_from(relay.len()).map_err(|_| fmt::Error)?;
        let mut bytes = Vec::with_capacity(HEAD_LEN + relay.len());
        bytes.push(VERSION);
        bytes.extend_from_slice(self.id.as_bytes());
        bytes.extend_from_slice(&self.secret.0);
        bytes.extend_from_slice(&relay_len.to_be_bytes());
        bytes.extend_from_slice(relay);
        write!(f, "{PREFIX}{}", BASE32_NOPAD.encode(&bytes))
    }
}

impl FromStr for PairTicket {
    type Err = TicketError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let text: String = text
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>()
            .to_ascii_uppercase();
        let body = text
            .strip_prefix(PREFIX)
            .filter(|body| !body.is_empty())
            .ok_or(TicketError::NotATicket)?;
        let bytes = BASE32_NOPAD
            .decode(body.as_bytes())
            .map_err(|e| match e.kind {
                DecodeKind::Symbol => TicketError::NotATicket,
                _ => TicketError::Damaged,
            })?;
        let (&version, rest) = bytes.split_first().ok_or(TicketError::Damaged)?;
        if version != VERSION {
            return Err(TicketError::Version);
        }
        if bytes.len() < HEAD_LEN {
            return Err(TicketError::Damaged);
        }
        let (id, rest) = rest.split_at(ID_LEN);
        let (secret, rest) = rest.split_at(SECRET_LEN);
        let (relay_len, relay) = rest.split_at(2);
        let relay_len = usize::from(u16::from_be_bytes([relay_len[0], relay_len[1]]));
        if relay.len() != relay_len {
            return Err(TicketError::Damaged);
        }
        let id = EndpointId::from_bytes(id.try_into().expect("split at ID_LEN"))
            .map_err(|_| TicketError::Damaged)?;
        let secret = PairSecret(secret.try_into().expect("split at SECRET_LEN"));
        let relay = match relay {
            [] => None,
            relay => Some(
                std::str::from_utf8(relay)
                    .ok()
                    .and_then(|relay| Url::parse(relay).ok())
                    .ok_or(TicketError::Damaged)?,
            ),
        };
        Ok(Self { id, relay, secret })
    }
}
