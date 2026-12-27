use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use std::time::{Duration, Instant};

use chrono::{SecondsFormat, Utc};
use r36_core::credentials::CredentialStorage;
use r36_core::error::CoreError;
use r36_core::gamelist::MetadataFields;
use r36_core::library::scan_library;
use r36_core::logs::{LogEntry, LogLevel};
use r36_core::metadata::{
    MetadataApplyResult, MetadataPlan, apply_metadata_plan as apply_plan, build_metadata_plan,
    read_rom_metadata,
};
use r36_core::model::LibraryInventory;
use r36_core::scraper_cache::ScraperCache;
use r36_core::screenscraper::{
    ScraperCredentials, ScreenScraperClient, SystemClock, UreqTransport,
};
use r36_core::settings::AppSettings;
use serde::{Deserialize, Serialize};
use tauri::State;

use crate::state::{AppState, PendingMetadataPlan};

const DEFAULT_LOG_LIMIT: usize = 500;
const MAX_LOG_LIMIT: usize = 2000;
const MAX_LOG_CATEGORY_CHARS: usize = 64;
const MAX_LOG_MESSAGE_CHARS: usize = 500;
const MAX_LOG_DETAILS_CHARS: usize = 8000;

/// How long a stored metadata preview stays applicable.
const PLAN_TTL: Duration = Duration::from_secs(15 * 60);
/// How long pending previews may linger in memory before being pruned.
const PLAN_PRUNE_TTL: Duration = Duration::from_secs(30 * 60);
/// Optional QA/dev override pointing the ScreenScraper client at a test server.
const BASE_URL_ENV_VAR: &str = "R36TOOLS_SCREENSCRAPER_BASE_URL";

#[derive(Debug, Clone, Serialize)]
pub struct LogSnapshot {
    pub path: String,
    pub entries: Vec<LogEntry>,
}

#[tauri::command]
pub fn get_settings(state: State<'_, AppState>) -> AppSettings {
    let settings = match state.settings.load() {
        Ok(settings) => settings,
        Err(error) => {
            state.logger.warn(
                "settings",
                "Failed to load settings",
                Some(&error.to_string()),
            );
            AppSettings::default()
        }
    };
    state.logger.debug(
        "settings",
        "Loaded settings",
        Some(&format!(
            "recent_libraries={}",
            settings.recent_libraries.len()
        )),
    );
    settings
}

#[tauri::command]
pub async fn open_library(
    path: String,
    state: State<'_, AppState>,
) -> Result<LibraryInventory, String> {
    let trimmed = path.trim().to_string();
    if trimmed.is_empty() {
        let message = "Library path cannot be empty".to_string();
        state.logger.error(
            "library",
            "Failed to open library",
            Some(&format!("path={trimmed:?} error={message}")),
        );
        return Err(message);
    }

    let state = state.inner().clone();
    let root = PathBuf::from(&trimmed);
    state.logger.info(
        "library",
        "Opening library",
        Some(&format!("path={trimmed}")),
    );
    let started = Instant::now();

    let scan_result = tauri::async_runtime::spawn_blocking(move || scan_library(&root)).await;

    let inventory = match scan_result {
        Ok(Ok(inventory)) => inventory,
        Ok(Err(error)) => {
            let message = error.to_string();
            state.logger.error(
                "library",
                "Failed to open library",
                Some(&format!("path={trimmed} error={message}")),
            );
            return Err(message);
        }
        Err(error) => {
            let message = format!("Library scan task failed: {error}");
            state.logger.error(
                "library",
                "Failed to open library",
                Some(&format!("path={trimmed} error={message}")),
            );
            return Err(message);
        }
    };

    let duration_ms = started.elapsed().as_millis();
    let incomplete = inventory
        .systems
        .iter()
        .flat_map(|system| system.roms.iter())
        .filter(|rom| rom.incomplete)
        .count();
    state.logger.info(
        "library",
        "Library opened",
        Some(&format!(
            "systems={} roms={} incomplete={} bytes={} duration_ms={}",
            inventory.systems.len(),
            inventory.total_roms,
            incomplete,
            inventory.total_size_bytes,
            duration_ms
        )),
    );

    let mut settings = match state.settings.load() {
        Ok(settings) => settings,
        Err(error) => {
            state.logger.warn(
                "settings",
                "Failed to load settings",
                Some(&error.to_string()),
            );
            AppSettings::default()
        }
    };
    let now = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
    settings.remember_library(&inventory.root, &inventory.name, &now);
    if let Err(error) = state.settings.save(&settings) {
        state.logger.warn(
            "settings",
            "Failed to save settings",
            Some(&error.to_string()),
        );
    }

    Ok(inventory)
}

