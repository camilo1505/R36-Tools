//! Validated undo planning and execution for Trash, Restore and Add.
//!
//! Undo data is stored as JSON on history operations. Validation always runs
//! against current filesystem state; execution revalidates before writing.

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use chrono::{DateTime, Duration, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};

use crate::add_roms::{AddAppliedItem, AddGamelistState, AddOperationStatus, AppliedFile};
use crate::error::Result;
use crate::history::{HistoryOperation, HistoryOperationType, UndoState};
use crate::library::scan_library;
use crate::logs::{LogLevel, Logger};
use crate::trash::{
    GamelistHash, ItemError, RestoredItemRecord, TRASH_DIR, TrashFileEntry, TrashFileKind,
    TrashItemInput, TrashManifest, TrashPlanFile, TrashProgress, TrashedItemRecord,
    gamelist_hash_at, manifest_files_are_intact, read_trash_manifest, restore_manifests,
    run_trash_items, safe_existing_file, sha256_file, trash_single_item, validate_destination_path,
    validate_relative_path,
};

pub const UNDO_CATEGORY: &str = "history";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StoredUndoData {
    UndoTrash {
        items: Vec<TrashedItemRecord>,
        gamelist_hashes_after: Vec<GamelistHash>,
    },
    UndoRestore {
        items: Vec<RestoredItemRecord>,
        gamelist_hashes_after: Vec<GamelistHash>,
    },
    UndoAdd {
        added_items: Vec<AddAppliedItem>,
        media_files: Vec<AppliedFile>,
        gamelist_states: Vec<AddGamelistState>,
        used_replace: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UndoPlanItem {
    pub kind: String,
    pub title: String,
    pub system_id: String,
    pub paths: Vec<String>,
    pub files: Vec<TrashFileEntry>,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct UndoPlanSummary {
    pub total_items: usize,
    pub total_files: usize,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UndoPlan {
    pub id: String,
    pub root: String,
    pub operation_id: String,
    pub operation_title: String,
    pub operation_type: HistoryOperationType,
    pub action: String,
    pub items: Vec<UndoPlanItem>,
    pub summary: UndoPlanSummary,
    pub undoable: bool,
    pub reason: Option<String>,
    pub created_at: String,
    pub expires_at: String,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct UndoOperationResult {
    pub status: AddOperationStatus,
    pub items_processed: usize,
    pub files_moved: usize,
    pub bytes_moved: u64,
    pub warnings: Vec<String>,
    pub error: Option<String>,
    pub duration_ms: u64,
    pub trashed_items: Vec<TrashedItemRecord>,
    pub restored_items: Vec<RestoredItemRecord>,
    pub created_trash_ids: Vec<String>,
    pub gamelist_hashes_after: Vec<GamelistHash>,
}

fn log_undo(logger: Option<&Logger>, level: LogLevel, message: &str, details: Option<&str>) {
    if let Some(logger) = logger {
        logger.log(level, UNDO_CATEGORY, message, details);
    }
}

fn reason(text: &str) -> String {
    if text.starts_with("Undo unavailable:") {
        text.to_string()
    } else {
        format!("Undo unavailable: {text}")
    }
}

fn parse_data(operation: &HistoryOperation) -> std::result::Result<StoredUndoData, String> {
    let Some(json) = operation.undo_data_json.as_deref() else {
        return Err(reason("this operation cannot be undone."));
    };
    serde_json::from_str(json).map_err(|_| reason("the recorded undo data is invalid."))
}

fn validate_base(operation: &HistoryOperation) -> std::result::Result<(), String> {
    if operation.undo_state == UndoState::Used || operation.undone_by.is_some() {
        return Err(reason("this operation was already undone."));
    }
    if !operation.reversible || operation.undo_data_json.is_none() {
        return Err(reason("this operation cannot be undone."));
    }
    if !matches!(
        operation.state,
        crate::history::HistoryState::Completed | crate::history::HistoryState::PartiallyCompleted
    ) {
        return Err(reason("only completed operations can be undone."));
    }
    Ok(())
}

fn check_gamelist_hashes(root: &Path, hashes: &[GamelistHash]) -> std::result::Result<(), String> {
    for expected in hashes {
        let path = root.join(&expected.gamelist_path);
        let current = gamelist_hash_at(&path).unwrap_or_else(|_| "missing".to_string());
        if current != expected.hash {
            return Err(reason("gamelist.xml changed after this operation."));
        }
    }
    Ok(())
}

fn ensure_destination_free(root: &Path, relative: &str) -> std::result::Result<(), String> {
    let root_canonical = root
        .canonicalize()
        .map_err(|_| reason("the library folder is missing."))?;
    let destination = validate_destination_path(&root_canonical, relative)
        .map_err(|_| reason("files changed after this operation."))?;
    if fs::symlink_metadata(&destination).is_ok() {
        return Err(reason("an original path is occupied."));
    }
    Ok(())
}

fn validate_trash_files(
    root: &Path,
    manifest: &TrashManifest,
    full: bool,
) -> std::result::Result<(), String> {
    let root_canonical = root
        .canonicalize()
        .map_err(|_| reason("the library folder is missing."))?;
    let trash_root = root_canonical.join(TRASH_DIR);
    for file in &manifest.files {
        let absolute = trash_root.join(&file.trash_path);
        match fs::symlink_metadata(&absolute) {
            Err(_) => return Err(reason("a trashed file is missing.")),
            Ok(metadata) => {
                if metadata.file_type().is_symlink() || !metadata.is_file() {
                    return Err(reason("a trashed file is missing."));
                }
                if metadata.len() != file.size_bytes {
                    return Err(reason("files changed after this operation."));
                }
            }
        }
    }
    if full {
        manifest_files_are_intact(&root_canonical, manifest, true).map_err(|error| {
            let text = error.to_string();
            if text.contains("not found") || text.contains("escapes") || text.contains("symbolic") {
                reason("a trashed file is missing.")
            } else {
                reason("files changed after this operation.")
            }
        })?;
    }
    Ok(())
}

fn validate_undo_trash_full(
    root: &Path,
    items: &[TrashedItemRecord],
    hashes: &[GamelistHash],
    full: bool,
) -> std::result::Result<(), String> {
    if items.is_empty() {
        return Err(reason("this operation cannot be undone."));
    }
    for item in items {
        let manifest = read_trash_manifest(root, &item.trash_id)
            .map_err(|_| reason("a trashed file is missing."))?;
        if manifest.rom_id != item.rom_id || manifest.system_id != item.system_id {
            return Err(reason("files changed after this operation."));
        }
        validate_trash_files(root, &manifest, full)?;
        for file in &manifest.files {
            ensure_destination_free(root, &file.original_path)?;
        }
    }
    check_gamelist_hashes(root, hashes)?;
    Ok(())
}

fn validate_restore_original_files(
    root: &Path,
    manifest: &TrashManifest,
    full: bool,
) -> std::result::Result<(), String> {
    let root_canonical = root
        .canonicalize()
        .map_err(|_| reason("the library folder is missing."))?;
    for file in &manifest.files {
        let canonical = safe_existing_file(&root_canonical, &file.original_path)
            .map_err(|_| reason("files changed after this operation."))?;
        let metadata = fs::symlink_metadata(&canonical)
            .map_err(|_| reason("files changed after this operation."))?;
        if metadata.len() != file.size_bytes {
            return Err(reason("files changed after this operation."));
        }
        if full {
            let hash = sha256_file(&canonical)
                .map_err(|_| reason("files changed after this operation."))?;
            if hash != file.sha256 {
                return Err(reason("files changed after this operation."));
            }
        }
    }
    Ok(())
}

fn validate_undo_restore_full(
    root: &Path,
    items: &[RestoredItemRecord],
    hashes: &[GamelistHash],
    full: bool,
) -> std::result::Result<(), String> {
    if items.is_empty() {
        return Err(reason("this operation cannot be undone."));
    }
    let root_canonical = root
        .canonicalize()
        .map_err(|_| reason("the library folder is missing."))?;
    let trash_root = root_canonical.join(TRASH_DIR);
    for item in items {
        if fs::symlink_metadata(trash_root.join(&item.manifest.id)).is_ok() {
            return Err(reason("the Trash item id is already in use."));
        }
        for file in &item.manifest.files {
            validate_relative_path(&file.original_path)
                .map_err(|_| reason("files changed after this operation."))?;
        }
        validate_restore_original_files(root, &item.manifest, full)?;
    }
    check_gamelist_hashes(root, hashes)?;
    Ok(())
}

fn validate_undo_add_full(
    root: &Path,
    data: &StoredUndoData,
    full: bool,
) -> std::result::Result<(), String> {
    let StoredUndoData::UndoAdd {
        added_items,
        media_files,
        gamelist_states,
        used_replace,
    } = data
    else {
        return Err(reason("the recorded undo data is invalid."));
    };
    if *used_replace {
        return Err(reason("this operation used Replace and cannot be undone."));
    }
    if added_items.is_empty() {
        return Err(reason("this operation cannot be undone."));
    }
    let root_canonical = root
        .canonicalize()
        .map_err(|_| reason("the library folder is missing."))?;
    for item in added_items {
        for file in &item.files {
            let canonical = safe_existing_file(&root_canonical, &file.path)
                .map_err(|_| reason("files changed after this operation."))?;
            let metadata = fs::symlink_metadata(&canonical)
                .map_err(|_| reason("files changed after this operation."))?;
            if metadata.len() != file.size_bytes {
                return Err(reason("files changed after this operation."));
            }
            if full {
                let hash = sha256_file(&canonical)
                    .map_err(|_| reason("files changed after this operation."))?;
                if hash != file.sha256 {
                    return Err(reason("files changed after this operation."));
                }
            }
        }
    }
    for file in media_files {
        let canonical = safe_existing_file(&root_canonical, &file.path)
            .map_err(|_| reason("files changed after this operation."))?;
        let metadata = fs::symlink_metadata(&canonical)
            .map_err(|_| reason("files changed after this operation."))?;
        if metadata.len() != file.size_bytes {
            return Err(reason("files changed after this operation."));
        }
        if full {
            let hash = sha256_file(&canonical)
                .map_err(|_| reason("files changed after this operation."))?;
            if hash != file.sha256 {
                return Err(reason("files changed after this operation."));
            }
        }
    }
    // Ensure the added ROMs still exist as complete entries with the same file
    // set (nothing was added to or removed from the set since the Add).
    let inventory = scan_library(root).map_err(|_| reason("the library folder is missing."))?;
    for item in added_items {
        let Some(rom) = inventory
            .systems
            .iter()
            .flat_map(|system| system.roms.iter())
            .find(|rom| rom.id == item.id)
        else {
            return Err(reason("files changed after this operation."));
        };
        if rom.incomplete {
            return Err(reason("files changed after this operation."));
        }
        let mut current: Vec<&str> = rom.files.iter().map(|file| file.path.as_str()).collect();
        let mut expected: Vec<&str> = item.files.iter().map(|file| file.path.as_str()).collect();
        current.sort_unstable();
        expected.sort_unstable();
        if current != expected {
            return Err(reason("files changed after this operation."));
        }
    }
    for state in gamelist_states {
        let current = gamelist_hash_at(&root.join(&state.gamelist_path))
            .unwrap_or_else(|_| "missing".to_string());
        if current != state.hash {
            return Err(reason("gamelist.xml changed after this operation."));
        }
    }
    Ok(())
}

fn validate_undo_full_data(
    root: &Path,
    data: &StoredUndoData,
    full: bool,
) -> std::result::Result<(), String> {
    match data {
        StoredUndoData::UndoTrash {
            items,
            gamelist_hashes_after,
        } => validate_undo_trash_full(root, items, gamelist_hashes_after, full),
        StoredUndoData::UndoRestore {
            items,
            gamelist_hashes_after,
        } => validate_undo_restore_full(root, items, gamelist_hashes_after, full),
        StoredUndoData::UndoAdd { .. } => validate_undo_add_full(root, data, full),
    }
}

fn validate_operation(
    root: &Path,
    operation: &HistoryOperation,
    full: bool,
) -> std::result::Result<StoredUndoData, String> {
    validate_base(operation)?;
    let data = parse_data(operation)?;
    validate_undo_full_data(root, &data, full)?;
    Ok(data)
}

pub fn validate_undo_quick(
    root: &Path,
    operation: &HistoryOperation,
) -> std::result::Result<(), String> {
    validate_operation(root, operation, false).map(|_| ())
}

fn action_for(data: &StoredUndoData) -> &'static str {
    match data {
        StoredUndoData::UndoTrash { .. } => "undo_trash",
        StoredUndoData::UndoRestore { .. } => "undo_restore",
        StoredUndoData::UndoAdd { .. } => "undo_add",
    }
}

fn action_for_operation(operation: &HistoryOperation) -> &'static str {
    match operation.operation_type {
        HistoryOperationType::Trash => "undo_trash",
        HistoryOperationType::Restore => "undo_restore",
        HistoryOperationType::AddRom => "undo_add",
        _ => "undo",
    }
}

fn entries_from_manifest(manifest: &TrashManifest) -> Vec<TrashFileEntry> {
    manifest
        .files
        .iter()
        .map(|file| TrashFileEntry {
            original_path: file.original_path.clone(),
            kind: file.kind,
            size_bytes: file.size_bytes,
        })
        .collect()
}

fn attach_media_to_items(
    items: &mut [UndoPlanItem],
    media_files: &[AppliedFile],
) -> std::result::Result<(), String> {
    for file in media_files {
        let system_id = file
            .path
            .split('/')
            .next()
            .ok_or_else(|| reason("files changed after this operation."))?;
        let Some(item) = items.iter_mut().find(|item| item.system_id == system_id) else {
            return Err(reason("files changed after this operation."));
        };
        item.paths.push(file.path.clone());
        item.size_bytes += file.size_bytes;
        item.files.push(TrashFileEntry {
            original_path: file.path.clone(),
            kind: TrashFileKind::Media,
            size_bytes: file.size_bytes,
        });
    }
    Ok(())
}

fn build_undo_plan(
    root: &Path,
    operation: &HistoryOperation,
    data: &StoredUndoData,
    now: DateTime<Utc>,
) -> UndoPlan {
    let mut items = Vec::new();
    let mut warnings = Vec::new();
    match data {
        StoredUndoData::UndoTrash { items: records, .. } => {
            for record in records {
                match read_trash_manifest(root, &record.trash_id) {
                    Ok(manifest) => {
                        warnings.extend(manifest.media_warnings.clone());
                        items.push(UndoPlanItem {
                            kind: "trash_restore".to_string(),
                            title: manifest.title.clone(),
                            system_id: manifest.system_id.clone(),
                            paths: manifest
                                .files
                                .iter()
                                .map(|file| file.original_path.clone())
                                .collect(),
                            files: entries_from_manifest(&manifest),
                            size_bytes: manifest.size_bytes,
                        });
                    }
                    Err(_) => {}
                }
            }
        }
        StoredUndoData::UndoRestore { items: records, .. } => {
            for record in records {
                let manifest = &record.manifest;
                warnings.extend(manifest.media_warnings.clone());
                let files = entries_from_manifest(manifest);
                items.push(UndoPlanItem {
                    kind: "restore_to_trash".to_string(),
                    title: manifest.title.clone(),
                    system_id: manifest.system_id.clone(),
                    paths: files
                        .iter()
                        .map(|file| file.original_path.clone())
                        .collect(),
                    files,
                    size_bytes: manifest.size_bytes,
                });
            }
        }
        StoredUndoData::UndoAdd {
            added_items,
            media_files,
            ..
        } => {
            for item in added_items {
                let files: Vec<TrashFileEntry> = item
                    .files
                    .iter()
                    .map(|file| TrashFileEntry {
                        original_path: file.path.clone(),
                        kind: TrashFileKind::Rom,
                        size_bytes: file.size_bytes,
                    })
                    .collect();
                items.push(UndoPlanItem {
                    kind: "add_to_trash".to_string(),
                    title: item.title.clone(),
                    system_id: item.system_id.clone(),
                    paths: files
                        .iter()
                        .map(|file| file.original_path.clone())
                        .collect(),
                    files,
                    size_bytes: item.files.iter().map(|file| file.size_bytes).sum(),
                });
            }
            if attach_media_to_items(&mut items, media_files).is_err() {
                // Validated data cannot hit this; leave media reported as warning.
                warnings.push("Some added media could not be matched to a ROM.".to_string());
            }
        }
    }
    let summary = UndoPlanSummary {
        total_items: items.len(),
        total_files: items.iter().map(|item| item.files.len()).sum(),
        total_bytes: items.iter().map(|item| item.size_bytes).sum(),
    };
    UndoPlan {
        id: String::new(),
        root: root.to_string_lossy().into_owned(),
        operation_id: operation.id.clone(),
        operation_title: operation.title.clone(),
        operation_type: operation.operation_type,
        action: action_for(data).to_string(),
        items,
        summary,
        undoable: true,
        reason: None,
        created_at: now.to_rfc3339_opts(SecondsFormat::Secs, true),
        expires_at: (now + Duration::minutes(15)).to_rfc3339_opts(SecondsFormat::Secs, true),
        warnings,
    }
}

pub fn plan_undo(
    root: &Path,
    operation: &HistoryOperation,
    now: DateTime<Utc>,
    logger: Option<&Logger>,
) -> Result<UndoPlan> {
    let unavailable = |why: String| UndoPlan {
        id: String::new(),
        root: root.to_string_lossy().into_owned(),
        operation_id: operation.id.clone(),
        operation_title: operation.title.clone(),
        operation_type: operation.operation_type,
        action: action_for_operation(operation).to_string(),
        items: Vec::new(),
        summary: UndoPlanSummary::default(),
        undoable: false,
        reason: Some(why),
        created_at: now.to_rfc3339_opts(SecondsFormat::Secs, true),
        expires_at: (now + Duration::minutes(15)).to_rfc3339_opts(SecondsFormat::Secs, true),
        warnings: Vec::new(),
    };
    let data = match validate_operation(root, operation, true) {
        Ok(data) => data,
        Err(why) => {
            log_undo(
                logger,
                LogLevel::Warn,
                "Undo unavailable",
                Some(&format!("operation={} reason={why}", operation.id)),
            );
            return Ok(unavailable(why));
        }
    };
    let plan = build_undo_plan(root, operation, &data, now);
    log_undo(
        logger,
        LogLevel::Info,
        "Undo plan ready",
        Some(&format!(
            "operation={} action={} items={} files={} bytes={}",
            operation.id,
            plan.action,
            plan.summary.total_items,
            plan.summary.total_files,
            plan.summary.total_bytes
        )),
    );
    Ok(plan)
}

pub fn validate_undo_full(
    root: &Path,
    operation: &HistoryOperation,
    logger: Option<&Logger>,
) -> std::result::Result<UndoPlan, String> {
    let now = Utc::now();
    let data = validate_operation(root, operation, true)?;
    let plan = build_undo_plan(root, operation, &data, now);
    log_undo(
        logger,
        LogLevel::Info,
        "Undo fully validated",
        Some(&format!(
            "operation={} action={}",
            operation.id, plan.action
        )),
    );
    Ok(plan)
}

fn failed_result(error: String) -> UndoOperationResult {
    UndoOperationResult {
        status: AddOperationStatus::Failed,
        error: Some(error),
        ..UndoOperationResult::default()
    }
}

fn update_gamelist_hashes(root: &Path, systems: &[String], existing: &mut Vec<GamelistHash>) {
    for system_id in systems {
        existing.retain(|hash| &hash.system_id != system_id);
        let gamelist_path = format!("{system_id}/gamelist.xml");
        let hash =
            gamelist_hash_at(&root.join(&gamelist_path)).unwrap_or_else(|_| "missing".to_string());
        existing.push(GamelistHash {
            system_id: system_id.clone(),
            gamelist_path,
            hash,
        });
    }
}

pub fn execute_undo_plan(
    root: &Path,
    plan: &UndoPlan,
    operation_id: &str,
    source_operation: &HistoryOperation,
    logger: Option<&Logger>,
    cancel: Option<&AtomicBool>,
    mut progress: Option<&mut dyn FnMut(&TrashProgress)>,
) -> Result<UndoOperationResult> {
    let started = Utc::now();
    let data = match validate_operation(root, source_operation, true) {
        Ok(data) => data,
        Err(why) => {
            log_undo(
                logger,
                LogLevel::Warn,
                "Undo execution rejected",
                Some(&format!(
                    "operation={} source={} reason={why}",
                    operation_id, source_operation.id
                )),
            );
            return Ok(failed_result(why));
        }
    };
    log_undo(
        logger,
        LogLevel::Info,
        "Undo operation started",
        Some(&format!(
            "operation={} source={} action={}",
            operation_id, source_operation.id, plan.action
        )),
    );
    let result = match data {
        StoredUndoData::UndoTrash { items, .. } => {
            let mut manifests: Vec<TrashManifest> = Vec::new();
            for item in &items {
                match read_trash_manifest(root, &item.trash_id) {
                    Ok(manifest) => manifests.push(manifest),
                    Err(error) => {
                        return Ok(failed_result(reason(&format!(
                            "a trashed file is missing ({error})."
                        ))));
                    }
                }
            }
            let restored = restore_manifests(
                root,
                &manifests,
                operation_id,
                logger,
                cancel,
                true,
                progress,
            )?;
            UndoOperationResult {
                status: restored.status,
                items_processed: restored.items_restored,
                files_moved: restored.files_moved,
                bytes_moved: restored.bytes_moved,
                warnings: restored.warnings,
                error: restored.error,
                duration_ms: restored.duration_ms,
                trashed_items: Vec::new(),
                restored_items: restored.restored_items,
                created_trash_ids: Vec::new(),
                gamelist_hashes_after: restored.gamelist_hashes_after,
            }
        }
        StoredUndoData::UndoRestore { items, .. } => {
            let mut result = UndoOperationResult::default();
            let mut touched_systems: Vec<String> = Vec::new();
            let is_cancelled = || {
                cancel
                    .map(|flag| flag.load(Ordering::Relaxed))
                    .unwrap_or(false)
            };
            for (index, record) in items.iter().enumerate() {
                if is_cancelled() {
                    result.status = AddOperationStatus::Cancelled;
                    break;
                }
                if let Some(callback) = progress.as_deref_mut() {
                    callback(&TrashProgress {
                        phase: "undoing".to_string(),
                        item_index: index,
                        item_total: items.len(),
                        file_index: 0,
                        file_total: items.iter().map(|item| item.manifest.files.len()).sum(),
                        bytes_done: result.bytes_moved,
                        bytes_total: items.iter().map(|item| item.manifest.size_bytes).sum(),
                        current_file: Some(record.manifest.rom_id.clone()),
                        message: format!("Moving {} back to Trash", record.manifest.title),
                    });
                }
                let manifest = &record.manifest;
                let input = TrashItemInput {
                    id: manifest.rom_id.clone(),
                    system_id: manifest.system_id.clone(),
                    title: manifest.title.clone(),
                    format: manifest.format,
                    primary_path: manifest.rom_id.clone(),
                    files: manifest
                        .files
                        .iter()
                        .map(|file| TrashPlanFile {
                            path: file.original_path.clone(),
                            kind: file.kind,
                            size_bytes: file.size_bytes,
                        })
                        .collect(),
                    warnings: manifest.media_warnings.clone(),
                };
                match trash_single_item(
                    root,
                    &input,
                    operation_id,
                    Some(&manifest.id),
                    logger,
                    cancel,
                ) {
                    Ok(record) => {
                        if !touched_systems.contains(&record.system_id) {
                            touched_systems.push(record.system_id.clone());
                        }
                        result.items_processed += 1;
                        result.files_moved += record.files.len();
                        result.bytes_moved += record.size_bytes;
                        result.warnings.extend(input.warnings.clone());
                        result.created_trash_ids.push(record.trash_id.clone());
                        result.trashed_items.push(record);
                        if is_cancelled() {
                            result.status = AddOperationStatus::Cancelled;
                            break;
                        }
                    }
                    Err(ItemError::Cancelled) => {
                        result.status = AddOperationStatus::Cancelled;
                        break;
                    }
                    Err(ItemError::Failed(error)) => {
                        result.status = AddOperationStatus::Failed;
                        result.error = Some(error);
                        break;
                    }
                }
            }
            update_gamelist_hashes(root, &touched_systems, &mut result.gamelist_hashes_after);
            result
        }
        StoredUndoData::UndoAdd {
            added_items,
            media_files,
            ..
        } => {
            let mut inputs: Vec<TrashItemInput> = Vec::new();
            let mut first_index_for_system: HashMap<String, usize> = HashMap::new();
            for item in &added_items {
                let index = inputs.len();
                first_index_for_system
                    .entry(item.system_id.clone())
                    .or_insert(index);
                inputs.push(TrashItemInput {
                    id: item.id.clone(),
                    system_id: item.system_id.clone(),
                    title: item.title.clone(),
                    format: item.format,
                    primary_path: item.id.clone(),
                    files: item
                        .files
                        .iter()
                        .map(|file| TrashPlanFile {
                            path: file.path.clone(),
                            kind: TrashFileKind::Rom,
                            size_bytes: file.size_bytes,
                        })
                        .collect(),
                    warnings: Vec::new(),
                });
            }
            for file in &media_files {
                let system_id = file.path.split('/').next().unwrap_or("");
                let Some(index) = first_index_for_system.get(system_id).copied() else {
                    return Ok(failed_result(reason("files changed after this operation.")));
                };
                inputs[index].files.push(TrashPlanFile {
                    path: file.path.clone(),
                    kind: TrashFileKind::Media,
                    size_bytes: file.size_bytes,
                });
            }
            let outcome = run_trash_items(root, &inputs, operation_id, logger, cancel, progress)?;
            let mut result = UndoOperationResult {
                status: outcome.result.status,
                items_processed: outcome.result.items_trashed,
                files_moved: outcome.result.files_moved,
                bytes_moved: outcome.result.bytes_moved,
                warnings: outcome.result.warnings,
                error: outcome.result.error,
                duration_ms: outcome.result.duration_ms,
                trashed_items: outcome.records,
                restored_items: Vec::new(),
                created_trash_ids: outcome.result.trash_ids,
                gamelist_hashes_after: outcome.result.gamelist_hashes_after,
            };
            // Ensure duration covers the total undo execution.
            result.duration_ms = (Utc::now() - started).num_milliseconds().max(0) as u64;
            result
        }
    };
    let mut result = result;
    result.duration_ms = (Utc::now() - started).num_milliseconds().max(0) as u64;
    log_undo(
        logger,
        match result.status {
            AddOperationStatus::Completed => LogLevel::Info,
            AddOperationStatus::Cancelled => LogLevel::Warn,
            AddOperationStatus::Failed => LogLevel::Error,
        },
        "Undo operation finished",
        Some(&format!(
            "operation={} status={:?} processed={} files={} bytes={} error={}",
            operation_id,
            result.status,
            result.items_processed,
            result.files_moved,
            result.bytes_moved,
            result.error.as_deref().unwrap_or("")
        )),
    );
    if result.status == AddOperationStatus::Failed && result.items_processed == 0 {
        // Keep failure reason in error; no state was written.
    }
    Ok(result)
}
