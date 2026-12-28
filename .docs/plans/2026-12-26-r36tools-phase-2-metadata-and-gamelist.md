# R36Tools — Phase 2: ScreenScraper metadata, `gamelist.xml` and media — Implementation Plan

> **SUPERSEDED (2026-12-26):** The metadata provider was changed from ScreenScraper to the public **LaunchBox Games Database**. This plan is kept as a historical record; the ScreenScraper-specific parts (credentials, keyring, cache, connection test, rate limiting) do **not** reflect the current implementation. See the replacement plan: `.docs/plans/2026-12-26-r36tools-phase-2-launchbox-replacement.md`. The `gamelist.xml` preservation, plan/review/apply, media staging, backup and rollback design described here was kept.

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Let the user configure ScreenScraper credentials safely, fetch metadata with local cache/rate limiting/retries, review matches (including doubtful ones), preview a `gamelist.xml` + media plan, and apply it to the selected library while preserving existing user fields, values and media.

**Architecture:** `crates/r36-core` gains three focused layers: ScreenScraper HTTP client/cache/credentials (`screenscraper.rs`, `scraper_cache.rs`, `credentials.rs`), XML document model (`gamelist.rs`) and the plan/apply transaction (`metadata.rs`). `src-tauri` exposes typed commands, stores pending plans in memory with short expiry, and logs every step under categories `screenscraper` / `metadata`. The frontend adds a Settings view (credentials + cache), a metadata review dialog and a Metadata section in the ROM detail pane.

**Tech Stack:** Rust 1.101 / edition 2024, existing `r36-core` (+ `ureq` with rustls, `url`, `roxmltree`), Tauri 2, TypeScript + Vite, vanilla DOM/CSS using existing tokens.

**Spec:** `.docs/specs/2026-12-25-r36tools-design.md` (FR-14, FR-15, FR-16, FR-17, FR-18, §4.4, §4.5, §8) and `.docs/design/2026-12-25-r36tools-design-bible.md` (§5.8 Settings, §6.2 metadata flow, §7 copy/formatting, §8 accessibility).

## Scope and Global Constraints

- Phase 2 may write inside the chosen library **only**: `<system>/gamelist.xml`, `<system>/images/*`, `<system>/videos/*` and `<root>/.r36tools/backups/metadata-*/gamelist.xml`. Nothing else in the library is created, modified, renamed or deleted.
- Every write is previewed in a plan before confirmation. Existing non-empty `gamelist.xml` fields, values, unknown elements/attributes, and existing media files are preserved. Existing media is never overwritten; existing gamelist fields are never overwritten (fill-missing policy). The plan shows `current` and `proposed`/`Keep existing` clearly.
- Every apply is recoverable: backup the previous `gamelist.xml` under `<root>/.r36tools/backups/metadata-<timestamp>-<suffix>/`; downloads are staged in a hidden temp dir inside the system folder and committed only after all downloads succeed; a failure removes temporary/newly moved files and leaves the original gamelist untouched. Atomic writes use temp + rename in the same directory.
- ScreenScraper network work must show rate limiting (default minimum 1000 ms between requests), retries with exponential backoff (`500 ms`, `1000 ms`, `2000 ms`; honor `Retry-After` when present; 4 total attempts = 1 initial + 3 retries), and local cache at `~/.cache/r36tools/screenscraper/` with a 30-day TTL. Network failure/rate limit falls back to cached data (including stale) when available; cache remains usable offline.
- Credentials: username/password plus optional developer credentials (ScreenScraper API requires app developer credentials). Store the JSON secret in the system keyring via `secret-tool` when available; if unavailable, keep it in memory for the session only. Never log, cache, return to the frontend, or prefill passwords. Never include query strings with credentials in logs/errors. Developer credentials fall back to environment variables `R36TOOLS_SCREENSCRAPER_DEVID` / `R36TOOLS_SCREENSCRAPER_DEVPASSWORD`.
- UI language is English, no emoji, tokens only from existing token definitions, no raw hex in new component styles, semantic HTML/ARIA, focus trap/restore and `Esc` close for dialogs, reduced-motion respected. Never show a password value or a "show password" toggle. `type="password" autocomplete="off"` on password fields, `autocomplete="username"` on username.
- Logs are structured JSONL with existing logger. Categories: `screenscraper` for credentials/cache/HTTP/match queries; `metadata` for plan/apply/gamelist/media; `ui` for user actions. Never log secrets. Log start/result/error of every command and retry/cache/rate-limit/media event.
- Target host Linux. Window remains `1280 × 800` default / `960 × 640` minimum. No mobile, no SD-card detection, no OS-profile detection, no queue/history/trash, no DAT/CHD work in this phase.
- Dev fixture: `/home/camilo1505/roms-r36h-dev` (disposable; 30 systems, 12,546 ROMs, 10,414,376,787 bytes). Tests use their own temp fixtures and fake transports/clocks; no test may depend on real ScreenScraper credentials or the dev fixture unless it skips cleanly when absent.
- Existing Phase 1 read-only scanner behavior and UI flows must continue to work. `gamelist.xml`, `images/`, `videos/`, `.r36tools/` are already excluded from scanning (hidden dirs and media/config dirs).

---

## File Map

- `crates/r36-core/Cargo.toml` — add `ureq`, `url`, `roxmltree`.
- `crates/r36-core/src/lib.rs` — export `screenscraper`, `scraper_cache`, `credentials`, `gamelist`, `metadata`.
- `crates/r36-core/src/settings.rs` — `AppPaths` gains `cache_dir` (`~/.cache/r36tools`) and `screenscraper_cache_dir()`.
- `crates/r36-core/src/screenscraper.rs` — types, system ID mapping, JSON parsing, HTTP transport, rate limiter, retries, connection test, media download helper.
- `crates/r36-core/src/scraper_cache.rs` — cache entries, lookup/save/info/clear.
- `crates/r36-core/src/credentials.rs` — credential model, secret store abstraction, `secret-tool` store, session fallback, status.
- `crates/r36-core/src/gamelist.rs` — parse/preserve/update/serialize/atomic write `gamelist.xml`.
- `crates/r36-core/src/metadata.rs` — confidence, plan building, preview diffs, apply transaction, backup/staging/rollback, metadata read helper.
- `crates/r36-core/tests/screenscraper.rs` — client/cache/credentials tests.
- `crates/r36-core/tests/metadata.rs` — gamelist + plan/apply tests.
- `src-tauri/src/state.rs` — add credential manager and pending plan map.
- `src-tauri/src/commands.rs` — new Phase 2 commands + logging + command helper tests.
- `src-tauri/src/lib.rs` — construct Phase 2 state, register commands.
- `src/types.ts` — mirrored DTO types.
- `src/api.ts` — typed command wrappers.
- `src/modal.ts` — accessible modal/confirm helper (focus trap, `Esc`, restore focus).
- `src/settings.ts` — Settings view, ScreenScraper credentials dialog, cache clear confirmation, connection test.
- `src/metadata.ts` — metadata review/plan dialog, plan/apply calls, metadata formatting helpers.
- `src/library.ts` — Metadata section in detail pane, Fetch metadata action, plan/apply integration, Open Settings action.
- `src/main.ts` — view switching Library/Settings via rail, settings init, wiring deps.
- `index.html` — settings root, enable Settings rail pad, small additions (toast region if needed, icons).
- `src/styles.css` — Phase 2 styles using tokens only.
- `README.md` — Phase 2 usage, paths, credentials, metadata flow.
- `.docs/qa/2026-12-26-phase-2-qa.md` — QR guide + recorded verification evidence.

---

### Task 1: Core ScreenScraper client, cache and credentials

**Files:**
- Modify: `crates/r36-core/Cargo.toml`
- Modify: `crates/r36-core/src/lib.rs`
- Modify: `crates/r36-core/src/settings.rs`
- Create: `crates/r36-core/src/screenscraper.rs`
- Create: `crates/r36-core/src/scraper_cache.rs`
- Create: `crates/r36-core/src/credentials.rs`
- Create: `crates/r36-core/tests/screenscraper.rs`

**Dependencies:** `ureq = { version = "2", default-features = false, features = ["tls"] }`, `url = "2"`.

**Interfaces:**
- `settings.rs`:
  - `AppPaths { config_dir: PathBuf, data_dir: PathBuf, cache_dir: PathBuf }`; `discover()` sets `cache_dir = dirs::cache_dir().unwrap_or_else(|| PathBuf::from(".cache")).join("r36tools")`; `from_dirs(config, data)` sets `cache_dir = data.join("cache")` (keeps existing tests); add `from_dirs_with_cache(config, data, cache)`; `screenscraper_cache_dir(&self) -> PathBuf` returns `self.cache_dir.join("screenscraper")`.
