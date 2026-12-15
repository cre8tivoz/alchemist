//! API key storage.
//!
//! Keys live in the operating system credential store: macOS Keychain, Windows
//! Credential Manager, or Secret Service on Linux. When that store is
//! unavailable, keys fall back to an owner-only file at
//! `~/.alchemist/secrets.json`. A legacy key in that file is moved into the
//! system keychain on its first read or save. A newer fallback key saved while
//! the keychain was unavailable replaces the older keychain value on the next
//! read.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use keyring::Entry;

use crate::paths::user_home;

const KEYCHAIN_SERVICE: &str = "alchemist";

fn secrets_path() -> PathBuf {
    user_home().join(".alchemist").join("secrets.json")
}

fn load_secrets(path: &Path) -> Result<HashMap<String, String>, String> {
    let content = match fs::read_to_string(path) {
        Ok(content) => content,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(HashMap::new()),
        Err(error) => return Err(format!("Failed to read legacy secrets file: {}", error)),
    };
    serde_json::from_str(&content)
        .map_err(|e| format!("Failed to parse legacy secrets file: {}", e))
}

fn write_temp_secrets(path: &Path, content: &[u8]) -> Result<(), String> {
    use std::io::Write;

    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }

    let mut file = options
        .open(path)
        .map_err(|e| format!("Failed to create temporary secrets file: {}", e))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("Failed to restrict temporary secrets file: {}", e))?;
    }

    file.write_all(content)
        .map_err(|e| format!("Failed to write secrets: {}", e))?;
    file.sync_all()
        .map_err(|e| format!("Failed to flush secrets: {}", e))?;
    Ok(())
}

fn save_secrets(path: &Path, secrets: &HashMap<String, String>) -> Result<(), String> {
    let dir = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(dir).map_err(|e| format!("Failed to create data dir: {}", e))?;

    let content = serde_json::to_string_pretty(secrets)
        .map_err(|e| format!("Failed to serialize secrets: {}", e))?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("secrets.json");
    let temp_path = dir.join(format!(
        ".{}.{}.tmp",
        file_name,
        uuid::Uuid::new_v4().simple()
    ));

    let result = write_temp_secrets(&temp_path, content.as_bytes()).and_then(|()| {
        fs::rename(&temp_path, path).map_err(|e| format!("Failed to replace secrets file: {}", e))
    });
    if let Err(error) = result {
        let _ = fs::remove_file(&temp_path);
        return Err(error);
    }
    Ok(())
}

static STORE_LOCK: Mutex<()> = Mutex::new(());

fn lock_store() -> MutexGuard<'static, ()> {
    STORE_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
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
        let _guard = lock_store();
        self.store_locked(account, password)
    }

    fn get(&self, account: &str) -> Result<String, String> {
        let _guard = lock_store();
        self.lookup_locked(account)?
            .ok_or_else(|| format!("No key stored for '{}'", account))
    }

    fn get_optional(&self, account: &str) -> Result<Option<String>, String> {
        let _guard = lock_store();
        self.lookup_locked(account)
    }

    fn delete(&self, account: &str) -> Result<(), String> {
        let _guard = lock_store();
        self.delete_locked(account)
    }

    fn store_locked(&self, account: &str, password: &str) -> Result<(), String> {
        let clean_password = password.trim();
        if clean_password.is_empty() {
            return self.delete_locked(account);
        }

        match self.keychain.set_password(account, clean_password) {
            Ok(()) => {
                // The keychain has the new value. Remove an old plaintext copy
                // if one exists, and report a failure to do so.
                self.remove_fallback_entry(account)
            }
            Err(KeychainError::Unavailable) => self.save_fallback_entry(account, clean_password),
            Err(KeychainError::Failed(error)) => Err(format!(
                "Failed to save API key in the system keychain: {}",
                error
            )),
        }
    }

    fn lookup_locked(&self, account: &str) -> Result<Option<String>, String> {
        match self.keychain.get_password(account) {
            Ok(Some(password)) => {
                let trimmed = password.trim();
                if !trimmed.is_empty() {
                    return self.reconcile_fallback_entry(account, trimmed).map(Some);
                }
            }
            Ok(None) => {}
            Err(KeychainError::Unavailable) => return self.get_fallback_optional(account),
            Err(KeychainError::Failed(error)) => {
                return Err(format!(
                    "Failed to read API key from the system keychain: {}",
                    error
                ))
            }
        }

        // The keychain is available but has no key. Check for a legacy key and
        // move it into the keychain before returning it.
        let Some(legacy) = self.get_fallback_optional(account)? else {
            return Ok(None);
        };
        match self.keychain.set_password(account, &legacy) {
            Ok(()) => {
                self.remove_fallback_entry(account)?;
            }
            Err(KeychainError::Unavailable) | Err(KeychainError::Failed(_)) => {
                // Keep the legacy file entry when the keychain cannot take it.
            }
        }
        Ok(Some(legacy))
    }

    fn delete_locked(&self, account: &str) -> Result<(), String> {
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
        let mut secrets = load_secrets(&self.fallback_path)?;
        secrets.insert(account.to_string(), password.to_string());
        save_secrets(&self.fallback_path, &secrets)
    }

    fn get_fallback_optional(&self, account: &str) -> Result<Option<String>, String> {
        let secrets = load_secrets(&self.fallback_path)?;
        Ok(secrets
            .get(account)
            .map(|key| key.trim())
            .filter(|key| !key.is_empty())
            .map(str::to_string))
    }

    fn reconcile_fallback_entry(
        &self,
        account: &str,
        keychain_key: &str,
    ) -> Result<String, String> {
        let mut secrets = load_secrets(&self.fallback_path)?;
        let Some(fallback_key) = secrets.get(account) else {
            return Ok(keychain_key.to_string());
        };
        let fallback_key = fallback_key.trim().to_string();
        if fallback_key.is_empty() || fallback_key == keychain_key {
            secrets.remove(account);
            self.write_remaining_secrets(secrets)?;
            return Ok(keychain_key.to_string());
        }

        // The fallback value differs from the keychain value. It was saved
        // while the keychain was unavailable, so it is newer. Promote it to
        // the keychain, and remove the fallback copy only after that succeeds.
        match self.keychain.set_password(account, &fallback_key) {
            Ok(()) => {
                secrets.remove(account);
                self.write_remaining_secrets(secrets)?;
            }
            Err(KeychainError::Unavailable) | Err(KeychainError::Failed(_)) => {
                // Keep the newer fallback copy so a later read can retry.
            }
        }
        Ok(fallback_key)
    }

    fn remove_fallback_entry(&self, account: &str) -> Result<(), String> {
        let mut secrets = load_secrets(&self.fallback_path)?;
        if secrets.remove(account).is_none() {
            return Ok(());
        }
        self.write_remaining_secrets(secrets)
    }

    fn write_remaining_secrets(&self, secrets: HashMap<String, String>) -> Result<(), String> {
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
    SecretStore::new(SystemKeychain, secrets_path()).store(account, password)
}

