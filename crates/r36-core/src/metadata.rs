//! Metadata confidence scoring, plan building (read-only preview) and the
//! apply transaction with staging, backup and rollback for `gamelist.xml`
//! media and fields.

use std::collections::HashSet;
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
use crate::logs::{LogLevel, Logger};
use crate::model::SystemInventory;
use crate::screenscraper::{
    MAX_IMAGE_DOWNLOAD_BYTES, MAX_VIDEO_DOWNLOAD_BYTES, ScraperCredentials, ScraperGame,
    ScraperMedia, ScreenScraperClient, resolve_system_id,
};

/// Maximum accepted size for image downloads (20 MiB).
pub use crate::screenscraper::MAX_IMAGE_DOWNLOAD_BYTES as MAX_IMAGE_BYTES;
/// Maximum accepted size for video downloads (200 MiB).
pub use crate::screenscraper::MAX_VIDEO_DOWNLOAD_BYTES as MAX_VIDEO_BYTES;

const CATEGORY: &str = "metadata";
const BACKUPS_DIR: &str = ".r36tools";
const PLAN_TTL_MINUTES: i64 = 15;
const STAGING_PREFIX: &str = ".r36tools-metadata-tmp-";
const GAMELIST_TMP_NAME: &str = ".gamelist.xml.tmp";
const IMAGE_DIR: &str = "images";
const VIDEO_DIR: &str = "videos";
const INCOMPLETE_ERROR: &str =
    "Incomplete multi-file ROM cannot be updated. Restore missing files first.";
const NO_MATCH_WARNING: &str = "No ScreenScraper match found";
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

/// Ordered media mapping: gamelist field → candidate ScreenScraper media
/// types (priority order), target subdirectory, basename suffix and size cap.
struct MediaMapping {
    field: &'static str,
    media_types: &'static [&'static str],
    subdir: &'static str,
    suffix: &'static str,
    video: bool,
}

const MEDIA_MAPPINGS: &[MediaMapping] = &[
    MediaMapping {
        field: "image",
        media_types: &["box-2D", "mixrbv1", "ss"],
        subdir: IMAGE_DIR,
        suffix: "-image",
        video: false,
    },
    MediaMapping {
        field: "thumbnail",
        media_types: &["wheel", "marquee"],
        subdir: IMAGE_DIR,
        suffix: "-thumb",
        video: false,
    },
    MediaMapping {
        field: "marquee",
        media_types: &["marquee", "wheel"],
        subdir: IMAGE_DIR,
        suffix: "-marquee",
        video: false,
    },
    MediaMapping {
        field: "video",
        media_types: &["video", "video-normalized"],
        subdir: VIDEO_DIR,
        suffix: "-video",
        video: true,
    },
    MediaMapping {
        field: "fanart",
        media_types: &["fanart", "ss"],
        subdir: IMAGE_DIR,
        suffix: "-fanart",
        video: false,
    },
    MediaMapping {
        field: "titleshot",
        media_types: &["sstitle"],
        subdir: IMAGE_DIR,
        suffix: "-titleshot",
        video: false,
    },
];

const REGION_PREFERENCE: &[&str] = &["us", "eu", "jp", "wor"];

fn max_bytes_for_subdir(target_relative_path: &str) -> u64 {
    if target_relative_path.starts_with(VIDEO_DIR) {
        MAX_VIDEO_DOWNLOAD_BYTES
    } else {
        MAX_IMAGE_DOWNLOAD_BYTES
    }
}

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

/// Computes the match confidence between a ROM title and a candidate title by
/// comparing lowercase alphanumeric token sets and joined tokens.
pub fn confidence_for(title: &str, candidate_title: &str) -> MatchConfidence {
    let title_tokens = tokenize_title(title);
    let candidate_tokens = tokenize_title(candidate_title);
    if title_tokens.is_empty() || candidate_tokens.is_empty() {
        return MatchConfidence::Low;
    }
    let title_joined = title_tokens.join(" ");
    let candidate_joined = candidate_tokens.join(" ");
    if title_joined == candidate_joined
        || title_joined.contains(&candidate_joined)
        || candidate_joined.contains(&title_joined)
    {
        return MatchConfidence::High;
    }
    let title_set: HashSet<&String> = title_tokens.iter().collect();
    let candidate_set: HashSet<&String> = candidate_tokens.iter().collect();
    let intersection = title_set.intersection(&candidate_set).count();
    let smaller = title_set.len().min(candidate_set.len());
    if smaller > 0 && (intersection as f64 / smaller as f64) >= 0.6 {
        MatchConfidence::Medium
    } else {
        MatchConfidence::Low
    }
}

