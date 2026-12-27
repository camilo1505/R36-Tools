use std::fmt;
use std::io::Read;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use url::Url;

use crate::logs::Logger;
use crate::scraper_cache::{LookupSource, ScraperCache, ScraperCacheEntry, cache_key};

pub const DEFAULT_BASE_URL: &str = "https://api.screenscraper.fr/api2";
pub const DEFAULT_MIN_INTERVAL_MS: u64 = 1000;
pub const DEFAULT_MAX_ATTEMPTS: u32 = 4;
pub const DEFAULT_RETRY_BASE_MS: u64 = 500;
pub const DEFAULT_CACHE_TTL_MS: u64 = 30 * 24 * 60 * 60 * 1000;
pub const MAX_VIDEO_DOWNLOAD_BYTES: u64 = 200 * 1024 * 1024;
pub const MAX_IMAGE_DOWNLOAD_BYTES: u64 = 20 * 1024 * 1024;
pub const DEVID_ENV_VAR: &str = "R36TOOLS_SCREENSCRAPER_DEVID";
pub const DEVPASSWORD_ENV_VAR: &str = "R36TOOLS_SCREENSCRAPER_DEVPASSWORD";

const SOFT_NAME: &str = "R36Tools";
const CATEGORY: &str = "screenscraper";
const STALE_CACHE_WARNING: &str = "Using cached ScreenScraper data after a network error";

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct ScraperCredentials {
    pub username: String,
    pub password: String,
    pub dev_id: Option<String>,
    pub dev_password: Option<String>,
}

impl ScraperCredentials {
    pub fn new(
        username: impl Into<String>,
        password: impl Into<String>,
        dev_id: Option<String>,
        dev_password: Option<String>,
    ) -> Self {
        Self {
            username: username.into(),
            password: password.into(),
            dev_id,
            dev_password,
        }
    }

    pub fn is_configured(&self) -> bool {
        !self.username.trim().is_empty() && !self.password.is_empty()
    }
}

impl fmt::Debug for ScraperCredentials {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ScraperCredentials")
            .field("username", &self.username)
            .field("password", &"<redacted>")
            .field("dev_id", &self.dev_id.as_ref().map(|_| "<redacted>"))
            .field(
                "dev_password",
                &self.dev_password.as_ref().map(|_| "<redacted>"),
            )
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScraperMedia {
    pub media_type: String,
    pub url: String,
    pub region: Option<String>,
    pub format: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScraperGame {
    pub id: String,
    pub rom_id: Option<String>,
    pub title: String,
    pub description: Option<String>,
    pub developer: Option<String>,
    pub publisher: Option<String>,
    pub genre: Option<String>,
    pub players: Option<String>,
    pub release_date: Option<String>,
    pub rating: Option<f64>,
    pub region: Option<String>,
    pub media: Vec<ScraperMedia>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub body: Vec<u8>,
    pub retry_after_secs: Option<u64>,
    pub content_type: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpError {
    pub message: String,
}

pub trait HttpTransport: Send + Sync {
    fn get(&self, url: &str) -> std::result::Result<HttpResponse, HttpError>;
}

pub struct UreqTransport {
    agent: ureq::Agent,
}

impl UreqTransport {
    pub fn new_ureq_transport() -> UreqTransport {
        let agent = ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(30))
            .redirects(5)
            .user_agent(SOFT_NAME)
            .build();
        Self { agent }
    }
}

impl Default for UreqTransport {
    fn default() -> Self {
        Self::new_ureq_transport()
    }
}

impl HttpTransport for UreqTransport {
    fn get(&self, url: &str) -> std::result::Result<HttpResponse, HttpError> {
        let response = match self.agent.get(url).call() {
            Ok(response) => response,
            Err(ureq::Error::Status(_status, response)) => response,
            Err(ureq::Error::Transport(transport)) => {
                // Keep the message generic: never echo the URL (it may contain credentials).
                return Err(HttpError {
                    message: format!("network error ({})", transport.kind()),
                });
            }
        };

        let status = response.status();
        let content_type = response.header("content-type").map(str::to_string);
        let retry_after_secs = response
            .header("retry-after")
            .and_then(|value| value.trim().parse::<u64>().ok());

        let mut body = Vec::new();
        response
            .into_reader()
            .read_to_end(&mut body)
            .map_err(|_| HttpError {
                message: "failed to read response body".to_string(),
            })?;

        Ok(HttpResponse {
            status,
            body,
            retry_after_secs,
            content_type,
        })
    }
}

pub trait Clock: Send + Sync {
    fn now_epoch_ms(&self) -> u64;
    fn sleep_ms(&self, ms: u64);
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now_epoch_ms(&self) -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_millis() as u64)
            .unwrap_or(0)
    }

