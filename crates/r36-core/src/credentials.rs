use std::fmt;
use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::screenscraper::{ScraperCredentials, resolve_developer_credentials};

const SECRET_TOOL: &str = "secret-tool";
const SECRET_LABEL: &str = "R36Tools ScreenScraper";
const SECRET_ATTRIBUTES: &[&str] = &["service", "com.r36tools.app", "account", "screenscraper"];
const MAX_STORE_ERROR_CHARS: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CredentialStorage {
    None,
    Keyring,
    Session,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CredentialStatus {
    pub configured: bool,
    pub storage: CredentialStorage,
    pub username: Option<String>,
    pub developer_credentials_configured: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CredentialSaveOutcome {
    pub status: CredentialStatus,
    pub persisted: bool,
    pub warning: Option<String>,
}

pub trait SecretStore: Send + Sync {
    fn get(&self) -> std::result::Result<Option<String>, String>;
    fn set(&self, value: &str) -> std::result::Result<(), String>;
    fn delete(&self) -> std::result::Result<(), String>;
}

#[derive(Debug, Default)]
pub struct SecretToolStore;

impl SecretToolStore {
    pub fn new() -> Self {
        Self
    }

    fn run(
        &self,
        operation: SecretOperation,
        args: &[&str],
        input: Option<&str>,
    ) -> std::result::Result<String, String> {
        let mut command = Command::new(SECRET_TOOL);
        command.args(args);
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        if input.is_some() {
            command.stdin(Stdio::piped());
        } else {
            command.stdin(Stdio::null());
        }

        let mut child = command.spawn().map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                "secret-tool is not available on this system".to_string()
            } else {
                format!("could not run secret-tool: {error}")
            }
        })?;

        if let Some(input) = input
            && let Some(mut stdin) = child.stdin.take()
        {
            let _ = stdin.write_all(input.as_bytes());
        }

        let output = child
            .wait_with_output()
            .map_err(|error| format!("could not run secret-tool: {error}"))?;

        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        evaluate_exit(operation, output.status.success(), &stdout, &stderr)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SecretOperation {
    Lookup,
    Store,
    Clear,
}

/// Pure result handling for `secret-tool` runs.
///
/// Only `lookup` may treat a nonzero exit with empty stderr as "no secret stored"
/// (its documented not-found behavior); `store`/`clear` failures are always errors.
fn evaluate_exit(
    operation: SecretOperation,
    success: bool,
    stdout: &str,
    stderr: &str,
) -> std::result::Result<String, String> {
    if success {
        return Ok(stdout.to_string());
    }
    let stderr = stderr.trim();
    if stderr.is_empty() {
        if operation == SecretOperation::Lookup {
            return Ok(String::new());
        }
        return Err("secret-tool failed without an error message".to_string());
    }
    Err(sanitize_message(stderr))
}

impl SecretStore for SecretToolStore {
    fn get(&self) -> std::result::Result<Option<String>, String> {
        let mut args = vec!["lookup"];
        args.extend_from_slice(SECRET_ATTRIBUTES);
        let output = self.run(SecretOperation::Lookup, &args, None)?;
        let trimmed = output.trim();
        if trimmed.is_empty() {
            Ok(None)
        } else {
            Ok(Some(trimmed.to_string()))
        }
    }

    fn set(&self, value: &str) -> std::result::Result<(), String> {
        let mut args = vec!["store", "--label", SECRET_LABEL];
        args.extend_from_slice(SECRET_ATTRIBUTES);
        self.run(SecretOperation::Store, &args, Some(value))?;
        Ok(())
    }

    fn delete(&self) -> std::result::Result<(), String> {
        let mut args = vec!["clear"];
        args.extend_from_slice(SECRET_ATTRIBUTES);
        self.run(SecretOperation::Clear, &args, None)?;
        Ok(())
    }
}

#[derive(Clone)]
struct StoredCredentials {
    credentials: ScraperCredentials,
    storage: CredentialStorage,
}

pub struct CredentialManager {
    store: Box<dyn SecretStore>,
    session: Mutex<Option<StoredCredentials>>,
    last_warning: Mutex<Option<String>>,
}

impl CredentialManager {
    pub fn new(store: Box<dyn SecretStore>) -> Self {
        Self {
            store,
            session: Mutex::new(None),
            last_warning: Mutex::new(None),
        }
    }

    fn lock<T, R>(&self, mutex: &Mutex<T>, action: impl FnOnce(&mut T) -> R) -> R {
        let mut guard = mutex
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        action(&mut guard)
    }

    fn set_warning(&self, message: String) {
        self.lock(&self.last_warning, |warning| *warning = Some(message));
    }

    fn cache_session(&self, credentials: ScraperCredentials, storage: CredentialStorage) {
        self.lock(&self.session, |session| {
            *session = Some(StoredCredentials {
                credentials,
                storage,
            });
        });
    }

    pub fn save(
        &self,
        credentials: &ScraperCredentials,
    ) -> std::result::Result<CredentialSaveOutcome, String> {
        let mut credentials = credentials.clone();
        credentials.username = credentials.username.trim().to_string();
        credentials.dev_id = credentials
            .dev_id
            .as_ref()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        credentials.dev_password = credentials
            .dev_password
            .as_ref()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());

        if credentials.dev_id.is_some() != credentials.dev_password.is_some() {
            return Err(
                "Developer credentials require both an ID and a password, or leave both empty."
                    .to_string(),
            );
        }

        let payload = serde_json::to_string(&credentials)
            .map_err(|error| format!("could not serialize credentials: {error}"))?;

        let (persisted, storage, warning) = match self.store.set(&payload) {
            Ok(()) => (true, CredentialStorage::Keyring, None),
            Err(error) => (
                false,
                CredentialStorage::Session,
                Some(format!(
                    "Credentials kept for this session only: {}",
                    sanitize_message(&error)
                )),
            ),
        };

        self.cache_session(credentials.clone(), storage);
        let status = self.status_for(Some(&credentials), storage);
        Ok(CredentialSaveOutcome {
            status,
            persisted,
            warning,
        })
    }

    pub fn load(&self) -> Option<ScraperCredentials> {
        if let Some(stored) = self
            .lock(&self.session, |session| session.clone())
            .map(|stored| stored.credentials)
        {
            return Some(stored);
        }

        let payload = match self.store.get() {
            Ok(Some(payload)) => payload,
            Ok(None) => return None,
            Err(error) => {
                self.set_warning(sanitize_message(&error));
                return None;
            }
        };

        match serde_json::from_str::<ScraperCredentials>(&payload) {
            Ok(credentials) => {
                self.cache_session(credentials.clone(), CredentialStorage::Keyring);
                Some(credentials)
            }
            Err(_) => {
                self.set_warning(
                    "Stored ScreenScraper credentials could not be read. Save them again."
                        .to_string(),
                );
                None
            }
        }
    }

    pub fn clear(&self) {
        self.lock(&self.session, |session| *session = None);
        if let Err(error) = self.store.delete() {
            self.set_warning(sanitize_message(&error));
        }
    }

    pub fn status(&self) -> CredentialStatus {
        let cached = self.lock(&self.session, |session| session.clone());
        let (credentials, storage) = match cached {
            Some(stored) => (Some(stored.credentials), stored.storage),
            None => match self.store.get() {
                Ok(Some(payload)) => match serde_json::from_str::<ScraperCredentials>(&payload) {
                    Ok(credentials) => {
                        self.cache_session(credentials.clone(), CredentialStorage::Keyring);
                        (Some(credentials), CredentialStorage::Keyring)
                    }
                    Err(_) => {
                        self.set_warning(
                            "Stored ScreenScraper credentials could not be read. Save them again."
                                .to_string(),
                        );
                        (None, CredentialStorage::None)
                    }
                },
                Ok(None) => (None, CredentialStorage::None),
                Err(error) => {
                    self.set_warning(sanitize_message(&error));
                    (None, CredentialStorage::None)
                }
            },
        };
        self.status_for(credentials.as_ref(), storage)
    }

    pub fn resolve(&self) -> Option<ScraperCredentials> {
        let mut credentials = self.load()?;
        if (credentials.dev_id.is_none() || credentials.dev_password.is_none())
            && let Some((dev_id, dev_password)) =
                resolve_developer_credentials(&credentials, &|key| std::env::var(key).ok())
        {
            credentials.dev_id = Some(dev_id);
            credentials.dev_password = Some(dev_password);
        }
        Some(credentials)
    }

    pub fn last_warning(&self) -> Option<String> {
        self.lock(&self.last_warning, |warning| warning.clone())
    }

    fn status_for(
        &self,
        credentials: Option<&ScraperCredentials>,
        storage: CredentialStorage,
    ) -> CredentialStatus {
        let configured = credentials
            .map(|creds| creds.is_configured())
            .unwrap_or(false);
        let username = credentials
            .map(|creds| creds.username.trim().to_string())
            .filter(|username| !username.is_empty());
        let developer_credentials_configured = credentials
            .map(|creds| {
                resolve_developer_credentials(creds, &|key| std::env::var(key).ok()).is_some()
            })
            .unwrap_or_else(env_developer_credentials_present);
        CredentialStatus {
            configured,
            storage,
            username,
            developer_credentials_configured,
        }
    }
}

