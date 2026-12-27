use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::path::PathBuf;
use std::str;
use std::sync::{Arc, Mutex};

use quick_xml::Reader;
use quick_xml::escape::resolve_predefined_entity;
use quick_xml::events::Event;
use serde::{Deserialize, Serialize};
use zip::ZipArchive;

use crate::http::{Clock, HttpTransport};
use crate::logs::Logger;
use crate::model::RomEntry;

pub const ARCHIVE_URL: &str = "https://gamesdb.launchbox-app.com/Metadata.zip";
pub const IMAGE_BASE_URL: &str = "https://images.launchbox-app.com/";

/// Upper bound for a downloaded `Metadata.zip` response body.
pub const MAX_ARCHIVE_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// Minimum gap between image HTTP requests.
pub const IMAGE_REQUEST_INTERVAL_MS: u64 = 250;
/// Maximum download attempts per image (initial request plus 3 retries).
pub const IMAGE_MAX_ATTEMPTS: u32 = 4;
/// Backoff schedule between image download attempts.
pub const IMAGE_RETRY_BACKOFF_MS: [u64; 3] = [250, 500, 1000];
/// Suggested per-image download cap used by callers.
pub const DEFAULT_IMAGE_MAX_BYTES: u64 = 32 * 1024 * 1024;

const CATEGORY: &str = "launchbox";
const ARCHIVE_FILE_NAME: &str = "Metadata.xml";
const FILES_FILE_NAME: &str = "Files.xml";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PlatformMapping {
    system_id: &'static str,
    launchbox: &'static str,
}

const PLATFORM_MAPPINGS: &[PlatformMapping] = &[
    PlatformMapping {
        system_id: "gba",
        launchbox: "Nintendo Game Boy Advance",
    },
    PlatformMapping {
        system_id: "gb",
        launchbox: "Nintendo Game Boy",
    },
    PlatformMapping {
        system_id: "gbc",
        launchbox: "Nintendo Game Boy Color",
    },
    PlatformMapping {
        system_id: "nes",
        launchbox: "Nintendo Entertainment System",
    },
    PlatformMapping {
        system_id: "famicom",
        launchbox: "Nintendo Entertainment System",
    },
    PlatformMapping {
        system_id: "snes",
        launchbox: "Super Nintendo Entertainment System",
    },
    PlatformMapping {
        system_id: "sfc",
        launchbox: "Super Nintendo Entertainment System",
    },
    PlatformMapping {
        system_id: "n64",
        launchbox: "Nintendo 64",
    },
    PlatformMapping {
        system_id: "nds",
        launchbox: "Nintendo DS",
    },
    PlatformMapping {
        system_id: "psp",
        launchbox: "Sony PSP",
    },
    PlatformMapping {
        system_id: "psx",
        launchbox: "Sony Playstation",
    },
    PlatformMapping {
        system_id: "megadrive",
        launchbox: "Sega Genesis",
    },
    PlatformMapping {
        system_id: "genh",
        launchbox: "Sega Genesis",
    },
    PlatformMapping {
        system_id: "mastersystem",
        launchbox: "Sega Master System",
    },
    PlatformMapping {
        system_id: "gamegear",
        launchbox: "Sega Game Gear",
    },
    PlatformMapping {
        system_id: "gameandwatch",
        launchbox: "Nintendo Game & Watch",
    },
    PlatformMapping {
        system_id: "atari5200",
        launchbox: "Atari 5200",
    },
    PlatformMapping {
        system_id: "atari7800",
        launchbox: "Atari 7800",
    },
    PlatformMapping {
        system_id: "atarilynx",
        launchbox: "Atari Lynx",
    },
    PlatformMapping {
        system_id: "cps1",
        launchbox: "Arcade",
    },
    PlatformMapping {
        system_id: "cps2",
        launchbox: "Arcade",
    },
    PlatformMapping {
        system_id: "cps3",
        launchbox: "Arcade",
    },
    PlatformMapping {
        system_id: "mame",
        launchbox: "Arcade",
    },
    PlatformMapping {
        system_id: "dreamcast",
        launchbox: "Sega Dreamcast",
    },
    PlatformMapping {
        system_id: "neogeo",
        launchbox: "SNK Neo Geo AES",
    },
    PlatformMapping {
        system_id: "pcengine",
        launchbox: "NEC TurboGrafx-16",
    },
    PlatformMapping {
        system_id: "ngp",
        launchbox: "SNK Neo Geo Pocket",
    },
    PlatformMapping {
        system_id: "ngpc",
        launchbox: "SNK Neo Geo Pocket Color",
    },
    PlatformMapping {
        system_id: "scummvm",
        launchbox: "ScummVM",
    },
    PlatformMapping {
        system_id: "wolf",
        launchbox: "MS-DOS",
    },
];

