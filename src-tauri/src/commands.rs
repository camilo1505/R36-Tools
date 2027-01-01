use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use std::time::{Duration, Instant};

use base64::Engine as _;
use chrono::{SecondsFormat, Utc};
use r36_core::add_roms::{AddItemDecision, AddPlan, plan_add_roms_with_context};
use r36_core::error::CoreError;
use r36_core::gamelist::MetadataFields;
use r36_core::history::{
    HistoryEntry, HistoryFilter, HistoryOperation, HistoryOperationType, HistorySnapshot,
    HistoryState, NewHistoryOperation, UndoState,
};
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
use r36_core::trash::{
    DeleteTrashPlan, RestorePlan, TrashPlan, TrashSnapshot, list_trash,
    plan_delete_trash as plan_delete_trash_core, plan_restore as plan_restore_core,
    plan_trash as plan_trash_core,
};
use r36_core::undo::{UndoPlan, plan_undo as plan_undo_core, validate_undo_quick};
use serde::Serialize;
use tauri::State;

use crate::queue::{QueueJob, QueueSnapshot};
use crate::state::{
    AppState, PendingAddPlan, PendingMetadataPlan, PendingOperation, PendingOperationPlan,
};

const DEFAULT_LOG_LIMIT: usize = 500;
const MAX_LOG_LIMIT: usize = 2000;
const MAX_LOG_CATEGORY_CHARS: usize = 64;
const MAX_LOG_MESSAGE_CHARS: usize = 500;
const MAX_LOG_DETAILS_CHARS: usize = 8000;

/// How long a stored metadata preview stays applicable.
const PLAN_TTL: Duration = Duration::from_secs(15 * 60);
/// How long pending previews may linger in memory before being pruned.
const PLAN_PRUNE_TTL: Duration = Duration::from_secs(30 * 60);

/// How long a stored add-ROMs preview stays applicable.
const ADD_PLAN_TTL: Duration = Duration::from_secs(15 * 60);
/// How long pending add-ROMs previews may linger before being pruned.
const ADD_PLAN_PRUNE_TTL: Duration = Duration::from_secs(30 * 60);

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

/// Pure expiry check: a pending add preview older than [`ADD_PLAN_TTL`] is
/// expired.
fn is_add_plan_expired(created_at: Instant, now: Instant) -> bool {
    now.duration_since(created_at) > ADD_PLAN_TTL
}

/// Pure pruning: drops pending add previews older than [`ADD_PLAN_PRUNE_TTL`].
fn prune_pending_add_plans(plans: &mut HashMap<String, PendingAddPlan>, now: Instant) {
    plans.retain(|_, pending| now.duration_since(pending.created_at) <= ADD_PLAN_PRUNE_TTL);
}

/// Unique add-plan id: `add-plan-<epoch_millis>-<counter>`.
fn next_add_plan_id() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0);
    let count = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("add-plan-{millis}-{count}")
}

/// Shared unique id generator for operation plan kinds.
fn next_operation_plan_id(prefix: &str) -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0);
    let count = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{prefix}-{millis}-{count}")
}

/// Prunes pending operation plans older than the shared prune TTL.
fn prune_pending_operations(plans: &mut HashMap<String, PendingOperation>, now: Instant) {
    plans.retain(|_, pending| now.duration_since(pending.created_at) <= PLAN_PRUNE_TTL);
}

fn store_pending_operation(state: &AppState, id: String, plan: PendingOperationPlan) {
    let mut plans = state
        .pending_operations
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    prune_pending_operations(&mut plans, Instant::now());
    plans.insert(
        id,
        PendingOperation {
            plan,
            created_at: Instant::now(),
        },
    );
}

fn take_pending_operation(state: &AppState, plan_id: &str) -> Option<PendingOperation> {
    let mut plans = state
        .pending_operations
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    prune_pending_operations(&mut plans, Instant::now());
    plans.remove(plan_id)
}

fn store_pending_add_plan(state: &AppState, plan: AddPlan) {
    let mut plans = state
        .pending_add_plans
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    prune_pending_add_plans(&mut plans, Instant::now());
    plans.insert(
        plan.id.clone(),
        PendingAddPlan {
            plan,
            created_at: Instant::now(),
        },
    );
}