- `scraper_cache.rs`:
  - `#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] pub struct ScraperCacheEntry { pub fetched_at_unix_ms: u64, pub system_id: String, pub scraper_system_id: u32, pub rom_filename: String, pub rom_size: u64, pub game: Option<ScraperGame> }`
  - `#[derive(Debug, Clone, Copy, PartialEq, Eq)] pub enum LookupSource { Cache, Network, StaleCache }`
  - `#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] pub struct CacheInfo { pub dir: String, pub entries: usize, pub size_bytes: u64 }`
  - `pub struct ScraperCache { dir: PathBuf }` with `new`, `read(&self, key: &str) -> Option<ScraperCacheEntry>` (malformed files ignored), `write(&self, key: &str, entry: &ScraperCacheEntry) -> Result<()>` (atomic temp+rename, sanitized key hex only), `info(&self) -> CacheInfo`, `clear(&self) -> Result<(usize, u64)>` (only files inside its dir; returns removed entries, freed bytes), `pub fn cache_key(system_id: &str, scraper_system_id: u32, rom_filename: &str, rom_size: u64) -> String` (stable FNV-1a 64-bit hex of `system_id|scraper_system_id|rom_filename|rom_size`).
- `screenscraper.rs`:
  - `#[derive(Debug, Clone)] pub struct ScraperCredentials { pub username: String, pub password: String, pub dev_id: Option<String>, pub dev_password: Option<String> }` (never implement Debug that prints passwords — implement manual `Debug` printing `username` and `<redacted>` for secrets; or do not derive Debug).
  - `#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] pub struct ScraperMedia { pub media_type: String, pub url: String, pub region: Option<String>, pub format: Option<String> }`
  - `#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] pub struct ScraperGame { pub id: String, pub rom_id: Option<String>, pub title: String, pub description: Option<String>, pub developer: Option<String>, pub publisher: Option<String>, pub genre: Option<String>, pub players: Option<String>, pub release_date: Option<String>, pub rating: Option<f64>, pub region: Option<String>, pub media: Vec<ScraperMedia> }`
  - `#[derive(Debug, Clone, PartialEq, Eq)] pub struct HttpResponse { pub status: u16, pub body: Vec<u8>, pub retry_after_secs: Option<u64>, pub content_type: Option<String> }`
  - `#[derive(Debug, Clone, PartialEq, Eq)] pub struct HttpError { pub message: String }` (`message` must never contain credential query strings — real transport maps errors to generic messages).
  - `pub trait HttpTransport: Send + Sync { fn get(&self, url: &str) -> std::result::Result<HttpResponse, HttpError>; }`
  - `pub struct UreqTransport` implementing it with timeout 30 s, max redirects/agent builder; strips/normalizes errors to safe messages; no logging. `pub fn new_ureq_transport() -> UreqTransport`.
  - `pub trait Clock: Send + Sync { fn now_epoch_ms(&self) -> u64; fn sleep_ms(&self, ms: u64); }`; `pub struct SystemClock` (real sleep and epoch ms).
  - `#[derive(Debug, Error, PartialEq, Eq)] pub enum ScrapeError { #[error("ScreenScraper credentials are not configured.")] NotConfigured, #[error("ScreenScraper rejected the credentials. Check the username, password and developer credentials in Settings.")] Auth, #[error("ScreenScraper is rate limiting requests. Try again later.")] RateLimited, #[error("Could not reach ScreenScraper. Check your network connection.")] Network, #[error("ScreenScraper returned an invalid response: {0}")] InvalidResponse(String), #[error("System is not supported by ScreenScraper: {0}")] UnsupportedSystem(String), #[error("ScreenScraper server error (HTTP {0}).")] Server(u16) }`
  - `pub fn resolve_system_id(system_id: &str) -> Option<u32>` mapping (case-insensitive): `megadrive|genesis|genh`→1, `mastersystem`→2, `nes|famicom`→3, `snes|sfc`→4, `cps1`→6, `cps2`→7, `cps3`→8, `gb`→9, `gbc`→10, `gba`→12, `n64`→14, `nds`→15, `gamegear`→21, `dreamcast`→23, `ngp`→25, `atari5200`→40, `atari7800`→41, `gameandwatch`→52, `psx`→57, `psp`→61, `atarilynx`→28, `pcengine`→31, `ngpc`→82, `scummvm`→123, `mame`→230, `easyrpg`→231, `neogeo`→142, `wolf`→135. `alg` intentionally unmapped (`None`).
  - `pub struct ScreenScraperClient { ... }`:
    - `pub fn new(cache_dir: PathBuf, transport: Arc<dyn HttpTransport>, clock: Arc<dyn Clock>) -> Self` with defaults: base URL `https://api.screenscraper.fr/api2`, `min_interval_ms = 1000`, `max_attempts = 4`, `retry_base_ms = 500`, `cache_ttl_ms = 30 * 24 * 60 * 60 * 1000`.
    - Builder setters for tests: `with_base_url`, `with_min_interval_ms`, `with_retry_base_ms`, `with_max_attempts`, `with_cache_ttl_ms`, `with_logger(Arc<Logger>)`.
    - `pub fn lookup(&self, creds, system_id: &str, rom_filename: &str, rom_size: u64, refresh: bool) -> std::result::Result<LookupResult, ScrapeError>` where `LookupResult { pub game: Option<ScraperGame>, pub source: LookupSource, pub warnings: Vec<String> }`. Resolves system id; checks credentials (including dev creds + env fallback via helper); uses cache unless `refresh`; on network request success parses JSON, writes cache; on retryable failures falls back to cached entry (even expired) with `source: StaleCache` and warning `Using cached ScreenScraper data after a network error`; else returns error. Cache hit logs debug, miss logs debug, retries/rate waits log warn/debug; never log URL with query string.
    - `pub fn test_connection(&self, creds) -> std::result::Result<String, ScrapeError>` calls `ssuserInfos.php`, retries/rate limits like lookup, validates JSON; returns friendly `"Connected to ScreenScraper as <pseudo>"` (fallback `"ScreenScraper connection successful"`). Missing dev credentials → `ScrapeError::NotConfigured` or `Auth` with clear message (validate before request: if username/password empty or dev creds missing => `NotConfigured` with message? Keep `NotConfigured` display for missing all; add `#[error("ScreenScraper developer credentials are not configured. Enter them in Settings or set R36TOOLS_SCREENSCRAPER_DEVID and R36TOOLS_SCREENSCRAPER_DEVPASSWORD.")] DeveloperCredentialsMissing`).
    - `pub fn download(&self, url: &str, max_bytes: u64) -> std::result::Result<Vec<u8>, ScrapeError>` uses same rate limiter/retries, validates `http`/`https` scheme, rejects body larger than `max_bytes` (default callers pass 200 MiB for video / 20 MiB for images), returns bytes or `Network`/`InvalidResponse`.
  - Query params for `jeuInfos.php`: `devid`, `devpassword`, `softname=R36Tools`, `output=json`, `ssid`, `sspassword`, `systemeid`, `romnom` (primary filename), `romtaille` (size bytes). Use `url::Url` `query_pairs_mut`; no credentials in logs/errors.
  - Parsing: ScreenScraper JSON has `response.jeu`; handle `response.error` / non-2xx; parse title from `names` preferring region `us` then `eu` then `jp` then `wor` then first; description from `synopsis` preferring langue `en` then `fr` then first; developer/publisher from `developpeur`/`editeur` (or `developer`/`publisher`) text; genre from `genres`/`genre` first English name; players from `joueurs`/`players` text; release date from `dates` preferring region `us`/`eu`/`wor` first or `releasedate`; rating from `note`/`rating` (string/number; if > 1 divide by 100? accept `0..1` as-is, `0..20` as percent/20? simplest: if `> 1.0` use `/100.0` when <=100, clamp 0..=1); media from `medias` array entries `{type,url,region,format}`; normalize `release_date` to EmulationStation `YYYYMMDDTHHMMSS` in metadata layer. Empty/missing jeu -> `Ok(None)` if body indicates not found; auth/429/5xx mapped as above.
  - Retry/rate rules: before each HTTP attempt (including retries/test/download), enforce min interval using `Clock` (state `Mutex<Option<u64>>` last request epoch ms; sleep delta if needed). Attempts `1..=max_attempts`: transport error or status 429 or 5xx → retry unless last attempt; delay = `retry_base_ms * 2^(attempt-1)` or `retry_after_secs*1000` if larger; on 401/403 → `Auth` immediately (no retry); other 4xx → `InvalidResponse`/Ok(None for 404); success parse. Expose constant defaults if useful for tests.
