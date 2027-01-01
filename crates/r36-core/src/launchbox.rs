use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::str;
use std::sync::{Arc, Mutex};

use quick_xml::Reader;
use quick_xml::escape::resolve_predefined_entity;
use quick_xml::events::Event;
use rusqlite::OptionalExtension;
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
const INDEX_FILE_NAME: &str = "index.sqlite";
const INDEX_TMP_FILE_NAME: &str = "index.sqlite.tmp";
const INDEX_SCHEMA_VERSION: &str = "1";

const INDEX_SCHEMA_SQL: &str = "
CREATE TABLE meta(key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE games(
    id INTEGER PRIMARY KEY,
    database_id TEXT NOT NULL,
    platform TEXT NOT NULL,
    name TEXT NOT NULL,
    name_lower TEXT NOT NULL,
    normalized_name TEXT NOT NULL,
    overview TEXT,
    release_date TEXT,
    release_year TEXT,
    developer TEXT,
    publisher TEXT,
    genres TEXT,
    max_players TEXT,
    cooperative INTEGER NOT NULL DEFAULT 0,
    community_rating REAL,
    esrb TEXT,
    wikipedia_url TEXT,
    steam_app_id TEXT,
    video_url TEXT
);
CREATE INDEX idx_games_platform_name ON games(platform, name_lower);
CREATE INDEX idx_games_platform_normalized ON games(platform, normalized_name);
CREATE INDEX idx_games_database_id ON games(database_id);
CREATE TABLE alternate_names(
    game_id INTEGER NOT NULL,
    name TEXT NOT NULL,
    name_lower TEXT NOT NULL,
    normalized_name TEXT NOT NULL
);
CREATE INDEX idx_alternate_names_game ON alternate_names(game_id);
CREATE INDEX idx_alternate_names_name ON alternate_names(name_lower);
CREATE INDEX idx_alternate_names_normalized ON alternate_names(normalized_name);
CREATE TABLE images(
    game_id INTEGER NOT NULL,
    file_name TEXT NOT NULL,
    image_type TEXT NOT NULL,
    region TEXT NOT NULL,
    crc32 TEXT
);
CREATE INDEX idx_images_game ON images(game_id);
CREATE TABLE files_map(
    platform TEXT NOT NULL,
    file_name_lower TEXT NOT NULL,
    game_name TEXT NOT NULL,
    game_name_lower TEXT NOT NULL,
    game_name_normalized TEXT NOT NULL,
    game_ids TEXT,
    PRIMARY KEY(platform, file_name_lower)
) WITHOUT ROWID;
";

/// Resolves Files.xml game names against the collected games: exact
/// (lowercased) name first, then normalized name, mirroring the previous
/// in-memory resolution.
const INDEX_RESOLVE_SQL: &str = "
UPDATE files_map SET game_ids = (
    SELECT group_concat(g.database_id)
    FROM games g
    WHERE g.platform = files_map.platform
      AND g.name_lower = files_map.game_name_lower
      AND trim(g.name_lower) <> ''
);
UPDATE files_map SET game_ids = (
    SELECT group_concat(g.database_id)
    FROM games g
    WHERE g.platform = files_map.platform
      AND g.normalized_name = files_map.game_name_normalized
      AND g.normalized_name <> ''
)
WHERE game_ids IS NULL;
";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PlatformMapping {
    system_id: &'static str,
    launchbox: &'static str,
}