/// Retrieve an API key.
/// Uses the system keychain. Reads the private fallback file only when the
/// keychain is unavailable or lacks the key. A legacy fallback key is moved
/// into the keychain when possible, and a newer fallback key replaces an older
/// keychain value.
pub fn get_key(account: &str) -> Result<String, String> {
    SecretStore::new(SystemKeychain, secrets_path()).get(account)
}

/// Retrieve an API key if one is stored.
/// Returns `Ok(None)` when no key is stored, and an error when the store cannot
/// be read. Use this when a missing key and a read failure need different
/// behavior, such as the Custom provider transport check.
pub fn get_key_optional(account: &str) -> Result<Option<String>, String> {
    SecretStore::new(SystemKeychain, secrets_path()).get_optional(account)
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

        fn set_available(&self, available: bool) {
            self.0.borrow_mut().available = available;
        }

        fn fail_set(&self) {
            self.0.borrow_mut().fail_set = true;
        }

        fn clear_fail_set(&self) {
            self.0.borrow_mut().fail_set = false;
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
        let remaining = load_secrets(&dir.secrets_path()).expect("load legacy secrets");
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
            keychain.get_stored("test_account").as_deref(),
            Some("sk_live_123456789")
        );
        assert_eq!(
            store.get("test_account").expect("retrieve key"),
            "sk_live_123456789"
        );

        store
            .store("test_account", "   \n\t  ")
            .expect("blank key deletes");
        assert!(keychain.get_stored("test_account").is_none());
        assert!(store.get("test_account").is_err());
        assert!(!dir.secrets_path().exists());
    }

    #[test]
    fn blank_key_deletes_fallback_when_keychain_unavailable() {
        let dir = TempDir::new();
        let keychain = FakeKeychain::new(false);
        let store = store_for(&keychain, &dir);

        store
            .store("test_account", "sk-test")
            .expect("store fallback key");
        assert!(dir.secrets_path().exists());

        store
            .store("test_account", "   \n\t  ")
            .expect("blank key deletes fallback key");
        assert!(!dir.secrets_path().exists());
        assert!(store.get("test_account").is_err());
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
        let remaining = load_secrets(&dir.secrets_path()).expect("load legacy secrets");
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
    fn optional_lookup_distinguishes_missing_key_from_read_failure() {
        let dir = TempDir::new();
        let keychain = FakeKeychain::new(true);
        let store = store_for(&keychain, &dir);

        assert_eq!(
            store.get_optional("test_account").expect("optional lookup"),
            None
        );
        assert!(store.get("test_account").is_err());

        keychain.fail_get();
        let error = store.get_optional("test_account").unwrap_err();
        assert!(error.contains("system keychain"));
    }

    #[test]
    fn reconciles_newer_fallback_key_saved_while_keychain_was_unavailable() {
        let dir = TempDir::new();
        let keychain = FakeKeychain::new(true);
        keychain.insert("test_account", "older-key");
        let store = store_for(&keychain, &dir);

        keychain.set_available(false);
        store
            .store("test_account", "newer-key")
            .expect("save fallback key");
        assert_eq!(
            keychain.get_stored("test_account").as_deref(),
            Some("older-key")
        );
        assert_eq!(
            store.get("test_account").expect("read fallback key"),
            "newer-key"
        );

        keychain.set_available(true);
        assert_eq!(
            store.get("test_account").expect("reconciled get"),
            "newer-key"
        );
        assert_eq!(
            keychain.get_stored("test_account").as_deref(),
            Some("newer-key")
        );
        assert!(!dir.secrets_path().exists());
    }

    #[test]
    fn reconciliation_write_failure_keeps_fallback_for_retry() {
        let dir = TempDir::new();
        let keychain = FakeKeychain::new(true);
        keychain.insert("test_account", "older-key");
        keychain.fail_set();
        let fallback = HashMap::from([
            ("test_account".to_string(), "newer-key".to_string()),
            ("other_account".to_string(), "keep".to_string()),
        ]);
        save_secrets(&dir.secrets_path(), &fallback).expect("write fallback secrets");
        let store = store_for(&keychain, &dir);

        assert_eq!(
            store.get_optional("test_account").expect("optional get"),
            Some("newer-key".to_string())
        );
        assert_eq!(
            keychain.get_stored("test_account").as_deref(),
            Some("older-key")
        );
        let remaining = load_secrets(&dir.secrets_path()).expect("load fallback secrets");
        assert_eq!(
            remaining.get("test_account").map(String::as_str),
            Some("newer-key")
        );
        assert_eq!(
            remaining.get("other_account").map(String::as_str),
            Some("keep")
        );

        keychain.clear_fail_set();
        assert_eq!(
            store.get("test_account").expect("reconciled retry"),
            "newer-key"
        );
        assert_eq!(
            keychain.get_stored("test_account").as_deref(),
            Some("newer-key")
        );
        let remaining = load_secrets(&dir.secrets_path()).expect("load fallback secrets");
        assert!(!remaining.contains_key("test_account"));
        assert_eq!(
            remaining.get("other_account").map(String::as_str),
            Some("keep")
        );
    }

    #[test]
    fn removes_matching_fallback_copy_when_keychain_has_key() {
        let dir = TempDir::new();
        let keychain = FakeKeychain::new(true);
        keychain.insert("test_account", "same-key");
        let legacy = HashMap::from([
            ("test_account".to_string(), "same-key".to_string()),
            ("other_account".to_string(), "keep".to_string()),
        ]);
        save_secrets(&dir.secrets_path(), &legacy).expect("write legacy keys");
        let store = store_for(&keychain, &dir);

        assert_eq!(store.get("test_account").expect("get"), "same-key");
        let remaining = load_secrets(&dir.secrets_path()).expect("load legacy secrets");
        assert!(!remaining.contains_key("test_account"));
        assert_eq!(
            remaining.get("other_account").map(String::as_str),
            Some("keep")
        );
    }

    #[test]
    fn reports_unreadable_fallback_file_instead_of_faking_cleanup() {
        let dir = TempDir::new();
        let keychain = FakeKeychain::new(true);
        fs::write(dir.secrets_path(), "{ not valid json").expect("write broken legacy file");
        let store = store_for(&keychain, &dir);

        let error = store.store("test_account", "new-key").unwrap_err();
        assert!(error.contains("parse legacy secrets"));
        assert_eq!(
            keychain.get_stored("test_account").as_deref(),
            Some("new-key")
        );
        assert_eq!(
            fs::read_to_string(dir.secrets_path()).expect("read broken legacy file"),
            "{ not valid json"
        );
    }

    #[test]
    fn atomic_replace_failure_keeps_target_and_removes_temp_file() {
        let dir = TempDir::new();
        let target = dir.secrets_path();
        fs::create_dir(&target).expect("create directory at target path");

        let result = save_secrets(
            &target,
            &HashMap::from([("a".to_string(), "b".to_string())]),
        );
        assert!(result.is_err());
        assert!(target.is_dir());
        let names: Vec<String> = fs::read_dir(&dir.0)
            .expect("read temp dir")
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        assert!(
            !names.iter().any(|name| name.ends_with(".tmp")),
            "temp files: {:?}",
            names
        );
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
        let remaining = load_secrets(&dir.secrets_path()).expect("load legacy secrets");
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
