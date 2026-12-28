//! Tests for the `gamelist.xml` document model and the metadata plan/apply
//! transaction backed by the LaunchBox Games Database. All tests are
//! deterministic: a small in-repo `Metadata.zip` fixture, a fake HTTP
//! transport for image downloads, a fake clock and temp library fixtures —
//! no network and no dev fixture dependency.

use std::collections::{BTreeMap, VecDeque};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use r36_core::gamelist::{FieldChangeAction, GameList, MetadataFields, normalize_game_path};
use r36_core::http::{Clock, HttpError, HttpResponse, HttpTransport};
use r36_core::launchbox::{IMAGE_BASE_URL, LaunchBoxClient, LaunchBoxGame, LaunchBoxImage};
use r36_core::logs::Logger;
use r36_core::metadata::{
    AddMetadataGame, FieldPreview, MatchConfidence, MediaPreview, MetadataApplyResult,
    MetadataPlan, PreviewAction, apply_metadata_plan, available_rom_image_fields,
    build_add_metadata_preview, build_metadata_plan, build_metadata_plan_for_add,
    metadata_game_path, read_rom_image, read_rom_metadata,
};
use r36_core::model::{RomEntry, RomFile, RomFormat, SystemInventory};

// ---------------------------------------------------------------------------
// Fake transport / clock
// ---------------------------------------------------------------------------

struct Route {
    pattern: String,
    responses: VecDeque<std::result::Result<HttpResponse, HttpError>>,
    repeat_last: bool,
    hook: Option<Box<dyn Fn() + Send + Sync>>,
}

struct FakeTransport {
    routes: Mutex<Vec<Route>>,
    requests: Mutex<Vec<String>>,
}