/// Canonical mapping of every LaunchBox platform to its local ES/R36 system
/// folder id.
const PLATFORM_MAPPINGS: &[PlatformMapping] = &[
    PlatformMapping {
        system_id: "3do",
        launchbox: "3DO Interactive Multiplayer",
    },
    PlatformMapping {
        system_id: "apf",
        launchbox: "APF Imagination Machine",
    },
    PlatformMapping {
        system_id: "pegasus",
        launchbox: "Aamber Pegasus",
    },
    PlatformMapping {
        system_id: "archimedes",
        launchbox: "Acorn Archimedes",
    },
    PlatformMapping {
        system_id: "atom",
        launchbox: "Acorn Atom",
    },
    PlatformMapping {
        system_id: "electron",
        launchbox: "Acorn Electron",
    },
    PlatformMapping {
        system_id: "amstradcpc",
        launchbox: "Amstrad CPC",
    },
    PlatformMapping {
        system_id: "gx4000",
        launchbox: "Amstrad GX4000",
    },
    PlatformMapping {
        system_id: "android",
        launchbox: "Android",
    },
    PlatformMapping {
        system_id: "apogee",
        launchbox: "Apogee BK-01",
    },
    PlatformMapping {
        system_id: "apple2",
        launchbox: "Apple II",
    },
    PlatformMapping {
        system_id: "apple2gs",
        launchbox: "Apple IIGS",
    },
    PlatformMapping {
        system_id: "macos",
        launchbox: "Apple Mac OS",
    },
    PlatformMapping {
        system_id: "ios",
        launchbox: "Apple iOS",
    },
    PlatformMapping {
        system_id: "mame",
        launchbox: "Arcade",
    },
    PlatformMapping {
        system_id: "arduboy",
        launchbox: "Arduboy",
    },
    PlatformMapping {
        system_id: "atari2600",
        launchbox: "Atari 2600",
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
        system_id: "atari800",
        launchbox: "Atari 800",
    },
    PlatformMapping {
        system_id: "atarijaguar",
        launchbox: "Atari Jaguar",
    },
    PlatformMapping {
        system_id: "atarijaguarcd",
        launchbox: "Atari Jaguar CD",
    },
    PlatformMapping {
        system_id: "atarilynx",
        launchbox: "Atari Lynx",
    },
    PlatformMapping {
        system_id: "atarist",
        launchbox: "Atari ST",
    },
    PlatformMapping {
        system_id: "atarixegs",
        launchbox: "Atari XEGS",
    },
    PlatformMapping {
        system_id: "bbcmicro",
        launchbox: "BBC Microcomputer System",
    },
    PlatformMapping {
        system_id: "astrocade",
        launchbox: "Bally Astrocade",
    },
    PlatformMapping {
        system_id: "supervision8000",
        launchbox: "Bandai Super Vision 8000",
    },
    PlatformMapping {
        system_id: "camputerslynx",
        launchbox: "Camputers Lynx",
    },
    PlatformMapping {
        system_id: "casioloopy",
        launchbox: "Casio Loopy",
    },
    PlatformMapping {
        system_id: "casiopv1000",
        launchbox: "Casio PV-1000",
    },
    PlatformMapping {
        system_id: "colecoadam",
        launchbox: "Coleco ADAM",
    },
    PlatformMapping {
        system_id: "colecovision",
        launchbox: "ColecoVision",
    },
    PlatformMapping {
        system_id: "c128",
        launchbox: "Commodore 128",
    },
    PlatformMapping {
        system_id: "c64",
        launchbox: "Commodore 64",
    },
    PlatformMapping {
        system_id: "amiga",
        launchbox: "Commodore Amiga",
    },
    PlatformMapping {
        system_id: "amigacd32",
        launchbox: "Commodore Amiga CD32",
    },
    PlatformMapping {
        system_id: "cdtv",
        launchbox: "Commodore CDTV",
    },
    PlatformMapping {
        system_id: "maxmachine",
        launchbox: "Commodore MAX Machine",
    },
    PlatformMapping {
        system_id: "pet",
        launchbox: "Commodore PET",
    },
    PlatformMapping {
        system_id: "plus4",
        launchbox: "Commodore Plus 4",
    },
    PlatformMapping {
        system_id: "vic20",
        launchbox: "Commodore VIC-20",
    },
    PlatformMapping {
        system_id: "dragon",
        launchbox: "Dragon 32/64",
    },
    PlatformMapping {
        system_id: "colourgenie",
        launchbox: "EACA EG2000 Colour Genie",
    },
    PlatformMapping {
        system_id: "tvgames",
        launchbox: "Elektor TV Games Computer",
    },
    PlatformMapping {
        system_id: "bk",
        launchbox: "Elektronika BK",
    },
    PlatformMapping {
        system_id: "arcadia2001",
        launchbox: "Emerson Arcadia 2001",
    },
    PlatformMapping {
        system_id: "enterprise",
        launchbox: "Enterprise",
    },
    PlatformMapping {
        system_id: "adventurevision",
        launchbox: "Entex Adventure Vision",
    },
    PlatformMapping {
        system_id: "gamepocket",
        launchbox: "Epoch Game Pocket Computer",
    },
    PlatformMapping {
        system_id: "supercassettevision",
        launchbox: "Epoch Super Cassette Vision",
    },
    PlatformMapping {
        system_id: "exl100",
        launchbox: "Exelvision EXL 100",
    },
    PlatformMapping {
        system_id: "sorcerer",
        launchbox: "Exidy Sorcerer",
    },
    PlatformMapping {
        system_id: "channelf",
        launchbox: "Fairchild Channel F",
    },
    PlatformMapping {
        system_id: "fmtownsmarty",
        launchbox: "Fujitsu FM Towns Marty",
    },
    PlatformMapping {
        system_id: "fm7",
        launchbox: "Fujitsu FM-7",
    },
    PlatformMapping {
        system_id: "superacan",
        launchbox: "Funtech Super Acan",
    },
    PlatformMapping {
        system_id: "vectrex",
        launchbox: "GCE Vectrex",
    },
    PlatformMapping {
        system_id: "gamewave",
        launchbox: "Game Wave Family Entertainment System",
    },
    PlatformMapping {
        system_id: "gp32",
        launchbox: "GamePark GP32",
    },
    PlatformMapping {
        system_id: "gamewave",
        launchbox: "GameWave",
    },
    PlatformMapping {
        system_id: "gamemaster",
        launchbox: "Hartung Game Master",
    },
    PlatformMapping {
        system_id: "hectorhrx",
        launchbox: "Hector HRX",
    },
    PlatformMapping {
        system_id: "vc4000",
        launchbox: "Interton VC 4000",
    },
    PlatformMapping {
        system_id: "jupiterace",
        launchbox: "Jupiter Ace",
    },
    PlatformMapping {
        system_id: "linux",
        launchbox: "Linux",
    },
    PlatformMapping {
        system_id: "dos",
        launchbox: "MS-DOS",
    },
    PlatformMapping {
        system_id: "mugen",
        launchbox: "MUGEN",
    },
    PlatformMapping {
        system_id: "odyssey",
        launchbox: "Magnavox Odyssey",
    },
    PlatformMapping {
        system_id: "odyssey2",
        launchbox: "Magnavox Odyssey 2",
    },
    PlatformMapping {
        system_id: "alice",
        launchbox: "Matra and Hachette Alice",
    },
    PlatformMapping {
        system_id: "aquarius",
        launchbox: "Mattel Aquarius",
    },
    PlatformMapping {
        system_id: "hyperscan",
        launchbox: "Mattel HyperScan",
    },
    PlatformMapping {
        system_id: "intellivision",
        launchbox: "Mattel Intellivision",
    },
    PlatformMapping {
        system_id: "megaduck",
        launchbox: "Mega Duck",
    },
    PlatformMapping {
        system_id: "mtx512",
        launchbox: "Memotech MTX512",
    },
    PlatformMapping {
        system_id: "msx",
        launchbox: "Microsoft MSX",
    },
    PlatformMapping {
        system_id: "msx2",
        launchbox: "Microsoft MSX2",
    },
    PlatformMapping {
        system_id: "msx2plus",
        launchbox: "Microsoft MSX2+",
    },
    PlatformMapping {
        system_id: "xbox",
        launchbox: "Microsoft Xbox",
    },
    PlatformMapping {
        system_id: "xbox360",
        launchbox: "Microsoft Xbox 360",
    },
    PlatformMapping {
        system_id: "xboxone",
        launchbox: "Microsoft Xbox One",
    },
    PlatformMapping {
        system_id: "xboxseriesxs",
        launchbox: "Microsoft Xbox Series X/S",
    },
    PlatformMapping {
        system_id: "pc8801",
        launchbox: "NEC PC-8801",
    },
    PlatformMapping {
        system_id: "pc9801",
        launchbox: "NEC PC-9801",
    },
    PlatformMapping {
        system_id: "pcfx",
        launchbox: "NEC PC-FX",
    },
    PlatformMapping {
        system_id: "pcengine",
        launchbox: "NEC TurboGrafx-16",
    },
    PlatformMapping {
        system_id: "pcenginecd",
        launchbox: "NEC TurboGrafx-CD",
    },
    PlatformMapping {
        system_id: "namcos22",
        launchbox: "Namco System 22",
    },
    PlatformMapping {
        system_id: "3ds",
        launchbox: "Nintendo 3DS",
    },
    PlatformMapping {
        system_id: "n64",
        launchbox: "Nintendo 64",
    },
    PlatformMapping {
        system_id: "n64dd",
        launchbox: "Nintendo 64DD",
    },
    PlatformMapping {
        system_id: "nds",
        launchbox: "Nintendo DS",
    },
    PlatformMapping {
        system_id: "nes",
        launchbox: "Nintendo Entertainment System",
    },
    PlatformMapping {
        system_id: "fds",
        launchbox: "Nintendo Famicom Disk System",
    },
    PlatformMapping {
        system_id: "gameandwatch",
        launchbox: "Nintendo Game & Watch",
    },
    PlatformMapping {
        system_id: "gb",
        launchbox: "Nintendo Game Boy",
    },
    PlatformMapping {
        system_id: "gba",
        launchbox: "Nintendo Game Boy Advance",
    },
    PlatformMapping {
        system_id: "gbc",
        launchbox: "Nintendo Game Boy Color",
    },
    PlatformMapping {
        system_id: "gc",
        launchbox: "Nintendo GameCube",
    },
    PlatformMapping {
        system_id: "pokemini",
        launchbox: "Nintendo Pokemon Mini",
    },
    PlatformMapping {
        system_id: "satellaview",
        launchbox: "Nintendo Satellaview",
    },
    PlatformMapping {
        system_id: "switch",
        launchbox: "Nintendo Switch",
    },
    PlatformMapping {
        system_id: "switch2",
        launchbox: "Nintendo Switch 2",
    },
    PlatformMapping {
        system_id: "virtualboy",
        launchbox: "Nintendo Virtual Boy",
    },
    PlatformMapping {
        system_id: "wii",
        launchbox: "Nintendo Wii",
    },
    PlatformMapping {
        system_id: "wiiu",
        launchbox: "Nintendo Wii U",
    },
    PlatformMapping {
        system_id: "ngage",
        launchbox: "Nokia N-Gage",
    },
    PlatformMapping {
        system_id: "nuon",
        launchbox: "Nuon",
    },
    PlatformMapping {
        system_id: "openbor",
        launchbox: "OpenBOR",
    },
    PlatformMapping {
        system_id: "oric",
        launchbox: "Oric Atmos",
    },
    PlatformMapping {
        system_id: "othello",
        launchbox: "Othello Multivision",
    },
    PlatformMapping {
        system_id: "ouya",
        launchbox: "Ouya",
    },
    PlatformMapping {
        system_id: "supergrafx",
        launchbox: "PC Engine SuperGrafx",
    },
    PlatformMapping {
        system_id: "pico8",
        launchbox: "PICO-8",
    },
    PlatformMapping {
        system_id: "cdi",
        launchbox: "Philips CD-i",
    },
    PlatformMapping {
        system_id: "vg5000",
        launchbox: "Philips VG 5000",
    },
    PlatformMapping {
        system_id: "videopac",
        launchbox: "Philips Videopac+",
    },
    PlatformMapping {
        system_id: "pinball",
        launchbox: "Pinball",
    },
    PlatformMapping {
        system_id: "laseractive",
        launchbox: "Pioneer LaserActive",
    },
    PlatformMapping {
        system_id: "studio2",
        launchbox: "RCA Studio II",
    },
    PlatformMapping {
        system_id: "samcoupe",
        launchbox: "SAM Coupé",
    },
    PlatformMapping {
        system_id: "neogeo",
        launchbox: "SNK Neo Geo AES",
    },
    PlatformMapping {
        system_id: "neogeocd",
        launchbox: "SNK Neo Geo CD",
    },
    PlatformMapping {
        system_id: "neogeomvs",
        launchbox: "SNK Neo Geo MVS",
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
        system_id: "atomiswave",
        launchbox: "Sammy Atomiswave",
    },
    PlatformMapping {
        system_id: "scummvm",
        launchbox: "ScummVM",
    },
    PlatformMapping {
        system_id: "sega32x",
        launchbox: "Sega 32X",
    },
    PlatformMapping {
        system_id: "segacd",
        launchbox: "Sega CD",
    },
    PlatformMapping {
        system_id: "segacd32x",
        launchbox: "Sega CD 32X",
    },
    PlatformMapping {
        system_id: "dreamcast",
        launchbox: "Sega Dreamcast",
    },
    PlatformMapping {
        system_id: "dreamcastvmu",
        launchbox: "Sega Dreamcast VMU",
    },
    PlatformMapping {
        system_id: "gamegear",
        launchbox: "Sega Game Gear",
    },
    PlatformMapping {
        system_id: "megadrive",
        launchbox: "Sega Genesis",
    },
    PlatformMapping {
        system_id: "hikaru",
        launchbox: "Sega Hikaru",
    },
    PlatformMapping {
        system_id: "mastersystem",
        launchbox: "Sega Master System",
    },
    PlatformMapping {
        system_id: "model1",
        launchbox: "Sega Model 1",
    },
    PlatformMapping {
        system_id: "model2",
        launchbox: "Sega Model 2",
    },
    PlatformMapping {
        system_id: "model3",
        launchbox: "Sega Model 3",
    },
    PlatformMapping {
        system_id: "naomi",
        launchbox: "Sega Naomi",
    },
    PlatformMapping {
        system_id: "naomi2",
        launchbox: "Sega Naomi 2",
    },
    PlatformMapping {
        system_id: "segapico",
        launchbox: "Sega Pico",
    },
    PlatformMapping {
        system_id: "sc3000",
        launchbox: "Sega SC-3000",
    },
    PlatformMapping {
        system_id: "sg1000",
        launchbox: "Sega SG-1000",
    },
    PlatformMapping {
        system_id: "stv",
        launchbox: "Sega ST-V",
    },
    PlatformMapping {
        system_id: "saturn",
        launchbox: "Sega Saturn",
    },
    PlatformMapping {
        system_id: "system16",
        launchbox: "Sega System 16",
    },
    PlatformMapping {
        system_id: "system32",
        launchbox: "Sega System 32",
    },
    PlatformMapping {
        system_id: "triforce",
        launchbox: "Sega Triforce",
    },
    PlatformMapping {
        system_id: "mz2500",
        launchbox: "Sharp MZ-2500",
    },
    PlatformMapping {
        system_id: "x1",
        launchbox: "Sharp X1",
    },
    PlatformMapping {
        system_id: "x68000",
        launchbox: "Sharp X68000",
    },
    PlatformMapping {
        system_id: "zxspectrum",
        launchbox: "Sinclair ZX Spectrum",
    },
    PlatformMapping {
        system_id: "zx81",
        launchbox: "Sinclair ZX-81",
    },
    PlatformMapping {
        system_id: "psp",
        launchbox: "Sony PSP",
    },
    PlatformMapping {
        system_id: "pspminis",
        launchbox: "Sony PSP Minis",
    },
    PlatformMapping {
        system_id: "psx",
        launchbox: "Sony Playstation",
    },
    PlatformMapping {
        system_id: "ps2",
        launchbox: "Sony Playstation 2",
    },
    PlatformMapping {
        system_id: "ps3",
        launchbox: "Sony Playstation 3",
    },
    PlatformMapping {
        system_id: "ps4",
        launchbox: "Sony Playstation 4",
    },
    PlatformMapping {
        system_id: "ps5",
        launchbox: "Sony Playstation 5",
    },
    PlatformMapping {
        system_id: "psvita",
        launchbox: "Sony Playstation Vita",
    },
    PlatformMapping {
        system_id: "pocketstation",
        launchbox: "Sony PocketStation",
    },
    PlatformMapping {
        system_id: "m5",
        launchbox: "Sord M5",
    },
    PlatformMapping {
        system_id: "spectravideo",
        launchbox: "Spectravideo",
    },
    PlatformMapping {
        system_id: "snes",
        launchbox: "Super Nintendo Entertainment System",
    },
    PlatformMapping {
        system_id: "coco",
        launchbox: "TRS-80 Color Computer",
    },
    PlatformMapping {
        system_id: "typex",
        launchbox: "Taito Type X",
    },
    PlatformMapping {
        system_id: "trs80",
        launchbox: "Tandy TRS-80",
    },
    PlatformMapping {
        system_id: "zodiac",
        launchbox: "Tapwave Zodiac",
    },
    PlatformMapping {
        system_id: "ti99",
        launchbox: "Texas Instruments TI 99/4A",
    },
    PlatformMapping {
        system_id: "gamecom",
        launchbox: "Tiger Game.com",
    },
    PlatformMapping {
        system_id: "tutor",
        launchbox: "Tomy Tutor",
    },
    PlatformMapping {
        system_id: "uzebox",
        launchbox: "Uzebox",
    },
    PlatformMapping {
        system_id: "creativision",
        launchbox: "VTech CreatiVision",
    },
    PlatformMapping {
        system_id: "socrates",
        launchbox: "VTech Socrates",
    },
    PlatformMapping {
        system_id: "vsmile",
        launchbox: "VTech V.Smile",
    },
    PlatformMapping {
        system_id: "vector06c",
        launchbox: "Vector-06C",
    },
    PlatformMapping {
        system_id: "wasm4",
        launchbox: "WASM-4",
    },
    PlatformMapping {
        system_id: "supervision",
        launchbox: "Watara Supervision",
    },
    PlatformMapping {
        system_id: "webbrowser",
        launchbox: "Web Browser",
    },
    PlatformMapping {
        system_id: "windows",
        launchbox: "Windows",
    },
    PlatformMapping {
        system_id: "windows3x",
        launchbox: "Windows 3.X",
    },
    PlatformMapping {
        system_id: "actionmax",
        launchbox: "WoW Action Max",
    },
    PlatformMapping {
        system_id: "wonderswan",
        launchbox: "WonderSwan",
    },
    PlatformMapping {
        system_id: "wonderswancolor",
        launchbox: "WonderSwan Color",
    },
    PlatformMapping {
        system_id: "xavixport",
        launchbox: "XaviXPORT",
    },
    PlatformMapping {
        system_id: "zinc",
        launchbox: "ZiNc",
    },
];

