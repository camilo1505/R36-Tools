use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use r36_core::credentials::{
    CredentialManager, CredentialSaveOutcome, CredentialStorage, FailingStore, MemoryStore,
    SecretStore,
};
use r36_core::logs::Logger;
use r36_core::scraper_cache::{LookupSource, ScraperCache, cache_key};
use r36_core::screenscraper::{
    Clock, HttpError, HttpResponse, HttpTransport, ScrapeError, ScraperCredentials,
    ScreenScraperClient, parse_game, resolve_system_id,
};

const JEUS_JSON: &str = r#"{
    "header": {"success": "1", "api": "2.0", "service": "jeuInfos.php"},
    "response": {
        "jeu": {
            "id": "112233",
            "romid": "445566",
            "noms": [
                {"region": "jp", "text": "Sonic (Japan)"},
                {"region": "us", "text": "Sonic the Hedgehog"},
                {"region": "eu", "text": "Sonic the Hedgehog (Europe)"}
            ],
            "synopsis": [
                {"langue": "fr", "text": "Description en français"},
                {"langue": "en", "text": "Run fast with a blue hedgehog."}
            ],
            "developpeur": {"text": "Sonic Team"},
            "editeur": {"text": "Sega"},
            "genres": [
                {"id": "2560", "noms": [
                    {"langue": "fr", "text": "Plateforme - 2D"},
                    {"langue": "en", "text": "Platform - 2D"}
                ]},
                {"id": "45", "text": "Action"}
            ],
            "joueurs": "1-2",
            "dates": [
                {"region": "us", "text": "23/06/1991"},
                {"region": "jp", "text": "26/07/1991"}
            ],
            "note": "85",
            "medias": [
                {"type": "box-2D", "url": "https://cdn.screenscraper.test/box.png", "region": "us", "format": "png"},
                {"type": "screenshot", "url": "https://cdn.screenscraper.test/shot.png", "region": "wor", "format": "png"}
            ]
        }
    }
}"#;

const SSUSER_JSON: &str = r#"{
    "header": {"success": "1", "api": "2.0", "service": "ssuserInfos.php"},
    "response": {"ssuser": {"id": "42", "pseudo": "Camilo"}}
}"#;

const SSUSER_NO_PSEUDO_JSON: &str = r#"{"header": {"success": "1"}, "response": {}}"#;

struct FakeTransport {
    responses: Mutex<VecDeque<std::result::Result<HttpResponse, HttpError>>>,
    requests: Mutex<Vec<String>>,
}

impl FakeTransport {
    fn new(responses: Vec<std::result::Result<HttpResponse, HttpError>>) -> Self {
        Self {
            responses: Mutex::new(responses.into()),
            requests: Mutex::new(Vec::new()),
        }
    }

    fn request_count(&self) -> usize {
        self.requests.lock().unwrap().len()
    }

    fn request_urls(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }
}

impl Default for FakeTransport {
    fn default() -> Self {
        Self::new(Vec::new())
    }
}

impl HttpTransport for FakeTransport {
    fn get(&self, url: &str) -> std::result::Result<HttpResponse, HttpError> {
        self.requests.lock().unwrap().push(url.to_string());
        self.responses
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| {
                Err(HttpError {
                    message: "no queued response".to_string(),
                })
            })
    }
}

struct FakeClock {
    now: Mutex<u64>,
    sleeps: Mutex<Vec<u64>>,
}

impl FakeClock {
    fn new() -> Self {
        Self {
            now: Mutex::new(1_000_000),
            sleeps: Mutex::new(Vec::new()),
        }
    }

    fn advance_ms(&self, ms: u64) {
        *self.now.lock().unwrap() += ms;
    }

    fn sleeps(&self) -> Vec<u64> {
        self.sleeps.lock().unwrap().clone()
    }
}

impl Clock for FakeClock {
    fn now_epoch_ms(&self) -> u64 {
        *self.now.lock().unwrap()
    }

    fn sleep_ms(&self, ms: u64) {
        self.sleeps.lock().unwrap().push(ms);
        *self.now.lock().unwrap() += ms;
    }
}

