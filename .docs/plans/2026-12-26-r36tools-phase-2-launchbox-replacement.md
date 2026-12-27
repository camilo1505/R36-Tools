# R36Tools — Phase 2 amendment: LaunchBox Games Database provider

**Decision:** Replace ScreenScraper with the public **LaunchBox Games Database** as the only metadata provider for Phase 2. No account, API key or application registration is required.

**Supersedes:** ScreenScraper-specific parts of `.docs/plans/2026-12-26-r36tools-phase-2-metadata-and-gamelist.md`. Keep the existing `gamelist.xml` preservation, plan/review/apply, media staging, backup and rollback design, UI review flow, and log system.

## Provider facts (verified 2026-12-26)

- Archive: `https://gamesdb.launchbox-app.com/Metadata.zip` (~107 MiB compressed; ~592 MB uncompressed).
- Zip members: `Metadata.xml` (~531 MB), `Mame.xml`, `Files.xml`, `Platforms.xml`.
- `Metadata.xml` order: `<Game>` records, then `<GameAlternateName>`, then `<GameImage>`. Images are `https://images.launchbox-app.com/<FileName>` (direct GET works, no auth).
- Game fields: `Name`, `ReleaseDate`, `ReleaseYear`, `Overview`, `MaxPlayers`, `Cooperative`, `ReleaseType`, `DatabaseID`, `CommunityRating`, `Genres`, `Developer`, `Publisher`, `Platform`, `ESRB`, `WikipediaURL`, `SteamAppId`, `VideoURL` (YouTube link, not downloadable).
- `Files.xml`: `<File><Platform>..</Platform><FileName>..</FileName><GameName>..</GameName></File>` — maps No-Intro-like filenames to game names.
- `GameAlternateName`: `<AlternateName>`, `<Region>`, `<DatabaseID>`.
- `GameImage`: `<DatabaseID>`, `<FileName>`, `<Type>` (e.g. `Box - Front`, `Clear Logo`, `Screenshot - Gameplay`, `Screenshot - Game Title`, `Fanart - Background`, `Arcade - Marquee`, `Box - 3D`), `<Region>`, `<CRC32>`.

## Scope changes

- Remove ScreenScraper UI, credentials/keyring, HTTP client, cache and related tests/modules.
- Add LaunchBox archive download/update, streaming XML lookup, title matching and image downloads in `crates/r36-core`.
- Keep `gamelist.xml` fill-missing policy, plan review, media staging, backup, hash check, rollback and existing Library UX.
- No videos are downloaded (LaunchBox `VideoURL` is external YouTube metadata, not local media).
- Settings shows LaunchBox database status, path, size/update date, and `Update database` (plus optional `Remove database` with confirmation).

## Platform mapping (initial)

`gba`→Nintendo Game Boy Advance, `gb`→Nintendo Game Boy, `gbc`→Nintendo Game Boy Color, `nes`→Nintendo Entertainment System, `famicom`→Nintendo Entertainment System, `snes`→Super Nintendo Entertainment System, `sfc`→Super Nintendo Entertainment System, `n64`→Nintendo 64, `nds`→Nintendo DS, `psp`→Sony PSP, `psx`→Sony Playstation, `megadrive`→Sega Genesis, `genh`→Sega Genesis, `mastersystem`→Sega Master System, `gamegear`→Sega Game Gear, `gameandwatch`→Nintendo Game & Watch, `atari5200`→Atari 5200, `atari7800`→Atari 7800, `atarilynx`→Atari Lynx, `cps1|cps2|cps3|mame`→Arcade, `dreamcast`→Sega Dreamcast, `neogeo`→SNK Neo Geo AES, `pcengine`→NEC TurboGrafx-16, `ngp`→SNK Neo Geo Pocket, `ngpc`→SNK Neo Geo Pocket Color, `scummvm`→ScummVM, `wolf`→MS-DOS. Unsupported: `alg`, `easyrpg` (show clear per-entry error).

## Task A — Core LaunchBox client + database

Files: new `crates/r36-core/src/http.rs`, `crates/r36-core/src/launchbox.rs`; modify `crates/r36-core/src/lib.rs`, `settings.rs`, `Cargo.toml`; delete `screenscraper.rs`, `credentials.rs`, `scraper_cache.rs`, `tests/screenscraper.rs`; add `tests/launchbox.rs`.