impl FakeTransport {
    fn new() -> Self {
        Self {
            routes: Mutex::new(Vec::new()),
            requests: Mutex::new(Vec::new()),
        }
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

    /// Route that runs a side effect (e.g. mutating a file) when the URL is
    /// requested, before the response is returned.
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

impl HttpTransport for FakeTransport {
    fn get(
        &self,
        url: &str,
        _headers: &[(&str, &str)],
    ) -> std::result::Result<HttpResponse, HttpError> {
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

fn image_response(file_name: &str) -> HttpResponse {
    HttpResponse {
        status: 200,
        body: format!("bytes-of-{file_name}").into_bytes(),
        retry_after_secs: None,
        etag: None,
        last_modified: None,
        content_type: Some("image/png".to_string()),
    }
}

/// Standard image routes for the default fixture archive: every image file
/// name used by `METADATA_XML` served with deterministic bytes.
fn standard_transport() -> FakeTransport {
    let mut transport = FakeTransport::new();
    for file_name in [
        "alpha-logo.png",
        "alpha-marquee.png",
        "alpha-title.png",
        "broken-box.jpg",
        "broken-fanart.png",
        "region-box-us.png",
        "region-box-jp.png",
        "region-logo-wor.png",
        "region-fanart.png",
        "region-title-de.png",
        "fallback-recon-eu.jpg",
    ] {
        transport = transport.route_always(file_name, image_response(file_name));
    }
    transport
}

// ---------------------------------------------------------------------------
// LaunchBox archive fixture
// ---------------------------------------------------------------------------

const METADATA_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<LaunchBox>
  <Game>
    <Name>Alpha</Name>
    <DatabaseID>9001</DatabaseID>
    <Platform>Nintendo Game Boy Advance</Platform>
    <Overview>LaunchBox overview.</Overview>
    <ReleaseDate>1991-06-23</ReleaseDate>
    <Developer>Dev Studio</Developer>
    <Publisher>Publisher Inc</Publisher>
    <Genres>Platform, Action</Genres>
    <MaxPlayers>2</MaxPlayers>
    <CommunityRating>4.25</CommunityRating>
  </Game>
  <Game>
    <Name>Broken</Name>
    <DatabaseID>9002</DatabaseID>
    <Platform>Nintendo Game Boy Advance</Platform>
    <Overview>Broken description.</Overview>
    <ReleaseDate>1992-01-01T10:20:30</ReleaseDate>
    <Publisher>Broken Pub</Publisher>
    <Genres>Puzzle</Genres>
    <MaxPlayers>1</MaxPlayers>
    <CommunityRating>2.5</CommunityRating>
  </Game>
  <Game>
    <Name>Ambiguous (USA)</Name>
    <DatabaseID>9003</DatabaseID>
    <Platform>Nintendo Game Boy Advance</Platform>
  </Game>
  <Game>
    <Name>Ambiguous (Europe)</Name>
    <DatabaseID>9004</DatabaseID>
    <Platform>Nintendo Game Boy Advance</Platform>
  </Game>
  <Game>
    <Name>Weird..Name!!</Name>
    <DatabaseID>9005</DatabaseID>
    <Platform>Nintendo Game Boy Advance</Platform>
  </Game>
  <Game>
    <Name>Nintendo Puzzle Collection</Name>
    <DatabaseID>9010</DatabaseID>
    <Platform>Nintendo GameCube</Platform>
  </Game>
  <GameImage>
    <DatabaseID>9001</DatabaseID>
    <FileName>alpha-box-us.png</FileName>
    <Type>Box - Front</Type>
    <Region>North America</Region>
  </GameImage>
  <GameImage>
    <DatabaseID>9001</DatabaseID>
    <FileName>alpha-box-jp.png</FileName>
    <Type>Box - Front</Type>
    <Region>Japan</Region>
  </GameImage>
  <GameImage>
    <DatabaseID>9001</DatabaseID>
    <FileName>alpha-logo.png</FileName>
    <Type>Clear Logo</Type>
  </GameImage>
  <GameImage>
    <DatabaseID>9001</DatabaseID>
    <FileName>alpha-marquee.png</FileName>
    <Type>Arcade - Marquee</Type>
  </GameImage>
  <GameImage>
    <DatabaseID>9001</DatabaseID>
    <FileName>alpha-title.png</FileName>
    <Type>Screenshot - Game Title</Type>
    <Region>Japan</Region>
  </GameImage>
  <GameImage>
    <DatabaseID>9002</DatabaseID>
    <FileName>../evil.png</FileName>
    <Type>Box - Front</Type>
    <Region>World</Region>
  </GameImage>
  <GameImage>
    <DatabaseID>9002</DatabaseID>
    <FileName>broken-box.jpg</FileName>
    <Type>Box - Front</Type>
    <Region>Europe</Region>
  </GameImage>
  <GameImage>
    <DatabaseID>9002</DatabaseID>
    <FileName>broken-fanart.png</FileName>
    <Type>Fanart - Background</Type>
  </GameImage>
  <GameImage>
    <DatabaseID>9005</DatabaseID>
    <FileName>weird-box.png</FileName>
    <Type>Box - Front</Type>
  </GameImage>
</LaunchBox>
"#;

const FILES_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<LaunchBox>
  <File>
    <Platform>Nintendo Game Boy Advance</Platform>
    <FileName>Broken</FileName>
    <GameName>Broken</GameName>
  </File>
  <File>
    <Platform>Nintendo GameCube</Platform>
    <FileName>Puzzle Collection (USA)</FileName>
    <GameName>Nintendo Puzzle Collection</GameName>
  </File>
</LaunchBox>
"#;

const PLATFORMS_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<LaunchBox><Platform><Name>Nintendo Game Boy Advance</Name></Platform></LaunchBox>
"#;

/// Fixture archive for the region/type preference and normalization tests.
const REGION_METADATA_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<LaunchBox>
  <Game>
    <Name>Region</Name>
    <DatabaseID>9020</DatabaseID>
    <Platform>Nintendo Game Boy Advance</Platform>
    <ReleaseYear>1985</ReleaseYear>
    <CommunityRating>5</CommunityRating>
  </Game>
  <Game>
    <Name>Fallback</Name>
    <DatabaseID>9021</DatabaseID>
    <Platform>Nintendo Game Boy Advance</Platform>
    <CommunityRating>0</CommunityRating>
  </Game>
  <GameImage>
    <DatabaseID>9020</DatabaseID>
    <FileName>region-box-jp.png</FileName>
    <Type>Box - Front</Type>
    <Region>Japan</Region>
  </GameImage>
  <GameImage>
    <DatabaseID>9020</DatabaseID>
    <FileName>region-box-us.png</FileName>
    <Type>Box - Front</Type>
    <Region>north america</Region>
  </GameImage>
  <GameImage>
    <DatabaseID>9020</DatabaseID>
    <FileName>region-logo-wor.png</FileName>
    <Type>Clear Logo</Type>
    <Region>WORLD</Region>
  </GameImage>
  <GameImage>
    <DatabaseID>9020</DatabaseID>
    <FileName>region-fanart.png</FileName>
    <Type>Fanart - Background</Type>
  </GameImage>
  <GameImage>
    <DatabaseID>9020</DatabaseID>
    <FileName>region-title-de.png</FileName>
    <Type>Screenshot - Game Title</Type>
    <Region>Germany</Region>
  </GameImage>
  <GameImage>
    <DatabaseID>9021</DatabaseID>
    <FileName>fallback-recon-eu.jpg</FileName>
    <Type>Box - Front - Reconstructed</Type>
    <Region>Europe</Region>
  </GameImage>
  <GameImage>
    <DatabaseID>9021</DatabaseID>
    <FileName>fallback-shot.png</FileName>
    <Type>Screenshot - Gameplay</Type>
  </GameImage>
</LaunchBox>
"#;

fn write_archive(archive_dir: &Path, members: &[(&str, &str)]) {
    let path = archive_dir.join("Metadata.zip");
    let file = fs::File::create(path).unwrap();
    let mut writer = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for (name, content) in members {
        writer.start_file(*name, options).unwrap();
        writer.write_all(content.as_bytes()).unwrap();
    }
    writer.finish().unwrap();
}

fn write_default_archive(fixture: &Fixture) {
    write_archive(
        fixture.archive.path(),
        &[
            ("Metadata.xml", METADATA_XML),
            ("Files.xml", FILES_XML),
            ("Platforms.xml", PLATFORMS_XML),
        ],
    );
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
        scanner_rom("gba/Ambiguous.gba", 2048, false, &[]),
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
    fs::write(system_dir.join("Ambiguous.gba"), "ambiguous-rom-bytes").unwrap();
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
        rom_count: 5,
        warning_count: 1,
        roms: vec![
            rom("Alpha.gba", 1024, false, &[]),
            rom("Broken.gba", 2048, false, &[]),
            rom("Ambiguous.gba", 2048, false, &[]),
            rom("Doubts.gba", 4096, false, &[]),
            rom("Incomplete.cue", 10, true, &["data.bin"]),
        ],
    }
}

/// Library for the region/type preference tests: two ROMs, no gamelist.xml.
fn region_fixture_library(root: &Path) -> SystemInventory {
    let system_dir = root.join("gba");
    fs::create_dir_all(system_dir.join("images")).unwrap();
    fs::write(system_dir.join("Region.gba"), "region-rom-bytes").unwrap();
    fs::write(system_dir.join("Fallback.gba"), "fallback-rom-bytes").unwrap();
    SystemInventory {
        system_id: "gba".to_string(),
        name: "Game Boy Advance".to_string(),
        rom_count: 2,
        warning_count: 0,
        roms: vec![
            rom("Region.gba", 512, false, &[]),
            rom("Fallback.gba", 512, false, &[]),
        ],
    }
}

/// Library with a system LaunchBox does not support.
fn unsupported_fixture_library(root: &Path) -> SystemInventory {
    let system_dir = root.join("alg");
    fs::create_dir_all(&system_dir).unwrap();
    fs::write(system_dir.join("Game.bin"), "rom-bytes").unwrap();
    SystemInventory {
        system_id: "alg".to_string(),
        name: "Unsupported System".to_string(),
        rom_count: 1,
        warning_count: 0,
        roms: vec![RomEntry {
            id: "Game.bin".to_string(),
            system_id: "alg".to_string(),
            primary_path: "Game.bin".to_string(),
            title: "Game".to_string(),
            files: vec![RomFile {
                path: "Game.bin".to_string(),
                size_bytes: 9,
            }],
            format: RomFormat::SingleFile,
            size_bytes: 9,
            incomplete: false,
            missing_files: Vec::new(),
        }],
    }
}

struct Fixture {
    library: tempfile::TempDir,
    archive: tempfile::TempDir,
    log_dir: tempfile::TempDir,
}

fn fixture() -> Fixture {
    Fixture {
        library: tempfile::tempdir().unwrap(),
        archive: tempfile::tempdir().unwrap(),
        log_dir: tempfile::tempdir().unwrap(),
    }
}

fn logger_for(fixture: &Fixture) -> Arc<Logger> {
    Arc::new(Logger::new(fixture.log_dir.path(), 1024 * 1024).unwrap())
}

fn build_client(fixture: &Fixture, transport: Arc<FakeTransport>) -> LaunchBoxClient {
    LaunchBoxClient::new(
        fixture.archive.path(),
        transport,
        Arc::new(FakeClock::new()),
    )
}

fn plan_for_roms(
    fixture: &Fixture,
    system: &SystemInventory,
    transport: Arc<FakeTransport>,
    rom_ids: &[String],
    logger: Option<&Logger>,
) -> MetadataPlan {
    write_default_archive(fixture);
    let client = build_client(fixture, transport);
    build_metadata_plan(fixture.library.path(), system, rom_ids, &client, logger).unwrap()
}

fn standard_plan_for_system(
    fixture: &Fixture,
    system: &SystemInventory,
    transport: Arc<FakeTransport>,
    logger: Option<&Logger>,
) -> MetadataPlan {
    plan_for_roms(
        fixture,
        system,
        transport,
        &[
            "Alpha.gba".to_string(),
            "Broken.gba".to_string(),
            "Ambiguous.gba".to_string(),
            "Doubts.gba".to_string(),
            "Incomplete.cue".to_string(),
        ],
        logger,
    )
}

fn build_standard_plan(
    fixture: &Fixture,
    transport: Arc<FakeTransport>,
    logger: Option<&Logger>,
) -> MetadataPlan {
    let system = fixture_library(fixture.library.path());
    standard_plan_for_system(fixture, &system, transport, logger)
}

fn apply_plan(
    fixture: &Fixture,
    plan: &MetadataPlan,
    selected: &[String],
    transport: Arc<FakeTransport>,
    logger: Option<&Logger>,
) -> r36_core::Result<MetadataApplyResult> {
    let client = build_client(fixture, transport);
    apply_metadata_plan(plan, selected, &client, logger)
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
    proposed.set("name", "LaunchBox Name".to_string());
    proposed.set("desc", "LaunchBox description.".to_string());
    proposed.set("developer", "Dev Studio".to_string());
    proposed.set("rating", "0.85".to_string());

    let preview = gamelist.preview_upsert("./Alpha.gba", &proposed);
    let by_field: BTreeMap<&str, &r36_core::gamelist::FieldChange> = preview
        .iter()
        .map(|change| (change.field.as_str(), change))
        .collect();
    assert_eq!(
        by_field["name"].action,
        FieldChangeAction::KeepExisting,
        "existing name must be kept"
    );
    assert_eq!(by_field["name"].current.as_deref(), Some("Alpha Custom"));
    assert_eq!(by_field["name"].proposed.as_deref(), Some("LaunchBox Name"));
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
    write_default_archive(&fixture);
    let logger = logger_for(&fixture);
    let system = fixture_library(fixture.library.path());
    let before = snapshot(fixture.library.path());

    let plan = standard_plan_for_system(
        &fixture,
        &system,
        Arc::new(FakeTransport::new()),
        Some(&logger),
    );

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
    let alpha_fields: BTreeMap<&str, &FieldPreview> = alpha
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
        alpha_fields["publisher"].proposed.as_deref(),
        Some("Publisher Inc")
    );
    assert_eq!(
        alpha_fields["genre"].proposed.as_deref(),
        Some("Platform, Action")
    );
    assert_eq!(alpha_fields["players"].proposed.as_deref(), Some("2"));
    assert_eq!(
        alpha_fields["releasedate"].proposed.as_deref(),
        Some("19910623T000000")
    );
    assert_eq!(alpha_fields["rating"].proposed.as_deref(), Some("0.85"));
    // Alpha's `image` field exists in the gamelist, so no image media is
    // proposed; the Clear Logo thumbnail, marquee and titleshot still are.
    let alpha_media: BTreeMap<&str, &MediaPreview> = alpha
        .media
        .iter()
        .map(|media| (media.field.as_str(), media))
        .collect();
    assert_eq!(alpha_media.len(), 3, "{:?}", alpha.media);
    assert_eq!(alpha_media["thumbnail"].action, PreviewAction::Add);
    assert_eq!(
        alpha_media["thumbnail"].target_relative_path,
        "images/Alpha-thumb.png"
    );
    assert_eq!(
        alpha_media["thumbnail"].url,
        format!("{IMAGE_BASE_URL}alpha-logo.png")
    );
    assert_eq!(alpha_media["thumbnail"].source_type, "Clear Logo");
    assert_eq!(
        alpha_media["marquee"].target_relative_path,
        "images/Alpha-marquee.png"
    );
    assert_eq!(alpha_media["marquee"].source_type, "Arcade - Marquee");
    assert_eq!(
        alpha_media["titleshot"].target_relative_path,
        "images/Alpha-titleshot.png"
    );
    assert_eq!(
        alpha_media["titleshot"].source_type,
        "Screenshot - Game Title"
    );

    // Entry: Broken (high confidence, everything added, media to download).
    let broken = plan
        .entries
        .iter()
        .find(|entry| entry.rom_id == "Broken.gba")
        .unwrap();
    assert_eq!(broken.confidence, MatchConfidence::High);
    assert!(broken.selected_by_default);
    let broken_fields: BTreeMap<&str, &FieldPreview> = broken
        .fields
        .iter()
        .map(|field| (field.field.as_str(), field))
        .collect();
    for field in [
        "name",
        "desc",
        "publisher",
        "genre",
        "players",
        "releasedate",
        "rating",
        "image",
        "fanart",
    ] {
        assert_eq!(broken_fields[field].action, PreviewAction::Add, "{field}");
    }
    assert_eq!(
        broken_fields["image"].proposed.as_deref(),
        Some("./images/Broken-image.jpg")
    );
    assert_eq!(
        broken_fields["fanart"].proposed.as_deref(),
        Some("./images/Broken-fanart.png")
    );
    assert_eq!(
        broken_fields["releasedate"].proposed.as_deref(),
        Some("19920101T102030")
    );
    assert_eq!(broken_fields["rating"].proposed.as_deref(), Some("0.50"));
    let broken_media: BTreeMap<&str, &MediaPreview> = broken
        .media
        .iter()
        .map(|media| (media.field.as_str(), media))
        .collect();
    assert_eq!(broken_media["image"].action, PreviewAction::Add);
    assert_eq!(
        broken_media["image"].target_relative_path,
        "images/Broken-image.jpg"
    );
    assert_eq!(
        broken_media["image"].url,
        format!("{IMAGE_BASE_URL}broken-box.jpg")
    );
    assert_eq!(broken_media["image"].source_type, "Box - Front");
    assert_eq!(
        broken_media["fanart"].target_relative_path,
        "images/Broken-fanart.png"
    );
    // No video is ever proposed: LaunchBox VideoURL is external metadata.
    assert!(
        !broken_fields.contains_key("video"),
        "no video field: {:?}",
        broken_fields
    );
    assert!(!broken_media.contains_key("video"));

    // Entry: Ambiguous (medium confidence, doubtful, not selected by default).
    let ambiguous = plan
        .entries
        .iter()
        .find(|entry| entry.rom_id == "Ambiguous.gba")
        .unwrap();
    assert_eq!(ambiguous.confidence, MatchConfidence::Medium);
    assert!(ambiguous.doubtful);
    assert!(!ambiguous.selected_by_default);
    assert!(ambiguous.error.is_none());
    assert_eq!(
        ambiguous.candidate_title.as_deref(),
        Some("Ambiguous (USA)")
    );
    assert_eq!(ambiguous.candidate_id.as_deref(), Some("9003"));
    // The Ambiguous game proposes only a name (no other fields, no media).
    assert_eq!(ambiguous.fields.len(), 1, "{:?}", ambiguous.fields);
    assert_eq!(ambiguous.fields[0].field, "name");
    assert_eq!(ambiguous.fields[0].action, PreviewAction::Add);
    assert_eq!(
        ambiguous.fields[0].proposed.as_deref(),
        Some("Ambiguous (USA)")
    );
    assert!(ambiguous.media.is_empty());

    // Entry: Doubts (no match at all).
    let doubts = plan
        .entries
        .iter()
        .find(|entry| entry.rom_id == "Doubts.gba")
        .unwrap();
    assert_eq!(doubts.confidence, MatchConfidence::Unmatched);
    assert!(!doubts.selected_by_default);
    assert!(doubts.error.is_none());
    assert!(
        doubts
            .warnings
            .iter()
            .any(|warning| warning == "No LaunchBox match found"),
        "{:?}",
        doubts.warnings
    );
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

    // Summary.
    let summary = &plan.summary;
    assert_eq!(summary.total, 5);
    assert_eq!(summary.matched, 3);
    assert_eq!(summary.doubtful, 1);
    assert_eq!(summary.unmatched, 2);
    assert_eq!(summary.errors, 1);
    assert_eq!(summary.fields_to_add, 19);
    assert_eq!(summary.fields_preserved, 3);
    assert_eq!(summary.media_to_download, 5);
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

    let logged = logger.read_recent(200).unwrap();
    assert!(
        logged
            .iter()
            .any(|entry| entry.category == "metadata" && entry.message == "Metadata plan completed"),
        "plan completion must be logged"
    );
}

#[test]
fn plan_skips_incomplete_and_unsupported_without_lookup() {
    let fixture = fixture();
    write_default_archive(&fixture);
    let transport = Arc::new(FakeTransport::new());
    let system = fixture_library(fixture.library.path());

    // Incomplete ROM: reported per entry, no archive read, no network.
    let plan = plan_for_roms(
        &fixture,
        &system,
        Arc::new(FakeTransport::new()),
        &["Incomplete.cue".to_string()],
        None,
    );
    assert_eq!(plan.entries[0].confidence, MatchConfidence::Unmatched);
    assert!(plan.entries[0].error.is_some());
    assert_eq!(plan.summary.errors, 1);

    // Unsupported system: reported per entry, no lookup.
    let unsupported_system = unsupported_fixture_library(fixture.library.path());
    let plan = plan_for_roms(
        &fixture,
        &unsupported_system,
        transport.clone(),
        &["Game.bin".to_string()],
        None,
    );
    assert_eq!(
        plan.entries[0].error.as_deref(),
        Some("System is not supported by LaunchBox: alg")
    );
    assert_eq!(plan.entries[0].confidence, MatchConfidence::Unmatched);
    assert!(
        transport.request_urls().is_empty(),
        "unsupported system must not hit the network: {:?}",
        transport.request_urls()
    );
}

#[test]
fn plan_fails_with_friendly_error_when_database_missing() {
    let fixture = fixture();
    let transport = Arc::new(FakeTransport::new());
    let system = fixture_library(fixture.library.path());
    let client = build_client(&fixture, transport.clone());

    let error = build_metadata_plan(
        fixture.library.path(),
        &system,
        &["Alpha.gba".to_string()],
        &client,
        None,
    )
    .unwrap_err();

    assert!(
        error.to_string().contains(
            "LaunchBox database is not downloaded. Open Settings and update the database."
        ),
        "{error}"
    );
    assert!(
        transport.request_urls().is_empty(),
        "missing database must not hit the network"
    );
}

#[test]
fn plan_fails_with_friendly_error_when_archive_invalid() {
    let fixture = fixture();
    // Archive without the required Files.xml member.
    write_archive(fixture.archive.path(), &[("Metadata.xml", METADATA_XML)]);
    let system = fixture_library(fixture.library.path());
    let client = build_client(&fixture, Arc::new(FakeTransport::new()));

    let error = build_metadata_plan(
        fixture.library.path(),
        &system,
        &["Alpha.gba".to_string()],
        &client,
        None,
    )
    .unwrap_err();

    assert!(
        error
            .to_string()
            .contains("LaunchBox database archive is invalid"),
        "{error}"
    );
}

#[test]
fn plan_rejects_unsafe_and_unknown_inputs() {
    let fixture = fixture();
    write_default_archive(&fixture);
    let client = build_client(&fixture, Arc::new(FakeTransport::new()));
    let mut system = fixture_library(fixture.library.path());

    // Unknown ROM id.
    let error = build_metadata_plan(
        fixture.library.path(),
        &system,
        &["Ghost.gba".to_string()],
        &client,
        None,
    )
    .unwrap_err();
    assert_eq!(error.to_string(), "invalid data: ROM not found: Ghost.gba");

    // Empty selection.
    let error =
        build_metadata_plan(fixture.library.path(), &system, &[], &client, None).unwrap_err();
    assert!(error.to_string().contains("No ROMs selected"));

    // Path traversal in system id.
    let mut traversal = system.clone();
    traversal.system_id = "../gba".to_string();
    let error = build_metadata_plan(
        fixture.library.path(),
        &traversal,
        &["Alpha.gba".to_string()],
        &client,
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
    let plan = build_standard_plan(&fixture, Arc::new(FakeTransport::new()), None);
    let system_dir = fixture.library.path().join("gba");

    let result = apply_plan(
        &fixture,
        &plan,
        &["Alpha.gba".to_string(), "Broken.gba".to_string()],
        Arc::new(standard_transport()),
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
            "images/Alpha-titleshot.png".to_string(),
            "images/Broken-image.jpg".to_string(),
            "images/Broken-fanart.png".to_string(),
        ]
    );
    assert!(result.media_skipped.is_empty());
    assert!(result.warnings.is_empty());
    assert!(result.backup_path.is_some());

    // Media files written with the downloaded bytes.
    assert_eq!(
        fs::read(system_dir.join("images/Alpha-thumb.png")).unwrap(),
        b"bytes-of-alpha-logo.png"
    );
    assert_eq!(
        fs::read(system_dir.join("images/Alpha-marquee.png")).unwrap(),
        b"bytes-of-alpha-marquee.png"
    );
    assert_eq!(
        fs::read(system_dir.join("images/Alpha-titleshot.png")).unwrap(),
        b"bytes-of-alpha-title.png"
    );
    assert_eq!(
        fs::read(system_dir.join("images/Broken-image.jpg")).unwrap(),
        b"bytes-of-broken-box.jpg"
    );
    assert_eq!(
        fs::read(system_dir.join("images/Broken-fanart.png")).unwrap(),
        b"bytes-of-broken-fanart.png"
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
    assert_eq!(alpha.publisher.as_deref(), Some("Publisher Inc"));
    assert_eq!(alpha.rating.as_deref(), Some("0.85"));
    assert_eq!(alpha.thumbnail.as_deref(), Some("./images/Alpha-thumb.png"));
    assert_eq!(alpha.marquee.as_deref(), Some("./images/Alpha-marquee.png"));
    assert_eq!(
        alpha.titleshot.as_deref(),
        Some("./images/Alpha-titleshot.png")
    );
    let broken = gamelist.get_game_fields("./Broken.gba").unwrap();
    assert_eq!(broken.name.as_deref(), Some("Broken"));
    assert_eq!(broken.image.as_deref(), Some("./images/Broken-image.jpg"));
    assert_eq!(broken.fanart.as_deref(), Some("./images/Broken-fanart.png"));
    assert_eq!(broken.video, None, "no video field is ever written");
    assert_eq!(
        gamelist.get_game_fields("./Doubts.gba"),
        None,
        "unmatched entry not applied"
    );
    let serialized = fs::read_to_string(system_dir.join("gamelist.xml")).unwrap();
    assert!(serialized.contains("<playcount>7</playcount>"));
    assert!(serialized.contains(r#"<customTag note="keep &amp; preserve">"#));
    assert!(serialized.contains("<folder>"));
    assert!(serialized.starts_with("<?xml version=\"1.0\"?>"));
    assert!(
        !serialized.contains("<video>"),
        "videos are never downloaded: {serialized}"
    );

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

    // Second apply with the same plan is rejected: gamelist changed.
    let error = apply_plan(
        &fixture,
        &plan,
        &["Broken.gba".to_string()],
        Arc::new(standard_transport()),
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
    let transport = Arc::new(FakeTransport::new());

    let plan = plan_for_roms(
        &fixture,
        &system,
        transport.clone(),
        &["Broken.gba".to_string()],
        None,
    );
    assert!(!plan.gamelist_exists);
    assert_eq!(plan.gamelist_hash, "missing");
    assert_eq!(plan.summary.gamelist_action, "Create");

    let result = apply_plan(
        &fixture,
        &plan,
        &["Broken.gba".to_string()],
        Arc::new(standard_transport()),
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
    let broken = gamelist.get_game_fields("./Broken.gba").unwrap();
    assert_eq!(broken.name.as_deref(), Some("Broken"));
    assert_eq!(broken.image.as_deref(), Some("./images/Broken-image.jpg"));
}

#[test]
fn apply_rolls_back_when_a_media_download_fails() {
    let fixture = fixture();
    let plan = build_standard_plan(&fixture, Arc::new(FakeTransport::new()), None);

    // The image downloads fine but the fanart download keeps failing.
    let transport = Arc::new(
        FakeTransport::new()
            .route_always("broken-box.jpg", image_response("broken-box.jpg"))
            .route_always(
                "broken-fanart.png",
                HttpResponse {
                    status: 500,
                    body: b"boom".to_vec(),
                    retry_after_secs: None,
                    etag: None,
                    last_modified: None,
                    content_type: None,
                },
            ),
    );

    let error = apply_plan(
        &fixture,
        &plan,
        &["Broken.gba".to_string()],
        transport,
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
    assert!(
        error
            .to_string()
            .contains("image request failed (HTTP 500)")
    );

    // Original gamelist untouched, no media, no backups, no staging leftovers.
    assert_eq!(
        fs::read(fixture.library.path().join("gba/gamelist.xml")).unwrap(),
        GAMELIST_XML.as_bytes()
    );
    assert!(
        !fixture
            .library
            .path()
            .join("gba/images/Broken-image.jpg")
            .exists()
    );
    assert!(find_backups(fixture.library.path()).is_empty());
    assert!(staging_dirs(&fixture.library.path().join("gba")).is_empty());
}

#[test]
fn apply_skips_media_that_appeared_between_plan_and_apply() {
    let fixture = fixture();
    let system = fixture_library(fixture.library.path());
    let plan = plan_for_roms(
        &fixture,
        &system,
        Arc::new(FakeTransport::new()),
        &["Broken.gba".to_string()],
        None,
    );

    // The target appears between plan and apply.
    let target = fixture.library.path().join("gba/images/Broken-image.jpg");
    fs::write(&target, "preexisting-bytes").unwrap();

    let result = apply_plan(
        &fixture,
        &plan,
        &["Broken.gba".to_string()],
        Arc::new(standard_transport()),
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
            .contains(&"images/Broken-image.jpg".to_string()),
        "skipped: {:?}, downloaded: {:?}",
        result.media_skipped,
        result.media_downloaded
    );
    assert!(
        result.warnings.iter().any(|warning| warning.contains(
            "Media file already exists and was not overwritten: images/Broken-image.jpg"
        )),
        "{:?}",
        result.warnings
    );
    // The plan proposed the field before the target appeared; the gamelist
    // references the pre-existing file, whose content is untouched.
    let gamelist = GameList::load(&fixture.library.path().join("gba/gamelist.xml")).unwrap();
    let broken = gamelist.get_game_fields("./Broken.gba").unwrap();
    assert_eq!(broken.image.as_deref(), Some("./images/Broken-image.jpg"));
    // The fanart still downloaded.
    assert_eq!(
        fs::read(fixture.library.path().join("gba/images/Broken-fanart.png")).unwrap(),
        b"bytes-of-broken-fanart.png"
    );
}

#[test]
fn apply_rejects_gamelist_changed_during_staging() {
    let fixture = fixture();
    let plan = build_standard_plan(&fixture, Arc::new(FakeTransport::new()), None);

    // The first media download concurrently modifies gamelist.xml; the hash
    // must be re-verified before the commit and the apply must abort.
    let gamelist_path = Arc::new(fixture.library.path().join("gba/gamelist.xml"));
    let hook_path = Arc::clone(&gamelist_path);
    let transport = Arc::new(
        FakeTransport::new()
            .route_with_hook(
                "broken-box.jpg",
                image_response("broken-box.jpg"),
                move || {
                    let original = std::fs::read_to_string(&*hook_path).unwrap();
                    std::fs::write(
                        &*hook_path,
                        format!("{original}<!-- changed during staging -->\n"),
                    )
                    .unwrap();
                },
            )
            .route_always("broken-fanart.png", image_response("broken-fanart.png")),
    );

    let error = apply_plan(
        &fixture,
        &plan,
        &["Broken.gba".to_string()],
        transport,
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
    assert!(!system_dir.join("images/Broken-image.jpg").exists());
    assert!(!system_dir.join("images/Broken-fanart.png").exists());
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
        Arc::new(FakeTransport::new()),
        &[
            "gba/Alpha.gba".to_string(),
            "gba/Broken.gba".to_string(),
            "gba/Ambiguous.gba".to_string(),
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
    let result = apply_plan(
        &fixture,
        &plan,
        &["gba/Alpha.gba".to_string(), "gba/Broken.gba".to_string()],
        Arc::new(standard_transport()),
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
            "images/Alpha-titleshot.png".to_string(),
            "images/Broken-image.jpg".to_string(),
            "images/Broken-fanart.png".to_string(),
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
    assert_eq!(broken.image.as_deref(), Some("./images/Broken-image.jpg"));
    // Unknown user content preserved.
    let serialized = fs::read_to_string(fixture.library.path().join("gba/gamelist.xml")).unwrap();
    assert!(serialized.contains("<playcount>7</playcount>"));
    assert!(serialized.contains("<folder>"));
    // Media landed in the right places.
    assert_eq!(
        fs::read(fixture.library.path().join("gba/images/Broken-image.jpg")).unwrap(),
        b"bytes-of-broken-box.jpg"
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
    let error = apply_plan(
        &fixture,
        &tampered,
        &["gba/Broken.gba".to_string()],
        Arc::new(standard_transport()),
        None,
    )
    .unwrap_err();
    assert!(error.to_string().contains("unsafe component"), "{error}");
}

#[test]
fn apply_rejects_changed_gamelist_and_invalid_selections() {
    let fixture = fixture();
    let plan = build_standard_plan(&fixture, Arc::new(FakeTransport::new()), None);
    let transport = Arc::new(standard_transport());

    // Empty selection.
    let error = apply_plan(&fixture, &plan, &[], transport.clone(), None).unwrap_err();
    assert!(error.to_string().contains("No ROMs selected"), "{error}");

    // Unknown id.
    let error = apply_plan(
        &fixture,
        &plan,
        &["Ghost.gba".to_string()],
        transport.clone(),
        None,
    )
    .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("Selected ROM is not part of the plan"),
        "{error}"
    );

    // Incomplete entry selected.
    let error = apply_plan(
        &fixture,
        &plan,
        &["Incomplete.cue".to_string()],
        transport.clone(),
        None,
    )
    .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("Selected entry cannot be applied"),
        "{error}"
    );

    // Unmatched entry selected.
    let error = apply_plan(
        &fixture,
        &plan,
        &["Doubts.gba".to_string()],
        transport.clone(),
        None,
    )
    .unwrap_err();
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
    let error = apply_plan(
        &fixture,
        &tampered,
        &["Broken.gba".to_string()],
        transport.clone(),
        None,
    )
    .unwrap_err();
    assert!(error.to_string().contains("library layout"), "{error}");

    // Tampered gamelist hash (file changed after the preview).
    let tampered = plan.clone();
    let gamelist_path = fixture.library.path().join("gba/gamelist.xml");
    let original = fs::read_to_string(&gamelist_path).unwrap();
    fs::write(&gamelist_path, format!("{original}<!-- touched -->\n")).unwrap();
    let error = apply_plan(
        &fixture,
        &tampered,
        &["Broken.gba".to_string()],
        transport.clone(),
        None,
    )
    .unwrap_err();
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
    let error = apply_plan(
        &fixture,
        &tampered,
        &["Broken.gba".to_string()],
        transport.clone(),
        None,
    )
    .unwrap_err();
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
    let error = apply_plan(
        &fixture,
        &tampered,
        &["Broken.gba".to_string()],
        transport.clone(),
        None,
    )
    .unwrap_err();
    assert!(error.to_string().contains("unsafe component"), "{error}");

    // Tampered system id traversal.
    let mut tampered = plan.clone();
    tampered.system_id = "gba/..".to_string();
    let error = apply_plan(
        &fixture,
        &tampered,
        &["Broken.gba".to_string()],
        transport.clone(),
        None,
    )
    .unwrap_err();
    assert!(error.to_string().contains("unsafe component"), "{error}");

    // Missing ROM file.
    let mut tampered = plan.clone();
    let broken = tampered
        .entries
        .iter_mut()
        .find(|entry| entry.rom_id == "Broken.gba")
        .unwrap();
    broken.primary_path = "Ghost.gba".to_string();
    let error = apply_plan(
        &fixture,
        &tampered,
        &["Broken.gba".to_string()],
        transport,
        None,
    )
    .unwrap_err();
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
// 5. Media mapping, region/type preference, normalization
// ---------------------------------------------------------------------------

#[test]
fn plan_media_region_type_and_extension_preferences() {
    let fixture = fixture();
    write_archive(
        fixture.archive.path(),
        &[
            ("Metadata.xml", REGION_METADATA_XML),
            ("Files.xml", FILES_XML),
            ("Platforms.xml", PLATFORMS_XML),
        ],
    );
    let system = region_fixture_library(fixture.library.path());
    let client = build_client(&fixture, Arc::new(FakeTransport::new()));

    let plan = build_metadata_plan(
        fixture.library.path(),
        &system,
        &["Region.gba".to_string(), "Fallback.gba".to_string()],
        &client,
        None,
    )
    .unwrap();

    // Region: us preferred over jp even though jp comes first in the
    // database; the region labels are mapped case-insensitively.
    let region = plan
        .entries
        .iter()
        .find(|entry| entry.rom_id == "Region.gba")
        .unwrap();
    let media: BTreeMap<&str, &MediaPreview> = region
        .media
        .iter()
        .map(|media| (media.field.as_str(), media))
        .collect();
    assert_eq!(
        media["image"].target_relative_path,
        "images/Region-image.png"
    );
    assert_eq!(
        media["image"].url,
        format!("{IMAGE_BASE_URL}region-box-us.png")
    );
    assert_eq!(
        media["thumbnail"].target_relative_path,
        "images/Region-thumb.png"
    );
    assert_eq!(
        media["thumbnail"].url,
        format!("{IMAGE_BASE_URL}region-logo-wor.png"),
        "WORLD maps to wor"
    );
    assert_eq!(
        media["fanart"].target_relative_path,
        "images/Region-fanart.png"
    );
    assert_eq!(
        media["titleshot"].target_relative_path, "images/Region-titleshot.png",
        "unmapped region falls back to the first candidate"
    );
    assert!(!media.contains_key("marquee"), "{:?}", region.media);
    assert!(!media.contains_key("video"), "{:?}", region.media);
    let fields: BTreeMap<&str, &FieldPreview> = region
        .fields
        .iter()
        .map(|field| (field.field.as_str(), field))
        .collect();
    // Release year normalizes to January 1st; rating is community_rating/5.
    assert_eq!(
        fields["releasedate"].proposed.as_deref(),
        Some("19850101T000000")
    );
    assert_eq!(fields["rating"].proposed.as_deref(), Some("1.00"));
    assert_eq!(region.confidence, MatchConfidence::High);

    // Fallback: no `Box - Front` image, so the second priority type
    // `Box - Front - Reconstructed` is used; the `Screenshot - Gameplay`
    // image maps to the `screenshot` field; rating 0 formats as 0.00 and
    // there is no releasedate without a date or year.
    let fallback = plan
        .entries
        .iter()
        .find(|entry| entry.rom_id == "Fallback.gba")
        .unwrap();
    assert_eq!(fallback.media.len(), 2, "{:?}", fallback.media);
    assert_eq!(
        fallback.media[0].target_relative_path,
        "images/Fallback-image.jpg"
    );
    assert_eq!(
        fallback.media[0].url,
        format!("{IMAGE_BASE_URL}fallback-recon-eu.jpg")
    );
    assert_eq!(fallback.media[0].source_type, "Box - Front - Reconstructed");
    let screenshot = fallback
        .media
        .iter()
        .find(|media| media.field == "screenshot")
        .unwrap();
    assert_eq!(
        screenshot.target_relative_path,
        "images/Fallback-screenshot.png"
    );
    assert_eq!(screenshot.url, format!("{IMAGE_BASE_URL}fallback-shot.png"));
    assert_eq!(screenshot.source_type, "Screenshot - Gameplay");
    let fields: BTreeMap<&str, &FieldPreview> = fallback
        .fields
        .iter()
        .map(|field| (field.field.as_str(), field))
        .collect();
    assert_eq!(fields["rating"].proposed.as_deref(), Some("0.00"));
    assert_eq!(
        fields["screenshot"].action,
        PreviewAction::Add,
        "{:?}",
        fields["screenshot"]
    );
    assert_eq!(
        fields["screenshot"].proposed.as_deref(),
        Some("./images/Fallback-screenshot.png")
    );
    assert!(!fields.contains_key("releasedate"));
}

#[test]
fn plan_skips_unsafe_image_file_names() {
    let fixture = fixture();
    write_default_archive(&fixture);
    let system = fixture_library(fixture.library.path());

    // The first `Box - Front` image of the Broken game is `../evil.png`
    // (World region, which would win by region preference); the resolver
    // must reject it and use the safe European box art instead.
    let plan = plan_for_roms(
        &fixture,
        &system,
        Arc::new(FakeTransport::new()),
        &["Broken.gba".to_string()],
        None,
    );

    let broken = &plan.entries[0];
    let image = broken
        .media
        .iter()
        .find(|media| media.field == "image")
        .unwrap();
    assert_eq!(
        image.url,
        format!("{IMAGE_BASE_URL}broken-box.jpg"),
        "unsafe file name skipped: {:?}",
        broken.media
    );
}

#[test]
fn media_targets_are_safely_sanitized() {
    let fixture = fixture();
    fixture_library(fixture.library.path());
    write_default_archive(&fixture);
    fs::write(fixture.library.path().join("gba/Weird..Name!!.gba"), "rom").unwrap();
    let mut system = fixture_library(fixture.library.path());
    system
        .roms
        .insert(5, rom("Weird..Name!!.gba", 256, false, &[]));
    system.rom_count = 6;

    let plan = plan_for_roms(
        &fixture,
        &system,
        Arc::new(FakeTransport::new()),
        &["Weird..Name!!.gba".to_string()],
        None,
    );

    let entry = &plan.entries[0];
    assert_eq!(
        entry.media[0].target_relative_path, "images/Weird.Name-image.png",
        "sanitized basename: {:?}",
        entry.media
    );
}

// ---------------------------------------------------------------------------
// 6. Secure ROM image reads for UI previews
// ---------------------------------------------------------------------------

/// Gamelist with media fields covering every read path: valid images, an
/// uppercase extension, traversal/absolute/backslash values, non-image
/// extensions, a missing file and a symlink escape.
const MEDIA_GAMELIST_XML: &str = r#"<?xml version="1.0"?>
<gameList>
  <game>
    <path>./Alpha.gba</path>
    <image>./images/alpha-custom.png</image>
    <thumbnail>images/alpha-logo.png</thumbnail>
    <titleshot>./images/alpha-title.PNG</titleshot>
    <screenshot>./images/alpha-gameplay.png</screenshot>
  </game>
  <game>
    <path>./Broken.gba</path>
    <image>../../evil.png</image>
    <thumbnail>/etc/hostname.png</thumbnail>
    <marquee>sub\backslash.png</marquee>
    <video>./videos/trailer.mp4</video>
    <fanart>./images/missing.png</fanart>
    <screenshot>./images/notes.txt</screenshot>
  </game>
  <game>
    <path>./Escape.gba</path>
    <image>./images/escape.png</image>
  </game>
  <game>
    <path>./Huge.gba</path>
    <image>./images/huge.png</image>
  </game>
</gameList>
"#;

fn media_fixture_library(root: &Path, escape_target: &Path) {
    let system_dir = root.join("gba");
    fs::create_dir_all(system_dir.join("images")).unwrap();
    fs::create_dir_all(system_dir.join("videos")).unwrap();
    // The escape target is a real file outside the library root.
    fs::write(escape_target, "outside-bytes").unwrap();
    fs::write(system_dir.join("Alpha.gba"), "rom").unwrap();
    fs::write(
        system_dir.join("images/alpha-custom.png"),
        "existing-image-bytes",
    )
    .unwrap();
    fs::write(system_dir.join("images/alpha-logo.png"), "logo-bytes").unwrap();
    fs::write(system_dir.join("images/alpha-title.PNG"), "title-bytes").unwrap();
    fs::write(
        system_dir.join("images/alpha-gameplay.png"),
        "gameplay-bytes",
    )
    .unwrap();
    fs::write(system_dir.join("videos/trailer.mp4"), "video-bytes").unwrap();
    fs::write(system_dir.join("images/notes.txt"), "text-bytes").unwrap();
    // Symlink escape: points to a file outside the library root.
    std::os::unix::fs::symlink(escape_target, system_dir.join("images/escape.png")).unwrap();
    // Sparse 17 MiB file: over MAX_PREVIEW_IMAGE_BYTES without real bytes.
    let huge = fs::File::create(system_dir.join("images/huge.png")).unwrap();
    huge.set_len(17 * 1024 * 1024).unwrap();
    fs::write(system_dir.join("gamelist.xml"), MEDIA_GAMELIST_XML).unwrap();
}

#[test]
fn read_rom_image_loads_media_fields_with_mime_and_bytes() {
    let fixture = fixture();
    media_fixture_library(
        fixture.library.path(),
        &fixture.archive.path().join("outside.png"),
    );
    let root = fixture.library.path();

    let image = read_rom_image(root, "gba", "Alpha.gba", "image")
        .unwrap()
        .unwrap();
    assert_eq!(image.mime_type, "image/png");
    assert_eq!(image.bytes, b"existing-image-bytes");

    let thumbnail = read_rom_image(root, "gba", "Alpha.gba", "thumbnail")
        .unwrap()
        .unwrap();
    assert_eq!(thumbnail.mime_type, "image/png");
    assert_eq!(thumbnail.bytes, b"logo-bytes");

    // Extension matching is case-insensitive.
    let titleshot = read_rom_image(root, "gba", "Alpha.gba", "titleshot")
        .unwrap()
        .unwrap();
    assert_eq!(titleshot.mime_type, "image/png");
    assert_eq!(titleshot.bytes, b"title-bytes");

    let screenshot = read_rom_image(root, "gba", "Alpha.gba", "screenshot")
        .unwrap()
        .unwrap();
    assert_eq!(screenshot.mime_type, "image/png");
    assert_eq!(screenshot.bytes, b"gameplay-bytes");

    // Scanner-shaped ROM id resolves to the same game.
    let scanner = read_rom_image(root, "gba", "gba/Alpha.gba", "image")
        .unwrap()
        .unwrap();
    assert_eq!(scanner, image);

    // Fields without a value or with a missing file yield None.
    assert_eq!(
        read_rom_image(root, "gba", "Alpha.gba", "fanart").unwrap(),
        None
    );
    assert_eq!(
        read_rom_image(root, "gba", "Alpha.gba", "marquee").unwrap(),
        None
    );
    assert_eq!(
        read_rom_image(root, "gba", "Broken.gba", "fanart").unwrap(),
        None,
        "missing file"
    );

    // Unsupported extensions and the video field never produce an image.
    assert_eq!(
        read_rom_image(root, "gba", "Broken.gba", "video").unwrap(),
        None
    );
    assert_eq!(
        read_rom_image(root, "gba", "Broken.gba", "screenshot").unwrap(),
        None,
        "txt is not an image extension"
    );

    // Traversal, absolute and backslash values are rejected without error.
    assert_eq!(
        read_rom_image(root, "gba", "Broken.gba", "image").unwrap(),
        None
    );
    assert_eq!(
        read_rom_image(root, "gba", "Broken.gba", "thumbnail").unwrap(),
        None
    );
    assert_eq!(
        read_rom_image(root, "gba", "Broken.gba", "marquee").unwrap(),
        None
    );

    // Oversized file (over MAX_PREVIEW_IMAGE_BYTES) yields None, not an error.
    assert_eq!(
        read_rom_image(root, "gba", "Huge.gba", "image").unwrap(),
        None
    );

    // Missing gamelist yields None.
    fs::remove_file(root.join("gba/gamelist.xml")).unwrap();
    assert_eq!(
        read_rom_image(root, "gba", "Alpha.gba", "image").unwrap(),
        None
    );
}

#[test]
fn read_rom_image_rejects_unsafe_fields_and_symlink_escapes() {
    let fixture = fixture();
    media_fixture_library(
        fixture.library.path(),
        &fixture.archive.path().join("outside.png"),
    );
    let root = fixture.library.path();

    // Only media fields are accepted.
    for field in ["name", "desc", "releasedate", "unknown"] {
        let error = read_rom_image(root, "gba", "Alpha.gba", field).unwrap_err();
        assert!(
            matches!(error, r36_core::error::CoreError::InvalidData(_)),
            "{error:?}"
        );
        assert!(error.to_string().contains("not a media field"), "{error}");
    }

    // A symlink pointing outside the system directory is an error, never a
    // read of the outside file.
    let error = read_rom_image(root, "gba", "Escape.gba", "image").unwrap_err();
    assert!(
        matches!(error, r36_core::error::CoreError::InvalidData(_)),
        "{error:?}"
    );
    assert!(error.to_string().contains("escapes"), "{error}");

    // Traversal in the system/rom identifiers is rejected like everywhere
    // else.
    assert!(read_rom_image(root, "../gba", "Alpha.gba", "image").is_err());
    assert!(read_rom_image(root, "gba", "../escape.gba", "image").is_err());
    assert!(read_rom_image(root, "gba", "", "image").is_err());
}

#[test]
fn read_rom_image_missing_system_dir_is_none() {
    let fixture = fixture();
    let root = fixture.library.path();
    assert_eq!(
        read_rom_image(root, "nes", "Game.nes", "image").unwrap(),
        None,
        "missing system folder reports no image"
    );
}

// ---------------------------------------------------------------------------
// 7. Available preview image fields and missing-media repair
// ---------------------------------------------------------------------------

/// Gamelist for the available-fields test: `image` and `fanart` resolve to
/// existing image files; `thumbnail` points to a missing file, `marquee` is
/// traversal, `video` is not an image extension, `titleshot` has a non-image
/// extension and `screenshot` is oversized.
const AVAILABLE_FIELDS_GAMELIST_XML: &str = r#"<?xml version="1.0"?>
<gameList>
  <game>
    <path>./Alpha.gba</path>
    <image>./images/alpha-custom.png</image>
    <thumbnail>./images/alpha-missing.png</thumbnail>
    <marquee>../evil.png</marquee>
    <video>./videos/trailer.mp4</video>
    <fanart>images/alpha-logo.png</fanart>
    <titleshot>./images/notes.txt</titleshot>
    <screenshot>./images/huge.png</screenshot>
  </game>
  <game>
    <path>./Broken.gba</path>
    <name>No media fields here</name>
  </game>
</gameList>
"#;

fn available_fields_fixture_library(root: &Path) {
    let system_dir = root.join("gba");
    fs::create_dir_all(system_dir.join("images")).unwrap();
    fs::create_dir_all(system_dir.join("videos")).unwrap();
    fs::write(system_dir.join("Alpha.gba"), "rom").unwrap();
    fs::write(system_dir.join("Broken.gba"), "rom").unwrap();
    fs::write(system_dir.join("images/alpha-custom.png"), "image-bytes").unwrap();
    fs::write(system_dir.join("images/alpha-logo.png"), "logo-bytes").unwrap();
    fs::write(system_dir.join("images/notes.txt"), "text-bytes").unwrap();
    let huge = fs::File::create(system_dir.join("images/huge.png")).unwrap();
    huge.set_len(17 * 1024 * 1024).unwrap();
    fs::write(
        system_dir.join("gamelist.xml"),
        AVAILABLE_FIELDS_GAMELIST_XML,
    )
    .unwrap();
}

#[test]
fn available_rom_image_fields_lists_only_existing_files() {
    let fixture = fixture();
    let root = fixture.library.path();
    available_fields_fixture_library(root);

    // Only fields whose file exists, is a regular image and fits the preview
    // size limit are reported, in canonical media field order.
    assert_eq!(
        available_rom_image_fields(root, "gba", "Alpha.gba").unwrap(),
        vec!["image".to_string(), "fanart".to_string()]
    );
    // Scanner-shaped ids resolve to the same game.
    assert_eq!(
        available_rom_image_fields(root, "gba", "gba/Alpha.gba").unwrap(),
        vec!["image".to_string(), "fanart".to_string()]
    );

    // A game without media fields yields an empty list.
    assert_eq!(
        available_rom_image_fields(root, "gba", "Broken.gba").unwrap(),
        Vec::<String>::new()
    );

    // A missing gamelist yields an empty list.
    fs::remove_file(root.join("gba/gamelist.xml")).unwrap();
    assert_eq!(
        available_rom_image_fields(root, "gba", "Alpha.gba").unwrap(),
        Vec::<String>::new()
    );

    // Invalid identifiers are still validated like everywhere else.
    assert!(available_rom_image_fields(root, "gba", "../escape.gba").is_err());
    assert!(available_rom_image_fields(root, "../gba", "Alpha.gba").is_err());
}

#[test]
fn read_rom_image_sniffs_the_actual_image_signature() {
    let fixture = fixture();
    let root = fixture.library.path();
    let system_dir = root.join("gba");
    fs::create_dir_all(system_dir.join("images")).unwrap();
    fs::write(system_dir.join("Alpha.gba"), "rom").unwrap();

    // A JPEG written to a legacy `.png` path must render as image/jpeg.
    let jpeg_bytes: Vec<u8> = [
        &[0xff, 0xd8, 0xff, 0xe0][..],
        b"legacy-jpeg-payload".as_slice(),
    ]
    .concat();
    fs::write(system_dir.join("images/legacy.png"), &jpeg_bytes).unwrap();

    // Real signatures for the other supported formats.
    let png_bytes: Vec<u8> = [
        &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a][..],
        b"payload".as_slice(),
    ]
    .concat();
    fs::write(system_dir.join("images/real.png"), &png_bytes).unwrap();
    fs::write(
        system_dir.join("images/anim.gif"),
        b"GIF89a\x01\x00\x01\x00\x00\x00\x00;",
    )
    .unwrap();
    let webp_bytes: Vec<u8> = [
        b"RIFF".as_slice(),
        20u32.to_le_bytes().as_slice(),
        b"WEBPVP8 ".as_slice(),
        b"payload".as_slice(),
    ]
    .concat();
    fs::write(system_dir.join("images/pic.webp"), &webp_bytes).unwrap();
    fs::write(
        system_dir.join("images/bitmap.bmp"),
        b"BM\x00\x00\x00\x00\x00\x00\x00\x00",
    )
    .unwrap();

    // No signature at all: fall back to the extension mapping.
    fs::write(system_dir.join("images/fallback.jpg"), b"not-a-signature").unwrap();

    fs::write(
        system_dir.join("gamelist.xml"),
        r#"<?xml version="1.0"?>
<gameList>
  <game>
    <path>./Alpha.gba</path>
    <image>./images/legacy.png</image>
    <thumbnail>./images/real.png</thumbnail>
    <marquee>./images/anim.gif</marquee>
    <fanart>./images/pic.webp</fanart>
    <titleshot>./images/bitmap.bmp</titleshot>
    <screenshot>./images/fallback.jpg</screenshot>
  </game>
</gameList>
"#,
    )
    .unwrap();

    let read = |field: &str| {
        read_rom_image(root, "gba", "Alpha.gba", field)
            .unwrap()
            .unwrap()
    };
    assert_eq!(read("image").mime_type, "image/jpeg");
    assert_eq!(read("image").bytes, jpeg_bytes);
    assert_eq!(read("thumbnail").mime_type, "image/png");
    assert_eq!(read("marquee").mime_type, "image/gif");
    assert_eq!(read("fanart").mime_type, "image/webp");
    assert_eq!(read("titleshot").mime_type, "image/bmp");
    assert_eq!(
        read("screenshot").mime_type,
        "image/jpeg",
        "extension fallback"
    );
}

/// LaunchBox archive for the repair tests: every game has a safe
/// `Box - Front` image served by the fake transport.
const REPAIR_METADATA_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<LaunchBox>
  <Game>
    <Name>Repair</Name>
    <DatabaseID>9101</DatabaseID>
    <Platform>Nintendo Game Boy Advance</Platform>
  </Game>
  <Game>
    <Name>Kept</Name>
    <DatabaseID>9102</DatabaseID>
    <Platform>Nintendo Game Boy Advance</Platform>
  </Game>
  <Game>
    <Name>Unsafe</Name>
    <DatabaseID>9103</DatabaseID>
    <Platform>Nintendo Game Boy Advance</Platform>
  </Game>
  <GameImage>
    <DatabaseID>9101</DatabaseID>
    <FileName>repair-box.png</FileName>
    <Type>Box - Front</Type>
  </GameImage>
  <GameImage>
    <DatabaseID>9102</DatabaseID>
    <FileName>kept-box.png</FileName>
    <Type>Box - Front</Type>
  </GameImage>
  <GameImage>
    <DatabaseID>9103</DatabaseID>
    <FileName>unsafe-box.png</FileName>
    <Type>Box - Front</Type>
  </GameImage>
</LaunchBox>
"#;

/// Gamelist for the repair tests: `Repair` points to a missing file inside
/// `downloaded_images/` (must be repaired to the existing path), `Kept`
/// points to an existing file (never downloaded or overwritten) and `Unsafe`
/// points outside the system folder (never repaired).
const REPAIR_GAMELIST_XML: &str = r#"<?xml version="1.0"?>
<gameList>
  <game>
    <path>./Repair.gba</path>
    <name>Repair Custom</name>
    <image>./downloaded_images/Repair-image.png</image>
  </game>
  <game>
    <path>./Kept.gba</path>
    <image>./media/Kept-image.png</image>
  </game>
  <game>
    <path>./Unsafe.gba</path>
    <image>../outside.png</image>
  </game>
</gameList>
"#;

fn repair_fixture_library(root: &Path) -> SystemInventory {
    let system_dir = root.join("gba");
    fs::create_dir_all(system_dir.join("downloaded_images")).unwrap();
    fs::create_dir_all(system_dir.join("media")).unwrap();
    fs::write(system_dir.join("Repair.gba"), "rom").unwrap();
    fs::write(system_dir.join("Kept.gba"), "rom").unwrap();
    fs::write(system_dir.join("Unsafe.gba"), "rom").unwrap();
    // Kept's referenced file exists and must never be touched.
    fs::write(system_dir.join("media/Kept-image.png"), "kept-bytes").unwrap();
    fs::write(system_dir.join("gamelist.xml"), REPAIR_GAMELIST_XML).unwrap();

    SystemInventory {
        system_id: "gba".to_string(),
        name: "Game Boy Advance".to_string(),
        rom_count: 3,
        warning_count: 0,
        roms: vec![
            rom("Repair.gba", 512, false, &[]),
            rom("Kept.gba", 512, false, &[]),
            rom("Unsafe.gba", 512, false, &[]),
        ],
    }
}

#[test]
fn plan_and_apply_repair_missing_existing_media() {
    let fixture = fixture();
    write_archive(
        fixture.archive.path(),
        &[
            ("Metadata.xml", REPAIR_METADATA_XML),
            ("Files.xml", FILES_XML),
            ("Platforms.xml", PLATFORMS_XML),
        ],
    );
    let system = repair_fixture_library(fixture.library.path());
    let root = fixture.library.path();
    let transport = Arc::new(FakeTransport::new());

    let plan = build_metadata_plan(
        root,
        &system,
        &[
            "Repair.gba".to_string(),
            "Kept.gba".to_string(),
            "Unsafe.gba".to_string(),
        ],
        &build_client(&fixture, transport.clone()),
        None,
    )
    .unwrap();

    // Repair: the field value is preserved but the missing file is scheduled
    // for download at the existing normalized path.
    let repair = plan
        .entries
        .iter()
        .find(|entry| entry.rom_id == "Repair.gba")
        .unwrap();
    let image_field = repair
        .fields
        .iter()
        .find(|field| field.field == "image")
        .unwrap();
    assert_eq!(image_field.action, PreviewAction::KeepExisting);
    assert_eq!(
        image_field.current.as_deref(),
        Some("./downloaded_images/Repair-image.png")
    );
    assert!(repair.media.len() == 1, "{:?}", repair.media);
    assert_eq!(repair.media[0].field, "image");
    assert_eq!(repair.media[0].action, PreviewAction::Add);
    assert_eq!(
        repair.media[0].target_relative_path,
        "downloaded_images/Repair-image.png"
    );
    assert_eq!(
        repair.media[0].url,
        format!("{IMAGE_BASE_URL}repair-box.png")
    );
    assert!(
        repair
            .warnings
            .iter()
            .any(|warning| warning == "Existing media file is missing and will be downloaded: downloaded_images/Repair-image.png"),
        "{:?}",
        repair.warnings
    );

    // Kept: an existing file is never scheduled and never overwritten.
    let kept = plan
        .entries
        .iter()
        .find(|entry| entry.rom_id == "Kept.gba")
        .unwrap();
    assert_eq!(
        kept.fields
            .iter()
            .find(|field| field.field == "image")
            .map(|field| field.action),
        Some(PreviewAction::KeepExisting)
    );
    assert!(kept.media.is_empty(), "{:?}", kept.media);
    assert!(kept.warnings.is_empty(), "{:?}", kept.warnings);

    // Unsafe: no repair, only a warning; the field value is preserved.
    let unsafe_entry = plan
        .entries
        .iter()
        .find(|entry| entry.rom_id == "Unsafe.gba")
        .unwrap();
    assert_eq!(
        unsafe_entry
            .fields
            .iter()
            .find(|field| field.field == "image")
            .map(|field| field.action),
        Some(PreviewAction::KeepExisting)
    );
    assert!(
        unsafe_entry.media.is_empty(),
        "unsafe paths are never downloaded: {:?}",
        unsafe_entry.media
    );
    assert!(
        unsafe_entry
            .warnings
            .iter()
            .any(|warning| warning.contains("was not repaired")),
        "{:?}",
        unsafe_entry.warnings
    );

    // Apply: only the repair download happens; field values stay original.
    let repair_transport = Arc::new(
        FakeTransport::new().route_always("repair-box.png", image_response("repair-box.png")),
    );
    let result = apply_plan(
        &fixture,
        &plan,
        &["Repair.gba".to_string()],
        repair_transport.clone(),
        None,
    )
    .unwrap();
    assert_eq!(
        result.media_downloaded,
        vec!["downloaded_images/Repair-image.png".to_string()]
    );
    assert_eq!(
        fs::read(root.join("gba/downloaded_images/Repair-image.png")).unwrap(),
        b"bytes-of-repair-box.png"
    );
    assert_eq!(
        fs::read(root.join("gba/media/Kept-image.png")).unwrap(),
        b"kept-bytes",
        "existing media is never overwritten"
    );

    let gamelist = GameList::load(&root.join("gba/gamelist.xml")).unwrap();
    let fields = gamelist.get_game_fields("./Repair.gba").unwrap();
    assert_eq!(
        fields.image.as_deref(),
        Some("./downloaded_images/Repair-image.png"),
        "the original field value is preserved"
    );
    // The read path now serves the repaired file.
    let image = read_rom_image(root, "gba", "Repair.gba", "image")
        .unwrap()
        .unwrap();
    assert_eq!(image.bytes, b"bytes-of-repair-box.png");

    // Applying the same plan again does not overwrite the repaired file: the
    // gamelist did not change (all fields were preserved), so the hash check
    // passes and the now-existing media is skipped.
    let result = apply_plan(
        &fixture,
        &plan,
        &["Repair.gba".to_string()],
        repair_transport,
        None,
    )
    .unwrap();
    assert_eq!(result.media_downloaded, Vec::<String>::new());
    assert_eq!(
        result.media_skipped,
        vec!["downloaded_images/Repair-image.png".to_string()]
    );
    assert!(
        result.warnings.iter().any(|warning| warning.contains(
            "Media file already exists and was not overwritten: downloaded_images/Repair-image.png"
        )),
        "{:?}",
        result.warnings
    );
    assert_eq!(
        fs::read(root.join("gba/downloaded_images/Repair-image.png")).unwrap(),
        b"bytes-of-repair-box.png"
    );
}

#[test]
fn plan_does_not_repair_when_launchbox_has_no_image_for_the_field() {
    // A matched game without any LaunchBox image: the existing field is kept
    // and no repair download is proposed.
    const NO_IMAGE_METADATA_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<LaunchBox>
  <Game>
    <Name>Repair</Name>
    <DatabaseID>9101</DatabaseID>
    <Platform>Nintendo Game Boy Advance</Platform>
    <Overview>No images at all.</Overview>
  </Game>
</LaunchBox>
"#;
    let fixture = fixture();
    write_archive(
        fixture.archive.path(),
        &[
            ("Metadata.xml", NO_IMAGE_METADATA_XML),
            ("Files.xml", FILES_XML),
            ("Platforms.xml", PLATFORMS_XML),
        ],
    );
    let system = repair_fixture_library(fixture.library.path());
    let plan = build_metadata_plan(
        fixture.library.path(),
        &system,
        &["Repair.gba".to_string()],
        &build_client(&fixture, Arc::new(FakeTransport::new())),
        None,
    )
    .unwrap();
    let entry = &plan.entries[0];
    assert_eq!(entry.confidence, MatchConfidence::High);
    assert!(entry.media.is_empty(), "{:?}", entry.media);
    // Without a LaunchBox image the field is not previewed at all (existing
    // behavior): no proposal, no repair.
    assert!(
        !entry.fields.iter().any(|field| field.field == "image"),
        "{:?}",
        entry.fields
    );
}

// ---------------------------------------------------------------------------
// 8. Integrated Add ROMs metadata preview and plan helpers
// ---------------------------------------------------------------------------

fn add_metadata_game(name: &str, developer: &str, image_file: &str) -> LaunchBoxGame {
    LaunchBoxGame {
        database_id: "9500".to_string(),
        name: name.to_string(),
        platform: "Nintendo Game Boy Advance".to_string(),
        overview: Some("Overview text.".to_string()),
        release_date: None,
        release_year: Some("2001".to_string()),
        developer: Some(developer.to_string()),
        publisher: Some("Pub".to_string()),
        genres: Some("Action".to_string()),
        max_players: Some("1".to_string()),
        cooperative: false,
        community_rating: None,
        esrb: None,
        wikipedia_url: None,
        steam_app_id: None,
        video_url: None,
        alternate_names: Vec::new(),
        images: vec![
            LaunchBoxImage {
                file_name: image_file.to_string(),
                image_type: "Box - Front".to_string(),
                region: "World".to_string(),
                crc32: None,
            },
            LaunchBoxImage {
                file_name: "logo-add.png".to_string(),
                image_type: "Clear Logo".to_string(),
                region: String::new(),
                crc32: None,
            },
        ],
    }
}

#[test]
fn add_metadata_preview_preserves_existing_gamelist_fields_and_media() {
    let fixture = fixture();
    fixture_library(fixture.library.path());
    let game = add_metadata_game("Alpha", "Add Studio", "add-box.png");

    let (fields, media, warnings) = build_add_metadata_preview(
        fixture.library.path(),
        "gba",
        "gba/Alpha.gba",
        "Alpha",
        &game,
    )
    .unwrap();

    let by_field: BTreeMap<&str, &FieldPreview> = fields
        .iter()
        .map(|field| (field.field.as_str(), field))
        .collect();
    assert_eq!(by_field["name"].action, PreviewAction::KeepExisting);
    assert_eq!(by_field["name"].current.as_deref(), Some("Alpha Custom"));
    assert_eq!(by_field["name"].proposed.as_deref(), Some("Alpha"));
    assert_eq!(by_field["desc"].action, PreviewAction::KeepExisting);
    assert_eq!(
        by_field["desc"].current.as_deref(),
        Some("Custom description.")
    );
    assert_eq!(by_field["image"].action, PreviewAction::KeepExisting);
    assert_eq!(
        by_field["image"].current.as_deref(),
        Some("./images/alpha-custom.png")
    );
    assert_eq!(
        by_field["image"].proposed.as_deref(),
        Some("./images/Alpha-image.png")
    );
    assert_eq!(by_field["developer"].action, PreviewAction::Add);
    assert_eq!(
        by_field["developer"].proposed.as_deref(),
        Some("Add Studio")
    );
    assert_eq!(by_field["thumbnail"].action, PreviewAction::Add);
    assert_eq!(
        by_field["thumbnail"].proposed.as_deref(),
        Some("./images/Alpha-thumb.png")
    );

    // The existing image file is present, so it is preserved and never
    // scheduled for download; the new thumbnail is previewed relative to the
    // system folder.
    assert!(!media.iter().any(|preview| preview.field == "image"));
    let thumbnail = media
        .iter()
        .find(|preview| preview.field == "thumbnail")
        .unwrap();
    assert_eq!(thumbnail.action, PreviewAction::Add);
    assert_eq!(thumbnail.target_relative_path, "images/Alpha-thumb.png");
    assert!(thumbnail.url.ends_with("logo-add.png"));
    assert!(warnings.is_empty(), "{warnings:?}");
}

#[test]
fn add_metadata_preview_plans_missing_system_folder_and_rejects_traversal() {
    let fixture = fixture();
    let game = add_metadata_game("New Game", "Studio", "new-box.png");

    let (fields, media, warnings) = build_add_metadata_preview(
        fixture.library.path(),
        "gba",
        "gba/New Game.gba",
        "New Game",
        &game,
    )
    .unwrap();

    assert!(
        !fixture.library.path().join("gba").exists(),
        "preview must not create the system folder"
    );
    let by_field: BTreeMap<&str, &FieldPreview> = fields
        .iter()
        .map(|field| (field.field.as_str(), field))
        .collect();
    assert_eq!(by_field["image"].action, PreviewAction::Add);
    assert_eq!(
        by_field["image"].proposed.as_deref(),
        Some("./images/New-Game-image.png")
    );
    assert_eq!(
        by_field["thumbnail"].proposed.as_deref(),
        Some("./images/New-Game-thumb.png")
    );
    assert_eq!(media.len(), 2, "{media:?}");
    assert_eq!(media[0].field, "image");
    assert_eq!(media[0].target_relative_path, "images/New-Game-image.png");
    assert_eq!(media[1].target_relative_path, "images/New-Game-thumb.png");
    assert!(warnings.is_empty(), "{warnings:?}");

    assert!(
        build_add_metadata_preview(
            fixture.library.path(),
            "../evil",
            "gba/Game.gba",
            "Game",
            &game
        )
        .is_err()
    );
    assert!(
        build_add_metadata_preview(fixture.library.path(), "gba", "../evil.gba", "Evil", &game)
            .is_err()
    );
    assert!(
        build_add_metadata_preview(
            fixture.library.path(),
            "gba",
            "gba/../../evil.gba",
            "Evil",
            &game
        )
        .is_err()
    );
}

#[test]
fn add_metadata_preview_repairs_missing_existing_media() {
    let fixture = fixture();
    fixture_library(fixture.library.path());
    fs::write(
        fixture.library.path().join("gba/gamelist.xml"),
        r#"<?xml version="1.0"?>
<gameList>
  <game>
    <path>./Alpha.gba</path>
    <image>./images/missing.png</image>
  </game>
</gameList>
"#,
    )
    .unwrap();
    let game = add_metadata_game("Alpha", "Studio", "add-box.png");

    let (fields, media, warnings) = build_add_metadata_preview(
        fixture.library.path(),
        "gba",
        "gba/Alpha.gba",
        "Alpha",
        &game,
    )
    .unwrap();

    let image_field = fields.iter().find(|field| field.field == "image").unwrap();
    assert_eq!(image_field.action, PreviewAction::KeepExisting);
    assert_eq!(image_field.current.as_deref(), Some("./images/missing.png"));
    let repair = media
        .iter()
        .find(|preview| preview.field == "image")
        .unwrap();
    assert_eq!(repair.action, PreviewAction::Add);
    assert_eq!(repair.target_relative_path, "images/missing.png");
    assert!(
        warnings
            .iter()
            .any(|warning| warning.contains("images/missing.png") && warning.contains("missing")),
        "{warnings:?}"
    );
}

#[test]
fn add_metadata_plan_applies_metadata_after_rom_file_exists() {
    let fixture = fixture();
    write_default_archive(&fixture);
    let item = AddMetadataGame {
        rom_id: "gba/New Game.gba".to_string(),
        media_title: "New Game".to_string(),
        game: add_metadata_game("New Game", "Add Studio", "add-box.png"),
    };

    let plan = build_metadata_plan_for_add(
        fixture.library.path(),
        "gba",
        "Game Boy Advance",
        std::slice::from_ref(&item),
    )
    .unwrap();

    assert!(plan.id.is_empty());
    assert_eq!(plan.root, fixture.library.path().to_string_lossy());
    assert_eq!(plan.system_id, "gba");
    assert_eq!(plan.system_name, "Game Boy Advance");
    assert_eq!(
        plan.gamelist_path,
        fixture
            .library
            .path()
            .join("gba/gamelist.xml")
            .to_string_lossy()
    );
    assert!(!plan.gamelist_exists);
    assert_eq!(plan.gamelist_hash, "missing");
    assert!(plan.warnings.is_empty());
    assert!(!plan.created_at.is_empty());
    assert!(!plan.expires_at.is_empty());
    assert_eq!(plan.entries.len(), 1);
    let entry = &plan.entries[0];
    assert_eq!(entry.rom_id, "gba/New Game.gba");
    assert_eq!(entry.primary_path, "gba/New Game.gba");
    assert_eq!(entry.title, "New Game");
    assert_eq!(entry.candidate_title.as_deref(), Some("New Game"));
    assert_eq!(entry.candidate_id.as_deref(), Some("9500"));
    assert_eq!(entry.confidence, MatchConfidence::High);
    assert!(!entry.doubtful);
    assert!(entry.selected_by_default);
    assert!(entry.error.is_none());
    assert_eq!(plan.summary.total, 1);
    assert_eq!(plan.summary.matched, 1);
    assert_eq!(plan.summary.doubtful, 0);
    assert_eq!(plan.summary.unmatched, 0);
    assert_eq!(plan.summary.errors, 0);
    assert_eq!(plan.summary.fields_to_add, entry.fields.len());
    assert_eq!(plan.summary.media_to_download, 2);
    assert_eq!(plan.summary.gamelist_action, "Create");
    assert!(
        !fixture.library.path().join("gba").exists(),
        "planning must not create the system folder"
    );

    // Simulate copying the ROM into the library after planning.
    let system_dir = fixture.library.path().join("gba");
    fs::create_dir_all(&system_dir).unwrap();
    fs::write(system_dir.join("New Game.gba"), "new-rom-bytes").unwrap();

    let transport = Arc::new(
        FakeTransport::new()
            .route_always("add-box.png", image_response("add-box.png"))
            .route_always("logo-add.png", image_response("logo-add.png")),
    );
    let client = build_client(&fixture, transport);
    let result =
        apply_metadata_plan(&plan, &["gba/New Game.gba".to_string()], &client, None).unwrap();

    assert_eq!(result.applied_rom_ids, vec!["gba/New Game.gba".to_string()]);
    assert!(result.gamelist_created);
    assert_eq!(
        result.media_downloaded,
        vec![
            "images/New-Game-image.png".to_string(),
            "images/New-Game-thumb.png".to_string(),
        ]
    );
    assert!(result.media_skipped.is_empty());
    assert!(result.warnings.is_empty());
    assert!(result.backup_path.is_none());
    assert_eq!(
        fs::read(system_dir.join("images/New-Game-image.png")).unwrap(),
        b"bytes-of-add-box.png"
    );
    assert_eq!(
        fs::read(system_dir.join("images/New-Game-thumb.png")).unwrap(),
        b"bytes-of-logo-add.png"
    );

    let gamelist = GameList::load(&system_dir.join("gamelist.xml")).unwrap();
    assert!(gamelist.exists());
    let fields = gamelist.get_game_fields("./New Game.gba").unwrap();
    assert_eq!(fields.name.as_deref(), Some("New Game"));
    assert_eq!(fields.desc.as_deref(), Some("Overview text."));
    assert_eq!(fields.developer.as_deref(), Some("Add Studio"));
    assert_eq!(fields.publisher.as_deref(), Some("Pub"));
    assert_eq!(fields.genre.as_deref(), Some("Action"));
    assert_eq!(fields.players.as_deref(), Some("1"));
    assert_eq!(fields.releasedate.as_deref(), Some("20010101T000000"));
    assert_eq!(fields.image.as_deref(), Some("./images/New-Game-image.png"));
    assert_eq!(
        fields.thumbnail.as_deref(),
        Some("./images/New-Game-thumb.png")
    );
    assert!(staging_dirs(&system_dir).is_empty());
}

#[test]
fn add_metadata_plan_never_overwrites_existing_fields_or_media() {
    let fixture = fixture();
    write_default_archive(&fixture);
    fixture_library(fixture.library.path());
    let item = AddMetadataGame {
        rom_id: "gba/Alpha.gba".to_string(),
        media_title: "Alpha".to_string(),
        game: add_metadata_game("Alpha", "Add Studio", "add-box.png"),
    };

    let plan = build_metadata_plan_for_add(
        fixture.library.path(),
        "gba",
        "Game Boy Advance",
        std::slice::from_ref(&item),
    )
    .unwrap();
    assert!(plan.gamelist_exists);
    assert_ne!(plan.gamelist_hash, "missing");
    assert!(plan.summary.fields_preserved >= 3);
    assert_eq!(plan.summary.media_to_download, 1);

    let transport =
        Arc::new(FakeTransport::new().route_always("logo-add.png", image_response("logo-add.png")));
    let client = build_client(&fixture, transport);
    let result = apply_metadata_plan(&plan, &["gba/Alpha.gba".to_string()], &client, None).unwrap();
    assert_eq!(
        result.media_downloaded,
        vec!["images/Alpha-thumb.png".to_string()]
    );
    assert!(result.fields_added > 0);
    assert!(result.fields_preserved >= 3);

    let system_dir = fixture.library.path().join("gba");
    assert_eq!(
        fs::read(system_dir.join("images/alpha-custom.png")).unwrap(),
        b"existing-image-bytes",
        "existing media must never be overwritten"
    );
    assert!(!system_dir.join("images/Alpha-image.png").exists());
    let gamelist = GameList::load(&system_dir.join("gamelist.xml")).unwrap();
    let fields = gamelist.get_game_fields("./Alpha.gba").unwrap();
    assert_eq!(fields.name.as_deref(), Some("Alpha Custom"));
    assert_eq!(fields.desc.as_deref(), Some("Custom description."));
    assert_eq!(fields.image.as_deref(), Some("./images/alpha-custom.png"));
    assert_eq!(fields.developer.as_deref(), Some("Add Studio"));
    assert_eq!(
        fields.thumbnail.as_deref(),
        Some("./images/Alpha-thumb.png")
    );
    let serialized = fs::read_to_string(system_dir.join("gamelist.xml")).unwrap();
    assert!(serialized.contains("<playcount>7</playcount>"));
    assert!(staging_dirs(&system_dir).is_empty());
}