fn take_pending_add_plan(state: &AppState, plan_id: &str) -> Option<PendingAddPlan> {
    let mut plans = state
        .pending_add_plans
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    prune_pending_add_plans(&mut plans, Instant::now());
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

    let audit_plan = pending.plan.clone();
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
            record_metadata_audit(&state, &audit_plan, &result);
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

// ---------------------------------------------------------------------------
// Phase 3: Add ROMs planning and serialized operation queue commands
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn plan_add_roms(
    root: String,
    source_paths: Vec<String>,
    system_overrides: Option<HashMap<String, String>>,
    state: State<'_, AppState>,
) -> Result<AddPlan, String> {
    let state = state.inner().clone();
    let root = root.trim().to_string();
    let source_paths: Vec<String> = source_paths
        .into_iter()
        .map(|path| path.trim().to_string())
        .filter(|path| !path.is_empty())
        .collect();

    if root.is_empty() {
        let message = "Select a library before adding ROMs.".to_string();
        state
            .logger
            .warn("add", "Add plan rejected", Some(&message));
        return Err(message);
    }
    if source_paths.is_empty() {
        let message = "Select at least one ROM file to add.".to_string();
        state
            .logger
            .warn("add", "Add plan rejected", Some(&message));
        return Err(message);
    }

    let overrides = system_overrides.unwrap_or_default();
    state.logger.info(
        "add",
        "Add plan started",
        Some(&format!(
            "root={root} sources={} overrides={}",
            source_paths.len(),
            overrides.len()
        )),
    );
    let started = Instant::now();
    let root_path = PathBuf::from(&root);
    let blocking_state = state.clone();
    let plan_result =
        tauri::async_runtime::spawn_blocking(move || -> Result<AddPlan, CoreError> {
            let logger = blocking_state.logger.clone();
            let client = make_client(&blocking_state);
            plan_add_roms_with_context(
                &root_path,
                &source_paths,
                &overrides,
                Some(&client),
                Some(&logger),
            )
        })
        .await;

    let mut plan = match plan_result {
        Ok(Ok(plan)) => plan,
        Ok(Err(error)) => {
            let message = user_message(&error);
            state.logger.error(
                "add",
                "Add plan failed",
                Some(&format!("root={root} error={message}")),
            );
            return Err(message);
        }
        Err(join_error) => {
            let message = format!("Add plan task failed: {join_error}");
            state.logger.error(
                "add",
                "Add plan task failed",
                Some(&format!("root={root} error={join_error}")),
            );
            return Err(message);
        }
    };

    plan.id = next_add_plan_id();
    let summary = &plan.summary;
    store_pending_add_plan(&state, plan.clone());
    let duration_ms = started.elapsed().as_millis();
    state.logger.info(
        "add",
        "Add plan ready",
        Some(&format!(
            "plan_id={} root={} items={} ready={} conflicts={} blocked={} files={} bytes={} free={} space_sufficient={} metadata_items={} metadata_fields={} metadata_media={} available_systems={} duration_ms={duration_ms}",
            plan.id,
            plan.root,
            summary.total_items,
            summary.ready_items,
            summary.conflict_items,
            summary.blocked_items,
            summary.total_files,
            summary.total_bytes,
            summary.free_bytes,
            summary.space_sufficient,
            summary.metadata_items,
            summary.metadata_fields,
            summary.metadata_media,
            plan.available_systems.len()
        )),
    );
    Ok(plan)
}

#[tauri::command]
pub fn start_add_operation(
    plan_id: String,
    decisions: Vec<AddItemDecision>,
    state: State<'_, AppState>,
) -> Result<QueueJob, String> {
    let plan_id = plan_id.trim().to_string();
    let Some(pending) = take_pending_add_plan(&state, &plan_id) else {
        let message = "The add preview is no longer available. Create a new preview.";
        state.logger.warn(
            "add",
            "Add operation rejected: preview not found",
            Some(&format!("plan_id={plan_id}")),
        );
        return Err(message.to_string());
    };
    if is_add_plan_expired(pending.created_at, Instant::now()) {
        let message = "The add preview expired. Create a new preview.";
        state.logger.warn(
            "add",
            "Add operation rejected: preview expired",
            Some(&format!("plan_id={plan_id}")),
        );
        return Err(message.to_string());
    }
    if decisions.is_empty() {
        let message = "Select at least one ROM to add.";
        state.logger.warn(
            "add",
            "Add operation rejected: no decisions",
            Some(&format!("plan_id={plan_id}")),
        );
        return Err(message.to_string());
    }

    state.logger.info(
        "add",
        "Add operation requested",
        Some(&format!(
            "plan_id={plan_id} items={} decisions={}",
            pending.plan.items.len(),
            decisions.len()
        )),
    );
    let job = state.queue.enqueue_add(pending.plan, decisions);
    state.logger.info(
        "add",
        "Add operation queued",
        Some(&format!(
            "plan_id={plan_id} operation_id={} title={}",
            job.id, job.title
        )),
    );
    Ok(job)
}

#[tauri::command]
pub fn get_queue_snapshot(state: State<'_, AppState>) -> QueueSnapshot {
    state.queue.snapshot()
}

#[tauri::command]
pub fn cancel_queue_operation(
    operation_id: String,
    state: State<'_, AppState>,
) -> Result<QueueSnapshot, String> {
    let operation_id = operation_id.trim().to_string();
    if operation_id.is_empty() {
        let message = "An operation id is required.".to_string();
        state
            .logger
            .warn("queue", "Cancel operation rejected", Some(&message));
        return Err(message);
    }
    state.queue.request_cancel(&operation_id).map_err(|error| {
        state.logger.warn(
            "queue",
            "Failed to cancel operation",
            Some(&format!("operation_id={operation_id} error={error}")),
        );
        error
    })
}

#[tauri::command]
pub fn remove_queue_operation(
    operation_id: String,
    state: State<'_, AppState>,
) -> Result<QueueSnapshot, String> {
    let operation_id = operation_id.trim().to_string();
    if operation_id.is_empty() {
        let message = "An operation id is required.".to_string();
        state
            .logger
            .warn("queue", "Remove operation rejected", Some(&message));
        return Err(message);
    }
    state.queue.remove_waiting(&operation_id).map_err(|error| {
        state.logger.warn(
            "queue",
            "Failed to remove operation",
            Some(&format!("operation_id={operation_id} error={error}")),
        );
        error
    })
}

#[tauri::command]
pub fn dismiss_finished_operation(
    operation_id: String,
    state: State<'_, AppState>,
) -> Result<QueueSnapshot, String> {
    let operation_id = operation_id.trim().to_string();
    if operation_id.is_empty() {
        let message = "An operation id is required.".to_string();
        state
            .logger
            .warn("queue", "Dismiss operation rejected", Some(&message));
        return Err(message);
    }
    state
        .queue
        .dismiss_finished(&operation_id)
        .map_err(|error| {
            state.logger.warn(
                "queue",
                "Failed to dismiss operation",
                Some(&format!("operation_id={operation_id} error={error}")),
            );
            error
        })
}

/// Records a completed metadata apply as a non-undoable audit history entry.
fn build_metadata_audit_record(
    id: String,
    now: String,
    plan: &MetadataPlan,
    result: &MetadataApplyResult,
) -> NewHistoryOperation {
    let root = plan.root.clone();
    let library_name = PathBuf::from(&root)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| root.clone());
    let mut affected_paths: Vec<String> = result
        .applied_rom_ids
        .iter()
        .map(|id| format!("{}/{}", plan.system_id, id))
        .collect();
    if !result.gamelist_path.is_empty() {
        affected_paths.push(result.gamelist_path.clone());
    }
    affected_paths.extend(result.media_downloaded.iter().cloned());
    NewHistoryOperation {
        id,
        created_at: now.clone(),
        started_at: Some(now.clone()),
        finished_at: Some(now),
        library_root: root,
        library_name,
        operation_type: HistoryOperationType::ApplyMetadata,
        title: "Apply metadata".to_string(),
        state: HistoryState::Completed,
        plan_json: serde_json::to_string(plan).unwrap_or_else(|_| "{}".to_string()),
        result_json: serde_json::to_string(result).ok(),
        result_message: Some(format!(
            "Applied metadata to {} ROMs",
            result.applied_rom_ids.len()
        )),
        plan_summary: format!(
            "Applied metadata to {} ROMs · {} fields added · {} media downloaded",
            result.applied_rom_ids.len(),
            result.fields_added,
            result.media_downloaded.len()
        ),
        affected_paths,
        warnings: result.warnings.clone(),
        items_count: result.applied_rom_ids.len(),
        files_count: result.media_downloaded.len(),
        bytes: 0,
        reversible: false,
        undo_data_json: None,
        undo_of: None,
        error: None,
    }
}