#[tauri::command]
pub fn get_logs(limit: Option<usize>, state: State<'_, AppState>) -> Result<LogSnapshot, String> {
    let limit = clamp_log_limit(limit);
    let entries = state
        .logger
        .read_recent(limit)
        .map_err(|error| format!("Failed to read logs: {error}"))?;
    Ok(LogSnapshot {
        path: state.logger.current_path().to_string_lossy().into_owned(),
        entries,
    })
}

#[tauri::command]
pub fn log_event(
    level: LogLevel,
    category: String,
    message: String,
    details: Option<String>,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let (category, message, details) = sanitize_log_event(category, message, details);
    state
        .logger
        .log(level, &category, &message, details.as_deref());
    Ok(())
}

// ---------------------------------------------------------------------------
// Phase 2: ScreenScraper credentials, cache and metadata commands
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScreenScraperStatusDto {
    pub configured: bool,
    pub storage: CredentialStorage,
    pub username: Option<String>,
    pub developer_credentials_configured: bool,
    pub cache_dir: String,
    pub cache_size_bytes: u64,
    pub cache_entries: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConnectionTestResult {
    pub ok: bool,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RomMetadataInfo {
    pub game_found: bool,
    pub fields: MetadataFields,
    pub gamelist_path: String,
}

fn scraper_cache_dir(state: &AppState) -> PathBuf {
    state.paths.screenscraper_cache_dir()
}

/// Builds the ScreenScraper client with the shared cache directory and logger.
///
/// QA/dev override: the `R36TOOLS_SCREENSCRAPER_BASE_URL` environment variable
/// reroutes every ScreenScraper API call to a local test server. It is honored
/// only when it starts with `http://` or `https://`. The value is never logged:
/// query strings built with it may carry credentials.
fn make_client(state: &AppState) -> ScreenScraperClient {
    let client = ScreenScraperClient::new(
        scraper_cache_dir(state),
        Arc::new(UreqTransport::default()),
        Arc::new(SystemClock),
    )
    .with_logger(state.logger.clone());
    match base_url_override() {
        Some(base_url) => client.with_base_url(base_url),
        None => client,
    }
}

/// Pure lookup of the optional QA base URL override.
fn base_url_override() -> Option<String> {
    let value = std::env::var(BASE_URL_ENV_VAR).ok()?;
    let trimmed = value.trim();
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        Some(trimmed.to_string())
    } else {
        None
    }
}

fn storage_label(storage: CredentialStorage) -> &'static str {
    match storage {
        CredentialStorage::Keyring => "keyring",
        CredentialStorage::Session => "session",
        CredentialStorage::None => "none",
    }
}

fn status_dto(state: &AppState) -> ScreenScraperStatusDto {
    let status = state.credentials.status();
    let cache = ScraperCache::new(scraper_cache_dir(state)).info();
    ScreenScraperStatusDto {
        configured: status.configured,
        storage: status.storage,
        username: status.username,
        developer_credentials_configured: status.developer_credentials_configured,
        cache_dir: cache.dir,
        cache_size_bytes: cache.size_bytes,
        cache_entries: cache.entries,
    }
}