/// Legacy aliases kept for library/UI compatibility; none of these ids are
/// canonical LaunchBox platforms.
const PLATFORM_ALIASES: &[PlatformMapping] = &[
    PlatformMapping {
        system_id: "famicom",
        launchbox: "Nintendo Entertainment System",
    },
    PlatformMapping {
        system_id: "sfc",
        launchbox: "Super Nintendo Entertainment System",
    },
    PlatformMapping {
        system_id: "genh",
        launchbox: "Sega Genesis",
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
        system_id: "wolf",
        launchbox: "MS-DOS",
    },
];

/// Resolves a local system id to the LaunchBox platform name, case-insensitively.
pub fn resolve_platform(system_id: &str) -> Option<&'static str> {
    let lowered = system_id.trim().to_ascii_lowercase();
    PLATFORM_MAPPINGS
        .iter()
        .chain(PLATFORM_ALIASES.iter())
        .find(|mapping| mapping.system_id == lowered)
        .map(|mapping| mapping.launchbox)
}

/// Resolves a LaunchBox platform name to its canonical local system id,
/// case-insensitively and ignoring surrounding whitespace.
pub fn system_id_for_launchbox_platform(platform: &str) -> Option<&'static str> {
    let trimmed = platform.trim();
    PLATFORM_MAPPINGS
        .iter()
        .find(|mapping| mapping.launchbox.eq_ignore_ascii_case(trimmed))
        .map(|mapping| mapping.system_id)
}

