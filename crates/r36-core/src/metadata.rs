//! Metadata confidence scoring, plan building (read-only preview) and the
//! apply transaction with staging, backup and rollback for `gamelist.xml`
//! media and fields.
//!
//! Lookups are served by the local LaunchBox Games Database archive; media is
//! downloaded from the LaunchBox image CDN. Videos are never downloaded
//! (LaunchBox `VideoURL` is an external YouTube link).

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use chrono::{SecondsFormat, Utc};
use serde::{Deserialize, Serialize};

use crate::error::{CoreError, Result};
use crate::gamelist::{
    GameList, KNOWN_FIELDS, MetadataFields, is_media_field, normalize_game_path,
};
use crate::launchbox::{
    IMAGE_BASE_URL, LaunchBoxClient, LaunchBoxGame, LaunchBoxImage, LaunchBoxMatch,
    LookupExactness, resolve_platform,
};
use crate::logs::{LogLevel, Logger};
use crate::model::{RomEntry, RomFormat, SystemInventory};

/// Maximum accepted size for LaunchBox image downloads (32 MiB).
pub const MAX_IMAGE_BYTES: u64 = 32 * 1024 * 1024;

const CATEGORY: &str = "metadata";
const BACKUPS_DIR: &str = ".r36tools";
const PLAN_TTL_MINUTES: i64 = 15;
const STAGING_PREFIX: &str = ".r36tools-metadata-tmp-";
const GAMELIST_TMP_NAME: &str = ".gamelist.xml.tmp";
const IMAGE_DIR: &str = "images";
const VIDEO_DIR: &str = "videos";
const INCOMPLETE_ERROR: &str =
    "Incomplete multi-file ROM cannot be updated. Restore missing files first.";
const NO_MATCH_WARNING: &str = "No LaunchBox match found";
const GAMELIST_CHANGED_ERROR: &str =
    "gamelist.xml changed since the preview. Create a new preview.";

/// Media files already present are never overwritten.
const MEDIA_EXISTS_WARNING: &str = "Media file already exists and was not overwritten";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchConfidence {
    High,
    Medium,
    Low,
    Unmatched,
}

impl MatchConfidence {
    pub fn confidence_label(&self) -> &'static str {
        match self {
            Self::High => "High confidence",
            Self::Medium => "Medium confidence",
            Self::Low => "Low confidence",
            Self::Unmatched => "No match",
        }
    }

    pub fn is_doubtful(&self) -> bool {
        matches!(self, Self::Medium | Self::Low)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreviewAction {
    Add,
    KeepExisting,
    SkipExisting,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldPreview {
    pub field: String,
    pub current: Option<String>,
    pub proposed: Option<String>,
    pub action: PreviewAction,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaPreview {
    pub field: String,
    pub source_type: String,
    pub url: String,
    pub target_relative_path: String,
    pub action: PreviewAction,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MetadataPlanEntry {
    pub rom_id: String,
    pub system_id: String,
    pub primary_path: String,
    pub title: String,
    pub candidate_title: Option<String>,
    pub candidate_id: Option<String>,
    pub confidence: MatchConfidence,
    pub doubtful: bool,
    pub selected_by_default: bool,
    pub fields: Vec<FieldPreview>,
    pub media: Vec<MediaPreview>,
    pub warnings: Vec<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct MetadataPlanSummary {
    pub total: usize,
    pub matched: usize,
    pub doubtful: usize,
    pub unmatched: usize,
    pub errors: usize,
    pub fields_to_add: usize,
    pub fields_preserved: usize,
    pub media_to_download: usize,
    pub media_skipped_existing: usize,
    pub gamelist_action: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MetadataPlan {
    pub id: String,
    pub root: String,
    pub system_id: String,
    pub system_name: String,
    pub gamelist_path: String,
    pub gamelist_exists: bool,
    pub gamelist_hash: String,
    pub entries: Vec<MetadataPlanEntry>,
    pub summary: MetadataPlanSummary,
    pub created_at: String,
    pub expires_at: String,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct MetadataApplyResult {
    pub applied_rom_ids: Vec<String>,
    pub gamelist_path: String,
    pub gamelist_created: bool,
    pub fields_added: usize,
    pub fields_preserved: usize,
    pub media_downloaded: Vec<String>,
    pub media_skipped: Vec<String>,
    pub backup_path: Option<String>,
    pub warnings: Vec<String>,
}

/// Ordered media mapping: gamelist field → candidate LaunchBox image types
/// (priority order), target subdirectory and basename suffix. There is no
/// video mapping: LaunchBox `VideoURL` is external YouTube metadata, not
/// downloadable media.
struct MediaMapping {
    field: &'static str,
    image_types: &'static [&'static str],
    subdir: &'static str,
    suffix: &'static str,
}

const MEDIA_MAPPINGS: &[MediaMapping] = &[
    MediaMapping {
        field: "image",
        image_types: &[
            "Box - Front",
            "Box - Front - Reconstructed",
            "Fanart - Box - Front",
        ],
        subdir: IMAGE_DIR,
        suffix: "-image",
    },
    MediaMapping {
        field: "thumbnail",
        image_types: &["Clear Logo"],
        subdir: IMAGE_DIR,
        suffix: "-thumb",
    },
    MediaMapping {
        field: "marquee",
        image_types: &["Arcade - Marquee"],
        subdir: IMAGE_DIR,
        suffix: "-marquee",
    },
    MediaMapping {
        field: "fanart",
        image_types: &["Fanart - Background"],
        subdir: IMAGE_DIR,
        suffix: "-fanart",
    },
    MediaMapping {
        field: "titleshot",
        image_types: &["Screenshot - Game Title"],
        subdir: IMAGE_DIR,
        suffix: "-titleshot",
    },
    MediaMapping {
        field: "screenshot",
        image_types: &["Screenshot - Gameplay"],
        subdir: IMAGE_DIR,
        suffix: "-screenshot",
    },
];

/// Region preference order used for image selection.
const REGION_PREFERENCE: &[&str] = &["us", "eu", "jp", "wor"];

/// LaunchBox image file name extensions accepted for download targets.
const IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp", "gif", "bmp"];

/// Canonical media field order used to report available preview images.
const CANONICAL_MEDIA_FIELDS: &[&str] = &[
    "image",
    "thumbnail",
    "marquee",
    "video",
    "fanart",
    "titleshot",
    "screenshot",
];

/// Media subdirectories accepted for repair targets of existing media fields,
/// in addition to the canonical [`IMAGE_DIR`] and [`VIDEO_DIR`] targets.
const EXISTING_MEDIA_DIRS: &[&str] = &["downloaded_images", "media", "image", "screenshots"];

/// Warning added when an existing media field points to a missing file and
/// the plan schedules a repair download to the existing path.
const MEDIA_REPAIR_WARNING: &str = "Existing media file is missing and will be downloaded";

fn log(logger: Option<&Logger>, level: LogLevel, message: &str, details: Option<&str>) {
    if let Some(logger) = logger {
        logger.log(level, CATEGORY, message, details);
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

/// Validates a path component list: non-empty, relative, no `.`/`..`/empty
/// components, no backslashes and no NUL bytes.
fn validate_relative_path(path: &str) -> Result<()> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err(CoreError::InvalidData("path must not be empty".to_string()));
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

/// Validates that every canonicalized ancestor of `path` that already exists
/// stays inside `base_canonical`, and returns the deepest existing canonical
/// ancestor with the remaining components appended.
fn ensure_within(base_canonical: &Path, path: &Path) -> Result<PathBuf> {
    let mut current = path.to_path_buf();
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    loop {
        if tail.len() > path.as_os_str().len() {
            return Err(CoreError::InvalidData(format!(
                "path escapes the allowed directory: {}",
                path.display()
            )));
        }
        match current.canonicalize() {
            Ok(canonical) => {
                if !canonical.starts_with(base_canonical) {
                    return Err(CoreError::InvalidData(format!(
                        "path escapes the allowed directory: {}",
                        path.display()
                    )));
                }
                let mut resolved = canonical;
                for component in tail.iter().rev() {
                    resolved.push(component);
                }
                return Ok(resolved);
            }
            Err(_) => {
                let Some((component, remaining)) = pop_component(&current) else {
                    return Err(CoreError::InvalidData(format!(
                        "path escapes the allowed directory: {}",
                        path.display()
                    )));
                };
                tail.push(component);
                current = remaining;
            }
        }
    }
}

fn pop_component(path: &Path) -> Option<(std::ffi::OsString, PathBuf)> {
    let file_name = path.file_name()?;
    let parent = path.parent()?;
    if parent.as_os_str().is_empty() {
        return None;
    }
    Some((file_name.to_os_string(), parent.to_path_buf()))
}

/// Maps a LaunchBox image region label to the internal region code used for
/// the preference order (case-insensitive). `None` for unregioned and
/// unmapped labels.
fn image_region_code(region: &str) -> Option<&'static str> {
    match region.trim().to_ascii_lowercase().as_str() {
        "north america" | "united states" | "us" | "usa" => Some("us"),
        "europe" | "eu" => Some("eu"),
        "japan" | "jp" => Some("jp"),
        "world" | "wor" => Some("wor"),
        _ => None,
    }
}

/// Validates a LaunchBox image file name: a safe single path component (no
/// separators, traversal or control characters) with an image extension.
fn is_safe_image_file_name(file_name: &str) -> bool {
    let trimmed = file_name.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('.')
        || trimmed.contains(['/', '\\', '\0', ':'])
        || trimmed.contains("..")
        || trimmed.chars().any(char::is_control)
    {
        return false;
    }
    match trimmed.rsplit_once('.') {
        Some((stem, extension)) => {
            !stem.is_empty() && IMAGE_EXTENSIONS.contains(&extension.to_ascii_lowercase().as_str())
        }
        None => false,
    }
}

/// LaunchBox image URL for a validated image file name.
fn image_url(file_name: &str) -> String {
    format!("{IMAGE_BASE_URL}{file_name}")
}

/// File extension of a validated LaunchBox image file name, lowercased.
fn media_extension(image: &LaunchBoxImage) -> String {
    image
        .file_name
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase())
        .unwrap_or_else(|| "png".to_string())
}

/// Picks the best LaunchBox image for a mapping honoring the image type
/// priority and the region preference: `us` > `eu` > `jp` > `wor` >
/// unregioned > first candidate. Unsafe file names are rejected. All
/// comparisons are case-insensitive.
fn resolve_image<'a>(game: &'a LaunchBoxGame, image_types: &[&str]) -> Option<&'a LaunchBoxImage> {
    for image_type in image_types {
        let candidates: Vec<&LaunchBoxImage> = game
            .images
            .iter()
            .filter(|image| image.image_type.trim().eq_ignore_ascii_case(image_type))
            .filter(|image| is_safe_image_file_name(&image.file_name))
            .collect();
        if candidates.is_empty() {
            continue;
        }
        for region in REGION_PREFERENCE {
            if let Some(found) = candidates
                .iter()
                .find(|image| image_region_code(&image.region) == Some(*region))
            {
                return Some(found);
            }
        }
        if let Some(unregioned) = candidates
            .iter()
            .find(|image| image.region.trim().is_empty())
        {
            return Some(unregioned);
        }
        return candidates.first().copied();
    }
    None
}

fn normalize_release_date(raw: &str) -> String {
    let text = raw.trim();
    if let Ok(date_time) = chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M:%S") {
        return date_time.format("%Y%m%dT%H%M%S").to_string();
    }
    if let Ok(date) = chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d") {
        return format!("{}T000000", date.format("%Y%m%d"));
    }
    if text.len() == 15
        && text.as_bytes()[8] == b'T'
        && text
            .chars()
            .enumerate()
            .all(|(index, character)| index == 8 || character.is_ascii_digit())
    {
        return text.to_string();
    }
    if text.len() == 8 && text.chars().all(|character| character.is_ascii_digit()) {
        return format!("{text}T000000");
    }
    // Bare LaunchBox release year: normalize to January 1st.
    if text.len() == 4 && text.chars().all(|character| character.is_ascii_digit()) {
        return format!("{text}0101T000000");
    }
    text.to_string()
}

fn proposed_text_fields(game: &LaunchBoxGame) -> MetadataFields {
    let mut fields = MetadataFields::default();
    let title = game.name.trim();
    if !title.is_empty() {
        fields.set("name", title.to_string());
    }
    if let Some(desc) = game
        .overview
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        fields.set("desc", desc.to_string());
    }
    if let Some(developer) = game
        .developer
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        fields.set("developer", developer.to_string());
    }
    if let Some(publisher) = game
        .publisher
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        fields.set("publisher", publisher.to_string());
    }
    if let Some(genre) = game
        .genres
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        fields.set("genre", genre.to_string());
    }
    if let Some(players) = game
        .max_players
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        fields.set("players", players.to_string());
    }
    let release = game
        .release_date
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .or_else(|| {
            game.release_year
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
        });
    if let Some(release) = release {
        fields.set("releasedate", normalize_release_date(release));
    }
    if let Some(rating) = game.community_rating {
        fields.set("rating", format!("{:.2}", (rating / 5.0).clamp(0.0, 1.0)));
    }
    fields
}