/// Pure validation of the credential form. Username and developer id are
/// trimmed; passwords are kept verbatim (never trimmed). Returns the shared
/// human-readable error strings used by `save_screenscraper_credentials`.
fn validate_credentials_input(
    username: String,
    password: String,
    developer_id: Option<String>,
    developer_password: Option<String>,
) -> Result<(String, String, Option<String>, Option<String>), String> {
    let username = username.trim().to_string();
    if username.is_empty() || password.is_empty() {
        return Err("ScreenScraper username and password are required.".to_string());
    }
    let dev_id = developer_id
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    let dev_password_present = developer_password
        .as_ref()
        .map(|value| !value.trim().is_empty())
        .unwrap_or(false);
    if dev_id.is_some() != dev_password_present {
        return Err(
            "Provide both the developer ID and developer password, or leave both empty."
                .to_string(),
        );
    }
    Ok((username, password, dev_id, developer_password))
}

/// Pure expiry check: a pending preview older than [`PLAN_TTL`] is expired.
fn is_plan_expired(created_at: Instant, now: Instant) -> bool {
    now.duration_since(created_at) > PLAN_TTL
}

/// Pure pruning: drops pending previews older than [`PLAN_PRUNE_TTL`].
fn prune_pending_plans(plans: &mut HashMap<String, PendingMetadataPlan>, now: Instant) {
    plans.retain(|_, pending| now.duration_since(pending.created_at) <= PLAN_PRUNE_TTL);
}

/// Unique plan id: `plan-<epoch_millis>-<counter>`.
fn next_plan_id() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0);
    let count = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("plan-{millis}-{count}")
}

fn store_pending_plan(state: &AppState, plan: MetadataPlan) {
    let mut plans = state
        .pending_plans
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    prune_pending_plans(&mut plans, Instant::now());
    plans.insert(
        plan.id.clone(),
        PendingMetadataPlan {
            plan,
            created_at: Instant::now(),
        },
    );
}

fn take_pending_plan(state: &AppState, plan_id: &str) -> Option<PendingMetadataPlan> {
    let mut plans = state
        .pending_plans
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    prune_pending_plans(&mut plans, Instant::now());
    plans.remove(plan_id)
}

/// Strips the `invalid data: ` enum prefix so command errors stay
/// human-readable without changing the underlying message.
fn user_message(error: &CoreError) -> String {
    let text = error.to_string();
    text.strip_prefix("invalid data: ")
        .unwrap_or(&text)
        .to_string()
}

#[tauri::command]
pub fn get_screenscraper_status(
    state: State<'_, AppState>,
) -> Result<ScreenScraperStatusDto, String> {
    let dto = status_dto(state.inner());
    state.logger.debug(
        "screenscraper",
        "ScreenScraper status loaded",
        Some(&format!(
            "configured={} storage={} username_present={} developer_credentials_configured={} cache_entries={}",
            dto.configured,
            storage_label(dto.storage),
            dto.username.is_some(),
            dto.developer_credentials_configured,
            dto.cache_entries
        )),
    );
    Ok(dto)
}

#[tauri::command]
pub fn save_screenscraper_credentials(
    username: String,
    password: String,
    developer_id: Option<String>,
    developer_password: Option<String>,
    state: State<'_, AppState>,
) -> Result<ScreenScraperStatusDto, String> {
    let (username, password, developer_id, developer_password) =
        match validate_credentials_input(username, password, developer_id, developer_password) {
            Ok(values) => values,
            Err(message) => {
                state.logger.warn(
                    "screenscraper",
                    "ScreenScraper credentials rejected",
                    Some(&message),
                );
                return Err(message);
            }
        };
    let credentials = ScraperCredentials::new(username, password, developer_id, developer_password);
    let outcome = match state.credentials.save(&credentials) {
        Ok(outcome) => outcome,
        Err(error) => {
            state.logger.error(
                "screenscraper",
                "Failed to save ScreenScraper credentials",
                Some(&error),
            );
            return Err(error);
        }
    };
    state.logger.info(
        "screenscraper",
        "ScreenScraper credentials saved",
        Some(&format!(
            "storage={} username_present={}",
            storage_label(outcome.status.storage),
            outcome.status.username.is_some()
        )),
    );
    if let Some(warning) = &outcome.warning {
        state.logger.warn(
            "screenscraper",
            "ScreenScraper credentials kept for this session only",
            Some(warning),
        );
    }
    Ok(status_dto(state.inner()))
}