/// Returns every canonical `(system_id, LaunchBox platform)` pair, deduped by
/// system id and sorted by system id.
pub fn all_canonical_systems() -> Vec<(&'static str, &'static str)> {
    let mut systems: Vec<(&'static str, &'static str)> = Vec::new();
    for mapping in PLATFORM_MAPPINGS {
        if systems
            .iter()
            .any(|(system_id, _)| *system_id == mapping.system_id)
        {
            continue;
        }
        systems.push((mapping.system_id, mapping.launchbox));
    }
    systems.sort_by_key(|(system_id, _)| *system_id);
    systems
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
    #[error("LaunchBox metadata index is corrupt: {0}")]
    IndexCorrupt(String),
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
    /// Serializes index rebuilds across threads.
    index_build_lock: Mutex<()>,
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
            index_build_lock: Mutex::new(()),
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

    fn index_path(&self) -> PathBuf {
        self.archive_dir.join(INDEX_FILE_NAME)
    }

    fn index_tmp_path(&self) -> PathBuf {
        self.archive_dir.join(INDEX_TMP_FILE_NAME)
    }

    /// File metadata of the stored archive, `DatabaseMissing` when absent.
    fn archive_metadata(&self) -> Result<fs::Metadata, LaunchBoxError> {
        let metadata = fs::metadata(self.archive_path()).map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => LaunchBoxError::DatabaseMissing,
            _ => LaunchBoxError::Io(error.to_string()),
        })?;
        if !metadata.is_file() {
            return Err(LaunchBoxError::DatabaseMissing);
        }
        Ok(metadata)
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
            self.ensure_index()?;
            return Ok(self.status());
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
                    self.ensure_index()?;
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
                    self.ensure_index()?;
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
        self.ensure_index()?;
        Ok(self.status())
    }

    /// Deletes the stored archive, validators, index and partial download
    /// files.
    pub fn remove_database(&self) -> Result<(), LaunchBoxError> {
        for path in [
            self.archive_path(),
            self.etag_path(),
            self.part_path(),
            self.index_path(),
            self.index_tmp_path(),
        ] {
            match fs::remove_file(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(LaunchBoxError::Io(error.to_string())),
            }
        }
        Ok(())
    }

    /// Resolves LaunchBox metadata for the given ROMs of one system.
    ///
    /// Lookups run against the persistent SQLite index built from the
    /// archive; the index is built on demand and validated against the
    /// archive stamp on every call.
    pub fn lookup_roms(
        &self,
        system_id: &str,
        roms: &[RomEntry],
    ) -> Result<HashMap<String, LaunchBoxMatch>, LaunchBoxError> {
        let matches = HashMap::new();
        if roms.is_empty() {
            return Ok(matches);
        }

        let platform = resolve_platform(system_id)
            .ok_or_else(|| LaunchBoxError::UnsupportedSystem(system_id.to_string()))?;

        // An unreadable index (truncated or corrupted file) is rebuilt once
        // and the lookup retried before surfacing the failure.
        let mut rebuilds = 0u32;
        loop {
            match self.lookup_roms_with_index(platform, roms) {
                Ok(result) => return Ok(result),
                Err(LaunchBoxError::IndexCorrupt(details)) if rebuilds == 0 => {
                    rebuilds += 1;
                    self.log_warn(
                        "LaunchBox metadata index is unreadable; rebuilding",
                        Some(&details),
                    );
                    self.rebuild_index()?;
                }
                Err(error) => return Err(error),
            }
        }
    }

    fn lookup_roms_with_index(
        &self,
        platform: &str,
        roms: &[RomEntry],
    ) -> Result<HashMap<String, LaunchBoxMatch>, LaunchBoxError> {
        let index_path = self.ensure_index()?;
        let conn = rusqlite::Connection::open_with_flags(
            index_path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .map_err(index_corrupt_error)?;

        let game_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM games WHERE platform = ?1",
                [platform],
                |row| row.get(0),
            )
            .map_err(index_corrupt_error)?;
        if game_count == 0 {
            return Err(LaunchBoxError::InvalidArchive(
                "Metadata.xml contains no games for the platform".to_string(),
            ));
        }

        let mut matches = HashMap::new();
        let mut context = MatchContext::new(&conn)?;
        let mut matched = 0usize;
        for rom in roms {
            let result = context.match_rom(platform, &rom.title)?;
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
            let launchbox_match = match &result {
                Some((exactness, id)) => LaunchBoxMatch {
                    game: Some(load_game(&conn, platform, id)?),
                    exactness: exactness.clone(),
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

    /// Runs a read-only query against the metadata index, rebuilding it once
    /// if an unreadable index is detected, mirroring `lookup_roms`.
    fn with_index_connection<T>(
        &self,
        operation: impl Fn(&rusqlite::Connection) -> Result<T, LaunchBoxError>,
    ) -> Result<T, LaunchBoxError> {
        let mut rebuilds = 0u32;
        loop {
            let index_path = self.ensure_index()?;
            let result = (|| {
                let conn = rusqlite::Connection::open_with_flags(
                    &index_path,
                    rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
                )
                .map_err(index_corrupt_error)?;
                operation(&conn)
            })();
            match result {
                Ok(value) => return Ok(value),
                Err(LaunchBoxError::IndexCorrupt(details)) if rebuilds == 0 => {
                    rebuilds += 1;
                    self.log_warn(
                        "LaunchBox metadata index is unreadable; rebuilding",
                        Some(&details),
                    );
                    self.rebuild_index()?;
                }
                Err(error) => return Err(error),
            }
        }
    }

    /// Lists every distinct LaunchBox platform present in the metadata index.
    pub fn available_platforms(&self) -> Result<Vec<String>, LaunchBoxError> {
        self.with_index_connection(|conn| {
            let mut statement = conn
                .prepare("SELECT DISTINCT platform FROM games ORDER BY platform")
                .map_err(index_corrupt_error)?;
            let rows = statement
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(index_corrupt_error)?;
            let mut platforms = Vec::new();
            for row in rows {
                platforms.push(row.map_err(index_corrupt_error)?);
            }
            Ok(platforms)
        })
    }

    /// Returns the LaunchBox platforms that provide a file-name or title clue
    /// for a ROM, sorted and deduplicated.
    ///
    /// The `files_map` lookup uses the full file name and the ROM title (the
    /// Files.xml keys usually omit extensions, so the title is the primary
    /// key). When neither matches, the `games` and `alternate_names` tables
    /// are searched by exact lowercased name and normalized title.
    pub fn filename_platform_clues(
        &self,
        file_name: &str,
        title: &str,
    ) -> Result<Vec<String>, LaunchBoxError> {
        let file_name_lower = file_name.trim().to_lowercase();
        let title_lower = title.trim().to_lowercase();
        let normalized = normalize_title(title);
        self.with_index_connection(|conn| {
            let mut platforms = query_two_param_platforms(
                conn,
                "SELECT DISTINCT platform FROM files_map
                 WHERE file_name_lower = ?1 OR file_name_lower = ?2",
                [file_name_lower.as_str(), title_lower.as_str()],
            )?;
            if platforms.is_empty() {
                let mut fallback = query_two_param_platforms(
                    conn,
                    "SELECT DISTINCT platform FROM games
                     WHERE (name_lower = ?1 AND trim(name_lower) <> '')
                        OR (normalized_name = ?2 AND normalized_name <> '')",
                    [title_lower.as_str(), normalized.as_str()],
                )?;
                fallback.extend(query_two_param_platforms(
                    conn,
                    "SELECT DISTINCT g.platform FROM alternate_names a
                     JOIN games g ON g.id = a.game_id
                     WHERE (a.name_lower = ?1 AND trim(a.name_lower) <> '')
                        OR (a.normalized_name = ?2 AND a.normalized_name <> '')",
                    [title_lower.as_str(), normalized.as_str()],
                )?);
                platforms = fallback;
            }
            platforms.sort();
            platforms.dedup();
            Ok(platforms)
        })
    }

    /// `ensure_index`: validates the persistent index against the archive
    /// stamp (size + mtime stored in the `meta` table) and rebuilds it when
    /// the archive changed or the index is missing/corrupt.
    fn ensure_index(&self) -> Result<PathBuf, LaunchBoxError> {
        let archive_metadata = self.archive_metadata()?;
        if index_matches_archive(&self.index_path(), &archive_metadata) {
            return Ok(self.index_path());
        }
        self.rebuild_index()
    }

    /// Rebuilds `index.sqlite` from the archive: streams both XML members
    /// into a temporary SQLite file and renames it into place on success.
    fn rebuild_index(&self) -> Result<PathBuf, LaunchBoxError> {
        let archive_metadata = self.archive_metadata()?;
        let (size_bytes, mtime_ms) = archive_stamp(&archive_metadata)?;
        let _build_lock = self
            .index_build_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // Another thread may have finished a rebuild while we waited.
        if index_matches_archive(&self.index_path(), &archive_metadata) {
            return Ok(self.index_path());
        }

        let tmp_path = self.index_tmp_path();
        let started_ms = self.clock.now_epoch_ms();
        let _ = fs::remove_file(&tmp_path);
        let conn = rusqlite::Connection::open(&tmp_path).map_err(|error| {
            LaunchBoxError::Io(format!("could not create the metadata index: {error}"))
        })?;

        let build_result = self.build_index(&conn, size_bytes, mtime_ms);
        match build_result {
            Ok(summary) => {
                drop(conn);
                let synced = fs::File::open(&tmp_path).and_then(|file| file.sync_all());
                if let Err(error) = synced {
                    let _ = fs::remove_file(&tmp_path);
                    return Err(LaunchBoxError::Io(error.to_string()));
                }
                if let Err(error) = fs::rename(&tmp_path, self.index_path()) {
                    let _ = fs::remove_file(&tmp_path);
                    return Err(LaunchBoxError::Io(error.to_string()));
                }
                let elapsed_ms = self.clock.now_epoch_ms().saturating_sub(started_ms);
                self.log_info(
                    &format!("LaunchBox metadata index built ({summary}) in {elapsed_ms} ms"),
                    None,
                );
                Ok(self.index_path())
            }
            Err(error) => {
                drop(conn);
                let _ = fs::remove_file(&tmp_path);
                self.log_warn(
                    "LaunchBox metadata index build failed",
                    Some(&error.to_string()),
                );
                Err(error)
            }
        }
    }

    /// Streams `Metadata.xml` and `Files.xml` into an open SQLite connection
    /// inside one transaction, keeping only the DatabaseID row-id map in
    /// memory.
    fn build_index(
        &self,
        conn: &rusqlite::Connection,
        size_bytes: u64,
        mtime_ms: u64,
    ) -> Result<String, LaunchBoxError> {
        conn.execute_batch("PRAGMA synchronous = OFF; PRAGMA cache_size = -65536;")
            .map_err(index_io_error)?;
        let _: String = conn
            .query_row("PRAGMA journal_mode = OFF", [], |row| row.get(0))
            .map_err(index_io_error)?;
        conn.execute_batch("BEGIN").map_err(index_io_error)?;
        conn.execute_batch(INDEX_SCHEMA_SQL)
            .map_err(index_io_error)?;

        let file = fs::File::open(self.archive_path()).map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => LaunchBoxError::DatabaseMissing,
            _ => LaunchBoxError::Io(error.to_string()),
        })?;
        let mut archive = ZipArchive::new(BufReader::new(file)).map_err(|error| {
            LaunchBoxError::InvalidArchive(format!("could not open Metadata.zip: {error}"))
        })?;

        let mut builder = IndexBuilder::new(conn)?;
        {
            let mut member = archive.by_name(ARCHIVE_FILE_NAME).map_err(|error| {
                LaunchBoxError::InvalidArchive(format!(
                    "member {ARCHIVE_FILE_NAME} is missing: {error}"
                ))
            })?;
            parse_metadata_xml_index(BufReader::new(&mut member), &mut builder)?;
        }
        {
            let mut member = archive.by_name(FILES_FILE_NAME).map_err(|error| {
                LaunchBoxError::InvalidArchive(format!(
                    "member {FILES_FILE_NAME} is missing: {error}"
                ))
            })?;
            parse_files_xml_index(BufReader::new(&mut member), &mut builder)?;
        }
        builder.finish(size_bytes, mtime_ms)?;
        conn.execute_batch("COMMIT").map_err(index_io_error)?;
        Ok(builder.summary())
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

/// Maps each token to a dense id so token sets can be compared without
/// hashing every pair. Duplicate tokens are dropped (set semantics).
fn intern_tokens(interner: &mut HashMap<String, u32>, title: &str) -> Vec<u32> {
    let mut tokens: Vec<u32> = Vec::new();
    for token in title.split_whitespace() {
        let next = interner.len() as u32;
        let id = *interner.entry(token.to_string()).or_insert(next);
        if !tokens.contains(&id) {
            tokens.push(id);
        }
    }
    tokens
}

/// Jaccard index vs containment coefficient of two deduped token sets.
fn token_set_similarity(a: &[u32], b: &[u32]) -> f32 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let intersection = a.iter().filter(|token| b.contains(token)).count();
    if intersection == 0 {
        return 0.0;
    }
    let union = a.len() + b.len() - intersection;
    let jaccard = intersection as f32 / union as f32;
    let containment = intersection as f32 / a.len().min(b.len()) as f32;
    jaccard.max(containment)
}

const FUZZY_MIN_SCORE: f32 = 0.6;

fn database_id_key(id: &str) -> u64 {
    id.trim().parse::<u64>().unwrap_or(u64::MAX)
}

/// Chooses the deterministic winner among equally-ranked candidates.
fn choose_deterministic(ids: Vec<String>) -> Option<String> {
    ids.into_iter()
        .min_by_key(|id| (database_id_key(id), id.clone()))
}

fn dedupe_ids(ids: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    ids.into_iter()
        .filter(|id| seen.insert(id.clone()))
        .collect()
}

fn index_io_error(error: rusqlite::Error) -> LaunchBoxError {
    LaunchBoxError::Io(format!("metadata index operation failed: {error}"))
}

fn index_corrupt_error(error: rusqlite::Error) -> LaunchBoxError {
    LaunchBoxError::IndexCorrupt(error.to_string())
}

fn archive_stamp(metadata: &fs::Metadata) -> Result<(u64, u64), LaunchBoxError> {
    let modified = metadata
        .modified()
        .map_err(|error| LaunchBoxError::Io(error.to_string()))?;
    let mtime_ms = modified
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|error| LaunchBoxError::Io(error.to_string()))?
        .as_millis() as u64;
    Ok((metadata.len(), mtime_ms))
}

struct IndexStamp {
    size_bytes: String,
    mtime_ms: String,
    schema_version: String,
}

fn meta_value(conn: &rusqlite::Connection, key: &str) -> rusqlite::Result<String> {
    conn.query_row("SELECT value FROM meta WHERE key = ?1", [key], |row| {
        row.get(0)
    })
}

fn index_stamp(conn: &rusqlite::Connection) -> rusqlite::Result<IndexStamp> {
    let tables: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table'
         AND name IN ('meta', 'games', 'alternate_names', 'images', 'files_map')",
        [],
        |row| row.get(0),
    )?;
    if tables != 5 {
        return Err(rusqlite::Error::QueryReturnedNoRows);
    }
    Ok(IndexStamp {
        size_bytes: meta_value(conn, "archive_size")?,
        mtime_ms: meta_value(conn, "archive_mtime_ms")?,
        schema_version: meta_value(conn, "schema_version")?,
    })
}

