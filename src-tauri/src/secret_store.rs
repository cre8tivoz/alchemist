//! API key storage.
//!
//! Keys live in the operating system credential store: macOS Keychain, Windows
//! Credential Manager, or Secret Service on Linux. When that store is
//! unavailable, keys fall back to an owner-only file at
//! `~/.alchemist/secrets.json`. A legacy key in that file is moved into the
//! system keychain on its first read or save. A fallback key saved while the
//! keychain was unavailable is marked pending in the fallback file and replaces
//! the older keychain value on the next read once the keychain is available
//! again. The pending record is written atomically with the fallback value and
//! stays readable by the previous app version during a rollback. A stale
//! fallback copy from a partial save never replaces a newer keychain value.
//! Untracked fallback copies are preserved when their age cannot be established.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use keyring::Entry;

use crate::paths::user_home;

const KEYCHAIN_SERVICE: &str = "alchemist";
const KEYCHAIN_METADATA_SERVICE: &str = "alchemist-metadata";
const KEYCHAIN_METADATA_FINGERPRINT_SERVICE: &str = "alchemist-metadata-fingerprint";
const FALLBACK_VERSION: u32 = 2;
const FALLBACK_METADATA_PREFIX: &str = "__alchemist_fallback_metadata_v1";
const BASE_FALLBACK_METADATA_KEY: &str = "__alchemist_fallback_metadata_v1__";
const FALLBACK_METADATA_FORMAT: &str = "alchemist-fallback-metadata";

#[derive(Clone, Debug, PartialEq, Eq)]
struct PendingEntry {
    revision: u64,
    fingerprint: Option<String>,
    authoritative: bool,
}

#[derive(Default)]
struct FallbackData {
    entries: HashMap<String, String>,
    pending: HashMap<String, PendingEntry>,
    revision: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct KeychainMarker {
    revision: u64,
    fallback_fingerprint: Option<String>,
}

fn fallback_parse_error(error: impl std::fmt::Display) -> String {
    format!("Failed to parse legacy secrets file: {}", error)
}

fn secrets_path() -> PathBuf {
    user_home().join(".alchemist").join("secrets.json")
}

fn revision_path_for(fallback_path: &Path) -> PathBuf {
    let file_name = fallback_path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("secrets.json");
    fallback_path.with_file_name(format!(".{}.revision", file_name))
}

fn fnv1a64(bytes: impl IntoIterator<Item = u8>) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn fallback_value_fingerprint(value: &str) -> String {
    format!("{:016x}", fnv1a64(value.bytes()))
}

fn is_valid_fallback_fingerprint(value: &str) -> bool {
    value.len() == 16 && value.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f'))
}

fn canonical_metadata_path(path: &Path) -> PathBuf {
    if let Ok(canonical) = fs::canonicalize(path) {
        return canonical;
    }
    let mut missing: Vec<std::ffi::OsString> = Vec::new();
    let mut current = path;
    loop {
        if let Ok(canonical) = fs::canonicalize(current) {
            let mut resolved = canonical;
            for component in missing.iter().rev() {
                resolved.push(component);
            }
            return resolved;
        }
        let Some(parent) = current
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        else {
            break;
        };
        let Some(name) = current.file_name() else {
            break;
        };
        missing.push(name.to_os_string());
        current = parent;
    }
    path.to_path_buf()
}

fn legacy_head_metadata_key_for(fallback_path: &Path) -> String {
    format!(
        "{}_{:016x}",
        BASE_FALLBACK_METADATA_KEY,
        fnv1a64(fallback_path.to_string_lossy().bytes())
    )
}

fn head_metadata_key_for(fallback_path: &Path) -> String {
    let canonical = canonical_metadata_path(fallback_path);
    format!(
        "{}_{:016x}",
        BASE_FALLBACK_METADATA_KEY,
        fnv1a64(canonical.to_string_lossy().bytes())
    )
}

fn metadata_key_matches_base(base: &str, key: &str) -> bool {
    if key == base {
        return true;
    }
    key.strip_prefix(base).is_some_and(|suffix| {
        suffix
            .strip_prefix('_')
            .is_some_and(|number| !number.is_empty() && number.chars().all(|c| c.is_ascii_digit()))
    })
}

fn is_legacy_path_derived_metadata_key(key: &str) -> bool {
    let Some(suffix) = key.strip_prefix(&format!("{}_", BASE_FALLBACK_METADATA_KEY)) else {
        return false;
    };
    let (hash, tail) = match suffix.split_once('_') {
        Some((hash, tail)) => (hash, Some(tail)),
        None => (suffix, None),
    };
    if hash.len() != 16
        || !hash
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return false;
    }
    match tail {
        None => true,
        Some(number) => !number.is_empty() && number.chars().all(|c| c.is_ascii_digit()),
    }
}

fn is_head_metadata_key(fallback_path: &Path, key: &str) -> bool {
    metadata_key_matches_base(&head_metadata_key_for(fallback_path), key)
        || metadata_key_matches_base(&legacy_head_metadata_key_for(fallback_path), key)
        || is_legacy_path_derived_metadata_key(key)
}

fn is_base_metadata_key(key: &str) -> bool {
    metadata_key_matches_base(BASE_FALLBACK_METADATA_KEY, key)
}

fn parse_revision_metadata(value: &str) -> Result<(u64, Option<String>), String> {
    let trimmed = value.trim();
    if let Ok(revision) = trimmed.parse::<u64>() {
        return Ok((revision, None));
    }
    let parsed: serde_json::Value = serde_json::from_str(trimmed)
        .map_err(|error| format!("Failed to parse API key revision: {}", error))?;
    let Some(object) = parsed.as_object() else {
        return Err("Failed to parse API key revision".to_string());
    };
    let revision = object
        .get("revision")
        .and_then(serde_json::Value::as_u64)
        .ok_or_else(|| "Failed to parse API key revision".to_string())?;
    let fallback_fingerprint = match object.get("fallback_fingerprint") {
        None | Some(serde_json::Value::Null) => None,
        Some(serde_json::Value::String(value)) => Some(value.clone()),
        Some(_) => return Err("Failed to parse API key revision".to_string()),
    };
    Ok((revision, fallback_fingerprint))
}

fn encode_marker_fingerprint(revision: u64, fingerprint: &str) -> String {
    serde_json::json!({
        "revision": revision,
        "fingerprint": fingerprint,
    })
    .to_string()
}

fn parse_marker_fingerprint(value: &str) -> Option<(u64, String)> {
    let parsed: serde_json::Value = serde_json::from_str(value.trim()).ok()?;
    let object = parsed.as_object()?;
    let revision = object.get("revision")?.as_u64()?;
    let fingerprint = object.get("fingerprint")?.as_str()?.to_string();
    Some((revision, fingerprint))
}

