//! API key storage.
//!
//! Keys live in the operating system credential store: macOS Keychain, Windows
//! Credential Manager, or Secret Service on Linux. When that store is
//! unavailable, keys fall back to an owner-only file at
//! `~/.alchemist/secrets.json`. A legacy key in that file is moved into the
//! system keychain on its first read or save.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use keyring::Entry;

use crate::paths::user_home;

const KEYCHAIN_SERVICE: &str = "alchemist";

fn secrets_path() -> PathBuf {
    user_home().join(".alchemist").join("secrets.json")
}

fn load_secrets(path: &Path) -> HashMap<String, String> {
    if !path.exists() {
        return HashMap::new();
    }
    let content = fs::read_to_string(path).unwrap_or_default();
    serde_json::from_str(&content).unwrap_or_default()
}

fn save_secrets(path: &Path, secrets: &HashMap<String, String>) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("Failed to create data dir: {}", e))?;
    }
    let content = serde_json::to_string_pretty(secrets)
        .map_err(|e| format!("Failed to serialize secrets: {}", e))?;

    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }

    let mut file = options
        .open(path)
        .map_err(|e| format!("Failed to open secrets file: {}", e))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }

    use std::io::Write;
    file.write_all(content.as_bytes())
        .map_err(|e| format!("Failed to save secrets: {}", e))?;
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
enum KeychainError {
    Unavailable,
    Failed(String),
}

trait Keychain {
    fn set_password(&self, account: &str, password: &str) -> Result<(), KeychainError>;
    fn get_password(&self, account: &str) -> Result<Option<String>, KeychainError>;
    fn delete_password(&self, account: &str) -> Result<(), KeychainError>;
}

struct SystemKeychain;

fn map_keyring_error(error: keyring::Error) -> KeychainError {
    match error {
        keyring::Error::NoDefaultStore => KeychainError::Unavailable,
        keyring::Error::Invalid(param, _) if param == "platform" => KeychainError::Unavailable,
        other => KeychainError::Failed(other.to_string()),
    }
}

impl Keychain for SystemKeychain {
    fn set_password(&self, account: &str, password: &str) -> Result<(), KeychainError> {
        let entry = Entry::new(KEYCHAIN_SERVICE, account).map_err(map_keyring_error)?;
        entry.set_password(password).map_err(map_keyring_error)
    }

    fn get_password(&self, account: &str) -> Result<Option<String>, KeychainError> {
        let entry = Entry::new(KEYCHAIN_SERVICE, account).map_err(map_keyring_error)?;
        match entry.get_password() {
            Ok(password) => Ok(Some(password)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(map_keyring_error(error)),
        }
    }

    fn delete_password(&self, account: &str) -> Result<(), KeychainError> {
        let entry = Entry::new(KEYCHAIN_SERVICE, account).map_err(map_keyring_error)?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(map_keyring_error(error)),
        }
    }
}

struct SecretStore<K: Keychain> {
    keychain: K,
    fallback_path: PathBuf,
}

impl<K: Keychain> SecretStore<K> {
    fn new(keychain: K, fallback_path: PathBuf) -> Self {
        Self {
            keychain,
            fallback_path,
        }
    }

    fn store(&self, account: &str, password: &str) -> Result<(), String> {
        match self.keychain.set_password(account, password) {
            Ok(()) => {
                // The keychain has the new value. Remove an old plaintext copy
                // if one exists, and report a failure to do so.
                self.remove_fallback_entry(account)
            }
            Err(KeychainError::Unavailable) => self.save_fallback_entry(account, password),
            Err(KeychainError::Failed(error)) => Err(format!(
                "Failed to save API key in the system keychain: {}",
                error
            )),
        }
    }