/// True when `path` is an index built from the exact archive described by
/// `archive_metadata`. Any read error (missing tables, corrupt file) counts
/// as a mismatch so the index gets rebuilt.
fn index_matches_archive(path: &Path, archive_metadata: &fs::Metadata) -> bool {
    if !path.is_file() {
        return false;
    }
    let Ok((size_bytes, mtime_ms)) = archive_stamp(archive_metadata) else {
        return false;
    };
    let Ok(conn) =
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
    else {
        return false;
    };
    index_stamp(&conn)
        .map(|stamp| {
            stamp.size_bytes == size_bytes.to_string()
                && stamp.mtime_ms == mtime_ms.to_string()
                && stamp.schema_version == INDEX_SCHEMA_VERSION
        })
        .unwrap_or(false)
}

/// Splits the comma-separated game ids stored in `files_map.game_ids`.
fn split_game_ids(game_ids: &str) -> Vec<String> {
    game_ids
        .split(',')
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_string)
        .collect()
}

fn query_two_param_platforms(
    conn: &rusqlite::Connection,
    sql: &str,
    params: [&str; 2],
) -> Result<Vec<String>, LaunchBoxError> {
    let mut statement = conn.prepare(sql).map_err(index_corrupt_error)?;
    let rows = statement
        .query_map(params, |row| row.get::<_, String>(0))
        .map_err(index_corrupt_error)?;
    let mut platforms = Vec::new();
    for row in rows {
        platforms.push(row.map_err(index_corrupt_error)?);
    }
    Ok(platforms)
}