fn env_developer_credentials_present() -> bool {
    let dev_id = std::env::var(crate::screenscraper::DEVID_ENV_VAR)
        .ok()
        .filter(|value| !value.trim().is_empty());
    let dev_password = std::env::var(crate::screenscraper::DEVPASSWORD_ENV_VAR)
        .ok()
        .filter(|value| !value.trim().is_empty());
    dev_id.is_some() && dev_password.is_some()
}

fn sanitize_message(message: &str) -> String {
    let mut sanitized: String = message.trim().chars().take(MAX_STORE_ERROR_CHARS).collect();
    if message.trim().chars().count() > MAX_STORE_ERROR_CHARS {
        sanitized.push('…');
    }
    if sanitized.is_empty() {
        sanitized = "unknown secret-tool error".to_string();
    }
    sanitized
}

/// In-memory secret store for tests.
#[derive(Default)]
pub struct MemoryStore {
    value: Mutex<Option<String>>,
}

impl Clone for MemoryStore {
    fn clone(&self) -> Self {
        let guard = self
            .value
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Self {
            value: Mutex::new(guard.clone()),
        }
    }
}

impl MemoryStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn preset(&self, value: Option<String>) {
        let mut guard = self
            .value
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = value;
    }
}

impl SecretStore for MemoryStore {
    fn get(&self) -> std::result::Result<Option<String>, String> {
        let guard = self
            .value
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Ok(guard.clone())
    }

