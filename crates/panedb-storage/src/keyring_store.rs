use panedb_core::{PaneError, PaneResult};
use std::collections::HashMap;
use std::sync::Mutex;

const SERVICE_NAME: &str = "PaneDB";

pub trait SecretStore: Send + Sync {
    fn set_secret(&self, key: &str, value: &str) -> PaneResult<()>;
    fn get_secret(&self, key: &str) -> PaneResult<Option<String>>;
    fn delete_secret(&self, key: &str) -> PaneResult<()>;
}

/// Windows Credential Manager (and cross-platform OS keyring) backed secret store.
pub struct OsKeyringStore;

impl SecretStore for OsKeyringStore {
    fn set_secret(&self, key: &str, value: &str) -> PaneResult<()> {
        let entry = keyring::Entry::new(SERVICE_NAME, key)
            .map_err(|e| PaneError::StorageError(format!("Keyring init failed: {e}")))?;
        entry
            .set_password(value)
            .map_err(|e| PaneError::StorageError(format!("Keyring write failed: {e}")))
    }

    fn get_secret(&self, key: &str) -> PaneResult<Option<String>> {
        let entry = keyring::Entry::new(SERVICE_NAME, key)
            .map_err(|e| PaneError::StorageError(format!("Keyring init failed: {e}")))?;
        match entry.get_password() {
            Ok(pwd) => Ok(Some(pwd)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(PaneError::StorageError(format!("Keyring read failed: {e}"))),
        }
    }

    fn delete_secret(&self, key: &str) -> PaneResult<()> {
        let entry = keyring::Entry::new(SERVICE_NAME, key)
            .map_err(|e| PaneError::StorageError(format!("Keyring init failed: {e}")))?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(PaneError::StorageError(format!("Keyring delete failed: {e}"))),
        }
    }
}

/// In-memory secret store for isolated automated unit tests.
#[derive(Default)]
pub struct InMemorySecretStore {
    inner: Mutex<HashMap<String, String>>,
}

impl SecretStore for InMemorySecretStore {
    fn set_secret(&self, key: &str, value: &str) -> PaneResult<()> {
        self.inner
            .lock()
            .expect("secret lock")
            .insert(key.to_string(), value.to_string());
        Ok(())
    }

    fn get_secret(&self, key: &str) -> PaneResult<Option<String>> {
        Ok(self.inner.lock().expect("secret lock").get(key).cloned())
    }

    fn delete_secret(&self, key: &str) -> PaneResult<()> {
        self.inner.lock().expect("secret lock").remove(key);
        Ok(())
    }
}

pub fn password_key(connection_id: &str) -> String {
    format!("conn:{connection_id}:password")
}

pub fn ssh_password_key(connection_id: &str) -> String {
    format!("conn:{connection_id}:ssh_password")
}

pub fn ssh_passphrase_key(connection_id: &str) -> String {
    format!("conn:{connection_id}:ssh_passphrase")
}