Dependencies: keep `ureq` (rustls) for real HTTP; add `zip = { version = "2", default-features = false, features = ["deflate"] }` and `quick-xml = "0.38"`; remove `url` if unused.

Interfaces:
- `http.rs`: `HttpResponse { status, body: Vec<u8>, retry_after_secs, etag, last_modified, content_type }`, `HttpError { message }`, trait `HttpTransport { fn get(&self, url: &str, headers: &[(&str, &str)]) -> Result<HttpResponse, HttpError> }`, `UreqTransport` (safe generic errors, timeout 30s connect/headers? archive needs longer; implement agent timeout 60s or per-call; follow redirects 5), trait `Clock { fn now_epoch_ms(&self) -> u64; fn sleep_ms(&self, ms: u64) }`, `SystemClock`.
- `settings.rs`: `AppPaths::launchbox_dir() -> PathBuf` = `cache_dir.join("launchbox")`; remove `screenscraper_cache_dir`.
- `launchbox.rs`:
  - `pub const ARCHIVE_URL: &str = "https://gamesdb.launchbox-app.com/Metadata.zip"; pub const IMAGE_BASE_URL: &str = "https://images.launchbox-app.com/";`
  - `pub fn resolve_platform(system_id: &str) -> Option<&'static str>` using mapping above (case-insensitive).
  - `LaunchBoxImage { file_name: String, image_type: String, region: String, crc32: Option<String> }`
  - `LaunchBoxGame { database_id: String, name: String, platform: String, overview: Option<String>, release_date: Option<String>, release_year: Option<String>, developer: Option<String>, publisher: Option<String>, genres: Option<String>, max_players: Option<String>, cooperative: bool, community_rating: Option<f64>, esrb: Option<String>, wikipedia_url: Option<String>, steam_app_id: Option<String>, video_url: Option<String>, alternate_names: Vec<String>, images: Vec<LaunchBoxImage> }`
  - `LaunchBoxStatus { downloaded: bool, database_path: String, size_bytes: u64, updated_at: Option<String> }` (updated_at RFC3339 from fs modified)
  - `#[derive(Debug, thiserror::Error, PartialEq)] pub enum LaunchBoxError` with user-friendly Display: `DatabaseMissing` ("LaunchBox database is not downloaded. Open Settings and update the database."), `Network` ("Could not download the LaunchBox database. Check your network connection and try again."), `InvalidArchive(String)`, `UnsupportedSystem(String)`, `ImageDownload(String)`, `ImageTooLarge`, `Io(String)`.
  - `LookupExactness { Exact, Normalized, Fuzzy(f32), Ambiguous }`; `LaunchBoxMatch { pub game: Option<LaunchBoxGame>, pub exactness: LookupExactness }`.
  - `pub struct LaunchBoxClient { archive_dir: PathBuf, transport: Arc<dyn HttpTransport>, clock: Arc<dyn Clock>, logger: Option<Arc<Logger>> }`:
    - `new(archive_dir, transport, clock) -> Self`, `with_logger`.
    - `status(&self) -> LaunchBoxStatus` (archive path `archive_dir/Metadata.zip`).
    - `ensure_database(&self, force_update: bool) -> Result<LaunchBoxStatus, LaunchBoxError>`: if archive exists and !force_update return status; else GET `ARCHIVE_URL` (send `If-None-Match` if etag file exists when updating); on 304 keep existing; validate response size <= 2 GiB, write `.part` atomic rename, save etag file (optional); validate zip contains `Metadata.xml`, `Files.xml`; on network failure with existing archive return existing status + warn log; without existing -> error; log `launchbox` category bytes/duration/cache; never log secrets (none).
    - `remove_database(&self) -> Result<(), LaunchBoxError>` deletes archive + etag + part if present.
    - `lookup_roms(&self, system_id: &str, roms: &[RomEntry]) -> Result<HashMap<String, LaunchBoxMatch>, LaunchBoxError>`: require archive exists (`DatabaseMissing`); resolve platform (`UnsupportedSystem`); open zip; stream XML via quick-xml `Reader` with buffers (never load 531MB in memory); parse `Files.xml` collecting lowercase FileName→GameName for platform; parse `Metadata.xml` in one pass: collect `<Game>` for target platform into map by DatabaseID, then `<GameAlternateName>` attach where DatabaseID in map, then `<GameImage>` attach where DatabaseID in map (ignore huge unrelated records); match each ROM:
      - candidate sources: Files.xml exact lowercased `rom.title` -> GameName; direct game Name exact; alternate name exact; normalized title (lowercase, strip extension-like regions/versions in parentheses/brackets, replace punctuation/underscores with spaces, collapse whitespace) against normalized game names/alt names/Files GameName; token similarity fallback (Jaccard/containment >= 0.6).
      - `Exact` if Files.xml FileName exact match or exact game/alt name; `Normalized` if unique normalized match; `Ambiguous` if >1 equally good normalized candidates (pick first deterministic by DatabaseID + exactness Ambiguous); `Fuzzy(score)` if best token score; `game=None`+Exactness Fuzzy(0) if none.
      - Never panic on malformed XML; empty/missing members -> InvalidArchive.
      - log category `launchbox` debug per rom match result and total counts; no huge logs.
    - `download_image(&self, url: &str, max_bytes: u64) -> Result<Vec<u8>, LaunchBoxError>`: require URL starts with `IMAGE_BASE_URL`; use transport GET with retries (up to 4 attempts, backoff 250/500/1000ms, 429/5xx/transport retry), rate gap between requests 250ms using Clock, cap body max_bytes (32 MiB), log `launchbox` debug; error `ImageDownload`/`ImageTooLarge`.