fn http_response(status: u16, body: &str, retry_after_secs: Option<u64>) -> HttpResponse {
    HttpResponse {
        status,
        body: body.as_bytes().to_vec(),
        retry_after_secs,
        content_type: Some("application/json".to_string()),
    }
}

fn ok_response(status: u16, body: &str) -> std::result::Result<HttpResponse, HttpError> {
    Ok(http_response(status, body, None))
}

fn transport_error() -> std::result::Result<HttpResponse, HttpError> {
    Err(HttpError {
        message: "connection failed".to_string(),
    })
}

fn credentials() -> ScraperCredentials {
    ScraperCredentials {
        username: "user".to_string(),
        password: "secret-pass".to_string(),
        dev_id: Some("dev-id".to_string()),
        dev_password: Some("dev-pass".to_string()),
    }
}

fn creds_without_developer() -> ScraperCredentials {
    ScraperCredentials {
        username: "user".to_string(),
        password: "secret-pass".to_string(),
        dev_id: None,
        dev_password: None,
    }
}

fn build_client(
    cache_dir: &std::path::Path,
    transport: Arc<FakeTransport>,
    clock: Arc<FakeClock>,
) -> ScreenScraperClient {
    ScreenScraperClient::new(cache_dir, transport, clock)
        .with_base_url("http://screenscraper.test/api2")
        .with_min_interval_ms(0)
}

fn client_with_logger(
    cache_dir: &std::path::Path,
    transport: Arc<FakeTransport>,
    clock: Arc<FakeClock>,
    logger: Arc<Logger>,
) -> ScreenScraperClient {
    build_client(cache_dir, transport, clock).with_logger(logger)
}

fn query_pairs(url: &str) -> Vec<(String, String)> {
    let parsed = url::Url::parse(url).unwrap();
    parsed
        .query_pairs()
        .into_owned()
        .map(|(key, value)| (key.to_string(), value))
        .collect()
}

fn query_value<'a>(pairs: &'a [(String, String)], key: &str) -> Option<&'a str> {
    pairs
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.as_str())
}

fn assert_no_secrets_in_logs(logger: &Logger) {
    for entry in logger.read_recent(100).unwrap() {
        let rendered = format!(
            "{}|{}|{}",
            entry.message,
            entry.details.as_deref().unwrap_or(""),
            entry.category
        );
        assert!(
            !rendered.contains("secret-pass"),
            "log contains password: {rendered}"
        );
        assert!(
            !rendered.contains("dev-pass"),
            "log contains dev password: {rendered}"
        );
        assert!(
            !rendered.contains("dev-id"),
            "log contains dev id: {rendered}"
        );
        assert!(
            !rendered.contains("jeuInfos.php?"),
            "log must not contain URLs with query strings: {rendered}"
        );
    }
}