fn query_database_ids(
    statement: &mut rusqlite::Statement<'_>,
    params: [&str; 2],
) -> Result<Vec<String>, LaunchBoxError> {
    let rows = statement
        .query_map(params, |row| row.get::<_, String>(0))
        .map_err(index_corrupt_error)?;
    let mut ids = Vec::new();
    for row in rows {
        ids.push(row.map_err(index_corrupt_error)?);
    }
    Ok(ids)
}

/// Per-call matching state: prepared statements plus the lazily loaded fuzzy
/// fallback data for the platform.
struct MatchContext<'conn> {
    conn: &'conn rusqlite::Connection,
    file_lookup: rusqlite::Statement<'conn>,
    name_lookup: rusqlite::Statement<'conn>,
    alternate_lookup: rusqlite::Statement<'conn>,
    normalized_lookup: rusqlite::Statement<'conn>,
    alternate_normalized_lookup: rusqlite::Statement<'conn>,
    fuzzy: Option<FuzzyData>,
}

impl<'conn> MatchContext<'conn> {
    fn new(conn: &'conn rusqlite::Connection) -> Result<Self, LaunchBoxError> {
        Ok(Self {
            conn,
            file_lookup: conn
                .prepare(
                    // `game_ids` stays NULL for file entries whose game name
                    // resolved to nothing; NULL must read as "no match".
                    "SELECT game_ids FROM files_map
                     WHERE platform = ?1 AND file_name_lower = ?2 AND game_ids IS NOT NULL",
                )
                .map_err(index_corrupt_error)?,
            name_lookup: conn
                .prepare(
                    "SELECT database_id FROM games
                     WHERE platform = ?1 AND name_lower = ?2 AND trim(name_lower) <> ''",
                )
                .map_err(index_corrupt_error)?,
            alternate_lookup: conn
                .prepare(
                    "SELECT g.database_id FROM alternate_names a
                     JOIN games g ON g.id = a.game_id
                     WHERE g.platform = ?1 AND a.name_lower = ?2 AND trim(a.name_lower) <> ''",
                )
                .map_err(index_corrupt_error)?,
            normalized_lookup: conn
                .prepare(
                    "SELECT database_id FROM games
                     WHERE platform = ?1 AND normalized_name = ?2 AND normalized_name <> ''",
                )
                .map_err(index_corrupt_error)?,
            alternate_normalized_lookup: conn
                .prepare(
                    "SELECT g.database_id FROM alternate_names a
                     JOIN games g ON g.id = a.game_id
                     WHERE g.platform = ?1 AND a.normalized_name = ?2
                       AND a.normalized_name <> ''",
                )
                .map_err(index_corrupt_error)?,
            fuzzy: None,
        })
    }

    /// Selects the best LaunchBox game for a ROM title: exact name, then
    /// normalized comparison, then token similarity. The returned database id
    /// is chosen deterministically by DatabaseID.
    fn match_rom(
        &mut self,
        platform: &str,
        title: &str,
    ) -> Result<Option<(LookupExactness, String)>, LaunchBoxError> {
        let lowered = title.trim().to_lowercase();

        // 1. Exact: Files.xml FileName, game name or alternate name.
        let mut exact_ids = Vec::new();
        let file_ids: Option<String> = self
            .file_lookup
            .query_row([platform, lowered.as_str()], |row| row.get(0))
            .optional()
            .map_err(index_corrupt_error)?;
        if let Some(game_ids) = file_ids {
            exact_ids.extend(split_game_ids(&game_ids));
        }
        exact_ids.extend(query_database_ids(
            &mut self.name_lookup,
            [platform, lowered.as_str()],
        )?);
        exact_ids.extend(query_database_ids(
            &mut self.alternate_lookup,
            [platform, lowered.as_str()],
        )?);
        let exact_ids = dedupe_ids(exact_ids);
        if !exact_ids.is_empty() {
            if exact_ids.len() == 1 {
                return Ok(Some((
                    LookupExactness::Exact,
                    exact_ids.into_iter().next().expect("non-empty"),
                )));
            }
            return Ok(choose_deterministic(exact_ids).map(|id| (LookupExactness::Ambiguous, id)));
        }

        // 2. Normalized comparison.
        let normalized = normalize_title(title);
        if !normalized.is_empty() {
            let mut ids =
                query_database_ids(&mut self.normalized_lookup, [platform, normalized.as_str()])?;
            ids.extend(query_database_ids(
                &mut self.alternate_normalized_lookup,
                [platform, normalized.as_str()],
            )?);
            let ids = dedupe_ids(ids);
            if ids.len() == 1 {
                return Ok(Some((
                    LookupExactness::Normalized,
                    ids.into_iter().next().expect("non-empty"),
                )));
            }
            if !ids.is_empty() {
                return Ok(choose_deterministic(ids).map(|id| (LookupExactness::Ambiguous, id)));
            }
        }

        // 3. Token similarity fallback over all names of the platform.
        if self.fuzzy.is_none() {
            self.fuzzy = Some(load_fuzzy_data(self.conn, platform)?);
        }
        let rom_tokens = {
            let fuzzy = self.fuzzy.as_mut().expect("fuzzy data loaded");
            intern_tokens(&mut fuzzy.token_ids, &normalized)
        };
        let fuzzy = self.fuzzy.as_ref().expect("fuzzy data loaded");
        let mut best: Option<(f32, String)> = None;
        for entry in &fuzzy.entries {
            let mut score = 0.0f32;
            for tokens in &entry.names {
                score = score.max(token_set_similarity(&rom_tokens, tokens));
            }
            if score < FUZZY_MIN_SCORE {
                continue;
            }
            let take = match &best {
                None => true,
                Some((best_score, best_id)) => {
                    score > *best_score
                        || (score == *best_score
                            && (
                                database_id_key(&entry.database_id),
                                entry.database_id.clone(),
                            ) < (database_id_key(best_id), best_id.clone()))
                }
            };
            if take {
                best = Some((score, entry.database_id.clone()));
            }
        }

        Ok(best.map(|(score, id)| (LookupExactness::Fuzzy(score), id)))
    }
}