- `credentials.rs`:
  - `#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "snake_case")] pub enum CredentialStorage { None, Keyring, Session }`
  - `#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] pub struct CredentialStatus { pub configured: bool, pub storage: CredentialStorage, pub username: Option<String>, pub developer_credentials_configured: bool }`
  - `pub trait SecretStore: Send + Sync { fn get(&self) -> std::result::Result<Option<String>, String>; fn set(&self, value: &str) -> std::result::Result<(), String>; fn delete(&self) -> std::result::Result<(), String>; }`
  - `pub struct SecretToolStore` using `secret-tool lookup/clear/store --label "R36Tools ScreenScraper" service com.r36tools.app account screenscraper` (write secret JSON to stdin for store; set process timeout not required; map missing binary/nonzero to Err). Never log secret; stderr truncated/safe.
  - `pub struct CredentialManager` with `new(store: Box<dyn SecretStore>)`, `save(&self, creds: &ScraperCredentials) -> CredentialSaveOutcome { pub status: CredentialStatus, pub persisted: bool, pub warning: Option<String> }`, `load(&self) -> Option<ScraperCredentials>` (loads once from session or keyring, caches in memory; corrupt keyring payload ignored with warning? return None; expose `last_warning()` or include in outcome), `clear(&self)`, `status(&self) -> CredentialStatus`. Session fallback: if `set` fails, keep in memory with `Session`; `status` never includes password. `resolve(&self) -> Option<ScraperCredentials>` fills missing `dev_id`/`dev_password` from env vars if both present; `developer_credentials_configured` checks stored or env pair. On save validate username/password non-empty? manager can accept, Tauri validates; manager trims username; dev pair must be both present or both absent (error string).
  - Add `#[cfg(test)]` unit tests using `MemoryStore` (success) and `FailingStore` (session fallback) plus serialization/Debug redaction (Debug never prints password). `SecretToolStore` not invoked in tests.

**Tests in `crates/r36-core/tests/screenscraper.rs`:**
- Fake transport with queued responses and request URL capture; fake clock recording sleeps and now. Test:
  1. `lookup` parses a realistic `jeuInfos` JSON (title/region preference, description, developer, publisher, genre, players, release date, rating, media) and sends expected query params (`systemeid`, `romnom`, `romtaille`, `ssid`, `sspassword`, `devid`, `devpassword`, `softname`, `output`); credentials never appear in captured logs (use temp Logger).
  2. Rate limit: two successful lookups with `min_interval_ms = 1000` record exactly one sleep of 1000 ms (or remaining delta) via fake clock; with 0 no sleeps.
  3. Retry: 429 with `Retry-After: 2` then success => 2 requests, sleep includes 2000 ms; 500, 500, 200 => 3 attempts and exponential sleeps 500, 1000; exhausted 500 (`max_attempts=4`) returns `Server`; 403 returns `Auth` after exactly 1 attempt (no retry); transport error returns `Network` after max attempts; missing dev creds returns `DeveloperCredentialsMissing`.
  4. Cache: first lookup network writes cache file; second lookup with refresh=false returns `source: Cache` and does not call transport again; `refresh=true` calls network and updates cache; expired entry refetches; network error with expired cache returns `StaleCache` + warning; network error without cache returns error; `cache.info()`/`clear()` counts/removes files and `cache_key` is deterministic.
  5. `test_connection`: sends `ssuserInfos.php` with creds, parses `ssuser.pseudo`; auth failure maps to `Auth`.
  6. `download`: returns bytes, rejects non-http(s) URL, enforces max_bytes, retries 500.
  7. `resolve_system_id` known/alias/case-insensitive/unknown cases; JSON parse no-match and malformed.
  8. `CredentialManager`: save/load/status with MemoryStore → `Keyring`, `persisted=true`, password not exposed in status; failing store → `Session`, `persisted=false`, load works in same manager; clear removes both; env fallback dev creds with `std::env::set_var` guarded in one test (or test helper function taking env map to avoid process-global races — prefer internal `fn resolve_developer_credentials(creds, env_lookup)` unit test in module; integration test can skip env mutation).
  9. `AppPaths` cache_dir tests in `settings.rs` module.

**Steps:**
- [ ] Add dependencies and Settings cache path; write failing tests; implement modules; `cargo test -p r36-core screenscraper` and `cargo test -p r36-core settings` pass; `cargo test -p r36-core` passes.
- [ ] Commit: `feat(core): add ScreenScraper client, cache and credential manager`

---

### Task 2: Core `gamelist.xml` document and metadata plan/apply transaction

**Files:**
- Modify: `crates/r36-core/Cargo.toml` (add `roxmltree = "0.20"`)
- Modify: `crates/r36-core/src/lib.rs`
- Create: `crates/r36-core/src/gamelist.rs`
- Create: `crates/r36-core/src/metadata.rs`
- Create: `crates/r36-core/tests/metadata.rs`

**Interfaces — `gamelist.rs`:**
- `#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)] pub struct MetadataFields { pub name: Option<String>, pub desc: Option<String>, pub developer: Option<String>, pub publisher: Option<String>, pub genre: Option<String>, pub players: Option<String>, pub releasedate: Option<String>, pub rating: Option<String>, pub image: Option<String>, pub thumbnail: Option<String>, pub marquee: Option<String>, pub video: Option<String>, pub fanart: Option<String>, pub titleshot: Option<String> }`
  - `pub fn known_fields() -> &'static [&'static str]` in canonical order `name, desc, developer, publisher, genre, players, releasedate, rating, image, thumbnail, marquee, video, fanart, titleshot`; methods `get(&self, field: &str) -> Option<&str>`, `set(&mut self, field: &str, value: String)`, `iter(&self) -> impl Iterator<Item=(&'static str, &str)>` (non-empty only).
- `pub fn normalize_game_path(path: &str) -> String`: convert `\` to `/`, strip leading `./`, collapse duplicate `/`, resolve `.`/`..` without escaping, trim; used to match existing `<path>` values against `./relative/path`.
- `#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "snake_case")] pub enum FieldChangeAction { Add, KeepExisting, Unchanged }`
- `#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] pub struct FieldChange { pub field: String, pub current: Option<String>, pub proposed: Option<String>, pub action: FieldChangeAction }`
- `#[derive(Debug, Clone)] pub struct GameList { ... }`:
  - `pub fn load(path: &Path) -> Result<Self>` (missing file → empty `<gameList>`, `exists=false`; invalid XML/root not `<gameList>` → `CoreError::InvalidData` with clear message; parse with `roxmltree`, disallow DTD/processing instructions? reject DTD or ignore safely; preserve arbitrary leaf/unknown child elements, attributes, text, order, and other root children such as `<folder>`).
  - `pub fn from_str(xml: &str) -> Result<Self>` (exists=true).
  - `pub fn exists(&self) -> bool`, `pub fn original_hash(&self) -> String` (FNV-1a 64 hex of original bytes; `"missing"` when file was missing), `pub fn game_count(&self) -> usize`.
  - `pub fn get_game_fields(&self, game_path: &str) -> Option<MetadataFields>` (matches normalized `<path>` of `<game>` elements; returns values of known fields).
  - `pub fn preview_upsert(&self, game_path: &str, proposed: &MetadataFields) -> Vec<FieldChange>` (non-mutating; for each known field in canonical order with proposed Some non-empty: if existing non-empty -> `KeepExisting` with current+proposed; if existing empty/missing -> `Add` with proposed; if proposed empty -> omitted).
  - `pub fn upsert_game(&mut self, game_path: &str, proposed: &MetadataFields) -> Vec<FieldChange>`: find existing `<game>` by normalized `<path>`; create new `<game>` with `<path>` first if absent; fill only missing/empty known fields from `proposed`; never overwrite non-empty existing fields/elements, never remove unknown elements/attributes; if path element missing in an existing game matched? match requires path; if `<game>` has no `<path>` treat unmatched (append new entry, preserve existing). Returns changes actually applied (`Add` for added fields, `KeepExisting` for existing non-empty values where proposed non-empty; include preserved info).
  - `pub fn serialize(&self) -> String`: XML declaration `<?xml version="1.0"?>\n<gameList>` with preserved root attrs/children, 2-space pretty indentation, escape text/attributes (`& < > " '`), self-closing/paired tags consistent (e.g. `<tag>value</tag>`; empty `<tag />` or `<tag></tag>` valid). Serialize → parse is idempotent (second serialize equals first).
  - `pub fn save_atomic(&self, path: &Path) -> Result<()>`: create parent, write hidden temp file `.gamelist.xml.tmp` in same dir, rename over target, cleanup temp on error. Preserve file mode? not required but keep existing permissions if target exists via `fs::set_permissions` maybe optional.