fn parse_head_metadata_value(
    encoded: &str,
    entries: &HashMap<String, String>,
) -> Option<(u64, HashMap<String, PendingEntry>)> {
    let parsed: serde_json::Value = serde_json::from_str(encoded).ok()?;
    let object = parsed.as_object()?;
    if object.get("format").and_then(serde_json::Value::as_str) != Some(FALLBACK_METADATA_FORMAT) {
        return None;
    }
    let metadata_revision = match object.get("revision") {
        Some(value) => value.as_u64()?,
        None => 0,
    };
    let pending_object = object.get("pending")?.as_object()?;
    if pending_object.is_empty() {
        return None;
    }
    let fingerprints = object.get("fingerprints")?.as_object()?;
    for value in fingerprints.values() {
        let fingerprint = value.as_str()?;
        if !is_valid_fallback_fingerprint(fingerprint) {
            return None;
        }
    }
    let authoritative_accounts = match object.get("authoritative") {
        Some(value) => Some(
            value
                .as_array()?
                .iter()
                .map(|account| account.as_str().map(str::to_string))
                .collect::<Option<Vec<_>>>()?,
        ),
        None => None,
    };
    let mut raw_pending: Vec<(String, u64, Option<String>)> = Vec::new();
    for (account, value) in pending_object {
        let account_revision = value.as_u64()?;
        let Some(entry_value) = entries.get(account) else {
            continue;
        };
        if entry_value.trim().is_empty() {
            continue;
        }
        let fingerprint = match fingerprints.get(account) {
            Some(value) => Some(value.as_str()?.to_string()),
            None => None,
        };
        raw_pending.push((account.clone(), account_revision, fingerprint));
    }
    let mut revision = metadata_revision;
    for (_, account_revision, _) in &raw_pending {
        revision = revision.max(*account_revision);
    }
    let mut pending = HashMap::new();
    for (account, account_revision, fingerprint) in raw_pending {
        let authoritative = match &authoritative_accounts {
            Some(accounts) => accounts.iter().any(|name| name == &account),
            None => account_revision == revision,
        };
        pending.insert(
            account,
            PendingEntry {
                revision: account_revision,
                fingerprint,
                authoritative,
            },
        );
    }
    Some((revision, pending))
}

fn parse_base_metadata_value(
    encoded: &str,
    entries: &HashMap<String, String>,
    stored_revision: u64,
) -> Option<(u64, HashMap<String, PendingEntry>)> {
    if stored_revision == 0 {
        return None;
    }
    let parsed: serde_json::Value = serde_json::from_str(encoded).ok()?;
    let object = parsed.as_object()?;
    if object.get("format").and_then(serde_json::Value::as_str) != Some(FALLBACK_METADATA_FORMAT) {
        return None;
    }
    if object.contains_key("fingerprints") {
        return None;
    }
    let revision = object.get("revision")?.as_u64()?;
    if revision == 0 {
        return None;
    }
    let pending_object = object.get("pending")?.as_object()?;
    if pending_object.is_empty() {
        return None;
    }
    let mut pending = HashMap::new();
    for (account, value) in pending_object {
        let account_revision = value.as_u64()?;
        if account_revision == 0 || account_revision > revision {
            return None;
        }
        let Some(entry_value) = entries.get(account) else {
            continue;
        };
        if entry_value.trim().is_empty() {
            continue;
        }
        pending.insert(
            account.clone(),
            PendingEntry {
                revision: account_revision,
                fingerprint: None,
                authoritative: account_revision == revision,
            },
        );
    }
    if pending.is_empty() {
        return None;
    }
    Some((revision, pending))
}

fn parse_versioned_fallback(
    object: &serde_json::Map<String, serde_json::Value>,
) -> Result<FallbackData, String> {
    let entries_value = object
        .get("entries")
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    let entries: HashMap<String, String> =
        serde_json::from_value(entries_value).map_err(fallback_parse_error)?;
    let mut raw_pending: Vec<(String, u64, Option<String>)> = Vec::new();
    let mut revision = object
        .get("revision")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    if let Some(pending_value) = object.get("pending") {
        let Some(pending_object) = pending_value.as_object() else {
            return Err(fallback_parse_error("invalid pending metadata"));
        };
        for (account, value) in pending_object {
            if let Some(account_revision) = value.as_u64() {
                if entries
                    .get(account)
                    .is_some_and(|entry_value| !entry_value.trim().is_empty())
                {
                    raw_pending.push((account.clone(), account_revision, None));
                }
            } else if let Some(entry_object) = value.as_object() {
                let Some(account_revision) = entry_object
                    .get("revision")
                    .and_then(serde_json::Value::as_u64)
                else {
                    continue;
                };
                let Some(fingerprint) = entry_object
                    .get("fingerprint")
                    .and_then(serde_json::Value::as_str)
                else {
                    continue;
                };
                if !is_valid_fallback_fingerprint(fingerprint) {
                    continue;
                }
                if entries
                    .get(account)
                    .is_some_and(|entry_value| !entry_value.trim().is_empty())
                {
                    raw_pending.push((
                        account.clone(),
                        account_revision,
                        Some(fingerprint.to_string()),
                    ));
                }
            }
        }
    }
    for (_, account_revision, _) in &raw_pending {
        revision = revision.max(*account_revision);
    }
    let mut pending = HashMap::new();
    for (account, account_revision, fingerprint) in raw_pending {
        pending.insert(
            account,
            PendingEntry {
                revision: account_revision,
                authoritative: account_revision == revision,
                fingerprint,
            },
        );
    }
    Ok(FallbackData {
        entries,
        pending,
        revision,
    })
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
        return parse_versioned_fallback(object);
    }
    let mut entries: HashMap<String, String> =
        serde_json::from_value(value).map_err(fallback_parse_error)?;
    let stored_revision = load_revision(&revision_path_for(path)).unwrap_or(0);
    let metadata_keys: Vec<String> = entries
        .keys()
        .filter(|key| key.starts_with(FALLBACK_METADATA_PREFIX))
        .cloned()
        .collect();
    let mut pending = HashMap::new();
    let mut revision = 0u64;
    for key in metadata_keys {
        let Some(encoded) = entries.get(&key).cloned() else {
            continue;
        };
        let parsed = if is_head_metadata_key(path, &key) {
            parse_head_metadata_value(&encoded, &entries)
                .or_else(|| parse_base_metadata_value(&encoded, &entries, stored_revision))
        } else if is_base_metadata_key(&key) {
            parse_base_metadata_value(&encoded, &entries, stored_revision)
        } else {
            None
        };
        let Some((key_revision, key_pending)) = parsed else {
            continue;
        };
        entries.remove(&key);
        revision = revision.max(key_revision);
        for (account, entry) in key_pending {
            pending
                .entry(account)
                .and_modify(|current: &mut PendingEntry| {
                    if entry.revision > current.revision {
                        *current = entry.clone();
                    }
                })
                .or_insert(entry);
        }
    }
    pending.retain(|account, _| entries.contains_key(account));
    revision = revision.max(
        pending
            .values()
            .map(|entry| entry.revision)
            .max()
            .unwrap_or(0),
    );
    Ok(FallbackData {
        entries,
        pending,
        revision,
    })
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