#[test]
fn lookup_parses_game_and_sends_expected_query_params() {
    let dir = tempfile::tempdir().unwrap();
    let transport = Arc::new(FakeTransport::new(vec![ok_response(200, JEUS_JSON)]));
    let clock = Arc::new(FakeClock::new());
    let log_dir = tempfile::tempdir().unwrap();
    let logger = Arc::new(Logger::new(log_dir.path(), 1024 * 1024).unwrap());

    let client = client_with_logger(dir.path(), transport.clone(), clock.clone(), logger.clone());
    let result = client
        .lookup(
            &credentials(),
            "megadrive",
            "Sonic the Hedgehog.bin",
            524_288,
            false,
        )
        .unwrap();

    assert_eq!(result.source, LookupSource::Network);
    assert!(result.warnings.is_empty());
    let game = result.game.expect("game should be present");
    assert_eq!(game.id, "112233");
    assert_eq!(game.rom_id.as_deref(), Some("445566"));
    assert_eq!(game.title, "Sonic the Hedgehog");
    assert_eq!(
        game.description.as_deref(),
        Some("Run fast with a blue hedgehog.")
    );
    assert_eq!(game.developer.as_deref(), Some("Sonic Team"));
    assert_eq!(game.publisher.as_deref(), Some("Sega"));
    assert_eq!(game.genre.as_deref(), Some("Platform - 2D"));
    assert_eq!(game.players.as_deref(), Some("1-2"));
    assert_eq!(game.release_date.as_deref(), Some("23/06/1991"));
    assert_eq!(game.rating, Some(0.85));
    assert_eq!(game.media.len(), 2);
    assert_eq!(game.media[0].media_type, "box-2D");
    assert_eq!(game.media[0].region.as_deref(), Some("us"));
    assert_eq!(game.media[1].format.as_deref(), Some("png"));

    let urls = transport.request_urls();
    assert_eq!(urls.len(), 1);
    assert!(urls[0].starts_with("http://screenscraper.test/api2/jeuInfos.php?"));
    let pairs = query_pairs(&urls[0]);
    assert_eq!(query_value(&pairs, "systemeid"), Some("1"));
    assert_eq!(
        query_value(&pairs, "romnom"),
        Some("Sonic the Hedgehog.bin")
    );
    assert_eq!(query_value(&pairs, "romtaille"), Some("524288"));
    assert_eq!(query_value(&pairs, "ssid"), Some("user"));
    assert_eq!(query_value(&pairs, "sspassword"), Some("secret-pass"));
    assert_eq!(query_value(&pairs, "devid"), Some("dev-id"));
    assert_eq!(query_value(&pairs, "devpassword"), Some("dev-pass"));
    assert_eq!(query_value(&pairs, "softname"), Some("R36Tools"));
    assert_eq!(query_value(&pairs, "output"), Some("json"));

    assert_no_secrets_in_logs(&logger);
}

#[test]
fn lookup_enforces_min_interval_between_requests() {
    let dir = tempfile::tempdir().unwrap();
    let transport = Arc::new(FakeTransport::new(vec![
        ok_response(200, JEUS_JSON),
        ok_response(200, JEUS_JSON),
        ok_response(200, JEUS_JSON),
        ok_response(200, JEUS_JSON),
    ]));
    let clock = Arc::new(FakeClock::new());

    let client = ScreenScraperClient::new(dir.path(), transport.clone(), clock.clone())
        .with_base_url("http://screenscraper.test/api2")
        .with_min_interval_ms(1000);

    client
        .lookup(&credentials(), "megadrive", "Sonic.bin", 100, false)
        .unwrap();
    client
        .lookup(&credentials(), "megadrive", "Sonic.bin", 100, true)
        .unwrap();

    assert_eq!(clock.sleeps(), vec![1000]);

    let fast_client = build_client(
        dir.path().join("fast").as_path(),
        transport.clone(),
        clock.clone(),
    );
    fast_client
        .lookup(&credentials(), "nes", "Mario.bin", 100, false)
        .unwrap();
    fast_client
        .lookup(&credentials(), "nes", "Mario.bin", 100, true)
        .unwrap();
    assert_eq!(
        clock.sleeps(),
        vec![1000],
        "min_interval_ms=0 must not sleep"
    );
}

#[test]
fn retry_honors_retry_after_header() {
    let dir = tempfile::tempdir().unwrap();
    let transport = Arc::new(FakeTransport::new(vec![
        Ok(http_response(429, "slow down", Some(2))),
        ok_response(200, JEUS_JSON),
    ]));
    let clock = Arc::new(FakeClock::new());
    let client = build_client(dir.path(), transport.clone(), clock.clone());

    let result = client
        .lookup(&credentials(), "megadrive", "Sonic.bin", 100, false)
        .unwrap();
    assert!(result.game.is_some());
    assert_eq!(transport.request_count(), 2);
    assert_eq!(clock.sleeps(), vec![2000]);
}

#[test]
fn retry_exponential_backoff_on_5xx() {
    let dir = tempfile::tempdir().unwrap();
    let transport = Arc::new(FakeTransport::new(vec![
        ok_response(500, "boom"),
        ok_response(500, "boom"),
        ok_response(200, JEUS_JSON),
    ]));
    let clock = Arc::new(FakeClock::new());
    let client = build_client(dir.path(), transport.clone(), clock.clone()).with_retry_base_ms(500);

    let result = client
        .lookup(&credentials(), "megadrive", "Sonic.bin", 100, false)
        .unwrap();
    assert!(result.game.is_some());
    assert_eq!(transport.request_count(), 3);
    assert_eq!(clock.sleeps(), vec![500, 1000]);
}