- Tests `tests/launchbox.rs`: temp zip fixture with Platforms/Files/Metadata XML (games, alt names, images, multiple platforms, malformed/escaped text), matching exact/normalized/fuzzy/ambiguous/unmatched, typical fixture names (`Advance Wars 2 - Black Hole Rising (USA, Australia)` via Files.xml or normalized), streaming XML entity handling, image selection helpers maybe in metadata tests; `ensure_database` with fake transport (fresh download, reuse existing, force update 304/200, network fail with existing fallback / without error, invalid zip rejected, atomic no part/tmp leftovers), `remove_database`, `status`; `download_image` retry/limit/url validation; platform mapping table; no network in tests.

## Task B — Metadata plan/apply uses LaunchBox

Files: `crates/r36-core/src/metadata.rs`, `tests/metadata.rs`.

- Replace Scraper imports/types with `launchbox::{LaunchBoxClient, LaunchBoxGame, LaunchBoxImage, LookupExactness}`.
- Keep `MetadataPlan`/`MetadataPlanEntry`/`FieldPreview`/`MediaPreview`/`MetadataApplyResult` shapes and fill-missing/staging/backup/rollback semantics unchanged.
- `build_metadata_plan(root, system, rom_ids, client: &LaunchBoxClient, logger: Option<&Logger>) -> Result<MetadataPlan>` (remove creds/refresh; `client.ensure_database(false)`? Tauri ensures status before calling or core returns DatabaseMissing; use `lookup_roms` which checks archive; incomplete/unsupported skipped before lookup).
- Confidence mapping: `Exact`/`Normalized` with `!Ambiguous` -> High; `Ambiguous` -> Medium; `Fuzzy(score)` -> Medium if score >= 0.6, Low if > 0; no game -> Unmatched.
- Field proposal from LaunchBoxGame: `name`=name, `desc`=overview, `developer`, `publisher`, `genre`=genres, `players`=max_players, `releasedate` normalized YYYYMMDDTHHMMSS from `release_date`/`release_year`, `rating` = `(community_rating / 5.0).clamp(0,1)` formatted 0.xx.
- Media mapping (fields → LaunchBox `GameImage.image_type` priorities): `image`: `Box - Front`, `Box - Front - Reconstructed`, `Fanart - Box - Front`; `thumbnail`: `Clear Logo`; `marquee`: `Arcade - Marquee`; `fanart`: `Fanart - Background`; `titleshot`: `Screenshot - Game Title`; no `video`. Region preference case-insensitive with LaunchBox names mapped: `north america|united states`→us, `europe`→eu, `japan`→jp, `world`→wor, prefer us > eu > jp > wor > unregioned > first. URL = IMAGE_BASE_URL + file_name; validate file_name is a safe single component ending in png/jpg/jpeg/webp/gif/bmp (reject slashes/traversal). Ext from file_name lower; target paths same as before (`images/<sanitized>-image.<ext>`, `-thumb`, `-marquee`, `-fanart`, `-titleshot`); existing gamelist/media preserved; media skipped if target exists.
- `apply_metadata_plan` uses `client.download_image(url, MAX_IMAGE_BYTES)` for media jobs; max 32 MiB for images (no video); error message `Could not download media for <title>. No changes were made. <cause>`; rollback/backup/hash recheck unchanged.
- Tests rewrite fixture archive (small Metadata/Files/Platforms zip) plus fake image transport; cover existing metadata tests adapted, matching shape with scanner `gba/...` paths, existing user fields/media preservation, failed download rollback, changed gamelist, incomplete/unsupported, media region/type preferences, rating/release normalization, no video field.

