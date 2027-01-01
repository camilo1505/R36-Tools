use std::collections::{HashSet, VecDeque};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use r36_core::http::{Clock, HttpError, HttpResponse, HttpTransport};
use r36_core::launchbox::{
    IMAGE_BASE_URL, LaunchBoxClient, LaunchBoxError, LookupExactness, all_canonical_systems,
    resolve_platform, system_id_for_launchbox_platform,
};
use r36_core::logs::Logger;
use r36_core::model::{RomEntry, RomFormat};

const METADATA_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<LaunchBox>
  <Game>
    <Name>Advance Wars 2 - Black Hole Rising</Name>
    <DatabaseID>1</DatabaseID>
    <Platform>Nintendo Game Boy Advance</Platform>
    <Overview>Kills &amp; stabs; the &#233;lite advance.</Overview>
    <ReleaseDate>2003-06-23</ReleaseDate>
    <ReleaseYear>2003</ReleaseYear>
    <Developer>Intelligent Systems</Developer>
    <Publisher>Nintendo</Publisher>
    <Genres>Strategy, Turn-Based</Genres>
    <MaxPlayers>4</MaxPlayers>
    <Cooperative>False</Cooperative>
    <CommunityRating>4.5</CommunityRating>
    <ESRB>E</ESRB>
    <WikipediaURL>https://en.wikipedia.org/wiki/Advance_Wars_2</WikipediaURL>
    <SteamAppId></SteamAppId>
    <VideoURL>https://www.youtube.com/watch?v=abc123</VideoURL>
  </Game>
  <Game>
    <Name>Sonic the Hedgehog</Name>
    <DatabaseID>2</DatabaseID>
    <Platform>Nintendo Game Boy Advance</Platform>
    <Overview><![CDATA[Raw <b>CDATA</b> overview]]></Overview>
    <Cooperative>True</Cooperative>
  </Game>
  <Game>
    <Name>Sonic the Hedgehog</Name>
    <DatabaseID>3</DatabaseID>
    <Platform>Sega Genesis</Platform>
  </Game>
  <Game>
    <Name>Yoshi's Island: Super Mario Advance 3</Name>
    <DatabaseID>4</DatabaseID>
    <Platform>Nintendo Game Boy Advance</Platform>
  </Game>
  <Game>
    <Name>Metal Slug - Super Vehicle-001</Name>
    <DatabaseID>20</DatabaseID>
    <Platform>Nintendo Game Boy Advance</Platform>
  </Game>
  <Game>
    <Name>Metal Slug: Super Vehicle 001</Name>
    <DatabaseID>21</DatabaseID>
    <Platform>Nintendo Game Boy Advance</Platform>
  </Game>
  <Game>
    <Name>Wario Land 4</Name>
    <DatabaseID>5</DatabaseID>
    <Platform>Nintendo Game Boy Advance</Platform>
  </Game>
  <Game>
    <Name>Nintendo Puzzle Collection</Name>
    <DatabaseID>30</DatabaseID>
    <Platform>Nintendo GameCube</Platform>
  </Game>
  <GameAlternateName>
    <AlternateName>Sonic 1</AlternateName>
    <Region>USA</Region>
    <DatabaseID>2</DatabaseID>
  </GameAlternateName>
  <GameAlternateName>
    <AlternateName>Unrelated Alt</AlternateName>
    <Region>USA</Region>
    <DatabaseID>999</DatabaseID>
  </GameAlternateName>
  <GameImage>
    <DatabaseID>1</DatabaseID>
    <FileName>box-front-1.png</FileName>
    <Type>Box - Front</Type>
    <Region>World</Region>
    <CRC32>DEADBEEF</CRC32>
  </GameImage>
  <GameImage>
    <DatabaseID>1</DatabaseID>
    <FileName>gameplay-1.png</FileName>
    <Type>Screenshot - Gameplay</Type>
    <Region>USA</Region>
  </GameImage>
  <GameImage>
    <DatabaseID>888</DatabaseID>
    <FileName>unrelated.png</FileName>
    <Type>Box - Front</Type>
  </GameImage>
</LaunchBox>
"#;

const FILES_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<LaunchBox>
  <File>
    <Platform>Nintendo Game Boy Advance</Platform>
    <FileName>Advance Wars 2 - Black Hole Rising (USA, Australia)</FileName>
    <GameName>Advance Wars 2 - Black Hole Rising</GameName>
  </File>
  <File>
    <Platform>Sega Genesis</Platform>
    <FileName>Sonic The Hedgehog (World) (Rev A)</FileName>
    <GameName>Sonic the Hedgehog</GameName>
  </File>
  <File>
    <Platform>Nintendo GameCube</Platform>
    <FileName>Puzzle Collection (USA)</FileName>
    <GameName>Nintendo Puzzle Collection</GameName>
  </File>
  <File>
    <Platform>Nintendo Game Boy Advance</Platform>
    <FileName>Nowhere Game (USA).gba</FileName>
    <GameName>Nowhere Game</GameName>
  </File>
</LaunchBox>
"#;

const PLATFORMS_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<LaunchBox><Platform><Name>Nintendo Game Boy Advance</Name></Platform></LaunchBox>
"#;

const MAME_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<LaunchBox><MameMachine><Name>mslug</Name></MameMachine></LaunchBox>
"#;

struct FakeTransport {
    responses: Mutex<VecDeque<std::result::Result<HttpResponse, HttpError>>>,
    requests: Mutex<Vec<(String, Vec<(String, String)>)>>,
}

impl FakeTransport {
    fn new(responses: Vec<std::result::Result<HttpResponse, HttpError>>) -> Self {
        Self {
            responses: Mutex::new(responses.into()),
            requests: Mutex::new(Vec::new()),
        }
    }

    fn requests(&self) -> Vec<(String, Vec<(String, String)>)> {
        self.requests.lock().unwrap().clone()
    }

    fn request_count(&self) -> usize {
        self.requests.lock().unwrap().len()
    }
}