    fn set(&self, value: &str) -> std::result::Result<(), String> {
        let mut guard = self
            .value
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = Some(value.to_string());
        Ok(())
    }

    fn delete(&self) -> std::result::Result<(), String> {
        let mut guard = self
            .value
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = None;
        Ok(())
    }
}

/// Secret store that always fails, used to exercise the session-only fallback.
impl<T: SecretStore + ?Sized> SecretStore for std::sync::Arc<T> {
    fn get(&self) -> std::result::Result<Option<String>, String> {
        (**self).get()
    }

    fn set(&self, value: &str) -> std::result::Result<(), String> {
        (**self).set(value)
    }

    fn delete(&self) -> std::result::Result<(), String> {
        (**self).delete()
    }
}

#[derive(Debug)]
pub struct FailingStore {
    message: String,
}

impl FailingStore {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl SecretStore for FailingStore {
    fn get(&self) -> std::result::Result<Option<String>, String> {
        Err(self.message.clone())
    }

    fn set(&self, _value: &str) -> std::result::Result<(), String> {
        Err(self.message.clone())
    }

    fn delete(&self) -> std::result::Result<(), String> {
        Err(self.message.clone())
    }
}

impl fmt::Debug for CredentialManager {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CredentialManager")
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credential_storage_serde_uses_snake_case() {
        assert_eq!(
            serde_json::to_string(&CredentialStorage::Keyring).unwrap(),
            "\"keyring\""
        );
        assert_eq!(
            serde_json::to_string(&CredentialStorage::None).unwrap(),
            "\"none\""
        );
        assert_eq!(
            serde_json::to_string(&CredentialStorage::Session).unwrap(),
            "\"session\""
        );
    }

    #[test]
    fn memory_store_roundtrips() {
        let store = MemoryStore::new();
        assert_eq!(store.get().unwrap(), None);
        store.set("payload").unwrap();
        assert_eq!(store.get().unwrap(), Some("payload".to_string()));
        store.delete().unwrap();
        assert_eq!(store.get().unwrap(), None);
    }

    #[test]
    fn failing_store_reports_errors() {
        let store = FailingStore::new("keyring unavailable");
        assert!(store.get().is_err());
        assert!(store.set("x").is_err());
        assert!(store.delete().is_err());
    }

    #[test]
    fn lookup_not_found_maps_to_empty_success() {
        assert_eq!(
            evaluate_exit(SecretOperation::Lookup, false, "", ""),
            Ok(String::new())
        );
    }

    #[test]
    fn lookup_failure_with_stderr_maps_to_err() {
        assert!(evaluate_exit(SecretOperation::Lookup, false, "", "cannot connect").is_err());
    }

    #[test]
    fn store_and_clear_failures_are_always_errors() {
        assert_eq!(
            evaluate_exit(SecretOperation::Store, false, "", ""),
            Err("secret-tool failed without an error message".to_string())
        );
        assert!(evaluate_exit(SecretOperation::Clear, false, "", "").is_err());
        assert!(evaluate_exit(SecretOperation::Store, false, "", "invalid label").is_err());
        assert!(evaluate_exit(SecretOperation::Clear, false, "", "denied").is_err());
    }

    #[test]
    fn success_returns_stdout_for_every_operation() {
        assert_eq!(
            evaluate_exit(SecretOperation::Lookup, true, "secret\n", ""),
            Ok("secret\n".to_string())
        );
        assert_eq!(
            evaluate_exit(SecretOperation::Store, true, "", ""),
            Ok(String::new())
        );
        assert_eq!(
            evaluate_exit(SecretOperation::Clear, true, "", ""),
            Ok(String::new())
        );
    }

    #[test]
    fn sanitize_message_truncates() {
        let long = "x".repeat(500);
        let sanitized = sanitize_message(&long);
        assert_eq!(sanitized.chars().count(), MAX_STORE_ERROR_CHARS + 1);
        assert!(sanitized.ends_with('…'));
        assert_eq!(sanitize_message("  "), "unknown secret-tool error");
    }
}