/// Maps a LaunchBox lookup result to the plan confidence: `Exact` and
/// `Normalized` matches without ambiguity are High, ambiguous matches are
/// Medium, fuzzy scores of at least 0.6 are Medium and any other score is
/// Low. No match at all is Unmatched.
pub fn confidence_from_exactness(matched: bool, exactness: &LookupExactness) -> MatchConfidence {
    if !matched {
        return MatchConfidence::Unmatched;
    }
    match exactness {
        LookupExactness::Exact | LookupExactness::Normalized => MatchConfidence::High,
        LookupExactness::Ambiguous => MatchConfidence::Medium,
        LookupExactness::Fuzzy(score) => {
            if *score >= 0.6 {
                MatchConfidence::Medium
            } else {
                MatchConfidence::Low
            }
        }
    }
}

/// Builds the read-only metadata plan for the selected ROMs of a system.
///
/// The library is never modified: lookups only read the local LaunchBox
/// archive outside the library, and previews compare against the current
/// `gamelist.xml` and the media files on disk.
///
/// Incomplete ROMs and unsupported systems are reported per entry without a
/// lookup; the remaining ROMs are resolved in one archive pass. When the
/// archive is missing the lookup fails with `DatabaseMissing`, surfaced as
/// `InvalidData` with the friendly LaunchBox message.
pub fn build_metadata_plan(
    root: &Path,
    system: &SystemInventory,
    rom_ids: &[String],
    client: &LaunchBoxClient,
    logger: Option<&Logger>,
) -> Result<MetadataPlan> {
    if !root.is_dir() {
        return Err(CoreError::InvalidRoot(root.display().to_string()));
    }
    validate_relative_path(&system.system_id)?;
    let root_canonical = root.canonicalize()?;
    let system_dir = root.join(&system.system_id);
    if !system_dir.is_dir() {
        return Err(CoreError::InvalidData(format!(
            "System folder not found: {}",
            system.system_id
        )));
    }
    let system_dir_canonical = system_dir.canonicalize()?;
    if !system_dir_canonical.starts_with(&root_canonical) {
        return Err(CoreError::InvalidData(
            "System folder escapes the library root".to_string(),
        ));
    }

    let deduped_ids = dedupe_preserve_order(rom_ids);
    if deduped_ids.is_empty() {
        return Err(CoreError::InvalidData(
            "No ROMs selected for the metadata plan".to_string(),
        ));
    }
    let mut roms = Vec::with_capacity(deduped_ids.len());
    for rom_id in &deduped_ids {
        let rom = system
            .roms
            .iter()
            .find(|rom| &rom.id == rom_id)
            .ok_or_else(|| CoreError::InvalidData(format!("ROM not found: {rom_id}")))?;
        roms.push(rom.clone());
    }

    let gamelist_path = system_dir.join("gamelist.xml");
    let gamelist = GameList::load(&gamelist_path)?;

    log(
        logger,
        LogLevel::Info,
        "Metadata plan started",
        Some(&format!("system={} roms={}", system.system_id, roms.len())),
    );

    let matches: HashMap<String, LaunchBoxMatch> = {
        let eligible: Vec<RomEntry> = roms
            .iter()
            .filter(|rom| !rom.incomplete && resolve_platform(&rom.system_id).is_some())
            .cloned()
            .collect();
        if eligible.is_empty() {
            HashMap::new()
        } else {
            match client.lookup_roms(&system.system_id, &eligible) {
                Ok(matches) => matches,
                Err(error) => {
                    log(
                        logger,
                        LogLevel::Error,
                        "Metadata plan lookup failed",
                        Some(&error.to_string()),
                    );
                    return Err(CoreError::InvalidData(error.to_string()));
                }
            }
        }
    };

    let mut entries = Vec::with_capacity(roms.len());
    for rom in &roms {
        let entry = build_plan_entry(
            &system_dir_canonical,
            &system.system_id,
            &gamelist,
            rom,
            &matches,
            logger,
        );
        entries.push(entry);
    }

    let summary = summarize(&entries, gamelist.exists());
    log(
        logger,
        LogLevel::Info,
        "Metadata plan completed",
        Some(&format!(
            "system={} total={} matched={} doubtful={} unmatched={} errors={} fields_to_add={} fields_preserved={} media_to_download={} media_skipped={}",
            system.system_id,
            summary.total,
            summary.matched,
            summary.doubtful,
            summary.unmatched,
            summary.errors,
            summary.fields_to_add,
            summary.fields_preserved,
            summary.media_to_download,
            summary.media_skipped_existing
        )),
    );

    let now = Utc::now();
    Ok(MetadataPlan {
        id: String::new(),
        root: root.to_string_lossy().into_owned(),
        system_id: system.system_id.clone(),
        system_name: system.name.clone(),
        gamelist_path: gamelist_path.to_string_lossy().into_owned(),
        gamelist_exists: gamelist.exists(),
        gamelist_hash: gamelist.original_hash().to_string(),
        entries,
        summary,
        created_at: now.to_rfc3339_opts(SecondsFormat::Secs, true),
        expires_at: (now + chrono::Duration::minutes(PLAN_TTL_MINUTES))
            .to_rfc3339_opts(SecondsFormat::Secs, true),
        warnings: Vec::new(),
    })
}