fn choose_metadata_key(fallback_path: &Path, entries: &HashMap<String, String>) -> String {
    let base = head_metadata_key_for(fallback_path);
    if !entries.contains_key(&base) {
        return base;
    }
    let mut suffix = 1usize;
    loop {
        let candidate = format!("{}_{}", base, suffix);
        if !entries.contains_key(&candidate) {
            return candidate;
        }
        suffix += 1;
    }
}

fn save_fallback_data(path: &Path, fallback: &FallbackData) -> Result<(), String> {
    let mut entries = fallback.entries.clone();
    if !fallback.pending.is_empty() {
        let pending_map: serde_json::Map<String, serde_json::Value> = fallback
            .pending
            .iter()
            .map(|(account, entry)| (account.clone(), serde_json::json!(entry.revision)))
            .collect();
        let fingerprints: serde_json::Map<String, serde_json::Value> = fallback
            .pending
            .iter()
            .filter_map(|(account, entry)| {
                entry
                    .fingerprint
                    .as_ref()
                    .map(|fingerprint| (account.clone(), serde_json::json!(fingerprint)))
            })
            .collect();
        let authoritative: Vec<String> = fallback
            .pending
            .iter()
            .filter(|(_, entry)| entry.fingerprint.is_none() && entry.authoritative)
            .map(|(account, _)| account.clone())
            .collect();
        let metadata = serde_json::json!({
            "format": FALLBACK_METADATA_FORMAT,
            "revision": fallback.revision,
            "pending": pending_map,
            "fingerprints": fingerprints,
            "authoritative": authoritative,
        });
        let encoded = serde_json::to_string(&metadata)
            .map_err(|e| format!("Failed to serialize fallback metadata: {}", e))?;
        let metadata_key = choose_metadata_key(path, &entries);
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
    fn set_metadata(&self, service: &str, account: &str, value: &str) -> Result<(), KeychainError>;
    fn get_metadata(&self, service: &str, account: &str) -> Result<Option<String>, KeychainError>;
    fn delete_metadata(&self, service: &str, account: &str) -> Result<(), KeychainError>;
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

    fn set_metadata(&self, service: &str, account: &str, value: &str) -> Result<(), KeychainError> {
        let entry = Entry::new(service, account).map_err(map_keyring_error)?;
        entry.set_password(value).map_err(map_keyring_error)
    }

    fn get_metadata(&self, service: &str, account: &str) -> Result<Option<String>, KeychainError> {
        let entry = Entry::new(service, account).map_err(map_keyring_error)?;
        match entry.get_password() {
            Ok(value) => Ok(Some(value)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(map_keyring_error(error)),
        }
    }

    fn delete_metadata(&self, service: &str, account: &str) -> Result<(), KeychainError> {
        let entry = Entry::new(service, account).map_err(map_keyring_error)?;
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
        let hash = fnv1a64(self.fallback_path.to_string_lossy().bytes());
        std::env::temp_dir().join(format!("alchemist-secrets-{:016x}.lock", hash))
    }

    fn store_locked(&self, account: &str, password: &str) -> Result<(), String> {
        let clean_password = password.trim();
        if clean_password.is_empty() {
            return self.delete_locked(account);
        }
        if account.starts_with(FALLBACK_METADATA_PREFIX) {
            return Err("Failed to save API key: reserved account name".to_string());
        }

        match self.keychain.set_password(account, clean_password) {
            Ok(()) => {
                // The keychain has the new value. Remove an old plaintext copy
                // if one exists, and report a failure to do so.
                match self.remove_fallback_entry(account) {
                    Ok(()) => {
                        self.clear_keychain_marker(account);
                        Ok(())
                    }
                    Err(cleanup_error) => {
                        // A copy may remain with an older value. Record the
                        // current fallback revision so a later read keeps the
                        // keychain value instead of promoting the stale copy.
                        let marker_result = self
                            .current_fallback_marker(account)
                            .and_then(|marker| self.set_keychain_marker(account, &marker));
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
                self.clear_keychain_marker(account);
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
            self.clear_keychain_marker(account);
        }
        keychain_result.and(fallback_result)
    }

    fn revision_path(&self) -> PathBuf {
        revision_path_for(&self.fallback_path)
    }

    fn next_revision(&self, fallback: &FallbackData) -> Result<u64, String> {
        let stored = load_revision(&self.revision_path())?;
        let max_pending = fallback
            .pending
            .values()
            .map(|entry| entry.revision)
            .max()
            .unwrap_or(0);
        stored
            .max(fallback.revision)
            .max(max_pending)
            .checked_add(1)
            .ok_or_else(|| "Failed to allocate secrets revision".to_string())
    }

    fn current_fallback_marker(&self, account: &str) -> Result<KeychainMarker, String> {
        let stored = load_revision(&self.revision_path())?;
        let (revision, fallback_fingerprint) = match load_fallback(&self.fallback_path) {
            Ok(fallback) => {
                let max_pending = fallback
                    .pending
                    .values()
                    .map(|entry| entry.revision)
                    .max()
                    .unwrap_or(0);
                let fallback_fingerprint = fallback
                    .entries
                    .get(account)
                    .map(|value| value.trim())
                    .filter(|value| !value.is_empty())
                    .map(fallback_value_fingerprint);
                (
                    stored.max(fallback.revision).max(max_pending),
                    fallback_fingerprint,
                )
            }
            Err(_) => (stored, None),
        };
        Ok(KeychainMarker {
            revision,
            fallback_fingerprint,
        })
    }

    fn set_keychain_marker(&self, account: &str, marker: &KeychainMarker) -> Result<(), String> {
        self.keychain
            .set_metadata(
                KEYCHAIN_METADATA_SERVICE,
                account,
                &marker.revision.to_string(),
            )
            .map_err(|error| match error {
                KeychainError::Unavailable => "system keychain became unavailable".to_string(),
                KeychainError::Failed(message) => message,
            })?;
        if let Some(fingerprint) = &marker.fallback_fingerprint {
            let encoded = encode_marker_fingerprint(marker.revision, fingerprint);
            self.keychain
                .set_metadata(KEYCHAIN_METADATA_FINGERPRINT_SERVICE, account, &encoded)
                .map_err(|error| match error {
                    KeychainError::Unavailable => "system keychain became unavailable".to_string(),
                    KeychainError::Failed(message) => message,
                })?;
        } else {
            let _ = self
                .keychain
                .delete_metadata(KEYCHAIN_METADATA_FINGERPRINT_SERVICE, account);
        }
        Ok(())
    }

    fn get_keychain_marker(&self, account: &str) -> Result<Option<KeychainMarker>, String> {
        let revision_value = match self
            .keychain
            .get_metadata(KEYCHAIN_METADATA_SERVICE, account)
        {
            Ok(Some(value)) => value,
            Ok(None) => return Ok(None),
            Err(KeychainError::Unavailable) => {
                return Err(
                    "Failed to read API key state from the system keychain: unavailable"
                        .to_string(),
                )
            }
            Err(KeychainError::Failed(error)) => {
                return Err(format!(
                    "Failed to read API key state from the system keychain: {}",
                    error
                ))
            }
        };
        let (revision, embedded_fingerprint) = parse_revision_metadata(&revision_value)?;
        let fingerprint = match self
            .keychain
            .get_metadata(KEYCHAIN_METADATA_FINGERPRINT_SERVICE, account)
        {
            Ok(Some(value)) => parse_marker_fingerprint(&value)
                .filter(|(fingerprint_revision, _)| *fingerprint_revision == revision)
                .map(|(_, fingerprint)| fingerprint)
                .or(embedded_fingerprint),
            Ok(None) => embedded_fingerprint,
            // Keep the numeric marker when only the fingerprint read fails. A
            // missing fingerprint cannot prove a copy is stale, but it must not
            // block a strictly newer pending value from being promoted.
            Err(KeychainError::Unavailable) | Err(KeychainError::Failed(_)) => embedded_fingerprint,
        };
        Ok(Some(KeychainMarker {
            revision,
            fallback_fingerprint: fingerprint,
        }))
    }

    fn clear_keychain_marker(&self, account: &str) {
        let _ = self
            .keychain
            .delete_metadata(KEYCHAIN_METADATA_SERVICE, account);
        let _ = self
            .keychain
            .delete_metadata(KEYCHAIN_METADATA_FINGERPRINT_SERVICE, account);
    }

    fn save_fallback_entry(&self, account: &str, password: &str) -> Result<(), String> {
        let mut fallback = load_fallback(&self.fallback_path)?;
        let revision = self.next_revision(&fallback)?;
        fallback.revision = revision;
        fallback
            .entries
            .insert(account.to_string(), password.to_string());
        fallback.pending.insert(
            account.to_string(),
            PendingEntry {
                revision,
                fingerprint: Some(fallback_value_fingerprint(password)),
                authoritative: true,
            },
        );
        save_fallback_data(&self.fallback_path, &fallback)?;
        // The fallback file already carries the committed revision. The sidecar
        // is only a backup counter, so write it after the atomic replacement
        // and do not fail a committed save if this write fails.
        let _ = save_revision(&self.revision_path(), revision);
        Ok(())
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
                self.clear_keychain_marker(account);
            }
            return Ok(keychain_key.to_string());
        }
        if fallback_key == keychain_key {
            fallback.entries.remove(account);
            fallback.pending.remove(account);
            if self.write_remaining_secrets(fallback).is_ok() {
                self.clear_keychain_marker(account);
            }
            return Ok(keychain_key.to_string());
        }

        let fallback_fingerprint = fallback_value_fingerprint(&fallback_key);
        let pending = fallback.pending.get(account).cloned();
        let marker = match self.get_keychain_marker(account) {
            Ok(marker) => marker,
            Err(_) => {
                // Cannot determine authority. Keep using the keychain key
                // and leave the fallback copy for a later retry.
                return Ok(keychain_key.to_string());
            }
        };
        let marker_covers_fallback = marker
            .as_ref()
            .and_then(|marker| marker.fallback_fingerprint.as_deref())
            == Some(fallback_fingerprint.as_str());
        // Pending metadata is bound to the fallback value it was created for.
        // If an older app overwrites the flat fallback map without updating
        // this sidecar, its revision no longer describes the current value
        // and the ordering cannot be established from the revision alone.
        let fallback_is_newer = match &pending {
            Some(pending) => match &pending.fingerprint {
                Some(fingerprint) if *fingerprint == fallback_fingerprint => match &marker {
                    Some(written) => pending.revision > written.revision,
                    None => true,
                },
                Some(_) => false,
                None => {
                    // Base-format records have no fingerprint binding. Trust one
                    // only when it is the latest base-record revision, so an
                    // overwritten older copy after a rollback stays preserved.
                    pending.authoritative
                        && match &marker {
                            Some(written) => pending.revision > written.revision,
                            None => true,
                        }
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
                        self.clear_keychain_marker(account);
                    }
                }
                Err(KeychainError::Unavailable) | Err(KeychainError::Failed(_)) => {
                    // Keep the newer fallback copy so a later read can retry.
                }
            }
            return Ok(fallback_key);
        }
        let fallback_is_stale = marker_covers_fallback
            || pending.as_ref().is_some_and(|pending| {
                matches!(
                    &pending.fingerprint,
                    Some(fingerprint) if *fingerprint == fallback_fingerprint
                ) && marker
                    .as_ref()
                    .is_some_and(|marker| pending.revision <= marker.revision)
            });
        if fallback_is_stale {
            // The keychain write demonstrably covers this exact fallback copy,
            // so the keychain value is authoritative and cleanup is safe.
            fallback.entries.remove(account);
            fallback.pending.remove(account);
            if self.write_remaining_secrets(fallback).is_ok() {
                self.clear_keychain_marker(account);
            }
        }
        // Otherwise the fallback copy is a legacy entry or was changed without
        // pending metadata. Preserve it and keep returning the keychain key.
        Ok(keychain_key.to_string())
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
            mut pending,
            revision,
        } = fallback;
        pending.retain(|account, _| entries.contains_key(account));
        let highest_revision = revision.max(
            pending
                .values()
                .map(|entry| entry.revision)
                .max()
                .unwrap_or(0),
        );
        if highest_revision > 0 {
            let stored_revision = load_revision(&self.revision_path()).unwrap_or(0);
            if stored_revision < highest_revision {
                // Keep the allocation counter durable before dropping the
                // fallback record that carries this revision.
                save_revision(&self.revision_path(), highest_revision)?;
            }
        }
        if entries.is_empty() {
            match fs::remove_file(&self.fallback_path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(format!("Failed to remove legacy secrets file: {}", error))
                }
            }
            Ok(())
        } else {
            save_fallback_data(
                &self.fallback_path,
                &FallbackData {
                    entries,
                    pending,
                    revision,
                },
            )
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
        metadata: HashMap<(String, String), String>,
        fail_set: bool,
        fail_get: bool,
        fail_delete: bool,
        fail_metadata_get: bool,
        fail_fingerprint_get: bool,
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
                fail_fingerprint_get: false,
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

        fn fail_fingerprint_get(&self) {
            self.0.borrow_mut().fail_fingerprint_get = true;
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

        fn get_metadata_value(&self, service: &str, account: &str) -> Option<String> {
            self.0
                .borrow()
                .metadata
                .get(&(service.to_string(), account.to_string()))
                .cloned()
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

        fn set_metadata(
            &self,
            service: &str,
            account: &str,
            value: &str,
        ) -> Result<(), KeychainError> {
            let mut state = self.0.borrow_mut();
            if !state.available {
                return Err(KeychainError::Unavailable);
            }
            if state.fail_set {
                return Err(KeychainError::Failed("set failed".to_string()));
            }
            state.metadata.insert(
                (service.to_string(), account.to_string()),
                value.to_string(),
            );
            Ok(())
        }

        fn get_metadata(
            &self,
            service: &str,
            account: &str,
        ) -> Result<Option<String>, KeychainError> {
            let state = self.0.borrow();
            if !state.available {
                return Err(KeychainError::Unavailable);
            }
            if state.fail_get
                || state.fail_metadata_get
                || (service == KEYCHAIN_METADATA_FINGERPRINT_SERVICE && state.fail_fingerprint_get)
            {
                return Err(KeychainError::Failed("metadata get failed".to_string()));
            }
            Ok(state
                .metadata
                .get(&(service.to_string(), account.to_string()))
                .cloned())
        }

        fn delete_metadata(&self, service: &str, account: &str) -> Result<(), KeychainError> {
            let mut state = self.0.borrow_mut();
            if !state.available {
                return Err(KeychainError::Unavailable);
            }
            state
                .metadata
                .remove(&(service.to_string(), account.to_string()));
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
    fn legacy_metadata_looking_accounts_remain_credentials() {
        let dir = TempDir::new();
        let keychain = FakeKeychain::new(true);
        keychain.insert("other_account", "keychain-key");
        let valid_looking = "__alchemist_fallback_metadata_v1__";
        let invalid_looking = "__alchemist_fallback_metadata_v1_bad";
        let valid_value = r#"{"format":"alchemist-fallback-metadata","revision":7,"pending":{}}"#;
        let invalid_value =
            r#"{"format":"alchemist-fallback-metadata","revision":"bad","pending":[]}"#;
        let legacy = HashMap::from([
            (valid_looking.to_string(), valid_value.to_string()),
            (invalid_looking.to_string(), invalid_value.to_string()),
            ("other_account".to_string(), "legacy-other".to_string()),
        ]);
        save_secrets(&dir.secrets_path(), &legacy).expect("write legacy secrets");
        let store = store_for(&keychain, &dir);

        assert_eq!(
            store
                .get("other_account")
                .expect("lookup unrelated keychain key"),
            "keychain-key"
        );
        assert!(dir.secrets_path().exists());

        keychain.set_available(false);
        assert_eq!(
            store
                .get(valid_looking)
                .expect("read valid-looking legacy account"),
            valid_value
        );
        assert_eq!(
            store
                .get(invalid_looking)
                .expect("read invalid-looking legacy account"),
            invalid_value
        );
        store
            .store("new_account", "new-key")
            .expect("save fallback beside legacy accounts");
        let loaded = load_secrets(&dir.secrets_path()).expect("load fallback secrets");
        assert_eq!(
            loaded.get(valid_looking).map(String::as_str),
            Some(valid_value)
        );
        assert_eq!(
            loaded.get(invalid_looking).map(String::as_str),
            Some(invalid_value)
        );
        assert_eq!(
            loaded.get("new_account").map(String::as_str),
            Some("new-key")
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
        assert_eq!(older_reader.len(), 2);
        assert_eq!(
            older_reader.get("test_account").map(String::as_str),
            Some("newer-key")
        );
        let metadata_key = head_metadata_key_for(&dir.secrets_path());
        let metadata: serde_json::Value = serde_json::from_str(
            older_reader
                .get(&metadata_key)
                .expect("flat map contains metadata entry"),
        )
        .expect("metadata entry is JSON");
        assert_eq!(
            metadata.get("format").and_then(serde_json::Value::as_str),
            Some(FALLBACK_METADATA_FORMAT)
        );
        assert_eq!(
            metadata.get("revision").and_then(serde_json::Value::as_u64),
            Some(1)
        );
        assert_eq!(
            metadata
                .get("pending")
                .and_then(serde_json::Value::as_object)
                .and_then(|pending| pending.get("test_account"))
                .and_then(serde_json::Value::as_u64),
            Some(1)
        );
        let loaded = load_secrets(&dir.secrets_path()).expect("load fallback secrets");
        assert_eq!(loaded.len(), 1);
        assert_eq!(
            loaded.get("test_account").map(String::as_str),
            Some("newer-key")
        );
    }

    #[test]
    fn imports_pending_metadata_written_by_base_version() {
        let dir = TempDir::new();
        let keychain = FakeKeychain::new(true);
        keychain.insert("test_account", "older-key");
        let legacy = HashMap::from([
            ("test_account".to_string(), "newer-key".to_string()),
            (
                BASE_FALLBACK_METADATA_KEY.to_string(),
                r#"{"format":"alchemist-fallback-metadata","revision":1,"pending":{"test_account":1}}"#
                    .to_string(),
            ),
        ]);
        save_secrets(&dir.secrets_path(), &legacy).expect("write base fallback");
        save_revision(&revision_path_for(&dir.secrets_path()), 1).expect("write revision");
        let store = store_for(&keychain, &dir);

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
    fn reads_versioned_fallback_envelope() {
        let dir = TempDir::new();
        let keychain = FakeKeychain::new(true);
        keychain.insert("test_account", "older-key");
        let envelope = serde_json::json!({
            "version": 2,
            "entries": {"test_account": "newer-key"},
            "pending": {"test_account": 1},
        });
        fs::write(dir.secrets_path(), envelope.to_string()).expect("write versioned envelope");
        let store = store_for(&keychain, &dir);

        assert_eq!(
            store.get("test_account").expect("reconciled get"),
            "newer-key"
        );
        assert_eq!(
            keychain.get_stored("test_account").as_deref(),
            Some("newer-key")
        );
    }

    #[test]
    fn invalid_head_metadata_entry_is_preserved_as_credential() {
        let dir = TempDir::new();
        let keychain = FakeKeychain::new(true);
        keychain.insert("other_account", "keychain-key");
        let metadata_key = head_metadata_key_for(&dir.secrets_path());
        let invalid_value =
            r#"{"format":"alchemist-fallback-metadata","revision":"bad","pending":[]}"#;
        let legacy = HashMap::from([
            ("other_account".to_string(), "legacy-other".to_string()),
            (metadata_key.clone(), invalid_value.to_string()),
        ]);
        save_secrets(&dir.secrets_path(), &legacy).expect("write legacy secrets");
        let store = store_for(&keychain, &dir);

        assert_eq!(
            store
                .get("other_account")
                .expect("lookup unrelated keychain key"),
            "keychain-key"
        );
        keychain.set_available(false);
        assert_eq!(
            store
                .get(&metadata_key)
                .expect("read invalid metadata-shaped credential"),
            invalid_value
        );
    }

    #[cfg(unix)]
    #[test]
    fn failed_fallback_save_keeps_previous_value_and_pending_record() {
        use std::os::unix::fs::PermissionsExt;

        let dir = TempDir::new();
        let keychain = FakeKeychain::new(false);
        let store = store_for(&keychain, &dir);
        store
            .store("test_account", "first-key")
            .expect("save first fallback key");
        let original_mode = fs::metadata(&dir.0)
            .expect("read temp dir metadata")
            .permissions()
            .mode();
        fs::set_permissions(&dir.0, fs::Permissions::from_mode(0o500))
            .expect("make temp dir read-only");
        let result = store.store("test_account", "second-key");
        fs::set_permissions(&dir.0, fs::Permissions::from_mode(original_mode & 0o7777))
            .expect("restore temp dir permissions");
        assert!(result.is_err());

        let raw = fs::read_to_string(dir.secrets_path()).expect("read fallback file");
        let flat: HashMap<String, String> =
            serde_json::from_str(&raw).expect("flat map stays readable");
        assert_eq!(
            flat.get("test_account").map(String::as_str),
            Some("first-key")
        );
        let loaded = load_fallback(&dir.secrets_path()).expect("load fallback");
        assert_eq!(
            loaded.entries.get("test_account").map(String::as_str),
            Some("first-key")
        );
        let pending = loaded.pending.get("test_account").expect("pending record");
        assert_eq!(pending.revision, 1);
        let expected_fingerprint = fallback_value_fingerprint("first-key");
        assert_eq!(
            pending.fingerprint.as_deref(),
            Some(expected_fingerprint.as_str())
        );
    }

    #[cfg(unix)]
    #[test]
    fn failed_save_keeps_base_pending_record_importable() {
        use std::os::unix::fs::PermissionsExt;

        let dir = TempDir::new();
        let keychain = FakeKeychain::new(true);
        keychain.insert("test_account", "keychain-key");
        let legacy = HashMap::from([
            ("test_account".to_string(), "earlier-offline-key".to_string()),
            (
                BASE_FALLBACK_METADATA_KEY.to_string(),
                r#"{"format":"alchemist-fallback-metadata","revision":1,"pending":{"test_account":1}}"#
                    .to_string(),
            ),
        ]);
        save_secrets(&dir.secrets_path(), &legacy).expect("write base fallback");
        save_revision(&revision_path_for(&dir.secrets_path()), 1).expect("write revision");
        let store = store_for(&keychain, &dir);
        keychain.set_available(false);
        let original_mode = fs::metadata(&dir.0)
            .expect("read temp dir metadata")
            .permissions()
            .mode();
        fs::set_permissions(&dir.0, fs::Permissions::from_mode(0o500))
            .expect("make temp dir read-only");
        let result = store.store("other_account", "other-key");
        fs::set_permissions(&dir.0, fs::Permissions::from_mode(original_mode & 0o7777))
            .expect("restore temp dir permissions");
        assert!(result.is_err());
        assert_eq!(
            load_revision(&revision_path_for(&dir.secrets_path())).expect("read revision"),
            1
        );
        let raw = fs::read_to_string(dir.secrets_path()).expect("read fallback file");
        let flat: HashMap<String, String> =
            serde_json::from_str(&raw).expect("flat map stays readable");
        assert_eq!(
            flat.get("test_account").map(String::as_str),
            Some("earlier-offline-key")
        );

        keychain.set_available(true);
        assert_eq!(
            store.get("test_account").expect("reconciled get"),
            "earlier-offline-key"
        );
        assert_eq!(
            keychain.get_stored("test_account").as_deref(),
            Some("earlier-offline-key")
        );
    }

    #[test]
    fn malformed_fingerprints_do_not_raise_store_revision() {
        let dir = TempDir::new();
        let keychain = FakeKeychain::new(false);
        let store = store_for(&keychain, &dir);
        let metadata_key = head_metadata_key_for(&dir.secrets_path());
        let bad_metadata = serde_json::json!({
            "format": FALLBACK_METADATA_FORMAT,
            "revision": u64::MAX,
            "pending": {"test_account": u64::MAX},
            "fingerprints": {"test_account": "not-a-fingerprint"},
        })
        .to_string();
        let legacy = HashMap::from([
            ("test_account".to_string(), "fallback-key".to_string()),
            (metadata_key.clone(), bad_metadata.clone()),
        ]);
        save_secrets(&dir.secrets_path(), &legacy).expect("write bad head metadata");
        assert_eq!(
            store.get("test_account").expect("read fallback key"),
            "fallback-key"
        );
        assert_eq!(
            store
                .get(&metadata_key)
                .expect("metadata-looking entry stays a credential"),
            bad_metadata
        );
        store
            .store("other_account", "other-key")
            .expect("save succeeds without revision overflow");
        let loaded = load_fallback(&dir.secrets_path()).expect("load fallback");
        assert_eq!(loaded.revision, 1);
        assert_eq!(
            loaded.entries.get("test_account").map(String::as_str),
            Some("fallback-key")
        );
        assert_eq!(
            loaded.entries.get(&metadata_key).map(String::as_str),
            Some(bad_metadata.as_str())
        );

        let envelope_dir = TempDir::new();
        let envelope_keychain = FakeKeychain::new(false);
        let envelope_store = store_for(&envelope_keychain, &envelope_dir);
        let envelope = serde_json::json!({
            "version": 2,
            "entries": {"test_account": "fallback-key"},
            "pending": {
                "test_account": {
                    "revision": u64::MAX,
                    "fingerprint": "not-a-fingerprint",
                }
            },
        });
        fs::write(envelope_dir.secrets_path(), envelope.to_string())
            .expect("write versioned envelope");
        envelope_store
            .store("other_account", "other-key")
            .expect("save succeeds despite malformed versioned fingerprint");
        let loaded = load_fallback(&envelope_dir.secrets_path()).expect("load rewritten fallback");
        assert_eq!(
            loaded.entries.get("test_account").map(String::as_str),
            Some("fallback-key")
        );
        assert_eq!(
            loaded.entries.get("other_account").map(String::as_str),
            Some("other-key")
        );
    }

    #[test]
    fn rejects_saving_reserved_metadata_account_name() {
        let dir = TempDir::new();
        let keychain = FakeKeychain::new(false);
        let store = store_for(&keychain, &dir);

        let error = store
            .store(BASE_FALLBACK_METADATA_KEY, "sk-test")
            .expect_err("reserved account name rejected");
        assert!(error.contains("reserved account name"));
        let metadata_key = head_metadata_key_for(&dir.secrets_path());
        assert!(store.store(&metadata_key, "sk-test").is_err());
        assert!(!dir.secrets_path().exists());
        assert!(keychain.get_stored(BASE_FALLBACK_METADATA_KEY).is_none());

        let legacy = HashMap::from([(
            BASE_FALLBACK_METADATA_KEY.to_string(),
            "legacy-value".to_string(),
        )]);
        save_secrets(&dir.secrets_path(), &legacy).expect("write legacy entry");
        store
            .store(BASE_FALLBACK_METADATA_KEY, "   ")
            .expect("blank save deletes legacy entry");
        assert!(!dir.secrets_path().exists());
    }

    #[test]
    fn preserves_overwritten_pending_value_after_base_rollback_rewrite() {
        let dir = TempDir::new();
        let keychain = FakeKeychain::new(true);
        keychain.insert("test_account", "keychain-key");
        let legacy = HashMap::from([
            ("test_account".to_string(), "overwritten-offline-key".to_string()),
            ("other_account".to_string(), "unrelated-offline-key".to_string()),
            (
                BASE_FALLBACK_METADATA_KEY.to_string(),
                r#"{"format":"alchemist-fallback-metadata","revision":2,"pending":{"test_account":1,"other_account":2}}"#
                    .to_string(),
            ),
        ]);
        save_secrets(&dir.secrets_path(), &legacy).expect("write base fallback");
        save_revision(&revision_path_for(&dir.secrets_path()), 2).expect("write revision");
        let store = store_for(&keychain, &dir);

        assert_eq!(
            store.get("test_account").expect("lookup uses keychain key"),
            "keychain-key"
        );
        assert_eq!(
            keychain.get_stored("test_account").as_deref(),
            Some("keychain-key")
        );
        let remaining = load_secrets(&dir.secrets_path()).expect("load preserved fallback");
        assert_eq!(
            remaining.get("test_account").map(String::as_str),
            Some("overwritten-offline-key")
        );
        let loaded = load_fallback(&dir.secrets_path()).expect("load fallback metadata");
        assert_eq!(
            loaded
                .pending
                .get("test_account")
                .map(|entry| entry.revision),
            Some(1)
        );
    }

    #[cfg(unix)]
    #[test]
    fn keychain_marker_stays_compatible_with_older_numeric_reader() {
        use std::os::unix::fs::PermissionsExt;

        let dir = TempDir::new();
        let keychain = FakeKeychain::new(true);
        keychain.insert("test_account", "older-key");
        let store = store_for(&keychain, &dir);
        keychain.set_available(false);
        store
            .store("test_account", "fallback-key")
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

        assert_eq!(
            keychain
                .get_metadata_value(KEYCHAIN_METADATA_SERVICE, "test_account")
                .as_deref(),
            Some("1")
        );
        let fingerprint = keychain
            .get_metadata_value(KEYCHAIN_METADATA_FINGERPRINT_SERVICE, "test_account")
            .expect("fingerprint marker");
        assert_eq!(
            parse_marker_fingerprint(&fingerprint).map(|(revision, _)| revision),
            Some(1)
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
    fn preserves_conflicting_legacy_fallback_without_pending_save() {
        let dir = TempDir::new();
        let keychain = FakeKeychain::new(true);
        keychain.insert("test_account", "keychain-key");
        let legacy = HashMap::from([
            ("test_account".to_string(), "legacy-key".to_string()),
            ("other_account".to_string(), "keep".to_string()),
        ]);
        save_secrets(&dir.secrets_path(), &legacy).expect("write conflicting key");
        let store = store_for(&keychain, &dir);

        assert_eq!(store.get("test_account").expect("get"), "keychain-key");
        assert_eq!(
            store
                .get_optional("test_account")
                .expect("presence check does not delete"),
            Some("keychain-key".to_string())
        );
        assert_eq!(
            keychain.get_stored("test_account").as_deref(),
            Some("keychain-key")
        );
        let remaining = load_secrets(&dir.secrets_path()).expect("load preserved fallback");
        assert_eq!(
            remaining.get("test_account").map(String::as_str),
            Some("legacy-key")
        );
        assert_eq!(
            remaining.get("other_account").map(String::as_str),
            Some("keep")
        );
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
    fn promotes_newer_pending_key_when_fingerprint_marker_read_fails() {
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
        keychain.fail_fingerprint_get();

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
    fn preserves_fallback_overwritten_by_older_app_after_keychain_marker() {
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

        // An older app edits the flat fallback map directly and leaves the
        // embedded pending record unchanged.
        let mut older_entries: HashMap<String, String> = serde_json::from_str(
            &fs::read_to_string(dir.secrets_path()).expect("read flat fallback map"),
        )
        .expect("older reader parses flat string map");
        older_entries.insert(
            "test_account".to_string(),
            "older-app-offline-key".to_string(),
        );
        save_secrets(&dir.secrets_path(), &older_entries).expect("older app save");

        assert_eq!(
            store.get("test_account").expect("lookup uses keychain key"),
            "new-keychain-key"
        );
        assert_eq!(
            keychain.get_stored("test_account").as_deref(),
            Some("new-keychain-key")
        );
        let remaining = load_secrets(&dir.secrets_path()).expect("load preserved fallback");
        assert_eq!(
            remaining.get("test_account").map(String::as_str),
            Some("older-app-offline-key")
        );
        let loaded = load_fallback(&dir.secrets_path()).expect("load pending metadata");
        assert_eq!(
            loaded
                .pending
                .get("test_account")
                .map(|entry| entry.revision),
            Some(1)
        );
    }

    #[test]
    fn preserves_older_app_overwrite_of_pending_fallback() {
        let dir = TempDir::new();
        let keychain = FakeKeychain::new(false);
        let store = store_for(&keychain, &dir);

        store
            .store("test_account", "head-offline-key")
            .expect("save fallback key");
        let mut older_entries: HashMap<String, String> = serde_json::from_str(
            &fs::read_to_string(dir.secrets_path()).expect("read flat fallback map"),
        )
        .expect("older reader parses flat string map");
        older_entries.insert("test_account".to_string(), "older-app-key".to_string());
        save_secrets(&dir.secrets_path(), &older_entries).expect("older app save");

        keychain.insert("test_account", "keychain-key");
        keychain.set_available(true);
        assert_eq!(
            store.get("test_account").expect("lookup uses keychain key"),
            "keychain-key"
        );
        let remaining = load_secrets(&dir.secrets_path()).expect("load preserved fallback");
        assert_eq!(
            remaining.get("test_account").map(String::as_str),
            Some("older-app-key")
        );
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

    #[test]
    fn saving_another_account_preserves_imported_base_authority() {
        let dir = TempDir::new();
        let keychain = FakeKeychain::new(true);
        keychain.insert("test_account", "keychain-key");
        let legacy = HashMap::from([
            ("test_account".to_string(), "base-offline-key".to_string()),
            (
                BASE_FALLBACK_METADATA_KEY.to_string(),
                r#"{"format":"alchemist-fallback-metadata","revision":1,"pending":{"test_account":1}}"#
                    .to_string(),
            ),
        ]);
        save_secrets(&dir.secrets_path(), &legacy).expect("write base fallback");
        save_revision(&revision_path_for(&dir.secrets_path()), 1).expect("write revision");
        let store = store_for(&keychain, &dir);

        keychain.set_available(false);
        store
            .store("other_account", "other-key")
            .expect("save other account offline");
        let raw = fs::read_to_string(dir.secrets_path()).expect("read head metadata");
        let flat: HashMap<String, String> = serde_json::from_str(&raw).expect("flat map");
        let metadata_key = head_metadata_key_for(&dir.secrets_path());
        let metadata: serde_json::Value =
            serde_json::from_str(flat.get(&metadata_key).expect("head metadata key"))
                .expect("metadata json");
        assert!(metadata.pointer("/fingerprints/test_account").is_none());
        assert_eq!(
            metadata
                .get("authoritative")
                .and_then(serde_json::Value::as_array)
                .map(Vec::len),
            Some(1)
        );

        keychain.set_available(true);
        assert_eq!(
            store.get("test_account").expect("lookup imported key"),
            "base-offline-key"
        );
        assert_eq!(
            keychain.get_stored("test_account").as_deref(),
            Some("base-offline-key")
        );
    }

    #[cfg(unix)]
    #[test]
    fn failed_sidecar_persist_keeps_fallback_before_removal() {
        let dir = TempDir::new();
        let keychain = FakeKeychain::new(false);
        let store = store_for(&keychain, &dir);
        store
            .store("test_account", "offline-key")
            .expect("save fallback key");
        let revision_path = revision_path_for(&dir.secrets_path());
        assert_eq!(load_revision(&revision_path).expect("read revision"), 1);
        fs::remove_file(&revision_path).expect("remove revision file");
        fs::create_dir(&revision_path).expect("create directory at revision path");

        let error = store.delete("test_account").unwrap_err();
        assert!(
            error.contains("Failed to replace secrets file"),
            "unexpected error: {}",
            error
        );
        assert!(dir.secrets_path().exists());
        let loaded = load_fallback(&dir.secrets_path()).expect("load retained fallback");
        assert_eq!(
            loaded.entries.get("test_account").map(String::as_str),
            Some("offline-key")
        );
        assert_eq!(loaded.revision, 1);
        fs::remove_dir(&revision_path).expect("remove blocking directory");
    }

    #[test]
    fn orphan_pending_records_do_not_raise_store_revision() {
        let dir = TempDir::new();
        let keychain = FakeKeychain::new(false);
        let store = store_for(&keychain, &dir);
        let metadata_key = head_metadata_key_for(&dir.secrets_path());
        let metadata = serde_json::json!({
            "format": FALLBACK_METADATA_FORMAT,
            "revision": 1,
            "pending": {"test_account": 1, "orphan_account": u64::MAX},
            "fingerprints": {
                "test_account": fallback_value_fingerprint("fallback-key"),
                "orphan_account": fallback_value_fingerprint("missing-key"),
            },
            "authoritative": [],
        })
        .to_string();
        let legacy = HashMap::from([
            ("test_account".to_string(), "fallback-key".to_string()),
            (metadata_key.clone(), metadata),
        ]);
        save_secrets(&dir.secrets_path(), &legacy).expect("write head metadata");
        let loaded = load_fallback(&dir.secrets_path()).expect("load fallback");
        assert_eq!(loaded.revision, 1);
        assert_eq!(
            loaded.entries.get("test_account").map(String::as_str),
            Some("fallback-key")
        );
        assert!(!loaded.entries.contains_key(&metadata_key));
        assert_eq!(
            loaded
                .pending
                .get("test_account")
                .map(|entry| entry.revision),
            Some(1)
        );
        assert!(!loaded.pending.contains_key("orphan_account"));

        store
            .store("other_account", "other-key")
            .expect("save without revision overflow");
        let rewritten = load_fallback(&dir.secrets_path()).expect("reload fallback");
        assert_eq!(rewritten.revision, 2);
    }

    #[test]
    fn legacy_account_with_base_metadata_like_suffix_stays_credential() {
        let dir = TempDir::new();
        let legacy_account = "__alchemist_fallback_metadata_v1_notes";
        let metadata_like_value = r#"{"format":"alchemist-fallback-metadata","revision":1,"pending":{"other_account":1}}"#;
        let legacy = HashMap::from([
            (legacy_account.to_string(), metadata_like_value.to_string()),
            ("other_account".to_string(), "offline-key".to_string()),
        ]);
        save_secrets(&dir.secrets_path(), &legacy).expect("write legacy secrets");
        save_revision(&revision_path_for(&dir.secrets_path()), 1).expect("write revision");
        let keychain = FakeKeychain::new(false);
        let store = store_for(&keychain, &dir);

        let loaded = load_fallback(&dir.secrets_path()).expect("load fallback");
        assert_eq!(
            loaded.entries.get(legacy_account).map(String::as_str),
            Some(metadata_like_value)
        );
        assert!(loaded.pending.is_empty());
        assert_eq!(
            store.get(legacy_account).expect("read legacy account"),
            metadata_like_value
        );
        store
            .store("third_account", "third-key")
            .expect("save beside legacy account");
        let loaded = load_secrets(&dir.secrets_path()).expect("reload secrets");
        assert_eq!(
            loaded.get(legacy_account).map(String::as_str),
            Some(metadata_like_value)
        );
    }

    #[cfg(unix)]
    #[test]
    fn pending_metadata_survives_home_directory_alias() {
        use std::os::unix::fs::symlink;

        let dir = TempDir::new();
        let alias = dir.0.with_file_name(format!(
            "{}-alias-{}",
            dir.0
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("secrets"),
            uuid::Uuid::new_v4().simple()
        ));
        symlink(&dir.0, &alias).expect("create directory alias");
        let keychain = FakeKeychain::new(false);
        let real_store = store_for(&keychain, &dir);
        real_store
            .store("test_account", "offline-key")
            .expect("save offline through real path");

        let alias_path = alias.join("secrets.json");
        let alias_store = SecretStore::new(keychain.clone(), alias_path.clone());
        keychain.insert("test_account", "keychain-key");
        keychain.set_available(true);
        assert_eq!(
            alias_store
                .get("test_account")
                .expect("lookup through alias"),
            "offline-key"
        );
        assert_eq!(
            keychain.get_stored("test_account").as_deref(),
            Some("offline-key")
        );
        assert!(!alias_path.exists());
        fs::remove_file(&alias).expect("remove directory alias");
    }

    #[cfg(unix)]
    #[test]
    fn recognizes_legacy_path_derived_metadata_key_from_other_spelling() {
        use std::os::unix::fs::symlink;

        let dir = TempDir::new();
        let alias = dir.0.with_file_name(format!(
            "{}-alias-{}",
            dir.0
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("secrets"),
            uuid::Uuid::new_v4().simple()
        ));
        symlink(&dir.0, &alias).expect("create directory alias");
        let legacy_key = legacy_head_metadata_key_for(&alias.join("secrets.json"));
        let metadata = serde_json::json!({
            "format": FALLBACK_METADATA_FORMAT,
            "revision": 1,
            "pending": {"test_account": 1},
            "fingerprints": {
                "test_account": fallback_value_fingerprint("offline-key"),
            },
        })
        .to_string();
        let legacy = HashMap::from([
            ("test_account".to_string(), "offline-key".to_string()),
            (legacy_key, metadata),
        ]);
        save_secrets(&dir.secrets_path(), &legacy).expect("write legacy head metadata");
        save_revision(&revision_path_for(&dir.secrets_path()), 1).expect("write revision");
        let keychain = FakeKeychain::new(true);
        keychain.insert("test_account", "keychain-key");
        let store = store_for(&keychain, &dir);

        assert_eq!(
            store.get("test_account").expect("lookup legacy metadata"),
            "offline-key"
        );
        fs::remove_file(&alias).expect("remove directory alias");
    }
}