#[test]
fn exhausted_5xx_returns_server_error() {
    let dir = tempfile::tempdir().unwrap();
    let transport = Arc::new(FakeTransport::new(vec![
        ok_response(500, "boom"),
        ok_response(500, "boom"),
        ok_response(500, "boom"),
        ok_response(500, "boom"),
    ]));
    let clock = Arc::new(FakeClock::new());
    let client = build_client(dir.path(), transport.clone(), clock.clone()).with_retry_base_ms(500);

    let error = client
        .lookup(&credentials(), "megadrive", "Sonic.bin", 100, false)
        .unwrap_err();
    assert_eq!(error, ScrapeError::Server(500));
    assert_eq!(transport.request_count(), 4);
    assert_eq!(clock.sleeps(), vec![500, 1000, 2000]);
}

#[test]
fn auth_error_does_not_retry() {
    let dir = tempfile::tempdir().unwrap();
    let transport = Arc::new(FakeTransport::new(vec![ok_response(403, "forbidden")]));
    let clock = Arc::new(FakeClock::new());
    let client = build_client(dir.path(), transport.clone(), clock.clone());

    let error = client
        .lookup(&credentials(), "megadrive", "Sonic.bin", 100, false)
        .unwrap_err();
    assert_eq!(error, ScrapeError::Auth);
    assert_eq!(transport.request_count(), 1);
    assert!(clock.sleeps().is_empty());
}

#[test]
fn transport_errors_exhaust_attempts_then_network() {
    let dir = tempfile::tempdir().unwrap();
    let transport = Arc::new(FakeTransport::new(vec![
        transport_error(),
        transport_error(),
        transport_error(),
        transport_error(),
    ]));
    let clock = Arc::new(FakeClock::new());
    let client = build_client(dir.path(), transport.clone(), clock.clone()).with_retry_base_ms(500);

    let error = client
        .lookup(&credentials(), "megadrive", "Sonic.bin", 100, false)
        .unwrap_err();
    assert_eq!(error, ScrapeError::Network);
    assert_eq!(transport.request_count(), 4);
    assert_eq!(clock.sleeps(), vec![500, 1000, 2000]);
}

#[test]
fn missing_developer_credentials_are_rejected_before_request() {
    let dir = tempfile::tempdir().unwrap();
    let transport = Arc::new(FakeTransport::default());
    let clock = Arc::new(FakeClock::new());
    let client = build_client(dir.path(), transport, clock);

    let error = client
        .lookup(
            &creds_without_developer(),
            "megadrive",
            "Sonic.bin",
            100,
            false,
        )
        .unwrap_err();
    assert_eq!(error, ScrapeError::DeveloperCredentialsMissing);

    let empty = ScraperCredentials {
        username: "  ".to_string(),
        password: String::new(),
        dev_id: Some("dev".to_string()),
        dev_password: Some("pass".to_string()),
    };
    assert_eq!(
        client
            .lookup(&empty, "megadrive", "Sonic.bin", 100, false)
            .unwrap_err(),
        ScrapeError::NotConfigured
    );
}

#[test]
fn unsupported_system_is_rejected_before_request() {
    let dir = tempfile::tempdir().unwrap();
    let transport = Arc::new(FakeTransport::default());
    let clock = Arc::new(FakeClock::new());
    let client = build_client(dir.path(), transport, clock);

    let error = client
        .lookup(&credentials(), "alg", "Tomb Raider.bin", 100, false)
        .unwrap_err();
    assert_eq!(error, ScrapeError::UnsupportedSystem("alg".to_string()));
}