fn record_metadata_audit(state: &AppState, plan: &MetadataPlan, result: &MetadataApplyResult) {
    let now = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
    let record = build_metadata_audit_record(next_operation_plan_id("metadata"), now, plan, result);
    if let Err(error) = state.history.record(&record) {
        state.logger.error(
            "history",
            "Failed to record metadata apply in history",
            Some(&format!("error={error}")),
        );
    }
}

fn rejected_plan_message(kind: &str, plan_id: &str) -> String {
    match kind {
        "trash" => "The Trash preview is no longer available. Create a new preview.".to_string(),
        "restore" => {
            "The restore preview is no longer available. Create a new preview.".to_string()
        }
        "delete" => "The delete preview is no longer available. Create a new preview.".to_string(),
        _ => {
            format!("The operation preview {plan_id} is no longer available. Create a new preview.")
        }
    }
}

#[tauri::command]
pub async fn plan_trash(
    root: String,
    rom_ids: Vec<String>,
    state: State<'_, AppState>,
) -> Result<TrashPlan, String> {
    let state = state.inner().clone();
    let root_path = PathBuf::from(root.trim());
    if root.trim().is_empty() {
        return Err("Select a library first.".to_string());
    }
    let ids: Vec<String> = rom_ids
        .into_iter()
        .map(|id| id.trim().to_string())
        .filter(|id| !id.is_empty())
        .collect();
    if ids.is_empty() {
        let message = "Select at least one ROM to move to Trash.";
        state
            .logger
            .warn("trash", "Trash plan rejected", Some(message));
        return Err(message.to_string());
    }
    let logger = state.logger.clone();
    let mut plan = tauri::async_runtime::spawn_blocking(move || {
        plan_trash_core(&root_path, &ids, Some(&logger))
    })
    .await
    .map_err(|error| format!("Trash plan task failed: {error}"))?
    .map_err(|error| user_message(&error))?;
    plan.id = next_operation_plan_id("trash-plan");
    let summary = &plan.summary;
    state.logger.info(
        "trash",
        "Trash plan ready",
        Some(&format!(
            "plan_id={} root={} items={} ready={} blocked={} files={} media={} bytes={}",
            plan.id,
            plan.root,
            summary.total_items,
            summary.ready_items,
            summary.blocked_items,
            summary.total_files,
            summary.media_files,
            summary.total_bytes
        )),
    );
    store_pending_operation(
        &state,
        plan.id.clone(),
        PendingOperationPlan::Trash(plan.clone()),
    );
    Ok(plan)
}

#[tauri::command]
pub fn start_trash_operation(
    plan_id: String,
    state: State<'_, AppState>,
) -> Result<QueueJob, String> {
    let plan_id = plan_id.trim().to_string();
    let Some(pending) = take_pending_operation(&state, &plan_id) else {
        let message = rejected_plan_message("trash", &plan_id);
        state.logger.warn(
            "trash",
            "Trash operation rejected",
            Some(&format!("plan_id={plan_id}")),
        );
        return Err(message);
    };
    if pending.created_at.elapsed() > PLAN_TTL {
        let message = "The Trash preview expired. Create a new preview.";
        state.logger.warn(
            "trash",
            "Trash operation rejected: preview expired",
            Some(&format!("plan_id={plan_id}")),
        );
        return Err(message.to_string());
    }
    let PendingOperationPlan::Trash(plan) = pending.plan else {
        return Err("The operation preview does not match this action.".to_string());
    };
    if plan.summary.ready_items == 0 {
        return Err("Select at least one valid ROM to move to Trash.".to_string());
    }
    state.logger.info(
        "trash",
        "Trash operation requested",
        Some(&format!(
            "plan_id={plan_id} items={}",
            plan.summary.ready_items
        )),
    );
    let job = state.queue.enqueue_trash(plan);
    state.logger.info(
        "trash",
        "Trash operation queued",
        Some(&format!("operation_id={} title={}", job.id, job.title)),
    );
    Ok(job)
}

