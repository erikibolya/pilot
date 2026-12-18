//! Secure secret storage: Windows Credential Manager on Windows, in-memory
//! storage for tests and non-Windows fallback.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex};

use crate::error::SettingsError;

/// Key/value storage for secrets (API keys, MCP tokens, ...).
///
/// Values must never be written to `config.json`; only keys/values handled by
/// this trait are persisted, and only in the platform's secure store.
pub trait SecretStore: Send + Sync {
    /// Store or overwrite the secret for `key`.
    fn set(&self, key: &str, value: &str) -> Result<(), SettingsError>;
    /// Read the secret for `key`, or `None` if no entry exists.
    fn get(&self, key: &str) -> Result<Option<String>, SettingsError>;
    /// Delete the secret for `key`; deleting a missing key is not an error.
    fn delete(&self, key: &str) -> Result<(), SettingsError>;
}

fn check_key(key: &str) -> Result<(), SettingsError> {
    if key.trim().is_empty() {
        return Err(SettingsError::Secret(
            "klíč tajemství nesmí být prázdný".to_string(),
        ));
    }
    Ok(())
}

/// In-memory [`SecretStore`] for tests and non-Windows fallback.
///
/// Values are kept in a `Mutex<HashMap>` and are never written to disk.
#[derive(Default)]
pub struct MemorySecretStore {
    entries: Mutex<HashMap<String, String>>,
}

