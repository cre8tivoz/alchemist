//! API key storage.
//!
//! Keys live in the operating system credential store: macOS Keychain, Windows
//! Credential Manager, or Secret Service on Linux. When that store is
//! unavailable, keys fall back to an owner-only file at
//! `~/.alchemist/secrets.json`. A legacy key in that file is moved into the
//! system keychain on its first read or save. A fallback key saved while the
//! keychain was unavailable is marked pending and replaces the older keychain
//! value on the next read once the keychain is available again. A stale
//! fallback copy from a partial save never replaces a newer keychain value.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use keyring::Entry;

use crate::paths::user_home;

const KEYCHAIN_SERVICE: &str = "alchemist";
const KEYCHAIN_METADATA_SERVICE: &str = "alchemist-metadata";
const FALLBACK_VERSION: u32 = 2;
// Pending metadata uses a reserved string entry so the fallback file stays a
// flat string map that older versions can still parse. The format marker keeps
// existing legacy accounts with a reserved-looking name from being mistaken
// for metadata.
const FALLBACK_METADATA_PREFIX: &str = "__alchemist_fallback_metadata_v1";
const FALLBACK_METADATA_KEY: &str = "__alchemist_fallback_metadata_v1__";
const FALLBACK_METADATA_FORMAT: &str = "alchemist-fallback-metadata";

fn is_reserved_metadata_account(account: &str) -> bool {
    account.starts_with(FALLBACK_METADATA_PREFIX)
}

#[derive(Default)]
struct FallbackData {
    entries: HashMap<String, String>,
    pending: HashMap<String, u64>,
    revision: u64,
}

type FallbackMetadata = (u64, HashMap<String, u64>);

fn fallback_parse_error(error: impl std::fmt::Display) -> String {
    format!("Failed to parse legacy secrets file: {}", error)
}

fn secrets_path() -> PathBuf {
    user_home().join(".alchemist").join("secrets.json")
}

fn parse_fallback_metadata(encoded: &str) -> Result<Option<FallbackMetadata>, String> {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(encoded) else {
        return Ok(None);
    };
    let Some(object) = value.as_object() else {
        return Ok(None);
    };
    if object.get("format").and_then(serde_json::Value::as_str) != Some(FALLBACK_METADATA_FORMAT) {
        return Ok(None);
    }
    let revision = match object.get("revision") {
        Some(value) => value
            .as_u64()
            .ok_or_else(|| fallback_parse_error("invalid fallback revision"))?,
        None => 0,
    };
    let pending: HashMap<String, u64> = match object.get("pending") {
        Some(value) => serde_json::from_value(value.clone()).map_err(fallback_parse_error)?,
        None => HashMap::new(),
    };
    Ok(Some((revision, pending)))
}

