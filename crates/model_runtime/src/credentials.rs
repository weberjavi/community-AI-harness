use crate::ModelRuntimeError;
use keyring_core::{Entry, Error as KeyringError};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

const SERVICE_NAME: &str = "dev.safeharness.community-ai-harness";

pub trait ApiKeyStore: Send + Sync {
    fn save_api_key(&self, provider_id: &str, api_key: &str) -> Result<(), ModelRuntimeError>;
    fn get_api_key(&self, provider_id: &str) -> Result<Option<String>, ModelRuntimeError>;
    fn delete_api_key(&self, provider_id: &str) -> Result<(), ModelRuntimeError>;
}

#[derive(Clone, Debug, Default)]
pub struct InMemoryApiKeyStore {
    keys: Arc<Mutex<HashMap<String, String>>>,
}

impl InMemoryApiKeyStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl ApiKeyStore for InMemoryApiKeyStore {
    fn save_api_key(&self, provider_id: &str, api_key: &str) -> Result<(), ModelRuntimeError> {
        self.keys
            .lock()
            .expect("in-memory API key store lock poisoned")
            .insert(provider_id.to_owned(), api_key.to_owned());
        Ok(())
    }

    fn get_api_key(&self, provider_id: &str) -> Result<Option<String>, ModelRuntimeError> {
        Ok(self
            .keys
            .lock()
            .expect("in-memory API key store lock poisoned")
            .get(provider_id)
            .cloned())
    }

    fn delete_api_key(&self, provider_id: &str) -> Result<(), ModelRuntimeError> {
        self.keys
            .lock()
            .expect("in-memory API key store lock poisoned")
            .remove(provider_id);
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub struct KeychainApiKeyStore;

impl KeychainApiKeyStore {
    pub fn new() -> Result<Self, ModelRuntimeError> {
        keyring::use_native_store(false)
            .map_err(|error| ModelRuntimeError::CredentialStore(error.to_string()))?;
        Ok(Self)
    }

    fn entry(provider_id: &str) -> Result<Entry, ModelRuntimeError> {
        Entry::new(SERVICE_NAME, provider_id)
            .map_err(|error| ModelRuntimeError::CredentialStore(error.to_string()))
    }
}

impl ApiKeyStore for KeychainApiKeyStore {
    fn save_api_key(&self, provider_id: &str, api_key: &str) -> Result<(), ModelRuntimeError> {
        Self::entry(provider_id)?
            .set_password(api_key)
            .map_err(|error| ModelRuntimeError::CredentialStore(error.to_string()))
    }

    fn get_api_key(&self, provider_id: &str) -> Result<Option<String>, ModelRuntimeError> {
        match Self::entry(provider_id)?.get_password() {
            Ok(api_key) => Ok(Some(api_key)),
            Err(KeyringError::NoEntry) => Ok(None),
            Err(error) => Err(ModelRuntimeError::CredentialStore(error.to_string())),
        }
    }

    fn delete_api_key(&self, provider_id: &str) -> Result<(), ModelRuntimeError> {
        match Self::entry(provider_id)?.delete_credential() {
            Ok(()) | Err(KeyringError::NoEntry) => Ok(()),
            Err(error) => Err(ModelRuntimeError::CredentialStore(error.to_string())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_memory_api_key_store_round_trips_without_sqlite() {
        let store = InMemoryApiKeyStore::new();

        assert_eq!(
            store.get_api_key("provider").expect("lookup succeeds"),
            None
        );
        store
            .save_api_key("provider", "sk-test")
            .expect("key saves");
        assert_eq!(
            store.get_api_key("provider").expect("lookup succeeds"),
            Some("sk-test".to_owned())
        );
        store.delete_api_key("provider").expect("key deletes");
        assert_eq!(
            store.get_api_key("provider").expect("lookup succeeds"),
            None
        );
    }
}