/// A ROM awaiting copy into the library, paired with its resolved LaunchBox
/// metadata. Used to plan gamelist fields and media before the destination
/// files exist.
#[derive(Debug, Clone, PartialEq)]
pub struct AddMetadataGame {
    /// Full library-relative destination, e.g. `"gba/game.gba"`.
    pub rom_id: String,
    /// Title used for media basenames (the final filename stem).
    pub media_title: String,
    pub game: LaunchBoxGame,
}

/// Validates the system id and resolves the canonical system directory path
/// for add-metadata planning. Unlike `build_metadata_plan`, the system folder
/// does not need to exist yet: when it is absent, the canonical root joined
/// with the validated system id is used for existence checks.
fn add_system_dir_for_planning(root: &Path, system_id: &str) -> Result<PathBuf> {
    validate_relative_path(system_id)?;
    if !root.is_dir() {
        return Err(CoreError::InvalidRoot(root.display().to_string()));
    }
    let root_canonical = root.canonicalize()?;
    let system_dir = root.join(system_id);
    match fs::symlink_metadata(&system_dir) {
        Ok(_) => {
            let canonical = system_dir.canonicalize().map_err(|_| {
                CoreError::InvalidData(format!("System folder not found: {system_id}"))
            })?;
            if !canonical.starts_with(&root_canonical) {
                return Err(CoreError::InvalidData(
                    "System folder escapes the library root".to_string(),
                ));
            }
            Ok(canonical)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Ok(root_canonical.join(system_id))
        }
        Err(error) => Err(error.into()),
    }
}

fn add_rom_entry(system_id: &str, rom_id: &str, media_title: &str) -> RomEntry {
    RomEntry {
        id: rom_id.to_string(),
        system_id: system_id.to_string(),
        primary_path: rom_id.to_string(),
        title: media_title.to_string(),
        files: Vec::new(),
        format: RomFormat::SingleFile,
        size_bytes: 0,
        incomplete: false,
        missing_files: Vec::new(),
    }
}

/// Previews the gamelist fields and media for a ROM that is about to be added
/// to the library. Works before the system folder or ROM file exists, while
/// preserving existing gamelist entries and media exactly like
/// `build_metadata_plan`.
pub fn build_add_metadata_preview(
    root: &Path,
    system_id: &str,
    rom_id: &str,
    media_title: &str,
    game: &LaunchBoxGame,
) -> Result<(Vec<FieldPreview>, Vec<MediaPreview>, Vec<String>)> {
    validate_relative_path(system_id)?;
    rom_relative_to_system(system_id, rom_id)?;
    let system_dir = add_system_dir_for_planning(root, system_id)?;
    let gamelist_path = root.join(system_id).join("gamelist.xml");
    let gamelist = GameList::load(&gamelist_path)?;
    let rom = add_rom_entry(system_id, rom_id, media_title);
    Ok(build_previews(
        &system_dir,
        system_id,
        &gamelist,
        &rom,
        game,
    ))
}

/// Builds a metadata plan for ROMs being added to the library. The resulting
/// plan uses the same hash validation and apply path as `build_metadata_plan`
/// and can be applied once the ROM files have been copied into place.
pub fn build_metadata_plan_for_add(
    root: &Path,
    system_id: &str,
    system_name: &str,
    items: &[AddMetadataGame],
) -> Result<MetadataPlan> {
    validate_relative_path(system_id)?;
    if !root.is_dir() {
        return Err(CoreError::InvalidRoot(root.display().to_string()));
    }
    if items.is_empty() {
        return Err(CoreError::InvalidData(
            "No ROMs selected for the metadata plan".to_string(),
        ));
    }
    let system_dir = add_system_dir_for_planning(root, system_id)?;
    let gamelist_path = root.join(system_id).join("gamelist.xml");
    let gamelist = GameList::load(&gamelist_path)?;
    let mut seen = HashSet::new();
    let mut entries = Vec::with_capacity(items.len());
    for item in items {
        rom_relative_to_system(system_id, &item.rom_id)?;
        if !seen.insert(item.rom_id.clone()) {
            continue;
        }
        let rom = add_rom_entry(system_id, &item.rom_id, &item.media_title);
        let (fields, media, warnings) =
            build_previews(&system_dir, system_id, &gamelist, &rom, &item.game);
        entries.push(MetadataPlanEntry {
            rom_id: item.rom_id.clone(),
            system_id: system_id.to_string(),
            primary_path: item.rom_id.clone(),
            title: item.media_title.clone(),
            candidate_title: Some(item.game.name.clone()),
            candidate_id: Some(item.game.database_id.clone()),
            confidence: MatchConfidence::High,
            doubtful: false,
            selected_by_default: true,
            fields,
            media,
            warnings,
            error: None,
        });
    }
    let gamelist_exists = gamelist.exists();
    let summary = summarize(&entries, gamelist_exists);
    let now = Utc::now();
    Ok(MetadataPlan {
        id: String::new(),
        root: root.to_string_lossy().into_owned(),
        system_id: system_id.to_string(),
        system_name: system_name.to_string(),
        gamelist_path: gamelist_path.to_string_lossy().into_owned(),
        gamelist_exists,
        gamelist_hash: gamelist.original_hash().to_string(),
        entries,
        summary,
        created_at: now.to_rfc3339_opts(SecondsFormat::Secs, true),
        expires_at: (now + chrono::Duration::minutes(PLAN_TTL_MINUTES))
            .to_rfc3339_opts(SecondsFormat::Secs, true),
        warnings: Vec::new(),
    })
}