#[test]
fn cache_hit_avoids_transport_and_refresh_refetches() {
    let dir = tempfile::tempdir().unwrap();
    let transport = Arc::new(FakeTransport::new(vec![
        ok_response(200, JEUS_JSON),
        ok_response(200, JEUS_JSON),
    ]));
    let clock = Arc::new(FakeClock::new());
    let client = build_client(dir.path(), transport.clone(), clock.clone());

    let first = client
        .lookup(&credentials(), "megadrive", "Sonic.bin", 100, false)
        .unwrap();
    assert_eq!(first.source, LookupSource::Network);
    assert_eq!(transport.request_count(), 1);

    let second = client
        .lookup(&credentials(), "megadrive", "Sonic.bin", 100, false)
        .unwrap();
    assert_eq!(second.source, LookupSource::Cache);
    assert_eq!(
        transport.request_count(),
        1,
        "cache hit must not hit transport"
    );

    let refreshed = client
        .lookup(&credentials(), "megadrive", "Sonic.bin", 100, true)
        .unwrap();
    assert_eq!(refreshed.source, LookupSource::Network);
    assert_eq!(transport.request_count(), 2);
}

#[test]
fn expired_entry_refetches_and_updates_cache() {
    let dir = tempfile::tempdir().unwrap();
    let transport = Arc::new(FakeTransport::new(vec![
        ok_response(200, JEUS_JSON),
        ok_response(200, JEUS_JSON),
    ]));
    let clock = Arc::new(FakeClock::new());
    let client = build_client(dir.path(), transport.clone(), clock.clone()).with_cache_ttl_ms(1000);

    client
        .lookup(&credentials(), "megadrive", "Sonic.bin", 100, false)
        .unwrap();
    clock.advance_ms(1001);

    let result = client
        .lookup(&credentials(), "megadrive", "Sonic.bin", 100, false)
        .unwrap();
    assert_eq!(result.source, LookupSource::Network);
    assert_eq!(transport.request_count(), 2);

    clock.advance_ms(1);
    let cached = client
        .lookup(&credentials(), "megadrive", "Sonic.bin", 100, false)
        .unwrap();
    assert_eq!(cached.source, LookupSource::Cache);
}

#[test]
fn network_error_falls_back_to_stale_cache() {
    let dir = tempfile::tempdir().unwrap();
    let transport = Arc::new(FakeTransport::new(vec![
        ok_response(200, JEUS_JSON),
        transport_error(),
        transport_error(),
        transport_error(),
        transport_error(),
    ]));
    let clock = Arc::new(FakeClock::new());
    let client = build_client(dir.path(), transport.clone(), clock.clone()).with_cache_ttl_ms(1000);

    client
        .lookup(&credentials(), "megadrive", "Sonic.bin", 100, false)
        .unwrap();
    clock.advance_ms(1001);

    let result = client
        .lookup(&credentials(), "megadrive", "Sonic.bin", 100, false)
        .unwrap();
    assert_eq!(result.source, LookupSource::StaleCache);
    assert!(
        result
            .warnings
            .iter()
            .any(|warning| warning == "Using cached ScreenScraper data after a network error")
    );
    assert!(result.game.is_some());
}

#[test]
fn network_error_without_cache_returns_error() {
    let dir = tempfile::tempdir().unwrap();
    let transport = Arc::new(FakeTransport::new(vec![
        transport_error(),
        transport_error(),
        transport_error(),
        transport_error(),
    ]));
    let clock = Arc::new(FakeClock::new());
    let client = build_client(dir.path(), transport, clock);

    let error = client
        .lookup(&credentials(), "megadrive", "Sonic.bin", 100, false)
        .unwrap_err();
    assert_eq!(error, ScrapeError::Network);
}

#[test]
fn cache_info_and_clear_report_counts() {
    let dir = tempfile::tempdir().unwrap();
    let transport = Arc::new(FakeTransport::new(vec![ok_response(200, JEUS_JSON)]));
    let clock = Arc::new(FakeClock::new());
    let client = build_client(dir.path(), transport, clock);

    client
        .lookup(&credentials(), "megadrive", "Sonic.bin", 100, false)
        .unwrap();

    let cache = ScraperCache::new(dir.path());
    let info = cache.info();
    assert_eq!(info.entries, 1);
    assert!(info.size_bytes > 0);

    let (removed, freed) = cache.clear().unwrap();
    assert_eq!(removed, 1);
    assert_eq!(freed, info.size_bytes);
    assert_eq!(cache.info().entries, 0);
}