#[tauri::command]
pub fn clear_screenscraper_credentials(
    state: State<'_, AppState>,
) -> Result<ScreenScraperStatusDto, String> {
    state.credentials.clear();
    state
        .logger
        .info("screenscraper", "ScreenScraper credentials cleared", None);
    Ok(status_dto(state.inner()))
}

#[tauri::command]
pub async fn test_screenscraper_connection(
    state: State<'_, AppState>,
) -> Result<ConnectionTestResult, String> {
    let state = state.inner().clone();
    let Some(credentials) = state.credentials.resolve() else {
        let message = "ScreenScraper credentials are not configured. Add them in Settings.";
        state.logger.warn(
            "screenscraper",
            "ScreenScraper connection test skipped",
            Some(message),
        );
        return Ok(ConnectionTestResult {
            ok: false,
            message: message.to_string(),
        });
    };

    let client = make_client(&state);
    let result =
        tauri::async_runtime::spawn_blocking(move || client.test_connection(&credentials)).await;
    match result {
        Ok(Ok(message)) => {
            // The friendly message includes the ScreenScraper pseudo; keep it
            // out of the logs and only confirm the result there.
            state.logger.info(
                "screenscraper",
                "ScreenScraper connection test succeeded",
                None,
            );
            Ok(ConnectionTestResult { ok: true, message })
        }
        Ok(Err(error)) => {
            let message = error.to_string();
            state.logger.warn(
                "screenscraper",
                "ScreenScraper connection test failed",
                Some(&message),
            );
            Ok(ConnectionTestResult { ok: false, message })
        }
        Err(join_error) => {
            state.logger.error(
                "screenscraper",
                "ScreenScraper connection test task failed",
                Some(&join_error.to_string()),
            );
            Ok(ConnectionTestResult {
                ok: false,
                message: "The connection test could not be completed.".to_string(),
            })
        }
    }
}

#[tauri::command]
pub fn clear_screenscraper_cache(
    state: State<'_, AppState>,
) -> Result<ScreenScraperStatusDto, String> {
    let cache = ScraperCache::new(scraper_cache_dir(state.inner()));
    match cache.clear() {
        Ok((removed, freed)) => {
            state.logger.info(
                "screenscraper",
                "ScreenScraper cache cleared",
                Some(&format!("removed_entries={removed} freed_bytes={freed}")),
            );
            Ok(status_dto(state.inner()))
        }
        Err(error) => {
            let message = format!("Failed to clear the ScreenScraper cache: {error}");
            state.logger.error(
                "screenscraper",
                "Failed to clear ScreenScraper cache",
                Some(&error.to_string()),
            );
            Err(message)
        }
    }
}