fn build_plan_entry(
    system_dir_canonical: &Path,
    system_id: &str,
    gamelist: &GameList,
    rom: &RomEntry,
    matches: &HashMap<String, LaunchBoxMatch>,
    logger: Option<&Logger>,
) -> MetadataPlanEntry {
    let mut entry = MetadataPlanEntry {
        rom_id: rom.id.clone(),
        system_id: rom.system_id.clone(),
        primary_path: rom.primary_path.clone(),
        title: rom.title.clone(),
        candidate_title: None,
        candidate_id: None,
        confidence: MatchConfidence::Unmatched,
        doubtful: false,
        selected_by_default: false,
        fields: Vec::new(),
        media: Vec::new(),
        warnings: Vec::new(),
        error: None,
    };

    if rom.incomplete {
        entry.error = Some(INCOMPLETE_ERROR.to_string());
        log(
            logger,
            LogLevel::Warn,
            "Metadata skipped for incomplete ROM",
            Some(&format!("rom={}", rom.primary_path)),
        );
        return entry;
    }

    if resolve_platform(&rom.system_id).is_none() {
        entry.error = Some(format!(
            "System is not supported by LaunchBox: {}",
            rom.system_id
        ));
        log(
            logger,
            LogLevel::Warn,
            "Metadata skipped for unsupported system",
            Some(&format!(
                "rom={} system={}",
                rom.primary_path, rom.system_id
            )),
        );
        return entry;
    }

    let Some(launchbox_match) = matches.get(&rom.id) else {
        entry.warnings.push(NO_MATCH_WARNING.to_string());
        return entry;
    };

    let Some(game) = launchbox_match.game.as_ref() else {
        entry.warnings.push(NO_MATCH_WARNING.to_string());
        log(
            logger,
            LogLevel::Info,
            "No LaunchBox match",
            Some(&format!("rom={}", rom.primary_path)),
        );
        return entry;
    };

    let confidence = confidence_from_exactness(true, &launchbox_match.exactness);
    entry.candidate_title = Some(game.name.clone());
    entry.candidate_id = Some(game.database_id.clone());
    entry.confidence = confidence;
    entry.doubtful = confidence.is_doubtful();
    entry.selected_by_default = confidence == MatchConfidence::High;
    let (fields, media, warnings) =
        build_previews(system_dir_canonical, system_id, gamelist, rom, game);
    entry.fields = fields;
    entry.media = media;
    entry.warnings.extend(warnings);
    log(
        logger,
        LogLevel::Debug,
        "Metadata lookup result",
        Some(&format!(
            "rom={} confidence={}",
            rom.primary_path,
            confidence.confidence_label()
        )),
    );
    entry
}

fn build_previews(
    system_dir_canonical: &Path,
    system_id: &str,
    gamelist: &GameList,
    rom: &RomEntry,
    game: &LaunchBoxGame,
) -> (Vec<FieldPreview>, Vec<MediaPreview>, Vec<String>) {
    let mut fields = Vec::new();
    let mut media = Vec::new();
    let mut warnings = Vec::new();
    let game_path = metadata_game_path(system_id, &rom.id).unwrap_or_default();
    let existing = gamelist.get_game_fields(&game_path).unwrap_or_default();
    let proposed = proposed_text_fields(game);
    let basename = sanitize_media_basename(&rom.title);

    for field in KNOWN_FIELDS {
        let existing_value = existing.get(field).map(str::to_string);
        if !is_media_field(field) {
            let Some(value) = proposed.get(field) else {
                continue;
            };
            fields.push(match existing_value {
                Some(current) => FieldPreview {
                    field: (*field).to_string(),
                    current: Some(current),
                    proposed: Some(value.to_string()),
                    action: PreviewAction::KeepExisting,
                },
                None => FieldPreview {
                    field: (*field).to_string(),
                    current: None,
                    proposed: Some(value.to_string()),
                    action: PreviewAction::Add,
                },
            });
            continue;
        }

        let Some(mapping) = MEDIA_MAPPINGS.iter().find(|m| m.field == *field) else {
            continue;
        };
        let Some(found) = resolve_image(game, mapping.image_types) else {
            continue;
        };
        let extension = media_extension(found);
        let target_relative_path = format!(
            "{}/{}{}.{}",
            mapping.subdir, basename, mapping.suffix, extension
        );
        let gamelist_value = format!("./{target_relative_path}");
        let target_path = system_dir_canonical.join(&target_relative_path);
        let target_exists = target_path.is_file();

        if let Some(current) = existing_value.as_deref() {
            fields.push(FieldPreview {
                field: (*field).to_string(),
                current: Some(current.to_string()),
                proposed: Some(gamelist_value),
                action: PreviewAction::KeepExisting,
            });
            // Repair: an existing field whose referenced file is missing is
            // preserved in the gamelist, but the LaunchBox image is
            // downloaded to the existing (normalized) path so the preview
            // stops falling back to the placeholder.
            match repair_target_for_existing_media(system_dir_canonical, current) {
                Ok(Some(target_relative_path)) => {
                    warnings.push(format!("{MEDIA_REPAIR_WARNING}: {target_relative_path}"));
                    media.push(MediaPreview {
                        field: (*field).to_string(),
                        source_type: found.image_type.clone(),
                        url: image_url(&found.file_name),
                        target_relative_path,
                        action: PreviewAction::Add,
                    });
                }
                Ok(None) => {}
                Err(warning) => warnings.push(warning),
            }
        } else if target_exists {
            media.push(MediaPreview {
                field: (*field).to_string(),
                source_type: found.image_type.clone(),
                url: image_url(&found.file_name),
                target_relative_path: target_relative_path.clone(),
                action: PreviewAction::SkipExisting,
            });
            warnings.push(format!("{MEDIA_EXISTS_WARNING}: {target_relative_path}"));
        } else {
            fields.push(FieldPreview {
                field: (*field).to_string(),
                current: None,
                proposed: Some(gamelist_value),
                action: PreviewAction::Add,
            });
            media.push(MediaPreview {
                field: (*field).to_string(),
                source_type: found.image_type.clone(),
                url: image_url(&found.file_name),
                target_relative_path,
                action: PreviewAction::Add,
            });
        }
    }

    (fields, media, warnings)
}

/// Repair decision for an existing media field whose referenced file is
/// missing: `Ok(Some(target))` when the normalized existing path is a safe
/// media target that the apply step may download to, `Ok(None)` when the file
/// actually exists (or the value is empty) so nothing must be repaired, and
/// `Err(warning)` when the value is unsafe or unsupported and only the field
/// value is preserved without any download.
fn repair_target_for_existing_media(
    system_dir_canonical: &Path,
    current: &str,
) -> std::result::Result<Option<String>, String> {
    let raw = current.trim();
    if raw.is_empty() {
        return Ok(None);
    }
    // Treat the gamelist value as untrusted: reject absolute paths,
    // backslashes and `..` traversal before normalization (which would
    // otherwise silently drop the escape attempt).
    if raw.starts_with('/')
        || raw.contains('\\')
        || raw.contains('\0')
        || raw.split('/').any(|component| component == "..")
    {
        return Err(format!(
            "Existing media path is unsafe and was not repaired: {raw}"
        ));
    }
    let normalized = normalize_game_path(raw);
    if normalized.is_empty() {
        return Err(format!(
            "Existing media path is unsafe and was not repaired: {raw}"
        ));
    }
    if system_dir_canonical.join(&normalized).is_file() {
        return Ok(None);
    }
    let Some((_, extension)) = normalized.rsplit_once('.') else {
        return Err(format!(
            "Existing media path has no image extension and was not repaired: {raw}"
        ));
    };
    if !is_preview_image_extension(extension) {
        return Err(format!(
            "Existing media path is not an image and was not repaired: {raw}"
        ));
    }
    if validate_media_target(&normalized).is_err() {
        return Err(format!(
            "Existing media path is outside the supported media folders and was not repaired: {raw}"
        ));
    }
    Ok(Some(normalized))
}

fn summarize(entries: &[MetadataPlanEntry], gamelist_exists: bool) -> MetadataPlanSummary {
    let mut summary = MetadataPlanSummary {
        total: entries.len(),
        ..MetadataPlanSummary::default()
    };
    for entry in entries {
        if entry.error.is_some() {
            summary.errors += 1;
        }
        match entry.confidence {
            MatchConfidence::Unmatched => summary.unmatched += 1,
            _ => summary.matched += 1,
        }
        if entry.doubtful {
            summary.doubtful += 1;
        }
        for preview in &entry.fields {
            match preview.action {
                PreviewAction::Add => summary.fields_to_add += 1,
                PreviewAction::KeepExisting => summary.fields_preserved += 1,
                PreviewAction::SkipExisting => {}
            }
        }
        for preview in &entry.media {
            match preview.action {
                PreviewAction::Add => summary.media_to_download += 1,
                PreviewAction::SkipExisting => summary.media_skipped_existing += 1,
                PreviewAction::KeepExisting => {}
            }
        }
    }
    summary.gamelist_action = if !gamelist_exists {
        "Create".to_string()
    } else if summary.fields_to_add > 0 || summary.media_to_download > 0 {
        "Update".to_string()
    } else {
        "Unchanged".to_string()
    };
    summary
}

fn dedupe_preserve_order(ids: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for id in ids {
        if seen.insert(id.clone()) {
            out.push(id.clone());
        }
    }
    out
}