#[tauri::command]
pub async fn get_trash_snapshot(
    root: String,
    state: State<'_, AppState>,
) -> Result<TrashSnapshot, String> {
    let state = state.inner().clone();
    let root_path = PathBuf::from(root.trim());
    let logger = state.logger.clone();
    let snapshot =
        tauri::async_runtime::spawn_blocking(move || list_trash(&root_path, Some(&logger)))
            .await
            .map_err(|error| format!("Trash snapshot task failed: {error}"))?
            .map_err(|error| user_message(&error))?;
    state.logger.debug(
        "trash",
        "Trash snapshot loaded",
        Some(&format!(
            "root={} items={} bytes={}",
            snapshot.root, snapshot.total_items, snapshot.total_bytes
        )),
    );
    Ok(snapshot)
}

#[tauri::command]
pub async fn plan_restore(
    root: String,
    trash_ids: Vec<String>,
    state: State<'_, AppState>,
) -> Result<RestorePlan, String> {
    let state = state.inner().clone();
    if root.trim().is_empty() {
        return Err("Select a library first.".to_string());
    }
    let ids: Vec<String> = trash_ids
        .into_iter()
        .map(|id| id.trim().to_string())
        .filter(|id| !id.is_empty())
        .collect();
    if ids.is_empty() {
        return Err("Select at least one Trash item to restore.".to_string());
    }
    let root_path = PathBuf::from(root.trim());
    let logger = state.logger.clone();
    let mut plan = tauri::async_runtime::spawn_blocking(move || {
        plan_restore_core(&root_path, &ids, Some(&logger))
    })
    .await
    .map_err(|error| format!("Restore plan task failed: {error}"))?
    .map_err(|error| user_message(&error))?;
    plan.id = next_operation_plan_id("restore-plan");
    state.logger.info(
        "trash",
        "Restore plan ready",
        Some(&format!(
            "plan_id={} root={} items={} restorable={} conflicted={}",
            plan.id,
            plan.root,
            plan.summary.total_items,
            plan.summary.restorable_items,
            plan.summary.conflicted_items
        )),
    );
    store_pending_operation(
        &state,
        plan.id.clone(),
        PendingOperationPlan::Restore(plan.clone()),
    );
    Ok(plan)
}

#[tauri::command]
pub fn start_restore_operation(
    plan_id: String,
    state: State<'_, AppState>,
) -> Result<QueueJob, String> {
    let plan_id = plan_id.trim().to_string();
    let Some(pending) = take_pending_operation(&state, &plan_id) else {
        return Err(rejected_plan_message("restore", &plan_id));
    };
    if pending.created_at.elapsed() > PLAN_TTL {
        let message = "The restore preview expired. Create a new preview.";
        state.logger.warn(
            "trash",
            "Operation rejected: preview expired",
            Some(&format!("plan_id={plan_id}")),
        );
        return Err(message.to_string());
    }
    let PendingOperationPlan::Restore(plan) = pending.plan else {
        return Err("The operation preview does not match this action.".to_string());
    };
    if plan.summary.restorable_items == 0 {
        return Err(
            "This item cannot be restored because its original path is occupied.".to_string(),
        );
    }
    state.logger.info(
        "trash",
        "Restore operation requested",
        Some(&format!(
            "plan_id={plan_id} items={}",
            plan.summary.restorable_items
        )),
    );
    let job = state.queue.enqueue_restore(plan);
    state.logger.info(
        "trash",
        "Restore operation queued",
        Some(&format!("operation_id={} title={}", job.id, job.title)),
    );
    Ok(job)
}

#[tauri::command]
pub async fn plan_delete_trash(
    root: String,
    trash_ids: Vec<String>,
    empty_trash: bool,
    state: State<'_, AppState>,
) -> Result<DeleteTrashPlan, String> {
    let state = state.inner().clone();
    if root.trim().is_empty() {
        return Err("Select a library first.".to_string());
    }
    let ids: Vec<String> = trash_ids
        .into_iter()
        .map(|id| id.trim().to_string())
        .filter(|id| !id.is_empty())
        .collect();
    let root_path = PathBuf::from(root.trim());
    let logger = state.logger.clone();
    let mut plan = tauri::async_runtime::spawn_blocking(move || {
        plan_delete_trash_core(&root_path, &ids, empty_trash, Some(&logger))
    })
    .await
    .map_err(|error| format!("Delete plan task failed: {error}"))?
    .map_err(|error| user_message(&error))?;
    plan.id = next_operation_plan_id("delete-plan");
    state.logger.info(
        "trash",
        "Permanent delete plan ready",
        Some(&format!(
            "plan_id={} root={} empty_trash={} items={} files={} bytes={}",
            plan.id,
            plan.root,
            plan.empty_trash,
            plan.summary.total_items,
            plan.summary.total_files,
            plan.summary.total_bytes
        )),
    );
    store_pending_operation(
        &state,
        plan.id.clone(),
        PendingOperationPlan::DeleteTrash(plan.clone()),
    );
    Ok(plan)
}