/// Resolves a local system id to the LaunchBox platform name, case-insensitively.
pub fn resolve_platform(system_id: &str) -> Option<&'static str> {
    let lowered = system_id.trim().to_ascii_lowercase();
    PLATFORM_MAPPINGS
        .iter()
        .find(|mapping| mapping.system_id == lowered)
        .map(|mapping| mapping.launchbox)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaunchBoxImage {
    pub file_name: String,
    pub image_type: String,
    pub region: String,
    pub crc32: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LaunchBoxGame {
    pub database_id: String,
    pub name: String,
    pub platform: String,
    pub overview: Option<String>,
    pub release_date: Option<String>,
    pub release_year: Option<String>,
    pub developer: Option<String>,
    pub publisher: Option<String>,
    pub genres: Option<String>,
    pub max_players: Option<String>,
    pub cooperative: bool,
    pub community_rating: Option<f64>,
    pub esrb: Option<String>,
    pub wikipedia_url: Option<String>,
    pub steam_app_id: Option<String>,
    pub video_url: Option<String>,
    pub alternate_names: Vec<String>,
    pub images: Vec<LaunchBoxImage>,
}

impl LaunchBoxGame {
    /// Returns every image whose type matches `image_type` exactly (e.g.
    /// `"Box - Front"`), in database order.
    pub fn images_of_type(&self, image_type: &str) -> Vec<&LaunchBoxImage> {
        self.images
            .iter()
            .filter(|image| image.image_type == image_type)
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaunchBoxStatus {
    pub downloaded: bool,
    pub database_path: String,
    pub size_bytes: u64,
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum LaunchBoxError {
    #[error("LaunchBox database is not downloaded. Open Settings and update the database.")]
    DatabaseMissing,
    #[error(
        "Could not download the LaunchBox database. Check your network connection and try again."
    )]
    Network,
    #[error("LaunchBox database archive is invalid: {0}")]
    InvalidArchive(String),
    #[error("System is not supported by LaunchBox: {0}")]
    UnsupportedSystem(String),
    #[error("Could not download LaunchBox image: {0}")]
    ImageDownload(String),
    #[error("LaunchBox image exceeds the allowed size.")]
    ImageTooLarge,
    #[error("LaunchBox database operation failed: {0}")]
    Io(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum LookupExactness {
    Exact,
    Normalized,
    Fuzzy(f32),
    Ambiguous,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LaunchBoxMatch {
    pub game: Option<LaunchBoxGame>,
    pub exactness: LookupExactness,
}

pub struct LaunchBoxClient {
    archive_dir: PathBuf,
    transport: Arc<dyn HttpTransport>,
    clock: Arc<dyn Clock>,
    logger: Option<Arc<Logger>>,
    last_image_request_ms: Mutex<u64>,
}

impl LaunchBoxClient {
    pub fn new(
        archive_dir: impl Into<PathBuf>,
        transport: Arc<dyn HttpTransport>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            archive_dir: archive_dir.into(),
            transport,
            clock,
            logger: None,
            last_image_request_ms: Mutex::new(0),
        }
    }

    pub fn with_logger(mut self, logger: Arc<Logger>) -> Self {
        self.logger = Some(logger);
        self
    }

    pub fn archive_path(&self) -> PathBuf {
        self.archive_dir.join("Metadata.zip")
    }

    fn etag_path(&self) -> PathBuf {
        self.archive_dir.join("Metadata.zip.etag")
    }

    fn part_path(&self) -> PathBuf {
        self.archive_dir.join("Metadata.zip.part")
    }

    pub fn status(&self) -> LaunchBoxStatus {
        let path = self.archive_path();
        let metadata = fs::metadata(&path);
        let downloaded = metadata.as_ref().is_ok_and(|m| m.is_file());
        let size_bytes = metadata.as_ref().map(|m| m.len()).unwrap_or(0);
        let updated_at = metadata
            .as_ref()
            .ok()
            .and_then(|m| m.modified().ok())
            .map(|modified| {
                chrono::DateTime::<chrono::Utc>::from(modified)
                    .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
            });
        LaunchBoxStatus {
            downloaded,
            database_path: path.to_string_lossy().into_owned(),
            size_bytes,
            updated_at,
        }
    }

    /// Downloads or refreshes `Metadata.zip`, falling back to an already stored
    /// archive when the network fails.
    pub fn ensure_database(&self, force_update: bool) -> Result<LaunchBoxStatus, LaunchBoxError> {
        let status = self.status();
        if status.downloaded && !force_update {
            return Ok(status);
        }

        let mut request_headers: Vec<(&str, &str)> = Vec::new();
        let cached_validators = if status.downloaded {
            self.read_validators()
        } else {
            None
        };
        if let Some((etag, last_modified)) = &cached_validators {
            if !etag.is_empty() {
                request_headers.push(("If-None-Match", etag.as_str()));
            }
            if !last_modified.is_empty() {
                request_headers.push(("If-Modified-Since", last_modified.as_str()));
            }
        }

        let started_ms = self.clock.now_epoch_ms();
        let response = self.transport.get(ARCHIVE_URL, &request_headers);
        let elapsed_ms = self.clock.now_epoch_ms().saturating_sub(started_ms);

        let response = match response {
            Ok(response) => response,
            Err(error) => {
                if status.downloaded {
                    self.log_warn(
                        "Network error while updating the LaunchBox database; using the stored copy",
                        Some(&error.message),
                    );
                    return Ok(self.status());
                }
                return Err(LaunchBoxError::Network);
            }
        };

        match response.status {
            304 => {
                if status.downloaded {
                    self.log_debug(
                        &format!(
                            "LaunchBox database is up to date ({elapsed_ms} ms, conditional request)"
                        ),
                        None,
                    );
                    return Ok(self.status());
                }
                Err(LaunchBoxError::Network)
            }
            200 => self.store_archive(response, elapsed_ms),
            http_status => {
                if is_server_side_retryable(http_status) && status.downloaded {
                    self.log_warn(
                        &format!(
                            "LaunchBox server error (HTTP {http_status}); using the stored copy"
                        ),
                        None,
                    );
                    return Ok(self.status());
                }
                Err(LaunchBoxError::Network)
            }
        }
    }

    fn store_archive(
        &self,
        response: crate::http::HttpResponse,
        elapsed_ms: u64,
    ) -> Result<LaunchBoxStatus, LaunchBoxError> {
        if response.body.len() as u64 > MAX_ARCHIVE_BYTES {
            self.log_error(
                &format!(
                    "LaunchBox archive download rejected: {} bytes exceeds the limit",
                    response.body.len()
                ),
                None,
            );
            return Err(LaunchBoxError::InvalidArchive(format!(
                "archive is {} bytes, which exceeds the {} byte limit",
                response.body.len(),
                MAX_ARCHIVE_BYTES
            )));
        }

        if let Err(error) = validate_archive(&response.body) {
            self.log_error(
                "Downloaded LaunchBox archive failed validation",
                Some(&error.to_string()),
            );
            return Err(error);
        }

        if let Err(error) = fs::create_dir_all(&self.archive_dir) {
            return Err(LaunchBoxError::Io(error.to_string()));
        }

        let part_path = self.part_path();
        let archive_path = self.archive_path();
        let write_result = fs::write(&part_path, &response.body)
            .and_then(|_| fs::rename(&part_path, &archive_path));
        if let Err(error) = write_result {
            let _ = fs::remove_file(&part_path);
            return Err(LaunchBoxError::Io(error.to_string()));
        }

        self.save_validators(&response.etag, &response.last_modified);

        self.log_info(
            &format!(
                "LaunchBox database updated ({} bytes in {elapsed_ms} ms)",
                response.body.len()
            ),
            None,
        );
        Ok(self.status())
    }

    /// Deletes the stored archive, validators and partial download files.
    pub fn remove_database(&self) -> Result<(), LaunchBoxError> {
        for path in [self.archive_path(), self.etag_path(), self.part_path()] {
            match fs::remove_file(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(LaunchBoxError::Io(error.to_string())),
            }
        }
        Ok(())
    }

    /// Resolves LaunchBox metadata for the given ROMs of one system.
    pub fn lookup_roms(
        &self,
        system_id: &str,
        roms: &[RomEntry],
    ) -> Result<HashMap<String, LaunchBoxMatch>, LaunchBoxError> {
        let mut matches = HashMap::new();
        if roms.is_empty() {
            return Ok(matches);
        }

        let platform = resolve_platform(system_id)
            .ok_or_else(|| LaunchBoxError::UnsupportedSystem(system_id.to_string()))?;

        let files_by_file_name = self.read_member(FILES_FILE_NAME, |member| {
            parse_files_xml(BufReader::new(member), platform)
        })?;
        let games = self.read_member(ARCHIVE_FILE_NAME, |member| {
            parse_metadata_xml(BufReader::new(member), platform)
        })?;
        if games.is_empty() {
            return Err(LaunchBoxError::InvalidArchive(
                "Metadata.xml contains no games for the platform".to_string(),
            ));
        }
        let indexes = GameIndexes::build(&games, &files_by_file_name);

        let mut matched = 0usize;
        for rom in roms {
            let result = select_game(&indexes, &games, &rom.title);
            if result.is_some() {
                matched += 1;
            }
            if let Some(logger) = &self.logger {
                logger.debug(
                    CATEGORY,
                    &format!("match attempt for rom {}", rom.id),
                    Some(&format!("title: {}; result: {:?}", rom.title, result)),
                );
            }
            let launchbox_match = match result {
                Some((exactness, id)) => LaunchBoxMatch {
                    game: games.get(id.as_str()).cloned(),
                    exactness,
                },
                None => LaunchBoxMatch {
                    game: None,
                    exactness: LookupExactness::Fuzzy(0.0),
                },
            };
            matches.insert(rom.id.clone(), launchbox_match);
        }

        self.log_debug(
            &format!("matched {matched} of {} roms for {}", roms.len(), platform),
            None,
        );
        Ok(matches)
    }

    fn read_member<T>(
        &self,
        name: &str,
        parse: impl FnOnce(&mut dyn Read) -> Result<T, LaunchBoxError>,
    ) -> Result<T, LaunchBoxError> {
        let file = fs::File::open(self.archive_path()).map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => LaunchBoxError::DatabaseMissing,
            _ => LaunchBoxError::Io(error.to_string()),
        })?;
        let mut archive = ZipArchive::new(BufReader::new(file)).map_err(|error| {
            LaunchBoxError::InvalidArchive(format!("could not open Metadata.zip: {error}"))
        })?;
        let mut member = archive.by_name(name).map_err(|error| {
            LaunchBoxError::InvalidArchive(format!("member {name} is missing: {error}"))
        })?;
        parse(&mut member)
    }

    fn read_validators(&self) -> Option<(String, String)> {
        let text = fs::read_to_string(self.etag_path()).ok()?;
        let mut lines = text.lines();
        let etag = lines.next().unwrap_or("").trim().to_string();
        let last_modified = lines.next().unwrap_or("").trim().to_string();
        Some((etag, last_modified))
    }

    fn save_validators(&self, etag: &Option<String>, last_modified: &Option<String>) {
        if etag.is_none() && last_modified.is_none() {
            return;
        }
        let etag = etag.clone().unwrap_or_default();
        let last_modified = last_modified.clone().unwrap_or_default();
        let content = format!("{etag}\n{last_modified}\n");
        let result = fs::write(self.etag_path(), content);
        if result.is_err() {
            self.log_warn("Could not save LaunchBox database validators", None);
        }
    }

    /// Downloads an image with retries, rate limiting and a size cap.
    pub fn download_image(&self, url: &str, max_bytes: u64) -> Result<Vec<u8>, LaunchBoxError> {
        if !url.starts_with(IMAGE_BASE_URL) {
            return Err(LaunchBoxError::ImageDownload(
                "image URL is not a LaunchBox image URL".to_string(),
            ));
        }

        let mut last_error = LaunchBoxError::ImageDownload("image request failed".to_string());
        for attempt in 0..IMAGE_MAX_ATTEMPTS {
            self.throttle_image_requests();

            match self.transport.get(url, &[]) {
                Ok(response) => {
                    if (200..300).contains(&response.status) {
                        if response.body.len() as u64 > max_bytes {
                            self.log_debug(
                                &format!(
                                    "LaunchBox image rejected: {} bytes exceeds {} byte cap",
                                    response.body.len(),
                                    max_bytes
                                ),
                                None,
                            );
                            return Err(LaunchBoxError::ImageTooLarge);
                        }
                        self.log_debug(
                            &format!("Downloaded LaunchBox image ({} bytes)", response.body.len()),
                            None,
                        );
                        return Ok(response.body);
                    }
                    if response.status == 429 || response.status >= 500 {
                        last_error = LaunchBoxError::ImageDownload(format!(
                            "image request failed (HTTP {})",
                            response.status
                        ));
                        self.wait_image_backoff(attempt, response.retry_after_secs);
                        continue;
                    }
                    return Err(LaunchBoxError::ImageDownload(format!(
                        "image request failed (HTTP {})",
                        response.status
                    )));
                }
                Err(error) => {
                    last_error = LaunchBoxError::ImageDownload(error.message.clone());
                    self.wait_image_backoff(attempt, None);
                }
            }
        }

        Err(last_error)
    }

    fn throttle_image_requests(&self) {
        let mut last = self
            .last_image_request_ms
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let now = self.clock.now_epoch_ms();
        if *last != 0 {
            let elapsed = now.saturating_sub(*last);
            if elapsed < IMAGE_REQUEST_INTERVAL_MS {
                self.clock.sleep_ms(IMAGE_REQUEST_INTERVAL_MS - elapsed);
            }
        }
        *last = self.clock.now_epoch_ms();
    }

    fn wait_image_backoff(&self, attempt: u32, retry_after_secs: Option<u64>) {
        if attempt + 1 >= IMAGE_MAX_ATTEMPTS {
            return;
        }
        let backoff_ms = IMAGE_RETRY_BACKOFF_MS
            .get(attempt as usize)
            .copied()
            .unwrap_or(IMAGE_RETRY_BACKOFF_MS[2]);
        let wait_ms = retry_after_secs
            .map(|secs| secs.saturating_mul(1000).max(backoff_ms))
            .unwrap_or(backoff_ms);
        self.clock.sleep_ms(wait_ms);
    }

    fn log_debug(&self, message: &str, details: Option<&str>) {
        if let Some(logger) = &self.logger {
            logger.debug(CATEGORY, message, details);
        }
    }

    fn log_info(&self, message: &str, details: Option<&str>) {
        if let Some(logger) = &self.logger {
            logger.info(CATEGORY, message, details);
        }
    }

    fn log_warn(&self, message: &str, details: Option<&str>) {
        if let Some(logger) = &self.logger {
            logger.warn(CATEGORY, message, details);
        }
    }

    fn log_error(&self, message: &str, details: Option<&str>) {
        if let Some(logger) = &self.logger {
            logger.error(CATEGORY, message, details);
        }
    }
}

fn is_server_side_retryable(status: u16) -> bool {
    status == 429 || (500..600).contains(&status)
}

/// Checks that the archive can be opened and contains the required members.
fn validate_archive(body: &[u8]) -> Result<(), LaunchBoxError> {
    let cursor = std::io::Cursor::new(body);
    let archive = ZipArchive::new(cursor).map_err(|error| {
        LaunchBoxError::InvalidArchive(format!("could not open Metadata.zip: {error}"))
    })?;
    let mut names = HashSet::new();
    for name in archive.file_names() {
        names.insert(name.to_string());
    }
    if !names.contains(ARCHIVE_FILE_NAME) || !names.contains(FILES_FILE_NAME) {
        return Err(LaunchBoxError::InvalidArchive(format!(
            "archive is missing required members ({ARCHIVE_FILE_NAME}, {FILES_FILE_NAME})"
        )));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Title normalization and matching
// ---------------------------------------------------------------------------

/// Normalizes a title for comparison: lowercases, removes parenthetical and
/// bracket groups (regions, versions, dumps), replaces punctuation and
/// underscores with spaces, and collapses whitespace.
pub fn normalize_title(title: &str) -> String {
    let lowered = title.to_lowercase();
    let stripped = strip_groups(&lowered);
    let spaced = stripped
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect::<String>();
    spaced.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn strip_groups(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut paren_depth = 0usize;
    let mut bracket_depth = 0usize;
    for c in text.chars() {
        match c {
            '(' => paren_depth += 1,
            ')' => {
                paren_depth = paren_depth.saturating_sub(1);
            }
            '[' => bracket_depth += 1,
            ']' => {
                bracket_depth = bracket_depth.saturating_sub(1);
            }
            _ if paren_depth > 0 || bracket_depth > 0 => {}
            _ => out.push(c),
        }
    }
    out
}

/// Best token similarity between two normalized titles: the maximum of the
/// Jaccard index and the containment coefficient of their token sets.
fn token_similarity(a: &str, b: &str) -> f32 {
    let tokens_a: HashSet<&str> = a.split_whitespace().collect();
    let tokens_b: HashSet<&str> = b.split_whitespace().collect();
    if tokens_a.is_empty() || tokens_b.is_empty() {
        return 0.0;
    }
    let intersection = tokens_a.intersection(&tokens_b).count();
    if intersection == 0 {
        return 0.0;
    }
    let union = tokens_a.union(&tokens_b).count();
    let jaccard = intersection as f32 / union as f32;
    let containment = intersection as f32 / tokens_a.len().min(tokens_b.len()) as f32;
    jaccard.max(containment)
}

const FUZZY_MIN_SCORE: f32 = 0.6;

struct GameIndexes {
    /// Lowercased exact name -> database ids.
    exact_names: HashMap<String, Vec<String>>,
    /// Lowercased exact alternate name -> database ids.
    exact_alt_names: HashMap<String, Vec<String>>,
    /// Normalized name (game name, alternate name or Files.xml game name) -> database ids.
    normalized: HashMap<String, Vec<String>>,
    /// Lowercased Files.xml FileName -> database ids of the mapped game.
    file_names: HashMap<String, Vec<String>>,
}

impl GameIndexes {
    fn build(
        games: &BTreeMap<String, LaunchBoxGame>,
        files_by_file_name: &HashMap<String, String>,
    ) -> Self {
        let mut exact_names: HashMap<String, Vec<String>> = HashMap::new();
        let mut exact_alt_names: HashMap<String, Vec<String>> = HashMap::new();
        let mut normalized: HashMap<String, Vec<String>> = HashMap::new();

        for (id, game) in games {
            push_entry(&mut exact_names, game.name.to_lowercase(), id);
            push_entry(&mut normalized, normalize_title(&game.name), id);
            for alternate in &game.alternate_names {
                push_entry(&mut exact_alt_names, alternate.to_lowercase(), id);
                push_entry(&mut normalized, normalize_title(alternate), id);
            }
        }

        // Files.xml maps ROM file names to game names; resolve those game
        // names against the collected games (exact first, then normalized).
        let mut file_names: HashMap<String, Vec<String>> = HashMap::new();
        for (file_name, game_name) in files_by_file_name {
            let lowered_name = game_name.to_lowercase();
            let mut ids = exact_names.get(&lowered_name).cloned().unwrap_or_default();
            if ids.is_empty()
                && let Some(found) = normalized.get(&normalize_title(game_name))
            {
                ids = found.clone();
            }
            for id in ids {
                push_entry(&mut file_names, file_name.to_lowercase(), id);
            }
        }

        Self {
            exact_names,
            exact_alt_names,
            normalized,
            file_names,
        }
    }
}

fn push_entry(
    index: &mut HashMap<String, Vec<String>>,
    key: impl Into<String>,
    id: impl Into<String>,
) {
    let key = key.into();
    if key.trim().is_empty() {
        return;
    }
    let ids = index.entry(key).or_default();
    let id = id.into();
    if !ids.contains(&id) {
        ids.push(id);
    }
}

fn database_id_key(id: &str) -> u64 {
    id.trim().parse::<u64>().unwrap_or(u64::MAX)
}

/// Chooses the deterministic winner among equally-ranked candidates.
fn choose_deterministic(ids: Vec<String>) -> Option<String> {
    ids.into_iter()
        .min_by_key(|id| (database_id_key(id), id.clone()))
}

fn ids_for_exact_name(index: &HashMap<String, Vec<String>>, name: &str) -> Vec<String> {
    index.get(name).cloned().unwrap_or_default()
}

/// Selects the best LaunchBox game for a ROM title: exact name, then
/// normalized comparison, then token similarity. The returned database id is
/// chosen deterministically by DatabaseID.
fn select_game(
    indexes: &GameIndexes,
    games: &BTreeMap<String, LaunchBoxGame>,
    title: &str,
) -> Option<(LookupExactness, String)> {
    let lowered = title.trim().to_lowercase();

    // 1. Exact: Files.xml FileName, game name or alternate name.
    let mut exact_ids = Vec::new();
    if let Some(ids) = indexes.file_names.get(&lowered) {
        exact_ids.extend(ids.iter().cloned());
    }
    exact_ids.extend(ids_for_exact_name(&indexes.exact_names, &lowered));
    exact_ids.extend(ids_for_exact_name(&indexes.exact_alt_names, &lowered));
    let exact_ids = dedupe_ids(exact_ids);
    if !exact_ids.is_empty() {
        if exact_ids.len() == 1 {
            return Some((LookupExactness::Exact, exact_ids.into_iter().next()?));
        }
        return choose_deterministic(exact_ids).map(|id| (LookupExactness::Ambiguous, id));
    }

    // 2. Normalized comparison.
    let normalized = normalize_title(title);
    if !normalized.is_empty()
        && let Some(ids) = indexes.normalized.get(&normalized)
    {
        let ids = dedupe_ids(ids.clone());
        if ids.len() == 1 {
            return Some((LookupExactness::Normalized, ids.into_iter().next()?));
        }
        if !ids.is_empty() {
            return choose_deterministic(ids).map(|id| (LookupExactness::Ambiguous, id));
        }
    }

    // 3. Token similarity fallback.
    let mut best: Option<(f32, String)> = None;
    for (id, game) in games {
        let mut score = token_similarity(&normalized, &normalize_title(&game.name));
        for alternate in &game.alternate_names {
            score = score.max(token_similarity(&normalized, &normalize_title(alternate)));
        }
        if score < FUZZY_MIN_SCORE {
            continue;
        }
        let take = match &best {
            None => true,
            Some((best_score, best_id)) => {
                score > *best_score
                    || (score == *best_score
                        && (database_id_key(id), id.clone())
                            < (database_id_key(best_id), best_id.clone()))
            }
        };
        if take {
            best = Some((score, id.clone()));
        }
    }

    best.map(|(score, id)| (LookupExactness::Fuzzy(score), id))
}

fn dedupe_ids(ids: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    ids.into_iter()
        .filter(|id| seen.insert(id.clone()))
        .collect()
}

// ---------------------------------------------------------------------------
// Streaming XML parsing
// ---------------------------------------------------------------------------

/// Parses `Files.xml` streaming, keeping only entries of `platform`:
/// lowercased FileName -> GameName.
fn parse_files_xml<R: BufRead>(
    reader: R,
    platform: &str,
) -> Result<HashMap<String, String>, LaunchBoxError> {
    // Reader-level trimming is intentionally left off: it would also trim the
    // individual text events the reader splits around entity references,
    // losing the surrounding whitespace. Field values are trimmed on finalize.
    let mut xml = Reader::from_reader(reader);

    let mut mapping = HashMap::new();
    let mut in_file = false;
    let mut current_field: Option<String> = None;
    let mut platform_value = String::new();
    let mut file_name = String::new();
    let mut game_name = String::new();
    let mut text = String::new();
    let mut buffer = Vec::with_capacity(READ_BUFFER_BYTES);

    loop {
        let event = xml.read_event_into(&mut buffer).map_err(|error| {
            LaunchBoxError::InvalidArchive(format!("Files.xml is malformed: {error}"))
        })?;
        match event {
            Event::Start(start) => {
                let name = element_name(start.name())?;
                match name {
                    "File" if !in_file => {
                        in_file = true;
                        platform_value.clear();
                        file_name.clear();
                        game_name.clear();
                    }
                    "Platform" if in_file && current_field.is_none() => {
                        current_field = Some("Platform".to_string());
                        text.clear();
                    }
                    "FileName" if in_file && current_field.is_none() => {
                        current_field = Some("FileName".to_string());
                        text.clear();
                    }
                    "GameName" if in_file && current_field.is_none() => {
                        current_field = Some("GameName".to_string());
                        text.clear();
                    }
                    _ => {}
                }
            }
            Event::Empty(start) => {
                let name = element_name(start.name())?;
                if in_file && current_field.is_none() {
                    match name {
                        "Platform" => platform_value = String::new(),
                        "FileName" => file_name = String::new(),
                        "GameName" => game_name = String::new(),
                        _ => {}
                    }
                }
            }
            Event::Text(text_event) => {
                if current_field.is_some() {
                    let content = text_event.xml_content().map_err(|_| {
                        LaunchBoxError::InvalidArchive(
                            "Files.xml has invalid text encoding".to_string(),
                        )
                    })?;
                    text.push_str(&content);
                }
            }
            Event::CData(data) => {
                if current_field.is_some() {
                    let content = data.xml_content().map_err(|_| {
                        LaunchBoxError::InvalidArchive(
                            "Files.xml has invalid text encoding".to_string(),
                        )
                    })?;
                    text.push_str(&content);
                }
            }
            Event::GeneralRef(reference) => {
                if current_field.is_some() {
                    append_reference(&reference, &mut text);
                }
            }
            Event::End(end) => {
                let name = element_name(end.name())?;
                if current_field.as_deref() == Some(name) {
                    let value = text.trim().to_string();
                    match name {
                        "Platform" => platform_value = value,
                        "FileName" => file_name = value,
                        "GameName" => game_name = value,
                        _ => {}
                    }
                    current_field = None;
                    text.clear();
                } else if name == "File" && in_file {
                    in_file = false;
                    if platform_value == platform && !file_name.is_empty() && !game_name.is_empty()
                    {
                        mapping.insert(file_name.to_lowercase(), game_name.clone());
                    }
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buffer.clear();
    }

    Ok(mapping)
}

/// Parses `Metadata.xml` streaming: collects `<Game>` records of `platform`
/// by DatabaseID, then attaches `<GameAlternateName>` and `<GameImage>`
/// records whose DatabaseID refers to a collected game. Unrelated records are
/// discarded as they are read, so the 531 MB file is never held in memory.
fn parse_metadata_xml<R: BufRead>(
    reader: R,
    platform: &str,
) -> Result<BTreeMap<String, LaunchBoxGame>, LaunchBoxError> {
    let mut xml = Reader::from_reader(reader);

    let mut games: BTreeMap<String, LaunchBoxGame> = BTreeMap::new();
    let mut record: Option<RecordKind> = None;
    let mut fields: HashMap<&'static str, String> = HashMap::new();
    let mut current_field: Option<&'static str> = None;
    let mut text = String::new();
    let mut buffer = Vec::with_capacity(READ_BUFFER_BYTES);

    loop {
        let event = xml.read_event_into(&mut buffer).map_err(|error| {
            LaunchBoxError::InvalidArchive(format!("Metadata.xml is malformed: {error}"))
        })?;
        match event {
            Event::Start(start) => {
                let name = element_name(start.name())?;
                if record.is_none() {
                    match name {
                        "Game" => record = Some(RecordKind::Game),
                        "GameAlternateName" => record = Some(RecordKind::Alternate),
                        "GameImage" => record = Some(RecordKind::Image),
                        _ => {}
                    }
                    if record.is_some() {
                        fields.clear();
                        current_field = None;
                        text.clear();
                    }
                } else if current_field.is_none()
                    && let Some(field) = game_field_name(name)
                {
                    current_field = Some(field);
                    text.clear();
                }
            }
            Event::Empty(start) => {
                let name = element_name(start.name())?;
                if record.is_some()
                    && current_field.is_none()
                    && let Some(field) = game_field_name(name)
                {
                    fields.insert(field, String::new());
                }
            }
            Event::Text(text_event) => {
                if current_field.is_some() {
                    let content = text_event.xml_content().map_err(|_| {
                        LaunchBoxError::InvalidArchive(
                            "Metadata.xml has invalid text encoding".to_string(),
                        )
                    })?;
                    text.push_str(&content);
                }
            }
            Event::CData(data) => {
                if current_field.is_some() {
                    let content = data.xml_content().map_err(|_| {
                        LaunchBoxError::InvalidArchive(
                            "Metadata.xml has invalid text encoding".to_string(),
                        )
                    })?;
                    text.push_str(&content);
                }
            }
            Event::GeneralRef(reference) => {
                if current_field.is_some() {
                    append_reference(&reference, &mut text);
                }
            }
            Event::End(end) => {
                let name = element_name(end.name())?;
                if let Some(field) = current_field
                    && field == name
                {
                    fields.insert(field, text.trim().to_string());
                    current_field = None;
                    text.clear();
                } else if record.as_ref().is_some_and(|kind| kind.end_tag() == name)
                    && let Some(kind) = record.take()
                {
                    finalize_record(kind, &fields, platform, &mut games);
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buffer.clear();
    }

    Ok(games)
}

const READ_BUFFER_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy)]
enum RecordKind {
    Game,
    Alternate,
    Image,
}

impl RecordKind {
    fn end_tag(self) -> &'static str {
        match self {
            RecordKind::Game => "Game",
            RecordKind::Alternate => "GameAlternateName",
            RecordKind::Image => "GameImage",
        }
    }
}

/// Maps Metadata.xml element names to the field slots we keep. Unknown or
/// unused fields return `None` so their text is skipped entirely.
fn game_field_name(name: &str) -> Option<&'static str> {
    match name {
        "Name" => Some("Name"),
        "ReleaseDate" => Some("ReleaseDate"),
        "ReleaseYear" => Some("ReleaseYear"),
        "Overview" => Some("Overview"),
        "MaxPlayers" => Some("MaxPlayers"),
        "Cooperative" => Some("Cooperative"),
        "DatabaseID" => Some("DatabaseID"),
        "CommunityRating" => Some("CommunityRating"),
        "Genres" => Some("Genres"),
        "Developer" => Some("Developer"),
        "Publisher" => Some("Publisher"),
        "Platform" => Some("Platform"),
        "ESRB" => Some("ESRB"),
        "WikipediaURL" => Some("WikipediaURL"),
        "SteamAppId" => Some("SteamAppId"),
        "VideoURL" => Some("VideoURL"),
        "AlternateName" => Some("AlternateName"),
        "Region" => Some("Region"),
        "FileName" => Some("FileName"),
        "Type" => Some("Type"),
        "CRC32" => Some("CRC32"),
        _ => None,
    }
}

fn finalize_record(
    kind: RecordKind,
    fields: &HashMap<&'static str, String>,
    platform: &str,
    games: &mut BTreeMap<String, LaunchBoxGame>,
) {
    match kind {
        RecordKind::Game => {
            let database_id = fields
                .get("DatabaseID")
                .map(|value| value.as_str())
                .unwrap_or("")
                .trim();
            let game_platform = fields
                .get("Platform")
                .map(|value| value.as_str())
                .unwrap_or("")
                .trim();
            if database_id.is_empty() || game_platform != platform {
                return;
            }
            if games.contains_key(database_id) {
                return;
            }
            let optional = |field: &str| {
                fields
                    .get(field)
                    .map(|value| value.trim())
                    .filter(|value| !value.is_empty())
                    .map(str::to_string)
            };
            games.insert(
                database_id.to_string(),
                LaunchBoxGame {
                    database_id: database_id.to_string(),
                    name: fields
                        .get("Name")
                        .map(|value| value.trim().to_string())
                        .unwrap_or_default(),
                    platform: game_platform.to_string(),
                    overview: optional("Overview"),
                    release_date: optional("ReleaseDate"),
                    release_year: optional("ReleaseYear"),
                    developer: optional("Developer"),
                    publisher: optional("Publisher"),
                    genres: optional("Genres"),
                    max_players: optional("MaxPlayers"),
                    cooperative: fields
                        .get("Cooperative")
                        .map(|value| value.trim().eq_ignore_ascii_case("true"))
                        .unwrap_or(false),
                    community_rating: fields
                        .get("CommunityRating")
                        .and_then(|value| value.trim().parse::<f64>().ok()),
                    esrb: optional("ESRB"),
                    wikipedia_url: optional("WikipediaURL"),
                    steam_app_id: optional("SteamAppId"),
                    video_url: optional("VideoURL"),
                    alternate_names: Vec::new(),
                    images: Vec::new(),
                },
            );
        }
        RecordKind::Alternate => {
            let database_id = fields
                .get("DatabaseID")
                .map(|value| value.as_str())
                .unwrap_or("")
                .trim();
            let alternate = fields
                .get("AlternateName")
                .map(|value| value.trim().to_string())
                .unwrap_or_default();
            if let Some(game) = games.get_mut(database_id)
                && !alternate.is_empty()
                && !game.alternate_names.contains(&alternate)
            {
                game.alternate_names.push(alternate);
            }
        }
        RecordKind::Image => {
            let database_id = fields
                .get("DatabaseID")
                .map(|value| value.as_str())
                .unwrap_or("")
                .trim();
            let file_name = fields
                .get("FileName")
                .map(|value| value.trim().to_string())
                .unwrap_or_default();
            if file_name.is_empty() {
                return;
            }
            if let Some(game) = games.get_mut(database_id) {
                game.images.push(LaunchBoxImage {
                    file_name,
                    image_type: fields
                        .get("Type")
                        .map(|value| value.trim().to_string())
                        .unwrap_or_default(),
                    region: fields
                        .get("Region")
                        .map(|value| value.trim().to_string())
                        .unwrap_or_default(),
                    crc32: fields
                        .get("CRC32")
                        .map(|value| value.trim())
                        .filter(|value| !value.is_empty())
                        .map(str::to_string),
                });
            }
        }
    }
}

fn element_name(qname: quick_xml::name::QName<'_>) -> Result<&str, LaunchBoxError> {
    str::from_utf8(qname.into_inner())
        .map_err(|_| LaunchBoxError::InvalidArchive("XML element name is not UTF-8".to_string()))
}

/// Appends the resolved value of an entity reference (`&amp;`, `&#233;`).
/// Unknown named entities are ignored rather than failing the whole database.
fn append_reference(reference: &quick_xml::events::BytesRef<'_>, text: &mut String) {
    let raw = match reference.xml_content() {
        Ok(content) => content.into_owned(),
        Err(_) => return,
    };
    if let Some(hex_digits) = raw.strip_prefix("#x").or_else(|| raw.strip_prefix("#X")) {
        push_char_ref(hex_digits, 16, text);
        return;
    }
    if let Some(digits) = raw.strip_prefix('#') {
        push_char_ref(digits, 10, text);
        return;
    }
    if let Some(value) = resolve_predefined_entity(&raw) {
        text.push_str(value);
    }
}

fn push_char_ref(digits: &str, radix: u32, text: &mut String) {
    if let Ok(code) = u32::from_str_radix(digits, radix)
        && let Some(c) = char::from_u32(code)
    {
        text.push(c);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_platform_matches_case_insensitively() {
        assert_eq!(resolve_platform("gba"), Some("Nintendo Game Boy Advance"));
        assert_eq!(resolve_platform("GBA"), Some("Nintendo Game Boy Advance"));
        assert_eq!(resolve_platform("MegaDrive"), Some("Sega Genesis"));
        assert_eq!(resolve_platform(" CPS1 "), Some("Arcade"));
        assert_eq!(resolve_platform("alg"), None);
        assert_eq!(resolve_platform("easyrpg"), None);
        assert_eq!(resolve_platform("unknown"), None);
    }

    #[test]
    fn normalize_title_strips_groups_punctuation_and_case() {
        assert_eq!(
            normalize_title("Advance Wars 2 - Black Hole Rising (USA, Australia)"),
            "advance wars 2 black hole rising"
        );
        assert_eq!(normalize_title("Game [b] [T+Eng]"), "game");
        assert_eq!(
            normalize_title("Sonic_the_Hedgehog.txt!"),
            "sonic the hedgehog txt"
        );
        assert_eq!(normalize_title("  Multiple   Spaces  "), "multiple spaces");
        // Unbalanced groups are dropped to the end of the title.
        assert_eq!(normalize_title("Broken (Unclosed Title"), "broken");
    }

    #[test]
    fn token_similarity_matches_expected_ranges() {
        assert!(token_similarity("sonic the hedgehog", "sonic the hedgehog 2") >= 0.6);
        assert!(token_similarity("sonic the hedgehog", "mario kart") < 0.2);
        assert_eq!(token_similarity("", "something"), 0.0);
    }
}
