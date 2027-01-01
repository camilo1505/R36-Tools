//! Read-only ROM add planning and the safe copy executor.
//!
//! `plan_add_roms` classifies selected source files into library systems,
//! discovers multi-file source sets (`.cue`/`.gdi`/`.m3u`), computes SHA-256
//! hashes, and previews name/hash conflicts without touching the library.
//! `execute_add_plan` performs the serialized temp+rename copy transaction
//! with staging, backup/rollback, cancellation, progress and cleanup.
//!
//! Nothing is ever overwritten by default: every conflict defaults to `Skip`
//! and `Replace` is explicit per item. No partial files are left in the
//! library on any code path.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use chrono::{SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::{CoreError, Result};
use crate::gamelist::GameList;
use crate::launchbox::{
    LaunchBoxClient, LaunchBoxError, all_canonical_systems, resolve_platform,
    system_id_for_launchbox_platform,
};
use crate::library::{
    display_name, extension_lower, format_from_path, parse_cue_refs, parse_gdi_refs,
    parse_m3u_refs, scan_library, title_from_path,
};
use crate::logs::{LogLevel, Logger};
use crate::metadata::{
    AddMetadataGame, FieldPreview, MatchConfidence, MediaPreview, PreviewAction,
    apply_metadata_plan, build_add_metadata_preview, build_metadata_plan_for_add,
    confidence_from_exactness,
};
use crate::model::{RomEntry, RomFile, RomFormat};

/// Log category used by this module.
pub const ADD_CATEGORY: &str = "add";

/// How long a plan stays valid before the caller must re-plan.
const PLAN_TTL_MINUTES: i64 = 15;

/// Copy buffer size (64 KiB).
const COPY_BUFFER_SIZE: usize = 64 * 1024;

/// Staging directory name prefix inside a system directory.
const STAGING_PREFIX: &str = ".r36tools-add-";