impl MemorySecretStore {
    /// Create an empty in-memory secret store.
    pub fn new() -> Self {
        Self {
            entries: Mutex::new(HashMap::new()),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, String>> {
        self.entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl fmt::Debug for MemorySecretStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let count = self.entries.lock().map(|guard| guard.len()).unwrap_or(0);
        f.debug_struct("MemorySecretStore")
            .field("entries", &count)
            .finish()
    }
}

impl SecretStore for MemorySecretStore {
    fn set(&self, key: &str, value: &str) -> Result<(), SettingsError> {
        check_key(key)?;
        self.lock().insert(key.to_string(), value.to_string());
        Ok(())
    }

    fn get(&self, key: &str) -> Result<Option<String>, SettingsError> {
        check_key(key)?;
        Ok(self.lock().get(key).cloned())
    }

    fn delete(&self, key: &str) -> Result<(), SettingsError> {
        check_key(key)?;
        self.lock().remove(key);
        Ok(())
    }
}

/// Windows Credential Manager backed [`SecretStore`].
///
/// Entries are stored as generic credentials under the `pilot` service in the
/// Windows Credential Manager via the `keyring` crate. On non-Windows targets
/// every operation returns [`SettingsError::Secret`] and [`secret_store`] falls
/// back to [`MemorySecretStore`].
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemSecretStore;

#[cfg(windows)]
const KEYRING_SERVICE: &str = "pilot";

impl SystemSecretStore {
    /// Construct the system secret store.
    pub fn new() -> Self {
        Self
    }
}

#[cfg(windows)]
impl SystemSecretStore {
    fn entry(key: &str) -> Result<keyring::Entry, SettingsError> {
        check_key(key)?;
        keyring::Entry::new(KEYRING_SERVICE, key).map_err(|err| {
            SettingsError::Secret(format!(
                "nepodařilo se otevřít položku '{key}' ve Windows Credential Manageru: {err}"
            ))
        })
    }
}

#[cfg(windows)]
impl SecretStore for SystemSecretStore {
    fn set(&self, key: &str, value: &str) -> Result<(), SettingsError> {
        let entry = Self::entry(key)?;
        entry.set_password(value).map_err(|err| {
            SettingsError::Secret(format!(
                "nepodařilo se uložit tajemství '{key}' do Windows Credential Manageru: {err}"
            ))
        })
    }

    fn get(&self, key: &str) -> Result<Option<String>, SettingsError> {
        let entry = Self::entry(key)?;
        match entry.get_password() {
            Ok(value) => Ok(Some(value)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(err) => Err(SettingsError::Secret(format!(
                "nepodařilo se přečíst tajemství '{key}' z Windows Credential Manageru: {err}"
            ))),
        }
    }

    fn delete(&self, key: &str) -> Result<(), SettingsError> {
        let entry = Self::entry(key)?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(err) => Err(SettingsError::Secret(format!(
                "nepodařilo se smazat tajemství '{key}' z Windows Credential Manageru: {err}"
            ))),
        }
    }
}

#[cfg(not(windows))]
fn unsupported() -> SettingsError {
    SettingsError::Secret(
        "systémové úložiště tajemství (Windows Credential Manager) je dostupné jen na Windows"
            .to_string(),
    )
}

#[cfg(not(windows))]
impl SecretStore for SystemSecretStore {
    fn set(&self, _key: &str, _value: &str) -> Result<(), SettingsError> {
        Err(unsupported())
    }

    fn get(&self, _key: &str) -> Result<Option<String>, SettingsError> {
        Err(unsupported())
    }

    fn delete(&self, _key: &str) -> Result<(), SettingsError> {
        Err(unsupported())
    }
}

/// Return the platform secret store: Windows Credential Manager on Windows,
/// an in-memory store elsewhere.
pub fn secret_store() -> Arc<dyn SecretStore> {
    #[cfg(windows)]
    {
        Arc::new(SystemSecretStore::new())
    }
    #[cfg(not(windows))]
    {
        Arc::new(MemorySecretStore::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_store_set_get_overwrite_delete() {
        let store = MemorySecretStore::new();
        assert_eq!(store.get("cloud_http_api_key").unwrap(), None);

        store.set("cloud_http_api_key", "gsk_123").unwrap();
        assert_eq!(
            store.get("cloud_http_api_key").unwrap().as_deref(),
            Some("gsk_123")
        );

        // Overwrite replaces the value.
        store.set("cloud_http_api_key", "gsk_456").unwrap();
        assert_eq!(
            store.get("cloud_http_api_key").unwrap().as_deref(),
            Some("gsk_456")
        );

        // Keys are independent.
        store.set("other", "value").unwrap();
        assert_eq!(store.get("other").unwrap().as_deref(), Some("value"));

        store.delete("cloud_http_api_key").unwrap();
        assert_eq!(store.get("cloud_http_api_key").unwrap(), None);
        assert_eq!(store.get("other").unwrap().as_deref(), Some("value"));
    }

    #[test]
    fn memory_store_missing_key_and_idempotent_delete() {
        let store = MemorySecretStore::default();
        assert_eq!(store.get("never-set").unwrap(), None);
        store.delete("never-set").unwrap();
        assert_eq!(store.get("never-set").unwrap(), None);

        // Empty values are allowed and distinct from missing entries.
        store.set("empty", "").unwrap();
        assert_eq!(store.get("empty").unwrap().as_deref(), Some(""));
        store.delete("empty").unwrap();
        assert_eq!(store.get("empty").unwrap(), None);
    }

    #[test]
    fn memory_store_rejects_empty_keys() {
        let store = MemorySecretStore::new();
        for bad in ["", "   ", "\t\n"] {
            assert!(matches!(store.set(bad, "secret"), Err(SettingsError::Secret(_))));
            assert!(matches!(store.get(bad), Err(SettingsError::Secret(_))));
            assert!(matches!(store.delete(bad), Err(SettingsError::Secret(_))));
        }
    }

    #[test]
    fn memory_store_debug_redacts_keys_and_values() {
        let store = MemorySecretStore::new();
        store.set("my-secret-key", "super-secret-value").unwrap();
        let debug = format!("{store:?}");
        assert!(debug.contains("MemorySecretStore"));
        assert!(!debug.contains("my-secret-key"));
        assert!(!debug.contains("super-secret-value"));
    }

    #[test]
    fn secret_store_is_object_safe_send_sync_and_shareable() {
        fn assert_send_sync<T: Send + Sync + ?Sized>() {}
        assert_send_sync::<dyn SecretStore>();
        assert_send_sync::<MemorySecretStore>();
        assert_send_sync::<SystemSecretStore>();

        let store: Arc<dyn SecretStore> = Arc::new(MemorySecretStore::new());
        let clone = Arc::clone(&store);
        store.set("k", "v").unwrap();
        assert_eq!(clone.get("k").unwrap().as_deref(), Some("v"));
        clone.delete("k").unwrap();
        assert_eq!(store.get("k").unwrap(), None);
    }

    #[test]
    fn secret_store_factory_returns_shared_trait_object() {
        // Constructing the system store does not touch Credential Manager;
        // real I/O is only exercised by the ignored live test below.
        let store = secret_store();
        let clone = Arc::clone(&store);
        assert!(Arc::strong_count(&store) >= 2);
        drop(clone);

        #[cfg(not(windows))]
        {
            store.set("factory-key", "factory-value").unwrap();
            assert_eq!(
                store.get("factory-key").unwrap().as_deref(),
                Some("factory-value")
            );
            store.delete("factory-key").unwrap();
        }
    }

    #[test]
    fn system_secret_store_new_is_constructible() {
        let _ = SystemSecretStore::new();
        let _ = SystemSecretStore::default();
        // Empty keys are rejected before touching any platform store.
        let store = SystemSecretStore::new();
        #[cfg(windows)]
        assert!(matches!(store.set("  ", "x"), Err(SettingsError::Secret(_))));

        #[cfg(not(windows))]
        {
            assert!(matches!(store.set("key", "x"), Err(SettingsError::Secret(_))));
            assert!(matches!(store.get("key"), Err(SettingsError::Secret(_))));
            assert!(matches!(store.delete("key"), Err(SettingsError::Secret(_))));
        }
    }

    #[test]
    #[ignore = "touches the real Windows Credential Manager; run explicitly with --ignored"]
    fn live_system_secret_store_roundtrip() {
        #[cfg(not(windows))]
        {
            let store = SystemSecretStore::new();
            assert!(matches!(store.get("probe"), Err(SettingsError::Secret(_))));
        }

        #[cfg(windows)]
        {
            let store = SystemSecretStore::new();
            let key = format!("pilot-settings-live-test-{}", std::process::id());
            store.set(&key, "pilot-live-secret").unwrap();
            assert_eq!(store.get(&key).unwrap().as_deref(), Some("pilot-live-secret"));
            store.delete(&key).unwrap();
            assert_eq!(store.get(&key).unwrap(), None);
            // Deleting a missing entry is idempotent.
            store.delete(&key).unwrap();
        }
    }
}
