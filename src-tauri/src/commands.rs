use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use std::time::{Duration, Instant};

use base64::Engine as _;
use chrono::{SecondsFormat, Utc};
use r36_core::error::CoreError;
use r36_core::gamelist::MetadataFields;
use r36_core::http::{SystemClock, UreqTransport};
use r36_core::launchbox::{LaunchBoxClient, LaunchBoxError, LaunchBoxStatus};
use r36_core::library::scan_library;
use r36_core::logs::{LogEntry, LogLevel};
use r36_core::metadata::{
    MetadataApplyResult, MetadataPlan, RomImage, apply_metadata_plan as apply_plan,
    available_rom_image_fields, build_metadata_plan, read_rom_image, read_rom_metadata,
};
use r36_core::model::LibraryInventory;
use r36_core::settings::AppSettings;
use serde::Serialize;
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
// Phase 2: LaunchBox database and metadata commands
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct RomMetadataInfo {
    pub game_found: bool,
    pub fields: MetadataFields,
    pub gamelist_path: String,
    /// Media fields whose gamelist value resolves to an existing preview
    /// image (canonical order); the UI may request these with `get_rom_image`
    /// instead of probing every field for a placeholder.
    pub available_images: Vec<String>,
}

/// Builds the LaunchBox client against the shared database directory, with
/// the app logger attached so archive and image activity is recorded under
/// the `launchbox` category.
fn make_client(state: &AppState) -> LaunchBoxClient {
    LaunchBoxClient::new(
        state.paths.launchbox_dir(),
        Arc::new(UreqTransport::new()),
        Arc::new(SystemClock),
    )
    .with_logger(state.logger.clone())
}

/// Human-readable message for a LaunchBox failure. LaunchBox errors are
/// already user-facing sentences (e.g. `DatabaseMissing`); keep them verbatim
/// so they never surface with a technical `invalid data: ` prefix.
fn launchbox_message(error: &LaunchBoxError) -> String {
    error.to_string()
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
pub fn get_launchbox_status(state: State<'_, AppState>) -> LaunchBoxStatus {
    let status = make_client(state.inner()).status();
    state.logger.debug(
        "launchbox",
        "LaunchBox status loaded",
        Some(&format!(
            "downloaded={} size_bytes={}",
            status.downloaded, status.size_bytes
        )),
    );
    status
}

#[tauri::command]
pub async fn update_launchbox_database(
    state: State<'_, AppState>,
) -> Result<LaunchBoxStatus, String> {
    let state = state.inner().clone();
    state.logger.info(
        "launchbox",
        "LaunchBox database update started",
        Some(&format!("dir={}", state.paths.launchbox_dir().display())),
    );
    let started = Instant::now();
    let blocking_state = state.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let client = make_client(&blocking_state);
        client.ensure_database(true)
    })
    .await;

    match result {
        Ok(Ok(status)) => {
            state.logger.info(
                "launchbox",
                "LaunchBox database updated",
                Some(&format!(
                    "downloaded={} size_bytes={} duration_ms={}",
                    status.downloaded,
                    status.size_bytes,
                    started.elapsed().as_millis()
                )),
            );
            Ok(status)
        }
        Ok(Err(error)) => {
            let message = launchbox_message(&error);
            state.logger.error(
                "launchbox",
                "Failed to update LaunchBox database",
                Some(&message),
            );
            Err(message)
        }
        Err(join_error) => {
            let message = format!("LaunchBox database update task failed: {join_error}");
            state.logger.error(
                "launchbox",
                "LaunchBox database update task failed",
                Some(&join_error.to_string()),
            );
            Err(message)
        }
    }
}