#[test]
fn cache_key_is_deterministic() {
    let first = cache_key("megadrive", 1, "Sonic.bin", 100);
    let second = cache_key("megadrive", 1, "Sonic.bin", 100);
    assert_eq!(first, second);
    assert_eq!(first.len(), 16);
    assert_ne!(first, cache_key("nes", 3, "Sonic.bin", 100));
}

#[test]
fn malformed_cache_file_is_ignored() {
    let dir = tempfile::tempdir().unwrap();
    let key = cache_key("nes", 3, "Mario.bin", 100);
    std::fs::write(dir.path().join(&key), "{not json").unwrap();

    let cache = ScraperCache::new(dir.path());
    assert_eq!(cache.read(&key), None);
}

#[test]
fn test_connection_reports_pseudo() {
    let dir = tempfile::tempdir().unwrap();
    let transport = Arc::new(FakeTransport::new(vec![ok_response(200, SSUSER_JSON)]));
    let clock = Arc::new(FakeClock::new());
    let client = build_client(dir.path(), transport.clone(), clock.clone());

    let message = client.test_connection(&credentials()).unwrap();
    assert_eq!(message, "Connected to ScreenScraper as Camilo");

    let urls = transport.request_urls();
    assert!(urls[0].starts_with("http://screenscraper.test/api2/ssuserInfos.php?"));
    let pairs = query_pairs(&urls[0]);
    assert_eq!(query_value(&pairs, "ssid"), Some("user"));
    assert_eq!(query_value(&pairs, "sspassword"), Some("secret-pass"));
    assert_eq!(query_value(&pairs, "devid"), Some("dev-id"));
    assert_eq!(query_value(&pairs, "devpassword"), Some("dev-pass"));
    assert_eq!(query_value(&pairs, "output"), Some("json"));
}

#[test]
fn test_connection_falls_back_to_generic_message() {
    let dir = tempfile::tempdir().unwrap();
    let transport = Arc::new(FakeTransport::new(vec![ok_response(
        200,
        SSUSER_NO_PSEUDO_JSON,
    )]));
    let clock = Arc::new(FakeClock::new());
    let client = build_client(dir.path(), transport, clock);

    assert_eq!(
        client.test_connection(&credentials()).unwrap(),
        "ScreenScraper connection successful"
    );
}

#[test]
fn test_connection_maps_auth_failure() {
    let dir = tempfile::tempdir().unwrap();
    let transport = Arc::new(FakeTransport::new(vec![ok_response(401, "unauthorized")]));
    let clock = Arc::new(FakeClock::new());
    let client = build_client(dir.path(), transport.clone(), clock);

    assert_eq!(
        client.test_connection(&credentials()).unwrap_err(),
        ScrapeError::Auth
    );
    assert_eq!(transport.request_count(), 1);
}

#[test]
fn download_returns_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let transport = Arc::new(FakeTransport::new(vec![ok_response(200, "media-bytes")]));
    let clock = Arc::new(FakeClock::new());
    let client = build_client(dir.path(), transport, clock);

    let bytes = client
        .download("https://cdn.screenscraper.test/box.png", 1024)
        .unwrap();
    assert_eq!(bytes, b"media-bytes");
}

#[test]
fn download_rejects_non_http_schemes() {
    let dir = tempfile::tempdir().unwrap();
    let transport = Arc::new(FakeTransport::default());
    let clock = Arc::new(FakeClock::new());
    let client = build_client(dir.path(), transport, clock);

    assert!(
        client
            .download("ftp://cdn.screenscraper.test/box.png", 1024)
            .is_err()
    );
    assert!(client.download("not a url", 1024).is_err());
}

#[test]
fn download_enforces_max_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let transport = Arc::new(FakeTransport::new(vec![ok_response(200, "0123456789")]));
    let clock = Arc::new(FakeClock::new());
    let client = build_client(dir.path(), transport, clock);

    let error = client
        .download("https://cdn.screenscraper.test/video.mp4", 5)
        .unwrap_err();
    assert!(matches!(error, ScrapeError::InvalidResponse(_)));
}

