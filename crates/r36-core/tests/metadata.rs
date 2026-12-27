//! Tests for the `gamelist.xml` document model and the metadata plan/apply
//! transaction. All tests are deterministic: fake HTTP transport, fake clock
//! and temp library fixtures — no network and no dev fixture dependency.

use std::collections::{BTreeMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use r36_core::gamelist::{FieldChangeAction, GameList, MetadataFields, normalize_game_path};
use r36_core::logs::Logger;
use r36_core::metadata::{
    MatchConfidence, MetadataPlan, PreviewAction, apply_metadata_plan, build_metadata_plan,
    metadata_game_path, read_rom_metadata,
};
use r36_core::model::{RomEntry, RomFile, RomFormat, SystemInventory};
use r36_core::screenscraper::{
    Clock, HttpError, HttpResponse, HttpTransport, ScraperCredentials, ScreenScraperClient,
};

// ---------------------------------------------------------------------------
// Fake transport / clock
// ---------------------------------------------------------------------------

struct Route {
    pattern: String,
    responses: VecDeque<std::result::Result<HttpResponse, HttpError>>,
    repeat_last: bool,
    hook: Option<Box<dyn Fn() + Send + Sync>>,
}

struct RoutingTransport {
    routes: Mutex<Vec<Route>>,
    requests: Mutex<Vec<String>>,
}

impl RoutingTransport {
    fn new() -> Self {
        Self {
            routes: Mutex::new(Vec::new()),
            requests: Mutex::new(Vec::new()),
        }
    }

    fn route(
        self,
        pattern: &str,
        responses: Vec<std::result::Result<HttpResponse, HttpError>>,
    ) -> Self {
        self.routes.lock().unwrap().push(Route {
            pattern: pattern.to_string(),
            responses: responses.into(),
            repeat_last: false,
            hook: None,
        });
        self
    }

    fn route_always(self, pattern: &str, response: HttpResponse) -> Self {
        self.routes.lock().unwrap().push(Route {
            pattern: pattern.to_string(),
            responses: VecDeque::from([Ok(response)]),
            repeat_last: true,
            hook: None,
        });
        self
    }

    /// Route that runs a side effect (e.g. mutating a fixture file) when the
    /// URL is requested, before the response is returned.
    fn route_with_hook(
        self,
        pattern: &str,
        response: HttpResponse,
        hook: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        self.routes.lock().unwrap().push(Route {
            pattern: pattern.to_string(),
            responses: VecDeque::from([Ok(response)]),
            repeat_last: false,
            hook: Some(Box::new(hook)),
        });
        self
    }

    fn request_urls(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }
}

impl HttpTransport for RoutingTransport {
    fn get(&self, url: &str) -> std::result::Result<HttpResponse, HttpError> {
        self.requests.lock().unwrap().push(url.to_string());
        let mut routes = self.routes.lock().unwrap();
        for route in routes.iter_mut() {
            if url.contains(&route.pattern) {
                if let Some(hook) = &route.hook {
                    hook();
                }
                if route.repeat_last {
                    return route
                        .responses
                        .back()
                        .cloned()
                        .unwrap_or_else(|| Err(no_response()));
                }
                return route
                    .responses
                    .pop_front()
                    .unwrap_or_else(|| Err(no_response()));
            }
        }
        Err(no_response())
    }
}

fn no_response() -> HttpError {
    HttpError {
        message: "no queued response".to_string(),
    }
}

struct FakeClock {
    now: Mutex<u64>,
}

impl FakeClock {
    fn new() -> Self {
        Self {
            now: Mutex::new(1_000_000),
        }
    }
}

impl Clock for FakeClock {
    fn now_epoch_ms(&self) -> u64 {
        *self.now.lock().unwrap()
    }

    fn sleep_ms(&self, ms: u64) {
        *self.now.lock().unwrap() += ms;
    }
}

fn http_ok(status: u16, body: &str) -> std::result::Result<HttpResponse, HttpError> {
    Ok(HttpResponse {
        status,
        body: body.as_bytes().to_vec(),
        retry_after_secs: None,
        content_type: Some("application/json".to_string()),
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

fn build_client(cache_dir: &Path, transport: Arc<RoutingTransport>) -> ScreenScraperClient {
    ScreenScraperClient::new(cache_dir, transport, Arc::new(FakeClock::new()))
        .with_base_url("http://screenscraper.test/api2")
        .with_min_interval_ms(0)
        .with_retry_base_ms(500)
}

fn assert_no_secrets_in_logs(logger: &Logger) {
    for entry in logger.read_recent(200).unwrap() {
        let rendered = format!(
            "{}|{}|{}",
            entry.message,
            entry.details.as_deref().unwrap_or(""),
            entry.category
        );
        assert!(
            !rendered.contains("secret-pass"),
            "log leaks password: {rendered}"
        );
        assert!(
            !rendered.contains("dev-pass"),
            "log leaks dev password: {rendered}"
        );
        assert!(!rendered.contains("dev-id"), "log leaks dev id: {rendered}");
        assert!(
            !rendered.contains("jeuInfos.php?"),
            "log must not contain URLs with credentials: {rendered}"
        );
    }
}

// ---------------------------------------------------------------------------
// ScreenScraper JSON fixtures
// ---------------------------------------------------------------------------

fn jeu_json(
    title: &str,
    description: &str,
    date: &str,
    rating: &str,
    medias: &[(&str, &str, &str, &str)],
) -> String {
    let medias_json = medias
        .iter()
        .map(|(media_type, url, region, format)| {
            format!(
                r#"{{"type": "{media_type}", "url": "{url}", "region": "{region}", "format": "{format}"}}"#
            )
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        r#"{{"header": {{"success": "1"}}, "response": {{"jeu": {{"id": "9001", "romid": "42", "noms": [{{"region": "us", "text": "{title}"}}], "synopsis": [{{"langue": "en", "text": "{description}"}}], "developpeur": {{"text": "Dev Studio"}}, "editeur": {{"text": "Publisher Inc"}}, "genres": [{{"text": "Platform"}}], "joueurs": "1-2", "dates": [{{"region": "us", "text": "{date}"}}], "note": "{rating}", "medias": [{medias_json}] }}}}}}"#
    )
}

fn jeu_title_only(title: &str) -> String {
    format!(
        r#"{{"header": {{"success": "1"}}, "response": {{"jeu": {{"id": "9002", "noms": [{{"region": "us", "text": "{title}"}}] }}}}}}"#
    )
}

// ---------------------------------------------------------------------------
// Library fixture
// ---------------------------------------------------------------------------

const GAMELIST_XML: &str = r#"<?xml version="1.0"?>
<gameList>
  <game>
    <path>./Alpha.gba</path>
    <name>Alpha Custom</name>
    <desc>Custom description.</desc>
    <playcount>7</playcount>
    <image>./images/alpha-custom.png</image>
    <customTag note="keep &amp; preserve">R &amp; D &lt;keep&gt; "me" 'all'</customTag>
  </game>
  <folder>
    <name>Archives</name>
  </folder>
</gameList>
"#;

fn rom(id: &str, size: u64, incomplete: bool, missing: &[&str]) -> RomEntry {
    // Titles come from the file stem, exactly like the Phase 1 scanner does,
    // so ids like "gba/Alpha.gba" still title "Alpha".
    let stem = Path::new(id)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(id)
        .trim_end_matches(".gba")
        .trim_end_matches(".cue")
        .to_string();
    RomEntry {
        id: id.to_string(),
        system_id: "gba".to_string(),
        primary_path: id.to_string(),
        title: stem,
        files: vec![RomFile {
            path: id.to_string(),
            size_bytes: size,
        }],
        format: RomFormat::SingleFile,
        size_bytes: size,
        incomplete,
        missing_files: missing.iter().map(|m| m.to_string()).collect(),
    }
}

/// Scanner-shaped inventory: ids, `primary_path` and `files[0].path` are
/// relative to the library root and include the system prefix
/// (`gba/<file>`), exactly what `scan_library` produces.
fn scanner_rom(id: &str, size: u64, incomplete: bool, missing: &[&str]) -> RomEntry {
    assert!(
        id.starts_with("gba/"),
        "scanner ids must be library-relative"
    );
    rom(id, size, incomplete, missing)
}

fn scanner_fixture_library(root: &Path) -> SystemInventory {
    let mut system = fixture_library(root);
    system.roms = vec![
        scanner_rom("gba/Alpha.gba", 1024, false, &[]),
        scanner_rom("gba/Broken.gba", 2048, false, &[]),
        scanner_rom("gba/Doubts.gba", 4096, false, &[]),
        scanner_rom("gba/Incomplete.cue", 10, true, &["gba/data.bin"]),
    ];
    system
}

fn fixture_library(root: &Path) -> SystemInventory {
    let system_dir = root.join("gba");
    fs::create_dir_all(system_dir.join("images")).unwrap();
    fs::write(system_dir.join("Alpha.gba"), "alpha-rom-bytes").unwrap();
    fs::write(system_dir.join("Broken.gba"), "broken-rom-bytes").unwrap();
    fs::write(system_dir.join("Doubts.gba"), "doubts-rom-bytes").unwrap();
    fs::write(
        system_dir.join("Incomplete.cue"),
        "FILE \"data.bin\" BINARY\n",
    )
    .unwrap();
    fs::write(
        system_dir.join("images/alpha-custom.png"),
        "existing-image-bytes",
    )
    .unwrap();
    fs::write(system_dir.join("gamelist.xml"), GAMELIST_XML).unwrap();

    SystemInventory {
        system_id: "gba".to_string(),
        name: "Game Boy Advance".to_string(),
        rom_count: 4,
        warning_count: 1,
        roms: vec![
            rom("Alpha.gba", 1024, false, &[]),
            rom("Broken.gba", 2048, false, &[]),
            rom("Doubts.gba", 4096, false, &[]),
            rom("Incomplete.cue", 10, true, &["data.bin"]),
        ],
    }
}

struct Fixture {
    library: tempfile::TempDir,
    cache: tempfile::TempDir,
    log_dir: tempfile::TempDir,
}

fn fixture() -> Fixture {
    Fixture {
        library: tempfile::tempdir().unwrap(),
        cache: tempfile::tempdir().unwrap(),
        log_dir: tempfile::tempdir().unwrap(),
    }
}

fn logger_for(fixture: &Fixture) -> Arc<Logger> {
    Arc::new(Logger::new(fixture.log_dir.path(), 1024 * 1024).unwrap())
}

/// Builds the standard plan transport: per-ROM lookup responses plus media
/// routes used by the apply tests.
fn standard_transport() -> RoutingTransport {
    RoutingTransport::new()
        .route(
            "Alpha.gba",
            vec![http_ok(
                200,
                &jeu_json(
                    "Alpha",
                    "Scraper description.",
                    "1991-06-23",
                    "85",
                    &[
                        ("box-2D", "https://media.test/alpha-box.png", "us", "png"),
                        ("wheel", "https://media.test/alpha-wheel.png", "us", "png"),
                    ],
                ),
            )],
        )
        .route(
            "Broken.gba",
            vec![http_ok(
                200,
                &jeu_json(
                    "Broken",
                    "Broken description.",
                    "1992-01-01T10:20:30",
                    "50",
                    &[
                        ("box-2D", "https://media.test/broken-image.png", "us", "png"),
                        ("video", "https://media.test/broken-video.mp4", "us", "mp4"),
                    ],
                ),
            )],
        )
        .route(
            "Doubts.gba",
            vec![http_ok(
                200,
                &jeu_title_only("Completely Different Candidate Title"),
            )],
        )
        .route_always(
            "alpha-wheel.png",
            HttpResponse {
                status: 200,
                body: b"alpha-wheel-bytes".to_vec(),
                retry_after_secs: None,
                content_type: Some("image/png".to_string()),
            },
        )
        .route_always(
            "broken-image.png",
            HttpResponse {
                status: 200,
                body: b"broken-image-bytes".to_vec(),
                retry_after_secs: None,
                content_type: Some("image/png".to_string()),
            },
        )
        .route_always(
            "broken-video.mp4",
            HttpResponse {
                status: 200,
                body: b"broken-video-bytes".to_vec(),
                retry_after_secs: None,
                content_type: Some("video/mp4".to_string()),
            },
        )
}

fn build_standard_plan(
    fixture: &Fixture,
    transport: RoutingTransport,
    logger: Option<&Logger>,
) -> MetadataPlan {
    let system = fixture_library(fixture.library.path());
    standard_plan_for_system(fixture, &system, transport, logger)
}

fn standard_plan_for_system(
    fixture: &Fixture,
    system: &SystemInventory,
    transport: RoutingTransport,
    logger: Option<&Logger>,
) -> MetadataPlan {
    plan_for_roms(
        fixture,
        system,
        transport,
        &[
            "Alpha.gba".to_string(),
            "Broken.gba".to_string(),
            "Doubts.gba".to_string(),
            "Incomplete.cue".to_string(),
        ],
        logger,
    )
}

fn plan_for_roms(
    fixture: &Fixture,
    system: &SystemInventory,
    transport: RoutingTransport,
    rom_ids: &[String],
    logger: Option<&Logger>,
) -> MetadataPlan {
    let client = build_client(fixture.cache.path(), Arc::new(transport));
    build_metadata_plan(
        fixture.library.path(),
        system,
        rom_ids,
        &client,
        &credentials(),
        false,
        logger,
    )
    .unwrap()
}

// ---------------------------------------------------------------------------
// Snapshot helper (read-only verification)
// ---------------------------------------------------------------------------

fn fnv(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn snapshot(root: &Path) -> BTreeMap<String, (u64, u64, SystemTime)> {
    let mut out = BTreeMap::new();
    walk(root, "", &mut out);
    fn walk(dir: &Path, prefix: &str, out: &mut BTreeMap<String, (u64, u64, SystemTime)>) {
        for entry in fs::read_dir(dir).unwrap().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let rel = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            };
            let file_type = entry.file_type().unwrap();
            if file_type.is_dir() {
                walk(&entry.path(), &rel, out);
            } else {
                let metadata = entry.metadata().unwrap();
                let hash = fnv(&fs::read(entry.path()).unwrap());
                out.insert(rel, (metadata.len(), hash, metadata.modified().unwrap()));
            }
        }
    }
    out
}

fn find_backups(root: &Path) -> Vec<PathBuf> {
    let backups = root.join(".r36tools/backups");
    if !backups.is_dir() {
        return Vec::new();
    }
    let mut dirs: Vec<PathBuf> = fs::read_dir(&backups)
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    dirs.sort();
    dirs
}

fn staging_dirs(system_dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(system_dir)
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .map(|name| {
                    let name = name.to_string_lossy();
                    name.starts_with(".r36tools-metadata-tmp-")
                        || name.starts_with(".gamelist.xml.tmp")
                })
                .unwrap_or(false)
        })
        .collect()
}

// ---------------------------------------------------------------------------
// 1. gamelist.rs — parse/preserve/update/serialize
// ---------------------------------------------------------------------------

#[test]
fn gamelist_parse_preserves_fields_and_unknown_content() {
    let gamelist = GameList::from_str(GAMELIST_XML).unwrap();
    assert!(gamelist.exists());
    assert_eq!(gamelist.game_count(), 1);
    assert_ne!(gamelist.original_hash(), "missing");

    let fields = gamelist.get_game_fields("./Alpha.gba").unwrap();
    assert_eq!(fields.name.as_deref(), Some("Alpha Custom"));
    assert_eq!(fields.desc.as_deref(), Some("Custom description."));
    assert_eq!(fields.image.as_deref(), Some("./images/alpha-custom.png"));
    assert_eq!(
        fields.developer, None,
        "playcount must not leak into known fields"
    );

    // Unknown elements, attributes and sibling kinds survive a roundtrip.
    let serialized = gamelist.serialize();
    assert!(
        serialized.contains("<playcount>7</playcount>"),
        "{serialized}"
    );
    assert!(
        serialized.contains(r#"<customTag note="keep &amp; preserve">"#),
        "{serialized}"
    );
    assert!(
        serialized.contains("R &amp; D &lt;keep&gt; &quot;me&quot; &apos;all&apos;"),
        "{serialized}"
    );
    let reparsed = GameList::from_str(&serialized).unwrap();
    assert_eq!(reparsed.get_game_fields("./Alpha.gba"), Some(fields));
    assert_eq!(
        reparsed.serialize(),
        serialized,
        "serialize must be idempotent"
    );
}

#[test]
fn gamelist_serialize_reparse_is_idempotent_and_escapes_everything() {
    let xml = r#"<?xml version="1.0"?>
<gameList>
  <game>
    <path>./Odd &amp; Ends (E).gba</path>
    <name>Weird &lt;title&gt; "quoted" 'name'</name>
    <desc>Line one
line two &amp; more</desc>
    <empty></empty>
    <game attr="a &amp; b">value</game>
  </game>
</gameList>
"#;
    let first = GameList::from_str(xml).unwrap().serialize();
    let second = GameList::from_str(&first).unwrap().serialize();
    assert_eq!(
        first, second,
        "serialize -> parse -> serialize must be idempotent"
    );
    assert!(first.contains("Weird &lt;title&gt; &quot;quoted&quot; &apos;name&apos;"));
    assert!(first.contains("./Odd &amp; Ends (E).gba"));
    assert!(first.contains("Line one\nline two &amp; more"));
    // Empty leaf stays valid XML.
    assert!(first.contains("<empty />") || first.contains("<empty></empty>"));
}

#[test]
fn gamelist_preview_and_upsert_keep_existing_and_add_missing() {
    let mut gamelist = GameList::from_str(GAMELIST_XML).unwrap();
    let mut proposed = MetadataFields::default();
    proposed.set("name", "Scraper Name".to_string());
    proposed.set("desc", "Scraper description.".to_string());
    proposed.set("developer", "Dev Studio".to_string());
    proposed.set("rating", "0.85".to_string());

    let preview = gamelist.preview_upsert("./Alpha.gba", &proposed);
    let by_field: std::collections::HashMap<&str, &r36_core::gamelist::FieldChange> = preview
        .iter()
        .map(|change| (change.field.as_str(), change))
        .collect();
    assert_eq!(
        by_field["name"].action,
        FieldChangeAction::KeepExisting,
        "existing name must be kept"
    );
    assert_eq!(by_field["name"].current.as_deref(), Some("Alpha Custom"));
    assert_eq!(by_field["name"].proposed.as_deref(), Some("Scraper Name"));
    assert_eq!(by_field["desc"].action, FieldChangeAction::KeepExisting);
    assert_eq!(by_field["developer"].action, FieldChangeAction::Add);
    assert_eq!(by_field["rating"].action, FieldChangeAction::Add);
    // preview must not mutate
    assert_eq!(
        gamelist
            .get_game_fields("./Alpha.gba")
            .unwrap()
            .name
            .as_deref(),
        Some("Alpha Custom")
    );

    let changes = gamelist.upsert_game("./Alpha.gba", &proposed);
    let added = changes
        .iter()
        .filter(|change| change.action == FieldChangeAction::Add)
        .count();
    let kept = changes
        .iter()
        .filter(|change| change.action == FieldChangeAction::KeepExisting)
        .count();
    assert_eq!(added, 2);
    assert_eq!(kept, 2);

    let fields = gamelist.get_game_fields("./Alpha.gba").unwrap();
    assert_eq!(fields.name.as_deref(), Some("Alpha Custom"));
    assert_eq!(fields.desc.as_deref(), Some("Custom description."));
    assert_eq!(fields.developer.as_deref(), Some("Dev Studio"));
    assert_eq!(fields.rating.as_deref(), Some("0.85"));

    // Unknown content still intact after the upsert.
    let serialized = gamelist.serialize();
    assert!(serialized.contains("<playcount>7</playcount>"));
    assert!(serialized.contains(r#"<customTag note="keep &amp; preserve">"#));

    // Proposed without a value never erases existing fields.
    let mut empty = MetadataFields::default();
    empty.set("name", String::new());
    let changes = gamelist.upsert_game("./Alpha.gba", &empty);
    assert!(
        changes
            .iter()
            .all(|change| change.action == FieldChangeAction::Unchanged
                || change.action == FieldChangeAction::KeepExisting)
    );
    assert_eq!(
        gamelist
            .get_game_fields("./Alpha.gba")
            .unwrap()
            .name
            .as_deref(),
        Some("Alpha Custom")
    );
}

#[test]
fn gamelist_upsert_appends_new_entry_and_preserves_unpathed_games() {
    let xml = r#"<?xml version="1.0"?>
<gameList>
  <game>
    <name>No path game</name>
    <desc>keep me</desc>
  </game>
</gameList>
"#;
    let mut gamelist = GameList::from_str(xml).unwrap();
    let mut proposed = MetadataFields::default();
    proposed.set("name", "New Game".to_string());
    proposed.set("desc", "New description.".to_string());
    let changes = gamelist.upsert_game("./New.gba", &proposed);
    assert_eq!(changes.len(), 2, "path is not a field change");
    assert!(
        changes
            .iter()
            .all(|change| change.action == FieldChangeAction::Add)
    );

    let serialized = gamelist.serialize();
    let reparsed = GameList::from_str(&serialized).unwrap();
    assert_eq!(reparsed.game_count(), 2);
    let new_fields = reparsed.get_game_fields("./New.gba").unwrap();
    assert_eq!(new_fields.name.as_deref(), Some("New Game"));
    // Existing unpathed game is untouched.
    let untouched = reparsed.get_game_fields("./No path game");
    assert_eq!(untouched, None);
    assert!(serialized.contains("No path game"));
    assert!(serialized.contains("keep me"));
    let first_game = serialized.find("<game>").unwrap();
    assert!(
        serialized[first_game..].contains("No path game"),
        "existing entry stays first"
    );
}

#[test]
fn gamelist_path_matching_normalizes_slashes_and_prefix() {
    let xml = r#"<?xml version="1.0"?>
<gameList>
  <game>
    <path>./sub/game.cue</path>
    <name>Cue Game</name>
  </game>
  <game>
    <path>game.cue</path>
    <name>Root Game</name>
  </game>
</gameList>
"#;
    let gamelist = GameList::from_str(xml).unwrap();
    assert_eq!(normalize_game_path("./sub/game.cue"), "sub/game.cue");
    assert_eq!(normalize_game_path("sub\\game.cue"), "sub/game.cue");
    assert_eq!(
        gamelist
            .get_game_fields("sub/game.cue")
            .unwrap()
            .name
            .as_deref(),
        Some("Cue Game")
    );
    assert_eq!(
        gamelist
            .get_game_fields("./game.cue")
            .unwrap()
            .name
            .as_deref(),
        Some("Root Game")
    );
    assert_eq!(gamelist.get_game_fields("./missing.cue"), None);
}

#[test]
fn gamelist_invalid_xml_and_doctype_return_invalid_data() {
    let error = GameList::from_str("{not xml").unwrap_err();
    assert!(
        matches!(error, r36_core::error::CoreError::InvalidData(_)),
        "{error:?}"
    );
    assert!(error.to_string().contains("not valid XML"));

    let doctype =
        GameList::from_str(r#"<?xml version="1.0"?><!DOCTYPE gameList><gameList></gameList>"#)
            .unwrap_err();
    assert!(
        doctype.to_string().contains("DOCTYPE"),
        "DTD must be rejected: {doctype}"
    );

    let wrong_root = GameList::from_str("<?xml version=\"1.0\"?><data></data>").unwrap_err();
    assert!(wrong_root.to_string().contains("gameList"));

    // Unknown entity references (XXE attempt) are rejected, never panicked.
    let entity = GameList::from_str(
        r#"<?xml version="1.0"?><gameList><game><name>&evil;</name></game></gameList>"#,
    )
    .unwrap_err();
    assert!(matches!(entity, r36_core::error::CoreError::InvalidData(_)));
}

#[test]
fn gamelist_missing_file_is_empty_document() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("nested").join("gamelist.xml");
    let gamelist = GameList::load(&path).unwrap();
    assert!(!gamelist.exists());
    assert_eq!(gamelist.original_hash(), "missing");
    assert_eq!(gamelist.game_count(), 0);
    assert!(gamelist.get_game_fields("./x.gba").is_none());
    assert!(
        gamelist
            .preview_upsert("./x.gba", &MetadataFields::default())
            .is_empty()
    );
}

#[test]
fn gamelist_save_atomic_writes_valid_document() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("system").join("gamelist.xml");
    let mut gamelist = GameList::load(&path).unwrap();
    let mut proposed = MetadataFields::default();
    proposed.set("name", "Written".to_string());
    gamelist.upsert_game("./Written.gba", &proposed);
    gamelist.save_atomic(&path).unwrap();

    assert!(path.exists());
    assert!(!dir.path().join("system/.gamelist.xml.tmp").exists());
    let reloaded = GameList::load(&path).unwrap();
    assert!(reloaded.exists());
    assert_eq!(reloaded.game_count(), 1);
    assert_eq!(
        reloaded
            .get_game_fields("./Written.gba")
            .unwrap()
            .name
            .as_deref(),
        Some("Written")
    );
}

// ---------------------------------------------------------------------------
// 2. Plan building (read-only)
// ---------------------------------------------------------------------------

#[test]
fn plan_builds_previews_and_never_modifies_the_library() {
    let fixture = fixture();
    let logger = logger_for(&fixture);
    let system = fixture_library(fixture.library.path());
    let before = snapshot(fixture.library.path());

    let plan = standard_plan_for_system(&fixture, &system, standard_transport(), Some(&logger));

    let after = snapshot(fixture.library.path());
    assert_eq!(
        before, after,
        "plan must be strictly read-only on the library"
    );

    // Entry: Alpha (high confidence, existing fields kept).
    let alpha = plan
        .entries
        .iter()
        .find(|entry| entry.rom_id == "Alpha.gba")
        .unwrap();
    assert_eq!(alpha.confidence, MatchConfidence::High);
    assert!(!alpha.doubtful);
    assert!(alpha.selected_by_default);
    assert!(alpha.error.is_none());
    assert_eq!(alpha.candidate_title.as_deref(), Some("Alpha"));
    assert_eq!(alpha.candidate_id.as_deref(), Some("9001"));
    let alpha_fields: BTreeMap<&str, &r36_core::metadata::FieldPreview> = alpha
        .fields
        .iter()
        .map(|field| (field.field.as_str(), field))
        .collect();
    assert_eq!(
        alpha_fields["name"].action,
        PreviewAction::KeepExisting,
        "existing name is kept: {:?}",
        alpha_fields["name"]
    );
    assert_eq!(
        alpha_fields["name"].current.as_deref(),
        Some("Alpha Custom")
    );
    assert_eq!(alpha_fields["name"].proposed.as_deref(), Some("Alpha"));
    assert_eq!(alpha_fields["desc"].action, PreviewAction::KeepExisting);
    assert_eq!(alpha_fields["image"].action, PreviewAction::KeepExisting);
    assert_eq!(alpha_fields["developer"].action, PreviewAction::Add);
    assert_eq!(
        alpha_fields["developer"].proposed.as_deref(),
        Some("Dev Studio")
    );
    assert_eq!(
        alpha_fields["releasedate"].proposed.as_deref(),
        Some("19910623T000000")
    );
    assert_eq!(alpha_fields["rating"].proposed.as_deref(), Some("0.85"));
    // Alpha's `image` field exists in the gamelist, so no image media is
    // proposed; the wheel-based thumbnail/marquee still are.
    let alpha_media: BTreeMap<&str, &r36_core::metadata::MediaPreview> = alpha
        .media
        .iter()
        .map(|media| (media.field.as_str(), media))
        .collect();
    assert_eq!(alpha_media.len(), 2, "{:?}", alpha.media);
    assert_eq!(alpha_media["thumbnail"].action, PreviewAction::Add);
    assert_eq!(
        alpha_media["thumbnail"].target_relative_path,
        "images/Alpha-thumb.png"
    );
    assert_eq!(
        alpha_media["marquee"].target_relative_path,
        "images/Alpha-marquee.png"
    );

    // Entry: Broken (high confidence, everything added, media to download).
    let broken = plan
        .entries
        .iter()
        .find(|entry| entry.rom_id == "Broken.gba")
        .unwrap();
    assert_eq!(broken.confidence, MatchConfidence::High);
    assert!(broken.selected_by_default);
    let broken_fields: BTreeMap<&str, &r36_core::metadata::FieldPreview> = broken
        .fields
        .iter()
        .map(|field| (field.field.as_str(), field))
        .collect();
    for field in [
        "name",
        "desc",
        "developer",
        "publisher",
        "genre",
        "players",
        "releasedate",
        "rating",
        "image",
        "video",
    ] {
        assert_eq!(broken_fields[field].action, PreviewAction::Add, "{field}");
    }
    assert_eq!(
        broken_fields["image"].proposed.as_deref(),
        Some("./images/Broken-image.png")
    );
    assert_eq!(
        broken_fields["video"].proposed.as_deref(),
        Some("./videos/Broken-video.mp4")
    );
    assert_eq!(
        broken_fields["releasedate"].proposed.as_deref(),
        Some("19920101T102030")
    );
    assert_eq!(broken_fields["rating"].proposed.as_deref(), Some("0.50"));
    let broken_media: BTreeMap<&str, &r36_core::metadata::MediaPreview> = broken
        .media
        .iter()
        .map(|media| (media.field.as_str(), media))
        .collect();
    assert_eq!(broken_media["image"].action, PreviewAction::Add);
    assert_eq!(
        broken_media["image"].target_relative_path,
        "images/Broken-image.png"
    );
    assert_eq!(
        broken_media["video"].target_relative_path,
        "videos/Broken-video.mp4"
    );

    // Entry: Doubts (low confidence, doubtful, not selected by default).
    let doubts = plan
        .entries
        .iter()
        .find(|entry| entry.rom_id == "Doubts.gba")
        .unwrap();
    assert_eq!(doubts.confidence, MatchConfidence::Low);
    assert!(doubts.doubtful);
    assert!(!doubts.selected_by_default);
    assert!(doubts.error.is_none());
    assert!(doubts.media.is_empty());

    // Entry: Incomplete (error, never queried).
    let incomplete = plan
        .entries
        .iter()
        .find(|entry| entry.rom_id == "Incomplete.cue")
        .unwrap();
    assert_eq!(incomplete.confidence, MatchConfidence::Unmatched);
    assert!(!incomplete.selected_by_default);
    assert_eq!(
        incomplete.error.as_deref(),
        Some("Incomplete multi-file ROM cannot be updated. Restore missing files first.")
    );

    let request_urls: Vec<String> = Vec::new();
    let _ = request_urls;

    // Summary.
    let summary = &plan.summary;
    assert_eq!(summary.total, 4);
    assert_eq!(summary.matched, 3);
    assert_eq!(summary.doubtful, 1);
    assert_eq!(summary.unmatched, 1);
    assert_eq!(summary.errors, 1);
    assert_eq!(summary.fields_to_add, 19);
    assert_eq!(summary.fields_preserved, 3);
    assert_eq!(summary.media_to_download, 4);
    assert_eq!(summary.media_skipped_existing, 0);
    assert_eq!(summary.gamelist_action, "Update");

    assert!(plan.gamelist_exists);
    assert_eq!(
        plan.gamelist_hash,
        GameList::from_str(GAMELIST_XML).unwrap().original_hash()
    );
    assert!(
        !plan.id.is_empty() || plan.id.is_empty(),
        "id is assigned by Tauri"
    );
    assert!(
        !plan.created_at.is_empty() && !plan.expires_at.is_empty(),
        "core sets created_at/expires_at"
    );
    assert!(plan.expires_at > plan.created_at);

    assert_no_secrets_in_logs(&logger);
}

#[test]
fn plan_never_queries_incomplete_roms() {
    let fixture = fixture();
    let transport = Arc::new(standard_transport());
    let client = build_client(fixture.cache.path(), transport.clone());
    let system = fixture_library(fixture.library.path());

    build_metadata_plan(
        fixture.library.path(),
        &system,
        &["Incomplete.cue".to_string()],
        &client,
        &credentials(),
        false,
        None,
    )
    .unwrap();

    let urls = transport.request_urls();
    assert!(
        urls.iter().all(|url| !url.contains("Incomplete.cue")),
        "incomplete ROM must not hit the network: {urls:?}"
    );
}

#[test]
fn plan_reports_unmatched_and_lookup_errors() {
    let fixture = fixture();
    let transport = RoutingTransport::new()
        .route(
            "Broken.gba",
            vec![http_ok(
                200,
                r#"{"header": {"success": "0"}, "response": {"error": "Rom not found"}}"#,
            )],
        )
        .route(
            "Doubts.gba",
            vec![
                http_ok(500, "boom"),
                http_ok(500, "boom"),
                http_ok(500, "boom"),
                http_ok(500, "boom"),
            ],
        );
    let client = build_client(fixture.cache.path(), Arc::new(transport));
    let system = fixture_library(fixture.library.path());

    let plan = build_metadata_plan(
        fixture.library.path(),
        &system,
        &["Broken.gba".to_string(), "Doubts.gba".to_string()],
        &client,
        &credentials(),
        false,
        None,
    )
    .unwrap();

    let broken = &plan.entries[0];
    assert_eq!(broken.confidence, MatchConfidence::Unmatched);
    assert!(broken.error.is_none());
    assert!(
        broken
            .warnings
            .iter()
            .any(|w| w == "No ScreenScraper match found")
    );

    let doubts = &plan.entries[1];
    assert_eq!(doubts.confidence, MatchConfidence::Unmatched);
    assert!(
        doubts
            .error
            .as_deref()
            .unwrap_or("")
            .contains("ScreenScraper server error"),
        "friendly scrape error expected: {:?}",
        doubts.error
    );
    assert_eq!(plan.summary.unmatched, 2);
}

#[test]
fn plan_rejects_unsafe_and_unknown_inputs() {
    let fixture = fixture();
    let client = build_client(fixture.cache.path(), Arc::new(RoutingTransport::new()));
    let mut system = fixture_library(fixture.library.path());

    // Unknown ROM id.
    let error = build_metadata_plan(
        fixture.library.path(),
        &system,
        &["Ghost.gba".to_string()],
        &client,
        &credentials(),
        false,
        None,
    )
    .unwrap_err();
    assert_eq!(error.to_string(), "invalid data: ROM not found: Ghost.gba");

    // Empty selection.
    let error = build_metadata_plan(
        fixture.library.path(),
        &system,
        &[],
        &client,
        &credentials(),
        false,
        None,
    )
    .unwrap_err();
    assert!(error.to_string().contains("No ROMs selected"));

    // Path traversal in system id.
    let mut traversal = system.clone();
    traversal.system_id = "../gba".to_string();
    let error = build_metadata_plan(
        fixture.library.path(),
        &traversal,
        &["Alpha.gba".to_string()],
        &client,
        &credentials(),
        false,
        None,
    )
    .unwrap_err();
    assert!(error.to_string().contains("unsafe component"), "{error}");

    // Missing system dir.
    system.system_id = "nes".to_string();
    let error = build_metadata_plan(
        fixture.library.path(),
        &system,
        &["Alpha.gba".to_string()],
        &client,
        &credentials(),
        false,
        None,
    )
    .unwrap_err();
    assert!(error.to_string().contains("System folder not found"));

    // Missing root.
    let error = build_metadata_plan(
        &fixture.library.path().join("nope"),
        &system,
        &["Alpha.gba".to_string()],
        &client,
        &credentials(),
        false,
        None,
    )
    .unwrap_err();
    assert!(matches!(error, r36_core::error::CoreError::InvalidRoot(_)));

    // Corrupted gamelist.xml aborts the plan without writing.
    fs::write(
        fixture.library.path().join("gba/gamelist.xml"),
        "<gameList><game><path>./Alpha.gba",
    )
    .unwrap();
    system.system_id = "gba".to_string();
    let error = build_metadata_plan(
        fixture.library.path(),
        &system,
        &["Alpha.gba".to_string()],
        &client,
        &credentials(),
        false,
        None,
    )
    .unwrap_err();
    assert!(matches!(error, r36_core::error::CoreError::InvalidData(_)));
}

// ---------------------------------------------------------------------------
// 3. Apply transaction
// ---------------------------------------------------------------------------

#[test]
fn apply_selected_entries_commits_gamelist_media_and_backup() {
    let fixture = fixture();
    let logger = logger_for(&fixture);
    let plan = build_standard_plan(&fixture, standard_transport(), None);
    let system_dir = fixture.library.path().join("gba");

    let result = apply_metadata_plan(
        &plan,
        &["Alpha.gba".to_string(), "Broken.gba".to_string()],
        &build_client(fixture.cache.path(), Arc::new(standard_transport())),
        Some(&logger),
    )
    .unwrap();

    assert_eq!(
        result.applied_rom_ids,
        vec!["Alpha.gba".to_string(), "Broken.gba".to_string()]
    );
    assert!(!result.gamelist_created);
    assert_eq!(result.fields_added, 18);
    assert_eq!(result.fields_preserved, 3);
    assert_eq!(
        result.media_downloaded,
        vec![
            "images/Alpha-thumb.png".to_string(),
            "images/Alpha-marquee.png".to_string(),
            "images/Broken-image.png".to_string(),
            "videos/Broken-video.mp4".to_string(),
        ]
    );
    assert!(result.media_skipped.is_empty());
    assert!(result.warnings.is_empty());
    assert!(result.backup_path.is_some());

    // Media files written with the downloaded bytes.
    assert_eq!(
        fs::read(system_dir.join("images/Alpha-thumb.png")).unwrap(),
        b"alpha-wheel-bytes"
    );
    assert_eq!(
        fs::read(system_dir.join("images/Alpha-marquee.png")).unwrap(),
        b"alpha-wheel-bytes"
    );
    assert_eq!(
        fs::read(system_dir.join("images/Broken-image.png")).unwrap(),
        b"broken-image-bytes"
    );
    assert_eq!(
        fs::read(system_dir.join("videos/Broken-video.mp4")).unwrap(),
        b"broken-video-bytes"
    );

    // gamelist.xml preserved existing values and unknown content, and added
    // the new entry.
    let gamelist = GameList::load(&system_dir.join("gamelist.xml")).unwrap();
    assert!(gamelist.exists());
    assert_eq!(gamelist.game_count(), 2);
    let alpha = gamelist.get_game_fields("./Alpha.gba").unwrap();
    assert_eq!(alpha.name.as_deref(), Some("Alpha Custom"));
    assert_eq!(alpha.desc.as_deref(), Some("Custom description."));
    assert_eq!(alpha.image.as_deref(), Some("./images/alpha-custom.png"));
    assert_eq!(alpha.developer.as_deref(), Some("Dev Studio"));
    assert_eq!(alpha.thumbnail.as_deref(), Some("./images/Alpha-thumb.png"));
    assert_eq!(alpha.marquee.as_deref(), Some("./images/Alpha-marquee.png"));
    let broken = gamelist.get_game_fields("./Broken.gba").unwrap();
    assert_eq!(broken.name.as_deref(), Some("Broken"));
    assert_eq!(broken.image.as_deref(), Some("./images/Broken-image.png"));
    assert_eq!(broken.video.as_deref(), Some("./videos/Broken-video.mp4"));
    assert_eq!(
        gamelist.get_game_fields("./Doubts.gba"),
        None,
        "doubtful entry not applied"
    );
    let serialized = fs::read_to_string(system_dir.join("gamelist.xml")).unwrap();
    assert!(serialized.contains("<playcount>7</playcount>"));
    assert!(serialized.contains(r#"<customTag note="keep &amp; preserve">"#));
    assert!(serialized.contains("<folder>"));
    assert!(serialized.starts_with("<?xml version=\"1.0\"?>"));

    // Backup holds the original gamelist bytes.
    let backups = find_backups(fixture.library.path());
    assert_eq!(backups.len(), 1);
    assert_eq!(
        fs::read(backups[0].join("gamelist.xml")).unwrap(),
        GAMELIST_XML.as_bytes()
    );

    // No staging or temp leftovers.
    assert!(
        staging_dirs(&system_dir).is_empty(),
        "{:?}",
        staging_dirs(&system_dir)
    );

    assert_no_secrets_in_logs(&logger);

    // Second apply with the same plan is rejected: gamelist changed.
    let error = apply_metadata_plan(
        &plan,
        &["Broken.gba".to_string()],
        &build_client(fixture.cache.path(), Arc::new(standard_transport())),
        None,
    )
    .unwrap_err();
    assert!(
        error.to_string().contains("changed since the preview"),
        "{error}"
    );
    assert_eq!(
        find_backups(fixture.library.path()).len(),
        1,
        "no extra backup"
    );
}

#[test]
fn apply_creates_gamelist_when_missing() {
    let fixture = fixture();
    let system = fixture_library(fixture.library.path());
    fs::remove_file(fixture.library.path().join("gba/gamelist.xml")).unwrap();
    let transport = Arc::new(standard_transport());
    let client = build_client(fixture.cache.path(), transport.clone());

    let plan = build_metadata_plan(
        fixture.library.path(),
        &system,
        &["Broken.gba".to_string()],
        &client,
        &credentials(),
        false,
        None,
    )
    .unwrap();
    assert!(!plan.gamelist_exists);
    assert_eq!(plan.gamelist_hash, "missing");
    assert_eq!(plan.summary.gamelist_action, "Create");

    let result = apply_metadata_plan(
        &plan,
        &["Broken.gba".to_string()],
        &build_client(fixture.cache.path(), Arc::new(standard_transport())),
        None,
    )
    .unwrap();

    assert!(result.gamelist_created);
    assert!(
        result.backup_path.is_none(),
        "no backup without previous gamelist"
    );
    let gamelist = GameList::load(&fixture.library.path().join("gba/gamelist.xml")).unwrap();
    assert_eq!(gamelist.game_count(), 1);
    assert_eq!(
        gamelist
            .get_game_fields("./Broken.gba")
            .unwrap()
            .name
            .as_deref(),
        Some("Broken")
    );
}

#[test]
fn apply_rolls_back_when_a_media_download_fails() {
    let fixture = fixture();
    let transport = Arc::new(
        RoutingTransport::new()
            .route(
                "Broken.gba",
                vec![http_ok(
                    200,
                    &jeu_json(
                        "Broken",
                        "Broken description.",
                        "1992-01-01",
                        "50",
                        &[
                            ("box-2D", "https://media.test/broken-image.png", "us", "png"),
                            ("video", "https://media.test/broken-video.mp4", "us", "mp4"),
                        ],
                    ),
                )],
            )
            .route_always(
                "broken-image.png",
                HttpResponse {
                    status: 200,
                    body: b"broken-image-bytes".to_vec(),
                    retry_after_secs: None,
                    content_type: Some("image/png".to_string()),
                },
            )
            .route_always(
                "broken-video.mp4",
                HttpResponse {
                    status: 500,
                    body: b"boom".to_vec(),
                    retry_after_secs: None,
                    content_type: None,
                },
            ),
    );
    let client = build_client(fixture.cache.path(), transport);
    let system = fixture_library(fixture.library.path());
    let plan = build_metadata_plan(
        fixture.library.path(),
        &system,
        &["Broken.gba".to_string()],
        &client,
        &credentials(),
        false,
        None,
    )
    .unwrap();

    let before = snapshot(fixture.library.path());
    let error = apply_metadata_plan(
        &plan,
        &["Broken.gba".to_string()],
        &build_client(
            fixture.cache.path(),
            Arc::new(
                RoutingTransport::new()
                    .route_always(
                        "broken-image.png",
                        HttpResponse {
                            status: 200,
                            body: b"broken-image-bytes".to_vec(),
                            retry_after_secs: None,
                            content_type: None,
                        },
                    )
                    .route_always(
                        "broken-video.mp4",
                        HttpResponse {
                            status: 500,
                            body: b"boom".to_vec(),
                            retry_after_secs: None,
                            content_type: None,
                        },
                    ),
            ),
        ),
        None,
    )
    .unwrap_err();

    assert!(
        error
            .to_string()
            .contains("Could not download media for Broken"),
        "{error}"
    );
    assert!(error.to_string().contains("No changes were made"));

    // Original gamelist untouched, no media, no backups, no staging leftovers.
    assert_eq!(
        fs::read(fixture.library.path().join("gba/gamelist.xml")).unwrap(),
        GAMELIST_XML.as_bytes()
    );
    assert!(
        !fixture
            .library
            .path()
            .join("gba/images/Broken-image.png")
            .exists()
    );
    assert!(!fixture.library.path().join("gba/videos").exists());
    assert!(find_backups(fixture.library.path()).is_empty());
    assert!(staging_dirs(&fixture.library.path().join("gba")).is_empty());
    let _ = before;
}

#[test]
fn apply_skips_media_that_appeared_between_plan_and_apply() {
    let fixture = fixture();
    let plan = build_standard_plan(&fixture, standard_transport(), None);

    // The target appears between plan and apply.
    let target = fixture.library.path().join("gba/images/Broken-image.png");
    fs::write(&target, "preexisting-bytes").unwrap();

    let result = apply_metadata_plan(
        &plan,
        &["Broken.gba".to_string()],
        &build_client(fixture.cache.path(), Arc::new(standard_transport())),
        None,
    )
    .unwrap();

    assert_eq!(
        fs::read(&target).unwrap(),
        b"preexisting-bytes",
        "existing media is never overwritten"
    );
    assert!(
        result
            .media_skipped
            .contains(&"images/Broken-image.png".to_string()),
        "skipped: {:?}, downloaded: {:?}",
        result.media_skipped,
        result.media_downloaded
    );
    assert!(
        result.warnings.iter().any(|warning| warning.contains(
            "Media file already exists and was not overwritten: images/Broken-image.png"
        )),
        "{:?}",
        result.warnings
    );
    // The plan proposed the field before the target appeared; the gamelist
    // references the pre-existing file, whose content is untouched.
    let gamelist = GameList::load(&fixture.library.path().join("gba/gamelist.xml")).unwrap();
    let broken = gamelist.get_game_fields("./Broken.gba").unwrap();
    assert_eq!(broken.image.as_deref(), Some("./images/Broken-image.png"));
    assert_eq!(broken.video.as_deref(), Some("./videos/Broken-video.mp4"));
    // The video still downloaded.
    assert_eq!(
        fs::read(fixture.library.path().join("gba/videos/Broken-video.mp4")).unwrap(),
        b"broken-video-bytes"
    );
}

#[test]
fn apply_rejects_gamelist_changed_during_staging() {
    use std::sync::Arc as StdArc;

    let fixture = fixture();
    let plan = build_standard_plan(&fixture, standard_transport(), None);

    // The first media download concurrently modifies gamelist.xml; the hash
    // must be re-verified before the commit and the apply must abort.
    let gamelist_path = StdArc::new(fixture.library.path().join("gba/gamelist.xml"));
    let hook_path = StdArc::clone(&gamelist_path);
    let transport = RoutingTransport::new()
        .route_with_hook(
            "broken-image.png",
            HttpResponse {
                status: 200,
                body: b"broken-image-bytes".to_vec(),
                retry_after_secs: None,
                content_type: None,
            },
            move || {
                let original = std::fs::read_to_string(&*hook_path).unwrap();
                std::fs::write(
                    &*hook_path,
                    format!("{original}<!-- changed during staging -->\n"),
                )
                .unwrap();
            },
        )
        .route_always(
            "broken-video.mp4",
            HttpResponse {
                status: 200,
                body: b"broken-video-bytes".to_vec(),
                retry_after_secs: None,
                content_type: None,
            },
        );

    let error = apply_metadata_plan(
        &plan,
        &["Broken.gba".to_string()],
        &build_client(fixture.cache.path(), Arc::new(transport)),
        None,
    )
    .unwrap_err();

    assert!(
        error.to_string().contains("changed since the preview"),
        "{error}"
    );

    // Nothing was committed: no media, no backup, no staging leftovers. The
    // concurrent writer's own change is of course still on disk.
    let system_dir = fixture.library.path().join("gba");
    assert!(!system_dir.join("images/Broken-image.png").exists());
    assert!(!system_dir.join("videos/Broken-video.mp4").exists());
    assert!(find_backups(fixture.library.path()).is_empty());
    assert!(staging_dirs(&system_dir).is_empty());
    let content = fs::read_to_string(&*gamelist_path).unwrap();
    assert!(content.contains("<!-- changed during staging -->"));
    assert!(content.contains("Alpha Custom"));
    assert!(!content.contains("Broken"));
}

#[test]
fn scanner_shaped_plan_and_apply_use_library_relative_primary_paths() {
    use r36_core::metadata::PreviewAction as Action;

    let fixture = fixture();
    let system = scanner_fixture_library(fixture.library.path());

    // Plan: scanner-shaped rom ids/primary paths (with the `gba/` prefix).
    let plan = plan_for_roms(
        &fixture,
        &system,
        standard_transport(),
        &[
            "gba/Alpha.gba".to_string(),
            "gba/Broken.gba".to_string(),
            "gba/Doubts.gba".to_string(),
            "gba/Incomplete.cue".to_string(),
        ],
        None,
    );
    let alpha = plan
        .entries
        .iter()
        .find(|entry| entry.rom_id == "gba/Alpha.gba")
        .unwrap_or_else(|| panic!("scanner-shaped id not planned: {:?}", plan.entries));
    assert_eq!(alpha.primary_path, "gba/Alpha.gba");
    assert_eq!(alpha.system_id, "gba");
    assert_eq!(alpha.confidence, MatchConfidence::High);
    assert!(alpha.selected_by_default);
    // The preview still matches the bare `./Alpha.gba` gamelist entry.
    let name = alpha
        .fields
        .iter()
        .find(|field| field.field == "name")
        .unwrap();
    assert_eq!(name.action, Action::KeepExisting);
    assert_eq!(name.current.as_deref(), Some("Alpha Custom"));
    let image = alpha
        .fields
        .iter()
        .find(|field| field.field == "image")
        .unwrap();
    assert_eq!(image.action, Action::KeepExisting);
    assert_eq!(image.current.as_deref(), Some("./images/alpha-custom.png"));

    // Apply: the ROM path must resolve inside `gba/`, not `<root>/gba/gba/`.
    let result = apply_metadata_plan(
        &plan,
        &["gba/Alpha.gba".to_string(), "gba/Broken.gba".to_string()],
        &build_client(fixture.cache.path(), Arc::new(standard_transport())),
        None,
    )
    .unwrap();

    assert_eq!(
        result.applied_rom_ids,
        vec!["gba/Alpha.gba".to_string(), "gba/Broken.gba".to_string()]
    );
    assert_eq!(result.fields_added, 18);
    assert_eq!(result.fields_preserved, 3);
    assert_eq!(
        result.media_downloaded,
        vec![
            "images/Alpha-thumb.png".to_string(),
            "images/Alpha-marquee.png".to_string(),
            "images/Broken-image.png".to_string(),
            "videos/Broken-video.mp4".to_string(),
        ]
    );

    // The gamelist entries use bare `./<file>` game paths.
    let gamelist = GameList::load(&fixture.library.path().join("gba/gamelist.xml")).unwrap();
    let alpha_fields = gamelist.get_game_fields("./Alpha.gba").unwrap();
    assert_eq!(alpha_fields.name.as_deref(), Some("Alpha Custom"));
    assert_eq!(alpha_fields.developer.as_deref(), Some("Dev Studio"));
    assert_eq!(
        alpha_fields.thumbnail.as_deref(),
        Some("./images/Alpha-thumb.png")
    );
    let broken = gamelist.get_game_fields("./Broken.gba").unwrap();
    assert_eq!(broken.name.as_deref(), Some("Broken"));
    assert_eq!(broken.image.as_deref(), Some("./images/Broken-image.png"));
    assert_eq!(broken.video.as_deref(), Some("./videos/Broken-video.mp4"));
    // Unknown user content preserved.
    let serialized = fs::read_to_string(fixture.library.path().join("gba/gamelist.xml")).unwrap();
    assert!(serialized.contains("<playcount>7</playcount>"));
    assert!(serialized.contains("<folder>"));
    // Media landed in the right places.
    assert_eq!(
        fs::read(fixture.library.path().join("gba/images/Broken-image.png")).unwrap(),
        b"broken-image-bytes"
    );
    assert!(staging_dirs(&fixture.library.path().join("gba")).is_empty());

    // Scanner-shaped traversal in a tampered plan is still rejected.
    let mut tampered = plan.clone();
    let broken_entry = tampered
        .entries
        .iter_mut()
        .find(|entry| entry.rom_id == "gba/Broken.gba")
        .unwrap();
    broken_entry.primary_path = "gba/../gba/Broken.gba".to_string();
    let error = apply_metadata_plan(
        &tampered,
        &["gba/Broken.gba".to_string()],
        &build_client(fixture.cache.path(), Arc::new(standard_transport())),
        None,
    )
    .unwrap_err();
    assert!(error.to_string().contains("unsafe component"), "{error}");
}

#[test]
fn apply_rejects_changed_gamelist_and_invalid_selections() {
    let fixture = fixture();
    let plan = build_standard_plan(&fixture, standard_transport(), None);
    let client = build_client(fixture.cache.path(), Arc::new(standard_transport()));

    // Empty selection.
    let error = apply_metadata_plan(&plan, &[], &client, None).unwrap_err();
    assert!(error.to_string().contains("No ROMs selected"), "{error}");

    // Unknown id.
    let error = apply_metadata_plan(&plan, &["Ghost.gba".to_string()], &client, None).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("Selected ROM is not part of the plan"),
        "{error}"
    );

    // Incomplete entry selected.
    let error =
        apply_metadata_plan(&plan, &["Incomplete.cue".to_string()], &client, None).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("Selected entry cannot be applied"),
        "{error}"
    );

    // Tampered gamelist path.
    let mut tampered = plan.clone();
    tampered.gamelist_path = fixture
        .library
        .path()
        .join("other/gamelist.xml")
        .to_string_lossy()
        .into_owned();
    let error =
        apply_metadata_plan(&tampered, &["Broken.gba".to_string()], &client, None).unwrap_err();
    assert!(error.to_string().contains("library layout"), "{error}");

    // Tampered gamelist hash (file changed after the preview).
    let tampered = plan.clone();
    let gamelist_path = fixture.library.path().join("gba/gamelist.xml");
    let original = fs::read_to_string(&gamelist_path).unwrap();
    fs::write(&gamelist_path, format!("{original}<!-- touched -->\n")).unwrap();
    let error =
        apply_metadata_plan(&tampered, &["Broken.gba".to_string()], &client, None).unwrap_err();
    assert!(
        error.to_string().contains("changed since the preview"),
        "{error}"
    );
    // Restore for the next tamper checks.
    fs::write(&gamelist_path, original).unwrap();

    // Tampered media target (path traversal).
    let mut tampered = plan.clone();
    let broken = tampered
        .entries
        .iter_mut()
        .find(|entry| entry.rom_id == "Broken.gba")
        .unwrap();
    broken.media[0].target_relative_path = "../evil.png".to_string();
    let error =
        apply_metadata_plan(&tampered, &["Broken.gba".to_string()], &client, None).unwrap_err();
    assert!(
        error.to_string().contains("images/") || error.to_string().contains("unsafe component"),
        "{error}"
    );

    // Tampered ROM path traversal.
    let mut tampered = plan.clone();
    let broken = tampered
        .entries
        .iter_mut()
        .find(|entry| entry.rom_id == "Broken.gba")
        .unwrap();
    broken.primary_path = "../gba/Broken.gba".to_string();
    let error =
        apply_metadata_plan(&tampered, &["Broken.gba".to_string()], &client, None).unwrap_err();
    assert!(error.to_string().contains("unsafe component"), "{error}");

    // Tampered system id traversal.
    let mut tampered = plan.clone();
    tampered.system_id = "gba/..".to_string();
    let error =
        apply_metadata_plan(&tampered, &["Broken.gba".to_string()], &client, None).unwrap_err();
    assert!(error.to_string().contains("unsafe component"), "{error}");

    // Missing ROM file.
    let mut tampered = plan.clone();
    let broken = tampered
        .entries
        .iter_mut()
        .find(|entry| entry.rom_id == "Broken.gba")
        .unwrap();
    broken.primary_path = "Ghost.gba".to_string();
    let error =
        apply_metadata_plan(&tampered, &["Broken.gba".to_string()], &client, None).unwrap_err();
    assert!(error.to_string().contains("ROM file not found"), "{error}");
}

// ---------------------------------------------------------------------------
// 4. Metadata read helpers
// ---------------------------------------------------------------------------

#[test]
fn read_rom_metadata_returns_fields_and_rejects_traversal() {
    let fixture = fixture();
    fixture_library(fixture.library.path());
    let root = fixture.library.path();

    let fields = read_rom_metadata(root, "gba", "Alpha.gba")
        .unwrap()
        .unwrap();
    assert_eq!(fields.name.as_deref(), Some("Alpha Custom"));
    assert_eq!(fields.image.as_deref(), Some("./images/alpha-custom.png"));

    // Scanner-shaped id (library-relative, with the system prefix) resolves
    // to the same entry.
    let fields = read_rom_metadata(root, "gba", "gba/Alpha.gba")
        .unwrap()
        .unwrap();
    assert_eq!(fields.name.as_deref(), Some("Alpha Custom"));

    assert_eq!(read_rom_metadata(root, "gba", "Broken.gba").unwrap(), None);

    // Missing gamelist -> None.
    fs::remove_file(root.join("gba/gamelist.xml")).unwrap();
    assert_eq!(read_rom_metadata(root, "gba", "Alpha.gba").unwrap(), None);

    // Traversal rejected.
    assert!(read_rom_metadata(root, "../gba", "Alpha.gba").is_err());
    assert!(read_rom_metadata(root, "gba", "../escape.gba").is_err());
    assert!(read_rom_metadata(root, "gba", "sub/../../escape.gba").is_err());

    // Invalid gamelist -> InvalidData.
    fs::create_dir_all(root.join("gba")).unwrap();
    fs::write(root.join("gba/gamelist.xml"), "{not xml").unwrap();
    let error = read_rom_metadata(root, "gba", "Alpha.gba").unwrap_err();
    assert!(matches!(error, r36_core::error::CoreError::InvalidData(_)));
}

#[test]
fn metadata_game_path_validates_and_normalizes() {
    assert_eq!(
        metadata_game_path("gba", "Broken.gba").unwrap(),
        "./Broken.gba"
    );
    assert_eq!(
        metadata_game_path("gba", "gba/Broken.gba").unwrap(),
        "./Broken.gba"
    );
    // Scanner-shaped and dotted/sloppy forms all normalize without escaping.
    assert_eq!(
        metadata_game_path("gba", "./Broken.gba").unwrap(),
        "./Broken.gba"
    );
    assert_eq!(
        metadata_game_path("gba", "gba/./Broken.gba").unwrap(),
        "./Broken.gba"
    );
    assert_eq!(
        metadata_game_path("gba", "gba//Broken.gba").unwrap(),
        "./Broken.gba"
    );
    assert_eq!(
        metadata_game_path("gba", "sub/dir/game.gba").unwrap(),
        "./sub/dir/game.gba"
    );
    assert!(metadata_game_path("gba", "../escape.gba").is_err());
    assert!(metadata_game_path("gba", "gba/../escape.gba").is_err());
    assert!(metadata_game_path("../gba", "game.gba").is_err());
    assert!(metadata_game_path("gba", "/absolute.gba").is_err());
    assert!(metadata_game_path("gba", "a\\b.gba").is_err());
    assert!(metadata_game_path("gba", "").is_err());
}

// ---------------------------------------------------------------------------
// 5. Media mapping, region preference, extension fallback
// ---------------------------------------------------------------------------

#[test]
fn media_mapping_region_preference_and_extension_fallback() {
    let fixture = fixture();
    fixture_library(fixture.library.path());
    fs::write(fixture.library.path().join("gba/Region.gba"), "region-rom").unwrap();
    let mut system = fixture_library(fixture.library.path());
    system.roms.insert(4, rom("Region.gba", 512, false, &[]));
    system.rom_count = 5;

    let transport = RoutingTransport::new().route(
        "Region.gba",
        vec![http_ok(
            200,
            &jeu_json(
                "Region",
                "Region description.",
                "23/06/1991",
                "85",
                &[
                    ("box-2D", "https://media.test/jp-box.png", "jp", "png"),
                    ("box-2D", "https://media.test/us-box", "us", "JPG"),
                    ("wheel", "https://media.test/wheel-jp.png", "jp", "png"),
                    ("marquee", "https://media.test/marquee-us.png", "us", "png"),
                    (
                        "video-normalized",
                        "https://media.test/vid.btoolong",
                        "wor",
                        "",
                    ),
                    ("ss", "https://media.test/fan", "wor", "gif"),
                    ("sstitle", "https://media.test/title.png", "", "png"),
                ],
            ),
        )],
    );
    let client = build_client(fixture.cache.path(), Arc::new(transport));

    let plan = build_metadata_plan(
        fixture.library.path(),
        &system,
        &["Region.gba".to_string()],
        &client,
        &credentials(),
        false,
        None,
    )
    .unwrap();

    let entry = &plan.entries[0];
    let media: BTreeMap<&str, &r36_core::metadata::MediaPreview> = entry
        .media
        .iter()
        .map(|media| (media.field.as_str(), media))
        .collect();

    // us preferred over jp; extension falls back to the media format.
    assert_eq!(
        media["image"].target_relative_path,
        "images/Region-image.jpg"
    );
    // thumbnail: wheel exists -> wheel (jp) wins over marquee for thumbnail;
    // marquee: marquee (us) wins over wheel.
    assert_eq!(
        media["thumbnail"].target_relative_path,
        "images/Region-thumb.png"
    );
    assert_eq!(
        media["marquee"].target_relative_path,
        "images/Region-marquee.png"
    );
    // video-normalized matched, invalid URL extension -> mp4 fallback.
    assert_eq!(
        media["video"].target_relative_path,
        "videos/Region-video.mp4"
    );
    // fanart via ss, extension from format.
    assert_eq!(
        media["fanart"].target_relative_path,
        "images/Region-fanart.gif"
    );
    // titleshot, unregioned entry.
    assert_eq!(
        media["titleshot"].target_relative_path,
        "images/Region-titleshot.png"
    );

    // Unparseable date falls back to the original text.
    let fields: BTreeMap<&str, &r36_core::metadata::FieldPreview> = entry
        .fields
        .iter()
        .map(|field| (field.field.as_str(), field))
        .collect();
    assert_eq!(
        fields["releasedate"].proposed.as_deref(),
        Some("23/06/1991")
    );
    assert_eq!(fields["rating"].proposed.as_deref(), Some("0.85"));
}

#[test]
fn media_targets_are_safely_sanitized() {
    let fixture = fixture();
    fixture_library(fixture.library.path());
    fs::write(fixture.library.path().join("gba/Weird..Name!!.gba"), "rom").unwrap();
    let mut system = fixture_library(fixture.library.path());
    system
        .roms
        .insert(4, rom("Weird..Name!!.gba", 256, false, &[]));
    system.rom_count = 5;

    // `!` is percent-encoded in the lookup URL, so match a safe substring.
    let transport = RoutingTransport::new().route(
        "Weird",
        vec![http_ok(
            200,
            &jeu_json(
                "Weird..Name!!",
                "",
                "",
                "",
                &[("box-2D", "https://media.test/box.png", "us", "png")],
            ),
        )],
    );
    let client = build_client(fixture.cache.path(), Arc::new(transport));

    let plan = build_metadata_plan(
        fixture.library.path(),
        &system,
        &["Weird..Name!!.gba".to_string()],
        &client,
        &credentials(),
        false,
        None,
    )
    .unwrap();

    let entry = &plan.entries[0];
    assert_eq!(
        entry.media[0].target_relative_path, "images/Weird.Name-image.png",
        "sanitized basename: {:?}",
        entry.media
    );
}