    fn get(&self, account: &str) -> Result<String, String> {
        match self.keychain.get_password(account) {
            Ok(Some(password)) => {
                let trimmed = password.trim();
                if !trimmed.is_empty() {
                    // Best effort: do not fail a read because an old plaintext
                    // copy could not be cleaned up.
                    let _ = self.remove_fallback_entry(account);
                    return Ok(trimmed.to_string());
                }
            }
            Ok(None) => {}
            Err(KeychainError::Unavailable) => return self.get_fallback_entry(account),
            Err(KeychainError::Failed(error)) => {
                return Err(format!(
                    "Failed to read API key from the system keychain: {}",
                    error
                ))
            }
        }

        // The keychain is available but has no key. Check for a legacy key and
        // move it into the keychain before returning it.
        let legacy = self.get_fallback_entry(account)?;
        match self.keychain.set_password(account, &legacy) {
            Ok(()) => {
                let _ = self.remove_fallback_entry(account);
            }
            Err(KeychainError::Unavailable) | Err(KeychainError::Failed(_)) => {
                // Keep the legacy file entry when the keychain cannot take it.
            }
        }
        Ok(legacy)
    }

    fn delete(&self, account: &str) -> Result<(), String> {
        let keychain_result = match self.keychain.delete_password(account) {
            Ok(()) | Err(KeychainError::Unavailable) => Ok(()),
            Err(KeychainError::Failed(error)) => Err(format!(
                "Failed to delete API key from the system keychain: {}",
                error
            )),
        };
        // Always remove a legacy copy so a deleted key cannot come back later.
        let fallback_result = self.remove_fallback_entry(account);
        keychain_result.and(fallback_result)
    }

    fn save_fallback_entry(&self, account: &str, password: &str) -> Result<(), String> {
        let mut secrets = load_secrets(&self.fallback_path);
        secrets.insert(account.to_string(), password.to_string());
        save_secrets(&self.fallback_path, &secrets)
    }

    fn get_fallback_entry(&self, account: &str) -> Result<String, String> {
        let secrets = load_secrets(&self.fallback_path);
        secrets
            .get(account)
            .map(|key| key.trim())
            .filter(|key| !key.is_empty())
            .map(|key| key.to_string())
            .ok_or_else(|| format!("No key stored for '{}'", account))
    }

    fn remove_fallback_entry(&self, account: &str) -> Result<(), String> {
        let mut secrets = load_secrets(&self.fallback_path);
        if secrets.remove(account).is_none() {
            return Ok(());
        }
        if secrets.is_empty() {
            match fs::remove_file(&self.fallback_path) {
                Ok(()) => Ok(()),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(error) => Err(format!("Failed to remove legacy secrets file: {}", error)),
            }
        } else {
            save_secrets(&self.fallback_path, &secrets)
        }
    }
}

/// Store an API key.
/// Uses the system keychain. Writes the private fallback file only when the
/// keychain is unavailable. Removes any old plaintext copy after a keychain save.
pub fn store_key(account: &str, password: &str) -> Result<(), String> {
    let clean_password = password.trim();
    if clean_password.is_empty() {
        return delete_key(account);
    }

    SecretStore::new(SystemKeychain, secrets_path()).store(account, clean_password)
}

/// Retrieve an API key.
/// Uses the system keychain. Reads the private fallback file only when the
/// keychain is unavailable or lacks the key. A legacy fallback key is moved
/// into the keychain when possible.
pub fn get_key(account: &str) -> Result<String, String> {
    SecretStore::new(SystemKeychain, secrets_path()).get(account)
}

/// Delete an API key from the keychain and any legacy fallback copy.
pub fn delete_key(account: &str) -> Result<(), String> {
    SecretStore::new(SystemKeychain, secrets_path()).delete(account)
}