#[test]
fn download_retries_5xx() {
    let dir = tempfile::tempdir().unwrap();
    let transport = Arc::new(FakeTransport::new(vec![
        ok_response(500, "boom"),
        ok_response(200, "media-bytes"),
    ]));
    let clock = Arc::new(FakeClock::new());
    let client = build_client(dir.path(), transport.clone(), clock.clone()).with_retry_base_ms(500);

    let bytes = client
        .download("https://cdn.screenscraper.test/box.png", 1024)
        .unwrap();
    assert_eq!(bytes, b"media-bytes");
    assert_eq!(transport.request_count(), 2);
    assert_eq!(clock.sleeps(), vec![500]);
}

#[test]
fn resolve_system_id_maps_known_and_unknown_systems() {
    assert_eq!(resolve_system_id("megadrive"), Some(1));
    assert_eq!(resolve_system_id("GENESIS"), Some(1));
    assert_eq!(resolve_system_id("genh"), Some(1));
    assert_eq!(resolve_system_id("mastersystem"), Some(2));
    assert_eq!(resolve_system_id("famicom"), Some(3));
    assert_eq!(resolve_system_id("sfc"), Some(4));
    assert_eq!(resolve_system_id("gb"), Some(9));
    assert_eq!(resolve_system_id("gba"), Some(12));
    assert_eq!(resolve_system_id("dreamcast"), Some(23));
    assert_eq!(resolve_system_id("psx"), Some(57));
    assert_eq!(resolve_system_id("wolf"), Some(135));
    assert_eq!(resolve_system_id("neogeo"), Some(142));
    assert_eq!(resolve_system_id("mame"), Some(230));
    assert_eq!(resolve_system_id("easyrpg"), Some(231));
    assert_eq!(resolve_system_id("alg"), None);
    assert_eq!(resolve_system_id("unknown-system"), None);
}

#[test]
fn parse_game_returns_none_for_not_found_response() {
    let root: serde_json::Value = serde_json::from_str(
        r#"{"header": {"success": "0"}, "response": {"error": "Rom not found"}}"#,
    )
    .unwrap();
    assert_eq!(parse_game(&root), None);
}

#[test]
fn lookup_reports_not_found_without_error() {
    let dir = tempfile::tempdir().unwrap();
    let transport = Arc::new(FakeTransport::new(vec![ok_response(
        200,
        r#"{"header": {"success": "0"}, "response": {"error": "Rom not found"}}"#,
    )]));
    let clock = Arc::new(FakeClock::new());
    let client = build_client(dir.path(), transport.clone(), clock);

    let result = client
        .lookup(&credentials(), "megadrive", "Unknown.bin", 100, false)
        .unwrap();
    assert_eq!(result.game, None);
    assert_eq!(result.source, LookupSource::Network);
}

#[test]
fn lookup_rejects_malformed_json() {
    let dir = tempfile::tempdir().unwrap();
    let transport = Arc::new(FakeTransport::new(vec![ok_response(200, "{not json")]));
    let clock = Arc::new(FakeClock::new());
    let client = build_client(dir.path(), transport, clock);

    let error = client
        .lookup(&credentials(), "megadrive", "Sonic.bin", 100, false)
        .unwrap_err();
    assert!(matches!(error, ScrapeError::InvalidResponse(_)));
}

#[test]
fn client_error_status_fails_without_retry() {
    let dir = tempfile::tempdir().unwrap();
    let transport = Arc::new(FakeTransport::new(vec![
        ok_response(400, "bad request"),
        ok_response(200, JEUS_JSON),
    ]));
    let clock = Arc::new(FakeClock::new());
    let client = build_client(dir.path(), transport.clone(), clock.clone());

    let error = client
        .lookup(&credentials(), "megadrive", "Sonic.bin", 100, false)
        .unwrap_err();
    assert!(matches!(error, ScrapeError::InvalidResponse(_)));
    assert_eq!(transport.request_count(), 1, "4xx must not be retried");
    assert!(
        clock.sleeps().is_empty(),
        "4xx must not sleep between attempts"
    );
}

