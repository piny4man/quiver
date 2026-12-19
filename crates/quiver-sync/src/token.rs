//! The relay token. It is a secret, so it lives only in the system keyring.
//!
//! There is no plaintext fallback: without a keyring the token is not saved.
//! Every call blocks on D-Bus, so call these from a blocking thread.

use std::sync::Arc;

use keyring_core::{CredentialStore, Entry};

pub(crate) const SERVICE: &str = "quiver";
const USER: &str = "relay-token";

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TokenError {
    #[error("no system keyring is available, so the token cannot be stored safely: {0}")]
    NoKeyring(String),
    #[error("keyring error: {0}")]
    Keyring(String),
}

/// The relay token in the system keyring (Secret Service on Linux).
pub struct KeyringTokens {
    entry: Entry,
}

impl KeyringTokens {
    /// Opens the system keyring.
    pub fn open() -> Result<Self, TokenError> {
        Self::from_store(system_store())
    }

    fn from_store(store: keyring_core::Result<Arc<CredentialStore>>) -> Result<Self, TokenError> {
        Ok(Self {
            entry: open_entry(store, USER)?,
        })
    }

    /// The saved token, if any.
    pub fn get(&self) -> Result<Option<String>, TokenError> {
        match self.entry.get_password() {
            Ok(token) => Ok(Some(token)),
            Err(keyring_core::Error::NoEntry) => Ok(None),
            Err(e) => Err(TokenError::Keyring(e.to_string())),
        }
    }

    pub fn set(&self, token: &str) -> Result<(), TokenError> {
        self.entry
            .set_password(token)
            .map_err(|e| TokenError::Keyring(e.to_string()))
    }

    /// Removes the token. Removing a token that is not there is fine.
    pub fn clear(&self) -> Result<(), TokenError> {
        match self.entry.delete_credential() {
            Ok(()) | Err(keyring_core::Error::NoEntry) => Ok(()),
            Err(e) => Err(TokenError::Keyring(e.to_string())),
        }
    }
}

/// Our entry named `user` in `store`, or `NoKeyring` when there is no store.
pub(crate) fn open_entry(
    store: keyring_core::Result<Arc<CredentialStore>>,
    user: &str,
) -> Result<Entry, TokenError> {
    let store = store.map_err(|e| TokenError::NoKeyring(e.to_string()))?;
    Entry::new_in_store(&store, SERVICE, user).map_err(|e| TokenError::NoKeyring(e.to_string()))
}

#[cfg(target_os = "linux")]
pub(crate) fn system_store() -> keyring_core::Result<Arc<CredentialStore>> {
    let store: Arc<CredentialStore> = zbus_secret_service_keyring_store::Store::new()?;
    Ok(store)
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn system_store() -> keyring_core::Result<Arc<CredentialStore>> {
    Err(keyring_core::Error::NotSupportedByStore(
        "Quiver supports only the Linux Secret Service keyring for now".into(),
    ))
}

#[cfg(test)]
mod tests {
    use keyring_core::Error;
    use keyring_core::mock::{Cred, Store as MockStore};

    use super::*;

    fn mock_store() -> Arc<CredentialStore> {
        MockStore::new().unwrap()
    }

    fn tokens(store: &Arc<CredentialStore>) -> KeyringTokens {
        KeyringTokens::from_store(Ok(store.clone())).unwrap()
    }

    /// Makes the next keyring call on our entry fail with `error`.
    fn fail_next(store: &Arc<CredentialStore>, error: Error) {
        let entry = store.build(SERVICE, USER, None).unwrap();
        let cred: &Cred = entry.as_any().downcast_ref().unwrap();
        cred.set_error(error);
    }

    #[test]
    fn no_token_reads_as_none() {
        let store = mock_store();

        assert_eq!(tokens(&store).get(), Ok(None));
    }

    #[test]
    fn a_saved_token_reads_back_and_can_be_cleared() {
        let store = mock_store();
        let tokens = tokens(&store);

        tokens.set("s3cret").unwrap();
        assert_eq!(tokens.get(), Ok(Some("s3cret".into())));

        tokens.clear().unwrap();
        assert_eq!(tokens.get(), Ok(None));
        assert_eq!(tokens.clear(), Ok(()), "clearing twice is fine");
    }

    #[test]
    fn without_a_keyring_nothing_is_stored() {
        let missing = Err(Error::NoStorageAccess("no D-Bus session".into()));

        let result = KeyringTokens::from_store(missing);

        assert!(matches!(result, Err(TokenError::NoKeyring(_))));
    }

    #[test]
    fn keyring_failures_are_reported() {
        let store = mock_store();
        let tokens = tokens(&store);

        fail_next(&store, Error::NoStorageAccess("locked".into()));
        let result = tokens.set("s3cret");

        assert!(matches!(result, Err(TokenError::Keyring(_))), "{result:?}");
    }
}