- XML parsing must decode entities (roxmltree does) and writer must re-escape; preserve user values exactly after roundtrip.

**Interfaces — `metadata.rs`:**
- `#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "snake_case")] pub enum MatchConfidence { High, Medium, Low, Unmatched }`
  - `pub fn confidence_label(&self) -> &'static str` => `High confidence` / `Medium confidence` / `Low confidence` / `No match`.
  - `pub fn is_doubtful(&self) -> bool` => `Medium | Low`; `High` not doubtful, `Unmatched` not selectable.
- `#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "snake_case")] pub enum PreviewAction { Add, KeepExisting, SkipExisting }`
- `#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] pub struct FieldPreview { pub field: String, pub current: Option<String>, pub proposed: Option<String>, pub action: PreviewAction }`
- `#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] pub struct MediaPreview { pub field: String, pub source_type: String, pub url: String, pub target_relative_path: String, pub action: PreviewAction }` (target relative to system dir, e.g. `images/game-image.png`; gamelist value uses `./` prefix).
- `#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] pub struct MetadataPlanEntry { pub rom_id: String, pub system_id: String, pub primary_path: String, pub title: String, pub candidate_title: Option<String>, pub candidate_id: Option<String>, pub confidence: MatchConfidence, pub doubtful: bool, pub selected_by_default: bool, pub fields: Vec<FieldPreview>, pub media: Vec<MediaPreview>, pub warnings: Vec<String>, pub error: Option<String> }`
- `#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)] pub struct MetadataPlanSummary { pub total: usize, pub matched: usize, pub doubtful: usize, pub unmatched: usize, pub errors: usize, pub fields_to_add: usize, pub fields_preserved: usize, pub media_to_download: usize, pub media_skipped_existing: usize, pub gamelist_action: String }` (`Create` if no existing gamelist, `Update` if changes, `Unchanged` otherwise; compute after entries).
- `#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] pub struct MetadataPlan { pub id: String, pub root: String, pub system_id: String, pub system_name: String, pub gamelist_path: String, pub gamelist_exists: bool, pub gamelist_hash: String, pub entries: Vec<MetadataPlanEntry>, pub summary: MetadataPlanSummary, pub created_at: String, pub expires_at: String, pub warnings: Vec<String> }` (id assigned by Tauri; core sets `""`, expires_at set by Tauri or core 15 min from created; keep core sets created_at RFC3339 and expires_at 15 min later).
- `#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)] pub struct MetadataApplyResult { pub applied_rom_ids: Vec<String>, pub gamelist_path: String, pub gamelist_created: bool, pub fields_added: usize, pub fields_preserved: usize, pub media_downloaded: Vec<String>, pub media_skipped: Vec<String>, pub backup_path: Option<String>, pub warnings: Vec<String> }`
- Constants: `pub const MAX_IMAGE_BYTES: u64 = 20 * 1024 * 1024; pub const MAX_VIDEO_BYTES: u64 = 200 * 1024 * 1024;`
- Media mapping: ordered mapping `(gamelist_field, candidate media types priority, subdir, basename suffix, max_bytes)`:
  - `image`: `["box-2D", "mixrbv1", "ss"]`, `images`, `-image`, image limit
  - `thumbnail`: `["wheel", "marquee"]`, `images`, `-thumb`, image limit
  - `marquee`: `["marquee", "wheel"]`, `images`, `-marquee`, image limit
  - `video`: `["video", "video-normalized"]`, `videos`, `-video`, video limit
  - `fanart`: `["fanart", "ss"]`, `images`, `-fanart`, image limit
  - `titleshot`: `["sstitle"]`, `images`, `-titleshot`, image limit
  - Region selection per media type: prefer `us`, `eu`, `jp`, `wor`, then unregioned, then first (case-insensitive). Media extension from URL path extension if alphanumeric 2–5 chars (lowercase), else from media `format` if valid, else `png` for images / `mp4` for video. Basename: sanitize ROM title/stem to `[A-Za-z0-9._-]`, trim leading dots, collapse repeats, fallback `"rom"`, append suffix + `.ext`.
