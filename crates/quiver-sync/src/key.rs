//! This device's iroh identity. The secret key is what other devices trust,
//! so it lives only in the system keyring, next to the relay token.
//!
//! Every call blocks on D-Bus, so call these from a blocking thread.

use std::sync::Arc;

use iroh::SecretKey;
use keyring_core::{CredentialStore, Entry};

use crate::token::{TokenError, open_entry, system_store};

const USER: &str = "endpoint-key";

/// The endpoint secret key in the system keyring.
pub struct EndpointKey {
    entry: Entry,
}

impl EndpointKey {
    /// Opens the system keyring.
    pub fn open() -> Result<Self, TokenError> {
        Self::from_store(system_store())
    }

    fn from_store(store: keyring_core::Result<Arc<CredentialStore>>) -> Result<Self, TokenError> {
        Ok(Self {
            entry: open_entry(store, USER)?,
        })
    }

    /// The saved key, or a new one saved now. A damaged key is an error, never
    /// silently replaced: replacing it would give this device a new identity.
    pub fn load_or_create(&self) -> Result<SecretKey, TokenError> {
        match self.entry.get_secret() {
            Ok(bytes) => {
                let bytes: [u8; 32] = bytes.try_into().map_err(|bytes: Vec<u8>| {
                    TokenError::Keyring(format!(
                        "the saved endpoint key has {} bytes, not 32",
                        bytes.len()
                    ))
                })?;
                Ok(SecretKey::from_bytes(&bytes))
            }
            Err(keyring_core::Error::NoEntry) => {
                let key = SecretKey::generate();
                self.entry
                    .set_secret(&key.to_bytes())
                    .map_err(|e| TokenError::Keyring(e.to_string()))?;
                Ok(key)
            }
            Err(e) => Err(TokenError::Keyring(e.to_string())),
        }
    }

    /// Removes the key, so the device gets a new identity next time.
    /// Removing a key that is not there is fine.
    pub fn clear(&self) -> Result<(), TokenError> {
        match self.entry.delete_credential() {
            Ok(()) | Err(keyring_core::Error::NoEntry) => Ok(()),
            Err(e) => Err(TokenError::Keyring(e.to_string())),
        }
    }
}

#[cfg(test)]
mod tests {
    use keyring_core::Error;
    use keyring_core::mock::Store as MockStore;

    use super::*;
    use crate::token::SERVICE;

    fn mock_store() -> Arc<CredentialStore> {
        MockStore::new().unwrap()
    }

    fn key(store: &Arc<CredentialStore>) -> EndpointKey {
        EndpointKey::from_store(Ok(store.clone())).unwrap()
    }

    #[test]
    fn the_first_key_is_created_and_then_kept() {
        let store = mock_store();

        let first = key(&store).load_or_create().unwrap();
        let again = key(&store).load_or_create().unwrap();

        assert_eq!(first.public(), again.public());
    }

    #[test]
    fn each_keyring_gets_its_own_key() {
        let a = key(&mock_store()).load_or_create().unwrap();
        let b = key(&mock_store()).load_or_create().unwrap();

        assert_ne!(a.public(), b.public());
    }

    #[test]
    fn a_damaged_key_is_reported_not_replaced() {
        let store = mock_store();
        let entry = Entry::new_in_store(&store, SERVICE, USER).unwrap();
        entry.set_secret(b"short").unwrap();

        let result = key(&store).load_or_create();

        assert!(matches!(result, Err(TokenError::Keyring(_))), "{result:?}");
        assert_eq!(entry.get_secret().unwrap(), b"short", "left as it was");
    }

    #[test]
    fn clearing_the_key_gives_the_device_a_new_one() {
        let store = mock_store();
        let first = key(&store).load_or_create().unwrap();

        key(&store).clear().unwrap();
        key(&store).clear().unwrap();

        let next = key(&store).load_or_create().unwrap();
        assert_ne!(first.public(), next.public());
    }

    #[test]
    fn without_a_keyring_there_is_no_key() {
        let missing = Err(Error::NoStorageAccess("no D-Bus session".into()));

        let result = EndpointKey::from_store(missing);

        assert!(matches!(result, Err(TokenError::NoKeyring(_))));
    }
}