    fn sleep_ms(&self, ms: u64) {
        std::thread::sleep(Duration::from_millis(ms));
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ScrapeError {
    #[error("ScreenScraper credentials are not configured.")]
    NotConfigured,
    #[error(
        "ScreenScraper rejected the credentials. Check the username, password and developer credentials in Settings."
    )]
    Auth,
    #[error("ScreenScraper is rate limiting requests. Try again later.")]
    RateLimited,
    #[error("Could not reach ScreenScraper. Check your network connection.")]
    Network,
    #[error("ScreenScraper returned an invalid response: {0}")]
    InvalidResponse(String),
    #[error("System is not supported by ScreenScraper: {0}")]
    UnsupportedSystem(String),
    #[error("ScreenScraper server error (HTTP {0}).")]
    Server(u16),
    #[error(
        "ScreenScraper developer credentials are not configured. Enter them in Settings or set R36TOOLS_SCREENSCRAPER_DEVID and R36TOOLS_SCREENSCRAPER_DEVPASSWORD."
    )]
    DeveloperCredentialsMissing,
}

impl ScrapeError {
    fn is_fallback_eligible(&self) -> bool {
        matches!(
            self,
            ScrapeError::Network | ScrapeError::RateLimited | ScrapeError::Server(_)
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SystemId {
    local: &'static str,
    scraper: u32,
}

const SYSTEM_IDS: &[SystemId] = &[
    SystemId {
        local: "megadrive",
        scraper: 1,
    },
    SystemId {
        local: "genesis",
        scraper: 1,
    },
    SystemId {
        local: "genh",
        scraper: 1,
    },
    SystemId {
        local: "mastersystem",
        scraper: 2,
    },
    SystemId {
        local: "nes",
        scraper: 3,
    },
    SystemId {
        local: "famicom",
        scraper: 3,
    },
    SystemId {
        local: "snes",
        scraper: 4,
    },
    SystemId {
        local: "sfc",
        scraper: 4,
    },
    SystemId {
        local: "cps1",
        scraper: 6,
    },
    SystemId {
        local: "cps2",
        scraper: 7,
    },
    SystemId {
        local: "cps3",
        scraper: 8,
    },
    SystemId {
        local: "gb",
        scraper: 9,
    },
    SystemId {
        local: "gbc",
        scraper: 10,
    },
    SystemId {
        local: "gba",
        scraper: 12,
    },
    SystemId {
        local: "n64",
        scraper: 14,
    },
    SystemId {
        local: "nds",
        scraper: 15,
    },
    SystemId {
        local: "gamegear",
        scraper: 21,
    },
    SystemId {
        local: "dreamcast",
        scraper: 23,
    },
    SystemId {
        local: "ngp",
        scraper: 25,
    },
    SystemId {
        local: "atarilynx",
        scraper: 28,
    },
    SystemId {
        local: "pcengine",
        scraper: 31,
    },
    SystemId {
        local: "atari5200",
        scraper: 40,
    },
    SystemId {
        local: "atari7800",
        scraper: 41,
    },
    SystemId {
        local: "gameandwatch",
        scraper: 52,
    },
    SystemId {
        local: "psx",
        scraper: 57,
    },
    SystemId {
        local: "psp",
        scraper: 61,
    },
    SystemId {
        local: "ngpc",
        scraper: 82,
    },
    SystemId {
        local: "wolf",
        scraper: 135,
    },
    SystemId {
        local: "neogeo",
        scraper: 142,
    },
    SystemId {
        local: "mame",
        scraper: 230,
    },
    SystemId {
        local: "easyrpg",
        scraper: 231,
    },
];

pub fn resolve_system_id(system_id: &str) -> Option<u32> {
    let normalized = system_id.trim().to_ascii_lowercase();
    SYSTEM_IDS
        .iter()
        .find(|entry| entry.local == normalized)
        .map(|entry| entry.scraper)
}

/// Resolves developer credentials, preferring stored credentials and falling back to
/// the `R36TOOLS_SCREENSCRAPER_DEVID` / `R36TOOLS_SCREENSCRAPER_DEVPASSWORD` pair.
pub fn resolve_developer_credentials(
    credentials: &ScraperCredentials,
    env_lookup: &dyn Fn(&str) -> Option<String>,
) -> Option<(String, String)> {
    if let (Some(dev_id), Some(dev_password)) = (
        credentials.dev_id.as_deref().map(str::trim),
        credentials.dev_password.as_deref().map(str::trim),
    ) && !dev_id.is_empty()
        && !dev_password.is_empty()
    {
        return Some((dev_id.to_string(), dev_password.to_string()));
    }

    let dev_id = env_lookup(DEVID_ENV_VAR)
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    let dev_password = env_lookup(DEVPASSWORD_ENV_VAR)
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    match (dev_id, dev_password) {
        (Some(dev_id), Some(dev_password)) => Some((dev_id, dev_password)),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct LookupResult {
    pub game: Option<ScraperGame>,
    pub source: LookupSource,
    pub warnings: Vec<String>,
}

struct ResolvedCredentials {
    username: String,
    password: String,
    dev_id: String,
    dev_password: String,
}

pub struct ScreenScraperClient {
    cache_dir: std::path::PathBuf,
    transport: Arc<dyn HttpTransport>,
    clock: Arc<dyn Clock>,
    base_url: String,
    min_interval_ms: u64,
    max_attempts: u32,
    retry_base_ms: u64,
    cache_ttl_ms: u64,
    logger: Option<Arc<Logger>>,
    last_request_ms: Mutex<Option<u64>>,
}

impl ScreenScraperClient {
    pub fn new(
        cache_dir: impl Into<std::path::PathBuf>,
        transport: Arc<dyn HttpTransport>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            cache_dir: cache_dir.into(),
            transport,
            clock,
            base_url: DEFAULT_BASE_URL.to_string(),
            min_interval_ms: DEFAULT_MIN_INTERVAL_MS,
            max_attempts: DEFAULT_MAX_ATTEMPTS,
            retry_base_ms: DEFAULT_RETRY_BASE_MS,
            cache_ttl_ms: DEFAULT_CACHE_TTL_MS,
            logger: None,
            last_request_ms: Mutex::new(None),
        }
    }

    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into();
        self
    }

    pub fn with_min_interval_ms(mut self, min_interval_ms: u64) -> Self {
        self.min_interval_ms = min_interval_ms;
        self
    }

    pub fn with_max_attempts(mut self, max_attempts: u32) -> Self {
        self.max_attempts = max_attempts.max(1);
        self
    }

    pub fn with_retry_base_ms(mut self, retry_base_ms: u64) -> Self {
        self.retry_base_ms = retry_base_ms;
        self
    }

    pub fn with_cache_ttl_ms(mut self, cache_ttl_ms: u64) -> Self {
        self.cache_ttl_ms = cache_ttl_ms;
        self
    }

    pub fn with_logger(mut self, logger: Arc<Logger>) -> Self {
        self.logger = Some(logger);
        self
    }

    fn log_debug(&self, message: &str, details: Option<String>) {
        if let Some(logger) = &self.logger {
            logger.debug(CATEGORY, message, details.as_deref());
        }
    }

    fn log_warn(&self, message: &str, details: Option<String>) {
        if let Some(logger) = &self.logger {
            logger.warn(CATEGORY, message, details.as_deref());
        }
    }

    fn validate_credentials(
        &self,
        credentials: &ScraperCredentials,
    ) -> std::result::Result<ResolvedCredentials, ScrapeError> {
        if !credentials.is_configured() {
            return Err(ScrapeError::NotConfigured);
        }
        let (dev_id, dev_password) =
            resolve_developer_credentials(credentials, &|key| std::env::var(key).ok())
                .ok_or(ScrapeError::DeveloperCredentialsMissing)?;
        Ok(ResolvedCredentials {
            username: credentials.username.trim().to_string(),
            password: credentials.password.clone(),
            dev_id,
            dev_password,
        })
    }

    fn build_url(
        &self,
        endpoint: &str,
        pairs: &[(&str, &str)],
    ) -> std::result::Result<String, ScrapeError> {
        let mut url = Url::parse(&format!(
            "{}/{}",
            self.base_url.trim_end_matches('/'),
            endpoint
        ))
        .map_err(|_| ScrapeError::InvalidResponse("invalid ScreenScraper base URL".to_string()))?;
        {
            let mut query = url.query_pairs_mut();
            for (key, value) in pairs {
                query.append_pair(key, value);
            }
        }
        Ok(url.into())
    }

    fn enforce_rate_limit(&self) {
        let mut last_request = self
            .last_request_ms
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(last_ms) = *last_request {
            let now = self.clock.now_epoch_ms();
            if now >= last_ms && now < last_ms.saturating_add(self.min_interval_ms) {
                let delta = last_ms + self.min_interval_ms - now;
                if delta > 0 {
                    self.log_debug(
                        "ScreenScraper rate limit wait",
                        Some(format!("delay_ms={delta}")),
                    );
                    self.clock.sleep_ms(delta);
                }
            }
        }
        *last_request = Some(self.clock.now_epoch_ms());
    }

    fn sleep_before_retry(&self, attempt: u32, retry_after_secs: Option<u64>) {
        let exponential = self
            .retry_base_ms
            .saturating_mul(1u64 << (attempt - 1).min(31));
        let retry_after = retry_after_secs.unwrap_or(0).saturating_mul(1000);
        let delay = retry_after.max(exponential);
        self.log_warn(
            "ScreenScraper request failed, retrying",
            Some(format!("attempt={attempt} delay_ms={delay}")),
        );
        self.clock.sleep_ms(delay);
    }

    fn send_with_retries(&self, url: &str) -> std::result::Result<HttpResponse, ScrapeError> {
        for attempt in 1..=self.max_attempts {
            self.enforce_rate_limit();
            match self.transport.get(url) {
                Ok(response) => {
                    let status = response.status;
                    if (200..400).contains(&status) || status == 404 {
                        return Ok(response);
                    }
                    if status == 401 || status == 403 {
                        return Err(ScrapeError::Auth);
                    }
                    if status == 429 {
                        self.log_warn("ScreenScraper is rate limiting requests", None);
                        if attempt == self.max_attempts {
                            return Err(ScrapeError::RateLimited);
                        }
                        self.sleep_before_retry(attempt, response.retry_after_secs);
                    } else if status >= 500 {
                        if attempt == self.max_attempts {
                            return Err(ScrapeError::Server(status));
                        }
                        self.sleep_before_retry(attempt, response.retry_after_secs);
                    } else {
                        // Other client errors (400, 402, 405-499) are terminal: no retry, no sleep.
                        return Err(ScrapeError::InvalidResponse(format!("HTTP {status}")));
                    }
                }
                Err(_) => {
                    if attempt == self.max_attempts {
                        return Err(ScrapeError::Network);
                    }
                    self.sleep_before_retry(attempt, None);
                }
            }
        }
        Err(ScrapeError::Network)
    }

    pub fn lookup(
        &self,
        credentials: &ScraperCredentials,
        system_id: &str,
        rom_filename: &str,
        rom_size: u64,
        refresh: bool,
    ) -> std::result::Result<LookupResult, ScrapeError> {
        let scraper_system_id = resolve_system_id(system_id)
            .ok_or_else(|| ScrapeError::UnsupportedSystem(system_id.to_string()))?;
        let resolved = self.validate_credentials(credentials)?;

        let cache = ScraperCache::new(&self.cache_dir);
        let key = cache_key(system_id, scraper_system_id, rom_filename, rom_size);

        if !refresh
            && let Some(entry) = cache.read(&key)
            && self.entry_is_fresh(&entry)
        {
            self.log_debug(
                "ScreenScraper cache hit",
                Some(format!("system={system_id}")),
            );
            return Ok(LookupResult {
                game: entry.game,
                source: LookupSource::Cache,
                warnings: Vec::new(),
            });
        }
        self.log_debug(
            "ScreenScraper cache miss",
            Some(format!("system={system_id}")),
        );

        let scraper_system_text = scraper_system_id.to_string();
        let rom_size_text = rom_size.to_string();
        let url = self.build_url(
            "jeuInfos.php",
            &[
                ("devid", &resolved.dev_id),
                ("devpassword", &resolved.dev_password),
                ("softname", SOFT_NAME),
                ("output", "json"),
                ("ssid", &resolved.username),
                ("sspassword", &resolved.password),
                ("systemeid", &scraper_system_text),
                ("romnom", rom_filename),
                ("romtaille", &rom_size_text),
            ],
        )?;

        match self.send_with_retries(&url) {
            Ok(response) => {
                if response.status == 404 {
                    return Ok(LookupResult {
                        game: None,
                        source: LookupSource::Network,
                        warnings: Vec::new(),
                    });
                }
                let text = String::from_utf8_lossy(&response.body);
                let value: serde_json::Value = serde_json::from_str(&text).map_err(|error| {
                    ScrapeError::InvalidResponse(format!("invalid JSON: {error}"))
                })?;
                let game = parse_game(&value);
                if let Some(game) = &game {
                    let entry = ScraperCacheEntry {
                        fetched_at_unix_ms: self.clock.now_epoch_ms(),
                        system_id: system_id.to_string(),
                        scraper_system_id,
                        rom_filename: rom_filename.to_string(),
                        rom_size,
                        game: Some(game.clone()),
                    };
                    let _ = cache.write(&key, &entry);
                }
                self.log_debug(
                    "ScreenScraper lookup succeeded",
                    Some(format!("system={system_id} source=network")),
                );
                Ok(LookupResult {
                    game,
                    source: LookupSource::Network,
                    warnings: Vec::new(),
                })
            }
            Err(error) => {
                if error.is_fallback_eligible()
                    && let Some(entry) = cache.read(&key)
                    && let Some(game) = entry.game
                {
                    self.log_warn(
                        "Falling back to cached ScreenScraper data after a network error",
                        Some(format!("system={system_id}")),
                    );
                    return Ok(LookupResult {
                        game: Some(game),
                        source: LookupSource::StaleCache,
                        warnings: vec![STALE_CACHE_WARNING.to_string()],
                    });
                }
                Err(error)
            }
        }
    }

    fn entry_is_fresh(&self, entry: &ScraperCacheEntry) -> bool {
        entry.fetched_at_unix_ms.saturating_add(self.cache_ttl_ms) > self.clock.now_epoch_ms()
    }

    pub fn test_connection(
        &self,
        credentials: &ScraperCredentials,
    ) -> std::result::Result<String, ScrapeError> {
        let resolved = self.validate_credentials(credentials)?;
        let url = self.build_url(
            "ssuserInfos.php",
            &[
                ("devid", &resolved.dev_id),
                ("devpassword", &resolved.dev_password),
                ("softname", SOFT_NAME),
                ("output", "json"),
                ("ssid", &resolved.username),
                ("sspassword", &resolved.password),
            ],
        )?;
        let response = self.send_with_retries(&url)?;
        if response.status == 404 {
            return Err(ScrapeError::InvalidResponse("not found".to_string()));
        }
        let text = String::from_utf8_lossy(&response.body);
        let value: serde_json::Value = serde_json::from_str(&text)
            .map_err(|error| ScrapeError::InvalidResponse(format!("invalid JSON: {error}")))?;
        let pseudo = value
            .get("response")
            .and_then(|response| response.get("ssuser"))
            .and_then(|ssuser| ssuser.get("pseudo"))
            .and_then(json_text);
        Ok(match pseudo {
            Some(pseudo) if !pseudo.is_empty() => format!("Connected to ScreenScraper as {pseudo}"),
            _ => "ScreenScraper connection successful".to_string(),
        })
    }

    pub fn download(&self, url: &str, max_bytes: u64) -> std::result::Result<Vec<u8>, ScrapeError> {
        let parsed = Url::parse(url)
            .map_err(|_| ScrapeError::InvalidResponse("invalid media URL".to_string()))?;
        if parsed.scheme() != "http" && parsed.scheme() != "https" {
            return Err(ScrapeError::InvalidResponse(
                "unsupported media URL scheme".to_string(),
            ));
        }
        let response = self.send_with_retries(url)?;
        if !(200..300).contains(&response.status) {
            return Err(ScrapeError::InvalidResponse(format!(
                "media request returned HTTP {}",
                response.status
            )));
        }
        if response.body.len() as u64 > max_bytes {
            return Err(ScrapeError::InvalidResponse(format!(
                "media exceeds the {max_bytes} byte limit"
            )));
        }
        Ok(response.body)
    }
}

fn json_text(value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::String(text) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        }
        serde_json::Value::Number(number) => Some(number.to_string()),
        serde_json::Value::Bool(flag) => Some(flag.to_string()),
        serde_json::Value::Object(object) => {
            if let Some(text) = object.get("text").and_then(json_text) {
                return Some(text);
            }
            object.values().find_map(json_text)
        }
        serde_json::Value::Array(items) => items.iter().find_map(json_text),
        serde_json::Value::Null => None,
    }
}

/// Extracts a text value from array/object field forms, preferring regions in the given order.
fn pick_preferred(value: Option<&serde_json::Value>, preferred_keys: &[&str]) -> Option<String> {
    let value = value?;
    let mut candidates: Vec<(String, String)> = Vec::new();
    match value {
        serde_json::Value::Array(items) => {
            for item in items {
                let region = item
                    .get("region")
                    .or_else(|| item.get("langue"))
                    .and_then(json_text)
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                if let Some(text) = item.get("text").and_then(json_text) {
                    candidates.push((region, text));
                }
            }
        }
        serde_json::Value::Object(object) => {
            for (key, sub) in object {
                let text = match sub {
                    serde_json::Value::String(_) | serde_json::Value::Number(_) => json_text(sub),
                    _ => sub.get("text").and_then(json_text),
                };
                if let Some(text) = text {
                    candidates.push((key.to_ascii_lowercase(), text));
                }
            }
        }
        serde_json::Value::String(_) | serde_json::Value::Number(_) => return json_text(value),
        _ => {}
    }

    for preferred in preferred_keys {
        let preferred = preferred.to_ascii_lowercase();
        if let Some((_, text)) = candidates.iter().find(|(region, _)| *region == preferred) {
            return Some(text.clone());
        }
    }
    candidates.into_iter().next().map(|(_, text)| text)
}

/// Extracts the genre name from the ScreenScraper genre shapes:
/// - real API shape: `{"id": "...", "noms": [{"langue": "en", "text": "..."}]}` (also `names`/`nom`)
/// - simple object: `{"text": "..."}`
/// - plain string
///
/// The numeric `id` is never returned as a name.
fn parse_genre(value: Option<&serde_json::Value>) -> Option<String> {
    let value = value?;
    match value {
        serde_json::Value::Array(items) => items.iter().find_map(|item| {
            if let Some(text) = item.as_str().map(str::trim).filter(|text| !text.is_empty()) {
                return Some(text.to_string());
            }
            let names = item
                .get("noms")
                .or_else(|| item.get("names"))
                .or_else(|| item.get("nom"));
            if let Some(names) = names {
                return pick_preferred(Some(names), &["en"]);
            }
            item.get("text").and_then(json_text)
        }),
        serde_json::Value::Object(object) => {
            let names = object
                .get("noms")
                .or_else(|| object.get("names"))
                .or_else(|| object.get("nom"));
            if let Some(names) = names {
                return pick_preferred(Some(names), &["en"]);
            }
            object.get("text").and_then(json_text)
        }
        serde_json::Value::String(_) => json_text(value),
        // A bare number is an id, not a name.
        _ => None,
    }
}

fn parse_rating(value: Option<&serde_json::Value>) -> Option<f64> {
    let text = json_text(value?)?;
    let rating = text.trim().parse::<f64>().ok()?;
    let rating = if rating > 1.0 && rating <= 100.0 {
        rating / 100.0
    } else {
        rating
    };
    Some(rating.clamp(0.0, 1.0))
}

fn parse_medias(value: Option<&serde_json::Value>) -> Vec<ScraperMedia> {
    let mut media = Vec::new();
    let Some(value) = value else {
        return media;
    };
    let entries: Vec<&serde_json::Value> = match value {
        serde_json::Value::Array(items) => items.iter().collect(),
        serde_json::Value::Object(object) => object.values().collect(),
        _ => return media,
    };
    for entry in entries {
        let Some(url) = entry.get("url").and_then(json_text) else {
            continue;
        };
        media.push(ScraperMedia {
            media_type: entry.get("type").and_then(json_text).unwrap_or_default(),
            url,
            region: entry.get("region").and_then(json_text),
            format: entry.get("format").and_then(json_text),
        });
    }
    media
}

pub fn parse_game(root: &serde_json::Value) -> Option<ScraperGame> {
    let jeu = root
        .get("response")
        .and_then(|response| response.get("jeu"))?;
    let id = jeu.get("id").and_then(json_text).unwrap_or_default();

    let title = pick_preferred(
        jeu.get("noms").or_else(|| jeu.get("names")),
        &["us", "eu", "jp", "wor"],
    )
    .unwrap_or_default();
    if title.is_empty() {
        return None;
    }

    let description = pick_preferred(jeu.get("synopsis"), &["en", "fr"]);
    let developer = jeu
        .get("developpeur")
        .or_else(|| jeu.get("developer"))
        .and_then(json_text);
    let publisher = jeu
        .get("editeur")
        .or_else(|| jeu.get("publisher"))
        .and_then(json_text);
    let genre = jeu
        .get("genres")
        .or_else(|| jeu.get("genre"))
        .and_then(|value| parse_genre(Some(value)));
    let players = jeu
        .get("joueurs")
        .or_else(|| jeu.get("players"))
        .and_then(json_text);
    let release_date = pick_preferred(jeu.get("dates"), &["us", "eu", "wor"])
        .or_else(|| jeu.get("releasedate").and_then(json_text));
    let rating = parse_rating(jeu.get("note").or_else(|| jeu.get("rating")));
    let media = parse_medias(jeu.get("medias"));

    Some(ScraperGame {
        id,
        rom_id: jeu.get("romid").and_then(json_text),
        title,
        description,
        developer,
        publisher,
        genre,
        players,
        release_date,
        rating,
        region: jeu.get("region").and_then(json_text),
        media,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn credentials(dev_id: Option<String>, dev_password: Option<String>) -> ScraperCredentials {
        ScraperCredentials {
            username: "user".to_string(),
            password: "secret".to_string(),
            dev_id,
            dev_password,
        }
    }

    fn env_map<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |key: &str| {
            pairs
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, value)| value.to_string())
        }
    }