/// Check if a key exists (keychain or fallback).
pub fn has_key(account: &str) -> bool {
    get_key(account).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "alchemist-secret-store-test-{}",
                uuid::Uuid::new_v4().simple()
            ));
            fs::create_dir_all(&path).expect("create temp dir");
            Self(path)
        }

        fn secrets_path(&self) -> PathBuf {
            self.0.join("secrets.json")
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    struct FakeState {
        available: bool,
        entries: HashMap<String, String>,
        fail_set: bool,
        fail_get: bool,
        fail_delete: bool,
    }

    #[derive(Clone)]
    struct FakeKeychain(Rc<RefCell<FakeState>>);

    impl FakeKeychain {
        fn new(available: bool) -> Self {
            Self(Rc::new(RefCell::new(FakeState {
                available,
                entries: HashMap::new(),
                fail_set: false,
                fail_get: false,
                fail_delete: false,
            })))
        }

        fn fail_set(&self) {
            self.0.borrow_mut().fail_set = true;
        }

        fn fail_get(&self) {
            self.0.borrow_mut().fail_get = true;
        }

        fn insert(&self, account: &str, password: &str) {
            self.0
                .borrow_mut()
                .entries
                .insert(account.to_string(), password.to_string());
        }

        fn get_stored(&self, account: &str) -> Option<String> {
            self.0.borrow().entries.get(account).cloned()
        }
    }

    impl Keychain for FakeKeychain {
        fn set_password(&self, account: &str, password: &str) -> Result<(), KeychainError> {
            let mut state = self.0.borrow_mut();
            if !state.available {
                return Err(KeychainError::Unavailable);
            }
            if state.fail_set {
                return Err(KeychainError::Failed("set failed".to_string()));
            }
            state
                .entries
                .insert(account.to_string(), password.to_string());
            Ok(())
        }

        fn get_password(&self, account: &str) -> Result<Option<String>, KeychainError> {
            let state = self.0.borrow();
            if !state.available {
                return Err(KeychainError::Unavailable);
            }
            if state.fail_get {
                return Err(KeychainError::Failed("get failed".to_string()));
            }
            Ok(state.entries.get(account).cloned())
        }

        fn delete_password(&self, account: &str) -> Result<(), KeychainError> {
            let mut state = self.0.borrow_mut();
            if !state.available {
                return Err(KeychainError::Unavailable);
            }
            if state.fail_delete {
                return Err(KeychainError::Failed("delete failed".to_string()));
            }
            state.entries.remove(account);
            Ok(())
        }
    }

    fn store_for(keychain: &FakeKeychain, dir: &TempDir) -> SecretStore<FakeKeychain> {
        SecretStore::new(keychain.clone(), dir.secrets_path())
    }

    #[test]
    fn stores_key_in_keychain_without_plaintext_file() {
        let dir = TempDir::new();
        let keychain = FakeKeychain::new(true);
        let store = store_for(&keychain, &dir);

        store.store("openai_api_key", "sk-test").expect("store");
        assert_eq!(
            keychain.get_stored("openai_api_key").as_deref(),
            Some("sk-test")
        );
        assert!(!dir.secrets_path().exists());
        assert_eq!(store.get("openai_api_key").expect("get"), "sk-test");
        assert!(!dir.secrets_path().exists());

        store.delete("openai_api_key").expect("delete");
        assert!(keychain.get_stored("openai_api_key").is_none());
        assert!(store.get("openai_api_key").is_err());
    }

    #[test]
    fn writes_fallback_only_when_keychain_unavailable() {
        let dir = TempDir::new();
        let keychain = FakeKeychain::new(false);
        let store = store_for(&keychain, &dir);

        store.store("openai_api_key", "sk-test").expect("store");
        assert!(keychain.get_stored("openai_api_key").is_none());
        assert!(dir.secrets_path().exists());
        assert_eq!(store.get("openai_api_key").expect("get"), "sk-test");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let metadata = fs::metadata(dir.secrets_path()).expect("secrets file exists");
            assert_eq!(metadata.permissions().mode() & 0o777, 0o600);
        }

        store.delete("openai_api_key").expect("delete");
        assert!(!dir.secrets_path().exists());
        assert!(store.get("openai_api_key").is_err());
    }

    #[test]
    fn keychain_write_failure_does_not_write_plaintext() {
        let dir = TempDir::new();
        let keychain = FakeKeychain::new(true);
        keychain.fail_set();
        let store = store_for(&keychain, &dir);

        let error = store.store("openai_api_key", "sk-test").unwrap_err();
        assert!(error.contains("system keychain"));
        assert!(!dir.secrets_path().exists());
        assert!(keychain.get_stored("openai_api_key").is_none());
    }

    #[test]
    fn store_failure_keeps_legacy_copy_and_does_not_write_new_plaintext() {
        let dir = TempDir::new();
        let keychain = FakeKeychain::new(true);
        keychain.fail_set();
        let legacy = HashMap::from([("test_account".to_string(), "old".to_string())]);
        save_secrets(&dir.secrets_path(), &legacy).expect("write legacy secrets");
        let store = store_for(&keychain, &dir);

        let error = store.store("test_account", "new").unwrap_err();
        assert!(error.contains("system keychain"));
        assert!(keychain.get_stored("test_account").is_none());
        let remaining = load_secrets(&dir.secrets_path());
        assert_eq!(
            remaining.get("test_account").map(String::as_str),
            Some("old")
        );
    }

    #[test]
    fn trims_keys_and_blank_key_deletes() {
        let dir = TempDir::new();
        let keychain = FakeKeychain::new(true);
        let store = store_for(&keychain, &dir);

        store
            .store("test_account", "\n  sk_live_123456789  \r\n")
            .expect("store trimmed key");
        assert_eq!(
            store.get("test_account").expect("retrieve key"),
            "sk_live_123456789"
        );

        store
            .store("test_account", "   \n\t  ")
            .expect("blank key deletes");
        assert!(store.get("test_account").is_err());
        assert!(!dir.secrets_path().exists());
    }

    #[test]
    fn migrates_legacy_key_on_read_and_removes_empty_file() {
        let dir = TempDir::new();
        let keychain = FakeKeychain::new(true);
        let legacy = HashMap::from([("openai_api_key".to_string(), "sk-legacy".to_string())]);
        save_secrets(&dir.secrets_path(), &legacy).expect("write legacy secrets");
        let store = store_for(&keychain, &dir);

        assert_eq!(store.get("openai_api_key").expect("get"), "sk-legacy");
        assert_eq!(
            keychain.get_stored("openai_api_key").as_deref(),
            Some("sk-legacy")
        );
        assert!(!dir.secrets_path().exists());
    }

    #[test]
    fn keeps_legacy_key_when_keychain_migration_write_fails() {
        let dir = TempDir::new();
        let keychain = FakeKeychain::new(true);
        keychain.fail_set();
        let legacy = HashMap::from([("test_account".to_string(), "legacy".to_string())]);
        save_secrets(&dir.secrets_path(), &legacy).expect("write legacy secrets");
        let store = store_for(&keychain, &dir);

        assert_eq!(store.get("test_account").expect("get"), "legacy");
        assert!(keychain.get_stored("test_account").is_none());
        let remaining = load_secrets(&dir.secrets_path());
        assert_eq!(
            remaining.get("test_account").map(String::as_str),
            Some("legacy")
        );
    }

    #[test]
    fn keychain_read_failure_does_not_fall_back_to_file() {
        let dir = TempDir::new();
        let keychain = FakeKeychain::new(true);
        keychain.fail_get();
        let legacy = HashMap::from([("test_account".to_string(), "legacy".to_string())]);
        save_secrets(&dir.secrets_path(), &legacy).expect("write legacy secrets");
        let store = store_for(&keychain, &dir);

        let error = store.get("test_account").unwrap_err();
        assert!(error.contains("system keychain"));
        assert!(dir.secrets_path().exists());
    }

    #[test]
    fn store_replaces_legacy_entry_and_keeps_other_accounts() {
        let dir = TempDir::new();
        let keychain = FakeKeychain::new(true);
        let legacy = HashMap::from([
            ("test_account".to_string(), "old".to_string()),
            ("other_account".to_string(), "keep".to_string()),
        ]);
        save_secrets(&dir.secrets_path(), &legacy).expect("write legacy secrets");
        let store = store_for(&keychain, &dir);

        store.store("test_account", "new").expect("store");
        assert_eq!(keychain.get_stored("test_account").as_deref(), Some("new"));
        let remaining = load_secrets(&dir.secrets_path());
        assert!(!remaining.contains_key("test_account"));
        assert_eq!(
            remaining.get("other_account").map(String::as_str),
            Some("keep")
        );
    }

    #[test]
    fn delete_removes_keychain_and_legacy_copy() {
        let dir = TempDir::new();
        let keychain = FakeKeychain::new(true);
        keychain.insert("test_account", "old");
        let legacy = HashMap::from([("test_account".to_string(), "old".to_string())]);
        save_secrets(&dir.secrets_path(), &legacy).expect("write legacy secrets");
        let store = store_for(&keychain, &dir);

        store.delete("test_account").expect("delete");
        assert!(keychain.get_stored("test_account").is_none());
        assert!(!dir.secrets_path().exists());
        assert!(store.get("test_account").is_err());
    }
}