/// Validates the system/rom identifiers and returns the `gamelist.xml` game
/// path (`./relative/path`) used to match `<game>` entries. `rom_id` may be
/// either library-relative (with the `{system_id}/` prefix, as produced by the
/// scanner) or system-relative; both resolve to the same game path.
pub fn metadata_game_path(system_id: &str, rom_id: &str) -> Result<String> {
    let relative = rom_relative_to_system(system_id, rom_id)?;
    Ok(format!("./{relative}"))
}

/// Resolves a ROM identifier/path to its location relative to the system
/// directory: validates the raw input (rejecting traversal, backslashes and
/// absolute paths), strips one optional leading `{system_id}/` prefix
/// (scanner ids are library-root-relative) and normalizes `./` and duplicate
/// slashes without escaping.
fn rom_relative_to_system(system_id: &str, rom_id: &str) -> Result<String> {
    validate_relative_path(system_id)?;
    let trimmed = rom_id.trim();
    if trimmed.is_empty() {
        return Err(CoreError::InvalidData("path must not be empty".to_string()));
    }
    if trimmed.contains('\\') || trimmed.contains('\0') || trimmed.starts_with('/') {
        return Err(CoreError::InvalidData(format!(
            "path must be relative and free of backslashes: {trimmed}"
        )));
    }
    // Reject explicit parent traversal before normalization, which would
    // otherwise silently drop the escape attempt.
    if trimmed.split('/').any(|component| component == "..") {
        return Err(CoreError::InvalidData(format!(
            "path contains an unsafe component: {trimmed}"
        )));
    }
    let prefix = format!("{system_id}/");
    let relative = trimmed.strip_prefix(&prefix).unwrap_or(trimmed);
    let normalized = normalize_game_path(relative);
    if normalized.is_empty() {
        return Err(CoreError::InvalidData(
            "ROM path resolves to an empty value".to_string(),
        ));
    }
    validate_relative_path(&normalized)?;
    Ok(normalized)
}

/// Reads the stored metadata fields of a ROM from the system `gamelist.xml`.
/// A missing gamelist yields `Ok(None)`.
pub fn read_rom_metadata(
    root: &Path,
    system_id: &str,
    rom_id: &str,
) -> Result<Option<MetadataFields>> {
    let game_path = metadata_game_path(system_id, rom_id)?;
    let gamelist_path = root.join(system_id).join("gamelist.xml");
    let gamelist = GameList::load(&gamelist_path)?;
    if !gamelist.exists() {
        return Ok(None);
    }
    Ok(gamelist.get_game_fields(&game_path))
}

/// A media image read from disk for UI preview: MIME type and raw bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RomImage {
    pub mime_type: String,
    pub bytes: Vec<u8>,
}

/// Maximum size accepted for a preview image read (16 MiB). Larger files are
/// reported as `Ok(None)` — never as an error — so the UI can show its
/// placeholder instead of surfacing a failure for an unusually big asset.
pub const MAX_PREVIEW_IMAGE_BYTES: u64 = 16 * 1024 * 1024;

/// File extensions accepted for preview images (lowercase) and their MIME
/// types.
const PREVIEW_IMAGE_MIME_TYPES: &[(&str, &str)] = &[
    ("png", "image/png"),
    ("jpg", "image/jpeg"),
    ("jpeg", "image/jpeg"),
    ("webp", "image/webp"),
    ("gif", "image/gif"),
    ("bmp", "image/bmp"),
];

/// Reads a media image of a ROM from disk, securely, so the UI can render it
/// as a data URL without giving the frontend any filesystem access.
///
/// The `field` must be a media field (`image`, `thumbnail`, `marquee`,
/// `video`, `fanart`, `titleshot` or `screenshot`); anything else is rejected
/// with `CoreError::InvalidData`. The value of the field in the system
/// `gamelist.xml` is treated as untrusted input: it must resolve to a regular
/// image file inside the canonical system directory — absolute paths,
/// backslashes and `..` traversal never resolve, and a value pointing outside
/// the system directory (e.g. through a symlink) is an error. A missing
/// gamelist, a missing field value, a missing file, an oversized file (over
/// [`MAX_PREVIEW_IMAGE_BYTES`]) or a non-image extension all yield `Ok(None)`
/// so the UI can fall back to its placeholder.
///
/// The MIME type is sniffed from the actual file signature (PNG/JPEG/GIF/
/// BMP/WebP) and falls back to the extension mapping, so a legacy path like
/// `cover.png` holding JPEG bytes still renders as `image/jpeg`.
pub fn read_rom_image(
    root: &Path,
    system_id: &str,
    rom_id: &str,
    field: &str,
) -> Result<Option<RomImage>> {
    if !is_media_field(field) {
        return Err(CoreError::InvalidData(format!(
            "Field is not a media field: {field}"
        )));
    }
    let game_path = metadata_game_path(system_id, rom_id)?;
    let system_dir = root.join(system_id);
    let gamelist = GameList::load(&system_dir.join("gamelist.xml"))?;
    if !gamelist.exists() {
        return Ok(None);
    }
    let Some(fields) = gamelist.get_game_fields(&game_path) else {
        return Ok(None);
    };
    let Some(value) = fields.get(field) else {
        return Ok(None);
    };

    let Some(resolved) = resolve_preview_image_file(&system_dir, system_id, value)? else {
        return Ok(None);
    };
    let bytes = fs::read(&resolved.path)?;
    let mime_type = sniff_image_mime(&bytes).unwrap_or(resolved.extension_mime);
    Ok(Some(RomImage {
        mime_type: mime_type.to_string(),
        bytes,
    }))
}

/// Lists the media fields of a ROM whose gamelist value resolves to an
/// existing, readable preview image, in canonical media field order
/// (`image`, `thumbnail`, `marquee`, `video`, `fanart`, `titleshot`,
/// `screenshot`). Fields without a value, with a missing or oversized file,
/// with a non-image extension or an unsafe path are omitted: the UI must only
/// request images that `read_rom_image` can actually serve. A missing
/// gamelist or system folder yields an empty list; only invalid system/rom
/// identifiers are errors, mirroring `metadata_game_path`.
pub fn available_rom_image_fields(
    root: &Path,
    system_id: &str,
    rom_id: &str,
) -> Result<Vec<String>> {
    let game_path = metadata_game_path(system_id, rom_id)?;
    let system_dir = root.join(system_id);
    let gamelist = GameList::load(&system_dir.join("gamelist.xml"))?;
    if !gamelist.exists() {
        return Ok(Vec::new());
    }
    let Some(fields) = gamelist.get_game_fields(&game_path) else {
        return Ok(Vec::new());
    };
    let mut available = Vec::new();
    for field in CANONICAL_MEDIA_FIELDS {
        let Some(value) = fields.get(field) else {
            continue;
        };
        if resolve_preview_image_file(&system_dir, system_id, value)
            .ok()
            .flatten()
            .is_some()
        {
            available.push((*field).to_string());
        }
    }
    Ok(available)
}

/// An existing preview image resolved from an untrusted gamelist value: the
/// canonical file path and the MIME type derived from its (already validated)
/// extension.
struct PreviewImageFile {
    path: PathBuf,
    extension_mime: &'static str,
}

/// Resolves an untrusted gamelist media value to the canonical path of an
/// existing regular image file inside the canonical system directory, within
/// [`MAX_PREVIEW_IMAGE_BYTES`].
///
/// `Ok(None)` reports "no usable image" for unsafe values (absolute paths,
/// backslashes, NUL bytes, `..` traversal), empty values, missing files,
/// oversized files and non-image extensions — untrusted gamelist content must
/// never break the caller. `Err` is returned only when the resolved file
/// escapes the system directory (e.g. through a symlink).
fn resolve_preview_image_file(
    system_dir: &Path,
    system_dir_label: &str,
    value: &str,
) -> Result<Option<PreviewImageFile>> {
    let raw = value.trim();
    if raw.is_empty()
        || raw.starts_with('/')
        || raw.contains('\\')
        || raw.contains('\0')
        || raw.split('/').any(|component| component == "..")
    {
        return Ok(None);
    }
    let normalized = normalize_game_path(raw);
    if normalized.is_empty() {
        return Ok(None);
    }

    let Some((_, extension)) = normalized.rsplit_once('.') else {
        return Ok(None);
    };
    let Some(extension_mime) = extension_mime_type(extension) else {
        return Ok(None);
    };

    // Verify the file lives inside the canonical system directory: a symlink
    // pointing outside (or any path escape) is rejected.
    let system_dir_canonical = system_dir.canonicalize().map_err(|_| {
        CoreError::InvalidData(format!("System folder not found: {system_dir_label}"))
    })?;
    let path = system_dir.join(&normalized);
    let canonical = match path.canonicalize() {
        Ok(canonical) => canonical,
        Err(_) => return Ok(None),
    };
    if !canonical.starts_with(&system_dir_canonical) {
        return Err(CoreError::InvalidData(format!(
            "Media path escapes the system folder: {value}"
        )));
    }
    let metadata = match fs::metadata(&canonical) {
        Ok(metadata) if metadata.is_file() => metadata,
        _ => return Ok(None),
    };
    if metadata.len() > MAX_PREVIEW_IMAGE_BYTES {
        return Ok(None);
    }

    Ok(Some(PreviewImageFile {
        path: canonical,
        extension_mime,
    }))
}