struct FuzzyData {
    entries: Vec<FuzzyEntry>,
    /// Dense token ids shared by the rom title and the loaded names.
    token_ids: HashMap<String, u32>,
}

struct FuzzyEntry {
    database_id: String,
    /// Deduped token ids of the normalized game name and alternate names.
    names: Vec<Vec<u32>>,
}

/// Loads the normalized game and alternate names of one platform for the
/// token similarity fallback, with token sets interned once.
fn load_fuzzy_data(
    conn: &rusqlite::Connection,
    platform: &str,
) -> Result<FuzzyData, LaunchBoxError> {
    let mut data = FuzzyData {
        entries: Vec::new(),
        token_ids: HashMap::new(),
    };
    let mut row_index_by_id: HashMap<i64, usize> = HashMap::new();
    {
        let mut stmt = conn
            .prepare(
                "SELECT id, database_id, normalized_name FROM games
                 WHERE platform = ?1 AND normalized_name <> ''",
            )
            .map_err(index_corrupt_error)?;
        let rows = stmt
            .query_map([platform], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .map_err(index_corrupt_error)?;
        for row in rows {
            let (row_id, database_id, normalized_name) = row.map_err(index_corrupt_error)?;
            row_index_by_id.insert(row_id, data.entries.len());
            let tokens = intern_tokens(&mut data.token_ids, &normalized_name);
            data.entries.push(FuzzyEntry {
                database_id,
                names: vec![tokens],
            });
        }
    }
    {
        let mut stmt = conn
            .prepare(
                "SELECT a.game_id, a.normalized_name FROM alternate_names a
                 JOIN games g ON g.id = a.game_id
                 WHERE g.platform = ?1 AND a.normalized_name <> ''",
            )
            .map_err(index_corrupt_error)?;
        let rows = stmt
            .query_map([platform], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(index_corrupt_error)?;
        for row in rows {
            let (game_row_id, normalized_name) = row.map_err(index_corrupt_error)?;
            if let Some(entry_index) = row_index_by_id.get(&game_row_id) {
                let tokens = intern_tokens(&mut data.token_ids, &normalized_name);
                data.entries[*entry_index].names.push(tokens);
            }
        }
    }
    Ok(data)
}

/// Loads the full `LaunchBoxGame` for a chosen id, including alternate names
/// and images in archive order.
fn load_game(
    conn: &rusqlite::Connection,
    platform: &str,
    database_id: &str,
) -> Result<LaunchBoxGame, LaunchBoxError> {
    let row = conn
        .query_row(
            "SELECT id, name, platform, overview, release_date, release_year, developer,
                    publisher, genres, max_players, cooperative, community_rating, esrb,
                    wikipedia_url, steam_app_id, video_url
             FROM games WHERE platform = ?1 AND database_id = ?2 ORDER BY id LIMIT 1",
            [platform, database_id],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, Option<String>>(6)?,
                    row.get::<_, Option<String>>(7)?,
                    row.get::<_, Option<String>>(8)?,
                    row.get::<_, Option<String>>(9)?,
                    row.get::<_, i64>(10)? != 0,
                    row.get::<_, Option<f64>>(11)?,
                    row.get::<_, Option<String>>(12)?,
                    row.get::<_, Option<String>>(13)?,
                    row.get::<_, Option<String>>(14)?,
                    row.get::<_, Option<String>>(15)?,
                ))
            },
        )
        .optional()
        .map_err(index_corrupt_error)?;
    let Some((
        row_id,
        name,
        platform_value,
        overview,
        release_date,
        release_year,
        developer,
        publisher,
        genres,
        max_players,
        cooperative,
        community_rating,
        esrb,
        wikipedia_url,
        steam_app_id,
        video_url,
    )) = row
    else {
        return Err(LaunchBoxError::IndexCorrupt(format!(
            "game {database_id} is missing from the index for {platform}"
        )));
    };
    debug_assert_eq!(platform_value, platform);

    let mut alternate_names = Vec::new();
    {
        let mut stmt = conn
            .prepare("SELECT name FROM alternate_names WHERE game_id = ?1 ORDER BY rowid")
            .map_err(index_corrupt_error)?;
        let rows = stmt
            .query_map([row_id], |row| row.get::<_, String>(0))
            .map_err(index_corrupt_error)?;
        for row in rows {
            let name = row.map_err(index_corrupt_error)?;
            if !alternate_names.contains(&name) {
                alternate_names.push(name);
            }
        }
    }

    let mut images = Vec::new();
    {
        let mut stmt = conn
            .prepare(
                "SELECT file_name, image_type, region, crc32
                 FROM images WHERE game_id = ?1 ORDER BY rowid",
            )
            .map_err(index_corrupt_error)?;
        let rows = stmt
            .query_map([row_id], |row| {
                Ok(LaunchBoxImage {
                    file_name: row.get(0)?,
                    image_type: row.get(1)?,
                    region: row.get(2)?,
                    crc32: row.get(3)?,
                })
            })
            .map_err(index_corrupt_error)?;
        for row in rows {
            images.push(row.map_err(index_corrupt_error)?);
        }
    }

    Ok(LaunchBoxGame {
        database_id: database_id.to_string(),
        name,
        platform: platform_value,
        overview,
        release_date,
        release_year,
        developer,
        publisher,
        genres,
        max_players,
        cooperative,
        community_rating,
        esrb,
        wikipedia_url,
        steam_app_id,
        video_url,
        alternate_names,
        images,
    })
}

// ---------------------------------------------------------------------------
// Streaming XML parsing into the SQLite index
// ---------------------------------------------------------------------------

/// Parses `Metadata.xml` streaming into the index, keeping bounded memory:
/// only the DatabaseID -> row id map is retained while every game, alternate
/// name and image row is written to SQLite as it is read.
fn parse_metadata_xml_index<R: BufRead>(
    reader: R,
    builder: &mut IndexBuilder<'_>,
) -> Result<(), LaunchBoxError> {
    // Reader-level trimming is intentionally left off: it would also trim the
    // individual text events the reader splits around entity references,
    // losing the surrounding whitespace. Field values are trimmed on finalize.
    let mut xml = Reader::from_reader(reader);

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
                } else if record.as_ref().is_some_and(|kind| kind.end_tag() == name) {
                    let kind = record.take().expect("record kind checked");
                    builder.finalize_record(kind, &fields)?;
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buffer.clear();
    }

    Ok(())
}

/// Parses `Files.xml` streaming into `files_map`: every FileName ->
/// GameName mapping of every platform, keeping bounded memory.
fn parse_files_xml_index<R: BufRead>(
    reader: R,
    builder: &mut IndexBuilder<'_>,
) -> Result<(), LaunchBoxError> {
    let mut xml = Reader::from_reader(reader);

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
                    builder.insert_file_record(&platform_value, &file_name, &game_name)?;
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buffer.clear();
    }

    Ok(())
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

/// Writes the streamed XML records into the index database.
struct IndexBuilder<'conn> {
    conn: &'conn rusqlite::Connection,
    insert_game: rusqlite::Statement<'conn>,
    insert_alternate: rusqlite::Statement<'conn>,
    insert_image: rusqlite::Statement<'conn>,
    insert_file: rusqlite::Statement<'conn>,
    /// `platform \u{1} database_id` -> games row id (first record wins).
    game_row_ids: HashMap<String, i64>,
    /// database_id -> every games row id, used to attach alternates/images.
    row_ids_by_database_id: HashMap<String, Vec<i64>>,
    game_count: usize,
    alternate_count: usize,
    image_count: usize,
    file_count: usize,
}