- Metadata field proposal from game: `name` = title; `desc` = description; `developer`, `publisher`, `genre`, `players`; `releasedate` normalized to `YYYYMMDDTHHMMSS` (parse `YYYY-MM-DDTHH:MM:SS`, `YYYY-MM-DD`, `YYYYMMDDTHHMMSS`, `YYYYMMDD`; fallback original trimmed); `rating` formatted `0.xx` (2 decimals from 0..=1, clamp/format `format!("{:.2}", rating)`); media fields set only for media resolved with target not already existing (if target file exists → `MediaPreview { action: SkipExisting }`, warning `Media file already exists and was not overwritten: <relative>`, field not proposed unless existing field already exists in gamelist, in which case field action KeepExisting and no media download).
- `pub fn confidence_for(title: &str, candidate_title: &str) -> MatchConfidence`: normalize lowercase alphanumeric tokens; exact or candidate/rom `starts_with`/contains with normalized equality → High; token overlap (Jaccard or containment intersection / min set size ≥ 0.6 or one contains other) → Medium; else Low. Deterministic tests cover exact, punctuation/case differences, partial, unrelated.
- `pub fn build_metadata_plan(root: &Path, system: &SystemInventory, rom_ids: &[String], client: &ScreenScraperClient, creds: &ScraperCredentials, refresh: bool, logger: Option<&Logger>) -> Result<MetadataPlan, CoreError>`:
  - Validate root exists/dir, system dir exists under root and is not symlink escaping; `system.system_id` sanitized (no `/`, `\`, `..`); rom_ids non-empty and all exist in `system.roms` (otherwise `CoreError::InvalidData("ROM not found: <id>")`); dedupe preserve order.
  - Load `root/<system>/gamelist.xml` via `GameList::load`; invalid XML returns `CoreError::InvalidData` (do not write).
  - For each ROM: if `rom.incomplete` → entry with error `"Incomplete multi-file ROM cannot be updated. Restore missing files first."`, confidence Unmatched, selected false, no query; if `resolve_system_id(&rom.system_id)` None → error `"System is not supported by ScreenScraper: <id>"`, no query; else call `client.lookup(creds, &rom.system_id, primary_filename, primary_file_size, refresh)`. On `ScrapeError`: entry error = friendly error string, confidence Unmatched, warnings; on Ok with None: Unmatched + warning `"No ScreenScraper match found"`; on Some(game): compute confidence, selected_by_default = confidence == High, build proposed gamelist fields + media; preview against existing gamelist (using `get_game_fields` + target existence checks); for existing non-empty field → FieldPreview action KeepExisting; existing media field KeepExisting no download; missing media target file exists → MediaPreview SkipExisting + warning; missing field+target → Add + media Download; candidate fields empty omitted. `doubtful = confidence.is_doubtful()`.
  - Log per ROM debug/info with rom title/confidence/error/source (no secrets); log plan completion counts.
  - Plan must be read-only: snapshot test ensures no files created/modified in root.
- `pub fn apply_metadata_plan(plan: &MetadataPlan, selected_rom_ids: &[String], client: &ScreenScraperClient, logger: Option<&Logger>) -> Result<MetadataApplyResult, CoreError>`:
  - Validate selected ids non-empty and subset of plan entries; reject entries with `error.is_some()` or `confidence == Unmatched` (`CoreError::InvalidData("Selected entry cannot be applied: ...")`); dedupe preserve order; log per selected ROM.
  - Resolve `root = PathBuf::from(&plan.root)`; derive `system_dir = root.join(&plan.system_id)`, validate system_id safe and canonical system_dir starts with canonical root; verify each selected ROM primary path exists under root and is a regular file (not symlink escaping; check `root.join(primary_path)` canonical starts with root) and unchanged? primary path exists enough; if missing error.
  - Re-read current gamelist via `GameList::load`; verify `original_hash() == plan.gamelist_hash` else `CoreError::InvalidData("gamelist.xml changed since the preview. Create a new preview.")`; verify gamelist path matches expected.
  - Build proposed `MetadataFields` per selected entry from plan `fields` where action Add (only Add; KeepExisting not passed, but `upsert_game` fill-only also protects), and collect media where action Add with target relative path; validate target relative path is safe (no `..`, no absolute, starts with `images/` or `videos/`, no symlink escape; ensure final target stays under system_dir canonical).
  - Stage all media downloads into hidden temp dir `system_dir/.r36tools-metadata-tmp-<suffix>` (unique suffix from timestamp/pid/counter): for each media call `client.download(&media.url, max_bytes)` then write bytes to staged path preserving subdir (`images/...`, `videos/...`); if target already exists at this moment → skip and remove staged, add to skipped + warning; on any download/write error remove staging dir and return friendly `CoreError::InvalidData`/Io error (e.g. `"Could not download media for <title>. No changes were made."` with underlying message) — original gamelist untouched. Callback/log each download start/result/skip/error.
  - Create backup dir if current gamelist exists: `root/.r36tools/backups/metadata-<UTC YYYYMMDD-HHMMSS>-<suffix>/gamelist.xml` copy original bytes; keep backup path string in result.
  - Serialize updated gamelist (`upsert_game` for each selected entry; compute actual changes) and write to temp file in system_dir `.gamelist.xml.tmp-<suffix>`; ensure flush/sync maybe write then rename.
  - Commit: create parent dirs for target media; move each staged media file via rename to final target (if target now exists skip/remove staged + warning); track moved files; then rename temp gamelist over target. On any error during commit: delete temp gamelist, remove newly moved target media files (only those moved in this apply), remove staging dir, leave original gamelist untouched; return error with clear message. On success remove staging dir; result includes applied ids, gamelist_path, created flag (`!plan.gamelist_exists`), fields_added/preserved counts from actual `upsert_game` changes (preserved = KeepExisting count for selected entries), downloaded/skipped relative media paths (e.g. `<system>/images/...`? Us result paths relative to root or system; pick system-relative like `images/game-image.png` for clarity and document), backup_path Option<String>, warnings. Logs final summary.
  - `pub fn read_rom_metadata(root: &Path, system_id: &str, rom_id: &str) -> Result<Option<MetadataFields>, CoreError>`: validate system_id/rom_id safe (`rom_id` under system), load gamelist (missing file → Ok(None)), compute game path `./` + rom_id stripped of `system_id/` (normalize), return `get_game_fields`; invalid XML returns InvalidData.
  - `pub fn metadata_game_path(system_id: &str, rom_id: &str) -> Result<String, CoreError>` helper validates and returns `./relative/path` (used by Tauri/read/tests).

**Tests in `crates/r36-core/tests/metadata.rs`:**
1. `gamelist` parse preserves existing game fields (including `playcount`, `favorite`, `hidden`, custom `<customTag>`, attributes, unrelated `<game>` and `<folder>`); preview/upsert adds missing fields and keeps existing values even when proposed differs; serialize/reparse idempotent; escaping `& < > " '` roundtrip; normalized path matching `./game.cue` vs `game.cue`; invalid XML returns error.
2. Plan (fake transport + fake clock, temp library `gba` with `Alpha.gba` existing gamelist containing custom `name`, `desc`, `playcount`, `image` and existing media file; `Broken.gba` no existing entry; `Doubts.gba` candidate title quite different; `Incomplete.cue` missing file) verifies:
   - no files modified during plan (snapshot file list + hashes + mtimes maybe content)
   - high confidence selected_by_default true, doubtful false; medium/low doubtful true false default; unmatched error/warning; incomplete has error and no network query
   - field previews show KeepExisting for existing non-empty fields and Add for missing; existing media target file yields SkipExisting and is not proposed/overwritten; new media targets constructed under `images/`/`videos/` with sanitized names and extensions
   - summary counts and gamelist_action (`Update`/`Create`/`Unchanged`) correct.
3. Apply selected high entry: writes valid gamelist preserving existing user values/unknown tags/media, creates new entry for broken ROM, downloads media bytes to expected paths, creates backup containing original gamelist bytes, result counts/paths correct, staging/temp dirs removed; applying only high when doubtful not selected does not touch doubtful entry; second apply with same plan rejected due hash change.
4. Failed media download rolls back: plan includes two media (first succeeds, second 500 exhausted) -> apply returns error, no new gamelist content, no target media files, no staging/temp dirs, backup absent/original unchanged; original gamelist bytes identical.
5. Existing media file not overwritten: pre-existing target file content remains even if plan says download? Prepare plan before file exists, then create target between plan/apply -> apply skips writing target (pre-existing preserved) and warning recorded; if existing gamelist field, plan already KeepExisting.
6. Changed gamelist between plan/apply rejected with message; unknown/foreign selected id rejected; empty selected rejected; path traversal system/rom/plan target rejected; incomplete selected rejected; `read_rom_metadata` returns fields/None and rejects traversal; `metadata_game_path` validation.
7. Media mapping/region preference/extension fallback and release date/rating normalization unit-style via plan entries.

**Steps:**
- [ ] Add `roxmltree`; write failing tests; implement `gamelist.rs`; test; implement `metadata.rs`; `cargo test -p r36-core` passes; commit: `feat(core): add gamelist preservation and metadata plan/apply`

---

### Task 3: Tauri commands, state and structured logs

**Files:**
- Modify: `src-tauri/src/state.rs`
- Modify: `src-tauri/src/commands.rs`
- Modify: `src-tauri/src/lib.rs`

**Interfaces:**
- `state.rs`:
  ```rust
  #[derive(Clone)]
  pub struct AppState {
      pub paths: AppPaths,
      pub logger: Arc<Logger>,
      pub settings: SettingsStore,
      pub credentials: Arc<CredentialManager>,
      pub pending_plans: Arc<Mutex<HashMap<String, PendingMetadataPlan>>>,
  }
  #[derive(Clone)]
  pub struct PendingMetadataPlan { pub plan: MetadataPlan, pub created_at: Instant }
  ```
  `lib.rs` setup constructs `CredentialManager::new(Box::new(SecretToolStore::new()))` (default `new`), log startup unchanged plus `screenscraper_cache_dir={}` details maybe; `paths` now includes cache_dir.
- DTOs in `commands.rs` (Serialize/Deserialize):
  - `pub struct ScreenScraperStatusDto { pub configured: bool, pub storage: CredentialStorage, pub username: Option<String>, pub developer_credentials_configured: bool, pub cache_dir: String, pub cache_size_bytes: u64, pub cache_entries: usize }`
  - `pub struct ConnectionTestResult { pub ok: bool, pub message: String }`
  - `pub struct RomMetadataInfo { pub game_found: bool, pub fields: MetadataFields, pub gamelist_path: String }`
- Helper client construction: `fn scraper_cache_dir(state: &AppState) -> PathBuf { state.paths.screenscraper_cache_dir() }`; `fn make_client(state: &AppState) -> ScreenScraperClient { ScreenScraperClient::new(cache_dir, Arc::new(UreqTransport::default/new), Arc::new(SystemClock)).with_logger(state.logger.clone()) }` (log base config? never creds). For tests extract pure helper functions for status merging/cache info/plan id generation/expiry/prune etc.
- Commands (all errors `Result<T, String>` with human-readable messages, log start/result/error; never log passwords/query strings; use `spawn_blocking` for network/fs plan/apply/test/download):
  1. `#[tauri::command] pub fn get_screenscraper_status(state) -> Result<ScreenScraperStatusDto, String>`: credential status + `ScraperCache::new(cache_dir).info()`; log debug `ScreenScraper status loaded` details configured/storage/cache_entries (no username? username is not secret but omit to be safe; include `username_present`).
  2. `#[tauri::command] pub fn save_screenscraper_credentials(username: String, password: String, developer_id: Option<String>, developer_password: Option<String>, state) -> Result<ScreenScraperStatusDto, String>`: trim username/dev id/dev password? trim username and developer_id; require non-empty username and password (password not trimmed; error `"ScreenScraper username and password are required."`); dev pair both-or-neither error `"Provide both the developer ID and developer password, or leave both empty."`; build `ScraperCredentials`; manager.save; log info `ScreenScraper credentials saved` details `storage=keyring|session` (warning if fallback without secret); return status dto.
  3. `#[tauri::command] pub fn clear_screenscraper_credentials(state) -> Result<ScreenScraperStatusDto, String>`: manager.clear; log info `ScreenScraper credentials cleared`; return status.
  4. `#[tauri::command] pub async fn test_screenscraper_connection(state) -> Result<ConnectionTestResult, String>`: load creds; if none return Ok `{ok:false, message:"ScreenScraper credentials are not configured. Add them in Settings."}` and log warn/info; else spawn_blocking client.test_connection; log info `ScreenScraper connection test succeeded` or warn `... failed` with friendly message (no creds); return Ok `{ok,message}` (never Err for remote failures; Err only internal join? return ok false).
  5. `#[tauri::command] pub fn clear_screenscraper_cache(state) -> Result<ScreenScraperStatusDto, String>`: `ScraperCache::clear`; log info `ScreenScraper cache cleared` details removed_entries freed_bytes; return refreshed status. On error log error and Err.
  6. `#[tauri::command] pub async fn plan_metadata(root: String, system_id: String, rom_ids: Vec<String>, refresh: Option<bool>, state) -> Result<MetadataPlan, String>`: trim root/system; validate non-empty rom_ids (`"Select at least one ROM to fetch metadata for."`); credentials = manager.resolve() else Err `"ScreenScraper credentials are not configured. Add them in Settings."` log warn; log info `Metadata plan started` details `root=... system=... roms=N refresh=...`; spawn_blocking: `scan_library(&root)`, find system, build plan; on success assign unique id `plan-<epoch_millis>-<counter>`; set created_at/expires_at (core sets) or ensure expiry now+15min; store in pending_plans (prune entries older than 30 min); log info `Metadata plan ready` details `plan_id system total matched doubtful unmatched errors fields_add media_download gamelist_action duration_ms`; on error log error `Metadata plan failed` details root/system/roms/error; return Err(message).
  7. `#[tauri::command] pub async fn apply_metadata_plan(plan_id: String, selected_rom_ids: Vec<String>, state) -> Result<MetadataApplyResult, String>`: remove pending plan by id; missing → Err `"The metadata preview is no longer available. Create a new preview."` log warn; expired if created_at elapsed > 15 min → Err `"The metadata preview expired. Create a new preview."`; log info `Metadata apply started` details `plan_id system selected=N`; spawn_blocking with client (no creds needed) and `apply_metadata_plan(&plan, &selected_rom_ids, &client, Some(&state.logger))`; on success log info `Metadata applied` details `plan_id entries fields_added fields_preserved media_downloaded media_skipped backup warnings`; on error log error `Metadata apply failed` details plan_id/error; return result/Err.
  8. `#[tauri::command] pub fn get_rom_metadata(root: String, system_id: String, rom_id: String, state) -> Result<RomMetadataInfo, String>`: synchronously read gamelist via `read_rom_metadata(&PathBuf::from(root), &system_id, &rom_id)`; log debug only on error? log debug `Read ROM metadata` details system/rom found=bool (not noisy? selection read maybe debug is fine; QA logs show debug). Return `RomMetadataInfo { game_found: fields.is_some(), fields: fields.unwrap_or_default(), gamelist_path }`; on error log error `Failed to read ROM metadata` and Err.
- Register all new commands in `generate_handler!` plus existing 4. Keep command helper unit tests: status DTO serialization, plan expiry/prune pure helper, sanitize? Add tests for `is_plan_expired`, `prune_pending_plans`, maybe `validate_credentials_input` pure helper (empty username/password/dev pair) with expected error strings. Ensure existing Phase 1 command tests still pass.

**Verification:** `cargo check -p r36tools`, `cargo test --workspace` pass. Commit: `feat(tauri): wire ScreenScraper metadata commands and logs`

---

### Task 4: Frontend types, API, modal helper, Settings view and navigation

**Files:**
- Modify: `src/types.ts`
- Modify: `src/api.ts`
- Create: `src/modal.ts`
- Create: `src/settings.ts`
- Modify: `src/main.ts`
- Modify: `index.html`
- Modify: `src/styles.css`

**Interfaces:**
- `src/types.ts` mirror Rust serde exactly (snake_case):
  - `CredentialStorage = "none" | "keyring" | "session"`
  - `ScreenScraperStatus { configured: boolean; storage: CredentialStorage; username: string | null; developer_credentials_configured: boolean; cache_dir: string; cache_size_bytes: number; cache_entries: number }`
  - `ConnectionTestResult { ok: boolean; message: string }`
  - `MetadataFields` all 14 optional fields `string | null`; `RomMetadataInfo { game_found: boolean; fields: MetadataFields; gamelist_path: string }`
  - `MatchConfidence = "high"|"medium"|"low"|"unmatched"`; `PreviewAction = "add"|"keep_existing"|"skip_existing"`; `FieldPreview`, `MediaPreview`, `MetadataPlanEntry`, `MetadataPlanSummary`, `MetadataPlan`, `MetadataApplyResult` matching Rust fields exactly (entry `confidence` snake_case).
- `src/api.ts` wrappers:
  - `getScreenscraperStatus()`, `saveScreenscraperCredentials(input: { username: string; password: string; developer_id?: string | null; developer_password?: string | null })` -> invoke args `{ username, password, developerId: input.developer_id ?? null, developerPassword: input.developer_password ?? null }` (Tauri camelCase maps to snake_case Rust params; ensure Rust command params `developer_id` map arg `developerId` — Tauri converts camelCase to snake_case by default; double-check existing `log_event` uses args `{ level, category, message, details }`; for `plan_metadata` invoke `{ root, systemId: system_id, romIds: rom_ids, refresh }`; Tauri 2 default rename_all camelCase for command args? Existing `openLibrary(path)` sends `{ path }`, `getLogs` sends `{ limit }`; `log_event` args snake_case single words. For multi-word Rust params Tauri expects camelCase JS keys by default. Use `developerId`, `developerPassword`, `systemId`, `romIds`, `planId`, `selectedRomIds`, `romId`. Verify with `cargo check`/docs; note in plan.)
  - `clearScreenscraperCredentials()`, `testScreenscraperConnection()`, `clearScreenscraperCache()`, `planMetadata(root, systemId, romIds, refresh=false)`, `applyMetadataPlan(planId, selectedRomIds)`, `getRomMetadata(root, systemId, romId)`.
- `src/modal.ts`:
  - `export interface ModalHandle { close(): void; readonly element: HTMLElement; }`
  - `export function openModal(options: { title: string; className?: string; describedById?: string; initialFocus?: HTMLElement | (() => HTMLElement | null); onClose?: () => void; }): ModalHandle` creates backdrop + dialog at `document.body` (not nested in landmarks), `role="dialog" aria-modal="true" aria-labelledby`, focus trap Tab/Shift+Tab, Escape closes unless `options.blockClose`? Keep simple `closeOnBackdrop` default true, `closeOnEscape` default true; restores focus to previously focused element on close; removes listeners/nodes; optional `setBusy(boolean)`? Provide returned `{ close, element }`; caller appends content to `element` body? Design helper API explicit:
    ```ts
    export function createModal(options: { title: string; subtitle?: string; className?: string; onClose?: () => void }): {
      root: HTMLElement; body: HTMLElement; footer: HTMLElement; dialog: HTMLElement; close(): void; setTitle(text: string): void;
    }
    ```
    creates backdrop `.modal-backdrop`, dialog `.modal` with header title + close icon button (`aria-label="Close dialog"`), body, footer; focus trap; Esc/backdrop close; on close restore focus; calls onClose. Also `confirmDialog({ title, message, confirmLabel, cancelLabel?, tone?: "primary"|"danger", onConfirm }): Promise<boolean>` using createModal with Cancel focused by default for danger and focus confirm for non-danger, returns promise; used by settings cache clear/credentials clear.
- `src/settings.ts`:
  - `export interface SettingsView { init(): Promise<void>; refresh(): Promise<void>; show(): void; destroy(): void; }`
  - `createSettingsView(root: HTMLElement, deps: { getStatus(): Promise<ScreenScraperStatus>; saveCredentials(input): Promise<ScreenScraperStatus>; clearCredentials(): Promise<ScreenScraperStatus>; testConnection(): Promise<ConnectionTestResult>; clearCache(): Promise<ScreenScraperStatus>; log(level, category, message, details?): void; onStatus(text: string): void; }): SettingsView`
  - Renders page header eyebrow `SETTINGS`, h1 `Settings`, meta `Preferences are stored on this computer, not on the SD card.`
  - Sections:
    1. `ScreenScraper`: status row label `Credentials`, status chip with icon + label (`Stored in system keyring` success/keyring, `Session only` warning/session, `Not configured` neutral/none), username caption if present `Account: <username>`; button `Edit credentials` (opens credentials dialog). Helper text `Credentials are stored in the system keyring when available.`
       Connection row label `Connection`, result text (`Not tested` initially, after test show success chip `Connected` or danger callout/message; persistent text), button `Test connection` disabled when not configured with adjacent reason `Add credentials to test the connection.` (not tooltip-only) and aria-describedby.
    2. `Metadata cache`: display `cache_dir` mono, size `formatBytes(cache_size_bytes)`, entries count, button `Clear cache` disabled when `cache_entries === 0` with visible `Cache is empty.` note; on click opens confirm dialog showing freed size; on confirm `clearCache()`, log, update UI, status.
    3. `About`: `R36Tools v0.1.0`, sentence `Local ROM library, metadata and logs.` (no marketing).
  - Credentials dialog: opens modal; title `ScreenScraper credentials`; form with visible labels: Username (`autocomplete="username"`, prefilled with status.username or empty), Password (`type="password" autocomplete="off"`, always empty, helper `Never shown or prefilled.`), collapsible `<details>` `Developer credentials (optional)` with Dev ID and Dev password (`type="password" autocomplete="off"`, always empty) helper `Required by the ScreenScraper API. Leave both empty to use R36TOOLS_SCREENSCRAPER_DEVID and R36TOOLS_SCREENSCRAPER_DEVPASSWORD.`; validation inline on submit: username/password required, dev pair both-or-neither; focus first invalid / error summary; Save button; Cancel button; on save call `saveCredentials`, show saving state, close on success, update status; on error keep input, show danger alert in dialog, log warn/error. Never include password in logs or error message. Also optional `Clear saved credentials` button at bottom (ghost/danger text) opens confirm, calls clearCredentials, closes/updates.
  - `init()` loads status and renders; `refresh()` refetch status and rerender preserving status text? Called when switching view; log debug UI `Settings refreshed` maybe avoid noise? log debug only.
- `src/main.ts`:
  - Query `[data-settings-root]`; create SettingsView with api wrappers + log + onStatus; add view switching:
    ```ts
    let activeView: "library" | "settings" = "library";
    function switchView(view: "library" | "settings") { ... toggle hidden on library root/settings root, update rail pads aria-current/class, call settings.refresh() if settings, log debug/info? log info `Switched to Settings` maybe debug; onStatus(`Viewing ${...}`) }
    ```
  - Rail buttons add `data-rail-view="library"` / `"settings"` in index.html; Library pad click switches library; Settings pad enabled label/title `Settings (Ctrl+5)`; other pads disabled as before. Keyboard Ctrl+2 / Ctrl+5? Add global keydown for Ctrl+2/Ctrl+5 with preventDefault (optional, do if easy).
  - Settings initialized `await settings.init()`; library init remains; when library deps need `openSettings: () => switchView("settings")` (Task 5 will add).
  - Header logs unchanged; status bar still library context; when in settings maybe status text `Viewing settings`.
- `index.html`: add `<div data-settings-root hidden></div>` inside main after library root; enable Settings rail pad (`data-rail-view="settings"`, remove disabled, title `Settings (Ctrl+5)`), add `data-rail-view="library"` to Library pad; add icons if needed (`download`, maybe `key`? reuse lock/check/info/alert/close/refresh/copy/settings/folder/file/rom); no emoji.
- `styles.css`: append settings view, rows, chips, modal/backdrop/dialog, forms, buttons small, details disclosure, confirm dialog, responsive stacking at `<960px`? layout compact; use tokens (`--color-*`, `--space-*`, etc. inspect existing CSS variables names first). No raw hex; use existing classes where possible (`btn`, `chip`, `callout`, `select`, `text-input`, `mono`). Ensure modal scroll and focus ring.

**Verification:** `npm run build` passes strict TypeScript + Vite; manual/automated browser check Settings rendering + credential dialog keyboard/focus later in Task 6. Commit: `feat(ui): add Settings view with ScreenScraper credentials and cache`

---

### Task 5: Library metadata review flow and detail integration

**Files:**
- Create: `src/metadata.ts`
- Modify: `src/library.ts`
- Modify: `src/main.ts` (pass new deps)
- Modify: `index.html` (icons if needed)
- Modify: `src/styles.css`

**Interfaces — `src/metadata.ts`:**
- `export interface MetadataDialogDeps { applyPlan(planId: string, selectedRomIds: string[]): Promise<MetadataApplyResult>; log(level, category, message, details?): void; onApplied(result: MetadataApplyResult): void; }`
- `export function openMetadataReviewDialog(plan: MetadataPlan, deps: MetadataDialogDeps): void`
  - Uses `createModal`; title `Review metadata` (or `Review metadata (N ROMs)`), subtitle context `system_name · root`, dialog width class `modal--wide`.
  - Summary strip: `X matches`, `Y doubtful`, `Z fields to add`, `W media to download`, `K existing fields kept` (use plan.summary).
  - For each entry render card/section with:
    - checkbox labeled `Apply metadata for <title>`; checked = `entry.selected_by_default`; disabled if `entry.error` or `confidence === "unmatched"`; doubtful entries unchecked by default with visible note `Doubtful match — review before applying.` (warning chip/icon); high checked with `High confidence` success chip; `No match` neutral/danger; show candidate title/id mono or `No match found`; error callout if entry.error; warnings list.
    - Field diff list/table: each FieldPreview row field label, current/proposed in mono; if `keep_existing` show `Keep existing: <current>`; if `add` show `Add: <proposed>`; media entries show `Download: ./images/...` or `Skip existing media: ...` and source type; only show fields/media when candidate exists.
  - Footer: `Cancel` secondary; primary `Apply metadata` disabled until at least one selectable entry checked; on checkbox change update disabled state + selected count; on Apply set busy (disable buttons/inputs, label `Applying…`), call deps.applyPlan(plan.id, selectedIds); on success close dialog, log UI info `Metadata applied` details summary, deps.onApplied(result); on failure show inline danger alert at top of dialog with error message (keep checkboxes/inputs), re-enable buttons, log error UI `Metadata apply failed`; Cancel/Esc/backdrop close only when not busy (busy blocks close? add `blockClose` support or ignore Esc/backdrop while busy; close button disabled while busy). Focus starts on dialog title or Cancel? non-destructive plan: focus Cancel/primary? Use initial focus on title/close? To satisfy accessible, focus first interactive `Cancel` unless user wants; safer focus Cancel. Focus trap via modal helper; restore focus to Fetch button or detail pane.
- `src/library.ts` modifications:
  - Extend `LibraryViewDeps` with `getRomMetadata(root: string, systemId: string, romId: string): Promise<RomMetadataInfo>; planMetadata(root: string, systemId: string, romIds: string[], refresh?: boolean): Promise<MetadataPlan>; applyMetadataPlan(planId: string, selectedRomIds: string[]): Promise<MetadataApplyResult>; openSettings(): void;`
  - Extend `LibraryViewState` with `metadataRomId: string | null; metadataLoading: boolean; metadata: RomMetadataInfo | null; metadataError: string | null; metadataActionError: string | null; metadataNotice: string | null; metadataBusy: boolean;` (internal state type; public `getState` exports).
  - In `renderDetail`:
    - Add `Metadata` section after `Hashes` (before closing). If `state.metadataRomId !== rom.id` or `metadataLoading` and no metadata yet → show `Loading metadata…`; schedule load via `requestAnimationFrame`/microtask helper `ensureRomMetadataLoaded(rom)` (guard against duplicate schedule; set `metadataRomId = rom.id` before async call, set loading true/null data; call deps.getRomMetadata; if selection changed ignore; on error set metadataError, log warn `Failed to read ROM metadata`; on success set metadata; state changes rerender; avoid infinite loop). On selection reset (selectedRomId null/system/filter changes) clear metadata fields/action errors/notice? Reset metadata and metadataRomId in `setSelectedRom`/when selecting new ROM; can reset in `setState` wrapper if selectedRomId changes and metadataRomId differs; implement helper `selectRom(romId|null)` used everywhere selection changes; or in render whenever selectedRomId !== metadataRomId and selectedRomId != null trigger load; when selectedRomId null clear via state update in handler? Keep simpler: state holds metadata fields; a `loadRomMetadata(rom)` invoked whenever selection changes via `handleSelectRom(romId)`; also `renderDetail` schedules if selectedRomId && metadataRomId !== selectedRomId && !metadataLoading -> schedule call. Ensure cleared when no selected.
    - If `game_found` true: definition list showing non-empty fields from `RomMetadataInfo.fields` with friendly labels (Name, Description, Developer, Publisher, Genre, Players, Released, Rating, Image, Thumbnail, Marquee, Video, Fanart, Titleshot; source `gamelist.xml`; sync state chip `In gamelist.xml` success). Long description clamp? show full or wrap; no user HTML injection (textContent). If not found: text `Not in gamelist.xml yet.` (neutral) and action button.
    - Show `Fetch metadata` button (secondary, icon info/download) in detail header or metadata section header; accessible label `Fetch metadata for <title>`; disabled when `rom.incomplete` or `state.metadataBusy`; if incomplete show visible note `Incomplete ROMs cannot be updated.`; on click `handleFetchMetadata(rom)`. Maybe allow even if credentials missing? Calls plan -> error -> show action error callout with button `Open Settings`. Could check status? Not necessary; plan error message guides. Set busy true, status `Fetching metadata…`, clear action error; log UI info `Requesting metadata plan` details `system=... rom=...`; await deps.planMetadata(root, rom.system_id, [rom.id], false); on error log UI error `Metadata plan failed`, set metadataActionError message, busy false; on success busy false, log UI info `Metadata plan ready`, call `openMetadataReviewDialog(plan, {...})`; if plan entries all error/no match still open review dialog showing no match (Apply disabled) OR show inline error? Opening review is okay to show details; for unsupported system maybe inline error clearer. If plan entries length===1 && error -> set metadataActionError(entry.error) maybe no dialog; if unmatched -> open dialog showing No match. We'll open dialog whenever plan succeeds so no-match review visible; entry errors shown inline in dialog. But error like unsupported system better inline? Dialog can show error; user closes. Keep open dialog.
    - `onApplied(result)`: set `metadataNotice` message `Added X fields and downloaded Y media to gamelist.xml.` with backup path if present; reset `metadataRomId = null` to refetch metadata; rerender; status `Metadata applied`; log UI info.
    - In detail render action error: danger callout (`Could not fetch metadata` + message) with buttons `Open Settings` (calls deps.openSettings()) and `Dismiss` (clears metadataActionError). `metadataNotice`: success callout with dismiss button.
  - Focus restoration: when dialog closes, focus returns to `Fetch metadata` button via modal helper (since trigger was focused) or detail pane; good.
  - Update `wireTableEvents`/keyboard handlers selection to use helper that resets metadata; easiest in `setState` wrapper detect if partial has `selectedRomId` and differs from previous -> reset metadata fields:
    ```ts
    function setState(partial) { const nextSelected = partial.selectedRomId !== undefined ? partial.selectedRomId : state.selectedRomId; const selectedChanged = nextSelected !== state.selectedRomId; state = {...state, ...partial, ...(selectedChanged ? { metadataRomId: null, metadataLoading: false, metadata: null, metadataError: null, metadataActionError: null, metadataNotice: null, metadataBusy: false } : {})}; render(); }
    ```
    Careful when `setState` called from `loadRomMetadata` with `metadataRomId` while selectedRomId unchanged -> not selectedChanged. When selecting new ROM with metadataRomId maybe provided? handlers only pass selectedRomId; good. `metadataBusy` reset on selection change.
  - Detail empty text update maybe `Select a ROM to see its files, hashes, and metadata.` (design bible); update QA/doc; Phase 1 QA expected old text? Not an issue for Phase 2? Existing tests maybe not committed. Update to new copy per bible; mention README/QA. Could keep old to avoid regression? User expects Phase 2; bible says exact new text. Update and note QA guide.
- `main.ts` passes new deps to `createLibraryView`: getRomMetadata, planMetadata, applyMetadataPlan, openSettings: () => switchView("settings").
- CSS: modal wide, review entry cards, field diff rows, checkbox rows, media list, notice/error callouts, metadata detail section; tokens only; responsive at narrow widths; focus styles.

**Verification:** `npm run build`; later Playwright flow in Task 6/controller. Commit: `feat(ui): integrate metadata review and apply in Library`

---

### Task 6: Documentation, QA guide and verification

**Files:**
- Modify: `README.md`
- Create: `.docs/qa/2026-12-26-phase-2-qa.md`

**Content:**
- README update: Phase 2 feature summary; Settings screen (rail pad) with ScreenScraper credentials (system keyring via Secret Service/`secret-tool`, session fallback, developer credentials env fallback), connection test, cache location/size/clear; Library `Fetch metadata` flow (plan/review/doubtful checkbox, preserve existing fields/media, backup path `.r36tools/backups/metadata-*/`), gamelist/media paths (`<system>/gamelist.xml`, `<system>/images/`, `<system>/videos/`), logs categories, commands tests/build, existing fixture note.
- QA guide sections:
  1. Prerequisites/commands (`cargo test --workspace`, `npm run build`, `npm run tauri dev`) and paths (`~/.cache/r36tools/screenscraper`, `~/.config/r36tools/settings.json`, logs, backup path). Note no real ScreenScraper credentials are committed; tests use fake transport/clock, real connection test requires valid credentials/developer credentials or env vars; offline/mock QA instructions maybe using a disposable test library and a local mock server? We can mention commands for core tests and if credentials available manual ScreenScraper test. For our own verification, we will use mock transport tests on temp library and possibly local mock HTTP server with env base URL? Our core client base URL is only configurable in code/builder, not Tauri commands. Could add env override `R36TOOLS_SCREENSCRAPER_BASE_URL` in Task 3 `make_client` to allow QA against local mock server? That could be useful for end-to-end Tauri/UI verification without real creds. Security: only http/https URL; log base? safe. Add optional env override in `make_client` (`std::env::var("R36TOOLS_SCREENSCRAPER_BASE_URL").ok().filter(|s| s.starts_with("http://")||s.starts_with("https://"))`) documented for QA/developer; not persisted. Then we can run Tauri command? Headless Tauri still hard; but could use core integration. UI Playwright mocks IPC, so no need. But QA guide can include. Maybe add env override to Task 1/3 plan; okay mention in Task 3 make_client optional base URL override for tests; use in QA guide as developer hook. Hmm no extra complexity; include.
  2. Settings QA checklist: rail Settings opens view, status not configured; credential dialog fields/labels/password masked/no prefill/no show toggle; validation errors; save with keyring available (`secret-tool`/session) updates chip `Stored in system keyring` or `Session only`; clear credentials; no passwords in logs; connection test without creds disabled/clear message, with valid creds success or error; cache size/entries and clear confirmation updating to zero; responsive.
  3. Library metadata QA checklist: select ROM, Metadata section `Not in gamelist.xml yet`; Fetch metadata with credentials missing → error + Open Settings; with mock/real credentials → plan dialog; doubtful match unchecked by default + warning; high confidence checked; fields show Keep existing vs Add; existing gamelist fields/unknown tags preserved after apply; existing media not overwritten (content/mtime unchanged); new media downloaded to `images/`/`videos/` with valid bytes; gamelist remains valid XML; backup created; apply failure rollback (simulate via unit tests); plan preview does not modify library (snapshot hash before/after cancel); incomplete ROM Fetch disabled/blocked; no-match dialog apply disabled; after apply Metadata section shows synced fields, notice with counts; control: no page-level horizontal scroll at 960x640; focus/aria/Esc/focus restore; logs entries categories.
  4. Log checks: grep entries for `ScreenScraper`, `Metadata plan`, `Metadata applied`, retry/cache; validate JSONL; ensure no `password`/`sspassword`/`devpassword` strings in log.
  5. Scope notes: writes only gamelist/media/backups; no SD detection, queue, history/trash, DAT, CHD, bulk UI beyond core batch capability.
- Recorded Verification section: we (controller) will append after final verification with actual outputs: cargo test count, npm build, core Playwright/browser evidence, fixture plan-only/apply on temp copy maybe, logs checks. Do not commit screenshots; logs evidence summarized; no secrets.

**Verification:** docs build (markdown), `git status` clean after commit. Commit: `docs: add phase 2 metadata QA guide and usage documentation`

---

## Notes for implementers

- Always read existing files before editing; keep style consistent (plain TS DOM, existing CSS tokens/classes, Rust module style).
- Run `cargo test -p r36-core` after core changes; `cargo test --workspace` after Tauri changes; `npm run build` after frontend changes.
- Do not modify `.docs/specs` or `.docs/design`; do not implement Phase 3+.
- Do not log credentials or full ScreenScraper query URLs anywhere (including error strings from `ureq`; map errors generically).
- When tests involve `chrono::Utc::now()` cache timestamps, use fake clock `now_epoch_ms` for cache TTL; set `created_at` via chrono real only for display and allow tests to compare counts/messages rather than exact timestamp.
- Use `CoreError::InvalidData` for validation/XML/plan-change errors and `CoreError::Io` for I/O; never panic on malformed user XML or missing files.
- No placeholders in final code/UI; every error path has a human-readable message with next step (English, sentence case).