impl HttpTransport for FakeTransport {
    fn get(&self, url: &str, headers: &[(&str, &str)]) -> Result<HttpResponse, HttpError> {
        self.requests.lock().unwrap().push((
            url.to_string(),
            headers
                .iter()
                .map(|(name, value)| ((*name).to_string(), (*value).to_string()))
                .collect(),
        ));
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

fn response(status: u16, body: Vec<u8>) -> std::result::Result<HttpResponse, HttpError> {
    Ok(HttpResponse {
        status,
        body,
        retry_after_secs: None,
        etag: None,
        last_modified: None,
        content_type: None,
    })
}

fn etag_response(
    status: u16,
    body: Vec<u8>,
    etag: &str,
) -> std::result::Result<HttpResponse, HttpError> {
    Ok(HttpResponse {
        status,
        body,
        retry_after_secs: None,
        etag: Some(etag.to_string()),
        last_modified: Some("Tue, 23 Dec 2026 10:00:00 GMT".to_string()),
        content_type: None,
    })
}

fn transport_error() -> std::result::Result<HttpResponse, HttpError> {
    Err(HttpError {
        message: "connection failed".to_string(),
    })
}

fn rom(id: &str, system_id: &str, title: &str) -> RomEntry {
    RomEntry {
        id: id.to_string(),
        system_id: system_id.to_string(),
        primary_path: format!("/roms/{system_id}/{title}.gba"),
        title: title.to_string(),
        files: Vec::new(),
        format: RomFormat::SingleFile,
        size_bytes: 0,
        incomplete: false,
        missing_files: Vec::new(),
    }
}

fn client_for(dir: &Path, transport: Arc<FakeTransport>, clock: Arc<FakeClock>) -> LaunchBoxClient {
    LaunchBoxClient::new(dir.to_path_buf(), transport, clock)
}

fn write_zip(dir: &Path, members: &[(&str, &str)]) -> PathBuf {
    let path = dir.join("Metadata.zip");
    let file = fs::File::create(&path).unwrap();
    let mut writer = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for (name, content) in members {
        writer.start_file(*name, options).unwrap();
        writer.write_all(content.as_bytes()).unwrap();
    }
    writer.finish().unwrap();
    path
}

fn write_default_fixture(dir: &Path) {
    write_zip(
        dir,
        &[
            ("Metadata.xml", METADATA_XML),
            ("Files.xml", FILES_XML),
            ("Platforms.xml", PLATFORMS_XML),
            ("Mame.xml", MAME_XML),
        ],
    );
}

// ---------------------------------------------------------------------------
// Platform mapping
// ---------------------------------------------------------------------------

#[test]
fn platform_mapping_table() {
    const MAPPING: &[(&str, &str)] = &[
        ("gba", "Nintendo Game Boy Advance"),
        ("gb", "Nintendo Game Boy"),
        ("gbc", "Nintendo Game Boy Color"),
        ("nes", "Nintendo Entertainment System"),
        ("famicom", "Nintendo Entertainment System"),
        ("snes", "Super Nintendo Entertainment System"),
        ("sfc", "Super Nintendo Entertainment System"),
        ("n64", "Nintendo 64"),
        ("nds", "Nintendo DS"),
        ("psp", "Sony PSP"),
        ("psx", "Sony Playstation"),
        ("megadrive", "Sega Genesis"),
        ("genh", "Sega Genesis"),
        ("mastersystem", "Sega Master System"),
        ("gamegear", "Sega Game Gear"),
        ("gameandwatch", "Nintendo Game & Watch"),
        ("atari5200", "Atari 5200"),
        ("atari7800", "Atari 7800"),
        ("atarilynx", "Atari Lynx"),
        ("cps1", "Arcade"),
        ("cps2", "Arcade"),
        ("cps3", "Arcade"),
        ("mame", "Arcade"),
        ("dreamcast", "Sega Dreamcast"),
        ("neogeo", "SNK Neo Geo AES"),
        ("pcengine", "NEC TurboGrafx-16"),
        ("ngp", "SNK Neo Geo Pocket"),
        ("ngpc", "SNK Neo Geo Pocket Color"),
        ("scummvm", "ScummVM"),
        ("wolf", "MS-DOS"),
    ];

    for (system_id, platform) in MAPPING {
        assert_eq!(resolve_platform(system_id), Some(*platform));
        assert_eq!(resolve_platform(&system_id.to_uppercase()), Some(*platform));
    }
    assert_eq!(resolve_platform("alg"), None);
    assert_eq!(resolve_platform("easyrpg"), None);
    assert_eq!(resolve_platform(""), None);
}

#[test]
fn comprehensive_platform_mapping_and_reverse_lookup() {
    assert_eq!(
        system_id_for_launchbox_platform("Atari 2600"),
        Some("atari2600")
    );
    assert_eq!(
        system_id_for_launchbox_platform("Sega Saturn"),
        Some("saturn")
    );
    assert_eq!(
        system_id_for_launchbox_platform("Nintendo Virtual Boy"),
        Some("virtualboy")
    );
    assert_eq!(
        system_id_for_launchbox_platform("Nintendo Famicom Disk System"),
        Some("fds")
    );
    assert_eq!(system_id_for_launchbox_platform("Arcade"), Some("mame"));
    assert_eq!(
        system_id_for_launchbox_platform("  sega saturn  "),
        Some("saturn")
    );
    assert_eq!(
        system_id_for_launchbox_platform("GameWave"),
        Some("gamewave")
    );
    assert_eq!(
        system_id_for_launchbox_platform("Game Wave Family Entertainment System"),
        Some("gamewave")
    );
    assert_eq!(system_id_for_launchbox_platform("Unknown Platform"), None);
    assert_eq!(system_id_for_launchbox_platform(""), None);

    assert_eq!(resolve_platform("atari2600"), Some("Atari 2600"));
    assert_eq!(resolve_platform("saturn"), Some("Sega Saturn"));
    assert_eq!(resolve_platform("virtualboy"), Some("Nintendo Virtual Boy"));
    assert_eq!(
        resolve_platform("fds"),
        Some("Nintendo Famicom Disk System")
    );
    assert_eq!(resolve_platform("mame"), Some("Arcade"));

    // Legacy aliases retained for compatibility.
    assert_eq!(
        resolve_platform("famicom"),
        Some("Nintendo Entertainment System")
    );
    assert_eq!(
        resolve_platform("sfc"),
        Some("Super Nintendo Entertainment System")
    );
    assert_eq!(resolve_platform("genh"), Some("Sega Genesis"));
    assert_eq!(resolve_platform("cps1"), Some("Arcade"));
    assert_eq!(resolve_platform("cps2"), Some("Arcade"));
    assert_eq!(resolve_platform("cps3"), Some("Arcade"));
    assert_eq!(resolve_platform("wolf"), Some("MS-DOS"));
}

#[test]
fn canonical_platform_catalog_is_complete_and_safe() {
    let systems = all_canonical_systems();
    // 190 LaunchBox platforms map to 189 unique local system ids because two
    // platform names intentionally share the `gamewave` folder.
    assert_eq!(systems.len(), 189);
    let mut seen_platforms = HashSet::new();
    for (system_id, platform) in &systems {
        assert!(!system_id.is_empty());
        assert!(
            system_id
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_'),
            "unsafe system id: {system_id}"
        );
        assert!(!system_id.contains(".."), "unsafe system id: {system_id}");
        assert!(!platform.trim().is_empty());
        assert!(
            seen_platforms.insert(*platform),
            "duplicate platform: {platform}"
        );
        assert_eq!(system_id_for_launchbox_platform(platform), Some(*system_id));
        assert_eq!(resolve_platform(system_id), Some(*platform));
    }
    assert!(
        systems.windows(2).all(|pairs| pairs[0].0 < pairs[1].0),
        "catalog must be sorted by system id"
    );
}

const CLUE_METADATA_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<LaunchBox>
  <Game>
    <Name>Shared Game</Name>
    <DatabaseID>1</DatabaseID>
    <Platform>Nintendo Game Boy Advance</Platform>
  </Game>
  <Game>
    <Name>Shared Game</Name>
    <DatabaseID>2</DatabaseID>
    <Platform>Sega Genesis</Platform>
  </Game>
  <Game>
    <Name>Title Only</Name>
    <DatabaseID>3</DatabaseID>
    <Platform>Sega Saturn</Platform>
  </Game>
  <Game>
    <Name>Normalized Target (USA)</Name>
    <DatabaseID>4</DatabaseID>
    <Platform>Nintendo Virtual Boy</Platform>
  </Game>
  <Game>
    <Name>Alternate Host</Name>
    <DatabaseID>5</DatabaseID>
    <Platform>Arcade</Platform>
  </Game>
  <GameAlternateName>
    <AlternateName>Alt Clue</AlternateName>
    <DatabaseID>5</DatabaseID>
  </GameAlternateName>
</LaunchBox>
"#;

const CLUE_FILES_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<LaunchBox>
  <File>
    <Platform>Nintendo Game Boy Advance</Platform>
    <FileName>Shared Game (USA)</FileName>
    <GameName>Shared Game</GameName>
  </File>
  <File>
    <Platform>Sega Genesis</Platform>
    <FileName>Shared Game (USA)</FileName>
    <GameName>Shared Game</GameName>
  </File>
</LaunchBox>
"#;

fn write_clue_fixture(dir: &Path) {
    write_zip(
        dir,
        &[
            ("Metadata.xml", CLUE_METADATA_XML),
            ("Files.xml", CLUE_FILES_XML),
        ],
    );
}

#[test]
fn available_platforms_lists_distinct_sorted_platforms() {
    let dir = tempfile::tempdir().unwrap();
    write_clue_fixture(dir.path());
    let client = client_for(
        dir.path(),
        Arc::new(FakeTransport::new(vec![])),
        Arc::new(FakeClock::new()),
    );

    assert_eq!(
        client.available_platforms().unwrap(),
        vec![
            "Arcade".to_string(),
            "Nintendo Game Boy Advance".to_string(),
            "Nintendo Virtual Boy".to_string(),
            "Sega Genesis".to_string(),
            "Sega Saturn".to_string(),
        ]
    );

    // A corrupt index is rebuilt once and the query retried.
    fs::write(dir.path().join("index.sqlite"), b"").unwrap();
    assert_eq!(client.available_platforms().unwrap().len(), 5);
}

#[test]
fn filename_platform_clues_uses_files_then_title_fallback() {
    let dir = tempfile::tempdir().unwrap();
    write_clue_fixture(dir.path());
    let client = client_for(
        dir.path(),
        Arc::new(FakeTransport::new(vec![])),
        Arc::new(FakeClock::new()),
    );

    // Files.xml clue via the title (extension stripped) returns every
    // platform sharing the key.
    assert_eq!(
        client
            .filename_platform_clues("SHARED GAME (USA).gba", "Shared Game (USA)")
            .unwrap(),
        vec![
            "Nintendo Game Boy Advance".to_string(),
            "Sega Genesis".to_string(),
        ]
    );
    // The full file name is also tried.
    assert_eq!(
        client
            .filename_platform_clues("shared game (usa)", "Something Else")
            .unwrap(),
        vec![
            "Nintendo Game Boy Advance".to_string(),
            "Sega Genesis".to_string(),
        ]
    );
    // No Files.xml entry: exact game name fallback.
    assert_eq!(
        client
            .filename_platform_clues("mystery.iso", "Title Only")
            .unwrap(),
        vec!["Sega Saturn".to_string()]
    );
    // Normalized title fallback.
    assert_eq!(
        client
            .filename_platform_clues("mystery.iso", "Normalized Target")
            .unwrap(),
        vec!["Nintendo Virtual Boy".to_string()]
    );
    // Alternate name fallback.
    assert_eq!(
        client
            .filename_platform_clues("mystery.iso", "Alt Clue")
            .unwrap(),
        vec!["Arcade".to_string()]
    );
    // No clue at all.
    assert!(
        client
            .filename_platform_clues("unknown.gba", "Nothing Here")
            .unwrap()
            .is_empty()
    );
}

#[test]
fn sql_clue_methods_require_the_archive() {
    let dir = tempfile::tempdir().unwrap();
    let client = client_for(
        dir.path(),
        Arc::new(FakeTransport::new(vec![])),
        Arc::new(FakeClock::new()),
    );
    assert_eq!(
        client.available_platforms().unwrap_err(),
        LaunchBoxError::DatabaseMissing
    );
    assert_eq!(
        client
            .filename_platform_clues("game.gba", "Game")
            .unwrap_err(),
        LaunchBoxError::DatabaseMissing
    );
}

// ---------------------------------------------------------------------------
// Lookup and matching
// ---------------------------------------------------------------------------

#[test]
fn lookup_matches_via_files_xml_with_full_fields() {
    let dir = tempfile::tempdir().unwrap();
    write_default_fixture(dir.path());
    let client = client_for(
        dir.path(),
        Arc::new(FakeTransport::new(vec![])),
        Arc::new(FakeClock::new()),
    );

    let matches = client
        .lookup_roms(
            "gba",
            &[rom(
                "rom-1",
                "gba",
                "Advance Wars 2 - Black Hole Rising (USA, Australia)",
            )],
        )
        .unwrap();

    let game = matches["rom-1"].game.as_ref().unwrap();
    assert_eq!(matches["rom-1"].exactness, LookupExactness::Exact);
    assert_eq!(game.database_id, "1");
    assert_eq!(game.name, "Advance Wars 2 - Black Hole Rising");
    assert_eq!(game.platform, "Nintendo Game Boy Advance");
    assert_eq!(
        game.overview.as_deref(),
        Some("Kills & stabs; the \u{e9}lite advance.")
    );
    assert_eq!(game.release_date.as_deref(), Some("2003-06-23"));
    assert_eq!(game.release_year.as_deref(), Some("2003"));
    assert_eq!(game.developer.as_deref(), Some("Intelligent Systems"));
    assert_eq!(game.publisher.as_deref(), Some("Nintendo"));
    assert_eq!(game.genres.as_deref(), Some("Strategy, Turn-Based"));
    assert_eq!(game.max_players.as_deref(), Some("4"));
    assert!(!game.cooperative);
    assert_eq!(game.community_rating, Some(4.5));
    assert_eq!(game.esrb.as_deref(), Some("E"));
    assert_eq!(
        game.wikipedia_url.as_deref(),
        Some("https://en.wikipedia.org/wiki/Advance_Wars_2")
    );
    assert_eq!(game.steam_app_id, None);
    assert_eq!(
        game.video_url.as_deref(),
        Some("https://www.youtube.com/watch?v=abc123")
    );
    assert!(game.alternate_names.is_empty());
    assert_eq!(game.images.len(), 2);
    assert_eq!(game.images[0].file_name, "box-front-1.png");
    assert_eq!(game.images[0].image_type, "Box - Front");
    assert_eq!(game.images[0].region, "World");
    assert_eq!(game.images[0].crc32.as_deref(), Some("DEADBEEF"));
    assert_eq!(game.images[1].image_type, "Screenshot - Gameplay");
    assert_eq!(game.images[1].crc32, None);
    assert_eq!(game.images_of_type("Box - Front").len(), 1);
}

#[test]
fn lookup_matches_exact_and_alternate_names() {
    let dir = tempfile::tempdir().unwrap();
    write_default_fixture(dir.path());
    let client = client_for(
        dir.path(),
        Arc::new(FakeTransport::new(vec![])),
        Arc::new(FakeClock::new()),
    );

    let matches = client
        .lookup_roms(
            "gba",
            &[
                rom("rom-1", "gba", "Sonic the Hedgehog"),
                rom("rom-2", "gba", "Sonic 1"),
                rom("rom-3", "gba", "Yoshi's Island - Super Mario Advance 3"),
            ],
        )
        .unwrap();

    assert_eq!(matches["rom-1"].exactness, LookupExactness::Exact);
    assert_eq!(matches["rom-1"].game.as_ref().unwrap().database_id, "2");
    assert_eq!(
        matches["rom-1"].game.as_ref().unwrap().overview.as_deref(),
        Some("Raw <b>CDATA</b> overview")
    );
    assert!(matches["rom-1"].game.as_ref().unwrap().cooperative);

    assert_eq!(matches["rom-2"].exactness, LookupExactness::Exact);
    assert_eq!(matches["rom-2"].game.as_ref().unwrap().database_id, "2");
    assert_eq!(
        matches["rom-2"].game.as_ref().unwrap().alternate_names,
        vec!["Sonic 1".to_string()]
    );

    assert_eq!(matches["rom-3"].exactness, LookupExactness::Normalized);
    assert_eq!(matches["rom-3"].game.as_ref().unwrap().database_id, "4");
}

#[test]
fn lookup_flags_ambiguous_and_picks_lowest_database_id() {
    let dir = tempfile::tempdir().unwrap();
    write_default_fixture(dir.path());
    let client = client_for(
        dir.path(),
        Arc::new(FakeTransport::new(vec![])),
        Arc::new(FakeClock::new()),
    );

    // Both Metal Slug games normalize to the same title, so the match is
    // ambiguous and resolved deterministically to the lowest DatabaseID.
    let matches = client
        .lookup_roms(
            "gba",
            &[rom("rom-1", "gba", "Metal Slug Super Vehicle 001 (World)")],
        )
        .unwrap();

    assert_eq!(matches["rom-1"].exactness, LookupExactness::Ambiguous);
    assert_eq!(matches["rom-1"].game.as_ref().unwrap().database_id, "20");
}

#[test]
fn lookup_uses_token_similarity_fallback() {
    let dir = tempfile::tempdir().unwrap();
    write_default_fixture(dir.path());
    let client = client_for(
        dir.path(),
        Arc::new(FakeTransport::new(vec![])),
        Arc::new(FakeClock::new()),
    );

    let matches = client
        .lookup_roms("gba", &[rom("rom-1", "gba", "Wario Land 4 Rumble")])
        .unwrap();

    match &matches["rom-1"].exactness {
        LookupExactness::Fuzzy(score) => {
            assert!(*score >= 0.6);
            assert!(*score <= 1.0);
        }
        other => panic!("expected fuzzy match, got {other:?}"),
    }
    assert_eq!(matches["rom-1"].game.as_ref().unwrap().name, "Wario Land 4");
}

#[test]
fn lookup_unmatched_returns_fuzzy_zero_with_no_game() {
    let dir = tempfile::tempdir().unwrap();
    write_default_fixture(dir.path());
    let client = client_for(
        dir.path(),
        Arc::new(FakeTransport::new(vec![])),
        Arc::new(FakeClock::new()),
    );

    let matches = client
        .lookup_roms("gba", &[rom("rom-1", "gba", "Zzz Completely Unrelated")])
        .unwrap();

    assert_eq!(matches["rom-1"].exactness, LookupExactness::Fuzzy(0.0));
    assert_eq!(matches["rom-1"].game, None);
}

#[test]
fn lookup_isolates_platforms() {
    let dir = tempfile::tempdir().unwrap();
    write_default_fixture(dir.path());
    let client = client_for(
        dir.path(),
        Arc::new(FakeTransport::new(vec![])),
        Arc::new(FakeClock::new()),
    );

    let genesis = client
        .lookup_roms(
            "genh",
            &[rom("rom-1", "genh", "Sonic The Hedgehog (World) (Rev A)")],
        )
        .unwrap();
    assert_eq!(genesis["rom-1"].exactness, LookupExactness::Exact);
    assert_eq!(genesis["rom-1"].game.as_ref().unwrap().database_id, "3");

    let unsupported = client.lookup_roms("alg", &[rom("rom-1", "alg", "Anything")]);
    assert_eq!(
        unsupported.unwrap_err(),
        LaunchBoxError::UnsupportedSystem("alg".to_string())
    );
}

#[test]
fn lookup_requires_database_and_reports_missing_archive() {
    let dir = tempfile::tempdir().unwrap();
    let client = client_for(
        dir.path(),
        Arc::new(FakeTransport::new(vec![])),
        Arc::new(FakeClock::new()),
    );

    let error = client
        .lookup_roms("gba", &[rom("rom-1", "gba", "Anything")])
        .unwrap_err();
    assert_eq!(error, LaunchBoxError::DatabaseMissing);
}

// ---------------------------------------------------------------------------
// Persistent SQLite index
// ---------------------------------------------------------------------------

const MODIFIED_METADATA_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<LaunchBox>
  <Game>
    <Name>Totally Different Game</Name>
    <DatabaseID>7</DatabaseID>
    <Platform>Nintendo Game Boy Advance</Platform>
  </Game>
</LaunchBox>
"#;

/// Regression: Files.xml entries whose GameName resolves to no Metadata.xml
/// game keep `files_map.game_ids` NULL; looking the FileName up must report
/// no match instead of failing with an invalid-column error.
#[test]
fn lookup_by_file_name_with_unresolved_game_returns_no_match() {
    let dir = tempfile::tempdir().unwrap();
    write_default_fixture(dir.path());
    let client = client_for(
        dir.path(),
        Arc::new(FakeTransport::new(vec![])),
        Arc::new(FakeClock::new()),
    );

    let matches = client
        .lookup_roms(
            "gba",
            &[
                rom("rom-1", "gba", "Nowhere Game (USA).gba"),
                rom("rom-2", "gba", "Sonic the Hedgehog"),
            ],
        )
        .unwrap();
    assert_eq!(matches["rom-1"].exactness, LookupExactness::Fuzzy(0.0));
    assert_eq!(matches["rom-1"].game, None);
    // The remaining lookup path stays functional.
    assert_eq!(matches["rom-2"].game.as_ref().unwrap().database_id, "2");
}

#[test]
fn lookup_builds_and_reuses_persistent_index() {
    let dir = tempfile::tempdir().unwrap();
    write_default_fixture(dir.path());
    let client = client_for(
        dir.path(),
        Arc::new(FakeTransport::new(vec![])),
        Arc::new(FakeClock::new()),
    );

    client
        .lookup_roms("gba", &[rom("rom-1", "gba", "Sonic the Hedgehog")])
        .unwrap();
    let index = dir.path().join("index.sqlite");
    assert!(index.is_file());
    assert!(!dir.path().join("index.sqlite.tmp").exists());
    let before = fs::read(&index).unwrap();

    // A second lookup reuses the validated index byte for byte.
    client
        .lookup_roms("gba", &[rom("rom-2", "gba", "Sonic 1")])
        .unwrap();
    assert_eq!(
        fs::read(&index).unwrap(),
        before,
        "a valid index must not be rebuilt"
    );
}

#[test]
fn stale_index_is_rebuilt_when_archive_changes() {
    let dir = tempfile::tempdir().unwrap();
    write_default_fixture(dir.path());
    let client = client_for(
        dir.path(),
        Arc::new(FakeTransport::new(vec![])),
        Arc::new(FakeClock::new()),
    );

    let first = client
        .lookup_roms("gba", &[rom("rom-1", "gba", "Sonic 1")])
        .unwrap();
    assert_eq!(first["rom-1"].exactness, LookupExactness::Exact);
    assert_eq!(first["rom-1"].game.as_ref().unwrap().database_id, "2");

    // A different archive invalidates the stored stamp; the index is rebuilt
    // and lookups reflect the new archive data.
    std::thread::sleep(std::time::Duration::from_millis(20));
    write_zip(
        dir.path(),
        &[
            ("Metadata.xml", MODIFIED_METADATA_XML),
            ("Files.xml", FILES_XML),
        ],
    );
    let second = client
        .lookup_roms(
            "gba",
            &[
                rom("rom-2", "gba", "Sonic 1"),
                rom("rom-3", "gba", "Totally Different Game"),
            ],
        )
        .unwrap();
    assert_eq!(second["rom-2"].exactness, LookupExactness::Fuzzy(0.0));
    assert_eq!(second["rom-2"].game, None);
    assert_eq!(second["rom-3"].exactness, LookupExactness::Exact);
    assert_eq!(second["rom-3"].game.as_ref().unwrap().database_id, "7");
}

#[test]
fn corrupt_index_is_rebuilt_automatically() {
    let dir = tempfile::tempdir().unwrap();
    write_default_fixture(dir.path());
    let client = client_for(
        dir.path(),
        Arc::new(FakeTransport::new(vec![])),
        Arc::new(FakeClock::new()),
    );

    client
        .lookup_roms("gba", &[rom("rom-1", "gba", "Sonic the Hedgehog")])
        .unwrap();
    let index = dir.path().join("index.sqlite");
    // Truncate the index to simulate corruption.
    fs::write(&index, b"").unwrap();

    let matches = client
        .lookup_roms("gba", &[rom("rom-2", "gba", "Sonic the Hedgehog")])
        .unwrap();
    assert_eq!(matches["rom-2"].game.as_ref().unwrap().database_id, "2");
    assert!(fs::metadata(&index).unwrap().len() > 0);
}

#[test]
fn lookup_is_parameterized_against_hostile_titles() {
    let dir = tempfile::tempdir().unwrap();
    write_default_fixture(dir.path());
    let client = client_for(
        dir.path(),
        Arc::new(FakeTransport::new(vec![])),
        Arc::new(FakeClock::new()),
    );

    let matches = client
        .lookup_roms(
            "gba",
            &[rom("rom-1", "gba", "Robert'); DROP TABLE games; --")],
        )
        .unwrap();
    assert_eq!(matches["rom-1"].game, None);

    // The games table survived: a normal lookup still works.
    let again = client
        .lookup_roms("gba", &[rom("rom-2", "gba", "Sonic 1")])
        .unwrap();
    assert_eq!(again["rom-2"].game.as_ref().unwrap().database_id, "2");
}

#[test]
fn ensure_database_builds_persistent_index() {
    let dir = tempfile::tempdir().unwrap();
    let transport = Arc::new(FakeTransport::new(vec![response(200, archive_bytes())]));
    let client = client_for(dir.path(), transport, Arc::new(FakeClock::new()));

    client.ensure_database(false).unwrap();
    assert!(dir.path().join("index.sqlite").is_file());

    client
        .lookup_roms("gba", &[rom("rom-1", "gba", "Sonic the Hedgehog")])
        .unwrap();
}

#[test]
fn remove_database_deletes_index_files() {
    let dir = tempfile::tempdir().unwrap();
    write_default_fixture(dir.path());
    let client = client_for(
        dir.path(),
        Arc::new(FakeTransport::new(vec![])),
        Arc::new(FakeClock::new()),
    );
    client
        .lookup_roms("gba", &[rom("rom-1", "gba", "Sonic the Hedgehog")])
        .unwrap();
    fs::write(dir.path().join("index.sqlite.tmp"), b"stale").unwrap();

    client.remove_database().unwrap();
    assert!(!dir.path().join("Metadata.zip").exists());
    assert!(!dir.path().join("index.sqlite").exists());
    assert!(!dir.path().join("index.sqlite.tmp").exists());
    // Idempotent.
    client.remove_database().unwrap();
}

#[test]
fn lookup_handles_malformed_and_missing_members() {
    let dir = tempfile::tempdir().unwrap();
    // Missing Files.xml.
    write_zip(dir.path(), &[("Metadata.xml", METADATA_XML)]);
    let client = client_for(
        dir.path(),
        Arc::new(FakeTransport::new(vec![])),
        Arc::new(FakeClock::new()),
    );
    assert!(matches!(
        client.lookup_roms("gba", &[rom("rom-1", "gba", "Anything")]),
        Err(LaunchBoxError::InvalidArchive(_))
    ));

    // Corrupt XML.
    let dir2 = tempfile::tempdir().unwrap();
    write_zip(
        dir2.path(),
        &[
            ("Metadata.xml", "<LaunchBox><Game><Name>broken"),
            ("Files.xml", FILES_XML),
        ],
    );
    let client2 = client_for(
        dir2.path(),
        Arc::new(FakeTransport::new(vec![])),
        Arc::new(FakeClock::new()),
    );
    assert!(matches!(
        client2.lookup_roms("gba", &[rom("rom-1", "gba", "Anything")]),
        Err(LaunchBoxError::InvalidArchive(_))
    ));

    // Corrupt zip bytes.
    let dir3 = tempfile::tempdir().unwrap();
    fs::write(dir3.path().join("Metadata.zip"), b"not a zip file").unwrap();
    let client3 = client_for(
        dir3.path(),
        Arc::new(FakeTransport::new(vec![])),
        Arc::new(FakeClock::new()),
    );
    assert!(matches!(
        client3.lookup_roms("gba", &[rom("rom-1", "gba", "Anything")]),
        Err(LaunchBoxError::InvalidArchive(_))
    ));

    // Empty games collection for the platform.
    let dir4 = tempfile::tempdir().unwrap();
    write_zip(
        dir4.path(),
        &[
            ("Metadata.xml", "<LaunchBox></LaunchBox>"),
            ("Files.xml", FILES_XML),
        ],
    );
    let client4 = client_for(
        dir4.path(),
        Arc::new(FakeTransport::new(vec![])),
        Arc::new(FakeClock::new()),
    );
    assert!(matches!(
        client4.lookup_roms("gba", &[rom("rom-1", "gba", "Anything")]),
        Err(LaunchBoxError::InvalidArchive(_))
    ));
}

// ---------------------------------------------------------------------------
// ensure_database / status / remove_database
// ---------------------------------------------------------------------------

fn archive_bytes() -> Vec<u8> {
    let dir = tempfile::tempdir().unwrap();
    write_default_fixture(dir.path());
    fs::read(dir.path().join("Metadata.zip")).unwrap()
}

#[test]
fn status_reports_missing_then_downloaded() {
    let dir = tempfile::tempdir().unwrap();
    let client = client_for(
        dir.path(),
        Arc::new(FakeTransport::new(vec![])),
        Arc::new(FakeClock::new()),
    );

    let status = client.status();
    assert!(!status.downloaded);
    assert_eq!(status.size_bytes, 0);
    assert!(status.updated_at.is_none());
    assert!(status.database_path.ends_with("Metadata.zip"));

    write_default_fixture(dir.path());
    let status = client.status();
    assert!(status.downloaded);
    assert!(status.size_bytes > 0);
    assert!(status.updated_at.is_some());
    assert!(status.database_path.ends_with("Metadata.zip"));
}

#[test]
fn ensure_database_downloads_validates_and_reuses() {
    let dir = tempfile::tempdir().unwrap();
    let body = archive_bytes();
    let transport = Arc::new(FakeTransport::new(vec![etag_response(
        200,
        body.clone(),
        "\"v1\"",
    )]));
    let clock = Arc::new(FakeClock::new());
    let logger = Arc::new(Logger::new(dir.path().join("logs"), 1024 * 1024).unwrap());
    let client = LaunchBoxClient::new(dir.path().to_path_buf(), transport.clone(), clock)
        .with_logger(logger);

    let status = client.ensure_database(false).unwrap();
    assert!(status.downloaded);
    assert_eq!(status.size_bytes, body.len() as u64);
    assert_eq!(
        fs::read_to_string(dir.path().join("Metadata.zip.etag")).unwrap(),
        "\"v1\"\nTue, 23 Dec 2026 10:00:00 GMT\n"
    );
    assert!(!dir.path().join("Metadata.zip.part").exists());
    assert_eq!(
        transport.requests(),
        vec![(r36_core::launchbox::ARCHIVE_URL.to_string(), vec![])]
    );

    // Existing archive and no force update: no network request.
    client.ensure_database(false).unwrap();
    assert_eq!(transport.request_count(), 1);
}

#[test]
fn ensure_database_force_update_sends_validators_and_keeps_on_304() {
    let dir = tempfile::tempdir().unwrap();
    write_default_fixture(dir.path());
    fs::write(
        dir.path().join("Metadata.zip.etag"),
        "\"v1\"\nTue, 23 Dec 2026 10:00:00 GMT\n",
    )
    .unwrap();
    let transport = Arc::new(FakeTransport::new(vec![response(304, Vec::new())]));
    let client = client_for(dir.path(), transport.clone(), Arc::new(FakeClock::new()));

    let status = client.ensure_database(true).unwrap();
    assert!(status.downloaded);
    let (_, headers) = &transport.requests()[0];
    assert!(headers.contains(&("If-None-Match".to_string(), "\"v1\"".to_string())));
    assert!(headers.contains(&(
        "If-Modified-Since".to_string(),
        "Tue, 23 Dec 2026 10:00:00 GMT".to_string()
    )));
    assert!(!dir.path().join("Metadata.zip.part").exists());

    // Force update with a fresh 200 response replaces the archive.
    let body2 = archive_bytes();
    let transport2 = Arc::new(FakeTransport::new(vec![etag_response(
        200,
        body2.clone(),
        "\"v2\"",
    )]));
    let client2 = client_for(dir.path(), transport2, Arc::new(FakeClock::new()));
    let status2 = client2.ensure_database(true).unwrap();
    assert_eq!(status2.size_bytes, body2.len() as u64);
    assert_eq!(
        fs::read_to_string(dir.path().join("Metadata.zip.etag")).unwrap(),
        "\"v2\"\nTue, 23 Dec 2026 10:00:00 GMT\n"
    );
}

#[test]
fn ensure_database_falls_back_to_stored_copy_on_network_failure() {
    let dir = tempfile::tempdir().unwrap();
    write_default_fixture(dir.path());
    let before = fs::read(dir.path().join("Metadata.zip")).unwrap();

    let transport = Arc::new(FakeTransport::new(vec![transport_error()]));
    let client = client_for(dir.path(), transport, Arc::new(FakeClock::new()));
    let status = client.ensure_database(true).unwrap();
    assert!(status.downloaded);
    assert_eq!(fs::read(dir.path().join("Metadata.zip")).unwrap(), before);
    assert!(!dir.path().join("Metadata.zip.part").exists());

    // Without a stored copy the failure is surfaced.
    let dir2 = tempfile::tempdir().unwrap();
    let transport2 = Arc::new(FakeTransport::new(vec![transport_error()]));
    let client2 = client_for(dir2.path(), transport2, Arc::new(FakeClock::new()));
    assert_eq!(
        client2.ensure_database(true).unwrap_err(),
        LaunchBoxError::Network
    );
}

#[test]
fn ensure_database_rejects_invalid_archive_and_keeps_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let transport = Arc::new(FakeTransport::new(vec![response(
        200,
        b"not a zip".to_vec(),
    )]));
    let client = client_for(dir.path(), transport, Arc::new(FakeClock::new()));

    assert!(matches!(
        client.ensure_database(false),
        Err(LaunchBoxError::InvalidArchive(_))
    ));
    assert!(!dir.path().join("Metadata.zip").exists());
    assert!(!dir.path().join("Metadata.zip.part").exists());

    // A 200 response with a truncated zip is rejected too.
    let dir2 = tempfile::tempdir().unwrap();
    let only_metadata = archive_bytes();
    let transport2 = Arc::new(FakeTransport::new(vec![response(
        200,
        only_metadata[..only_metadata.len() / 2].to_vec(),
    )]));
    let client2 = client_for(dir2.path(), transport2, Arc::new(FakeClock::new()));
    assert!(matches!(
        client2.ensure_database(false),
        Err(LaunchBoxError::InvalidArchive(_))
    ));
    assert!(!dir2.path().join("Metadata.zip").exists());
}

#[test]
fn ensure_database_server_error_falls_back_only_with_stored_copy() {
    let dir = tempfile::tempdir().unwrap();
    write_default_fixture(dir.path());
    let transport = Arc::new(FakeTransport::new(vec![response(500, Vec::new())]));
    let client = client_for(dir.path(), transport, Arc::new(FakeClock::new()));
    assert!(client.ensure_database(true).unwrap().downloaded);

    let dir2 = tempfile::tempdir().unwrap();
    let transport2 = Arc::new(FakeTransport::new(vec![response(500, Vec::new())]));
    let client2 = client_for(dir2.path(), transport2, Arc::new(FakeClock::new()));
    assert_eq!(
        client2.ensure_database(true).unwrap_err(),
        LaunchBoxError::Network
    );
}

#[test]
fn remove_database_deletes_archive_and_validators() {
    let dir = tempfile::tempdir().unwrap();
    write_default_fixture(dir.path());
    fs::write(dir.path().join("Metadata.zip.etag"), "\"v1\"\n\n").unwrap();
    fs::write(dir.path().join("Metadata.zip.part"), b"partial").unwrap();
    let client = client_for(
        dir.path(),
        Arc::new(FakeTransport::new(vec![])),
        Arc::new(FakeClock::new()),
    );

    client.remove_database().unwrap();
    assert!(!dir.path().join("Metadata.zip").exists());
    assert!(!dir.path().join("Metadata.zip.etag").exists());
    assert!(!dir.path().join("Metadata.zip.part").exists());
    // Idempotent.
    client.remove_database().unwrap();
}

#[test]
fn ensure_database_logs_launchbox_category() {
    let dir = tempfile::tempdir().unwrap();
    let body = archive_bytes();
    let transport = Arc::new(FakeTransport::new(vec![response(200, body)]));
    let clock = Arc::new(FakeClock::new());
    let logger = Arc::new(Logger::new(dir.path().join("logs"), 1024 * 1024).unwrap());
    let client = LaunchBoxClient::new(dir.path().to_path_buf(), transport, clock)
        .with_logger(logger.clone());

    client.ensure_database(false).unwrap();
    let entries = logger.read_recent(20).unwrap();
    assert!(entries.iter().any(|entry| entry.category == "launchbox"
        && entry.message.contains("LaunchBox database updated")));
}

// ---------------------------------------------------------------------------
// Image downloads
// ---------------------------------------------------------------------------

fn image_response(
    status: u16,
    body: &str,
    retry_after_secs: Option<u64>,
) -> std::result::Result<HttpResponse, HttpError> {
    Ok(HttpResponse {
        status,
        body: body.as_bytes().to_vec(),
        retry_after_secs,
        etag: None,
        last_modified: None,
        content_type: Some("image/png".to_string()),
    })
}

#[test]
fn download_image_validates_url() {
    let dir = tempfile::tempdir().unwrap();
    let transport = Arc::new(FakeTransport::new(vec![]));
    let clock = Arc::new(FakeClock::new());
    let client = client_for(dir.path(), transport, clock);

    let error = client
        .download_image("https://evil.example.com/box.png", 32 * 1024 * 1024)
        .unwrap_err();
    assert!(matches!(error, LaunchBoxError::ImageDownload(_)));
    assert_eq!(
        error,
        LaunchBoxError::ImageDownload("image URL is not a LaunchBox image URL".to_string())
    );
}

#[test]
fn download_image_success_and_rate_limiting() {
    let dir = tempfile::tempdir().unwrap();
    let transport = Arc::new(FakeTransport::new(vec![
        image_response(200, "first", None),
        image_response(200, "second", None),
    ]));
    let clock = Arc::new(FakeClock::new());
    let client = client_for(dir.path(), transport.clone(), clock.clone());

    let url = format!("{IMAGE_BASE_URL}box-front-1.png");
    assert_eq!(client.download_image(&url, 1024).unwrap(), b"first");
    assert_eq!(client.download_image(&url, 1024).unwrap(), b"second");

    assert_eq!(transport.request_count(), 2);
    assert_eq!(clock.sleeps(), vec![250]);
}

#[test]
fn download_image_retries_on_transport_and_server_errors() {
    let dir = tempfile::tempdir().unwrap();
    let transport = Arc::new(FakeTransport::new(vec![
        transport_error(),
        image_response(500, "boom", None),
        image_response(200, "ok", None),
    ]));
    let clock = Arc::new(FakeClock::new());
    let client = client_for(dir.path(), transport.clone(), clock.clone());

    let url = format!("{IMAGE_BASE_URL}box-front-1.png");
    assert_eq!(client.download_image(&url, 1024).unwrap(), b"ok");
    assert_eq!(transport.request_count(), 3);
    assert_eq!(clock.sleeps(), vec![250, 500]);
}

#[test]
fn download_image_honors_retry_after_on_429() {
    let dir = tempfile::tempdir().unwrap();
    let transport = Arc::new(FakeTransport::new(vec![
        image_response(429, "slow down", Some(2)),
        image_response(200, "ok", None),
    ]));
    let clock = Arc::new(FakeClock::new());
    let client = client_for(dir.path(), transport, clock.clone());

    let url = format!("{IMAGE_BASE_URL}box-front-1.png");
    assert_eq!(client.download_image(&url, 1024).unwrap(), b"ok");
    assert_eq!(clock.sleeps(), vec![2000]);
}

#[test]
fn download_image_does_not_retry_client_errors() {
    let dir = tempfile::tempdir().unwrap();
    let transport = Arc::new(FakeTransport::new(vec![image_response(
        404, "missing", None,
    )]));
    let clock = Arc::new(FakeClock::new());
    let client = client_for(dir.path(), transport.clone(), clock.clone());

    let url = format!("{IMAGE_BASE_URL}missing.png");
    let error = client.download_image(&url, 1024).unwrap_err();
    assert!(matches!(error, LaunchBoxError::ImageDownload(_)));
    assert_eq!(transport.request_count(), 1);
    assert_eq!(clock.sleeps(), Vec::<u64>::new());
}

#[test]
fn download_image_caps_body_size() {
    let dir = tempfile::tempdir().unwrap();
    let transport = Arc::new(FakeTransport::new(vec![image_response(
        200,
        "0123456789",
        None,
    )]));
    let clock = Arc::new(FakeClock::new());
    let client = client_for(dir.path(), transport, clock);

    let url = format!("{IMAGE_BASE_URL}box-front-1.png");
    assert_eq!(
        client.download_image(&url, 5).unwrap_err(),
        LaunchBoxError::ImageTooLarge
    );
}

#[test]
fn download_image_gives_up_after_four_attempts() {
    let dir = tempfile::tempdir().unwrap();
    let transport = Arc::new(FakeTransport::new(vec![
        image_response(500, "a", None),
        image_response(500, "b", None),
        image_response(500, "c", None),
        image_response(500, "d", None),
    ]));
    let clock = Arc::new(FakeClock::new());
    let client = client_for(dir.path(), transport.clone(), clock.clone());

    let url = format!("{IMAGE_BASE_URL}box-front-1.png");
    let error = client.download_image(&url, 1024).unwrap_err();
    assert!(matches!(error, LaunchBoxError::ImageDownload(_)));
    assert_eq!(transport.request_count(), 4);
    assert_eq!(clock.sleeps(), vec![250, 500, 1000]);
}
