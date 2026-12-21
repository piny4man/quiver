//! Sealing queue entries so only the members they are for can read them.
//!
//! Each entry gets a fresh random content key that encrypts the body. The
//! content key is then wrapped once per recipient under a key only the sender
//! and that recipient can derive: an X25519 agreement between their iroh
//! endpoint keys, which are Ed25519 keys turned into their Curve25519 form.
//! Opening an entry therefore also proves who sent it.
//!
//! ```text
//! "QVQ1" | sender key (32) | salt (16) | count (u16 BE)
//!        | count × (recipient key (32) | wrapped content key (32 + 16 tag))
//!        | body sealed under the content key (… + 16 tag), the header as AAD
//! ```
//!
//! Each key encrypts exactly one message, so a zero nonce is safe.

use curve25519_dalek::MontgomeryPoint;
use ed25519_dalek::{SigningKey, VerifyingKey};
use iroh::{PublicKey, SecretKey};
use ring::aead::{Aad, CHACHA20_POLY1305, LessSafeKey, Nonce, UnboundKey};

const MAGIC: &[u8; 4] = b"QVQ1";
/// Keeps a wrap key from being any other hash of the same agreement.
const WRAP_CONTEXT: &str = "quiver queue wrap v1";
const KEY: usize = 32;
const TAG: usize = 16;
const SALT: usize = 16;
const SLOT: usize = KEY + KEY + TAG;
const FIXED: usize = MAGIC.len() + KEY + SALT + 2;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SealError {
    #[error("an entry is for 1 to {} devices", u16::MAX)]
    Recipients,
    #[error("a recipient's key cannot be used")]
    BadKey,
    #[error("no randomness: {0}")]
    Random(String),
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OpenError {
    #[error("not a queue entry")]
    Malformed,
    #[error("the entry is not for this device")]
    NotForMe,
    #[error("the entry was altered or not sent by the device it names")]
    Forged,
}

/// Seals `plain` from `from` so each of `to` can open it.
pub(crate) fn seal(from: &SecretKey, to: &[PublicKey], plain: &[u8]) -> Result<Vec<u8>, SealError> {
    let count = u16::try_from(to.len()).map_err(|_| SealError::Recipients)?;
    if count == 0 {
        return Err(SealError::Recipients);
    }
    let mut salt = [0u8; SALT];
    let mut content = [0u8; KEY];
    getrandom::fill(&mut salt).map_err(|e| SealError::Random(e.to_string()))?;
    getrandom::fill(&mut content).map_err(|e| SealError::Random(e.to_string()))?;

    let sender = from.public();
    let mut out = Vec::with_capacity(FIXED + to.len() * SLOT + plain.len() + TAG);
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(sender.as_bytes());
    out.extend_from_slice(&salt);
    out.extend_from_slice(&count.to_be_bytes());
    for recipient in to {
        let wrap = wrap_key(from, recipient, &sender, recipient, &salt).ok_or(SealError::BadKey)?;
        let mut wrapped = content.to_vec();
        cipher(&wrap)
            .seal_in_place_append_tag(zero_nonce(), Aad::empty(), &mut wrapped)
            .map_err(|_| SealError::BadKey)?;
        out.extend_from_slice(recipient.as_bytes());
        out.extend_from_slice(&wrapped);
    }

    let mut body = plain.to_vec();
    cipher(&content)
        .seal_in_place_append_tag(zero_nonce(), Aad::from(&out[..]), &mut body)
        .map_err(|_| SealError::BadKey)?;
    out.extend_from_slice(&body);
    Ok(out)
}

/// Opens an entry sealed for `me`. Returns who sealed it and what it holds.
pub(crate) fn open(me: &SecretKey, sealed: &[u8]) -> Result<(PublicKey, Vec<u8>), OpenError> {
    if sealed.len() < FIXED || &sealed[..MAGIC.len()] != MAGIC {
        return Err(OpenError::Malformed);
    }
    let sender: [u8; KEY] = sealed[4..4 + KEY].try_into().expect("sized slice");
    let sender = PublicKey::from_bytes(&sender).map_err(|_| OpenError::Malformed)?;
    let salt: [u8; SALT] = sealed[4 + KEY..4 + KEY + SALT]
        .try_into()
        .expect("sized slice");
    let count = u16::from_be_bytes([sealed[FIXED - 2], sealed[FIXED - 1]]) as usize;
    let header = FIXED + count * SLOT;
    if count == 0 || sealed.len() < header + TAG {
        return Err(OpenError::Malformed);
    }

    let mine = me.public();
    let slot = sealed[FIXED..header]
        .as_chunks::<SLOT>()
        .0
        .iter()
        .find(|slot| &slot[..KEY] == mine.as_bytes())
        .ok_or(OpenError::NotForMe)?;
    let wrap = wrap_key(me, &sender, &sender, &mine, &salt).ok_or(OpenError::Forged)?;
    let mut wrapped = slot[KEY..].to_vec();
    let content: [u8; KEY] = cipher(&wrap)
        .open_in_place(zero_nonce(), Aad::empty(), &mut wrapped)
        .map_err(|_| OpenError::Forged)?
        .try_into()
        .map_err(|_| OpenError::Forged)?;

    let mut body = sealed[header..].to_vec();
    let plain = cipher(&content)
        .open_in_place(zero_nonce(), Aad::from(&sealed[..header]), &mut body)
        .map_err(|_| OpenError::Forged)?;
    let len = plain.len();
    body.truncate(len);
    Ok((sender, body))
}

/// The key that wraps the content key from `from` to `to`, derived on either
/// side: by the sender with `(its secret, to)`, by the recipient with
/// `(its secret, from)`. `None` when the agreement is degenerate.
fn wrap_key(
    mine: &SecretKey,
    theirs: &PublicKey,
    from: &PublicKey,
    to: &PublicKey,
    salt: &[u8; SALT],
) -> Option<[u8; KEY]> {
    let shared =
        montgomery(theirs)?.mul_clamped(SigningKey::from_bytes(&mine.to_bytes()).to_scalar_bytes());
    if shared.as_bytes() == &[0u8; KEY] {
        return None;
    }
    let mut hasher = blake3::Hasher::new_derive_key(WRAP_CONTEXT);
    hasher.update(shared.as_bytes());
    hasher.update(from.as_bytes());
    hasher.update(to.as_bytes());
    hasher.update(salt);
    Some(*hasher.finalize().as_bytes())
}

fn montgomery(key: &PublicKey) -> Option<MontgomeryPoint> {
    VerifyingKey::from_bytes(key.as_bytes())
        .ok()
        .map(|key| key.to_montgomery())
}

fn cipher(key: &[u8; KEY]) -> LessSafeKey {
    LessSafeKey::new(UnboundKey::new(&CHACHA20_POLY1305, key).expect("a 32-byte key"))
}

fn zero_nonce() -> Nonce {
    Nonce::assume_unique_for_key([0; 12])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys() -> (SecretKey, SecretKey, SecretKey) {
        (
            SecretKey::generate(),
            SecretKey::generate(),
            SecretKey::generate(),
        )
    }

    #[test]
    fn every_recipient_opens_it_and_learns_the_sender() {
        let (a, b, c) = keys();

        let sealed = seal(&a, &[b.public(), c.public()], b"the sets").unwrap();

        for me in [&b, &c] {
            assert_eq!(open(me, &sealed), Ok((a.public(), b"the sets".to_vec())));
        }
    }

    #[test]
    fn a_device_it_is_not_for_cannot_open_it() {
        let (a, b, c) = keys();

        let sealed = seal(&a, &[b.public()], b"the sets").unwrap();

        assert_eq!(open(&c, &sealed), Err(OpenError::NotForMe));
        assert_eq!(
            open(&a, &sealed),
            Err(OpenError::NotForMe),
            "nor the sender"
        );
    }

    #[test]
    fn the_body_is_not_readable() {
        let (a, b, _) = keys();

        let sealed = seal(&a, &[b.public()], b"Payroll https://secret.example").unwrap();

        for plain in [&b"Payroll"[..], b"secret.example"] {
            assert!(!sealed.windows(plain.len()).any(|w| w == plain));
        }
    }

    #[test]
    fn any_changed_byte_is_caught() {
        let (a, b, _) = keys();
        let sealed = seal(&a, &[b.public()], b"the sets").unwrap();

        // Skip the recipient key: changing it makes the entry not for b.
        let slot = FIXED..FIXED + KEY;
        for at in (0..sealed.len()).filter(|at| !slot.contains(at)) {
            let mut bent = sealed.clone();
            bent[at] ^= 1;
            assert!(open(&b, &bent).is_err(), "byte {at}");
        }
    }

    #[test]
    fn a_member_cannot_pass_an_entry_off_as_another_members() {
        let (a, b, c) = keys();
        // c seals for b, then claims a sent it.
        let mut sealed = seal(&c, &[b.public()], b"from c").unwrap();

        sealed[4..4 + KEY].copy_from_slice(a.public().as_bytes());

        assert_eq!(open(&b, &sealed), Err(OpenError::Forged));
    }

    #[test]
    fn two_seals_of_the_same_body_differ() {
        let (a, b, _) = keys();

        let one = seal(&a, &[b.public()], b"same").unwrap();
        let two = seal(&a, &[b.public()], b"same").unwrap();

        assert_ne!(one, two);
    }

    #[test]
    fn junk_and_empty_lists_are_refused() {
        let (a, b, _) = keys();

        assert_eq!(seal(&a, &[], b"x"), Err(SealError::Recipients));
        assert_eq!(open(&b, b"QVQ1"), Err(OpenError::Malformed));
        assert_eq!(
            open(
                &b,
                b"nonsense that is long enough to parse as a header maybe"
            ),
            Err(OpenError::Malformed)
        );
    }
}