#[tauri::command]
pub fn start_delete_trash_operation(
    plan_id: String,
    state: State<'_, AppState>,
) -> Result<QueueJob, String> {
    let plan_id = plan_id.trim().to_string();
    let Some(pending) = take_pending_operation(&state, &plan_id) else {
        return Err(rejected_plan_message("delete", &plan_id));
    };
    if pending.created_at.elapsed() > PLAN_TTL {
        let message = "The delete preview expired. Create a new preview.";
        state.logger.warn(
            "trash",
            "Operation rejected: preview expired",
            Some(&format!("plan_id={plan_id}")),
        );
        return Err(message.to_string());
    }
    let PendingOperationPlan::DeleteTrash(plan) = pending.plan else {
        return Err("The operation preview does not match this action.".to_string());
    };
    if plan.summary.total_items == 0 {
        return Err("No Trash items were selected to delete.".to_string());
    }
    state.logger.info(
        "trash",
        "Permanent delete operation requested",
        Some(&format!(
            "plan_id={plan_id} empty_trash={} items={}",
            plan.empty_trash, plan.summary.total_items
        )),
    );
    let job = state.queue.enqueue_delete_trash(plan);
    state.logger.info(
        "trash",
        "Permanent delete operation queued",
        Some(&format!("operation_id={} title={}", job.id, job.title)),
    );
    Ok(job)
}

#[tauri::command]
pub fn get_history_snapshot(
    root_filter: Option<String>,
    limit: Option<usize>,
    state: State<'_, AppState>,
) -> Result<HistorySnapshot, String> {
    let filter = HistoryFilter {
        library_root: root_filter
            .map(|root| root.trim().to_string())
            .filter(|root| !root.is_empty()),
        search: None,
        result: None,
        limit: Some(limit.unwrap_or(200).clamp(1, 1000)),
    };
    let operations = state
        .history
        .list(&filter)
        .map_err(|error| user_message(&error))?;
    let mut entries = Vec::new();
    let mut devices = Vec::new();
    for operation in operations {
        if !operation.library_name.is_empty() && !devices.contains(&operation.library_name) {
            devices.push(operation.library_name.clone());
        }
        let (undo_state, undo_available, undo_reason) = history_undo_state(&operation);
        entries.push(HistoryEntry {
            id: operation.id,
            created_at: operation.created_at,
            finished_at: operation.finished_at,
            library_root: operation.library_root,
            library_name: operation.library_name,
            operation_type: operation.operation_type,
            title: operation.title,
            state: operation.state,
            result_message: operation.result_message,
            plan_summary: operation.plan_summary,
            affected_paths: operation.affected_paths,
            warnings: operation.warnings,
            items_count: operation.items_count,
            files_count: operation.files_count,
            bytes: operation.bytes,
            reversible: operation.reversible,
            undo_state,
            undo_available,
            undo_reason,
            undo_of: operation.undo_of,
            undone_by: operation.undone_by,
            error: operation.error,
        });
    }
    state.logger.debug(
        "history",
        "History snapshot loaded",
        Some(&format!(
            "operations={} devices={}",
            entries.len(),
            devices.len()
        )),
    );
    Ok(HistorySnapshot {
        operations: entries,
        devices,
        warnings: Vec::new(),
    })
}

fn history_undo_state(operation: &HistoryOperation) -> (UndoState, bool, Option<String>) {
    if !operation.reversible {
        return (UndoState::None, false, None);
    }
    if operation.undo_state == UndoState::Used || operation.undone_by.is_some() {
        return (
            UndoState::Used,
            false,
            operation
                .undo_reason
                .clone()
                .or_else(|| Some("This operation was already undone.".to_string())),
        );
    }
    match validate_undo_quick(std::path::Path::new(&operation.library_root), operation) {
        Ok(()) => (UndoState::Available, true, None),
        Err(reason) => (UndoState::Unavailable, false, Some(reason)),
    }
}

fn normalize_library_path(path: &str) -> String {
    let trimmed = path.trim();
    std::fs::canonicalize(trimmed)
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_else(|_| trimmed.trim_end_matches(['/', '\\']).to_string())
}

fn paths_refer_to_same_library(a: &str, b: &str) -> bool {
    normalize_library_path(a) == normalize_library_path(b)
}

#[tauri::command]
pub fn plan_undo(
    root: String,
    operation_id: String,
    state: State<'_, AppState>,
) -> Result<UndoPlan, String> {
    let root = root.trim().to_string();
    if root.is_empty() {
        return Err("Select a library first.".to_string());
    }
    let operation_id = operation_id.trim().to_string();
    let Some(operation) = state
        .history
        .get(&operation_id)
        .map_err(|error| user_message(&error))?
    else {
        return Err(format!("Operation not found: {operation_id}"));
    };
    if !paths_refer_to_same_library(&root, &operation.library_root) {
        return Err(
            "This history entry belongs to a different library. Open that library to undo it."
                .to_string(),
        );
    }
    let mut plan = plan_undo_core(
        std::path::Path::new(&root),
        &operation,
        Utc::now(),
        Some(&state.logger),
    )
    .map_err(|error| user_message(&error))?;
    if plan.undoable {
        plan.id = next_operation_plan_id("undo-plan");
        store_pending_operation(
            &state,
            plan.id.clone(),
            PendingOperationPlan::Undo {
                plan: plan.clone(),
                source: operation,
            },
        );
    }
    state.logger.info(
        "history",
        "Undo plan ready",
        Some(&format!(
            "operation_id={operation_id} undoable={} action={}",
            plan.undoable, plan.action
        )),
    );
    Ok(plan)
}