#[tauri::command]
pub async fn plan_metadata(
    root: String,
    system_id: String,
    rom_ids: Vec<String>,
    refresh: Option<bool>,
    state: State<'_, AppState>,
) -> Result<MetadataPlan, String> {
    let state = state.inner().clone();
    let root = root.trim().to_string();
    let system_id = system_id.trim().to_string();
    let refresh = refresh.unwrap_or(false);
    let rom_ids = rom_ids
        .into_iter()
        .map(|id| id.trim().to_string())
        .filter(|id| !id.is_empty())
        .collect::<Vec<_>>();

    if root.is_empty() || system_id.is_empty() {
        let message = "Select a library and a system before fetching metadata.".to_string();
        state
            .logger
            .warn("metadata", "Metadata plan rejected", Some(&message));
        return Err(message);
    }
    if rom_ids.is_empty() {
        let message = "Select at least one ROM to fetch metadata for.".to_string();
        state
            .logger
            .warn("metadata", "Metadata plan rejected", Some(&message));
        return Err(message);
    }
    let Some(credentials) = state.credentials.resolve() else {
        let message = "ScreenScraper credentials are not configured. Add them in Settings.";
        state.logger.warn(
            "metadata",
            "Metadata plan skipped: credentials not configured",
            Some(message),
        );
        return Err(message.to_string());
    };

    state.logger.info(
        "metadata",
        "Metadata plan started",
        Some(&format!(
            "root={root} system={system_id} roms={} refresh={refresh}",
            rom_ids.len()
        )),
    );
    let started = Instant::now();

    let root_path = PathBuf::from(&root);
    let blocking_system_id = system_id.clone();
    let blocking_rom_ids = rom_ids.clone();
    let blocking_state = state.clone();
    let plan_result =
        tauri::async_runtime::spawn_blocking(move || -> Result<MetadataPlan, CoreError> {
            let inventory = scan_library(&root_path)?;
            let system = inventory
                .systems
                .iter()
                .find(|system| system.system_id == blocking_system_id)
                .ok_or_else(|| {
                    CoreError::InvalidData(format!(
                        "System not found in the library: {blocking_system_id}"
                    ))
                })?;
            let logger = blocking_state.logger.clone();
            let client = make_client(&blocking_state);
            build_metadata_plan(
                &root_path,
                system,
                &blocking_rom_ids,
                &client,
                &credentials,
                refresh,
                Some(&logger),
            )
        })
        .await;

    let plan = match plan_result {
        Ok(Ok(plan)) => plan,
        Ok(Err(error)) => {
            let message = user_message(&error);
            state.logger.error(
                "metadata",
                "Metadata plan failed",
                Some(&format!(
                    "root={root} system={system_id} roms={} error={message}",
                    rom_ids.len()
                )),
            );
            return Err(message);
        }
        Err(join_error) => {
            let message = format!("Metadata plan task failed: {join_error}");
            state.logger.error(
                "metadata",
                "Metadata plan task failed",
                Some(&format!(
                    "root={root} system={system_id} error={join_error}"
                )),
            );
            return Err(message);
        }
    };

    let duration_ms = started.elapsed().as_millis();
    let mut plan = plan;
    plan.id = next_plan_id();
    store_pending_plan(&state, plan.clone());
    let summary = &plan.summary;
    state.logger.info(
        "metadata",
        "Metadata plan ready",
        Some(&format!(
            "plan_id={} system={} total={} matched={} doubtful={} unmatched={} errors={} fields_add={} media_download={} gamelist_action={} duration_ms={duration_ms}",
            plan.id,
            plan.system_id,
            summary.total,
            summary.matched,
            summary.doubtful,
            summary.unmatched,
            summary.errors,
            summary.fields_to_add,
            summary.media_to_download,
            summary.gamelist_action
        )),
    );
    Ok(plan)
}

#[tauri::command]
pub async fn apply_metadata_plan(
    plan_id: String,
    selected_rom_ids: Vec<String>,
    state: State<'_, AppState>,
) -> Result<MetadataApplyResult, String> {
    let state = state.inner().clone();
    let plan_id = plan_id.trim().to_string();

    let Some(pending) = take_pending_plan(&state, &plan_id) else {
        let message = "The metadata preview is no longer available. Create a new preview.";
        state.logger.warn(
            "metadata",
            "Metadata apply rejected: preview not found",
            Some(&format!("plan_id={plan_id}")),
        );
        return Err(message.to_string());
    };
    if is_plan_expired(pending.created_at, Instant::now()) {
        let message = "The metadata preview expired. Create a new preview.";
        state.logger.warn(
            "metadata",
            "Metadata apply rejected: preview expired",
            Some(&format!("plan_id={plan_id}")),
        );
        return Err(message.to_string());
    }

    let selected = selected_rom_ids
        .into_iter()
        .map(|id| id.trim().to_string())
        .filter(|id| !id.is_empty())
        .collect::<Vec<_>>();
    state.logger.info(
        "metadata",
        "Metadata apply started",
        Some(&format!(
            "plan_id={plan_id} system={} selected={}",
            pending.plan.system_id,
            selected.len()
        )),
    );

    let blocking_state = state.clone();
    let apply_result = tauri::async_runtime::spawn_blocking(move || {
        let logger = blocking_state.logger.clone();
        let client = make_client(&blocking_state);
        apply_plan(&pending.plan, &selected, &client, Some(&logger))
    })
    .await;

    match apply_result {
        Ok(Ok(result)) => {
            state.logger.info(
                "metadata",
                "Metadata applied",
                Some(&format!(
                    "plan_id={} entries={} fields_added={} fields_preserved={} media_downloaded={} media_skipped={} backup={} warnings={}",
                    plan_id,
                    result.applied_rom_ids.len(),
                    result.fields_added,
                    result.fields_preserved,
                    result.media_downloaded.len(),
                    result.media_skipped.len(),
                    result.backup_path.is_some(),
                    result.warnings.len()
                )),
            );
            Ok(result)
        }
        Ok(Err(error)) => {
            let message = user_message(&error);
            state.logger.error(
                "metadata",
                "Metadata apply failed",
                Some(&format!("plan_id={plan_id} error={message}")),
            );
            Err(message)
        }
        Err(join_error) => {
            let message = format!("Metadata apply task failed: {join_error}");
            state.logger.error(
                "metadata",
                "Metadata apply task failed",
                Some(&format!("plan_id={plan_id} error={join_error}")),
            );
            Err(message)
        }
    }
}