fn load_fallback(path: &Path) -> Result<FallbackData, String> {
    let content = match fs::read_to_string(path) {
        Ok(content) => content,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(FallbackData::default())
        }
        Err(error) => return Err(format!("Failed to read legacy secrets file: {}", error)),
    };
    let value: serde_json::Value = serde_json::from_str(&content).map_err(fallback_parse_error)?;
    let Some(object) = value.as_object() else {
        return Err(fallback_parse_error("expected a JSON object"));
    };
    let is_versioned = object.get("version").and_then(serde_json::Value::as_u64)
        == Some(u64::from(FALLBACK_VERSION))
        && object
            .get("entries")
            .is_some_and(serde_json::Value::is_object);
    if is_versioned {
        let entries_value = object
            .get("entries")
            .cloned()
            .unwrap_or(serde_json::Value::Null);
        let entries: HashMap<String, String> =
            serde_json::from_value(entries_value).map_err(fallback_parse_error)?;
        let pending: HashMap<String, u64> = match object.get("pending") {
            Some(value) => serde_json::from_value(value.clone()).map_err(fallback_parse_error)?,
            None => HashMap::new(),
        };
        let revision = object
            .get("revision")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0)
            .max(pending.values().copied().max().unwrap_or(0));
        let pending = pending
            .into_iter()
            .filter(|(account, _)| entries.contains_key(account))
            .collect();
        Ok(FallbackData {
            entries,
            pending,
            revision,
        })
    } else {
        let mut entries: HashMap<String, String> =
            serde_json::from_value(value).map_err(fallback_parse_error)?;
        let metadata_keys: Vec<String> = entries
            .keys()
            .filter(|key| key.starts_with(FALLBACK_METADATA_PREFIX))
            .cloned()
            .collect();
        let mut revision = 0u64;
        let mut pending: HashMap<String, u64> = HashMap::new();
        for key in metadata_keys {
            let Some(encoded) = entries.get(&key).cloned() else {
                continue;
            };
            let Some((key_revision, key_pending)) = parse_fallback_metadata(&encoded)? else {
                continue;
            };
            entries.remove(&key);
            revision = revision.max(key_revision);
            for (account, account_revision) in key_pending {
                pending
                    .entry(account)
                    .and_modify(|current: &mut u64| {
                        *current = (*current).max(account_revision);
                    })
                    .or_insert(account_revision);
            }
        }
        let pending: HashMap<String, u64> = pending
            .into_iter()
            .filter(|(account, _)| entries.contains_key(account))
            .collect();
        let revision = revision.max(pending.values().copied().max().unwrap_or(0));
        Ok(FallbackData {
            entries,
            pending,
            revision,
        })
    }
}

#[cfg(test)]
fn load_secrets(path: &Path) -> Result<HashMap<String, String>, String> {
    Ok(load_fallback(path)?.entries)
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

fn write_secrets_content(path: &Path, content: &str) -> Result<(), String> {
    let dir = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(dir).map_err(|e| format!("Failed to create data dir: {}", e))?;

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

fn save_secrets(path: &Path, secrets: &HashMap<String, String>) -> Result<(), String> {
    let content = serde_json::to_string_pretty(secrets)
        .map_err(|e| format!("Failed to serialize secrets: {}", e))?;
    write_secrets_content(path, &content)
}

fn save_fallback_data(path: &Path, fallback: &FallbackData) -> Result<(), String> {
    let mut entries = fallback.entries.clone();
    if !fallback.pending.is_empty() {
        let metadata = serde_json::json!({
            "format": FALLBACK_METADATA_FORMAT,
            "revision": fallback.revision,
            "pending": &fallback.pending,
        });
        let encoded = serde_json::to_string(&metadata)
            .map_err(|e| format!("Failed to serialize fallback metadata: {}", e))?;
        let mut metadata_key = FALLBACK_METADATA_KEY.to_string();
        let mut suffix = 1usize;
        while entries.contains_key(&metadata_key) {
            metadata_key = format!("{}_{}", FALLBACK_METADATA_KEY, suffix);
            suffix += 1;
        }
        entries.insert(metadata_key, encoded);
    }
    save_secrets(path, &entries)
}

fn load_revision(path: &Path) -> Result<u64, String> {
    let content = match fs::read_to_string(path) {
        Ok(content) => content,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(format!("Failed to read secrets revision file: {}", error)),
    };
    content
        .trim()
        .parse::<u64>()
        .map_err(|e| format!("Failed to parse secrets revision file: {}", e))
}

fn save_revision(path: &Path, revision: u64) -> Result<(), String> {
    write_secrets_content(path, &revision.to_string())
}

fn open_lock_file(path: &Path) -> std::io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.create(true).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        fs::create_dir_all(dir)?;
    }
    options.open(path)
}

struct ProcessLock(fs::File);