#[test]
fn lookup_404_returns_no_game() {
    let dir = tempfile::tempdir().unwrap();
    let transport = Arc::new(FakeTransport::new(vec![ok_response(404, "not found")]));
    let clock = Arc::new(FakeClock::new());
    let client = build_client(dir.path(), transport, clock);

    let result = client
        .lookup(&credentials(), "megadrive", "Sonic.bin", 100, false)
        .unwrap();
    assert_eq!(result.game, None);
}

#[test]
fn credential_manager_saves_and_loads_from_memory_store() {
    let store = Arc::new(MemoryStore::new());
    let manager = CredentialManager::new(Box::new(Arc::clone(&store)));

    let outcome = manager.save(&credentials()).unwrap();
    assert!(outcome.persisted);
    assert_eq!(outcome.status.storage, CredentialStorage::Keyring);
    assert!(outcome.status.configured);
    assert_eq!(outcome.status.username.as_deref(), Some("user"));
    assert!(outcome.status.developer_credentials_configured);
    assert!(outcome.warning.is_none());

    let loaded = manager.load().unwrap();
    assert_eq!(loaded.username, "user");
    assert_eq!(loaded.password, "secret-pass");

    // A second manager over the same shared store reads the persisted secret.
    let other = CredentialManager::new(Box::new(store));
    let loaded = other.load().unwrap();
    assert_eq!(loaded.password, "secret-pass");

    // The status never exposes the password.
    let rendered = format!("{:?}", other.status());
    assert!(!rendered.contains("secret-pass"));
    assert!(!rendered.contains("dev-pass"));
}

#[test]
fn credential_manager_falls_back_to_session_on_store_failure() {
    let manager = CredentialManager::new(Box::new(FailingStore::new("keyring unavailable")));

    let outcome = manager.save(&credentials()).unwrap();
    assert!(!outcome.persisted);
    assert_eq!(outcome.status.storage, CredentialStorage::Session);
    assert!(outcome.status.configured);
    assert!(outcome.warning.as_deref().unwrap_or("").contains("session"));

    let loaded = manager.load().unwrap();
    assert_eq!(loaded.password, "secret-pass");
    assert_eq!(manager.status().storage, CredentialStorage::Session);
}

#[test]
fn credential_manager_rejects_half_developer_pair() {
    let manager = CredentialManager::new(Box::new(MemoryStore::new()));
    let half = ScraperCredentials {
        username: "user".to_string(),
        password: "secret-pass".to_string(),
        dev_id: Some("dev-id".to_string()),
        dev_password: None,
    };
    let error = manager.save(&half).unwrap_err();
    assert!(
        error.contains("Developer credentials"),
        "unexpected error: {error}"
    );
}

#[test]
fn credential_manager_clear_removes_session_and_keyring() {
    let store = Arc::new(MemoryStore::new());
    let manager = CredentialManager::new(Box::new(Arc::clone(&store)));
    manager.save(&credentials()).unwrap();
    assert!(store.get().unwrap().is_some());

    manager.clear();
    assert!(!manager.status().configured);
    assert_eq!(manager.status().storage, CredentialStorage::None);
    assert_eq!(manager.load(), None);
    assert_eq!(store.get().unwrap(), None);
}

#[test]
fn credential_manager_ignores_corrupt_keyring_payload() {
    let store = MemoryStore::new();
    store.preset(Some("{not json".to_string()));
    let manager = CredentialManager::new(Box::new(store));

    assert_eq!(manager.load(), None);
    assert!(manager.last_warning().is_some());
    assert!(!manager.status().configured);
}

#[test]
fn credential_manager_save_trims_username() {
    let store = MemoryStore::new();
    let manager = CredentialManager::new(Box::new(store));
    let creds = ScraperCredentials {
        username: "  user  ".to_string(),
        password: "secret-pass".to_string(),
        dev_id: None,
        dev_password: None,
    };

    let outcome: CredentialSaveOutcome = manager.save(&creds).unwrap();
    assert_eq!(outcome.status.username.as_deref(), Some("user"));
}

#[test]
fn credentials_debug_redacts_passwords() {
    let rendered = format!("{:?}", credentials());
    assert!(rendered.contains("user"));
    assert!(!rendered.contains("secret-pass"));
    assert!(!rendered.contains("dev-pass"));
}