#[tauri::command]
pub fn get_rom_metadata(
    root: String,
    system_id: String,
    rom_id: String,
    state: State<'_, AppState>,
) -> Result<RomMetadataInfo, String> {
    let root = root.trim();
    let system_id = system_id.trim();
    let rom_id = rom_id.trim();
    if root.is_empty() || system_id.is_empty() || rom_id.is_empty() {
        let message = "A library, system and ROM are required.".to_string();
        state
            .logger
            .error("metadata", "Failed to read ROM metadata", Some(&message));
        return Err(message);
    }
    match read_rom_metadata(&PathBuf::from(root), system_id, rom_id) {
        Ok(fields) => {
            state.logger.debug(
                "metadata",
                "Read ROM metadata",
                Some(&format!(
                    "system={system_id} rom={rom_id} found={}",
                    fields.is_some()
                )),
            );
            let gamelist_path = PathBuf::from(root)
                .join(system_id)
                .join("gamelist.xml")
                .to_string_lossy()
                .into_owned();
            Ok(RomMetadataInfo {
                game_found: fields.is_some(),
                fields: fields.unwrap_or_default(),
                gamelist_path,
            })
        }
        Err(error) => {
            let message = user_message(&error);
            state.logger.error(
                "metadata",
                "Failed to read ROM metadata",
                Some(&format!("system={system_id} rom={rom_id} error={message}")),
            );
            Err(message)
        }
    }
}

fn clamp_log_limit(limit: Option<usize>) -> usize {
    limit.unwrap_or(DEFAULT_LOG_LIMIT).clamp(1, MAX_LOG_LIMIT)
}

fn sanitize_log_event(
    category: String,
    message: String,
    details: Option<String>,
) -> (String, String, Option<String>) {
    (
        truncate_chars(&category, MAX_LOG_CATEGORY_CHARS),
        truncate_chars(&message, MAX_LOG_MESSAGE_CHARS),
        details.map(|details| truncate_chars(&details, MAX_LOG_DETAILS_CHARS)),
    )
}