impl Drop for ProcessLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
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
    fn set_metadata(&self, account: &str, value: &str) -> Result<(), KeychainError>;
    fn get_metadata(&self, account: &str) -> Result<Option<String>, KeychainError>;
    fn delete_metadata(&self, account: &str) -> Result<(), KeychainError>;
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

    fn set_metadata(&self, account: &str, value: &str) -> Result<(), KeychainError> {
        let entry = Entry::new(KEYCHAIN_METADATA_SERVICE, account).map_err(map_keyring_error)?;
        entry.set_password(value).map_err(map_keyring_error)
    }

    fn get_metadata(&self, account: &str) -> Result<Option<String>, KeychainError> {
        let entry = Entry::new(KEYCHAIN_METADATA_SERVICE, account).map_err(map_keyring_error)?;
        match entry.get_password() {
            Ok(value) => Ok(Some(value)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(map_keyring_error(error)),
        }
    }

    fn delete_metadata(&self, account: &str) -> Result<(), KeychainError> {
        let entry = Entry::new(KEYCHAIN_METADATA_SERVICE, account).map_err(map_keyring_error)?;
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
        self.with_store_lock(|| self.store_locked(account, password))
    }

    fn get(&self, account: &str) -> Result<String, String> {
        self.with_store_lock(|| {
            self.lookup_locked(account)?
                .ok_or_else(|| format!("No key stored for '{}'", account))
        })
    }

    fn get_optional(&self, account: &str) -> Result<Option<String>, String> {
        self.with_store_lock(|| self.lookup_locked(account))
    }

    fn delete(&self, account: &str) -> Result<(), String> {
        self.with_store_lock(|| self.delete_locked(account))
    }

    fn with_store_lock<T>(
        &self,
        operation: impl FnOnce() -> Result<T, String>,
    ) -> Result<T, String> {
        let _local = lock_store();
        let _process = self.acquire_process_lock()?;
        operation()
    }

    fn acquire_process_lock(&self) -> Result<ProcessLock, String> {
        let file = open_lock_file(&self.lock_path())
            .map_err(|error| format!("Failed to lock secrets store: {}", error))?;
        file.lock()
            .map_err(|error| format!("Failed to lock secrets store: {}", error))?;
        Ok(ProcessLock(file))
    }

    fn lock_path(&self) -> PathBuf {
        let mut hash = 0xcbf29ce484222325u64;
        for byte in self.fallback_path.to_string_lossy().bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x100000001b3);
        }
        std::env::temp_dir().join(format!("alchemist-secrets-{:016x}.lock", hash))
    }

    fn store_locked(&self, account: &str, password: &str) -> Result<(), String> {
        if is_reserved_metadata_account(account) {
            return Err("Failed to save API key: reserved account name".to_string());
        }
        let clean_password = password.trim();
        if clean_password.is_empty() {
            return self.delete_locked(account);
        }

        match self.keychain.set_password(account, clean_password) {
            Ok(()) => {
                // The keychain has the new value. Remove an old plaintext copy
                // if one exists, and report a failure to do so.
                match self.remove_fallback_entry(account) {
                    Ok(()) => {
                        self.clear_keychain_revision(account);
                        Ok(())
                    }
                    Err(cleanup_error) => {
                        // A copy may remain with an older value. Record the
                        // current fallback revision so a later read keeps the
                        // keychain value instead of promoting the stale copy.
                        let marker_result = self
                            .current_fallback_revision()
                            .and_then(|revision| self.set_keychain_revision(account, revision));
                        match marker_result {
                            Ok(()) => Err(cleanup_error),
                            Err(marker_error) => Err(format!(
                                "{}; failed to record keychain write: {}",
                                cleanup_error, marker_error
                            )),
                        }
                    }
                }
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
                self.clear_keychain_revision(account);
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
        if fallback_result.is_ok() {
            self.clear_keychain_revision(account);
        }
        keychain_result.and(fallback_result)
    }

    fn revision_path(&self) -> PathBuf {
        let file_name = self
            .fallback_path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("secrets.json");
        self.fallback_path
            .with_file_name(format!(".{}.revision", file_name))
    }

    fn next_revision(&self, fallback: &FallbackData) -> Result<u64, String> {
        let stored = load_revision(&self.revision_path())?;
        let max_pending = fallback.pending.values().copied().max().unwrap_or(0);
        let next = stored
            .max(fallback.revision)
            .max(max_pending)
            .checked_add(1)
            .ok_or_else(|| "Failed to allocate secrets revision".to_string())?;
        save_revision(&self.revision_path(), next)?;
        Ok(next)
    }

    fn current_fallback_revision(&self) -> Result<u64, String> {
        let stored = load_revision(&self.revision_path())?;
        let fallback_revision = match load_fallback(&self.fallback_path) {
            Ok(fallback) => fallback
                .revision
                .max(fallback.pending.values().copied().max().unwrap_or(0)),
            Err(_) => 0,
        };
        Ok(stored.max(fallback_revision))
    }

    fn set_keychain_revision(&self, account: &str, revision: u64) -> Result<(), String> {
        self.keychain
            .set_metadata(account, &revision.to_string())
            .map_err(|error| match error {
                KeychainError::Unavailable => "system keychain became unavailable".to_string(),
                KeychainError::Failed(message) => message,
            })
    }

    fn get_keychain_revision(&self, account: &str) -> Result<Option<u64>, String> {
        match self.keychain.get_metadata(account) {
            Ok(Some(value)) => {
                Ok(Some(value.trim().parse::<u64>().map_err(|e| {
                    format!("Failed to parse API key revision: {}", e)
                })?))
            }
            Ok(None) => Ok(None),
            Err(KeychainError::Unavailable) => Err(
                "Failed to read API key state from the system keychain: unavailable".to_string(),
            ),
            Err(KeychainError::Failed(error)) => Err(format!(
                "Failed to read API key state from the system keychain: {}",
                error
            )),
        }
    }

    fn clear_keychain_revision(&self, account: &str) {
        let _ = self.keychain.delete_metadata(account);
    }

    fn save_fallback_entry(&self, account: &str, password: &str) -> Result<(), String> {
        let mut fallback = load_fallback(&self.fallback_path)?;
        let revision = self.next_revision(&fallback)?;
        fallback.revision = revision;
        fallback
            .entries
            .insert(account.to_string(), password.to_string());
        fallback.pending.insert(account.to_string(), revision);
        save_fallback_data(&self.fallback_path, &fallback)
    }

    fn get_fallback_optional(&self, account: &str) -> Result<Option<String>, String> {
        let fallback = load_fallback(&self.fallback_path)?;
        Ok(fallback
            .entries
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
        let mut fallback = load_fallback(&self.fallback_path)?;
        let Some(fallback_value) = fallback.entries.get(account) else {
            return Ok(keychain_key.to_string());
        };
        let fallback_key = fallback_value.trim().to_string();
        if fallback_key.is_empty() {
            fallback.entries.remove(account);
            fallback.pending.remove(account);
            if self.write_remaining_secrets(fallback).is_ok() {
                self.clear_keychain_revision(account);
            }
            return Ok(keychain_key.to_string());
        }
        if fallback_key == keychain_key {
            fallback.entries.remove(account);
            fallback.pending.remove(account);
            if self.write_remaining_secrets(fallback).is_ok() {
                self.clear_keychain_revision(account);
            }
            return Ok(keychain_key.to_string());
        }

        // A differing legacy copy has no evidence of a newer save.
        let fallback_is_newer = match fallback.pending.get(account).copied() {
            Some(saved_revision) => match self.get_keychain_revision(account) {
                Ok(Some(written_revision)) => saved_revision > written_revision,
                Ok(None) => true,
                Err(_) => {
                    // Cannot determine authority. Keep using the keychain key
                    // and leave the pending copy for a later retry.
                    return Ok(keychain_key.to_string());
                }
            },
            None => false,
        };
        if fallback_is_newer {
            // The fallback value was saved while the keychain was unavailable
            // and is newer than the keychain value. Promote it to the keychain,
            // and remove the fallback copy only after that succeeds.
            match self.keychain.set_password(account, &fallback_key) {
                Ok(()) => {
                    fallback.entries.remove(account);
                    fallback.pending.remove(account);
                    if self.write_remaining_secrets(fallback).is_ok() {
                        self.clear_keychain_revision(account);
                    }
                }
                Err(KeychainError::Unavailable) | Err(KeychainError::Failed(_)) => {
                    // Keep the newer fallback copy so a later read can retry.
                }
            }
            Ok(fallback_key)
        } else {
            // The keychain value is authoritative. Keep it and remove the
            // stale or legacy fallback copy. If cleanup fails, leave the copy
            // for a later retry and keep returning the usable keychain key.
            fallback.entries.remove(account);
            fallback.pending.remove(account);
            if self.write_remaining_secrets(fallback).is_ok() {
                self.clear_keychain_revision(account);
            }
            Ok(keychain_key.to_string())
        }
    }

    fn remove_fallback_entry(&self, account: &str) -> Result<(), String> {
        let mut fallback = load_fallback(&self.fallback_path)?;
        let removed = fallback.entries.remove(account).is_some();
        let pending_removed = fallback.pending.remove(account).is_some();
        if !removed && !pending_removed {
            return Ok(());
        }
        self.write_remaining_secrets(fallback)
    }

    fn write_remaining_secrets(&self, fallback: FallbackData) -> Result<(), String> {
        let FallbackData {
            entries,
            pending,
            revision,
        } = fallback;
        let pending: HashMap<String, u64> = pending
            .into_iter()
            .filter(|(account, _)| entries.contains_key(account))
            .collect();
        let fallback = FallbackData {
            entries,
            pending,
            revision,
        };
        if fallback.entries.is_empty() {
            match fs::remove_file(&self.fallback_path) {
                Ok(()) => Ok(()),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(error) => Err(format!("Failed to remove legacy secrets file: {}", error)),
            }
        } else {
            save_fallback_data(&self.fallback_path, &fallback)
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
/// Uses the system keychain and checks the private fallback file for a pending
/// save that can replace an older keychain value. A legacy fallback key is
/// migrated when the keychain has no key.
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
        metadata: HashMap<String, String>,
        fail_set: bool,
        fail_get: bool,
        fail_delete: bool,
        fail_metadata_get: bool,
    }

    #[derive(Clone)]
    struct FakeKeychain(Rc<RefCell<FakeState>>);

    impl FakeKeychain {
        fn new(available: bool) -> Self {
            Self(Rc::new(RefCell::new(FakeState {
                available,
                entries: HashMap::new(),
                metadata: HashMap::new(),
                fail_set: false,
                fail_get: false,
                fail_delete: false,
                fail_metadata_get: false,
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

        fn fail_metadata_get(&self) {
            self.0.borrow_mut().fail_metadata_get = true;
        }

        fn clear_fail_metadata_get(&self) {
            self.0.borrow_mut().fail_metadata_get = false;
        }

        fn fail_delete(&self) {
            self.0.borrow_mut().fail_delete = true;
        }

        fn clear_fail_delete(&self) {
            self.0.borrow_mut().fail_delete = false;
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

        fn set_metadata(&self, account: &str, value: &str) -> Result<(), KeychainError> {
            let mut state = self.0.borrow_mut();
            if !state.available {
                return Err(KeychainError::Unavailable);
            }
            if state.fail_set {
                return Err(KeychainError::Failed("set failed".to_string()));
            }
            state
                .metadata
                .insert(account.to_string(), value.to_string());
            Ok(())
        }

        fn get_metadata(&self, account: &str) -> Result<Option<String>, KeychainError> {
            let state = self.0.borrow();
            if !state.available {
                return Err(KeychainError::Unavailable);
            }
            if state.fail_get || state.fail_metadata_get {
                return Err(KeychainError::Failed("metadata get failed".to_string()));
            }
            Ok(state.metadata.get(account).cloned())
        }

        fn delete_metadata(&self, account: &str) -> Result<(), KeychainError> {
            let mut state = self.0.borrow_mut();
            if !state.available {
                return Err(KeychainError::Unavailable);
            }
            state.metadata.remove(account);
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
    fn rejects_reserved_metadata_account_name() {
        let dir = TempDir::new();
        let keychain = FakeKeychain::new(true);
        let store = store_for(&keychain, &dir);

        let error = store
            .store(FALLBACK_METADATA_KEY, "sk-test")
            .expect_err("reserved account name must fail");
        assert!(error.contains("reserved"));
        assert!(keychain.get_stored(FALLBACK_METADATA_KEY).is_none());
        assert!(!dir.secrets_path().exists());
    }

    #[test]
    fn legacy_reserved_account_name_is_not_treated_as_metadata() {
        let dir = TempDir::new();
        let keychain = FakeKeychain::new(false);
        let legacy = HashMap::from([(
            FALLBACK_METADATA_KEY.to_string(),
            "legacy-password".to_string(),
        )]);
        save_secrets(&dir.secrets_path(), &legacy).expect("write legacy reserved account");
        let store = store_for(&keychain, &dir);

        assert_eq!(
            store
                .get(FALLBACK_METADATA_KEY)
                .expect("read legacy reserved account"),
            "legacy-password"
        );
        store
            .store("other_account", "other-key")
            .expect("save fallback with legacy reserved account");
        let raw = fs::read_to_string(dir.secrets_path()).expect("read fallback file");
        let flat: HashMap<String, String> =
            serde_json::from_str(&raw).expect("older reader parses flat string map");
        assert_eq!(
            flat.get(FALLBACK_METADATA_KEY).map(String::as_str),
            Some("legacy-password")
        );
        assert_eq!(
            flat.get("other_account").map(String::as_str),
            Some("other-key")
        );
        let loaded = load_secrets(&dir.secrets_path()).expect("load fallback secrets");
        assert_eq!(loaded.len(), 2);
        assert_eq!(
            loaded.get(FALLBACK_METADATA_KEY).map(String::as_str),
            Some("legacy-password")
        );
        assert_eq!(
            loaded.get("other_account").map(String::as_str),
            Some("other-key")
        );
    }

    #[test]
    fn pending_fallback_file_stays_flat_string_map_for_older_readers() {
        let dir = TempDir::new();
        let keychain = FakeKeychain::new(false);
        let store = store_for(&keychain, &dir);

        store
            .store("test_account", "newer-key")
            .expect("save fallback key");
        let raw = fs::read_to_string(dir.secrets_path()).expect("read fallback file");
        let older_reader: HashMap<String, String> =
            serde_json::from_str(&raw).expect("older reader parses flat string map");
        assert_eq!(
            older_reader.get("test_account").map(String::as_str),
            Some("newer-key")
        );
        assert!(older_reader.contains_key(FALLBACK_METADATA_KEY));
        let loaded = load_secrets(&dir.secrets_path()).expect("load fallback secrets");
        assert_eq!(loaded.len(), 1);
        assert_eq!(
            loaded.get("test_account").map(String::as_str),
            Some("newer-key")
        );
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
        let store = store_for(&keychain, &dir);

        keychain.set_available(false);
        store
            .store("test_account", "newer-key")
            .expect("save newer fallback key");
        store
            .store("other_account", "keep")
            .expect("save other fallback key");
        keychain.set_available(true);
        keychain.fail_set();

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
    fn keeps_keychain_key_when_conflicting_legacy_fallback_has_no_pending_save() {
        let dir = TempDir::new();
        let keychain = FakeKeychain::new(true);
        keychain.insert("test_account", "keychain-key");
        let legacy = HashMap::from([("test_account".to_string(), "legacy-key".to_string())]);
        save_secrets(&dir.secrets_path(), &legacy).expect("write conflicting key");
        let store = store_for(&keychain, &dir);

        assert_eq!(store.get("test_account").expect("get"), "keychain-key");
        assert_eq!(
            keychain.get_stored("test_account").as_deref(),
            Some("keychain-key")
        );
        assert!(!dir.secrets_path().exists());
    }

    #[cfg(unix)]
    #[test]
    fn failed_legacy_fallback_cleanup_keeps_newer_keychain_value() {
        use std::os::unix::fs::PermissionsExt;

        let dir = TempDir::new();
        let keychain = FakeKeychain::new(true);
        keychain.insert("test_account", "old-keychain-key");
        let legacy =
            HashMap::from([("test_account".to_string(), "stale-fallback-key".to_string())]);
        save_secrets(&dir.secrets_path(), &legacy).expect("write legacy secrets");
        let store = store_for(&keychain, &dir);

        let original_mode = fs::metadata(&dir.0)
            .expect("read temp dir metadata")
            .permissions()
            .mode();
        fs::set_permissions(&dir.0, fs::Permissions::from_mode(0o500))
            .expect("make temp dir read-only");
        let result = store.store("test_account", "new-keychain-key");
        fs::set_permissions(&dir.0, fs::Permissions::from_mode(original_mode & 0o7777))
            .expect("restore temp dir permissions");

        assert!(result.is_err());
        assert_eq!(
            keychain.get_stored("test_account").as_deref(),
            Some("new-keychain-key")
        );
        assert_eq!(
            store.get("test_account").expect("reconciled get"),
            "new-keychain-key"
        );
        assert_eq!(
            keychain.get_stored("test_account").as_deref(),
            Some("new-keychain-key")
        );
        assert!(!dir.secrets_path().exists());
    }

    #[cfg(unix)]
    #[test]
    fn failed_pending_fallback_cleanup_keeps_newer_keychain_value() {
        use std::os::unix::fs::PermissionsExt;

        let dir = TempDir::new();
        let keychain = FakeKeychain::new(true);
        keychain.insert("test_account", "older-key");
        let store = store_for(&keychain, &dir);

        keychain.set_available(false);
        store
            .store("test_account", "old-fallback-key")
            .expect("save fallback key");
        keychain.set_available(true);

        let original_mode = fs::metadata(&dir.0)
            .expect("read temp dir metadata")
            .permissions()
            .mode();
        fs::set_permissions(&dir.0, fs::Permissions::from_mode(0o500))
            .expect("make temp dir read-only");
        let result = store.store("test_account", "new-keychain-key");
        fs::set_permissions(&dir.0, fs::Permissions::from_mode(original_mode & 0o7777))
            .expect("restore temp dir permissions");

        let error = result.unwrap_err();
        assert!(error.contains("Failed to remove legacy secrets file"));
        let remaining = load_secrets(&dir.secrets_path()).expect("load fallback after failed save");
        assert_eq!(
            remaining.get("test_account").map(String::as_str),
            Some("old-fallback-key")
        );
        assert_eq!(
            keychain.get_stored("test_account").as_deref(),
            Some("new-keychain-key")
        );
        let store = store_for(&keychain, &dir);
        assert_eq!(
            store.get("test_account").expect("reconciled get"),
            "new-keychain-key"
        );
        assert_eq!(
            keychain.get_stored("test_account").as_deref(),
            Some("new-keychain-key")
        );
        assert!(!dir.secrets_path().exists());
    }

    #[cfg(unix)]
    #[test]
    fn offline_save_after_failed_cleanup_beats_keychain_marker() {
        use std::os::unix::fs::PermissionsExt;

        let dir = TempDir::new();
        let keychain = FakeKeychain::new(true);
        keychain.insert("test_account", "older-key");
        let store = store_for(&keychain, &dir);

        keychain.set_available(false);
        store
            .store("test_account", "old-fallback-key")
            .expect("save fallback key");
        keychain.set_available(true);

        let original_mode = fs::metadata(&dir.0)
            .expect("read temp dir metadata")
            .permissions()
            .mode();
        fs::set_permissions(&dir.0, fs::Permissions::from_mode(0o500))
            .expect("make temp dir read-only");
        let result = store.store("test_account", "new-keychain-key");
        fs::set_permissions(&dir.0, fs::Permissions::from_mode(original_mode & 0o7777))
            .expect("restore temp dir permissions");
        assert!(result.is_err());

        keychain.set_available(false);
        let restarted_store = store_for(&keychain, &dir);
        restarted_store
            .store("test_account", "later-offline-key")
            .expect("save later offline key");
        keychain.set_available(true);

        assert_eq!(
            restarted_store.get("test_account").expect("reconciled get"),
            "later-offline-key"
        );
        assert_eq!(
            keychain.get_stored("test_account").as_deref(),
            Some("later-offline-key")
        );
        assert!(!dir.secrets_path().exists());
    }

    #[cfg(unix)]
    #[test]
    fn lookup_returns_keychain_key_when_stale_fallback_cleanup_fails() {
        use std::os::unix::fs::PermissionsExt;

        let dir = TempDir::new();
        let keychain = FakeKeychain::new(true);
        keychain.insert("test_account", "older-key");
        let store = store_for(&keychain, &dir);

        keychain.set_available(false);
        store
            .store("test_account", "old-fallback-key")
            .expect("save fallback key");
        keychain.set_available(true);

        let original_mode = fs::metadata(&dir.0)
            .expect("read temp dir metadata")
            .permissions()
            .mode();
        fs::set_permissions(&dir.0, fs::Permissions::from_mode(0o500))
            .expect("make temp dir read-only");
        let store_result = store.store("test_account", "new-keychain-key");
        assert!(store_result.is_err());
        assert_eq!(
            store
                .get("test_account")
                .expect("lookup despite cleanup failure"),
            "new-keychain-key"
        );
        fs::set_permissions(&dir.0, fs::Permissions::from_mode(original_mode & 0o7777))
            .expect("restore temp dir permissions");

        assert_eq!(
            keychain.get_stored("test_account").as_deref(),
            Some("new-keychain-key")
        );
        let remaining = load_secrets(&dir.secrets_path()).expect("load fallback after lookup");
        assert_eq!(
            remaining.get("test_account").map(String::as_str),
            Some("old-fallback-key")
        );
        assert_eq!(
            store.get("test_account").expect("cleanup retry"),
            "new-keychain-key"
        );
        assert!(!dir.secrets_path().exists());
    }

    #[test]
    fn lookup_uses_keychain_key_when_pending_metadata_read_fails() {
        let dir = TempDir::new();
        let keychain = FakeKeychain::new(true);
        keychain.insert("test_account", "older-key");
        let store = store_for(&keychain, &dir);

        keychain.set_available(false);
        store
            .store("test_account", "newer-key")
            .expect("save fallback key");
        keychain.set_available(true);
        keychain.fail_metadata_get();

        assert_eq!(
            store
                .get("test_account")
                .expect("lookup despite metadata failure"),
            "older-key"
        );
        assert_eq!(
            keychain.get_stored("test_account").as_deref(),
            Some("older-key")
        );
        let remaining = load_secrets(&dir.secrets_path()).expect("load pending fallback");
        assert_eq!(
            remaining.get("test_account").map(String::as_str),
            Some("newer-key")
        );

        keychain.clear_fail_metadata_get();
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

    #[cfg(unix)]
    #[test]
    fn failed_delete_keeps_marker_when_fallback_cleanup_fails() {
        use std::os::unix::fs::PermissionsExt;

        let dir = TempDir::new();
        let keychain = FakeKeychain::new(true);
        keychain.insert("test_account", "older-key");
        let store = store_for(&keychain, &dir);

        keychain.set_available(false);
        store
            .store("test_account", "stale-fallback-key")
            .expect("save fallback key");
        keychain.set_available(true);

        let original_mode = fs::metadata(&dir.0)
            .expect("read temp dir metadata")
            .permissions()
            .mode();
        fs::set_permissions(&dir.0, fs::Permissions::from_mode(0o500))
            .expect("make temp dir read-only");
        assert!(store.store("test_account", "new-keychain-key").is_err());
        keychain.fail_delete();
        assert!(store.delete("test_account").is_err());
        fs::set_permissions(&dir.0, fs::Permissions::from_mode(original_mode & 0o7777))
            .expect("restore temp dir permissions");
        keychain.clear_fail_delete();

        assert_eq!(
            keychain.get_stored("test_account").as_deref(),
            Some("new-keychain-key")
        );
        assert_eq!(
            store.get("test_account").expect("get after failed delete"),
            "new-keychain-key"
        );
        assert_eq!(
            keychain.get_stored("test_account").as_deref(),
            Some("new-keychain-key")
        );
        assert!(!dir.secrets_path().exists());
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