impl<'conn> IndexBuilder<'conn> {
    fn new(conn: &'conn rusqlite::Connection) -> Result<Self, LaunchBoxError> {
        Ok(Self {
            insert_game: conn
                .prepare(
                    "INSERT INTO games(database_id, platform, name, name_lower, normalized_name,
                                       overview, release_date, release_year, developer, publisher,
                                       genres, max_players, cooperative, community_rating, esrb,
                                       wikipedia_url, steam_app_id, video_url)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)",
                )
                .map_err(index_io_error)?,
            insert_alternate: conn
                .prepare(
                    "INSERT INTO alternate_names(game_id, name, name_lower, normalized_name)
                     VALUES (?1, ?2, ?3, ?4)",
                )
                .map_err(index_io_error)?,
            insert_image: conn
                .prepare(
                    "INSERT INTO images(game_id, file_name, image_type, region, crc32)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                )
                .map_err(index_io_error)?,
            insert_file: conn
                .prepare(
                    "INSERT INTO files_map(platform, file_name_lower, game_name,
                                           game_name_lower, game_name_normalized)
                     VALUES (?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT(platform, file_name_lower) DO UPDATE SET
                         game_name = excluded.game_name,
                         game_name_lower = excluded.game_name_lower,
                         game_name_normalized = excluded.game_name_normalized",
                )
                .map_err(index_io_error)?,
            conn,
            game_row_ids: HashMap::new(),
            row_ids_by_database_id: HashMap::new(),
            game_count: 0,
            alternate_count: 0,
            image_count: 0,
            file_count: 0,
        })
    }

    fn finalize_record(
        &mut self,
        kind: RecordKind,
        fields: &HashMap<&'static str, String>,
    ) -> Result<(), LaunchBoxError> {
        match kind {
            RecordKind::Game => self.insert_game_record(fields),
            RecordKind::Alternate => self.insert_alternate_record(fields),
            RecordKind::Image => self.insert_image_record(fields),
        }
    }

    fn insert_game_record(
        &mut self,
        fields: &HashMap<&'static str, String>,
    ) -> Result<(), LaunchBoxError> {
        let database_id = field_value(fields, "DatabaseID");
        if database_id.is_empty() {
            return Ok(());
        }
        let platform = field_value(fields, "Platform");
        let name = field_value(fields, "Name");
        let key = format!("{platform}\u{1}{database_id}");
        if self.game_row_ids.contains_key(&key) {
            return Ok(()); // First record wins, matching the previous parser.
        }
        let optional = |field: &str| {
            fields
                .get(field)
                .filter(|value| !value.is_empty())
                .map(|value| value.to_string())
        };
        let cooperative = fields
            .get("Cooperative")
            .map(|value| value.eq_ignore_ascii_case("true"))
            .unwrap_or(false);
        let community_rating = fields
            .get("CommunityRating")
            .and_then(|value| value.parse::<f64>().ok());
        let name_lower = name.to_lowercase();
        let normalized_name = normalize_title(name);
        self.insert_game
            .execute(rusqlite::params![
                database_id,
                platform,
                name,
                name_lower,
                normalized_name,
                optional("Overview"),
                optional("ReleaseDate"),
                optional("ReleaseYear"),
                optional("Developer"),
                optional("Publisher"),
                optional("Genres"),
                optional("MaxPlayers"),
                cooperative as i64,
                community_rating,
                optional("ESRB"),
                optional("WikipediaURL"),
                optional("SteamAppId"),
                optional("VideoURL"),
            ])
            .map_err(index_io_error)?;
        let row_id = self.conn.last_insert_rowid();
        self.game_row_ids.insert(key, row_id);
        self.row_ids_by_database_id
            .entry(database_id.to_string())
            .or_default()
            .push(row_id);
        self.game_count += 1;
        Ok(())
    }

    fn insert_alternate_record(
        &mut self,
        fields: &HashMap<&'static str, String>,
    ) -> Result<(), LaunchBoxError> {
        let database_id = field_value(fields, "DatabaseID");
        let alternate = field_value(fields, "AlternateName");
        if alternate.is_empty() {
            return Ok(());
        }
        let Some(row_ids) = self.row_ids_by_database_id.get(database_id) else {
            return Ok(()); // Unknown DatabaseID, matching the previous parser.
        };
        let name_lower = alternate.to_lowercase();
        let normalized_name = normalize_title(alternate);
        for &row_id in row_ids {
            self.insert_alternate
                .execute(rusqlite::params![
                    row_id,
                    alternate,
                    name_lower,
                    normalized_name
                ])
                .map_err(index_io_error)?;
            self.alternate_count += 1;
        }
        Ok(())
    }

    fn insert_image_record(
        &mut self,
        fields: &HashMap<&'static str, String>,
    ) -> Result<(), LaunchBoxError> {
        let database_id = field_value(fields, "DatabaseID");
        let file_name = field_value(fields, "FileName");
        if file_name.is_empty() {
            return Ok(());
        }
        let Some(row_ids) = self.row_ids_by_database_id.get(database_id) else {
            return Ok(()); // Unknown DatabaseID, matching the previous parser.
        };
        let image_type = field_value(fields, "Type").to_string();
        let region = field_value(fields, "Region").to_string();
        let crc32 = fields
            .get("CRC32")
            .filter(|value| !value.is_empty())
            .map(|value| value.to_string());
        for &row_id in row_ids {
            self.insert_image
                .execute(rusqlite::params![
                    row_id, file_name, image_type, region, crc32
                ])
                .map_err(index_io_error)?;
            self.image_count += 1;
        }
        Ok(())
    }

    fn insert_file_record(
        &mut self,
        platform: &str,
        file_name: &str,
        game_name: &str,
    ) -> Result<(), LaunchBoxError> {
        if file_name.is_empty() || game_name.is_empty() {
            return Ok(());
        }
        let file_name_lower = file_name.to_lowercase();
        let game_name_lower = game_name.to_lowercase();
        let game_name_normalized = normalize_title(game_name);
        self.insert_file
            .execute(rusqlite::params![
                platform,
                file_name_lower,
                game_name,
                game_name_lower,
                game_name_normalized
            ])
            .map_err(index_io_error)?;
        self.file_count += 1;
        Ok(())
    }

    /// Resolves `files_map` game ids against the collected games and stores
    /// the archive stamp for later validation.
    fn finish(&mut self, size_bytes: u64, mtime_ms: u64) -> Result<(), LaunchBoxError> {
        self.conn
            .execute_batch(INDEX_RESOLVE_SQL)
            .map_err(index_io_error)?;
        let size = size_bytes.to_string();
        let mtime = mtime_ms.to_string();
        for (key, value) in [
            ("schema_version", INDEX_SCHEMA_VERSION),
            ("archive_size", size.as_str()),
            ("archive_mtime_ms", mtime.as_str()),
        ] {
            self.conn
                .execute(
                    "INSERT OR REPLACE INTO meta(key, value) VALUES (?1, ?2)",
                    rusqlite::params![key, value],
                )
                .map_err(index_io_error)?;
        }
        Ok(())
    }

    fn summary(&self) -> String {
        format!(
            "{} games, {} alternate names, {} images, {} file mappings",
            self.game_count, self.alternate_count, self.image_count, self.file_count
        )
    }
}

/// Trimmed value of an XML field slot collected during record parsing.
fn field_value<'a>(fields: &'a HashMap<&'static str, String>, name: &str) -> &'a str {
    fields.get(name).map(String::as_str).unwrap_or("")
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
        fn similarity(a: &str, b: &str) -> f32 {
            let mut interner = HashMap::new();
            let tokens_a = intern_tokens(&mut interner, a);
            let tokens_b = intern_tokens(&mut interner, b);
            token_set_similarity(&tokens_a, &tokens_b)
        }
        assert!(similarity("sonic the hedgehog", "sonic the hedgehog 2") >= 0.6);
        assert!(similarity("sonic the hedgehog", "mario kart") < 0.2);
        assert_eq!(similarity("", "something"), 0.0);
    }
}