/// MIME type for a validated lowercase image extension.
fn extension_mime_type(extension: &str) -> Option<&'static str> {
    PREVIEW_IMAGE_MIME_TYPES
        .iter()
        .find(|(ext, _)| extension.eq_ignore_ascii_case(ext))
        .map(|(_, mime_type)| *mime_type)
}

/// Whether an extension is an accepted preview image extension.
fn is_preview_image_extension(extension: &str) -> bool {
    extension_mime_type(extension).is_some()
}

/// Sniffs the MIME type of an image from its byte signature (PNG/JPEG/GIF/
/// BMP/WebP). `None` when no known signature matches.
fn sniff_image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else if bytes.starts_with(b"BM") {
        Some("image/bmp")
    } else {
        None
    }
}

struct MediaJob {
    field: String,
    rom_title: String,
    url: String,
    target_relative_path: String,
}

/// Applies the selected entries of a previously built plan:
///
/// 1. validates the plan (hash, paths, containment, selected entries),
/// 2. stages every media download in a hidden temp dir inside the system
///    folder,
/// 3. backs up the current `gamelist.xml` under `<root>/.r36tools/backups/`,
/// 4. commits: renames staged media, then renames the new gamelist over the
///    old one.
///
/// Any failure removes staged/new files and leaves the original gamelist
/// untouched. Existing fields and media are never overwritten.
pub fn apply_metadata_plan(
    plan: &MetadataPlan,
    selected_rom_ids: &[String],
    client: &LaunchBoxClient,
    logger: Option<&Logger>,
) -> Result<MetadataApplyResult> {
    let mut warnings: Vec<String> = Vec::new();
    let mut media_skipped: Vec<String> = Vec::new();
    let mut media_downloaded: Vec<String> = Vec::new();
    let mut moved_targets: Vec<PathBuf> = Vec::new();

    let deduped_ids = dedupe_preserve_order(selected_rom_ids);
    if deduped_ids.is_empty() {
        return Err(CoreError::InvalidData(
            "No ROMs selected to apply".to_string(),
        ));
    }
    let mut selected = Vec::with_capacity(deduped_ids.len());
    for rom_id in &deduped_ids {
        let entry = plan
            .entries
            .iter()
            .find(|entry| &entry.rom_id == rom_id)
            .ok_or_else(|| {
                CoreError::InvalidData(format!("Selected ROM is not part of the plan: {rom_id}"))
            })?;
        if entry.error.is_some() || entry.confidence == MatchConfidence::Unmatched {
            return Err(CoreError::InvalidData(format!(
                "Selected entry cannot be applied: {rom_id}"
            )));
        }
        selected.push(entry);
    }

    let root = PathBuf::from(plan.root.trim());
    if !root.is_dir() {
        return Err(CoreError::InvalidRoot(root.display().to_string()));
    }
    validate_relative_path(&plan.system_id)?;
    let root_canonical = root.canonicalize()?;
    let system_dir = root.join(&plan.system_id);
    let system_dir_canonical = system_dir.canonicalize().map_err(|_| {
        CoreError::InvalidData(format!("System folder not found: {}", plan.system_id))
    })?;
    if !system_dir_canonical.starts_with(&root_canonical) {
        return Err(CoreError::InvalidData(
            "System folder escapes the library root".to_string(),
        ));
    }

    for entry in &selected {
        // `primary_path` comes from the scanner and is relative to the
        // library root (including the system prefix); resolve it relative to
        // the system dir, also accepting legacy system-relative entries.
        let rom_relative = rom_relative_to_system(&plan.system_id, &entry.primary_path)?;
        let rom_path = system_dir.join(&rom_relative);
        if !rom_path.is_file() {
            return Err(CoreError::InvalidData(format!(
                "ROM file not found: {}",
                entry.primary_path
            )));
        }
        let rom_canonical = rom_path.canonicalize()?;
        if !rom_canonical.starts_with(&system_dir_canonical) {
            return Err(CoreError::InvalidData(format!(
                "ROM path escapes the system folder: {}",
                entry.primary_path
            )));
        }
    }

    let gamelist_path = system_dir.join("gamelist.xml");
    if plan.gamelist_path != gamelist_path.to_string_lossy() {
        return Err(CoreError::InvalidData(
            "gamelist path in the plan does not match the library layout".to_string(),
        ));
    }
    let current = GameList::load(&gamelist_path)?;
    if current.original_hash() != plan.gamelist_hash {
        return Err(CoreError::InvalidData(GAMELIST_CHANGED_ERROR.to_string()));
    }

    let mut upserts = Vec::with_capacity(selected.len());
    let mut media_jobs: Vec<MediaJob> = Vec::new();
    let mut seen_targets: HashSet<String> = HashSet::new();
    for entry in &selected {
        let mut proposed = MetadataFields::default();
        for preview in &entry.fields {
            if preview.action == PreviewAction::Add
                && let Some(value) = preview.proposed.as_deref().map(str::trim)
                && !value.is_empty()
            {
                proposed.set(&preview.field, value.to_string());
            }
        }
        upserts.push((entry, proposed));

        for preview in &entry.media {
            if preview.action != PreviewAction::Add {
                continue;
            }
            validate_media_target(&preview.target_relative_path)?;
            if !seen_targets.insert(preview.target_relative_path.clone()) {
                continue;
            }
            media_jobs.push(MediaJob {
                field: preview.field.clone(),
                rom_title: entry.title.clone(),
                url: preview.url.clone(),
                target_relative_path: preview.target_relative_path.clone(),
            });
        }
    }

    let staging_dir = system_dir.join(format!("{STAGING_PREFIX}{}", unique_suffix()));
    fs::create_dir_all(&staging_dir)?;

    let mut staged: Vec<(String, PathBuf)> = Vec::new();
    let staging_result = stage_media(
        &staging_dir,
        &system_dir_canonical,
        &media_jobs,
        client,
        &mut staged,
        &mut media_skipped,
        &mut warnings,
        logger,
    );
    if let Err(error) = staging_result {
        let _ = fs::remove_dir_all(&staging_dir);
        log(
            logger,
            LogLevel::Error,
            "Metadata apply failed while staging media",
            Some(&error.to_string()),
        );
        return Err(error);
    }

    // Re-verify the gamelist hash right before committing: a concurrent
    // change while downloads were staged must abort with no changes made.
    let recheck = match GameList::load(&gamelist_path) {
        Ok(recheck) => recheck,
        Err(error) => {
            let _ = fs::remove_dir_all(&staging_dir);
            return Err(error);
        }
    };
    if recheck.original_hash() != plan.gamelist_hash {
        let _ = fs::remove_dir_all(&staging_dir);
        log(
            logger,
            LogLevel::Error,
            "Metadata apply aborted: gamelist.xml changed while staging",
            None,
        );
        return Err(CoreError::InvalidData(GAMELIST_CHANGED_ERROR.to_string()));
    }

    let mut backup_path: Option<String> = None;
    if current.exists() {
        let backup_dir = root
            .join(BACKUPS_DIR)
            .join("backups")
            .join(format!("metadata-{}", unique_suffix()));
        let backup_file = backup_dir.join("gamelist.xml");
        match fs::create_dir_all(&backup_dir).and_then(|_| fs::copy(&gamelist_path, &backup_file)) {
            Ok(_) => {
                backup_path = Some(backup_file.to_string_lossy().into_owned());
            }
            Err(error) => {
                let _ = fs::remove_dir_all(&staging_dir);
                return Err(error.into());
            }
        }
    }

    let mut updated = current.clone();
    let mut fields_added = 0usize;
    let mut fields_preserved = 0usize;
    for (entry, proposed) in &upserts {
        let game_path = metadata_game_path(&plan.system_id, &entry.rom_id)?;
        for change in updated.upsert_game(&game_path, proposed) {
            match change.action {
                crate::gamelist::FieldChangeAction::Add => fields_added += 1,
                // Both KeepExisting and Unchanged mean "field left untouched".
                crate::gamelist::FieldChangeAction::KeepExisting
                | crate::gamelist::FieldChangeAction::Unchanged => fields_preserved += 1,
            }
        }
    }
    let xml = updated.serialize();
    let tmp_gamelist = system_dir.join(format!("{GAMELIST_TMP_NAME}-{}", unique_suffix()));
    let write_result = write_gamelist_temp(&xml, &tmp_gamelist);
    if let Err(error) = write_result {
        let _ = fs::remove_file(&tmp_gamelist);
        let _ = fs::remove_dir_all(&staging_dir);
        log(
            logger,
            LogLevel::Error,
            "Metadata apply failed while writing the new gamelist",
            Some(&error.to_string()),
        );
        return Err(error.into());
    }

    let commit_result = commit(
        &staged,
        &tmp_gamelist,
        &gamelist_path,
        &system_dir_canonical,
        &mut moved_targets,
        &mut media_downloaded,
        &mut media_skipped,
        &mut warnings,
        logger,
    );
    if let Err(error) = commit_result {
        let _ = fs::remove_file(&tmp_gamelist);
        for target in &moved_targets {
            let _ = fs::remove_file(target);
        }
        let _ = fs::remove_dir_all(&staging_dir);
        log(
            logger,
            LogLevel::Error,
            "Metadata apply failed during commit; rolled back",
            Some(&error.to_string()),
        );
        return Err(CoreError::InvalidData(format!(
            "Could not apply metadata changes. No changes were kept. {error}"
        )));
    }

    let _ = fs::remove_dir_all(&staging_dir);
    let applied_rom_ids = selected.iter().map(|entry| entry.rom_id.clone()).collect();
    let result = MetadataApplyResult {
        applied_rom_ids,
        gamelist_path: gamelist_path.to_string_lossy().into_owned(),
        gamelist_created: !plan.gamelist_exists,
        fields_added,
        fields_preserved,
        media_downloaded,
        media_skipped,
        backup_path,
        warnings,
    };
    log(
        logger,
        LogLevel::Info,
        "Metadata apply completed",
        Some(&format!(
            "system={} roms={} fields_added={} fields_preserved={} media_downloaded={} media_skipped={} backup={}",
            plan.system_id,
            result.applied_rom_ids.len(),
            result.fields_added,
            result.fields_preserved,
            result.media_downloaded.len(),
            result.media_skipped.len(),
            result.backup_path.is_some()
        )),
    );
    Ok(result)
}