    #[test]
    fn credentials_debug_never_reveals_secrets() {
        let creds = credentials(
            Some("dev-id-123".to_string()),
            Some("dev-secret".to_string()),
        );
        let rendered = format!("{creds:?}");
        assert!(
            rendered.contains("user"),
            "username stays visible: {rendered}"
        );
        assert!(
            !rendered.contains("secret"),
            "password must be redacted: {rendered}"
        );
        assert!(
            !rendered.contains("dev-id-123"),
            "dev id must be redacted: {rendered}"
        );
        assert!(
            !rendered.contains("dev-secret"),
            "dev password must be redacted: {rendered}"
        );
    }

    #[test]
    fn credentials_serde_roundtrip() {
        let creds = credentials(Some("dev".to_string()), Some("pass".to_string()));
        let json = serde_json::to_string(&creds).unwrap();
        let parsed: ScraperCredentials = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, creds);
        assert_eq!(parsed.password, "secret");
        assert_eq!(parsed.dev_id.as_deref(), Some("dev"));
    }

    #[test]
    fn resolve_system_id_is_case_insensitive_and_supports_aliases() {
        assert_eq!(resolve_system_id("megadrive"), Some(1));
        assert_eq!(resolve_system_id("GENESIS"), Some(1));
        assert_eq!(resolve_system_id(" genh "), Some(1));
        assert_eq!(resolve_system_id("FamiCom"), Some(3));
        assert_eq!(resolve_system_id("sfc"), Some(4));
        assert_eq!(resolve_system_id("wolf"), Some(135));
        assert_eq!(resolve_system_id("neogeo"), Some(142));
        assert_eq!(resolve_system_id("alg"), None);
        assert_eq!(resolve_system_id("not-a-system"), None);
    }

    #[test]
    fn developer_credentials_prefer_stored_values() {
        let creds = credentials(
            Some("stored-id".to_string()),
            Some("stored-pass".to_string()),
        );
        let env_lookup = env_map(&[(DEVID_ENV_VAR, "env-id"), (DEVPASSWORD_ENV_VAR, "env-pass")]);
        assert_eq!(
            resolve_developer_credentials(&creds, &env_lookup),
            Some(("stored-id".to_string(), "stored-pass".to_string()))
        );
    }

    #[test]
    fn developer_credentials_fall_back_to_env_pair() {
        let creds = credentials(None, None);
        let env_lookup = env_map(&[(DEVID_ENV_VAR, "env-id"), (DEVPASSWORD_ENV_VAR, "env-pass")]);
        assert_eq!(
            resolve_developer_credentials(&creds, &env_lookup),
            Some(("env-id".to_string(), "env-pass".to_string()))
        );
    }

    #[test]
    fn developer_credentials_require_complete_pair() {
        let creds = credentials(None, None);
        let half = env_map(&[(DEVID_ENV_VAR, "env-id")]);
        assert_eq!(resolve_developer_credentials(&creds, &half), None);
        let none = env_map(&[]);
        assert_eq!(resolve_developer_credentials(&creds, &none), None);
        let empty_value = env_map(&[(DEVID_ENV_VAR, "  "), (DEVPASSWORD_ENV_VAR, "pass")]);
        assert_eq!(resolve_developer_credentials(&creds, &empty_value), None);

        let only_id = credentials(Some("id".to_string()), None);
        assert_eq!(resolve_developer_credentials(&only_id, &none), None);
    }

    #[test]
    fn parse_genre_prefers_english_in_real_shape() {
        let genres: serde_json::Value = serde_json::from_str(
            r#"[
                {"id": "2560", "noms": [
                    {"langue": "fr", "text": "Plateforme"},
                    {"langue": "en", "text": "Platform"}
                ]},
                {"id": "45", "noms": [{"langue": "en", "text": "Action"}]}
            ]"#,
        )
        .unwrap();
        assert_eq!(parse_genre(Some(&genres)), Some("Platform".to_string()));
    }

    #[test]
    fn parse_genre_falls_back_to_first_language_then_text_then_string() {
        let first_language: serde_json::Value = serde_json::from_str(
            r#"[{"id": "2560", "noms": [{"langue": "fr", "text": "Plateforme"}]}]"#,
        )
        .unwrap();
        assert_eq!(
            parse_genre(Some(&first_language)),
            Some("Plateforme".to_string())
        );

        let names_key: serde_json::Value =
            serde_json::from_str(r#"[{"id": "45", "names": [{"langue": "jp", "text": "RPG"}]}]"#)
                .unwrap();
        assert_eq!(parse_genre(Some(&names_key)), Some("RPG".to_string()));

        let nom_key: serde_json::Value = serde_json::from_str(
            r#"[{"id": "45", "nom": [{"langue": "en", "text": "Beat 'em up"}]}]"#,
        )
        .unwrap();
        assert_eq!(parse_genre(Some(&nom_key)), Some("Beat 'em up".to_string()));

        let text_object: serde_json::Value =
            serde_json::from_str(r#"[{"id": "45", "text": "Action"}]"#).unwrap();
        assert_eq!(parse_genre(Some(&text_object)), Some("Action".to_string()));

        let strings: serde_json::Value =
            serde_json::from_str(r#"["Beat 'em up", "Puzzle"]"#).unwrap();
        assert_eq!(parse_genre(Some(&strings)), Some("Beat 'em up".to_string()));

        let plain_string: serde_json::Value = serde_json::from_str(r#""Platform""#).unwrap();
        assert_eq!(
            parse_genre(Some(&plain_string)),
            Some("Platform".to_string())
        );
    }

    #[test]
    fn parse_genre_never_returns_numeric_id() {
        let id_only: serde_json::Value =
            serde_json::from_str(r#"[{"id": "45"}, {"id": "2560"}]"#).unwrap();
        assert_eq!(parse_genre(Some(&id_only)), None);

        let bare_number: serde_json::Value = serde_json::from_str("45").unwrap();
        assert_eq!(parse_genre(Some(&bare_number)), None);

        let id_object: serde_json::Value = serde_json::from_str(r#"{"id": "45"}"#).unwrap();
        assert_eq!(parse_genre(Some(&id_object)), None);
    }

    #[test]
    fn parse_game_handles_missing_game() {
        let root: serde_json::Value = serde_json::from_str(
            r#"{"header": {"success": "0"}, "response": {"error": "Rom not found"}}"#,
        )
        .unwrap();
        assert_eq!(parse_game(&root), None);
    }

    #[test]
    fn parse_game_extracts_all_fields() {
        let root: serde_json::Value = serde_json::from_str(
            r#"{
                "response": {
                    "jeu": {
                        "id": "112233",
                        "romid": "445566",
                        "noms": [
                            {"region": "jp", "text": "Sonic (Japan)"},
                            {"region": "us", "text": "Sonic the Hedgehog"}
                        ],
                        "synopsis": [
                            {"langue": "fr", "text": "Description française"},
                            {"langue": "en", "text": "Run fast."}
                        ],
                        "developpeur": {"text": "Sonic Team"},
                        "editeur": {"text": "Sega"},
                        "genres": [{"text": "Platform - 2D"}, {"text": "Action"}],
                        "joueurs": "1-2",
                        "dates": [{"region": "us", "text": "23/06/1991"}],
                        "note": "85",
                        "medias": [
                            {"type": "box-2D", "url": "https://cdn/box.png", "region": "us", "format": "png"},
                            {"type": "screenshot", "url": "https://cdn/shot.png", "region": "wor", "format": "png"}
                        ]
                    }
                }
            }"#,
        )
        .unwrap();
        let game = parse_game(&root).expect("game should parse");
        assert_eq!(game.id, "112233");
        assert_eq!(game.rom_id.as_deref(), Some("445566"));
        assert_eq!(game.title, "Sonic the Hedgehog");
        assert_eq!(game.description.as_deref(), Some("Run fast."));
        assert_eq!(game.developer.as_deref(), Some("Sonic Team"));
        assert_eq!(game.publisher.as_deref(), Some("Sega"));
        assert_eq!(game.genre.as_deref(), Some("Platform - 2D"));
        assert_eq!(game.players.as_deref(), Some("1-2"));
        assert_eq!(game.release_date.as_deref(), Some("23/06/1991"));
        assert_eq!(game.rating, Some(0.85));
        assert_eq!(game.media.len(), 2);
        assert_eq!(game.media[0].media_type, "box-2D");
        assert_eq!(game.media[1].url, "https://cdn/shot.png");
    }
}