fn tokenize_title(title: &str) -> Vec<String> {
    title
        .to_lowercase()
        .split(|character: char| !character.is_ascii_alphanumeric())
        .filter(|token| !token.is_empty())
        .map(str::to_string)
        .collect()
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

fn is_valid_extension(extension: &str) -> bool {
    let length = extension.len();
    (2..=5).contains(&length) && extension.chars().all(|c| c.is_ascii_alphanumeric())
}

fn url_path_extension(url: &str) -> Option<String> {
    let without_query = url.split(['?', '#']).next().unwrap_or(url);
    let file_name = without_query.rsplit('/').next().unwrap_or("");
    let extension = file_name.rsplit_once('.')?.1;
    if is_valid_extension(extension) {
        Some(extension.to_ascii_lowercase())
    } else {
        None
    }
}

fn media_extension(media: &ScraperMedia, mapping: &MediaMapping) -> String {
    if let Some(extension) = url_path_extension(&media.url) {
        return extension;
    }
    if let Some(format) = media.format.as_deref().map(str::trim)
        && is_valid_extension(format)
    {
        return format.to_ascii_lowercase();
    }
    if mapping.video {
        "mp4".to_string()
    } else {
        "png".to_string()
    }
}

/// Picks the best media entry for a mapping honoring the candidate type
/// priority and the `us`/`eu`/`jp`/`wor` region preference (region codes are
/// compared trimmed and case-insensitively).
fn resolve_media<'a>(
    media: &'a [ScraperMedia],
    mapping: &MediaMapping,
) -> Option<&'a ScraperMedia> {
    for media_type in mapping.media_types {
        let candidates: Vec<&ScraperMedia> = media
            .iter()
            .filter(|entry| entry.media_type.eq_ignore_ascii_case(media_type))
            .filter(|entry| !entry.url.trim().is_empty())
            .collect();
        if candidates.is_empty() {
            continue;
        }
        for region in REGION_PREFERENCE {
            if let Some(found) = candidates
                .iter()
                .find(|entry| region_of(entry).eq_ignore_ascii_case(region))
            {
                return Some(found);
            }
        }
        if let Some(unregioned) = candidates.iter().find(|entry| region_of(entry).is_empty()) {
            return Some(unregioned);
        }
        return candidates.first().copied();
    }
    None
}

/// Trimmed region code of a media entry (`""` when unregioned).
fn region_of(entry: &ScraperMedia) -> &str {
    entry.region.as_deref().map(str::trim).unwrap_or("")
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
    text.to_string()
}

fn proposed_text_fields(game: &ScraperGame) -> MetadataFields {
    let mut fields = MetadataFields::default();
    let title = game.title.trim();
    if !title.is_empty() {
        fields.set("name", title.to_string());
    }
    if let Some(desc) = game
        .description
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
        .genre
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        fields.set("genre", genre.to_string());
    }
    if let Some(players) = game
        .players
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        fields.set("players", players.to_string());
    }
    if let Some(release) = game
        .release_date
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        fields.set("releasedate", normalize_release_date(release));
    }
    if let Some(rating) = game.rating {
        fields.set("rating", format!("{:.2}", rating.clamp(0.0, 1.0)));
    }
    fields
}