/// Validates a plan media target: relative, inside `images/`/`videos/` or one
/// of the existing-media repair dirs (`downloaded_images/`, `media/`,
/// `image/`, `screenshots/`), with safe components only.
fn validate_media_target(target_relative_path: &str) -> Result<()> {
    validate_relative_path(target_relative_path)?;
    let mut allowed_dirs = EXISTING_MEDIA_DIRS
        .iter()
        .copied()
        .chain([IMAGE_DIR, VIDEO_DIR]);
    if !allowed_dirs.any(|dir| target_relative_path.starts_with(&format!("{dir}/"))) {
        return Err(CoreError::InvalidData(format!(
            "media target must be inside {IMAGE_DIR}/, {VIDEO_DIR}/ or one of {}/: {target_relative_path}",
            EXISTING_MEDIA_DIRS.join("/")
        )));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn stage_media(
    staging_dir: &Path,
    system_dir_canonical: &Path,
    media_jobs: &[MediaJob],
    client: &LaunchBoxClient,
    staged: &mut Vec<(String, PathBuf)>,
    media_skipped: &mut Vec<String>,
    warnings: &mut Vec<String>,
    logger: Option<&Logger>,
) -> Result<()> {
    for job in media_jobs {
        let target = system_dir_canonical.join(&job.target_relative_path);
        if target.is_file() {
            media_skipped.push(job.target_relative_path.clone());
            warnings.push(format!(
                "{MEDIA_EXISTS_WARNING}: {}",
                job.target_relative_path
            ));
            log(
                logger,
                LogLevel::Info,
                "Media already exists, skipped",
                Some(&format!(
                    "rom={} target={}",
                    job.rom_title, job.target_relative_path
                )),
            );
            continue;
        }
        log(
            logger,
            LogLevel::Debug,
            "Media download started",
            Some(&format!("rom={} field={}", job.rom_title, job.field)),
        );
        let bytes = client
            .download_image(&job.url, MAX_IMAGE_BYTES)
            .map_err(|error| {
                CoreError::InvalidData(format!(
                    "Could not download media for {}. No changes were made. {}",
                    job.rom_title, error
                ))
            })?;
        let staged_path = staging_dir.join(&job.target_relative_path);
        if let Some(parent) = staged_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut file = File::create(&staged_path)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        staged.push((job.target_relative_path.clone(), staged_path));
        log(
            logger,
            LogLevel::Debug,
            "Media download finished",
            Some(&format!(
                "rom={} target={}",
                job.rom_title, job.target_relative_path
            )),
        );
    }
    Ok(())
}

fn write_gamelist_temp(xml: &str, tmp_path: &Path) -> std::io::Result<()> {
    let mut file = File::create(tmp_path)?;
    file.write_all(xml.as_bytes())?;
    file.sync_all()?;
    drop(file);
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn commit(
    staged: &[(String, PathBuf)],
    tmp_gamelist: &Path,
    gamelist_path: &Path,
    system_dir_canonical: &Path,
    moved_targets: &mut Vec<PathBuf>,
    media_downloaded: &mut Vec<String>,
    media_skipped: &mut Vec<String>,
    warnings: &mut Vec<String>,
    logger: Option<&Logger>,
) -> Result<()> {
    for (relative, staged_path) in staged {
        let final_path = ensure_within(
            system_dir_canonical,
            &target_for(system_dir_canonical, relative)?,
        )?;
        if final_path.is_file() {
            let _ = fs::remove_file(staged_path);
            media_skipped.push(relative.clone());
            warnings.push(format!("{MEDIA_EXISTS_WARNING}: {relative}"));
            continue;
        }
        if let Some(parent) = final_path.parent() {
            fs::create_dir_all(parent)?;
            let parent_canonical = parent.canonicalize()?;
            if !parent_canonical.starts_with(system_dir_canonical) {
                return Err(CoreError::InvalidData(format!(
                    "media target escapes the system folder: {relative}"
                )));
            }
        }
        fs::rename(staged_path, &final_path)?;
        moved_targets.push(final_path);
        media_downloaded.push(relative.clone());
        log(
            logger,
            LogLevel::Debug,
            "Media committed",
            Some(&format!("target={relative}")),
        );
    }
    fs::rename(tmp_gamelist, gamelist_path)?;
    Ok(())
}

/// Resolves the final target path of a validated plan media target inside the
/// system directory.
fn target_for(system_dir: &Path, relative: &str) -> Result<PathBuf> {
    Ok(system_dir.join(relative))
}

fn sanitize_media_basename(title: &str) -> String {
    let raw: String = title
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '.' | '_' | '-') {
                character
            } else {
                '-'
            }
        })
        .collect();
    let mut collapsed = String::new();
    let mut previous = '\0';
    for character in raw.chars() {
        if matches!(character, '-' | '_' | '.') && previous == character {
            continue;
        }
        collapsed.push(character);
        previous = character;
    }
    let trimmed = collapsed.trim_matches(|character| character == '.' || character == '-');
    let candidate = trimmed.trim();
    if candidate.is_empty() || candidate.chars().all(|character| character == '-') {
        "rom".to_string()
    } else {
        candidate.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_release_date_supports_known_shapes() {
        assert_eq!(
            normalize_release_date("1991-06-23T10:20:30"),
            "19910623T102030"
        );
        assert_eq!(normalize_release_date("1991-06-23"), "19910623T000000");
        assert_eq!(normalize_release_date("19910623T102030"), "19910623T102030");
        assert_eq!(normalize_release_date("19910623"), "19910623T000000");
        assert_eq!(normalize_release_date("1991"), "19910101T000000");
        assert_eq!(normalize_release_date("23/06/1991"), "23/06/1991");
    }

    #[test]
    fn sanitize_media_basename_removes_unsafe_characters() {
        assert_eq!(
            sanitize_media_basename("Sonic the Hedgehog 2"),
            "Sonic-the-Hedgehog-2"
        );
        assert_eq!(sanitize_media_basename("..Weird//Name.."), "Weird-Name");
        assert_eq!(sanitize_media_basename("///"), "rom");
        assert_eq!(sanitize_media_basename(""), "rom");
    }

    #[test]
    fn confidence_from_exactness_maps_lookup_results() {
        assert_eq!(
            confidence_from_exactness(false, &LookupExactness::Exact),
            MatchConfidence::Unmatched
        );
        assert_eq!(
            confidence_from_exactness(true, &LookupExactness::Exact),
            MatchConfidence::High
        );
        assert_eq!(
            confidence_from_exactness(true, &LookupExactness::Normalized),
            MatchConfidence::High
        );
        assert_eq!(
            confidence_from_exactness(true, &LookupExactness::Ambiguous),
            MatchConfidence::Medium
        );
        assert_eq!(
            confidence_from_exactness(true, &LookupExactness::Fuzzy(0.6)),
            MatchConfidence::Medium
        );
        assert_eq!(
            confidence_from_exactness(true, &LookupExactness::Fuzzy(0.9)),
            MatchConfidence::Medium
        );
        assert_eq!(
            confidence_from_exactness(true, &LookupExactness::Fuzzy(0.3)),
            MatchConfidence::Low
        );
        assert_eq!(
            confidence_from_exactness(true, &LookupExactness::Fuzzy(0.0)),
            MatchConfidence::Low
        );
    }

    #[test]
    fn image_region_code_maps_launchbox_labels_case_insensitively() {
        assert_eq!(image_region_code("North America"), Some("us"));
        assert_eq!(image_region_code("UNITED STATES"), Some("us"));
        assert_eq!(image_region_code("europe"), Some("eu"));
        assert_eq!(image_region_code(" Japan "), Some("jp"));
        assert_eq!(image_region_code("World"), Some("wor"));
        assert_eq!(image_region_code("Germany"), None);
        assert_eq!(image_region_code(""), None);
    }

    #[test]
    fn resolve_image_prefers_types_then_regions() {
        let game = LaunchBoxGame {
            database_id: "1".to_string(),
            name: "Game".to_string(),
            platform: "Nintendo Game Boy Advance".to_string(),
            overview: None,
            release_date: None,
            release_year: None,
            developer: None,
            publisher: None,
            genres: None,
            max_players: None,
            cooperative: false,
            community_rating: None,
            esrb: None,
            wikipedia_url: None,
            steam_app_id: None,
            video_url: None,
            alternate_names: Vec::new(),
            images: vec![
                LaunchBoxImage {
                    file_name: "gameplay.png".to_string(),
                    image_type: "Screenshot - Gameplay".to_string(),
                    region: String::new(),
                    crc32: None,
                },
                LaunchBoxImage {
                    file_name: "box-jp.png".to_string(),
                    image_type: "Box - Front".to_string(),
                    region: "Japan".to_string(),
                    crc32: None,
                },
                LaunchBoxImage {
                    file_name: "box-us.png".to_string(),
                    image_type: "Box - Front".to_string(),
                    region: "North America".to_string(),
                    crc32: None,
                },
            ],
        };

        // Box - Front (first priority) wins over other types; within the
        // type, the mapped us region beats jp regardless of order.
        let found = resolve_image(&game, MEDIA_MAPPINGS[0].image_types).unwrap();
        assert_eq!(found.file_name, "box-us.png");
        assert_eq!(media_extension(found), "png");
        assert_eq!(
            image_url("box-us.png"),
            format!("{IMAGE_BASE_URL}box-us.png")
        );

        // No Clear Logo -> no thumbnail.
        assert!(resolve_image(&game, MEDIA_MAPPINGS[1].image_types).is_none());
    }

    #[test]
    fn resolve_image_falls_back_to_unregioned_then_first() {
        let game = LaunchBoxGame {
            database_id: "1".to_string(),
            name: "Game".to_string(),
            platform: "Arcade".to_string(),
            overview: None,
            release_date: None,
            release_year: None,
            developer: None,
            publisher: None,
            genres: None,
            max_players: None,
            cooperative: false,
            community_rating: None,
            esrb: None,
            wikipedia_url: None,
            steam_app_id: None,
            video_url: None,
            alternate_names: Vec::new(),
            images: vec![
                LaunchBoxImage {
                    file_name: "marquee-de.png".to_string(),
                    image_type: "Arcade - Marquee".to_string(),
                    region: "Germany".to_string(),
                    crc32: None,
                },
                LaunchBoxImage {
                    file_name: "marquee-wor.png".to_string(),
                    image_type: "Arcade - Marquee".to_string(),
                    region: "World".to_string(),
                    crc32: None,
                },
            ],
        };
        // "Germany" is unmapped: wor is preferred over unregioned, and an
        // unmapped region only wins as the "first" fallback.
        let found = resolve_image(&game, MEDIA_MAPPINGS[2].image_types).unwrap();
        assert_eq!(found.file_name, "marquee-wor.png");

        // Unregioned beats unmapped regions (but wor would beat unregioned,
        // so drop the wor image for this case).
        let mut game = game;
        game.images.retain(|image| image.region != "World");
        game.images.insert(
            0,
            LaunchBoxImage {
                file_name: "marquee-none.png".to_string(),
                image_type: "Arcade - Marquee".to_string(),
                region: String::new(),
                crc32: None,
            },
        );
        let found = resolve_image(&game, MEDIA_MAPPINGS[2].image_types).unwrap();
        assert_eq!(found.file_name, "marquee-none.png");
    }

    #[test]
    fn unsafe_image_file_names_are_rejected() {
        assert!(is_safe_image_file_name("box-front.png"));
        assert!(is_safe_image_file_name("Box - Front (US).jpg"));
        assert!(is_safe_image_file_name("logo.WEBP"));
        assert!(!is_safe_image_file_name("../evil.png"));
        assert!(!is_safe_image_file_name("sub/dir.png"));
        assert!(!is_safe_image_file_name("back\\slash.png"));
        assert!(!is_safe_image_file_name("drive:c.png"));
        assert!(!is_safe_image_file_name("no-extension"));
        assert!(!is_safe_image_file_name(".hidden.png"));
        assert!(!is_safe_image_file_name("archive.txt"));
        assert!(!is_safe_image_file_name("trailing..png"));
        assert!(!is_safe_image_file_name(""));
    }

    #[test]
    fn invalid_paths_are_rejected() {
        assert!(validate_relative_path("../escape").is_err());
        assert!(validate_relative_path("/absolute").is_err());
        assert!(validate_relative_path("a\\b").is_err());
        assert!(validate_relative_path("").is_err());
        assert!(validate_relative_path("images/ok.png").is_ok());
        assert!(validate_media_target("../evil.png").is_err());
        assert!(validate_media_target("roms/x.png").is_err());
        assert!(validate_media_target("images/ok.png").is_ok());
        assert!(validate_media_target("videos/ok.mp4").is_ok());
        // Existing-media repair dirs are accepted too.
        assert!(validate_media_target("downloaded_images/ok.png").is_ok());
        assert!(validate_media_target("media/sub/ok.png").is_ok());
        assert!(validate_media_target("image/ok.png").is_ok());
        assert!(validate_media_target("screenshots/ok.png").is_ok());
        assert!(validate_media_target("downloads/x.png").is_err());
        assert!(validate_media_target("downloads/../images/x.png").is_err());
    }

    #[test]
    fn dedupe_preserves_first_occurrences() {
        let ids = vec!["a".to_string(), "b".to_string(), "a".to_string()];
        assert_eq!(
            dedupe_preserve_order(&ids),
            vec!["a".to_string(), "b".to_string()]
        );
    }

    #[test]
    fn ensure_within_rejects_escape_through_symlink_like_components() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("system");
        std::fs::create_dir_all(&base).unwrap();
        let resolved = ensure_within(
            base.canonicalize().unwrap().as_path(),
            &base.join("images/x.png"),
        );
        assert!(resolved.is_ok());
        let outside = dir.path().join("other.png");
        std::fs::write(&outside, b"x").unwrap();
        assert!(ensure_within(base.canonicalize().unwrap().as_path(), &outside).is_err());
    }
}