/// Backup name prefix for replaced originals.
const BACKUP_PREFIX: &str = ".r36tools-add-bak-";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictKind {
    Name,
    Hash,
    NameAndHash,
    DuplicateInBatch,
    Unsupported,
    MissingReference,
    SourceMissing,
    UnknownSystem,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AddItemAction {
    Add,
    Skip,
    Rename,
    Replace,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddSourceFile {
    pub source_path: String,
    pub relative_name: String,
    pub size_bytes: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddConflict {
    pub kind: ConflictKind,
    pub existing_paths: Vec<String>,
    pub duplicate_of: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemOption {
    pub system_id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddMetadataPreview {
    pub game_name: String,
    pub database_id: String,
    pub platform: String,
    pub confidence: MatchConfidence,
    pub doubtful: bool,
    pub fields: Vec<FieldPreview>,
    pub media: Vec<MediaPreview>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddPlanItem {
    /// Primary source absolute path.
    pub id: String,
    pub primary_source_path: String,
    pub title: String,
    pub format: RomFormat,
    pub system_id: Option<String>,
    pub suggested_system_id: Option<String>,
    pub classification_reason: String,
    pub classification_ambiguous: bool,
    /// Primary file first.
    pub source_files: Vec<AddSourceFile>,
    pub primary_destination_path: Option<String>,
    pub destination_paths: Vec<String>,
    pub renamed_destination_paths: Vec<String>,
    pub size_bytes: u64,
    pub sha256: String,
    pub conflict: Option<AddConflict>,
    pub default_action: AddItemAction,
    pub blocked: bool,
    pub error: Option<String>,
    pub warnings: Vec<String>,
    pub selected_by_default: bool,
    #[serde(default)]
    pub metadata: Option<AddMetadataPreview>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct AddPlanSummary {
    pub total_items: usize,
    pub total_files: usize,
    pub ready_items: usize,
    pub conflict_items: usize,
    pub blocked_items: usize,
    pub total_bytes: u64,
    pub free_bytes: u64,
    pub space_sufficient: bool,
    #[serde(default)]
    pub metadata_items: usize,
    #[serde(default)]
    pub metadata_fields: usize,
    #[serde(default)]
    pub metadata_media: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddPlan {
    pub id: String,
    pub root: String,
    pub created_at: String,
    pub expires_at: String,
    pub items: Vec<AddPlanItem>,
    pub summary: AddPlanSummary,
    pub library_systems: Vec<String>,
    #[serde(default)]
    pub available_systems: Vec<SystemOption>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddItemDecision {
    pub item_id: String,
    pub action: AddItemAction,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddProgress {
    /// preparing | copying | finalizing | done
    pub phase: String,
    pub item_index: usize,
    pub item_total: usize,
    pub file_index: usize,
    pub file_total: usize,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub current_file: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AddOperationStatus {
    #[default]
    Completed,
    Cancelled,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppliedFile {
    pub path: String,
    pub size_bytes: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddAppliedItem {
    pub id: String,
    pub system_id: String,
    pub title: String,
    pub format: RomFormat,
    pub files: Vec<AppliedFile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddGamelistState {
    pub system_id: String,
    pub gamelist_path: String,
    pub hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct AddOperationResult {
    pub status: AddOperationStatus,
    pub items_added: usize,
    pub items_renamed: usize,
    pub items_replaced: usize,
    pub items_skipped: usize,
    pub files_copied: usize,
    pub bytes_copied: u64,
    pub warnings: Vec<String>,
    pub error: Option<String>,
    pub duration_ms: u64,
    #[serde(default)]
    pub metadata_applied: usize,
    #[serde(default)]
    pub metadata_fields_added: usize,
    #[serde(default)]
    pub metadata_media_downloaded: usize,
    #[serde(default)]
    pub added_items: Vec<AddAppliedItem>,
    #[serde(default)]
    pub media_files: Vec<AppliedFile>,
    #[serde(default)]
    pub gamelist_states: Vec<AddGamelistState>,
    #[serde(default)]
    pub used_replace: bool,
}

fn log_add(logger: Option<&Logger>, level: LogLevel, message: &str, details: Option<&str>) {
    if let Some(logger) = logger {
        logger.log(level, ADD_CATEGORY, message, details);
    }
}

fn unique_suffix() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let count = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!(
        "{}-{}-{}",
        Utc::now().format("%Y%m%d%H%M%S%3f"),
        std::process::id(),
        count
    )
}

/// Classification table: extension -> ordered candidate system ids.
fn candidates_for(extension: &str) -> Option<&'static [&'static str]> {
    match extension {
        "gba" => Some(&["gba"]),
        "gb" => Some(&["gb"]),
        "gbc" => Some(&["gbc"]),
        "nes" => Some(&["nes"]),
        "fds" => Some(&["famicom"]),
        "sfc" | "smc" => Some(&["snes", "sfc"]),
        "n64" | "z64" | "v64" => Some(&["n64"]),
        "nds" => Some(&["nds"]),
        "3ds" => Some(&["3ds"]),
        "md" | "gen" | "smd" => Some(&["megadrive"]),
        "pce" => Some(&["pcengine"]),
        "pbp" => Some(&["psx"]),
        "cso" => Some(&["psp"]),
        "chd" => Some(&["psx"]),
        "cue" => Some(&["psx"]),
        "gdi" | "cdi" => Some(&["dreamcast"]),
        "iso" => Some(&["psx", "dreamcast"]),
        "bin" => Some(&["megadrive", "psx", "dreamcast"]),
        "img" => Some(&["psx"]),
        "a26" => Some(&["atari2600"]),
        "a52" => Some(&["atari5200"]),
        "a78" => Some(&["atari7800"]),
        "lnx" => Some(&["atarilynx"]),
        "ngp" => Some(&["ngp"]),
        "ngc" => Some(&["ngpc"]),
        "ws" | "wsc" => Some(&["wonderswan", "wonderswancolor"]),
        "vb" => Some(&["virtualboy"]),
        "vec" => Some(&["vectrex"]),
        "int" | "col" => Some(&["intellivision", "colecovision"]),
        "bas" => Some(&["c64"]),
        "adf" | "d64" | "tap" | "t64" => Some(&["amiga", "c64"]),
        "prg" => Some(&["c64"]),
        "d81" => Some(&["c64"]),
        "rom" => Some(&["mame"]),
        "7z" | "rar" => Some(&["mame"]),
        "scummvm" => Some(&["scummvm"]),
        "easyrpg" => Some(&["easyrpg"]),
        "wolf" => Some(&["wolf"]),
        _ => None,
    }
}

fn is_supported_extension(extension: &str) -> bool {
    extension == "zip" || extension == "m3u" || candidates_for(extension).is_some()
}

fn is_safe_system_name(name: &str) -> bool {
    // Reject leading/trailing whitespace and dot-prefixed (hidden) names.
    if name != name.trim() || name.starts_with('.') {
        return false;
    }
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains('\0')
}

/// Validates a root-relative path component list (no empty/`.`/`..` parts, no
/// absolute path, backslashes or NUL bytes). Used to reject hand-built plans.
fn is_safe_relative_path(path: &str) -> bool {
    if path.is_empty() || path.starts_with('/') || path.contains('\\') || path.contains('\0') {
        return false;
    }
    path.split('/')
        .all(|component| !component.is_empty() && component != "." && component != "..")
}

/// Reads a text reference file lossily (non-UTF8-safe), stripping a UTF-8 BOM.
fn read_text_lossy(path: &Path) -> Option<String> {
    let bytes = fs::read(path).ok()?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    Some(text.strip_prefix('\u{feff}').unwrap_or(&text).to_string())
}

/// Human-readable "unknown system" reason for an inner-content container.
fn unknown_contents_reason(container: &str) -> String {
    match container {
        "zip" => "Zip contents do not identify a system".to_string(),
        "m3u" => "Playlist contents do not identify a system".to_string(),
        other => format!("{other} contents do not identify a system"),
    }
}

/// Extracts the basename of a zip entry or m3u reference, skipping directory
/// entries, hidden files and macOS metadata (`__MACOSX`, `._*`, `.DS_Store`).
fn entry_basename(name: &str) -> Option<String> {
    // Skip empty names and directory entries (trailing slash).
    if name.is_empty() || name.ends_with('/') {
        return None;
    }
    let parts: Vec<&str> = name.split('/').collect();
    for part in &parts {
        if part.is_empty() || part.starts_with('.') || *part == "__MACOSX" {
            return None;
        }
    }
    parts.last().map(|part| part.to_string())
}

/// Picks the local system for an inner extension, preferring an existing
/// library system over the default (first) candidate. The boolean reports
/// whether the extension maps to more than one candidate system.
fn choose_system_for_extension(
    extension: &str,
    existing_systems: &[String],
) -> Option<(String, bool)> {
    let candidates = candidates_for(extension)?;
    let existing: Vec<&str> = candidates
        .iter()
        .filter(|candidate| existing_systems.iter().any(|system| system == *candidate))
        .copied()
        .collect();
    let chosen = if !existing.is_empty() {
        existing[0]
    } else {
        candidates[0]
    };
    Some((chosen.to_string(), candidates.len() > 1))
}

/// Collects the existing-aware systems implied by inner entry extensions.
fn collect_entry_content_systems(
    names: &[String],
    existing_systems: &[String],
    systems: &mut Vec<String>,
) {
    for name in names {
        let Some(base) = entry_basename(name) else {
            continue;
        };
        let Some(ext) = extension_lower(&base) else {
            continue;
        };
        if let Some((chosen, _)) = choose_system_for_extension(&ext, existing_systems) {
            systems.push(chosen);
        }
    }
}

/// Classifies an inner-content container (`.zip` or `.m3u`) by inspecting the
/// recognized ROM extensions of its entries. Each recognized extension maps to
/// its existing-aware local system; a single distinct system classifies it,
/// anything else is ambiguous. The reason names the actual inner extension.
fn classify_from_entries(
    container: &str,
    names: &[String],
    existing_systems: &[String],
) -> (Option<String>, Option<String>, String, bool) {
    let mut systems: Vec<String> = Vec::new();
    let mut extensions: Vec<String> = Vec::new();
    let mut any_multi_candidate = false;
    for name in names {
        let Some(base) = entry_basename(name) else {
            continue;
        };
        let Some(ext) = extension_lower(&base) else {
            continue;
        };
        let Some((chosen, multi_candidate)) = choose_system_for_extension(&ext, existing_systems)
        else {
            continue;
        };
        if multi_candidate {
            any_multi_candidate = true;
        }
        extensions.push(ext);
        systems.push(chosen);
    }
    systems.sort();
    systems.dedup();
    extensions.sort();
    extensions.dedup();
    if systems.len() == 1 && !extensions.is_empty() {
        let system = systems[0].clone();
        let extension = extensions[0].clone();
        let label = if container == "zip" {
            "Zip"
        } else {
            "Playlist"
        };
        (
            Some(system.clone()),
            Some(system),
            format!("{label} contains a .{extension} file"),
            any_multi_candidate,
        )
    } else {
        (None, None, unknown_contents_reason(container), true)
    }
}

/// Returns the existing-aware local systems implied by the content of a
/// source path (zip entries, m3u references, or its own extension).
fn content_candidates_for(
    path: &str,
    ext: Option<&str>,
    existing_systems: &[String],
) -> Vec<String> {
    let mut systems: Vec<String> = Vec::new();
    match ext {
        Some("zip") => {
            if let Some(entries) = zip_entry_names(Path::new(path)) {
                collect_entry_content_systems(&entries, existing_systems, &mut systems);
            }
        }
        Some("m3u") => {
            let text = read_text_lossy(Path::new(path)).unwrap_or_default();
            let refs = parse_m3u_refs(&text);
            collect_entry_content_systems(&refs, existing_systems, &mut systems);
        }
        _ => {
            if let Some(ext) = ext
                && let Some((chosen, _)) = choose_system_for_extension(ext, existing_systems)
            {
                systems.push(chosen);
            }
        }
    }
    systems.sort();
    systems.dedup();
    systems
}

/// Fallback classification using the file extension or container contents,
/// without LaunchBox SQL clues.
fn classify_fallback(
    path: &str,
    ext: Option<&str>,
    library_systems: &[String],
) -> (Option<String>, Option<String>, String, bool) {
    match ext {
        Some("zip") => {
            let entries = zip_entry_names(Path::new(path));
            match entries {
                Some(names) => classify_from_entries("zip", &names, library_systems),
                None => (None, None, unknown_contents_reason("zip"), true),
            }
        }
        Some("m3u") => {
            let text = read_text_lossy(Path::new(path)).unwrap_or_default();
            let refs = parse_m3u_refs(&text);
            classify_from_entries("m3u", &refs, library_systems)
        }
        _ => classify_system(path, ext, None, library_systems),
    }
}

/// Maps a LaunchBox platform name to the local system id to use for
/// classification: the canonical id when present in the library, otherwise the
/// first existing library alias mapping to the same platform, otherwise the
/// canonical id.
fn platform_to_local_system(platform: &str, library_systems: &[String]) -> Option<String> {
    let canonical = system_id_for_launchbox_platform(platform)?;
    if library_systems
        .iter()
        .any(|system| system.eq_ignore_ascii_case(canonical))
    {
        return Some(canonical.to_string());
    }
    let mut aliases: Vec<&String> = library_systems
        .iter()
        .filter(|system| {
            resolve_platform(system)
                .map(|mapped| mapped.eq_ignore_ascii_case(platform.trim()))
                .unwrap_or(false)
        })
        .collect();
    aliases.sort();
    if let Some(alias) = aliases.first() {
        return Some((*alias).clone());
    }
    Some(canonical.to_string())
}

/// Classifies a source file into a library system.
///
/// Returns `(system_id, suggested_system_id, reason, ambiguous)`.
pub fn classify_system(
    file_name: &str,
    extension: Option<&str>,
    zip_entry_names: Option<&[String]>,
    existing_systems: &[String],
) -> (Option<String>, Option<String>, String, bool) {
    let ext = extension
        .map(|ext| ext.to_ascii_lowercase())
        .or_else(|| extension_lower(file_name))
        .unwrap_or_default();

    if ext == "zip" || ext == "m3u" {
        let Some(names) = zip_entry_names else {
            return (
                None,
                None,
                unknown_contents_reason(if ext == "zip" { "zip" } else { "m3u" }),
                true,
            );
        };
        return classify_from_entries(&ext, names, existing_systems);
    }

    let Some(candidates) = candidates_for(&ext) else {
        return (None, None, format!("Unsupported file type: {ext}"), false);
    };

    let existing: Vec<&str> = candidates
        .iter()
        .filter(|candidate| existing_systems.iter().any(|system| system == *candidate))
        .copied()
        .collect();

    if existing.is_empty() {
        let default = candidates[0].to_string();
        let ambiguous = candidates.len() > 1;
        (
            Some(default.clone()),
            Some(default.clone()),
            format!("Extension .{ext} maps to {default}"),
            ambiguous,
        )
    } else {
        let chosen = existing[0].to_string();
        let ambiguous = candidates.len() > 1 && existing.len() != 1;
        (
            Some(chosen.clone()),
            Some(chosen.clone()),
            format!("Extension .{ext} maps to {chosen}"),
            ambiguous,
        )
    }
}

/// Reads the entry names of a zip archive, or `None` if it cannot be read.
fn zip_entry_names(path: &Path) -> Option<Vec<String>> {
    let file = File::open(path).ok()?;
    let mut archive = zip::ZipArchive::new(std::io::BufReader::new(file)).ok()?;
    let mut names = Vec::new();
    for index in 0..archive.len() {
        if let Ok(entry) = archive.by_index(index) {
            names.push(entry.name().to_string());
        }
    }
    Some(names)
}

/// Classifies a primary source path using LaunchBox SQL clues when available,
/// falling back to content/extension classification, and applies its system
/// override. Returns `(system_id, suggested_system_id, reason, ambiguous)`.
fn classify_primary_set(
    path: &str,
    ext: Option<&str>,
    library_systems: &[String],
    system_overrides: &HashMap<String, String>,
    launchbox: Option<&LaunchBoxClient>,
    logger: Option<&Logger>,
) -> Result<(Option<String>, Option<String>, String, bool)> {
    let title = title_from_path(path);
    let file_name = Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| basename_of(path));

    let (classified, suggested, reason, ambiguous) = if let Some(client) = launchbox {
        match client.filename_platform_clues(&file_name, &title) {
            Ok(platforms) => {
                let mut clue_pairs: Vec<(String, String)> = Vec::new();
                for platform in platforms {
                    match platform_to_local_system(&platform, library_systems) {
                        Some(candidate) => clue_pairs.push((candidate, platform)),
                        None => log_add(
                            logger,
                            LogLevel::Debug,
                            "LaunchBox platform clue has no local system mapping",
                            Some(&format!("item={path} platform={platform}")),
                        ),
                    }
                }
                clue_pairs.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
                let mut deduped: Vec<(String, String)> = Vec::new();
                for pair in clue_pairs {
                    if !deduped.iter().any(|(system, _)| *system == pair.0) {
                        deduped.push(pair);
                    }
                }
                if deduped.len() == 1 {
                    let (candidate, platform) = deduped[0].clone();
                    let reason = format!("LaunchBox filename match: {platform}");
                    (Some(candidate.clone()), Some(candidate), reason, false)
                } else if deduped.len() > 1 {
                    let clue_systems: Vec<String> =
                        deduped.iter().map(|(system, _)| system.clone()).collect();
                    let platform_names: Vec<String> = deduped
                        .iter()
                        .map(|(_, platform)| platform.clone())
                        .collect();
                    let content = content_candidates_for(path, ext, library_systems);
                    let intersection: Vec<String> = content
                        .iter()
                        .filter(|system| clue_systems.contains(system))
                        .cloned()
                        .collect();
                    let (chosen, reason) = match intersection.first() {
                        Some(first) => (
                            first.clone(),
                            format!(
                                "Multiple LaunchBox matches ({}); content inspection selected {first}",
                                platform_names.join(", ")
                            ),
                        ),
                        None => (
                            clue_systems[0].clone(),
                            "Multiple LaunchBox platforms matched; choose target system"
                                .to_string(),
                        ),
                    };
                    (
                        Some(chosen.clone()),
                        Some(chosen),
                        reason,
                        intersection.len() > 1 || clue_systems.len() > 1,
                    )
                } else {
                    classify_fallback(path, ext, library_systems)
                }
            }
            Err(error) => {
                let level = if matches!(error, LaunchBoxError::DatabaseMissing) {
                    LogLevel::Debug
                } else {
                    LogLevel::Warn
                };
                log_add(
                    logger,
                    level,
                    "LaunchBox platform clue lookup failed",
                    Some(&format!("item={path} error={error}")),
                );
                classify_fallback(path, ext, library_systems)
            }
        }
    } else {
        classify_fallback(path, ext, library_systems)
    };

    log_add(
        logger,
        LogLevel::Debug,
        "Add item classified",
        Some(&format!(
            "item={path} system={:?} reason={reason} ambiguous={ambiguous}",
            classified
        )),
    );

    let suggested_system_id = suggested;
    let mut system_id = classified;
    let mut reason = reason;
    let mut ambiguous = ambiguous;
    if let Some(override_id) = system_overrides.get(path) {
        if !is_safe_system_name(override_id) {
            return Err(CoreError::InvalidData(format!(
                "Invalid system override: {override_id}"
            )));
        }
        system_id = Some(override_id.clone());
        reason = "Target system selected manually".to_string();
        ambiguous = false;
    }
    Ok((system_id, suggested_system_id, reason, ambiguous))
}

/// A discovered source set: the primary file plus any absorbed referenced
/// files, in dependency order (primary first).
struct DiscoveredSet {
    primary: PathBuf,
    /// (absolute path, relative name relative to the primary's parent dir).
    files: Vec<(PathBuf, String)>,
    /// Blocking discovery error (missing reference or cycle).
    error: Option<String>,
    /// The primary itself does not exist (source missing).
    missing: bool,
}

/// Resolves a reference relative to the referencing file's directory, never
/// escaping the primary source directory. `None` for absolute or escaping
/// references.
fn resolve_source_ref(current_dir: &Path, primary_dir: &Path, raw: &str) -> Option<PathBuf> {
    let normalized = raw.replace('\\', "/");
    if normalized.is_empty() || normalized.starts_with('/') {
        return None;
    }
    let mut path = current_dir.to_path_buf();
    for component in normalized.split('/') {
        match component {
            "" | "." => {}
            ".." => {
                if path == primary_dir || !path.starts_with(primary_dir) {
                    return None;
                }
                path.pop();
            }
            other => path.push(other),
        }
    }
    if !path.starts_with(primary_dir) {
        return None;
    }
    Some(path)
}

fn relative_name_from(primary_dir: &Path, abs: &Path) -> String {
    let rel = abs.strip_prefix(primary_dir).unwrap_or(abs);
    rel.components()
        .map(|component| component.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

fn is_reference_container(path: &Path) -> bool {
    matches!(
        extension_lower(&path.to_string_lossy()).as_deref(),
        Some("cue" | "gdi" | "m3u")
    )
}

fn parse_refs_for(path: &Path, text: &str) -> Vec<String> {
    match extension_lower(&path.to_string_lossy()).as_deref() {
        Some("cue") => parse_cue_refs(text),
        Some("gdi") => parse_gdi_refs(text),
        Some("m3u") => parse_m3u_refs(text),
        _ => Vec::new(),
    }
}

fn absorb(
    file_abs: &Path,
    primary_dir: &Path,
    stack: &mut Vec<PathBuf>,
    seen: &mut HashSet<PathBuf>,
    expanded: &mut HashSet<PathBuf>,
    files: &mut Vec<(PathBuf, String)>,
    error: &mut Option<String>,
) {
    if !expanded.insert(file_abs.to_path_buf()) {
        return;
    }
    if !is_reference_container(file_abs) {
        return;
    }

    let text = match read_text_lossy(file_abs) {
        Some(text) => text,
        None => {
            if error.is_none() {
                *error = Some(format!(
                    "Referenced file is missing: {}",
                    file_abs.display()
                ));
            }
            return;
        }
    };
    let refs = parse_refs_for(file_abs, &text);
    let current_dir = file_abs.parent().unwrap_or(primary_dir);

    for raw in refs {
        let Some(resolved_abs) = resolve_source_ref(current_dir, primary_dir, &raw) else {
            if error.is_none() {
                *error = Some(format!("Referenced file is missing: {raw}"));
            }
            continue;
        };
        if stack.contains(&resolved_abs) {
            if error.is_none() {
                *error = Some("Reference cycle detected".to_string());
            }
            continue;
        }
        if !resolved_abs.is_file() {
            if error.is_none() {
                *error = Some(format!("Referenced file is missing: {raw}"));
            }
            continue;
        }
        let rel_name = relative_name_from(primary_dir, &resolved_abs);
        if seen.insert(resolved_abs.clone()) {
            files.push((resolved_abs.clone(), rel_name));
        }
        if is_reference_container(&resolved_abs) {
            stack.push(resolved_abs.clone());
            absorb(
                &resolved_abs,
                primary_dir,
                stack,
                seen,
                expanded,
                files,
                error,
            );
            stack.pop();
        }
    }
}

fn discover_set(primary: &Path) -> DiscoveredSet {
    let primary_dir = primary.parent().unwrap_or_else(|| Path::new("."));
    let primary_rel = primary
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut files = vec![(primary.to_path_buf(), primary_rel)];
    let mut stack = vec![primary.to_path_buf()];
    let mut seen: HashSet<PathBuf> = std::iter::once(primary.to_path_buf()).collect();
    let mut expanded: HashSet<PathBuf> = HashSet::new();
    let mut error: Option<String> = None;
    absorb(
        primary,
        primary_dir,
        &mut stack,
        &mut seen,
        &mut expanded,
        &mut files,
        &mut error,
    );
    DiscoveredSet {
        primary: primary.to_path_buf(),
        files,
        error,
        missing: false,
    }
}

fn sha256_file(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; COPY_BUFFER_SIZE];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

/// Item hash: SHA-256 of the sorted per-file hashes.
fn sha256_concat(mut hashes: Vec<String>) -> String {
    hashes.sort();
    let mut hasher = Sha256::new();
    for hash in &hashes {
        hasher.update(hash.as_bytes());
    }
    format!("{:x}", hasher.finalize())
}

#[cfg(unix)]
fn available_space(root: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let c_path = std::ffi::CString::new(root.as_os_str().as_bytes()).ok()?;
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::statvfs(c_path.as_ptr(), &mut stat) };
    if rc != 0 {
        return None;
    }
    let block_size = if stat.f_frsize > 0 {
        stat.f_frsize
    } else {
        stat.f_bsize
    };
    Some((block_size as u64).saturating_mul(stat.f_bavail as u64))
}

#[cfg(not(unix))]
fn available_space(_root: &Path) -> Option<u64> {
    None
}

/// Hash of an existing library file, cached and tolerant of files that
/// disappeared since the scan.
fn hash_cached(root: &Path, rel: &str, cache: &mut HashMap<String, String>) -> Option<String> {
    if let Some(hash) = cache.get(rel) {
        return Some(hash.clone());
    }
    let hash = sha256_file(&root.join(rel)).ok()?;
    cache.insert(rel.to_string(), hash.clone());
    Some(hash)
}

struct ExistingRom {
    id: String,
    files: Vec<(String, u64)>,
    total_size: u64,
}

fn apply_suffix(dest: &str, n: usize) -> String {
    let (dir, base) = dest.rsplit_once('/').unwrap_or(("", dest));
    let renamed_base = match base.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => format!("{stem} ({n}).{ext}"),
        _ => format!("{base} ({n})"),
    };
    if dir.is_empty() {
        renamed_base
    } else {
        format!("{dir}/{renamed_base}")
    }
}

/// True when anything (including a directory or dangling symlink) already
/// occupies `path`.
fn destination_exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

fn propose_rename(
    base: &[String],
    existing: &HashSet<String>,
    claimed: &HashSet<String>,
    root: &Path,
) -> Result<Vec<String>> {
    for n in 1..=10_000usize {
        let renamed: Vec<String> = base.iter().map(|dest| apply_suffix(dest, n)).collect();
        let free = renamed.iter().all(|dest| {
            !existing.contains(dest)
                && !claimed.contains(dest)
                && !destination_exists(&root.join(dest))
        });
        if free {
            return Ok(renamed);
        }
    }
    let name = base
        .first()
        .map(|dest| basename_of(dest))
        .unwrap_or_default();
    Err(CoreError::InvalidData(format!(
        "Could not find a free name for {name}."
    )))
}

fn conflict_message(
    kind: &ConflictKind,
    existing_conflicts: &[String],
    claimed_conflicts: &[String],
    duplicate_of: Option<&str>,
) -> String {
    let name_message = if !existing_conflicts.is_empty() {
        format!(
            "Name collision: {} already exists",
            existing_conflicts.join(", ")
        )
    } else if !claimed_conflicts.is_empty() {
        format!(
            "Another selected file targets {}",
            claimed_conflicts.join(", ")
        )
    } else {
        String::new()
    };
    match kind {
        ConflictKind::Name | ConflictKind::NameAndHash => match duplicate_of {
            Some(dup) => format!("{name_message}; identical content already exists: {dup}"),
            None => name_message,
        },
        ConflictKind::Hash => {
            format!(
                "Identical content already exists: {}",
                duplicate_of.unwrap_or("")
            )
        }
        ConflictKind::DuplicateInBatch => {
            format!(
                "Identical to another selected file: {}",
                duplicate_of.unwrap_or("")
            )
        }
        _ => String::new(),
    }
}

/// Builds the read-only add plan. The library is never modified.
pub fn plan_add_roms(
    root: &Path,
    source_paths: &[String],
    system_overrides: &HashMap<String, String>,
    logger: Option<&Logger>,
) -> Result<AddPlan> {
    plan_add_roms_with_context(root, source_paths, system_overrides, None, logger)
}

/// Builds the read-only add plan with optional LaunchBox context for
/// SQL-guided console classification and integrated metadata previews.
pub fn plan_add_roms_with_context(
    root: &Path,
    source_paths: &[String],
    system_overrides: &HashMap<String, String>,
    launchbox: Option<&LaunchBoxClient>,
    logger: Option<&Logger>,
) -> Result<AddPlan> {
    if !root.is_dir() {
        return Err(CoreError::InvalidRoot(root.display().to_string()));
    }

    let started = Utc::now();

    let mut paths: Vec<String> = Vec::new();
    let mut seen_paths: HashSet<String> = HashSet::new();
    for raw in source_paths {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        if seen_paths.insert(trimmed.to_string()) {
            paths.push(trimmed.to_string());
        }
    }
    paths.sort();
    if paths.is_empty() {
        return Err(CoreError::InvalidData(
            "Select at least one ROM file to add.".to_string(),
        ));
    }

    log_add(
        logger,
        LogLevel::Info,
        "Add plan started",
        Some(&format!("root={} sources={}", root.display(), paths.len())),
    );

    let inventory = scan_library(root)?;
    let library_systems: Vec<String> = inventory
        .systems
        .iter()
        .map(|system| system.system_id.clone())
        .collect();

    let mut existing_paths: HashSet<String> = HashSet::new();
    let mut size_to_paths: HashMap<u64, Vec<String>> = HashMap::new();
    let mut file_to_rom: HashMap<String, String> = HashMap::new();
    let mut existing_roms: Vec<ExistingRom> = Vec::new();
    for system in &inventory.systems {
        for rom in &system.roms {
            let mut rom_files = Vec::new();
            for file in &rom.files {
                existing_paths.insert(file.path.clone());
                size_to_paths
                    .entry(file.size_bytes)
                    .or_default()
                    .push(file.path.clone());
                file_to_rom.insert(file.path.clone(), rom.id.clone());
                rom_files.push((file.path.clone(), file.size_bytes));
            }
            existing_roms.push(ExistingRom {
                id: rom.id.clone(),
                files: rom_files,
                total_size: rom.size_bytes,
            });
        }
    }

    // Discover source sets for every selected file.
    let mut discovered: Vec<DiscoveredSet> = Vec::new();
    for path in &paths {
        let p = Path::new(path);
        if !p.is_file() {
            discovered.push(DiscoveredSet {
                primary: p.to_path_buf(),
                files: Vec::new(),
                error: None,
                missing: true,
            });
        } else {
            discovered.push(discover_set(p));
        }
    }

    // Precompute classification and block status for each discovered set so
    // that a set which will itself be blocked (missing/cycle, unsupported, or
    // unknown system after override) never absorbs explicitly selected files.
    struct PreClassified {
        system_id: Option<String>,
        suggested_system_id: Option<String>,
        reason: String,
        ambiguous: bool,
        blocked: bool,
    }
    let mut preclassified: HashMap<String, PreClassified> = HashMap::new();
    for set in &discovered {
        let path = set.primary.to_string_lossy().into_owned();
        if set.missing {
            preclassified.insert(
                path,
                PreClassified {
                    system_id: None,
                    suggested_system_id: None,
                    reason: String::new(),
                    ambiguous: false,
                    blocked: true,
                },
            );
            continue;
        }
        let ext = extension_lower(&path);
        let (system_id, suggested_system_id, reason, ambiguous) = classify_primary_set(
            &path,
            ext.as_deref(),
            &library_systems,
            system_overrides,
            launchbox,
            logger,
        )?;
        let blocked = set.error.is_some()
            || ext
                .as_deref()
                .map(|ext| !is_supported_extension(ext))
                .unwrap_or(true)
            || system_id.is_none();
        preclassified.insert(
            path,
            PreClassified {
                system_id,
                suggested_system_id,
                reason,
                ambiguous,
                blocked,
            },
        );
    }

    // Selected files that are absorbed (referenced) by another set are not
    // planned as standalone items. Only a set that will itself be planned as a
    // valid (non-blocked) item absorbs; blocked sets must not swallow
    // explicitly selected files.
    let mut absorbed_non_primary: HashSet<String> = HashSet::new();
    for set in &discovered {
        let path = set.primary.to_string_lossy().into_owned();
        let blocked = preclassified
            .get(&path)
            .map(|pre| pre.blocked)
            .unwrap_or(true);
        if blocked {
            continue;
        }
        for (abs, _) in set.files.iter().skip(1) {
            absorbed_non_primary.insert(abs.to_string_lossy().into_owned());
        }
    }

    let mut items: Vec<AddPlanItem> = Vec::new();
    let mut batch_hash: HashMap<String, String> = HashMap::new();
    let mut claimed_original: HashSet<String> = HashSet::new();
    let mut claimed_all: HashSet<String> = HashSet::new();
    let mut hash_cache: HashMap<String, String> = HashMap::new();

    for path in &paths {
        if absorbed_non_primary.contains(path) {
            continue;
        }
        let Some(set) = discovered
            .iter()
            .find(|set| set.primary.to_string_lossy() == *path)
        else {
            continue;
        };

        let title = title_from_path(path);
        let format = format_from_path(path);
        let ext = extension_lower(path);

        if set.missing {
            let error = format!("Source file is missing: {path}");
            items.push(blocked_item(
                path.clone(),
                title,
                format,
                ConflictKind::SourceMissing,
                &error,
            ));
            log_add(
                logger,
                LogLevel::Warn,
                "Add item blocked",
                Some(&format!("item={} reason={error}", path)),
            );
            continue;
        }

        // Build source files (primary first).
        let mut source_files: Vec<AddSourceFile> = Vec::new();
        let mut per_file_hashes: Vec<String> = Vec::new();
        let mut total_size: u64 = 0;
        for (abs, rel_name) in &set.files {
            let size = fs::metadata(abs)?.len();
            let sha = sha256_file(abs)?;
            per_file_hashes.push(sha.clone());
            total_size += size;
            source_files.push(AddSourceFile {
                source_path: abs.to_string_lossy().into_owned(),
                relative_name: rel_name.clone(),
                size_bytes: size,
                sha256: sha,
            });
        }
        let item_sha = sha256_concat(per_file_hashes);

        // Classification (and override) were precomputed before absorption.
        let pre = preclassified
            .get(path.as_str())
            .expect("precomputed classification");
        let suggested_system_id = pre.suggested_system_id.clone();
        let system_id = pre.system_id.clone();
        let reason = pre.reason.clone();
        let ambiguous = pre.ambiguous;

        // Blocked item determination.
        let mut error: Option<String> = None;
        let mut block_kind: Option<ConflictKind> = None;
        if let Some(discovery_error) = &set.error {
            error = Some(discovery_error.clone());
            block_kind = Some(ConflictKind::MissingReference);
        } else if ext
            .as_deref()
            .map(|ext| !is_supported_extension(ext))
            .unwrap_or(true)
        {
            error = Some(format!("Unsupported file type: {path}"));
            block_kind = Some(ConflictKind::Unsupported);
        } else if system_id.is_none() {
            error = Some("Could not identify the target system".to_string());
            block_kind = Some(ConflictKind::UnknownSystem);
        }

        if let (Some(error), Some(kind)) = (error.clone(), block_kind) {
            let mut item = blocked_item(path.clone(), title, format, kind, &error);
            item.source_files = source_files;
            item.size_bytes = total_size;
            item.sha256 = item_sha;
            item.suggested_system_id = suggested_system_id;
            item.classification_reason = reason;
            item.classification_ambiguous = ambiguous;
            items.push(item);
            log_add(
                logger,
                LogLevel::Warn,
                "Add item blocked",
                Some(&format!("item={} reason={error}", path)),
            );
            continue;
        }

        let system = system_id.clone().expect("checked above");

        let destination_paths: Vec<String> = source_files
            .iter()
            .map(|file| format!("{system}/{}", file.relative_name))
            .collect();
        let primary_destination_path = destination_paths.first().cloned();
        let renamed_destination_paths =
            propose_rename(&destination_paths, &existing_paths, &claimed_all, root)?;

        // Library hash duplicate.
        let mut library_dup: Option<String> = None;
        if source_files.len() == 1 {
            let file = &source_files[0];
            if let Some(candidates) = size_to_paths.get(&file.size_bytes) {
                for rel in candidates {
                    let Some(hash) = hash_cached(root, rel, &mut hash_cache) else {
                        continue;
                    };
                    if hash == file.sha256 {
                        library_dup = file_to_rom.get(rel).cloned().or_else(|| Some(rel.clone()));
                        break;
                    }
                }
            }
        } else {
            for rom in &existing_roms {
                if rom.total_size == total_size && rom.files.len() == source_files.len() {
                    let mut hashes = Vec::new();
                    let mut complete = true;
                    for (rel, _) in &rom.files {
                        match hash_cached(root, rel, &mut hash_cache) {
                            Some(hash) => hashes.push(hash),
                            None => {
                                complete = false;
                                break;
                            }
                        }
                    }
                    if complete && sha256_concat(hashes) == item_sha {
                        library_dup = Some(rom.id.clone());
                        break;
                    }
                }
            }
        }

        // Batch duplicate.
        let mut batch_dup: Option<String> = None;
        if let Some(first_id) = batch_hash.get(&item_sha) {
            batch_dup = Some(first_id.clone());
        } else {
            batch_hash.insert(item_sha.clone(), path.clone());
        }

        // Name conflict. A destination already on disk/inventory is a true
        // collision; a destination only claimed by an earlier selected item
        // must say so (so the UI never implies Replace overwrites a library
        // file when it would only overwrite a sibling copy in this batch).
        let mut existing_conflicts: Vec<String> = Vec::new();
        let mut claimed_conflicts: Vec<String> = Vec::new();
        for dest in &destination_paths {
            if existing_paths.contains(dest) || destination_exists(&root.join(dest)) {
                existing_conflicts.push(dest.clone());
            } else if claimed_original.contains(dest) {
                claimed_conflicts.push(dest.clone());
            }
        }
        let name_conflicts: Vec<String> = existing_conflicts
            .iter()
            .chain(claimed_conflicts.iter())
            .cloned()
            .collect();

        let duplicate_of = library_dup.clone().or_else(|| batch_dup.clone());
        let (conflict, default_action) = if name_conflicts.is_empty() && duplicate_of.is_none() {
            (None, AddItemAction::Add)
        } else {
            let kind = if !name_conflicts.is_empty() {
                if duplicate_of.is_some() {
                    ConflictKind::NameAndHash
                } else {
                    ConflictKind::Name
                }
            } else if library_dup.is_some() {
                ConflictKind::Hash
            } else {
                ConflictKind::DuplicateInBatch
            };
            let message = conflict_message(
                &kind,
                &existing_conflicts,
                &claimed_conflicts,
                duplicate_of.as_deref(),
            );
            (
                Some(AddConflict {
                    kind,
                    existing_paths: name_conflicts.clone(),
                    duplicate_of,
                    message,
                }),
                AddItemAction::Skip,
            )
        };

        claimed_original.extend(destination_paths.iter().cloned());
        claimed_all.extend(destination_paths.iter().cloned());
        claimed_all.extend(renamed_destination_paths.iter().cloned());

        items.push(AddPlanItem {
            id: path.clone(),
            primary_source_path: path.clone(),
            title,
            format,
            system_id: Some(system),
            suggested_system_id,
            classification_reason: reason,
            classification_ambiguous: ambiguous,
            source_files,
            primary_destination_path,
            destination_paths,
            renamed_destination_paths,
            size_bytes: total_size,
            sha256: item_sha,
            conflict,
            default_action,
            blocked: false,
            error: None,
            warnings: Vec::new(),
            selected_by_default: default_action == AddItemAction::Add,
            metadata: None,
        });
    }

    attach_metadata_previews(root, &mut items, launchbox, logger);

    let total_bytes: u64 = items
        .iter()
        .filter(|item| !item.blocked)
        .map(|item| item.size_bytes)
        .sum();
    let mut warnings = Vec::new();
    let free_bytes = match available_space(root) {
        Some(bytes) => bytes,
        None => {
            warnings.push("Could not determine free space in the library".to_string());
            0
        }
    };
    let space_sufficient = total_bytes <= free_bytes;

    let metadata_items = items.iter().filter(|item| item.metadata.is_some()).count();
    let metadata_fields = items
        .iter()
        .filter_map(|item| item.metadata.as_ref())
        .map(|metadata| {
            metadata
                .fields
                .iter()
                .filter(|field| field.action == PreviewAction::Add)
                .count()
        })
        .sum();
    let metadata_media = items
        .iter()
        .filter_map(|item| item.metadata.as_ref())
        .map(|metadata| {
            metadata
                .media
                .iter()
                .filter(|media| media.action == PreviewAction::Add)
                .count()
        })
        .sum();
    let summary = AddPlanSummary {
        total_items: items.len(),
        total_files: items.iter().map(|item| item.source_files.len()).sum(),
        ready_items: items
            .iter()
            .filter(|item| !item.blocked && item.conflict.is_none())
            .count(),
        conflict_items: items
            .iter()
            .filter(|item| !item.blocked && item.conflict.is_some())
            .count(),
        blocked_items: items.iter().filter(|item| item.blocked).count(),
        total_bytes,
        free_bytes,
        space_sufficient,
        metadata_items,
        metadata_fields,
        metadata_media,
    };
    let available_systems = build_available_systems(launchbox, &library_systems, logger);

    let now = Utc::now();
    let duration = (now - started).num_milliseconds();
    log_add(
        logger,
        LogLevel::Info,
        "Add plan ready",
        Some(&format!(
            "root={} items={} ready={} conflicts={} blocked={} bytes={} free={} duration_ms={}",
            root.display(),
            summary.total_items,
            summary.ready_items,
            summary.conflict_items,
            summary.blocked_items,
            summary.total_bytes,
            summary.free_bytes,
            duration
        )),
    );

    Ok(AddPlan {
        id: format!("add-{}", unique_suffix()),
        root: root.to_string_lossy().into_owned(),
        created_at: now.to_rfc3339_opts(SecondsFormat::Secs, true),
        expires_at: (now + chrono::Duration::minutes(PLAN_TTL_MINUTES))
            .to_rfc3339_opts(SecondsFormat::Secs, true),
        items,
        summary,
        library_systems,
        available_systems,
        warnings,
    })
}

/// Builds the system list offered by the preview: existing library systems
/// unioned with the SQL index platforms (when available) or the full canonical
/// catalog fallback.
fn build_available_systems(
    launchbox: Option<&LaunchBoxClient>,
    library_systems: &[String],
    logger: Option<&Logger>,
) -> Vec<SystemOption> {
    let mut by_id: BTreeMap<String, String> = BTreeMap::new();
    let mut index_platforms: Option<Vec<String>> = None;
    if let Some(client) = launchbox {
        match client.available_platforms() {
            Ok(platforms) => index_platforms = Some(platforms),
            Err(error) => {
                let level = if matches!(error, LaunchBoxError::DatabaseMissing) {
                    LogLevel::Debug
                } else {
                    LogLevel::Warn
                };
                log_add(
                    logger,
                    level,
                    "LaunchBox platform catalog unavailable; using full catalog",
                    Some(&error.to_string()),
                );
            }
        }
    }
    match index_platforms {
        Some(mut platforms) => {
            platforms.sort();
            platforms.dedup();
            for platform in platforms {
                match system_id_for_launchbox_platform(&platform) {
                    Some(system_id) => {
                        by_id.entry(system_id.to_string()).or_insert(platform);
                    }
                    None => log_add(
                        logger,
                        LogLevel::Debug,
                        "LaunchBox platform catalog entry has no local system mapping",
                        Some(&platform),
                    ),
                }
            }
        }
        None => {
            for (system_id, platform) in all_canonical_systems() {
                by_id
                    .entry(system_id.to_string())
                    .or_insert_with(|| platform.to_string());
            }
        }
    }
    for existing in library_systems {
        by_id
            .entry(existing.clone())
            .or_insert_with(|| display_name(existing));
    }
    let mut options: Vec<SystemOption> = by_id
        .into_iter()
        .map(|(system_id, name)| SystemOption { system_id, name })
        .collect();
    options.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.system_id.cmp(&b.system_id))
    });
    options
}

fn synthetic_rom_entry(
    system_id: &str,
    destination: &str,
    title: &str,
    item: &AddPlanItem,
) -> RomEntry {
    let files = item
        .source_files
        .iter()
        .map(|file| RomFile {
            path: format!("{system_id}/{}", file.relative_name),
            size_bytes: file.size_bytes,
        })
        .collect();
    RomEntry {
        id: destination.to_string(),
        system_id: system_id.to_string(),
        primary_path: destination.to_string(),
        title: title.to_string(),
        files,
        format: item.format,
        size_bytes: item.size_bytes,
        incomplete: false,
        missing_files: Vec::new(),
    }
}

/// Fills `item.metadata` for matched non-blocked items using LaunchBox
/// lookups and previews. Any lookup or preview error is logged and skipped;
/// planning never fails because of metadata.
fn attach_metadata_previews(
    root: &Path,
    items: &mut [AddPlanItem],
    launchbox: Option<&LaunchBoxClient>,
    logger: Option<&Logger>,
) {
    let Some(client) = launchbox else {
        return;
    };
    let mut groups: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (index, item) in items.iter().enumerate() {
        if item.blocked {
            continue;
        }
        let Some(system_id) = item.system_id.clone() else {
            continue;
        };
        if item.destination_paths.is_empty() {
            continue;
        }
        groups.entry(system_id).or_default().push(index);
    }
    let mut updates: HashMap<usize, AddMetadataPreview> = HashMap::new();
    for (system_id, indices) in groups {
        if resolve_platform(&system_id).is_none() {
            log_add(
                logger,
                LogLevel::Debug,
                "Add metadata preview skipped for unsupported LaunchBox system",
                Some(&format!("system={system_id}")),
            );
            continue;
        }
        let roms: Vec<RomEntry> = indices
            .iter()
            .map(|&index| {
                let item = &items[index];
                let destination = &item.destination_paths[0];
                synthetic_rom_entry(&system_id, destination, &item.title, item)
            })
            .collect();
        let matches = match client.lookup_roms(&system_id, &roms) {
            Ok(matches) => matches,
            Err(error) => {
                log_add(
                    logger,
                    LogLevel::Warn,
                    "Add metadata preview lookup failed",
                    Some(&format!("system={system_id} error={error}")),
                );
                continue;
            }
        };
        for &index in &indices {
            let item = &items[index];
            let destination = &item.destination_paths[0];
            let Some(found) = matches.get(destination) else {
                continue;
            };
            let Some(game) = &found.game else {
                continue;
            };
            let confidence = confidence_from_exactness(true, &found.exactness);
            if confidence == MatchConfidence::Unmatched {
                continue;
            }
            match build_add_metadata_preview(root, &system_id, destination, &item.title, game) {
                Ok((fields, media, warnings)) => {
                    updates.insert(
                        index,
                        AddMetadataPreview {
                            game_name: game.name.clone(),
                            database_id: game.database_id.clone(),
                            platform: game.platform.clone(),
                            confidence,
                            doubtful: confidence.is_doubtful(),
                            fields,
                            media,
                            warnings,
                        },
                    );
                }
                Err(error) => log_add(
                    logger,
                    LogLevel::Warn,
                    "Add metadata preview failed",
                    Some(&format!("item={} error={error}", item.id)),
                ),
            }
        }
    }
    for (index, preview) in updates {
        if let Some(item) = items.get_mut(index) {
            item.metadata = Some(preview);
        }
    }
}

fn blocked_item(
    id: String,
    title: String,
    format: RomFormat,
    kind: ConflictKind,
    error: &str,
) -> AddPlanItem {
    AddPlanItem {
        id: id.clone(),
        primary_source_path: id,
        title,
        format,
        system_id: None,
        suggested_system_id: None,
        classification_reason: String::new(),
        classification_ambiguous: false,
        source_files: Vec::new(),
        primary_destination_path: None,
        destination_paths: Vec::new(),
        renamed_destination_paths: Vec::new(),
        size_bytes: 0,
        sha256: String::new(),
        conflict: Some(AddConflict {
            kind,
            existing_paths: Vec::new(),
            duplicate_of: None,
            message: error.to_string(),
        }),
        default_action: AddItemAction::Skip,
        blocked: true,
        error: Some(error.to_string()),
        warnings: Vec::new(),
        selected_by_default: false,
        metadata: None,
    }
}

fn strip_system_prefix(system_id: &str, dests: &[String]) -> Vec<String> {
    let prefix = format!("{system_id}/");
    dests
        .iter()
        .map(|dest| dest.strip_prefix(&prefix).unwrap_or(dest).to_string())
        .collect()
}

/// Validates the system id and destination paths of an item so that a
/// hand-built [`AddPlan`] cannot cause a panic during execution.
fn validate_item_paths(item: &AddPlanItem) -> Result<()> {
    let Some(system_id) = item.system_id.as_deref() else {
        return Err(CoreError::InvalidData(format!(
            "Item has no target system: {}",
            item.id
        )));
    };
    if !is_safe_system_name(system_id) {
        return Err(CoreError::InvalidData(format!(
            "Invalid system id: {system_id}"
        )));
    }
    if item.source_files.is_empty() {
        return Err(CoreError::InvalidData(format!(
            "Item has no source files: {}",
            item.id
        )));
    }
    if item.source_files.len() != item.destination_paths.len() {
        return Err(CoreError::InvalidData(format!(
            "Source file count does not match destination count for item: {}",
            item.id
        )));
    }
    if item.destination_paths.is_empty() {
        return Err(CoreError::InvalidData(format!(
            "Item has no destination paths: {}",
            item.id
        )));
    }
    let prefix = format!("{system_id}/");
    for dest in &item.destination_paths {
        let relative = match dest.strip_prefix(&prefix) {
            Some(relative) => relative,
            None => {
                return Err(CoreError::InvalidData(format!(
                    "Destination outside system folder: {dest}"
                )));
            }
        };
        if !is_safe_relative_path(relative) {
            return Err(CoreError::InvalidData(format!(
                "Invalid destination path: {dest}"
            )));
        }
    }
    Ok(())
}

/// Rewrites `.cue`/`.gdi`/`.m3u` references from old basenames to their
/// renamed basenames during a `Rename` copy.
fn rewrite_refs(text: &str, format: RomFormat, map: &HashMap<String, String>) -> String {
    let rename = |raw: &str| -> String {
        let normalized = raw.replace('\\', "/");
        let (dir, base) = normalized
            .rsplit_once('/')
            .map(|(d, b)| (Some(d), b))
            .unwrap_or((None, normalized.as_str()));
        if let Some(new_base) = map.get(base) {
            match dir {
                Some(d) => format!("{d}/{new_base}"),
                None => new_base.clone(),
            }
        } else {
            raw.to_string()
        }
    };

    match format {
        RomFormat::CueBin => {
            let mut out = String::new();
            for line in text.lines() {
                let trimmed = line.trim();
                let indent = &line[..line.len() - line.trim_start().len()];
                let rewritten = match trimmed.split_whitespace().next() {
                    Some(first) if first.eq_ignore_ascii_case("FILE") => {
                        let rest = trimmed[first.len()..].trim_start();
                        if let Some(after_quote) = rest.strip_prefix('"') {
                            match after_quote.find('"') {
                                Some(end) => {
                                    let name = &after_quote[..end];
                                    let tail = &after_quote[end..];
                                    format!("{indent}FILE \"{}{tail}", rename(name))
                                }
                                None => line.to_string(),
                            }
                        } else if let Some(token) = rest.split_whitespace().next() {
                            let remaining = &rest[token.len()..];
                            format!("{indent}FILE {}{remaining}", rename(token))
                        } else {
                            line.to_string()
                        }
                    }
                    _ => line.to_string(),
                };
                out.push_str(&rewritten);
                out.push('\n');
            }
            out
        }
        RomFormat::Gdi => {
            let mut out = String::new();
            for (index, line) in text.lines().enumerate() {
                if index == 0 {
                    out.push_str(line);
                    out.push('\n');
                    continue;
                }
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    out.push_str(line);
                    out.push('\n');
                    continue;
                }
                let indent = &line[..line.len() - line.trim_start().len()];
                let rewritten = if let Some(quote_start) = trimmed.find('"') {
                    let after_quote = &trimmed[quote_start + 1..];
                    match after_quote.find('"') {
                        Some(quote_end) => {
                            let name = &after_quote[..quote_end];
                            let tail = &after_quote[quote_end..];
                            format!(
                                "{indent}{}\"{}{tail}",
                                &trimmed[..quote_start],
                                rename(name)
                            )
                        }
                        None => line.to_string(),
                    }
                } else if let Some(name) = trimmed.split_whitespace().nth(4) {
                    let name = name.trim_matches('"');
                    let renamed = rename(name);
                    let parts: Vec<&str> = trimmed.split_whitespace().collect();
                    let mut rebuilt = String::new();
                    for (i, part) in parts.iter().enumerate() {
                        if i == 4 {
                            rebuilt.push_str(&renamed);
                        } else {
                            rebuilt.push_str(part);
                        }
                        rebuilt.push(' ');
                    }
                    format!("{indent}{}", rebuilt.trim_end())
                } else {
                    line.to_string()
                };
                out.push_str(&rewritten);
                out.push('\n');
            }
            out
        }
        RomFormat::M3u => {
            let mut out = String::new();
            for line in text.lines() {
                let trimmed = line.trim();
                if trimmed.is_empty() || trimmed.starts_with('#') {
                    out.push_str(line);
                    out.push('\n');
                    continue;
                }
                let indent = &line[..line.len() - line.trim_start().len()];
                out.push_str(indent);
                out.push_str(&rename(trimmed));
                out.push('\n');
            }
            out
        }
        _ => text.to_string(),
    }
}

fn basename_of(relative_name: &str) -> String {
    relative_name
        .rsplit_once('/')
        .map(|(_, base)| base.to_string())
        .unwrap_or_else(|| relative_name.to_string())
}

enum CopyOutcome {
    Done(u64),
    Cancelled,
    Failed(String),
}

enum ItemOutcome {
    Committed,
    Cancelled,
    Failed(String),
}

struct IncludedItem {
    plan_index: usize,
    action: AddItemAction,
    final_dests: Vec<String>,
    final_rel_names: Vec<String>,
}

struct Executor<'plan, 'lb, 'logger, 'cancel, 'progress> {
    root: PathBuf,
    plan: &'plan AddPlan,
    launchbox: Option<&'lb LaunchBoxClient>,
    logger: Option<&'logger Logger>,
    cancel: Option<&'cancel AtomicBool>,
    progress: Option<&'progress mut dyn FnMut(&AddProgress)>,

    items_added: usize,
    items_renamed: usize,
    items_replaced: usize,
    items_skipped: usize,
    files_copied: usize,
    bytes_copied: u64,
    warnings: Vec<String>,
    created_system_dirs: HashSet<String>,
    committed_metadata: Vec<(usize, String)>,
    metadata_applied: usize,
    metadata_fields_added: usize,
    metadata_media_downloaded: usize,
    metadata_error: Option<String>,
    added_items: Vec<AddAppliedItem>,
    media_files: Vec<AppliedFile>,
    gamelist_states: Vec<AddGamelistState>,
    used_replace: bool,

    item_index: usize,
    item_total: usize,
    file_index: usize,
    file_total: usize,
    bytes_done: u64,
    bytes_total: u64,
    current_file: Option<String>,
    phase: String,
    message: String,
}

impl Executor<'_, '_, '_, '_, '_> {
    fn is_cancelled(&self) -> bool {
        self.cancel
            .map(|flag| flag.load(Ordering::Relaxed))
            .unwrap_or(false)
    }

    fn snapshot(&self) -> AddProgress {
        AddProgress {
            phase: self.phase.clone(),
            item_index: self.item_index,
            item_total: self.item_total,
            file_index: self.file_index,
            file_total: self.file_total,
            bytes_done: self.bytes_done,
            bytes_total: self.bytes_total,
            current_file: self.current_file.clone(),
            message: self.message.clone(),
        }
    }

    fn emit(&mut self) {
        let snapshot = self.snapshot();
        if let Some(callback) = self.progress.as_mut() {
            callback(&snapshot);
        }
    }

    fn copy_file(
        &mut self,
        src: &Path,
        dst: &Path,
        rewrite: Option<(RomFormat, &HashMap<String, String>)>,
        expected_sha: &str,
    ) -> CopyOutcome {
        if let Some(parent) = dst.parent() {
            if let Err(error) = fs::create_dir_all(parent) {
                return CopyOutcome::Failed(format!("Could not create staging directory: {error}"));
            }
        }

        match rewrite {
            Some((format, map)) => {
                let bytes = match fs::read(src) {
                    Ok(bytes) => bytes,
                    Err(error) => return CopyOutcome::Failed(error.to_string()),
                };
                let mut hasher = Sha256::new();
                hasher.update(&bytes);
                let actual = format!("{:x}", hasher.finalize());
                if actual != expected_sha {
                    return CopyOutcome::Failed(format!(
                        "Source file changed since the preview: {}",
                        src.display()
                    ));
                }
                let text = String::from_utf8_lossy(&bytes).into_owned();
                let rewritten = rewrite_refs(&text, format, map);
                if let Err(error) = fs::write(dst, rewritten.as_bytes()) {
                    return CopyOutcome::Failed(error.to_string());
                }
                self.bytes_done += rewritten.len() as u64;
                self.emit();
                if self.is_cancelled() {
                    return CopyOutcome::Cancelled;
                }
                CopyOutcome::Done(rewritten.len() as u64)
            }
            None => {
                let mut input = match File::open(src) {
                    Ok(file) => file,
                    Err(error) => return CopyOutcome::Failed(error.to_string()),
                };
                let mut output = match File::create(dst) {
                    Ok(file) => file,
                    Err(error) => return CopyOutcome::Failed(error.to_string()),
                };
                let mut hasher = Sha256::new();
                let mut buffer = [0u8; COPY_BUFFER_SIZE];
                let mut written: u64 = 0;
                loop {
                    if self.is_cancelled() {
                        return CopyOutcome::Cancelled;
                    }
                    let read = match input.read(&mut buffer) {
                        Ok(read) => read,
                        Err(error) => return CopyOutcome::Failed(error.to_string()),
                    };
                    if read == 0 {
                        break;
                    }
                    hasher.update(&buffer[..read]);
                    if let Err(error) = output.write_all(&buffer[..read]) {
                        return CopyOutcome::Failed(error.to_string());
                    }
                    written += read as u64;
                    self.bytes_done += read as u64;
                    self.emit();
                }
                if let Err(error) = output.sync_all() {
                    return CopyOutcome::Failed(error.to_string());
                }
                let actual = format!("{:x}", hasher.finalize());
                if actual != expected_sha {
                    return CopyOutcome::Failed(format!(
                        "Source file changed since the preview: {}",
                        src.display()
                    ));
                }
                CopyOutcome::Done(written)
            }
        }
    }

    /// Rolls back a partially-committed item: removes any new files already
    /// moved into place, restores backups in reverse order, and deletes the
    /// staging directory. Used by every failure exit after backups may have
    /// been taken.
    fn rollback_commit(
        &self,
        staging_dir: &Path,
        moved: &[PathBuf],
        backups: &[(PathBuf, PathBuf)],
        error: String,
    ) -> ItemOutcome {
        log_add(
            self.logger,
            LogLevel::Error,
            "Add item failed while committing",
            Some(&error),
        );
        let _ = fs::remove_dir_all(staging_dir);
        for moved_path in moved.iter().rev() {
            let _ = fs::remove_file(moved_path);
        }
        for (final_path, backup_path) in backups.iter().rev() {
            let _ = fs::rename(backup_path, final_path);
        }
        ItemOutcome::Failed(error)
    }

    /// Removes any system directories we created that are still empty. Runs on
    /// every terminal path (completed, cancelled, failed).
    fn cleanup_created_dirs(&self) {
        for system_id in &self.created_system_dirs {
            let dir = self.root.join(system_id);
            if fs::read_dir(&dir)
                .map(|mut entries| entries.next().is_none())
                .unwrap_or(false)
            {
                let _ = fs::remove_dir(&dir);
            }
        }
    }

    fn process_item(&mut self, included: &IncludedItem) -> ItemOutcome {
        let item = &self.plan.items[included.plan_index];
        let system_id = item
            .system_id
            .clone()
            .expect("validated item has a system id");
        let system_dir = self.root.join(&system_id);
        if !system_dir.is_dir() {
            if let Err(error) = fs::create_dir_all(&system_dir) {
                return ItemOutcome::Failed(format!(
                    "Could not create system directory {system_id}: {error}"
                ));
            }
            self.created_system_dirs.insert(system_id.clone());
        }

        let staging_dir = system_dir.join(format!(
            "{STAGING_PREFIX}{}-{}-{}",
            self.plan.id,
            included.plan_index,
            unique_suffix()
        ));
        if let Err(error) = fs::create_dir_all(&staging_dir) {
            return ItemOutcome::Failed(format!("Could not create staging directory: {error}"));
        }

        self.item_index += 1;
        self.phase = "copying".to_string();
        self.message = format!(
            "Copying {} ({}/{})",
            item.title, self.item_index, self.item_total
        );
        self.emit();
        log_add(
            self.logger,
            LogLevel::Info,
            "Add item copy started",
            Some(&format!(
                "item={} action={:?} files={}",
                item.id,
                included.action,
                item.source_files.len()
            )),
        );

        // Rename map: old basename -> new basename.
        let mut rename_map: HashMap<String, String> = HashMap::new();
        if included.action == AddItemAction::Rename {
            for (index, file) in item.source_files.iter().enumerate() {
                let old_base = basename_of(&file.relative_name);
                let new_base = basename_of(&included.final_rel_names[index]);
                if old_base != new_base {
                    rename_map.insert(old_base, new_base);
                }
            }
        }

        // Copy every source file into staging.
        let mut item_bytes: u64 = 0;
        for (index, source) in item.source_files.iter().enumerate() {
            let source_path = Path::new(&source.source_path);
            if !source_path.is_file() {
                let _ = fs::remove_dir_all(&staging_dir);
                return ItemOutcome::Failed(format!(
                    "Source file is missing: {}",
                    source.source_path
                ));
            }
            let expected_size = match fs::metadata(source_path) {
                Ok(metadata) => metadata.len(),
                Err(error) => {
                    let _ = fs::remove_dir_all(&staging_dir);
                    return ItemOutcome::Failed(error.to_string());
                }
            };
            if expected_size != source.size_bytes {
                let _ = fs::remove_dir_all(&staging_dir);
                return ItemOutcome::Failed(format!(
                    "Source file changed since the preview: {}",
                    source.source_path
                ));
            }

            self.file_index += 1;
            self.current_file = Some(source.relative_name.clone());
            self.message = format!("{}", source.relative_name);
            self.emit();

            let staged_path = staging_dir.join(&included.final_rel_names[index]);
            let rewrite = if included.action == AddItemAction::Rename {
                let format = format_from_path(&source.source_path);
                if matches!(format, RomFormat::CueBin | RomFormat::Gdi | RomFormat::M3u) {
                    Some((format, &rename_map))
                } else {
                    None
                }
            } else {
                None
            };

            match self.copy_file(source_path, &staged_path, rewrite, &source.sha256) {
                CopyOutcome::Done(bytes) => item_bytes += bytes,
                CopyOutcome::Cancelled => {
                    let _ = fs::remove_dir_all(&staging_dir);
                    log_add(
                        self.logger,
                        LogLevel::Info,
                        "Add item cancelled",
                        Some(&format!("item={}", item.id)),
                    );
                    return ItemOutcome::Cancelled;
                }
                CopyOutcome::Failed(error) => {
                    let _ = fs::remove_dir_all(&staging_dir);
                    log_add(
                        self.logger,
                        LogLevel::Error,
                        "Add item failed while copying",
                        Some(&format!("item={} error={error}", item.id)),
                    );
                    return ItemOutcome::Failed(error);
                }
            }
        }

        // Commit the staged files to their final positions.
        self.phase = "finalizing".to_string();
        self.message = format!("Finalizing {}", item.title);
        self.emit();

        // Pre-commit cancellation check: do not touch backups or final files.
        if self.is_cancelled() {
            let _ = fs::remove_dir_all(&staging_dir);
            log_add(
                self.logger,
                LogLevel::Info,
                "Add item cancelled",
                Some(&format!("item={}", item.id)),
            );
            return ItemOutcome::Cancelled;
        }

        let mut moved: Vec<PathBuf> = Vec::new();
        let mut backups: Vec<(PathBuf, PathBuf)> = Vec::new();

        // Add and Rename never overwrite: re-verify every final destination
        // right before committing (a file may have appeared after planning or
        // after rename recomputation).
        if matches!(included.action, AddItemAction::Add | AddItemAction::Rename) {
            for dest in &included.final_dests {
                if destination_exists(&self.root.join(dest)) {
                    let _ = fs::remove_dir_all(&staging_dir);
                    let error =
                        format!("Destination already exists and cannot be overwritten: {dest}");
                    log_add(
                        self.logger,
                        LogLevel::Error,
                        "Add item failed while committing",
                        Some(&format!("item={} error={error}", item.id)),
                    );
                    return ItemOutcome::Failed(error);
                }
            }
        }

        // For Replace: verify no destination is a directory before moving any
        // backup, then back up existing final files.
        if included.action == AddItemAction::Replace {
            for dest in &included.final_dests {
                if self.root.join(dest).is_dir() {
                    let _ = fs::remove_dir_all(&staging_dir);
                    return ItemOutcome::Failed(format!(
                        "Destination is a directory and cannot be replaced: {dest}"
                    ));
                }
            }
            for dest in &included.final_dests {
                let final_path = self.root.join(dest);
                if final_path.is_file() {
                    let backup_path = final_path.with_file_name(format!(
                        "{BACKUP_PREFIX}{}-{}",
                        unique_suffix(),
                        final_path
                            .file_name()
                            .map(|name| name.to_string_lossy().into_owned())
                            .unwrap_or_default()
                    ));
                    if let Err(error) = fs::rename(&final_path, &backup_path) {
                        return self.rollback_commit(
                            &staging_dir,
                            &moved,
                            &backups,
                            format!("Could not back up existing file: {error}"),
                        );
                    }
                    backups.push((final_path.clone(), backup_path));
                }
            }
        }

        // Move staged files into final positions.
        for (index, dest) in included.final_dests.iter().enumerate() {
            let final_path = self.root.join(dest);
            if matches!(included.action, AddItemAction::Add | AddItemAction::Rename)
                && destination_exists(&final_path)
            {
                return self.rollback_commit(
                    &staging_dir,
                    &moved,
                    &backups,
                    format!("Destination already exists and cannot be overwritten: {dest}"),
                );
            }
            if let Some(parent) = final_path.parent() {
                if let Err(error) = fs::create_dir_all(parent) {
                    return self.rollback_commit(
                        &staging_dir,
                        &moved,
                        &backups,
                        format!("Could not create directory: {error}"),
                    );
                }
            }
            let staged_path = staging_dir.join(&included.final_rel_names[index]);
            if let Err(error) = fs::rename(&staged_path, &final_path) {
                return self.rollback_commit(
                    &staging_dir,
                    &moved,
                    &backups,
                    format!("Could not commit file: {error}"),
                );
            }
            moved.push(final_path);
        }

        // Capture destination hashes for Add undo before dropping staging.
        let mut committed_files: Vec<AppliedFile> = Vec::new();
        if matches!(included.action, AddItemAction::Add | AddItemAction::Rename) {
            for dest in &included.final_dests {
                let final_path = self.root.join(dest);
                let metadata = match fs::metadata(&final_path) {
                    Ok(metadata) => metadata,
                    Err(error) => {
                        return self.rollback_commit(
                            &staging_dir,
                            &moved,
                            &backups,
                            format!("Could not record added file: {error}"),
                        );
                    }
                };
                let sha256 = match sha256_file(&final_path) {
                    Ok(sha256) => sha256,
                    Err(error) => {
                        return self.rollback_commit(
                            &staging_dir,
                            &moved,
                            &backups,
                            format!("Could not record added file: {error}"),
                        );
                    }
                };
                committed_files.push(AppliedFile {
                    path: dest.clone(),
                    size_bytes: metadata.len(),
                    sha256,
                });
            }
        }

        // Success: drop backups and staging.
        for (_, backup_path) in &backups {
            let _ = fs::remove_file(backup_path);
        }
        let _ = fs::remove_dir_all(&staging_dir);

        self.files_copied += item.source_files.len();
        self.bytes_copied += item_bytes;
        match included.action {
            AddItemAction::Add => {
                self.items_added += 1;
                self.added_items.push(AddAppliedItem {
                    id: included.final_dests[0].clone(),
                    system_id: system_id.clone(),
                    title: item.title.clone(),
                    format: item.format,
                    files: committed_files,
                });
            }
            AddItemAction::Rename => {
                self.items_renamed += 1;
                self.added_items.push(AddAppliedItem {
                    id: included.final_dests[0].clone(),
                    system_id: system_id.clone(),
                    title: item.title.clone(),
                    format: item.format,
                    files: committed_files,
                });
            }
            AddItemAction::Replace => {
                self.items_replaced += 1;
                self.used_replace = true;
            }
            AddItemAction::Skip => {}
        }
        log_add(
            self.logger,
            LogLevel::Info,
            "Add item copied",
            Some(&format!(
                "item={} action={:?} files={}",
                item.id,
                included.action,
                item.source_files.len()
            )),
        );
        if item.metadata.is_some()
            && let Some(final_dest) = included.final_dests.first()
        {
            self.committed_metadata
                .push((included.plan_index, final_dest.clone()));
        }
        ItemOutcome::Committed
    }

    fn run(&mut self, included: &[IncludedItem]) -> AddOperationResult {
        let outcome = self.run_items(included);
        self.cleanup_created_dirs();
        outcome
    }

    fn run_items(&mut self, included: &[IncludedItem]) -> AddOperationResult {
        for item in included {
            if self.is_cancelled() {
                self.phase = "done".to_string();
                self.emit();
                return self.finish(AddOperationStatus::Cancelled, None);
            }
            match self.process_item(item) {
                ItemOutcome::Committed => {}
                ItemOutcome::Cancelled => {
                    self.phase = "done".to_string();
                    self.emit();
                    return self.finish(AddOperationStatus::Cancelled, None);
                }
                ItemOutcome::Failed(error) => {
                    self.phase = "done".to_string();
                    self.emit();
                    return self.finish(AddOperationStatus::Failed, Some(error));
                }
            }
        }

        if self.is_cancelled() {
            self.phase = "done".to_string();
            self.emit();
            return self.finish(AddOperationStatus::Cancelled, None);
        }

        let launchbox = self.launchbox;
        if let Some(client) = launchbox
            && !self.committed_metadata.is_empty()
        {
            self.apply_metadata(client);
        }
        if let Some(error) = self.metadata_error.clone() {
            self.phase = "done".to_string();
            self.emit();
            return self.finish(
                AddOperationStatus::Failed,
                Some(format!(
                    "ROMs were added, but metadata could not be applied: {error}"
                )),
            );
        }

        self.phase = "done".to_string();
        self.emit();
        self.finish(AddOperationStatus::Completed, None)
    }

    fn apply_metadata(&mut self, launchbox: &LaunchBoxClient) {
        let mut groups: BTreeMap<String, Vec<(usize, String)>> = BTreeMap::new();
        for (index, destination) in &self.committed_metadata {
            if let Some(system_id) = self.plan.items[*index].system_id.clone() {
                groups
                    .entry(system_id)
                    .or_default()
                    .push((*index, destination.clone()));
            }
        }
        let total = self.committed_metadata.len();
        self.phase = "metadata".to_string();
        self.item_index = self.item_total;
        self.file_index = self.file_total;
        self.bytes_done = self.bytes_total;
        self.current_file = None;
        self.message = format!("Applying metadata for {total} ROMs");
        self.emit();

        let mut first_error: Option<String> = None;
        for (system_id, entries) in groups {
            let roms: Vec<RomEntry> = entries
                .iter()
                .map(|(index, destination)| {
                    let item = &self.plan.items[*index];
                    synthetic_rom_entry(&system_id, destination, &item.title, item)
                })
                .collect();
            let matches = match launchbox.lookup_roms(&system_id, &roms) {
                Ok(matches) => matches,
                Err(error) => {
                    log_add(
                        self.logger,
                        LogLevel::Error,
                        "Add metadata failed",
                        Some(&format!("system={system_id} error={error}")),
                    );
                    if first_error.is_none() {
                        first_error = Some(error.to_string());
                    }
                    continue;
                }
            };
            let mut games: Vec<AddMetadataGame> = Vec::new();
            for (_, destination) in &entries {
                if let Some(found) = matches.get(destination)
                    && let Some(game) = &found.game
                {
                    games.push(AddMetadataGame {
                        rom_id: destination.clone(),
                        media_title: title_from_path(destination),
                        game: game.clone(),
                    });
                }
            }
            if games.is_empty() {
                continue;
            }
            let selected: Vec<String> = games.iter().map(|game| game.rom_id.clone()).collect();
            let metadata_plan = match build_metadata_plan_for_add(
                &self.root,
                &system_id,
                &display_name(&system_id),
                &games,
            ) {
                Ok(plan) => plan,
                Err(error) => {
                    log_add(
                        self.logger,
                        LogLevel::Error,
                        "Add metadata failed",
                        Some(&format!("system={system_id} error={error}")),
                    );
                    if first_error.is_none() {
                        first_error = Some(error.to_string());
                    }
                    continue;
                }
            };
            match apply_metadata_plan(&metadata_plan, &selected, launchbox, self.logger) {
                Ok(result) => {
                    self.metadata_applied += result.applied_rom_ids.len();
                    self.metadata_fields_added += result.fields_added;
                    self.metadata_media_downloaded += result.media_downloaded.len();
                    for relative in &result.media_downloaded {
                        let absolute = self.root.join(&system_id).join(relative);
                        let path = format!("{system_id}/{relative}");
                        match (fs::metadata(&absolute), sha256_file(&absolute)) {
                            (Ok(metadata), Ok(sha256)) => {
                                self.media_files.push(AppliedFile {
                                    path,
                                    size_bytes: metadata.len(),
                                    sha256,
                                });
                            }
                            _ => {
                                self.warnings
                                    .push(format!("Could not record added media for undo: {path}"));
                            }
                        }
                    }
                    self.warnings.extend(result.warnings);
                }
                Err(error) => {
                    log_add(
                        self.logger,
                        LogLevel::Error,
                        "Add metadata failed",
                        Some(&format!("system={system_id} error={error}")),
                    );
                    if first_error.is_none() {
                        first_error = Some(error.to_string());
                    }
                    continue;
                }
            }
        }
        self.metadata_error = first_error;
        if self.metadata_error.is_none() {
            log_add(
                self.logger,
                LogLevel::Info,
                "Add metadata applied",
                Some(&format!(
                    "roms={} fields={} media={}",
                    self.metadata_applied,
                    self.metadata_fields_added,
                    self.metadata_media_downloaded
                )),
            );
        }
    }

    fn capture_gamelist_states(&mut self) {
        let mut systems: Vec<String> = Vec::new();
        for item in &self.added_items {
            if !systems.contains(&item.system_id) {
                systems.push(item.system_id.clone());
            }
        }
        for system_id in systems {
            let gamelist_path = format!("{system_id}/gamelist.xml");
            let hash = GameList::load(&self.root.join(&gamelist_path))
                .map(|gamelist| gamelist.original_hash().to_string())
                .unwrap_or_else(|_| "missing".to_string());
            self.gamelist_states.push(AddGamelistState {
                system_id,
                gamelist_path,
                hash,
            });
        }
    }

    fn finish(&mut self, status: AddOperationStatus, error: Option<String>) -> AddOperationResult {
        self.capture_gamelist_states();
        AddOperationResult {
            status,
            items_added: self.items_added,
            items_renamed: self.items_renamed,
            items_replaced: self.items_replaced,
            items_skipped: self.items_skipped,
            files_copied: self.files_copied,
            bytes_copied: self.bytes_copied,
            warnings: self.warnings.clone(),
            error,
            duration_ms: 0,
            metadata_applied: self.metadata_applied,
            metadata_fields_added: self.metadata_fields_added,
            metadata_media_downloaded: self.metadata_media_downloaded,
            added_items: self.added_items.clone(),
            media_files: self.media_files.clone(),
            gamelist_states: self.gamelist_states.clone(),
            used_replace: self.used_replace,
        }
    }
}

/// Executes a previously built add plan using the given per-item decisions.
///
/// Returns `Ok` with a `Failed` status for runtime copy failures (so already
/// committed items remain reported); only validation problems are errors.
pub fn execute_add_plan(
    plan: &AddPlan,
    decisions: &[AddItemDecision],
    logger: Option<&Logger>,
    cancel: Option<&AtomicBool>,
    progress: Option<&mut dyn FnMut(&AddProgress)>,
) -> Result<AddOperationResult> {
    execute_add_plan_with_metadata(plan, decisions, None, logger, cancel, progress)
}

/// Executes a previously built add plan, copying ROMs and then applying the
/// planned LaunchBox metadata (gamelist fields and media) when a LaunchBox
/// client is provided.
pub fn execute_add_plan_with_metadata(
    plan: &AddPlan,
    decisions: &[AddItemDecision],
    launchbox: Option<&LaunchBoxClient>,
    logger: Option<&Logger>,
    cancel: Option<&AtomicBool>,
    progress: Option<&mut dyn FnMut(&AddProgress)>,
) -> Result<AddOperationResult> {
    let root = PathBuf::from(plan.root.trim());
    if !root.is_dir() {
        return Err(CoreError::InvalidRoot(root.display().to_string()));
    }

    if decisions.is_empty() {
        return Err(CoreError::InvalidData(
            "Select at least one ROM to add.".to_string(),
        ));
    }

    let mut decisions_map: HashMap<String, AddItemAction> = HashMap::new();
    for decision in decisions {
        if decisions_map.contains_key(&decision.item_id) {
            return Err(CoreError::InvalidData(format!(
                "Duplicate decision for item: {}",
                decision.item_id
            )));
        }
        decisions_map.insert(decision.item_id.clone(), decision.action);
    }

    for decision in decisions {
        if !plan.items.iter().any(|item| item.id == decision.item_id) {
            return Err(CoreError::InvalidData(format!(
                "Unknown item in decisions: {}",
                decision.item_id
            )));
        }
    }

    for item in &plan.items {
        let Some(action) = decisions_map.get(&item.id) else {
            continue;
        };
        if item.blocked && *action != AddItemAction::Skip {
            return Err(CoreError::InvalidData(format!(
                "Blocked item cannot be added: {}",
                item.id
            )));
        }
        match action {
            AddItemAction::Add => {
                if item.conflict.is_some() {
                    return Err(CoreError::InvalidData(format!(
                        "Conflicting item cannot be added without resolution: {}",
                        item.id
                    )));
                }
            }
            AddItemAction::Replace => {
                if item.conflict.is_none() {
                    return Err(CoreError::InvalidData(format!(
                        "Non-conflicting item cannot be replaced: {}",
                        item.id
                    )));
                }
            }
            AddItemAction::Rename | AddItemAction::Skip => {}
        }
    }

    // Validate the system id and destination paths of every included item so a
    // hand-built plan cannot panic during execution.
    for item in &plan.items {
        let Some(action) = decisions_map.get(&item.id) else {
            continue;
        };
        if *action == AddItemAction::Skip {
            continue;
        }
        validate_item_paths(item)?;
    }

    // Re-scan the library for the current set of existing paths.
    let inventory = scan_library(&root)?;
    let mut existing_paths: HashSet<String> = HashSet::new();
    for system in &inventory.systems {
        for rom in &system.roms {
            for file in &rom.files {
                existing_paths.insert(file.path.clone());
            }
        }
    }

    let mut items_skipped = 0usize;
    let mut included: Vec<IncludedItem> = Vec::new();
    let mut reserved: HashSet<String> = existing_paths.clone();

    // Pre-reserve Add and Replace destinations (their original paths) so Rename
    // proposals avoid every already-claimed destination in this batch, and
    // reject Add destinations that appeared since the preview.
    for item in &plan.items {
        let Some(action) = decisions_map.get(&item.id) else {
            continue;
        };
        match action {
            AddItemAction::Add => {
                for dest in &item.destination_paths {
                    if destination_exists(&root.join(dest)) {
                        return Err(CoreError::InvalidData(
                            "A destination changed since the preview. Create a new preview."
                                .to_string(),
                        ));
                    }
                    reserved.insert(dest.clone());
                }
            }
            AddItemAction::Replace => {
                reserved.extend(item.destination_paths.iter().cloned());
            }
            AddItemAction::Rename | AddItemAction::Skip => {}
        }
    }

    for (index, item) in plan.items.iter().enumerate() {
        let Some(action) = decisions_map.get(&item.id) else {
            continue;
        };
        let action = *action;
        match action {
            AddItemAction::Skip => {
                items_skipped += 1;
                log_add(
                    logger,
                    LogLevel::Info,
                    "Add item skipped",
                    Some(&format!("item={}", item.id)),
                );
            }
            AddItemAction::Add | AddItemAction::Replace => {
                let rel_names = strip_system_prefix(
                    item.system_id.as_deref().unwrap_or_default(),
                    &item.destination_paths,
                );
                included.push(IncludedItem {
                    plan_index: index,
                    action,
                    final_dests: item.destination_paths.clone(),
                    final_rel_names: rel_names,
                });
            }
            AddItemAction::Rename => {
                let renamed =
                    propose_rename(&item.destination_paths, &existing_paths, &reserved, &root)?;
                for dest in &renamed {
                    reserved.insert(dest.clone());
                }
                let rel_names =
                    strip_system_prefix(item.system_id.as_deref().unwrap_or_default(), &renamed);
                included.push(IncludedItem {
                    plan_index: index,
                    action,
                    final_dests: renamed,
                    final_rel_names: rel_names,
                });
            }
        }
    }

    // Reject any two included items that resolve to the same final destination
    // (e.g. an Add and a Replace targeting the same path).
    let mut final_seen: HashSet<&str> = HashSet::new();
    for item in &included {
        for dest in &item.final_dests {
            if !final_seen.insert(dest.as_str()) {
                return Err(CoreError::InvalidData(format!(
                    "Two selected items target the same destination: {dest}"
                )));
            }
        }
    }

    let required_bytes: u64 = included
        .iter()
        .map(|item| plan.items[item.plan_index].size_bytes)
        .sum();
    let free_bytes = available_space(&root).unwrap_or(0);
    if required_bytes > free_bytes {
        return Err(CoreError::InvalidData(
            "Not enough free space in the library.".to_string(),
        ));
    }

    let file_total: usize = included
        .iter()
        .map(|item| plan.items[item.plan_index].source_files.len())
        .sum();

    let started = Utc::now();
    let (mut add_n, mut rename_n, mut replace_n, mut skip_n) = (0usize, 0usize, 0usize, 0usize);
    for decision in decisions {
        match decision.action {
            AddItemAction::Add => add_n += 1,
            AddItemAction::Rename => rename_n += 1,
            AddItemAction::Replace => replace_n += 1,
            AddItemAction::Skip => skip_n += 1,
        }
    }
    log_add(
        logger,
        LogLevel::Info,
        "Add operation started",
        Some(&format!(
            "items={} bytes={} free={} decisions=add:{add_n},rename:{rename_n},replace:{replace_n},skip:{skip_n}",
            included.len(),
            required_bytes,
            free_bytes
        )),
    );

    let mut executor = Executor {
        root,
        plan,
        launchbox,
        logger,
        cancel,
        progress,
        items_added: 0,
        items_renamed: 0,
        items_replaced: 0,
        items_skipped,
        files_copied: 0,
        bytes_copied: 0,
        warnings: Vec::new(),
        created_system_dirs: HashSet::new(),
        committed_metadata: Vec::new(),
        metadata_applied: 0,
        metadata_fields_added: 0,
        metadata_media_downloaded: 0,
        metadata_error: None,
        added_items: Vec::new(),
        media_files: Vec::new(),
        gamelist_states: Vec::new(),
        used_replace: false,
        item_index: 0,
        item_total: included.len(),
        file_index: 0,
        file_total,
        bytes_done: 0,
        bytes_total: required_bytes,
        current_file: None,
        phase: "preparing".to_string(),
        message: String::new(),
    };
    executor.emit();

    let mut result = executor.run(&included);
    result.duration_ms = (Utc::now() - started).num_milliseconds().max(0) as u64;

    match result.status {
        AddOperationStatus::Completed => log_add(
            logger,
            LogLevel::Info,
            "Add operation finished",
            Some(&format!(
                "added={} renamed={} replaced={} skipped={} files={} bytes={}",
                result.items_added,
                result.items_renamed,
                result.items_replaced,
                result.items_skipped,
                result.files_copied,
                result.bytes_copied
            )),
        ),
        AddOperationStatus::Cancelled => log_add(
            logger,
            LogLevel::Info,
            "Add operation cancelled",
            Some(&format!(
                "added={} renamed={} replaced={} skipped={}",
                result.items_added,
                result.items_renamed,
                result.items_replaced,
                result.items_skipped
            )),
        ),
        AddOperationStatus::Failed => log_add(
            logger,
            LogLevel::Error,
            "Add operation failed",
            Some(&format!(
                "added={} renamed={} replaced={} skipped={} error={}",
                result.items_added,
                result.items_renamed,
                result.items_replaced,
                result.items_skipped,
                result.error.as_deref().unwrap_or("")
            )),
        ),
    }

    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn propose_rename_reports_exhaustion_instead_of_reusing_base() {
        let base = vec!["gba/game.gba".to_string()];
        let mut existing = HashSet::new();
        for n in 1..=10_000 {
            existing.insert(apply_suffix(&base[0], n));
        }
        let claimed: HashSet<String> = HashSet::new();
        let err = propose_rename(&base, &existing, &claimed, Path::new("/nonexistent"))
            .expect_err("exhausted suffixes must not fall back to the base name");
        match err {
            CoreError::InvalidData(message) => {
                assert_eq!(message, "Could not find a free name for game.gba.");
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }
}