/// Builds the read-only metadata plan for the selected ROMs of a system.
///
/// The library is never modified: lookups only touch the ScreenScraper cache
/// outside the library, and previews compare against the current `gamelist.xml`
/// and the media files on disk.
pub fn build_metadata_plan(
    root: &Path,
    system: &SystemInventory,
    rom_ids: &[String],
    client: &ScreenScraperClient,
    creds: &ScraperCredentials,
    refresh: bool,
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

    let mut entries = Vec::with_capacity(roms.len());
    for rom in &roms {
        let entry = build_plan_entry(
            &system_dir_canonical,
            &system.system_id,
            &gamelist,
            rom,
            client,
            creds,
            refresh,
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

#[allow(clippy::too_many_arguments)]
fn build_plan_entry(
    system_dir_canonical: &Path,
    system_id: &str,
    gamelist: &GameList,
    rom: &crate::model::RomEntry,
    client: &ScreenScraperClient,
    creds: &ScraperCredentials,
    refresh: bool,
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

    if resolve_system_id(&rom.system_id).is_none() {
        entry.error = Some(format!(
            "System is not supported by ScreenScraper: {}",
            rom.system_id
        ));
        return entry;
    }

    let primary_filename = Path::new(&rom.primary_path)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(&rom.primary_path)
        .to_string();

    match client.lookup(
        creds,
        &rom.system_id,
        &primary_filename,
        rom.size_bytes,
        refresh,
    ) {
        Err(error) => {
            entry.error = Some(error.to_string());
            log(
                logger,
                LogLevel::Warn,
                "Metadata lookup failed",
                Some(&format!("rom={}", rom.primary_path)),
            );
        }
        Ok(result) => {
            entry.warnings.extend(result.warnings);
            let Some(game) = result.game else {
                entry.warnings.push(NO_MATCH_WARNING.to_string());
                log(
                    logger,
                    LogLevel::Info,
                    "No ScreenScraper match",
                    Some(&format!("rom={}", rom.primary_path)),
                );
                return entry;
            };
            let confidence = confidence_for(&rom.title, &game.title);
            entry.candidate_title = Some(game.title.clone());
            entry.candidate_id = Some(game.id.clone());
            entry.confidence = confidence;
            entry.doubtful = confidence.is_doubtful();
            entry.selected_by_default = confidence == MatchConfidence::High;
            let (fields, media, warnings) =
                build_previews(system_dir_canonical, system_id, gamelist, rom, &game);
            entry.fields = fields;
            entry.media = media;
            entry.warnings.extend(warnings);
            log(
                logger,
                LogLevel::Debug,
                "Metadata lookup result",
                Some(&format!(
                    "rom={} confidence={} source={:?}",
                    rom.primary_path,
                    confidence.confidence_label(),
                    result.source
                )),
            );
        }
    }
    entry
}

fn build_previews(
    system_dir_canonical: &Path,
    system_id: &str,
    gamelist: &GameList,
    rom: &crate::model::RomEntry,
    game: &ScraperGame,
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
        let Some(found) = resolve_media(&game.media, mapping) else {
            continue;
        };
        let extension = media_extension(found, mapping);
        let target_relative_path = format!(
            "{}/{}{}.{}",
            mapping.subdir, basename, mapping.suffix, extension
        );
        let gamelist_value = format!("./{target_relative_path}");
        let target_path = system_dir_canonical.join(&target_relative_path);
        let target_exists = target_path.is_file();

        if let Some(current) = existing_value {
            fields.push(FieldPreview {
                field: (*field).to_string(),
                current: Some(current),
                proposed: Some(gamelist_value),
                action: PreviewAction::KeepExisting,
            });
        } else if target_exists {
            media.push(MediaPreview {
                field: (*field).to_string(),
                source_type: found.media_type.clone(),
                url: found.url.clone(),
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
                source_type: found.media_type.clone(),
                url: found.url.clone(),
                target_relative_path,
                action: PreviewAction::Add,
            });
        }
    }

    (fields, media, warnings)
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

struct MediaJob {
    field: String,
    rom_title: String,
    url: String,
    target_relative_path: String,
    max_bytes: u64,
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
    client: &ScreenScraperClient,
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
            let max_bytes = max_bytes_for_subdir(&preview.target_relative_path);
            media_jobs.push(MediaJob {
                field: preview.field.clone(),
                rom_title: entry.title.clone(),
                url: preview.url.clone(),
                target_relative_path: preview.target_relative_path.clone(),
                max_bytes,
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

/// Validates a plan media target: relative, inside `images/` or `videos/`,
/// with safe components only.
fn validate_media_target(target_relative_path: &str) -> Result<()> {
    validate_relative_path(target_relative_path)?;
    if !target_relative_path.starts_with(&format!("{IMAGE_DIR}/"))
        && !target_relative_path.starts_with(&format!("{VIDEO_DIR}/"))
    {
        return Err(CoreError::InvalidData(format!(
            "media target must be inside {IMAGE_DIR}/ or {VIDEO_DIR}/: {target_relative_path}"
        )));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn stage_media(
    staging_dir: &Path,
    system_dir_canonical: &Path,
    media_jobs: &[MediaJob],
    client: &ScreenScraperClient,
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
        let bytes = client.download(&job.url, job.max_bytes).map_err(|error| {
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
    fn confidence_levels_are_deterministic() {
        assert_eq!(
            confidence_for("Sonic the Hedgehog", "Sonic the Hedgehog"),
            MatchConfidence::High
        );
        assert_eq!(
            confidence_for("Sonic The Hedgehog!", "sonic--the--hedgehog"),
            MatchConfidence::High
        );
        assert_eq!(
            confidence_for("Sonic", "Sonic the Hedgehog"),
            MatchConfidence::High
        );
        assert_eq!(
            confidence_for("Super Mario Bros", "Super Mario World"),
            MatchConfidence::Medium
        );
        assert_eq!(
            confidence_for("Doubts", "Completely Different Game"),
            MatchConfidence::Low
        );
        assert_eq!(confidence_for("", "Anything"), MatchConfidence::Low);
    }

    #[test]
    fn resolve_media_prefers_regions_in_order() {
        let media = vec![
            ScraperMedia {
                media_type: "box-2D".to_string(),
                url: "https://cdn/jp.png".to_string(),
                region: Some("jp".to_string()),
                format: Some("png".to_string()),
            },
            ScraperMedia {
                media_type: "box-2D".to_string(),
                url: "https://cdn/us.png".to_string(),
                region: Some("us".to_string()),
                format: Some("png".to_string()),
            },
            ScraperMedia {
                media_type: "box-2D".to_string(),
                url: "https://cdn/none.png".to_string(),
                region: None,
                format: Some("png".to_string()),
            },
        ];
        let mapping = &MEDIA_MAPPINGS[0];
        assert_eq!(
            resolve_media(&media, mapping).unwrap().url,
            "https://cdn/us.png"
        );
    }

    #[test]
    fn resolve_media_region_preference_is_case_insensitive() {
        // Uppercase US must win over lowercase jp.
        let media = vec![
            ScraperMedia {
                media_type: "box-2D".to_string(),
                url: "https://cdn/jp.png".to_string(),
                region: Some("jp".to_string()),
                format: Some("png".to_string()),
            },
            ScraperMedia {
                media_type: "box-2D".to_string(),
                url: "https://cdn/us.png".to_string(),
                region: Some("US".to_string()),
                format: Some("png".to_string()),
            },
        ];
        let mapping = &MEDIA_MAPPINGS[0];
        assert_eq!(
            resolve_media(&media, mapping).unwrap().url,
            "https://cdn/us.png"
        );

        // Mixed-case regions: "Eu" wins over "JP", and the media type itself
        // stays case-insensitive.
        let media = vec![
            ScraperMedia {
                media_type: "BOX-2d".to_string(),
                url: "https://cdn/jp.png".to_string(),
                region: Some("JP".to_string()),
                format: Some("png".to_string()),
            },
            ScraperMedia {
                media_type: "box-2D".to_string(),
                url: "https://cdn/eu.png".to_string(),
                region: Some("Eu".to_string()),
                format: Some("png".to_string()),
            },
        ];
        assert_eq!(
            resolve_media(&media, mapping).unwrap().url,
            "https://cdn/eu.png"
        );

        // Whitespace-padded regions still match, and an unknown region falls
        // back to the first entry.
        let padded = vec![ScraperMedia {
            media_type: "box-2D".to_string(),
            url: "https://cdn/padded.png".to_string(),
            region: Some(" us ".to_string()),
            format: Some("png".to_string()),
        }];
        assert_eq!(
            resolve_media(&padded, mapping).unwrap().url,
            "https://cdn/padded.png"
        );
        let unknown_region = vec![ScraperMedia {
            media_type: "box-2D".to_string(),
            url: "https://cdn/xx.png".to_string(),
            region: Some("xx".to_string()),
            format: Some("png".to_string()),
        }];
        assert_eq!(
            resolve_media(&unknown_region, mapping).unwrap().url,
            "https://cdn/xx.png"
        );
    }

    #[test]
    fn media_extension_falls_back_by_priority() {
        let url_format = ScraperMedia {
            media_type: "video".to_string(),
            url: "https://cdn/video".to_string(),
            region: None,
            format: Some("WMV".to_string()),
        };
        assert_eq!(media_extension(&url_format, &MEDIA_MAPPINGS[3]), "wmv");
        let unknown = ScraperMedia {
            media_type: "video".to_string(),
            url: "https://cdn/video.btoolong".to_string(),
            region: None,
            format: None,
        };
        assert_eq!(media_extension(&unknown, &MEDIA_MAPPINGS[3]), "mp4");
        let image = ScraperMedia {
            media_type: "box-2D".to_string(),
            url: "https://cdn/box.btoolong".to_string(),
            region: None,
            format: None,
        };
        assert_eq!(media_extension(&image, &MEDIA_MAPPINGS[0]), "png");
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