#[tauri::command]
pub fn start_undo_operation(
    plan_id: String,
    state: State<'_, AppState>,
) -> Result<QueueJob, String> {
    let plan_id = plan_id.trim().to_string();
    let Some(pending) = take_pending_operation(&state, &plan_id) else {
        return Err(rejected_plan_message("undo", &plan_id));
    };
    if pending.created_at.elapsed() > PLAN_TTL {
        let message = "The undo preview expired. Create a new preview.";
        state.logger.warn(
            "trash",
            "Operation rejected: preview expired",
            Some(&format!("plan_id={plan_id}")),
        );
        return Err(message.to_string());
    }
    let PendingOperationPlan::Undo { plan, source } = pending.plan else {
        return Err("The operation preview does not match this action.".to_string());
    };
    if !plan.undoable {
        return Err(plan
            .reason
            .unwrap_or_else(|| "This operation cannot be undone.".to_string()));
    }
    let latest = state
        .history
        .get(&source.id)
        .map_err(|error| user_message(&error))?
        .ok_or_else(|| format!("Operation not found: {}", source.id))?;
    state.logger.info(
        "history",
        "Undo operation requested",
        Some(&format!(
            "plan_id={plan_id} source={} action={}",
            latest.id, plan.action
        )),
    );
    let job = state.queue.enqueue_undo(plan, latest);
    state.logger.info(
        "history",
        "Undo operation queued",
        Some(&format!("operation_id={} title={}", job.id, job.title)),
    );
    Ok(job)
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

    fn stub_add_plan(id: &str) -> AddPlan {
        use r36_core::add_roms::AddPlanSummary;

        AddPlan {
            id: id.to_string(),
            root: "/tmp/library".to_string(),
            created_at: String::new(),
            expires_at: String::new(),
            items: Vec::new(),
            summary: AddPlanSummary::default(),
            library_systems: Vec::new(),
            available_systems: Vec::new(),
            warnings: Vec::new(),
        }
    }

    #[test]
    fn add_plan_expiry_uses_the_configured_ttl() {
        let now = Instant::now();
        assert!(!is_add_plan_expired(now, now));
        let created = now.checked_sub(Duration::from_secs(15 * 60)).unwrap();
        assert!(
            !is_add_plan_expired(created, now),
            "15 minutes is not expired"
        );
        let expired = now.checked_sub(Duration::from_secs(15 * 60 + 1)).unwrap();
        assert!(is_add_plan_expired(expired, now));
    }

    #[test]
    fn prune_pending_add_plans_drops_only_stale_entries() {
        let now = Instant::now();
        let mut plans = HashMap::new();
        plans.insert(
            "fresh".to_string(),
            PendingAddPlan {
                plan: stub_add_plan("fresh"),
                created_at: now,
            },
        );
        plans.insert(
            "stale".to_string(),
            PendingAddPlan {
                plan: stub_add_plan("stale"),
                created_at: now.checked_sub(Duration::from_secs(31 * 60)).unwrap(),
            },
        );

        prune_pending_add_plans(&mut plans, now);
        assert!(plans.contains_key("fresh"));
        assert!(!plans.contains_key("stale"));
    }

    #[test]
    fn next_add_plan_id_has_the_expected_shape_and_is_unique() {
        let first = next_add_plan_id();
        assert!(first.starts_with("add-plan-"), "{first}");
        let rest = first.strip_prefix("add-plan-").unwrap();
        let (millis, count) = rest.split_once('-').unwrap();
        assert!(!millis.is_empty() && millis.bytes().all(|b| b.is_ascii_digit()));
        assert!(!count.is_empty() && count.bytes().all(|b| b.is_ascii_digit()));
        assert_ne!(first, next_add_plan_id(), "consecutive ids must differ");
    }

    #[test]
    fn next_operation_plan_id_has_prefix_shape_and_is_unique() {
        let first = next_operation_plan_id("trash-plan");
        assert!(first.starts_with("trash-plan-"), "{first}");
        let rest = first.strip_prefix("trash-plan-").unwrap();
        let (millis, count) = rest.split_once('-').unwrap();
        assert!(!millis.is_empty() && millis.bytes().all(|b| b.is_ascii_digit()));
        assert!(!count.is_empty() && count.bytes().all(|b| b.is_ascii_digit()));
        assert_ne!(first, next_operation_plan_id("trash-plan"));
    }

    #[test]
    fn add_plan_dto_serializes_snake_case() {
        use r36_core::add_roms::{
            AddConflict, AddItemAction, AddPlanItem, AddPlanSummary, AddSourceFile, ConflictKind,
        };
        use r36_core::model::RomFormat;

        let item = AddPlanItem {
            id: "/src/Game.gba".to_string(),
            primary_source_path: "/src/Game.gba".to_string(),
            title: "Game".to_string(),
            format: RomFormat::SingleFile,
            system_id: Some("gba".to_string()),
            suggested_system_id: Some("gba".to_string()),
            classification_reason: "Extension .gba maps to gba".to_string(),
            classification_ambiguous: false,
            source_files: vec![AddSourceFile {
                source_path: "/src/Game.gba".to_string(),
                relative_name: "Game.gba".to_string(),
                size_bytes: 4,
                sha256: "abc".to_string(),
            }],
            primary_destination_path: Some("gba/Game.gba".to_string()),
            destination_paths: vec!["gba/Game.gba".to_string()],
            renamed_destination_paths: vec!["gba/Game (1).gba".to_string()],
            size_bytes: 4,
            sha256: "abc".to_string(),
            conflict: Some(AddConflict {
                kind: ConflictKind::NameAndHash,
                existing_paths: vec!["gba/Game.gba".to_string()],
                duplicate_of: Some("gba/Game.gba".to_string()),
                message: "exists".to_string(),
            }),
            default_action: AddItemAction::Skip,
            blocked: false,
            error: None,
            warnings: Vec::new(),
            selected_by_default: false,
            metadata: None,
        };
        let plan = AddPlan {
            id: "add-plan-1".to_string(),
            root: "/tmp/library".to_string(),
            created_at: "2026-01-01T00:00:00Z".to_string(),
            expires_at: "2026-01-01T00:15:00Z".to_string(),
            items: vec![item],
            summary: AddPlanSummary {
                total_items: 1,
                conflict_items: 1,
                ..AddPlanSummary::default()
            },
            library_systems: vec!["gba".to_string()],
            available_systems: Vec::new(),
            warnings: Vec::new(),
        };
        let json = serde_json::to_value(&plan).unwrap();
        assert_eq!(json["id"], "add-plan-1");
        assert_eq!(json["library_systems"], serde_json::json!(["gba"]));
        assert_eq!(json["items"][0]["system_id"], "gba");
        assert_eq!(json["items"][0]["primary_destination_path"], "gba/Game.gba");
        assert_eq!(json["items"][0]["default_action"], "skip");
        assert_eq!(json["items"][0]["conflict"]["kind"], "name_and_hash");
        assert_eq!(
            json["items"][0]["conflict"]["existing_paths"][0],
            "gba/Game.gba"
        );
        assert_eq!(json["summary"]["conflict_items"], 1);

        let decision = AddItemDecision {
            item_id: "/src/Game.gba".to_string(),
            action: AddItemAction::Replace,
        };
        let decision_json = serde_json::to_value(&decision).unwrap();
        assert_eq!(decision_json["item_id"], "/src/Game.gba");
        assert_eq!(decision_json["action"], "replace");
    }

    #[test]
    fn queue_dtos_serialize_snake_case() {
        use crate::queue::{QueueJob, QueueJobStatus, QueueProgress, QueueSnapshot};

        let job = QueueJob {
            id: "op-0001".to_string(),
            kind: "add_roms".to_string(),
            root: "/tmp/library".to_string(),
            title: "Add 1 ROM".to_string(),
            status: QueueJobStatus::Running,
            progress: QueueProgress {
                percent: 50.0,
                item_index: 1,
                item_total: 2,
                file_index: 1,
                file_total: 2,
                bytes_done: 5,
                bytes_total: 10,
                current_file: Some("game.gba".to_string()),
                phase: "copying".to_string(),
                message: "game.gba".to_string(),
                cancelling: true,
            },
            created_at: "2026-01-01T00:00:00Z".to_string(),
            started_at: Some("2026-01-01T00:00:01Z".to_string()),
            finished_at: None,
            result: None,
            error: None,
        };
        let snapshot = QueueSnapshot {
            active: vec![job],
            waiting: Vec::new(),
            finished: Vec::new(),
        };
        let json = serde_json::to_value(&snapshot).unwrap();
        assert_eq!(json["active"][0]["status"], "running");
        assert_eq!(json["active"][0]["progress"]["item_index"], 1);
        assert_eq!(json["active"][0]["progress"]["bytes_total"], 10);
        assert_eq!(json["active"][0]["progress"]["cancelling"], true);
        assert_eq!(json["waiting"], serde_json::json!([]));
        assert_eq!(json["finished"], serde_json::json!([]));
    }

    #[test]
    fn add_plan_user_message_errors_are_friendly() {
        let empty = CoreError::InvalidData("Select at least one ROM file to add.".to_string());
        assert_eq!(user_message(&empty), "Select at least one ROM file to add.");
        let changed = CoreError::InvalidData(
            "A destination changed since the preview. Create a new preview.".to_string(),
        );
        assert_eq!(
            user_message(&changed),
            "A destination changed since the preview. Create a new preview."
        );
    }

    #[test]
    fn prune_pending_operations_drops_only_stale_entries() {
        use r36_core::trash::{TrashPlanItem, TrashPlanSummary};
        let stub = |id: &str| PendingOperation {
            plan: PendingOperationPlan::Trash(TrashPlan {
                id: id.to_string(),
                root: "/tmp/library".to_string(),
                created_at: String::new(),
                expires_at: String::new(),
                items: vec![TrashPlanItem {
                    id: "gba/game.gba".to_string(),
                    system_id: "gba".to_string(),
                    title: "Game".to_string(),
                    format: r36_core::model::RomFormat::SingleFile,
                    primary_path: "gba/game.gba".to_string(),
                    files: Vec::new(),
                    size_bytes: 0,
                    warnings: Vec::new(),
                    blocked: false,
                    error: None,
                }],
                summary: TrashPlanSummary::default(),
                warnings: Vec::new(),
            }),
            created_at: Instant::now(),
        };
        let now = Instant::now();
        let mut plans = HashMap::new();
        let mut fresh = stub("trash-plan-fresh");
        fresh.created_at = now;
        let mut stale = stub("trash-plan-stale");
        stale.created_at = now.checked_sub(Duration::from_secs(31 * 60)).unwrap();
        plans.insert("fresh".to_string(), fresh);
        plans.insert("stale".to_string(), stale);
        prune_pending_operations(&mut plans, now);
        assert!(plans.contains_key("fresh"));
        assert!(!plans.contains_key("stale"));
    }

    #[test]
    fn library_path_equivalence_accepts_trailing_slash_and_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let real = std::fs::canonicalize(dir.path()).unwrap();
        let a = real.to_string_lossy().into_owned();
        let with_slash = format!("{a}/");
        assert!(paths_refer_to_same_library(&a, &with_slash));
        #[cfg(unix)]
        {
            let link = dir
                .path()
                .parent()
                .unwrap()
                .join(format!("r36tools-link-{}", std::process::id()));
            let _ = std::fs::remove_file(&link);
            std::os::unix::fs::symlink(&real, &link).unwrap();
            let link_str = link.to_string_lossy().into_owned();
            assert!(paths_refer_to_same_library(&a, &link_str));
            assert!(!paths_refer_to_same_library(&a, "/tmp/some-other-library"));
            let _ = std::fs::remove_file(&link);
        }
    }

    #[test]
    fn metadata_audit_record_is_non_undoable_and_complete() {
        use r36_core::metadata::{MetadataApplyResult, MetadataPlan};

        let plan = MetadataPlan {
            id: "metadata-1".to_string(),
            root: "/tmp/library".to_string(),
            system_id: "gba".to_string(),
            system_name: "Game Boy Advance".to_string(),
            gamelist_path: "/tmp/library/gba/gamelist.xml".to_string(),
            gamelist_exists: true,
            gamelist_hash: "hash".to_string(),
            entries: Vec::new(),
            summary: Default::default(),
            created_at: String::new(),
            expires_at: String::new(),
            warnings: Vec::new(),
        };
        let result = MetadataApplyResult {
            applied_rom_ids: vec!["game.gba".to_string()],
            gamelist_path: "gba/gamelist.xml".to_string(),
            gamelist_created: false,
            fields_added: 2,
            fields_preserved: 1,
            media_downloaded: vec!["gba/images/game.png".to_string()],
            media_skipped: Vec::new(),
            backup_path: Some("gba/.r36tools/backups/x".to_string()),
            warnings: vec!["a warning".to_string()],
        };
        let record = build_metadata_audit_record(
            "metadata-123".to_string(),
            "2027-01-01T00:00:00Z".to_string(),
            &plan,
            &result,
        );
        assert_eq!(record.operation_type, HistoryOperationType::ApplyMetadata);
        assert_eq!(record.state, HistoryState::Completed);
        assert!(!record.reversible);
        assert!(record.undo_data_json.is_none());
        assert_eq!(record.items_count, 1);
        assert_eq!(record.files_count, 1);
        assert_eq!(record.title, "Apply metadata");
        assert_eq!(record.library_name, "library");
        assert!(record.affected_paths.contains(&"gba/game.gba".to_string()));
        assert!(
            record
                .affected_paths
                .contains(&"gba/gamelist.xml".to_string())
        );
        assert!(
            record
                .affected_paths
                .contains(&"gba/images/game.png".to_string())
        );
        assert!(record.plan_summary.contains("2 fields added"));
        assert!(record.plan_summary.contains("1 media downloaded"));

        let history = r36_core::history::HistoryStore::open_in_memory().unwrap();
        let stored = history.record(&record).unwrap();
        assert_eq!(stored.operation_type, HistoryOperationType::ApplyMetadata);
        assert!(!stored.reversible);
        let filter = r36_core::history::HistoryFilter {
            result: Some(HistoryState::Completed),
            ..Default::default()
        };
        assert_eq!(history.list(&filter).unwrap().len(), 1);
    }

    #[test]
    fn operation_plan_dtos_serialize_snake_case_fields() {
        use r36_core::trash::{
            DeletePlanSummary, DeleteTrashPlan, RestorePlanSummary, TrashPlanSummary,
        };
        let trash = TrashPlan {
            id: "trash-plan-1".to_string(),
            root: "/tmp/library".to_string(),
            created_at: String::new(),
            expires_at: String::new(),
            items: Vec::new(),
            summary: TrashPlanSummary {
                total_items: 2,
                ready_items: 2,
                blocked_items: 0,
                total_files: 4,
                rom_files: 3,
                media_files: 1,
                total_bytes: 128,
            },
            warnings: Vec::new(),
        };
        let json = serde_json::to_value(&trash).unwrap();
        assert_eq!(json["summary"]["total_items"], 2);
        assert_eq!(json["summary"]["ready_items"], 2);
        assert_eq!(json["summary"]["blocked_items"], 0);
        assert_eq!(json["summary"]["total_files"], 4);
        assert_eq!(json["summary"]["rom_files"], 3);
        assert_eq!(json["summary"]["media_files"], 1);
        assert_eq!(json["summary"]["total_bytes"], 128);

        let restore = RestorePlan {
            id: "restore-plan-1".to_string(),
            root: "/tmp/library".to_string(),
            created_at: String::new(),
            expires_at: String::new(),
            items: Vec::new(),
            summary: RestorePlanSummary {
                total_items: 1,
                restorable_items: 0,
                conflicted_items: 1,
                total_files: 2,
                total_bytes: 65,
            },
            warnings: Vec::new(),
        };
        let json = serde_json::to_value(&restore).unwrap();
        assert_eq!(json["summary"]["restorable_items"], 0);
        assert_eq!(json["summary"]["conflicted_items"], 1);
        assert_eq!(json["summary"]["total_bytes"], 65);

        let delete = DeleteTrashPlan {
            id: "delete-plan-1".to_string(),
            root: "/tmp/library".to_string(),
            created_at: String::new(),
            expires_at: String::new(),
            empty_trash: true,
            irreversible: true,
            items: Vec::new(),
            summary: DeletePlanSummary {
                total_items: 1,
                total_files: 1,
                total_bytes: 32,
            },
            warnings: Vec::new(),
        };
        let json = serde_json::to_value(&delete).unwrap();
        assert_eq!(json["empty_trash"], true);
        assert_eq!(json["irreversible"], true);
        assert_eq!(json["summary"]["total_files"], 1);
    }
}