#[tauri::command]
pub fn remove_launchbox_database(state: State<'_, AppState>) -> Result<LaunchBoxStatus, String> {
    state.logger.info(
        "launchbox",
        "LaunchBox database removal started",
        Some(&format!("dir={}", state.paths.launchbox_dir().display())),
    );
    let client = make_client(state.inner());
    match client.remove_database() {
        Ok(()) => {
            let status = client.status();
            state.logger.info(
                "launchbox",
                "LaunchBox database removed",
                Some(&format!("downloaded={}", status.downloaded)),
            );
            Ok(status)
        }
        Err(error) => {
            let message = launchbox_message(&error);
            state.logger.error(
                "launchbox",
                "Failed to remove LaunchBox database",
                Some(&message),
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
    state: State<'_, AppState>,
) -> Result<MetadataPlan, String> {
    let state = state.inner().clone();
    let root = root.trim().to_string();
    let system_id = system_id.trim().to_string();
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

    state.logger.info(
        "metadata",
        "Metadata plan started",
        Some(&format!(
            "root={root} system={system_id} roms={}",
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
            let available_images =
                available_rom_image_fields(&PathBuf::from(root), system_id, rom_id)
                    .unwrap_or_default();
            Ok(RomMetadataInfo {
                game_found: fields.is_some(),
                fields: fields.unwrap_or_default(),
                gamelist_path,
                available_images,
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

/// Base64 `data:` URL for a read ROM image, used directly as an `<img>` src.
fn image_data_url(image: &RomImage) -> String {
    let encoded = base64::engine::general_purpose::STANDARD.encode(&image.bytes);
    format!("data:{};base64,{}", image.mime_type, encoded)
}

#[tauri::command]
pub fn get_rom_image(
    root: String,
    system_id: String,
    rom_id: String,
    field: String,
    state: State<'_, AppState>,
) -> Result<Option<String>, String> {
    let root = root.trim();
    let system_id = system_id.trim();
    let rom_id = rom_id.trim();
    let field = field.trim();
    if root.is_empty() || system_id.is_empty() || rom_id.is_empty() || field.is_empty() {
        let message = "A library, system, ROM and media field are required.".to_string();
        state
            .logger
            .error("metadata", "Failed to read ROM image", Some(&message));
        return Err(message);
    }
    match read_rom_image(&PathBuf::from(root), system_id, rom_id, field) {
        Ok(image) => {
            let found = image.is_some();
            state.logger.debug(
                "metadata",
                "Read ROM image",
                Some(&format!(
                    "system={system_id} rom={rom_id} field={field} found={found}"
                )),
            );
            Ok(image.map(|image| image_data_url(&image)))
        }
        Err(error) => {
            let message = user_message(&error);
            state.logger.error(
                "metadata",
                "Failed to read ROM image",
                Some(&format!(
                    "system={system_id} rom={rom_id} field={field} error={message}"
                )),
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
    fn launchbox_status_serializes_snake_case_fields() {
        let status = LaunchBoxStatus {
            downloaded: true,
            database_path: "/home/u/.cache/r36tools/launchbox/Metadata.zip".to_string(),
            size_bytes: 112_000_000,
            updated_at: Some("2026-12-26T00:00:00Z".to_string()),
        };
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!(json["downloaded"], true);
        assert_eq!(
            json["database_path"],
            "/home/u/.cache/r36tools/launchbox/Metadata.zip"
        );
        assert_eq!(json["size_bytes"], 112_000_000);
        assert_eq!(json["updated_at"], "2026-12-26T00:00:00Z");

        let missing = LaunchBoxStatus {
            downloaded: false,
            database_path: "/none/Metadata.zip".to_string(),
            size_bytes: 0,
            updated_at: None,
        };
        let json = serde_json::to_value(&missing).unwrap();
        assert_eq!(json["downloaded"], false);
        assert_eq!(json["size_bytes"], 0);
        assert_eq!(json["updated_at"], serde_json::Value::Null);
    }

    #[test]
    fn launchbox_message_database_missing_is_friendly() {
        let message = launchbox_message(&LaunchBoxError::DatabaseMissing);
        assert!(
            message.contains("LaunchBox database is not downloaded"),
            "{message}"
        );
        assert!(!message.contains("invalid data: "), "{message}");
    }

    #[test]
    fn user_message_keeps_launchbox_database_missing_readable() {
        // build_metadata_plan wraps LaunchBox failures in InvalidData with the
        // Display text, so the friendly message must survive user_message.
        let wrapped = CoreError::InvalidData(LaunchBoxError::DatabaseMissing.to_string());
        let message = user_message(&wrapped);
        assert!(
            message.contains("LaunchBox database is not downloaded"),
            "{message}"
        );
        assert!(!message.contains("invalid data: "), "{message}");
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

    #[test]
    fn image_data_url_encodes_mime_and_base64_bytes() {
        let image = RomImage {
            mime_type: "image/png".to_string(),
            bytes: b"png-bytes".to_vec(),
        };
        assert_eq!(
            image_data_url(&image),
            format!(
                "data:image/png;base64,{}",
                base64::engine::general_purpose::STANDARD.encode(b"png-bytes")
            )
        );
        // Deterministic and independent of other fields.
        assert_eq!(image_data_url(&image), image_data_url(&image));
    }

    #[test]
    fn rom_metadata_info_serializes_available_images() {
        let info = RomMetadataInfo {
            game_found: true,
            fields: MetadataFields::default(),
            gamelist_path: "/lib/gba/gamelist.xml".to_string(),
            available_images: vec!["image".to_string(), "titleshot".to_string()],
        };
        let json = serde_json::to_value(&info).unwrap();
        assert_eq!(json["game_found"], true);
        assert_eq!(json["gamelist_path"], "/lib/gba/gamelist.xml");
        assert_eq!(
            json["available_images"],
            serde_json::json!(["image", "titleshot"])
        );

        // Empty when no field resolves to an existing image.
        let empty = RomMetadataInfo {
            available_images: Vec::new(),
            ..info
        };
        let json = serde_json::to_value(&empty).unwrap();
        assert_eq!(json["available_images"], serde_json::json!([]));
    }
}