## Task C — Tauri commands/state

Files: `src-tauri/src/{state.rs,commands.rs,lib.rs}`.

- Remove credentials/pending references; `AppState { paths, logger, settings, pending_plans }`.
- New DTO/commands:
  - `get_launchbox_status()` -> `LaunchBoxStatus` (or DTO identical fields) using `LaunchBoxClient::status`; log debug.
  - `update_launchbox_database()` async spawn_blocking `ensure_database(true)`; log info start/result/error; returns status; error string friendly.
  - `remove_launchbox_database()` sync/spawn_blocking remove; log info; returns status.
  - `plan_metadata(root, system_id, rom_ids)` async spawn_blocking scan library + build plan with LaunchBoxClient; if archive missing return `DatabaseMissing` message; plans stored/consumed/expired same; log `launchbox`/`metadata` categories; no credentials.
  - `apply_metadata_plan`, `get_rom_metadata` unchanged signatures/behavior using LaunchBoxClient.
- `lib.rs` remove CredentialManager setup/imports; register new commands.
- Keep `get_settings`, `open_library`, `get_logs`, `log_event` and their tests.
- Tests: DTO serialization, plan id/expiry/prune unchanged; remove ScreenScraper-specific tests (`base_url_override`, credential validation tests); add status/download command helper tests if useful.

## Task D — Frontend Settings/API/types/Library

Files: `src/types.ts`, `src/api.ts`, `src/settings.ts`, `src/main.ts`, `src/library.ts`, `src/styles.css` (clean credential CSS if unused), `index.html` if needed.

- Types: remove ScreenScraper/credential/CredentialStorage types; add `LaunchBoxStatus { downloaded: boolean; database_path: string; size_bytes: number; updated_at: string | null }`. Keep metadata DTOs unchanged.
- API: remove Screenscraper wrappers; add `getLaunchBoxStatus`, `updateLaunchBoxDatabase`, `removeLaunchBoxDatabase`; change `planMetadata(root, systemId, romIds)` (no refresh/credentials).
- Settings view: replace credentials/connection/cache sections with `LaunchBox Games Database` section: eyebrow/description (no account required; public archive ~107 MiB), status chip `Downloaded` / `Not downloaded`, mono path, size + updated date (`formatBytes`, `formatDateTime`), `Update database` button (busy `Updating database…`, disabled while busy; calls update; success/error inline callout complementary live region), `Remove database` button disabled when not downloaded with confirmation dialog (existing modal helper), helper `Metadata and images are downloaded to this computer from the public LaunchBox Games Database archive.` No credentials forms/dialogs. Keep About section. Page header same.
- main.ts remove credential/settings deps; wire new settings deps; rest unchanged.
- library.ts `planMetadata(root, system.system_id, [rom.id])` call; error text for missing database already includes Open Settings; review dialog summary/fields unchanged; labels/source fields work with LaunchBox image types. Update QA copy only where needed.
- `npm run build` strict.

## Task E — Docs/QA/verification

- Update README + `.docs/qa/2026-12-26-phase-2-qa.md` (or new QA guide) for LaunchBox: no credentials; database path `~/.cache/r36tools/launchbox/Metadata.zip`; Update database ~107 MiB; image URLs; limitations (videos not downloaded, title matching, streaming parse time, LaunchBox attribution/licensing note); update checks/evidence.
- Controller verification: cargo tests, npm build, Playwright UI suite updated mocks, real archive smoke matching on fixture ROMs and temp-copy apply using real archive + real images maybe limited to 1-2 images (or fake image transport) ensuring no fixture modification. Record evidence and keep no 107MB archive/screenshots in repo.