fn truncate_chars(value: &str, max_chars: usize) -> String {
    value.chars().take(max_chars).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamp_log_limit_defaults_and_bounds() {
        assert_eq!(clamp_log_limit(None), 500);
        assert_eq!(clamp_log_limit(Some(0)), 1);
        assert_eq!(clamp_log_limit(Some(1)), 1);
        assert_eq!(clamp_log_limit(Some(500)), 500);
        assert_eq!(clamp_log_limit(Some(2000)), 2000);
        assert_eq!(clamp_log_limit(Some(usize::MAX)), 2000);
    }

    #[test]
    fn sanitize_log_event_truncates_fields_to_character_limits() {
        let category = "c".repeat(100);
        let message = "m".repeat(600);
        let details = "d".repeat(9000);

        let (category, message, details) = sanitize_log_event(category, message, Some(details));

        assert_eq!(category.chars().count(), 64);
        assert_eq!(message.chars().count(), 500);
        assert_eq!(details.unwrap().chars().count(), 8000);
    }

    #[test]
    fn sanitize_log_event_preserves_short_values_and_multibyte_text() {
        let category = "é".repeat(64);
        let message = "😀".repeat(501);

        let (category, message, details) =
            sanitize_log_event(category, message, Some("details".to_string()));

        assert_eq!(category, "é".repeat(64));
        assert_eq!(message, "😀".repeat(500));
        assert_eq!(details.as_deref(), Some("details"));

        let (_, _, none_details) = sanitize_log_event("ui".to_string(), "short".to_string(), None);
        assert_eq!(none_details, None);
    }

    #[test]
    fn log_snapshot_serializes_path_and_entries() {
        let snapshot = LogSnapshot {
            path: "/tmp/logs/r36tools.log".to_string(),
            entries: vec![LogEntry {
                timestamp: "2026-01-01T00:00:00.000Z".to_string(),
                level: LogLevel::Info,
                category: "app".to_string(),
                message: "started".to_string(),
                details: None,
            }],
        };

        let json = serde_json::to_value(&snapshot).unwrap();
        assert_eq!(json["path"], "/tmp/logs/r36tools.log");
        assert_eq!(json["entries"][0]["level"], "info");
        assert_eq!(json["entries"][0]["message"], "started");
    }

    #[test]
    fn status_dto_serializes_all_fields() {
        let dto = ScreenScraperStatusDto {
            configured: true,
            storage: CredentialStorage::Keyring,
            username: Some("user".to_string()),
            developer_credentials_configured: false,
            cache_dir: "/home/u/.cache/r36tools/screenscraper".to_string(),
            cache_size_bytes: 4096,
            cache_entries: 12,
        };
        let json = serde_json::to_value(&dto).unwrap();
        assert_eq!(json["configured"], true);
        assert_eq!(json["storage"], "keyring");
        assert_eq!(json["username"], "user");
        assert_eq!(json["developer_credentials_configured"], false);
        assert_eq!(json["cache_dir"], "/home/u/.cache/r36tools/screenscraper");
        assert_eq!(json["cache_size_bytes"], 4096);
        assert_eq!(json["cache_entries"], 12);
    }

    #[test]
    fn connection_test_result_serializes() {
        let result = ConnectionTestResult {
            ok: false,
            message: "Could not reach ScreenScraper.".to_string(),
        };
        let json = serde_json::to_value(&result).unwrap();
        assert_eq!(json["ok"], false);
        assert_eq!(json["message"], "Could not reach ScreenScraper.");
    }

    #[test]
    fn validate_credentials_input_trims_and_requires_pair() {
        let (username, password, dev_id, dev_password) = validate_credentials_input(
            "  user  ".to_string(),
            "secret".to_string(),
            Some(" dev ".to_string()),
            Some("devpass".to_string()),
        )
        .unwrap();
        assert_eq!(username, "user");
        assert_eq!(password, "secret", "password is never trimmed");
        assert_eq!(dev_id.as_deref(), Some("dev"));
        assert_eq!(dev_password.as_deref(), Some("devpass"));
    }

    #[test]
    fn validate_credentials_input_rejects_empty_username_or_password() {
        assert_eq!(
            validate_credentials_input("  ".to_string(), "secret".to_string(), None, None)
                .unwrap_err(),
            "ScreenScraper username and password are required."
        );
        assert_eq!(
            validate_credentials_input("user".to_string(), "".to_string(), None, None).unwrap_err(),
            "ScreenScraper username and password are required."
        );
    }

    #[test]
    fn validate_credentials_input_rejects_half_developer_pair() {
        assert_eq!(
            validate_credentials_input(
                "user".to_string(),
                "secret".to_string(),
                Some("dev".to_string()),
                None
            )
            .unwrap_err(),
            "Provide both the developer ID and developer password, or leave both empty."
        );
        assert_eq!(
            validate_credentials_input(
                "user".to_string(),
                "secret".to_string(),
                None,
                Some("devpass".to_string())
            )
            .unwrap_err(),
            "Provide both the developer ID and developer password, or leave both empty."
        );
        // Whitespace-only values count as absent.
        assert_eq!(
            validate_credentials_input(
                "user".to_string(),
                "secret".to_string(),
                Some("dev".to_string()),
                Some("   ".to_string())
            )
            .unwrap_err(),
            "Provide both the developer ID and developer password, or leave both empty."
        );
        // Both empty developer fields are accepted.
        assert!(
            validate_credentials_input("user".to_string(), "secret".to_string(), None, None)
                .is_ok()
        );
    }

    #[test]
    fn validate_credentials_input_keeps_password_verbatim() {
        let (_, password, _, _) =
            validate_credentials_input("user".to_string(), " spaced pass ".to_string(), None, None)
                .unwrap();
        assert_eq!(password, " spaced pass ");
    }

    #[test]
    fn plan_expiry_uses_the_configured_ttl() {
        let now = Instant::now();
        assert!(!is_plan_expired(now, now));
        let created = now.checked_sub(Duration::from_secs(15 * 60)).unwrap();
        assert!(!is_plan_expired(created, now), "15 minutes is not expired");
        let expired = now.checked_sub(Duration::from_secs(15 * 60 + 1)).unwrap();
        assert!(is_plan_expired(expired, now));
    }

    #[test]
    fn prune_pending_plans_drops_only_stale_entries() {
        fn stub_plan(id: &str) -> MetadataPlan {
            MetadataPlan {
                id: id.to_string(),
                root: String::new(),
                system_id: String::new(),
                system_name: String::new(),
                gamelist_path: String::new(),
                gamelist_exists: false,
                gamelist_hash: String::new(),
                entries: Vec::new(),
                summary: Default::default(),
                created_at: String::new(),
                expires_at: String::new(),
                warnings: Vec::new(),
            }
        }

        let now = Instant::now();
        let mut plans = HashMap::new();
        plans.insert(
            "fresh".to_string(),
            PendingMetadataPlan {
                plan: stub_plan("fresh"),
                created_at: now,
            },
        );
        plans.insert(
            "stale".to_string(),
            PendingMetadataPlan {
                plan: stub_plan("stale"),
                created_at: now.checked_sub(Duration::from_secs(31 * 60)).unwrap(),
            },
        );

        prune_pending_plans(&mut plans, now);
        assert!(plans.contains_key("fresh"));
        assert!(!plans.contains_key("stale"));
    }

    #[test]
    fn next_plan_id_has_the_expected_shape_and_is_unique() {
        let first = next_plan_id();
        assert!(first.starts_with("plan-"), "{first}");
        let rest = first.strip_prefix("plan-").unwrap();
        let (millis, count) = rest.split_once('-').unwrap();
        assert!(!millis.is_empty() && millis.bytes().all(|b| b.is_ascii_digit()));
        assert!(!count.is_empty() && count.bytes().all(|b| b.is_ascii_digit()));
        assert_ne!(first, next_plan_id(), "consecutive ids must differ");
    }

    #[test]
    fn base_url_override_accepts_only_http_urls() {
        // Only this test touches the env var; edition 2024 requires unsafe for
        // process-wide env mutation.
        unsafe {
            std::env::set_var(BASE_URL_ENV_VAR, "http://127.0.0.1:8080/api2");
            assert_eq!(
                base_url_override(),
                Some("http://127.0.0.1:8080/api2".to_string())
            );

            std::env::set_var(BASE_URL_ENV_VAR, "  https://qa.example/api2  ");
            assert_eq!(
                base_url_override(),
                Some("https://qa.example/api2".to_string())
            );

            std::env::set_var(BASE_URL_ENV_VAR, "ftp://qa.example");
            assert_eq!(base_url_override(), None);

            std::env::set_var(BASE_URL_ENV_VAR, "127.0.0.1:8080");
            assert_eq!(base_url_override(), None);

            std::env::remove_var(BASE_URL_ENV_VAR);
            assert_eq!(base_url_override(), None);
        }
    }

    #[test]
    fn user_message_strips_the_invalid_data_prefix() {
        assert_eq!(
            user_message(&CoreError::InvalidData("ROM not found: x".to_string())),
            "ROM not found: x"
        );
        assert_eq!(
            user_message(&CoreError::InvalidRoot("/nope".to_string())),
            "library folder not found or not a directory: /nope"
        );
    }
}
