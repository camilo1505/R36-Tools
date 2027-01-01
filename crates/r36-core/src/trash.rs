//! Safe trash, restore and permanent deletion for complete ROM items.
//!
//! Trash items live under `<library>/.r36tools/trash/<trash-id>/` with a
//! portable `manifest.json` next to the `files/` tree. All moves use
//! same-filesystem renames and roll back per item on failure.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use chrono::{SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::add_roms::{AddOperationStatus, AddProgress};
use crate::error::{CoreError, Result};
use crate::gamelist::{GameList, is_media_field, normalize_game_path};
use crate::library::{display_name, scan_library};
use crate::logs::{LogLevel, Logger};
use crate::model::RomFormat;

pub const TRASH_CATEGORY: &str = "trash";
pub const TRASH_DIR: &str = ".r36tools/trash";
pub const TRASH_MANIFEST_NAME: &str = "manifest.json";
pub const TRASH_MANIFEST_SCHEMA_VERSION: u32 = 1;
const BACKUPS_DIR: &str = ".r36tools/backups";

pub type TrashProgress = AddProgress;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrashFileKind {
    Rom,
    Media,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrashPlanFile {
    pub path: String,
    pub kind: TrashFileKind,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrashPlanItem {
    pub id: String,
    pub system_id: String,
    pub title: String,
    pub format: RomFormat,
    pub primary_path: String,
    pub files: Vec<TrashPlanFile>,
    pub size_bytes: u64,
    pub warnings: Vec<String>,
    pub blocked: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct TrashPlanSummary {
    pub total_items: usize,
    pub ready_items: usize,
    pub blocked_items: usize,
    pub total_files: usize,
    pub rom_files: usize,
    pub media_files: usize,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrashPlan {
    pub id: String,
    pub root: String,
    pub created_at: String,
    pub expires_at: String,
    pub items: Vec<TrashPlanItem>,
    pub summary: TrashPlanSummary,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrashManifestFile {
    pub original_path: String,
    pub trash_path: String,
    pub kind: TrashFileKind,
    pub size_bytes: u64,
    pub sha256: String,
    pub modified_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrashManifestGamelist {
    pub system_id: String,
    pub game_path: String,
    pub existed: bool,
    pub entry_xml: Option<String>,
    pub gamelist_hash_after: String,
    pub backup_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrashManifest {
    pub schema_version: u32,
    pub id: String,
    pub operation_id: String,
    pub library_root: String,
    pub system_id: String,
    pub rom_id: String,
    pub title: String,
    pub format: RomFormat,
    pub kind: String,
    pub size_bytes: u64,
    pub created_at: String,
    pub files: Vec<TrashManifestFile>,
    pub gamelist: Option<TrashManifestGamelist>,
    pub media_warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrashFileEntry {
    pub original_path: String,
    pub kind: TrashFileKind,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrashItemSummary {
    pub id: String,
    pub operation_id: String,
    pub system_id: String,
    pub system_name: String,
    pub title: String,
    pub primary_filename: String,
    pub primary_path: String,
    pub format: RomFormat,
    pub size_bytes: u64,
    pub created_at: String,
    pub files: Vec<TrashFileEntry>,
    pub media_count: usize,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct TrashSnapshot {
    pub root: String,
    pub items: Vec<TrashItemSummary>,
    pub total_items: usize,
    pub total_bytes: u64,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GamelistHash {
    pub system_id: String,
    pub gamelist_path: String,
    pub hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrashedItemRecord {
    pub trash_id: String,
    pub rom_id: String,
    pub system_id: String,
    pub primary_path: String,
    pub files: Vec<String>,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct TrashOperationResult {
    pub status: AddOperationStatus,
    pub items_trashed: usize,
    pub files_moved: usize,
    pub bytes_moved: u64,
    pub items_skipped: usize,
    pub trash_ids: Vec<String>,
    pub warnings: Vec<String>,
    pub error: Option<String>,
    pub duration_ms: u64,
    pub gamelist_hashes_after: Vec<GamelistHash>,
    pub trashed_items: Vec<TrashedItemRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestorePlanItem {
    pub trash_id: String,
    pub title: String,
    pub system_id: String,
    pub primary_path: String,
    pub size_bytes: u64,
    pub files: Vec<TrashFileEntry>,
    pub restorable: bool,
    pub conflict_paths: Vec<String>,
    pub error: Option<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct RestorePlanSummary {
    pub total_items: usize,
    pub restorable_items: usize,
    pub conflicted_items: usize,
    pub total_files: usize,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestorePlan {
    pub id: String,
    pub root: String,
    pub created_at: String,
    pub expires_at: String,
    pub items: Vec<RestorePlanItem>,
    pub summary: RestorePlanSummary,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestoredItemRecord {
    pub trash_id: String,
    pub rom_id: String,
    pub system_id: String,
    pub primary_path: String,
    pub manifest: TrashManifest,
    pub entry_inserted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct RestoreOperationResult {
    pub status: AddOperationStatus,
    pub items_restored: usize,
    pub files_moved: usize,
    pub bytes_moved: u64,
    pub items_blocked: usize,
    pub warnings: Vec<String>,
    pub error: Option<String>,
    pub duration_ms: u64,
    pub restored_items: Vec<RestoredItemRecord>,
    pub gamelist_hashes_after: Vec<GamelistHash>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeletePlanItem {
    pub trash_id: String,
    pub title: String,
    pub system_id: String,
    pub primary_path: String,
    pub size_bytes: u64,
    pub files: Vec<TrashFileEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct DeletePlanSummary {
    pub total_items: usize,
    pub total_files: usize,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeleteTrashPlan {
    pub id: String,
    pub root: String,
    pub created_at: String,
    pub expires_at: String,
    pub empty_trash: bool,
    pub irreversible: bool,
    pub items: Vec<DeletePlanItem>,
    pub summary: DeletePlanSummary,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct DeleteTrashResult {
    pub status: AddOperationStatus,
    pub items_deleted: usize,
    pub files_deleted: usize,
    pub bytes_deleted: u64,
    pub deleted_trash_ids: Vec<String>,
    pub warnings: Vec<String>,
    pub error: Option<String>,
    pub duration_ms: u64,
}

/* -------------------------------------------------------------------------- */
/* Internal helpers                                                           */
/* -------------------------------------------------------------------------- */

fn log_trash(logger: Option<&Logger>, level: LogLevel, message: &str, details: Option<&str>) {
    if let Some(logger) = logger {
        logger.log(level, TRASH_CATEGORY, message, details);
    }
}

pub(crate) fn now_rfc3339() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}

pub(crate) fn unique_id(prefix: &str) -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let count = COUNTER.fetch_add(1, Ordering::Relaxed);
    let millis = Utc::now().timestamp_millis();
    format!("{prefix}-{millis}-{}-{count}", std::process::id())
}

pub(crate) fn safe_component(value: &str) -> bool {
    !value.is_empty()
        && !value.starts_with('.')
        && !value.contains(['/', '\\', '\0'])
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

pub(crate) fn validate_relative_path(path: &str) -> Result<()> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err(CoreError::InvalidData("path must not be empty".to_string()));
    }
    if trimmed != path {
        return Err(CoreError::InvalidData(format!(
            "path must not have surrounding whitespace: {path:?}"
        )));
    }
    if trimmed.contains('\\') {
        return Err(CoreError::InvalidData(format!(
            "path must not contain backslashes: {trimmed}"
        )));
    }
    if trimmed.starts_with('/') {
        return Err(CoreError::InvalidData(format!(
            "path must be relative: {trimmed}"
        )));
    }
    if trimmed.contains('\0') {
        return Err(CoreError::InvalidData(
            "path must not contain NUL bytes".to_string(),
        ));
    }
    for component in trimmed.split('/') {
        if component.is_empty() || component == "." || component == ".." {
            return Err(CoreError::InvalidData(format!(
                "path contains an unsafe component: {trimmed}"
            )));
        }
    }
    Ok(())
}

pub(crate) fn sha256_file(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn modified_at_secs(metadata: &fs::Metadata) -> i64 {
    metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

fn root_canonical(root: &Path) -> Result<PathBuf> {
    if !root.is_dir() {
        return Err(CoreError::InvalidRoot(root.display().to_string()));
    }
    Ok(root.canonicalize()?)
}

/// Validates that an existing regular file (not a symlink) lives inside
/// `base_canonical`. Returns its canonical path.
pub(crate) fn safe_existing_file(base_canonical: &Path, relative: &str) -> Result<PathBuf> {
    validate_relative_path(relative)?;
    let path = base_canonical.join(relative);
    let metadata = fs::symlink_metadata(&path)
        .map_err(|error| CoreError::InvalidData(format!("file not found: {relative} ({error})")))?;
    if metadata.file_type().is_symlink() {
        return Err(CoreError::InvalidData(format!(
            "symbolic links are not supported: {relative}"
        )));
    }
    if !metadata.is_file() {
        return Err(CoreError::InvalidData(format!(
            "not a regular file: {relative}"
        )));
    }
    let canonical = path.canonicalize()?;
    if !canonical.starts_with(base_canonical) {
        return Err(CoreError::InvalidData(format!(
            "path escapes the allowed directory: {relative}"
        )));
    }
    Ok(canonical)
}

/// Validates that a destination path stays inside `root_canonical`: no
/// symlink in existing components and no escaping existing ancestor.
pub(crate) fn validate_destination_path(root_canonical: &Path, relative: &str) -> Result<PathBuf> {
    validate_relative_path(relative)?;
    let mut current = root_canonical.to_path_buf();
    let components: Vec<&str> = relative.split('/').collect();
    for (index, component) in components.iter().enumerate() {
        let next = current.join(component);
        match fs::symlink_metadata(&next) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() {
                    return Err(CoreError::InvalidData(format!(
                        "path contains a symbolic link: {relative}"
                    )));
                }
                if index + 1 < components.len() {
                    if !metadata.is_dir() {
                        return Err(CoreError::InvalidData(format!(
                            "path component is not a directory: {relative}"
                        )));
                    }
                    let canonical = next.canonicalize()?;
                    if !canonical.starts_with(root_canonical) {
                        return Err(CoreError::InvalidData(format!(
                            "path escapes the allowed directory: {relative}"
                        )));
                    }
                    current = canonical;
                } else {
                    current = next;
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                current = next;
            }
            Err(error) => return Err(error.into()),
        }
    }
    Ok(current)
}

fn path_exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(value)
        .map_err(|error| CoreError::InvalidData(error.to_string()))?;
    let tmp = path.with_extension("json.tmp");
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let result = (|| -> std::io::Result<()> {
        let mut file = File::create(&tmp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result.map_err(CoreError::from)
}

pub(crate) fn gamelist_hash_at(gamelist_path: &Path) -> Result<String> {
    Ok(GameList::load(gamelist_path)?.original_hash().to_string())
}

fn backup_gamelist(
    root: &Path,
    category: &str,
    operation_id: &str,
    system_id: &str,
    gamelist_path: &Path,
) -> Result<Option<String>> {
    if !gamelist_path.is_file() {
        return Ok(None);
    }
    let safe_op = operation_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect::<String>();
    let backup_dir = root
        .join(BACKUPS_DIR)
        .join(category)
        .join(if safe_op.is_empty() {
            "operation"
        } else {
            &safe_op
        })
        .join(system_id);
    fs::create_dir_all(&backup_dir)?;
    let backup_path = backup_dir.join("gamelist.xml");
    fs::copy(gamelist_path, &backup_path)?;
    let relative = backup_path
        .strip_prefix(root)
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_else(|_| backup_path.to_string_lossy().into_owned());
    Ok(Some(relative))
}

fn rollback_gamelist(
    gamelist_path: &Path,
    backup_relative: Option<&str>,
    root: &Path,
    originally_existed: bool,
) {
    if let Some(relative) = backup_relative {
        let backup = root.join(relative);
        if fs::copy(&backup, gamelist_path).is_err() {
            let _ = fs::remove_file(gamelist_path);
        }
    } else if !originally_existed {
        let _ = fs::remove_file(gamelist_path);
    }
}

fn move_files_with_rollback(
    moves: &[(PathBuf, PathBuf)],
    moved: &mut Vec<(PathBuf, PathBuf)>,
) -> Result<()> {
    for (from, to) in moves {
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::rename(from, to)?;
        moved.push((from.clone(), to.clone()));
    }
    Ok(())
}

fn rollback_moves(moved: &mut Vec<(PathBuf, PathBuf)>) {
    for (from, to) in moved.drain(..).rev() {
        if let Some(parent) = from.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = fs::rename(&to, &from);
    }
}

fn media_relative_from_gamelist_value(value: &str) -> Option<String> {
    let mut text = value.trim();
    if text.is_empty() || text.starts_with('/') || text.contains('\\') || text.contains('\0') {
        return None;
    }
    while let Some(stripped) = text.strip_prefix("./") {
        text = stripped;
    }
    validate_relative_path(text).ok()?;
    Some(text.to_string())
}

fn system_relative_rom(system_id: &str, rom_id: &str) -> Result<String> {
    let prefix = format!("{system_id}/");
    let relative = rom_id.strip_prefix(&prefix).ok_or_else(|| {
        CoreError::InvalidData(format!("ROM is not inside system {system_id}: {rom_id}"))
    })?;
    validate_relative_path(relative)?;
    Ok(relative.to_string())
}

fn game_path_for(system_id: &str, rom_id: &str) -> Result<String> {
    Ok(format!("./{}", system_relative_rom(system_id, rom_id)?))
}

fn other_games_media(
    gamelist: &GameList,
    excluded_game_path: &str,
) -> std::collections::HashSet<String> {
    let excluded = normalize_game_path(excluded_game_path);
    let mut used = std::collections::HashSet::new();
    for (path, fields) in gamelist.all_games() {
        if path == excluded {
            continue;
        }
        for (field, value) in fields.iter() {
            if !is_media_field(field) {
                continue;
            }
            if let Some(relative) = media_relative_from_gamelist_value(value) {
                used.insert(relative);
            }
        }
    }
    used
}

struct PlannedFiles {
    files: Vec<TrashPlanFile>,
    warnings: Vec<String>,
    error: Option<String>,
}

fn collect_plan_files(
    root_canonical: &Path,
    system_id: &str,
    rom: &crate::model::RomEntry,
) -> PlannedFiles {
    let mut files = Vec::new();
    let mut warnings = Vec::new();
    let mut errors = Vec::new();
    let system_dir = root_canonical.join(system_id);
    let system_dir_canonical = match system_dir.canonicalize() {
        Ok(path) if path.starts_with(root_canonical) => path,
        _ => {
            return PlannedFiles {
                files,
                warnings,
                error: Some(format!("System folder not found: {system_id}")),
            };
        }
    };

    for file in &rom.files {
        match safe_existing_file(root_canonical, &file.path) {
            Ok(canonical) if canonical.starts_with(&system_dir_canonical) => {
                files.push(TrashPlanFile {
                    path: file.path.clone(),
                    kind: TrashFileKind::Rom,
                    size_bytes: file.size_bytes,
                });
            }
            Ok(_) => errors.push(format!("ROM file escapes the system folder: {}", file.path)),
            Err(error) => errors.push(error.to_string()),
        }
    }

    let gamelist_path = system_dir.join("gamelist.xml");
    let game_path = match game_path_for(system_id, &rom.id) {
        Ok(path) => path,
        Err(error) => {
            errors.push(error.to_string());
            String::new()
        }
    };
    if !game_path.is_empty() {
        match GameList::load(&gamelist_path) {
            Ok(gamelist) => {
                if let Some(fields) = gamelist.get_game_fields(&game_path) {
                    let other_media = other_games_media(&gamelist, &game_path);
                    let mut seen = std::collections::HashSet::new();
                    for (field, value) in fields.iter() {
                        if !is_media_field(field) {
                            continue;
                        }
                        let Some(relative) = media_relative_from_gamelist_value(value) else {
                            warnings.push(format!(
                                "Media path for {field} is outside the library and was left in place: {value}"
                            ));
                            continue;
                        };
                        let library_relative = format!("{system_id}/{relative}");
                        if files.iter().any(|file| file.path == library_relative)
                            || !seen.insert(library_relative.clone())
                        {
                            continue;
                        }
                        if other_media.contains(&relative) {
                            warnings.push(format!(
                                "Media file is still referenced by another ROM and was left in place: {library_relative}"
                            ));
                            continue;
                        }
                        let media_abs = system_dir_canonical.join(&relative);
                        let metadata = match fs::symlink_metadata(&media_abs) {
                            Ok(metadata) => metadata,
                            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                                warnings.push(format!(
                                    "Media file is missing and was skipped: {library_relative}"
                                ));
                                continue;
                            }
                            Err(error) => {
                                warnings.push(format!(
                                    "Could not inspect media file {library_relative}: {error}"
                                ));
                                continue;
                            }
                        };
                        if metadata.file_type().is_symlink() {
                            warnings.push(format!(
                                "Media file is a symbolic link and was left in place: {library_relative}"
                            ));
                            continue;
                        }
                        if !metadata.is_file() {
                            warnings.push(format!(
                                "Media path is not a regular file and was skipped: {library_relative}"
                            ));
                            continue;
                        }
                        let canonical = match media_abs.canonicalize() {
                            Ok(canonical) => canonical,
                            Err(error) => {
                                warnings.push(format!(
                                    "Could not resolve media file {library_relative}: {error}"
                                ));
                                continue;
                            }
                        };
                        if !canonical.starts_with(&system_dir_canonical) {
                            warnings.push(format!(
                                "Media file escapes the system folder and was left in place: {library_relative}"
                            ));
                            continue;
                        }
                        files.push(TrashPlanFile {
                            path: library_relative,
                            kind: TrashFileKind::Media,
                            size_bytes: metadata.len(),
                        });
                    }
                }
            }
            Err(error) => {
                errors.push(format!(
                    "Could not read gamelist.xml for {system_id}: {error}"
                ));
            }
        }
    }

    PlannedFiles {
        files,
        warnings,
        error: if errors.is_empty() {
            None
        } else {
            Some(errors.join("; "))
        },
    }
}

/* -------------------------------------------------------------------------- */
/* Planning                                                                   */
/* -------------------------------------------------------------------------- */

pub fn plan_trash(root: &Path, rom_ids: &[String], logger: Option<&Logger>) -> Result<TrashPlan> {
    let root_canonical = root_canonical(root)?;
    log_trash(
        logger,
        LogLevel::Info,
        "Trash plan started",
        Some(&format!("root={} items={}", root.display(), rom_ids.len())),
    );
    let inventory = scan_library(root)?;
    let mut items = Vec::new();
    let mut summary = TrashPlanSummary::default();
    let mut seen = std::collections::HashSet::new();
    for raw_id in rom_ids {
        let rom_id = raw_id.trim().to_string();
        if rom_id.is_empty() || !seen.insert(rom_id.clone()) {
            continue;
        }
        let mut item = TrashPlanItem {
            id: rom_id.clone(),
            system_id: String::new(),
            title: rom_id.clone(),
            format: RomFormat::SingleFile,
            primary_path: rom_id.clone(),
            files: Vec::new(),
            size_bytes: 0,
            warnings: Vec::new(),
            blocked: false,
            error: None,
        };
        let found = inventory
            .systems
            .iter()
            .flat_map(|system| system.roms.iter())
            .find(|rom| rom.id == rom_id);
        let Some(rom) = found else {
            item.blocked = true;
            item.error = Some(format!("ROM not found in the library: {rom_id}"));
            summary.blocked_items += 1;
            items.push(item);
            continue;
        };
        item.system_id = rom.system_id.clone();
        item.title = rom.title.clone();
        item.format = rom.format;
        item.primary_path = rom.primary_path.clone();
        if rom.incomplete {
            item.blocked = true;
            item.error = Some(format!("Incomplete multi-file ROM: {rom_id}"));
            item.warnings.extend(rom.missing_files.clone());
            summary.blocked_items += 1;
            items.push(item);
            continue;
        }
        let planned = collect_plan_files(&root_canonical, &rom.system_id, rom);
        item.warnings.extend(planned.warnings);
        if let Some(error) = planned.error {
            item.blocked = true;
            item.error = Some(error);
            summary.blocked_items += 1;
            items.push(item);
            continue;
        }
        item.size_bytes = planned.files.iter().map(|file| file.size_bytes).sum();
        summary.rom_files += planned
            .files
            .iter()
            .filter(|file| file.kind == TrashFileKind::Rom)
            .count();
        summary.media_files += planned
            .files
            .iter()
            .filter(|file| file.kind == TrashFileKind::Media)
            .count();
        summary.total_files += planned.files.len();
        summary.total_bytes += item.size_bytes;
        item.files = planned.files;
        items.push(item);
    }
    summary.total_items = items.len();
    summary.ready_items = items.iter().filter(|item| !item.blocked).count();
    let now = Utc::now();
    let plan = TrashPlan {
        id: String::new(),
        root: root.to_string_lossy().into_owned(),
        created_at: now.to_rfc3339_opts(SecondsFormat::Secs, true),
        expires_at: (now + chrono::Duration::minutes(15))
            .to_rfc3339_opts(SecondsFormat::Secs, true),
        items,
        summary: summary.clone(),
        warnings: Vec::new(),
    };
    log_trash(
        logger,
        LogLevel::Info,
        "Trash plan ready",
        Some(&format!(
            "root={} items={} ready={} blocked={} files={} rom_files={} media_files={} bytes={}",
            root.display(),
            summary.total_items,
            summary.ready_items,
            summary.blocked_items,
            summary.total_files,
            summary.rom_files,
            summary.media_files,
            summary.total_bytes
        )),
    );
    Ok(plan)
}

/* -------------------------------------------------------------------------- */
/* Engine shared by trash and undo                                            */
/* -------------------------------------------------------------------------- */

pub(crate) struct TrashItemInput {
    pub id: String,
    pub system_id: String,
    pub title: String,
    pub format: RomFormat,
    pub primary_path: String,
    pub files: Vec<TrashPlanFile>,
    pub warnings: Vec<String>,
}

pub(crate) struct TrashEngineOutcome {
    pub result: TrashOperationResult,
    pub records: Vec<TrashedItemRecord>,
}

pub(crate) fn validate_trash_item_now(root_canonical: &Path, item: &TrashItemInput) -> Result<()> {
    if item.files.is_empty() {
        return Err(CoreError::InvalidData(format!(
            "Item has no files to move: {}",
            item.id
        )));
    }
    let system_dir = root_canonical.join(&item.system_id);
    let system_canonical = system_dir.canonicalize().map_err(|_| {
        CoreError::InvalidData(format!("System folder not found: {}", item.system_id))
    })?;
    if !system_canonical.starts_with(root_canonical) {
        return Err(CoreError::InvalidData(
            "System folder escapes the library root".to_string(),
        ));
    }
    for file in &item.files {
        let canonical = safe_existing_file(root_canonical, &file.path)?;
        if !canonical.starts_with(&system_canonical) {
            return Err(CoreError::InvalidData(format!(
                "File escapes the system folder: {}",
                file.path
            )));
        }
    }
    Ok(())
}

/// Executes trash for a list of validated items. Used by Trash and Undo Add.
pub(crate) fn run_trash_items(
    root: &Path,
    items: &[TrashItemInput],
    operation_id: &str,
    logger: Option<&Logger>,
    cancel: Option<&AtomicBool>,
    mut progress: Option<&mut dyn FnMut(&TrashProgress)>,
) -> Result<TrashEngineOutcome> {
    let started = Utc::now();
    let root_canonical = root_canonical(root)?;
    let trash_root = root_canonical.join(TRASH_DIR);
    fs::create_dir_all(&trash_root)?;

    let total_files: usize = items.iter().map(|item| item.files.len()).sum();
    let total_bytes: u64 = items
        .iter()
        .flat_map(|item| item.files.iter())
        .map(|file| file.size_bytes)
        .sum();
    let mut result = TrashOperationResult {
        status: AddOperationStatus::Completed,
        ..TrashOperationResult::default()
    };
    let mut records = Vec::new();
    let mut touched_systems: Vec<String> = Vec::new();
    let mut bytes_done = 0u64;
    let mut files_done = 0usize;
    let mut failing = false;
    let is_cancelled = || {
        cancel
            .map(|flag| flag.load(Ordering::Relaxed))
            .unwrap_or(false)
    };

    let emit = |progress: &mut Option<&mut dyn FnMut(&TrashProgress)>,
                phase: &str,
                item_index: usize,
                file_index: usize,
                bytes_done: u64,
                current_file: Option<String>,
                message: String| {
        if let Some(callback) = progress.as_deref_mut() {
            callback(&TrashProgress {
                phase: phase.to_string(),
                item_index,
                item_total: items.len(),
                file_index,
                file_total: total_files,
                bytes_done,
                bytes_total: total_bytes,
                current_file,
                message,
            });
        }
    };

    log_trash(
        logger,
        LogLevel::Info,
        "Trash operation started",
        Some(&format!(
            "operation_id={operation_id} items={} files={total_files} bytes={total_bytes}",
            items.len()
        )),
    );

    for (index, item) in items.iter().enumerate() {
        if is_cancelled() {
            result.status = AddOperationStatus::Cancelled;
            break;
        }
        emit(
            &mut progress,
            "trashing",
            index,
            files_done,
            bytes_done,
            Some(item.primary_path.clone()),
            format!("Moving {} to Trash", item.title),
        );

        let outcome = trash_one_item(
            root,
            &root_canonical,
            &trash_root,
            item,
            operation_id,
            logger,
            cancel,
            &mut bytes_done,
            &mut files_done,
            &mut progress,
            None,
        );
        match outcome {
            Ok(record) => {
                if !touched_systems.contains(&item.system_id) {
                    touched_systems.push(item.system_id.clone());
                }
                log_trash(
                    logger,
                    LogLevel::Info,
                    "Item moved to Trash",
                    Some(&format!(
                        "trash_id={} rom={} files={} bytes={}",
                        record.trash_id,
                        record.rom_id,
                        record.files.len(),
                        record.size_bytes
                    )),
                );
                result.items_trashed += 1;
                result.files_moved += record.files.len();
                result.bytes_moved += record.size_bytes;
                result.trash_ids.push(record.trash_id.clone());
                result.warnings.extend(item.warnings.clone());
                records.push(record);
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
                log_trash(
                    logger,
                    LogLevel::Error,
                    "Trash item failed",
                    Some(&format!("rom={} error={error}", item.id)),
                );
                result.error = Some(error);
                result.status = AddOperationStatus::Failed;
                failing = true;
                break;
            }
        }
    }

    // Final gamelist hash per touched system.
    for system_id in &touched_systems {
        let gamelist_path = root_canonical.join(system_id).join("gamelist.xml");
        if let Ok(hash) = gamelist_hash_at(&gamelist_path) {
            let relative = format!("{system_id}/gamelist.xml");
            result.gamelist_hashes_after.push(GamelistHash {
                system_id: system_id.clone(),
                gamelist_path: relative,
                hash,
            });
        }
    }
    if result.status == AddOperationStatus::Completed && !failing {
        emit(
            &mut progress,
            "done",
            items.len(),
            total_files,
            bytes_done,
            None,
            "Completed".to_string(),
        );
    }
    result.duration_ms = (Utc::now() - started).num_milliseconds().max(0) as u64;
    log_trash(
        logger,
        match result.status {
            AddOperationStatus::Completed => LogLevel::Info,
            AddOperationStatus::Cancelled => LogLevel::Warn,
            AddOperationStatus::Failed => LogLevel::Error,
        },
        "Trash operation finished",
        Some(&format!(
            "operation_id={operation_id} status={:?} trashed={} files={} bytes={} error={}",
            result.status,
            result.items_trashed,
            result.files_moved,
            result.bytes_moved,
            result.error.as_deref().unwrap_or("")
        )),
    );
    Ok(TrashEngineOutcome { result, records })
}

pub(crate) enum ItemError {
    Cancelled,
    Failed(String),
}

#[allow(clippy::too_many_arguments)]
fn trash_one_item(
    root: &Path,
    root_canonical: &Path,
    trash_root: &Path,
    item: &TrashItemInput,
    operation_id: &str,
    logger: Option<&Logger>,
    cancel: Option<&AtomicBool>,
    bytes_done: &mut u64,
    files_done: &mut usize,
    progress: &mut Option<&mut dyn FnMut(&TrashProgress)>,
    forced_id: Option<&str>,
) -> std::result::Result<TrashedItemRecord, ItemError> {
    if let Err(error) = validate_trash_item_now(root_canonical, item) {
        return Err(ItemError::Failed(error.to_string()));
    }
    let trash_id = match forced_id {
        Some(id) => {
            if !safe_component(id) {
                return Err(ItemError::Failed(format!("Invalid trash id: {id}")));
            }
            id.to_string()
        }
        None => unique_id("trash"),
    };
    if trash_root.join(&trash_id).exists() || trash_root.join(format!(".tmp-{trash_id}")).exists() {
        return Err(ItemError::Failed(format!(
            "Trash item already exists: {trash_id}"
        )));
    }
    if !safe_component(&trash_id) {
        return Err(ItemError::Failed(
            "Could not allocate a trash id.".to_string(),
        ));
    }
    let temp_dir = trash_root.join(format!(".tmp-{trash_id}"));
    if temp_dir.exists() {
        return Err(ItemError::Failed(
            "A trash temporary folder already exists.".to_string(),
        ));
    }
    if let Err(error) = fs::create_dir_all(&temp_dir) {
        return Err(ItemError::Failed(error.to_string()));
    }

    // Build and move file list.
    let mut manifest_files: Vec<TrashManifestFile> = Vec::new();
    let mut moves: Vec<(PathBuf, PathBuf)> = Vec::new();
    for file in &item.files {
        let source = match safe_existing_file(root_canonical, &file.path) {
            Ok(path) => path,
            Err(error) => {
                let _ = fs::remove_dir_all(&temp_dir);
                return Err(ItemError::Failed(error.to_string()));
            }
        };
        let metadata = match fs::symlink_metadata(&source) {
            Ok(metadata) => metadata,
            Err(error) => {
                let _ = fs::remove_dir_all(&temp_dir);
                return Err(ItemError::Failed(error.to_string()));
            }
        };
        let sha256 = match sha256_file(&source) {
            Ok(hash) => hash,
            Err(error) => {
                let _ = fs::remove_dir_all(&temp_dir);
                return Err(ItemError::Failed(error.to_string()));
            }
        };
        let trash_path = format!("{trash_id}/files/{}", file.path);
        let target = temp_dir.join("files").join(&file.path);
        manifest_files.push(TrashManifestFile {
            original_path: file.path.clone(),
            trash_path,
            kind: file.kind,
            size_bytes: metadata.len(),
            sha256,
            modified_at: modified_at_secs(&metadata),
        });
        moves.push((source, target));
    }

    let mut moved = Vec::new();
    if let Err(error) = move_files_with_rollback(&moves, &mut moved) {
        rollback_moves(&mut moved);
        let _ = fs::remove_dir_all(&temp_dir);
        return Err(ItemError::Failed(format!(
            "Could not move files to Trash: {error}"
        )));
    }
    if let Some(flag) = cancel
        && flag.load(Ordering::Relaxed)
    {
        rollback_moves(&mut moved);
        let _ = fs::remove_dir_all(&temp_dir);
        return Err(ItemError::Cancelled);
    }

    // Gamelist update: remove entry, preserving exact XML.
    let system_dir = root_canonical.join(&item.system_id);
    let gamelist_path = system_dir.join("gamelist.xml");
    let game_path = match game_path_for(&item.system_id, &item.id) {
        Ok(path) => path,
        Err(error) => {
            rollback_moves(&mut moved);
            let _ = fs::remove_dir_all(&temp_dir);
            return Err(ItemError::Failed(error.to_string()));
        }
    };
    let gamelist_info: Option<TrashManifestGamelist>;
    let mut backup_relative: Option<String> = None;
    let gamelist_before_existed: bool;
    let mut gamelist_written = false;
    match GameList::load(&gamelist_path) {
        Ok(mut gamelist) => {
            gamelist_before_existed = gamelist.exists();
            let original_hash = gamelist.original_hash().to_string();
            if let Some(entry_xml) = gamelist.remove_game(&game_path) {
                match backup_gamelist(root, "trash", operation_id, &item.system_id, &gamelist_path)
                {
                    Ok(backup) => backup_relative = backup,
                    Err(error) => {
                        rollback_moves(&mut moved);
                        let _ = fs::remove_dir_all(&temp_dir);
                        return Err(ItemError::Failed(format!(
                            "Could not back up gamelist.xml: {error}"
                        )));
                    }
                }
                if let Err(error) = gamelist.save_atomic(&gamelist_path) {
                    rollback_moves(&mut moved);
                    let _ = fs::remove_dir_all(&temp_dir);
                    return Err(ItemError::Failed(format!(
                        "Could not update gamelist.xml: {error}"
                    )));
                }
                gamelist_written = true;
                let hash_after =
                    gamelist_hash_at(&gamelist_path).unwrap_or_else(|_| "missing".to_string());
                gamelist_info = Some(TrashManifestGamelist {
                    system_id: item.system_id.clone(),
                    game_path: game_path.clone(),
                    existed: true,
                    entry_xml: Some(entry_xml),
                    gamelist_hash_after: hash_after,
                    backup_path: backup_relative.clone(),
                });
            } else {
                gamelist_info = Some(TrashManifestGamelist {
                    system_id: item.system_id.clone(),
                    game_path: game_path.clone(),
                    existed: false,
                    entry_xml: None,
                    gamelist_hash_after: original_hash,
                    backup_path: None,
                });
            }
        }
        Err(error) => {
            rollback_moves(&mut moved);
            let _ = fs::remove_dir_all(&temp_dir);
            return Err(ItemError::Failed(format!(
                "Could not read gamelist.xml: {error}"
            )));
        }
    }

    let manifest = TrashManifest {
        schema_version: TRASH_MANIFEST_SCHEMA_VERSION,
        id: trash_id.clone(),
        operation_id: operation_id.to_string(),
        library_root: root.to_string_lossy().into_owned(),
        system_id: item.system_id.clone(),
        rom_id: item.id.clone(),
        title: item.title.clone(),
        format: item.format,
        kind: "rom".to_string(),
        size_bytes: manifest_files.iter().map(|file| file.size_bytes).sum(),
        created_at: now_rfc3339(),
        files: manifest_files.clone(),
        gamelist: gamelist_info,
        media_warnings: item.warnings.clone(),
    };
    if let Err(error) = write_json_atomic(&temp_dir.join(TRASH_MANIFEST_NAME), &manifest) {
        if gamelist_written {
            rollback_gamelist(
                &gamelist_path,
                backup_relative.as_deref(),
                root,
                gamelist_before_existed,
            );
        }
        rollback_moves(&mut moved);
        let _ = fs::remove_dir_all(&temp_dir);
        return Err(ItemError::Failed(format!(
            "Could not write trash manifest: {error}"
        )));
    }

    let final_dir = trash_root.join(&trash_id);
    if let Err(error) = fs::rename(&temp_dir, &final_dir) {
        if gamelist_written {
            rollback_gamelist(
                &gamelist_path,
                backup_relative.as_deref(),
                root,
                gamelist_before_existed,
            );
        }
        rollback_moves(&mut moved);
        let _ = fs::remove_dir_all(&temp_dir);
        return Err(ItemError::Failed(format!(
            "Could not finalize trash item: {error}"
        )));
    }
    if gamelist_written {
        log_trash(
            logger,
            LogLevel::Info,
            "Gamelist entry removed for Trash",
            Some(&format!(
                "trash_id={trash_id} system={} game={game_path}",
                item.system_id
            )),
        );
    }

    *bytes_done += manifest.size_bytes;
    *files_done += manifest.files.len();
    if let Some(callback) = progress.as_deref_mut() {
        callback(&TrashProgress {
            phase: "trashing".to_string(),
            item_index: 0,
            item_total: 0,
            file_index: *files_done,
            file_total: 0,
            bytes_done: *bytes_done,
            bytes_total: 0,
            current_file: Some(item.primary_path.clone()),
            message: format!("Moved {} to Trash", item.title),
        });
    }

    Ok(TrashedItemRecord {
        trash_id,
        rom_id: item.id.clone(),
        system_id: item.system_id.clone(),
        primary_path: item.primary_path.clone(),
        files: item.files.iter().map(|file| file.path.clone()).collect(),
        size_bytes: manifest.size_bytes,
    })
}

/// Public trash execution from a TrashPlan.
pub fn execute_trash_plan(
    plan: &TrashPlan,
    operation_id: &str,
    logger: Option<&Logger>,
    cancel: Option<&AtomicBool>,
    progress: Option<&mut dyn FnMut(&TrashProgress)>,
) -> Result<TrashOperationResult> {
    let root = PathBuf::from(plan.root.trim());
    let items: Vec<TrashItemInput> = plan
        .items
        .iter()
        .filter(|item| !item.blocked)
        .map(|item| TrashItemInput {
            id: item.id.clone(),
            system_id: item.system_id.clone(),
            title: item.title.clone(),
            format: item.format,
            primary_path: item.primary_path.clone(),
            files: item.files.clone(),
            warnings: item.warnings.clone(),
        })
        .collect();
    if items.is_empty() {
        return Err(CoreError::InvalidData(
            "Select at least one valid ROM to move to Trash.".to_string(),
        ));
    }
    let outcome = run_trash_items(&root, &items, operation_id, logger, cancel, progress)?;
    let mut result = outcome.result;
    result.trashed_items = outcome.records;
    result.items_skipped = plan.items.iter().filter(|item| item.blocked).count();
    for item in &plan.items {
        if item.blocked {
            result.warnings.extend(item.warnings.clone());
            if let Some(error) = &item.error {
                result.warnings.push(error.clone());
            }
        }
    }
    Ok(result)
}

/// Moves one pre-validated item to Trash, optionally reusing a specific trash id.
pub(crate) fn trash_single_item(
    root: &Path,
    item: &TrashItemInput,
    operation_id: &str,
    fixed_id: Option<&str>,
    logger: Option<&Logger>,
    cancel: Option<&AtomicBool>,
) -> std::result::Result<TrashedItemRecord, ItemError> {
    let root_canonical =
        root_canonical(root).map_err(|error| ItemError::Failed(error.to_string()))?;
    let trash_root = root_canonical.join(TRASH_DIR);
    fs::create_dir_all(&trash_root).map_err(|error| ItemError::Failed(error.to_string()))?;
    let mut bytes = 0u64;
    let mut files = 0usize;
    let mut progress: Option<&mut dyn FnMut(&TrashProgress)> = None;
    trash_one_item(
        root,
        &root_canonical,
        &trash_root,
        item,
        operation_id,
        logger,
        cancel,
        &mut bytes,
        &mut files,
        &mut progress,
        fixed_id,
    )
}

/* -------------------------------------------------------------------------- */
/* Manifest reading / listing                                                 */
/* -------------------------------------------------------------------------- */

pub fn read_trash_manifest(root: &Path, trash_id: &str) -> Result<TrashManifest> {
    if !safe_component(trash_id) || trash_id.starts_with('.') {
        return Err(CoreError::InvalidData(format!(
            "Invalid trash item id: {trash_id}"
        )));
    }
    let root_canonical = root_canonical(root)?;
    let item_dir = root_canonical.join(TRASH_DIR).join(trash_id);
    validate_trash_item_dir(&root_canonical, trash_id)?;
    let manifest_path = item_dir.join(TRASH_MANIFEST_NAME);
    let bytes = fs::read(&manifest_path).map_err(|error| {
        CoreError::InvalidData(format!("Trash item not found: {trash_id} ({error})"))
    })?;
    let manifest: TrashManifest = serde_json::from_slice(&bytes).map_err(|error| {
        CoreError::InvalidData(format!("Invalid trash manifest for {trash_id}: {error}"))
    })?;
    validate_manifest(
        &manifest,
        trash_id,
        root_canonical.join(TRASH_DIR).as_path(),
    )?;
    Ok(manifest)
}

fn validate_trash_item_dir(root_canonical: &Path, trash_id: &str) -> Result<PathBuf> {
    if !safe_component(trash_id) || trash_id.starts_with('.') {
        return Err(CoreError::InvalidData(format!(
            "Invalid trash item id: {trash_id}"
        )));
    }
    let trash_root = root_canonical.join(TRASH_DIR);
    let trash_root_canonical = trash_root
        .canonicalize()
        .map_err(|_| CoreError::InvalidData("Trash folder does not exist.".to_string()))?;
    if !trash_root_canonical.starts_with(root_canonical) {
        return Err(CoreError::InvalidData(
            "Trash folder escapes the library root.".to_string(),
        ));
    }
    let item_dir = trash_root_canonical.join(trash_id);
    let metadata = fs::symlink_metadata(&item_dir).map_err(|error| {
        CoreError::InvalidData(format!("Trash item not found: {trash_id} ({error})"))
    })?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(CoreError::InvalidData(format!(
            "Trash item is not a directory: {trash_id}"
        )));
    }
    let canonical = item_dir.canonicalize()?;
    if !canonical.starts_with(&trash_root_canonical) {
        return Err(CoreError::InvalidData(format!(
            "Trash item escapes the trash folder: {trash_id}"
        )));
    }
    Ok(item_dir)
}

fn validate_manifest(manifest: &TrashManifest, trash_id: &str, trash_root: &Path) -> Result<()> {
    if manifest.schema_version != TRASH_MANIFEST_SCHEMA_VERSION {
        return Err(CoreError::InvalidData(format!(
            "Unsupported trash manifest version: {}",
            manifest.schema_version
        )));
    }
    if manifest.id != trash_id {
        return Err(CoreError::InvalidData(
            "Trash manifest id does not match its folder.".to_string(),
        ));
    }
    validate_relative_path(&manifest.rom_id)?;
    validate_relative_path(&manifest.system_id)?;
    if manifest.files.is_empty() {
        return Err(CoreError::InvalidData(
            "Trash manifest lists no files.".to_string(),
        ));
    }
    let expected_prefix = format!("{trash_id}/files/");
    for file in &manifest.files {
        validate_relative_path(&file.original_path)?;
        validate_relative_path(&file.trash_path)?;
        if !file.trash_path.starts_with(&expected_prefix)
            || !file
                .original_path
                .starts_with(&format!("{}/", manifest.system_id))
        {
            return Err(CoreError::InvalidData(format!(
                "Invalid path in trash manifest: {}",
                file.trash_path
            )));
        }
        if file.kind == TrashFileKind::Media
            && !file
                .original_path
                .starts_with(&format!("{}/", manifest.system_id))
        {
            return Err(CoreError::InvalidData(
                "Media path escapes the system folder.".to_string(),
            ));
        }
        let _ = trash_root;
    }
    if let Some(gamelist) = &manifest.gamelist {
        validate_relative_path(&gamelist.game_path.trim_start_matches("./"))?;
        if let Some(backup) = &gamelist.backup_path {
            validate_relative_path(backup)?;
        }
    }
    Ok(())
}

pub fn list_trash(root: &Path, logger: Option<&Logger>) -> Result<TrashSnapshot> {
    let root_canonical = root_canonical(root)?;
    let trash_root = root_canonical.join(TRASH_DIR);
    let mut snapshot = TrashSnapshot {
        root: root.to_string_lossy().into_owned(),
        ..TrashSnapshot::default()
    };
    if !trash_root.is_dir() {
        return Ok(snapshot);
    }
    for entry in fs::read_dir(&trash_root)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || !entry.file_type()?.is_dir() {
            continue;
        }
        match read_trash_manifest(root, &name) {
            Ok(manifest) => {
                let primary_filename = manifest
                    .rom_id
                    .rsplit('/')
                    .next()
                    .unwrap_or(&manifest.rom_id)
                    .to_string();
                let files: Vec<TrashFileEntry> = manifest
                    .files
                    .iter()
                    .map(|file| TrashFileEntry {
                        original_path: file.original_path.clone(),
                        kind: file.kind,
                        size_bytes: file.size_bytes,
                    })
                    .collect();
                let media_count = files
                    .iter()
                    .filter(|file| file.kind == TrashFileKind::Media)
                    .count();
                snapshot.items.push(TrashItemSummary {
                    id: manifest.id.clone(),
                    operation_id: manifest.operation_id.clone(),
                    system_id: manifest.system_id.clone(),
                    system_name: display_name(&manifest.system_id),
                    title: manifest.title.clone(),
                    primary_filename,
                    primary_path: manifest.rom_id.clone(),
                    format: manifest.format,
                    size_bytes: manifest.size_bytes,
                    created_at: manifest.created_at.clone(),
                    files,
                    media_count,
                    warnings: manifest.media_warnings.clone(),
                });
                snapshot.total_items += 1;
                snapshot.total_bytes += manifest.size_bytes;
            }
            Err(error) => {
                snapshot
                    .warnings
                    .push(format!("Could not read trash item {name}: {error}"));
            }
        }
    }
    snapshot.items.sort_by(|a, b| {
        b.created_at
            .cmp(&a.created_at)
            .then_with(|| b.id.cmp(&a.id))
    });
    log_trash(
        logger,
        LogLevel::Debug,
        "Trash listed",
        Some(&format!(
            "root={} items={} bytes={} warnings={}",
            root.display(),
            snapshot.total_items,
            snapshot.total_bytes,
            snapshot.warnings.len()
        )),
    );
    Ok(snapshot)
}

/* -------------------------------------------------------------------------- */
/* Restore                                                                    */
/* -------------------------------------------------------------------------- */

fn manifest_to_file_entries(manifest: &TrashManifest) -> Vec<TrashFileEntry> {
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

pub(crate) fn manifest_files_are_intact(
    root_canonical: &Path,
    manifest: &TrashManifest,
    verify_hash: bool,
) -> Result<()> {
    let trash_root = root_canonical.join(TRASH_DIR);
    for file in &manifest.files {
        let absolute = trash_root.join(&file.trash_path);
        let canonical = safe_existing_file(&trash_root, &file.trash_path)?;
        if !canonical.starts_with(trash_root.canonicalize()?) {
            return Err(CoreError::InvalidData(format!(
                "Trash file escapes the trash folder: {}",
                file.trash_path
            )));
        }
        let metadata = fs::symlink_metadata(&absolute)?;
        if metadata.len() != file.size_bytes {
            return Err(CoreError::InvalidData(format!(
                "Trash file changed: {}",
                file.original_path
            )));
        }
        if verify_hash {
            let hash = sha256_file(&canonical)?;
            if hash != file.sha256 {
                return Err(CoreError::InvalidData(format!(
                    "Trash file changed: {}",
                    file.original_path
                )));
            }
        }
    }
    Ok(())
}

fn restore_conflicts(root_canonical: &Path, manifest: &TrashManifest) -> Result<Vec<String>> {
    let mut conflicts = Vec::new();
    for file in &manifest.files {
        let dest = validate_destination_path(root_canonical, &file.original_path)?;
        if path_exists(&dest) {
            conflicts.push(file.original_path.clone());
        }
    }
    Ok(conflicts)
}

pub fn plan_restore(
    root: &Path,
    trash_ids: &[String],
    logger: Option<&Logger>,
) -> Result<RestorePlan> {
    let root_canonical = root_canonical(root)?;
    let mut items = Vec::new();
    let mut summary = RestorePlanSummary::default();
    let mut seen = std::collections::HashSet::new();
    for raw in trash_ids {
        let trash_id = raw.trim().to_string();
        if trash_id.is_empty() || !seen.insert(trash_id.clone()) {
            continue;
        }
        let mut item = RestorePlanItem {
            trash_id: trash_id.clone(),
            title: trash_id.clone(),
            system_id: String::new(),
            primary_path: String::new(),
            size_bytes: 0,
            files: Vec::new(),
            restorable: true,
            conflict_paths: Vec::new(),
            error: None,
            warnings: Vec::new(),
        };
        match read_trash_manifest(root, &trash_id) {
            Ok(manifest) => {
                item.title = manifest.title.clone();
                item.system_id = manifest.system_id.clone();
                item.primary_path = manifest.rom_id.clone();
                item.size_bytes = manifest.size_bytes;
                item.files = manifest_to_file_entries(&manifest);
                item.warnings = manifest.media_warnings.clone();
                if let Err(error) = manifest_files_are_intact(&root_canonical, &manifest, false) {
                    item.restorable = false;
                    item.error = Some(format!("Trash item is incomplete: {error}"));
                } else {
                    match restore_conflicts(&root_canonical, &manifest) {
                        Ok(conflicts) if !conflicts.is_empty() => {
                            item.restorable = false;
                            item.conflict_paths = conflicts.clone();
                            item.error = Some(format!(
                                "Original path is occupied: {}",
                                conflicts.join(", ")
                            ));
                        }
                        Ok(_) => {}
                        Err(error) => {
                            item.restorable = false;
                            item.error = Some(error.to_string());
                        }
                    }
                }
            }
            Err(error) => {
                item.restorable = false;
                item.error = Some(error.to_string());
            }
        }
        summary.total_items += 1;
        summary.total_files += item.files.len();
        summary.total_bytes += item.size_bytes;
        if item.restorable {
            summary.restorable_items += 1;
        } else {
            summary.conflicted_items += 1;
        }
        items.push(item);
    }
    if items.is_empty() {
        return Err(CoreError::InvalidData(
            "Select at least one Trash item to restore.".to_string(),
        ));
    }
    let now = Utc::now();
    log_trash(
        logger,
        LogLevel::Info,
        "Restore plan ready",
        Some(&format!(
            "root={} items={} restorable={} conflicted={}",
            root.display(),
            summary.total_items,
            summary.restorable_items,
            summary.conflicted_items
        )),
    );
    Ok(RestorePlan {
        id: String::new(),
        root: root.to_string_lossy().into_owned(),
        created_at: now.to_rfc3339_opts(SecondsFormat::Secs, true),
        expires_at: (now + chrono::Duration::minutes(15))
            .to_rfc3339_opts(SecondsFormat::Secs, true),
        items,
        summary,
        warnings: Vec::new(),
    })
}

pub(crate) fn restore_manifests(
    root: &Path,
    manifests: &[TrashManifest],
    operation_id: &str,
    logger: Option<&Logger>,
    cancel: Option<&AtomicBool>,
    strict_gamelist: bool,
    progress: Option<&mut dyn FnMut(&TrashProgress)>,
) -> Result<RestoreOperationResult> {
    let started = Utc::now();
    let root_canonical = root_canonical(root)?;
    let mut result = RestoreOperationResult {
        status: AddOperationStatus::Completed,
        ..RestoreOperationResult::default()
    };
    let total_files: usize = manifests.iter().map(|manifest| manifest.files.len()).sum();
    let total_bytes: u64 = manifests.iter().map(|manifest| manifest.size_bytes).sum();
    let mut files_done = 0usize;
    let mut bytes_done = 0u64;
    let mut progress = progress;
    let is_cancelled = || {
        cancel
            .map(|flag| flag.load(Ordering::Relaxed))
            .unwrap_or(false)
    };

    log_trash(
        logger,
        LogLevel::Info,
        "Restore operation started",
        Some(&format!(
            "operation_id={operation_id} items={} files={total_files} bytes={total_bytes}",
            manifests.len()
        )),
    );

    for (index, manifest) in manifests.iter().enumerate() {
        if is_cancelled() {
            result.status = AddOperationStatus::Cancelled;
            break;
        }
        if let Some(callback) = progress.as_deref_mut() {
            callback(&TrashProgress {
                phase: "restoring".to_string(),
                item_index: index,
                item_total: manifests.len(),
                file_index: files_done,
                file_total: total_files,
                bytes_done,
                bytes_total: total_bytes,
                current_file: Some(manifest.rom_id.clone()),
                message: format!("Restoring {}", manifest.title),
            });
        }
        match restore_one_manifest(
            root,
            &root_canonical,
            manifest,
            operation_id,
            logger,
            cancel,
            strict_gamelist,
        ) {
            Ok(restored) => {
                files_done += restored.manifest.files.len();
                bytes_done += restored.manifest.size_bytes;
                result.items_restored += 1;
                result.files_moved += restored.manifest.files.len();
                result.bytes_moved += restored.manifest.size_bytes;
                result
                    .warnings
                    .extend(restored.manifest.media_warnings.clone());
                log_trash(
                    logger,
                    LogLevel::Info,
                    "Item restored from Trash",
                    Some(&format!(
                        "trash_id={} rom={} files={} bytes={}",
                        restored.trash_id,
                        restored.rom_id,
                        restored.manifest.files.len(),
                        restored.manifest.size_bytes
                    )),
                );
                result.restored_items.push(restored);
            }
            Err(ItemError::Cancelled) => {
                result.status = AddOperationStatus::Cancelled;
                break;
            }
            Err(ItemError::Failed(error)) => {
                result.status = AddOperationStatus::Failed;
                result.error = Some(error.clone());
                result.items_blocked += 1;
                log_trash(
                    logger,
                    LogLevel::Error,
                    "Restore item failed",
                    Some(&format!("trash_id={} error={error}", manifest.id)),
                );
                break;
            }
        }
    }

    let mut systems: Vec<String> = Vec::new();
    for restored in &result.restored_items {
        if !systems.contains(&restored.system_id) {
            systems.push(restored.system_id.clone());
        }
    }
    for system_id in systems {
        let gamelist_path = root_canonical.join(&system_id).join("gamelist.xml");
        if let Ok(hash) = gamelist_hash_at(&gamelist_path) {
            result.gamelist_hashes_after.push(GamelistHash {
                system_id: system_id.clone(),
                gamelist_path: format!("{system_id}/gamelist.xml"),
                hash,
            });
        }
    }
    result.duration_ms = (Utc::now() - started).num_milliseconds().max(0) as u64;
    log_trash(
        logger,
        match result.status {
            AddOperationStatus::Completed => LogLevel::Info,
            AddOperationStatus::Cancelled => LogLevel::Warn,
            AddOperationStatus::Failed => LogLevel::Error,
        },
        "Restore operation finished",
        Some(&format!(
            "operation_id={operation_id} status={:?} restored={} files={} bytes={} error={}",
            result.status,
            result.items_restored,
            result.files_moved,
            result.bytes_moved,
            result.error.as_deref().unwrap_or("")
        )),
    );
    Ok(result)
}

pub fn execute_restore_plan(
    plan: &RestorePlan,
    operation_id: &str,
    logger: Option<&Logger>,
    cancel: Option<&AtomicBool>,
    progress: Option<&mut dyn FnMut(&TrashProgress)>,
) -> Result<RestoreOperationResult> {
    let root = PathBuf::from(plan.root.trim());
    let mut manifests = Vec::new();
    for item in &plan.items {
        if !item.restorable {
            return Err(CoreError::InvalidData(item.error.clone().unwrap_or_else(
                || format!("Trash item cannot be restored: {}", item.trash_id),
            )));
        }
        let manifest = read_trash_manifest(&root, &item.trash_id)?;
        let root_canonical = root_canonical(&root)?;
        let conflicts = restore_conflicts(&root_canonical, &manifest)?;
        if !conflicts.is_empty() {
            return Err(CoreError::InvalidData(format!(
                "Original path is occupied: {}",
                conflicts.join(", ")
            )));
        }
        manifest_files_are_intact(&root_canonical, &manifest, true)?;
        manifests.push(manifest);
    }
    restore_manifests(
        &root,
        &manifests,
        operation_id,
        logger,
        cancel,
        true,
        progress,
    )
}

fn restore_one_manifest(
    root: &Path,
    root_canonical: &Path,
    manifest: &TrashManifest,
    operation_id: &str,
    logger: Option<&Logger>,
    cancel: Option<&AtomicBool>,
    _strict_gamelist: bool,
) -> std::result::Result<RestoredItemRecord, ItemError> {
    // Re-read from disk so plan data cannot be stale or forged.
    let mut current = read_trash_manifest(root, &manifest.id)
        .map_err(|error| ItemError::Failed(error.to_string()))?;
    if current != *manifest {
        return Err(ItemError::Failed(
            "Trash manifest changed since the plan.".to_string(),
        ));
    }
    manifest_files_are_intact(root_canonical, &current, true)
        .map_err(|error| ItemError::Failed(error.to_string()))?;
    let conflicts = restore_conflicts(root_canonical, &current)
        .map_err(|error| ItemError::Failed(error.to_string()))?;
    if !conflicts.is_empty() {
        return Err(ItemError::Failed(format!(
            "Original path is occupied: {}",
            conflicts.join(", ")
        )));
    }

    // Move files from trash to original paths.
    let trash_id = current.id.clone();
    let trash_root = root_canonical.join(TRASH_DIR);
    let item_dir = validate_trash_item_dir(root_canonical, &trash_id)
        .map_err(|error| ItemError::Failed(error.to_string()))?;
    let mut moves = Vec::new();
    for file in &current.files {
        let from = trash_root.join(&file.trash_path);
        let to = validate_destination_path(root_canonical, &file.original_path)
            .map_err(|error| ItemError::Failed(error.to_string()))?;
        moves.push((from, to));
    }
    let mut moved = Vec::new();
    for (from, to) in &moves {
        if let Some(parent) = to.parent()
            && let Err(error) = fs::create_dir_all(parent)
        {
            rollback_moves(&mut moved);
            return Err(ItemError::Failed(format!(
                "Could not create destination folder: {error}"
            )));
        }
        if let Err(error) = fs::rename(from, to) {
            rollback_moves(&mut moved);
            return Err(ItemError::Failed(format!(
                "Could not restore file: {error}"
            )));
        }
        moved.push((from.clone(), to.clone()));
    }
    if let Some(flag) = cancel
        && flag.load(Ordering::Relaxed)
    {
        rollback_moves(&mut moved);
        return Err(ItemError::Cancelled);
    }

    // Re-insert gamelist entry when needed.
    let mut entry_inserted = false;
    let mut gamelist_rollback: Option<(PathBuf, Option<String>, bool)> = None;
    if let Some(info) = &current.gamelist
        && info.existed
        && let Some(entry_xml) = &info.entry_xml
    {
        let system_dir = root_canonical.join(&current.system_id);
        let gamelist_path = system_dir.join("gamelist.xml");
        let mut gamelist = match GameList::load(&gamelist_path) {
            Ok(gamelist) => gamelist,
            Err(error) => {
                rollback_moves(&mut moved);
                return Err(ItemError::Failed(format!(
                    "Could not read gamelist.xml: {error}"
                )));
            }
        };
        let existed_before = gamelist.exists();
        let normalized = normalize_game_path(&info.game_path);
        let already = gamelist
            .all_games()
            .iter()
            .any(|(path, _)| path == &normalized);
        if already {
            // Keep the existing entry, no duplicate, and surface a warning.
            current.media_warnings.push(format!(
                "gamelist.xml already has an entry for ./{}; kept the existing entry.",
                normalized
            ));
        } else {
            if let Err(error) = gamelist.insert_game_xml(entry_xml) {
                rollback_moves(&mut moved);
                return Err(ItemError::Failed(format!(
                    "Could not insert gamelist entry: {error}"
                )));
            }
            let backup = match backup_gamelist(
                root,
                "restore",
                operation_id,
                &current.system_id,
                &gamelist_path,
            ) {
                Ok(backup) => backup,
                Err(error) => {
                    rollback_moves(&mut moved);
                    return Err(ItemError::Failed(format!(
                        "Could not back up gamelist.xml: {error}"
                    )));
                }
            };
            if let Err(error) = gamelist.save_atomic(&gamelist_path) {
                rollback_moves(&mut moved);
                return Err(ItemError::Failed(format!(
                    "Could not update gamelist.xml: {error}"
                )));
            }
            entry_inserted = true;
            gamelist_rollback = Some((gamelist_path.clone(), backup, existed_before));
            log_trash(
                logger,
                LogLevel::Info,
                "Gamelist entry restored",
                Some(&format!(
                    "trash_id={trash_id} system={} game={}",
                    current.system_id, info.game_path
                )),
            );
        }
    }

    // Remove the trash item directory (manifest + empty files dir).
    if let Err(error) = fs::remove_dir_all(&item_dir) {
        if let Some((gamelist_path, backup, existed_before)) = &gamelist_rollback {
            rollback_gamelist(gamelist_path, backup.as_deref(), root, *existed_before);
        }
        rollback_moves(&mut moved);
        return Err(ItemError::Failed(format!(
            "Could not finish removing trash item: {error}"
        )));
    }

    Ok(RestoredItemRecord {
        trash_id: trash_id.clone(),
        rom_id: current.rom_id.clone(),
        system_id: current.system_id.clone(),
        primary_path: current.rom_id.clone(),
        manifest: current,
        entry_inserted,
    })
}

/* -------------------------------------------------------------------------- */
/* Delete / Empty trash                                                       */
/* -------------------------------------------------------------------------- */

pub fn plan_delete_trash(
    root: &Path,
    trash_ids: &[String],
    empty_trash: bool,
    logger: Option<&Logger>,
) -> Result<DeleteTrashPlan> {
    let root_canonical = root_canonical(root)?;
    let mut ids: Vec<String> = Vec::new();
    if empty_trash {
        let snapshot = list_trash(root, logger)?;
        if snapshot.items.is_empty() {
            return Err(CoreError::InvalidData("Trash is empty.".to_string()));
        }
        ids = snapshot.items.iter().map(|item| item.id.clone()).collect();
    } else {
        for raw in trash_ids {
            let id = raw.trim().to_string();
            if !id.is_empty() && !ids.contains(&id) {
                ids.push(id);
            }
        }
    }
    if ids.is_empty() {
        return Err(CoreError::InvalidData(
            "Select at least one Trash item to delete.".to_string(),
        ));
    }
    let mut items = Vec::new();
    let mut summary = DeletePlanSummary::default();
    let mut warnings = Vec::new();
    for trash_id in ids {
        match read_trash_manifest(root, &trash_id) {
            Ok(manifest) => {
                let files = manifest_to_file_entries(&manifest);
                summary.total_items += 1;
                summary.total_files += files.len();
                summary.total_bytes += manifest.size_bytes;
                items.push(DeletePlanItem {
                    trash_id,
                    title: manifest.title,
                    system_id: manifest.system_id,
                    primary_path: manifest.rom_id,
                    size_bytes: manifest.size_bytes,
                    files,
                });
            }
            Err(error) => warnings.push(format!("Could not read trash item {trash_id}: {error}")),
        }
    }
    if items.is_empty() {
        return Err(CoreError::InvalidData(
            "No valid Trash items were found to delete.".to_string(),
        ));
    }
    let _ = root_canonical;
    let now = Utc::now();
    log_trash(
        logger,
        LogLevel::Info,
        "Permanent delete plan ready",
        Some(&format!(
            "root={} empty_trash={} items={} files={} bytes={}",
            root.display(),
            empty_trash,
            summary.total_items,
            summary.total_files,
            summary.total_bytes
        )),
    );
    Ok(DeleteTrashPlan {
        id: String::new(),
        root: root.to_string_lossy().into_owned(),
        created_at: now.to_rfc3339_opts(SecondsFormat::Secs, true),
        expires_at: (now + chrono::Duration::minutes(15))
            .to_rfc3339_opts(SecondsFormat::Secs, true),
        empty_trash,
        irreversible: true,
        items,
        summary,
        warnings,
    })
}

pub fn execute_delete_plan(
    plan: &DeleteTrashPlan,
    operation_id: &str,
    logger: Option<&Logger>,
    cancel: Option<&AtomicBool>,
    progress: Option<&mut dyn FnMut(&TrashProgress)>,
) -> Result<DeleteTrashResult> {
    let started = Utc::now();
    let root = PathBuf::from(plan.root.trim());
    let root_canonical = root_canonical(&root)?;
    let mut result = DeleteTrashResult {
        status: AddOperationStatus::Completed,
        ..DeleteTrashResult::default()
    };
    let total_files: usize = plan.items.iter().map(|item| item.files.len()).sum();
    let total_bytes: u64 = plan.items.iter().map(|item| item.size_bytes).sum();
    let mut files_done = 0usize;
    let mut bytes_done = 0u64;
    let mut progress = progress;
    let is_cancelled = || {
        cancel
            .map(|flag| flag.load(Ordering::Relaxed))
            .unwrap_or(false)
    };

    log_trash(
        logger,
        LogLevel::Info,
        "Permanent delete started",
        Some(&format!(
            "operation_id={operation_id} items={} files={total_files} bytes={total_bytes} irreversible=true",
            plan.items.len()
        )),
    );

    for (index, item) in plan.items.iter().enumerate() {
        if is_cancelled() {
            result.status = AddOperationStatus::Cancelled;
            break;
        }
        if let Some(callback) = progress.as_deref_mut() {
            callback(&TrashProgress {
                phase: "deleting".to_string(),
                item_index: index,
                item_total: plan.items.len(),
                file_index: files_done,
                file_total: total_files,
                bytes_done,
                bytes_total: total_bytes,
                current_file: Some(item.primary_path.clone()),
                message: format!("Deleting {}", item.title),
            });
        }
        let item_dir = match validate_trash_item_dir(&root_canonical, &item.trash_id) {
            Ok(path) => path,
            Err(error) => {
                result.status = AddOperationStatus::Failed;
                result.error = Some(error.to_string());
                break;
            }
        };
        match read_trash_manifest(&root, &item.trash_id) {
            Ok(manifest) => {
                let manifest_files = manifest.files.len();
                let manifest_bytes = manifest.size_bytes;
                if let Err(error) = fs::remove_dir_all(&item_dir) {
                    result.status = AddOperationStatus::Failed;
                    result.error = Some(format!(
                        "Could not delete trash item {}: {error}",
                        item.trash_id
                    ));
                    break;
                }
                result.items_deleted += 1;
                result.files_deleted += manifest_files;
                result.bytes_deleted += manifest_bytes;
                result.deleted_trash_ids.push(item.trash_id.clone());
                files_done += manifest_files;
                bytes_done += manifest_bytes;
                log_trash(
                    logger,
                    LogLevel::Info,
                    "Trash item permanently deleted",
                    Some(&format!(
                        "trash_id={} files={manifest_files} bytes={manifest_bytes}",
                        item.trash_id
                    )),
                );
            }
            Err(error) => {
                result.status = AddOperationStatus::Failed;
                result.error = Some(error.to_string());
                break;
            }
        }
    }
    result.duration_ms = (Utc::now() - started).num_milliseconds().max(0) as u64;
    log_trash(
        logger,
        match result.status {
            AddOperationStatus::Completed => LogLevel::Info,
            AddOperationStatus::Cancelled => LogLevel::Warn,
            AddOperationStatus::Failed => LogLevel::Error,
        },
        "Permanent delete finished",
        Some(&format!(
            "operation_id={operation_id} status={:?} deleted={} files={} bytes={} error={}",
            result.status,
            result.items_deleted,
            result.files_deleted,
            result.bytes_deleted,
            result.error.as_deref().unwrap_or("")
        )),
    );
    Ok(result)
}
