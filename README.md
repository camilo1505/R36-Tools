# R36Tools

Desktop application for R36Tools built with **Rust** and **Tauri 2**, using a **TypeScript** and **Vite** frontend.

Phase 1 lets you choose a local ROM library folder, browse its systems and ROMs read-only in the Library view, and inspect structured application logs both in-app and on disk.

Phase 2 adds ScreenScraper metadata: configure credentials safely in the Settings view, fetch metadata for a ROM with local caching and rate limiting, review the proposed `gamelist.xml` fields and media before applying anything, and apply changes to the library while preserving your existing fields, values and media files. Phase 2 writes metadata only; there is still no SD card detection, device scanning, queue, history/trash, or DAT/CHD work.

## Requirements

- [Rust](https://www.rust-lang.org/tools/install)
- [Node.js](https://nodejs.org/) and npm
- System dependencies for Tauri 2 (see the [official guide](https://tauri.app/start/prerequisites/))

## Run, build and test

```bash
# Install frontend dependencies (once)
npm install

# Run the desktop app in development
npm run tauri dev

# Check strict TypeScript and build the frontend bundle
npm run build

# Run backend/core tests (scanner, logger, settings, ScreenScraper client,
# credentials, cache, gamelist/metadata plan/apply, command helpers)
cargo test --workspace

# Build the desktop application bundle
npm run tauri build
```

`cargo test -p r36-core` runs the core crate tests on their own. The scanner and metadata tests create temporary fixtures and use a fake HTTP transport and clock; they do not need the dev fixture or real ScreenScraper credentials.

## Choosing a library

- On first launch, use **Choose folder** in the empty state (native directory picker) or expand **Enter path manually** to type a folder path and press `Enter` / click **Open**. Cancelling the native picker leaves the current state unchanged.
- Top-level directories inside the chosen folder are treated as systems. `bios`, hidden entries, media/config directories (`images`, `downloaded_images`, `media`, `image`, `screenshots`, `videos`, `manuals`, `gamelists`) and unsupported extensions are skipped.
- The Library view stays **read-only for browsing**. The only writes R36Tools ever makes inside a chosen library are the ScreenScraper metadata writes described below (`<system>/gamelist.xml`, `<system>/images/*`, `<system>/videos/*` and `<root>/.r36tools/backups/metadata-*/gamelist.xml`); nothing else is created, modified, renamed or deleted.
- Successfully opened libraries are saved to **Recent libraries** (most recent first, deduplicated, up to 8 entries) and can be reopened from the empty state after an app restart. A failed open shows an error and keeps the recent list visible.
- In the Library view:
  - Sidebar/system select filters by system (falls back to a toolbar `System:` select at narrow widths).
  - Search matches ROM titles and referenced file names; format and status filters (including `Incomplete only`) can be combined, and **Clear filters** resets them.
  - Keyboard: `/` focuses search, `Up`/`Down` moves selection, `Esc` clears search or selection, `Enter`/`Space` toggles multi-file expansion.
  - Selecting a row opens the detail pane with overview, file list, incomplete callout, hashes (`Not calculated`) and a Metadata section read from `<system>/gamelist.xml`.
  - Tables are virtualized for large libraries (>500 rows).
- **Logs** in the header and status bar opens the in-app log viewer (level filter, refresh, auto-refresh every 3 s, copy path, newest first, `Esc`/backdrop/close button to dismiss).

## ScreenScraper metadata

### Settings

The **Settings** rail pad (also `Ctrl+5`) opens the Settings view with a `ScreenScraper` section and a `Metadata cache` section.

- **Credentials** are the ScreenScraper username/password plus optional developer credentials (the ScreenScraper API requires app developer credentials; the dialog notes that leaving both developer fields empty falls back to the `R36TOOLS_SCREENSCRAPER_DEVID` / `R36TOOLS_SCREENSCRAPER_DEVPASSWORD` environment variables).
  - The secret is stored in the **system keyring** via the Secret Service (`secret-tool`, label `R36Tools ScreenScraper`, attributes `service=com.r36tools.app account=screenscraper`) when available. If the keyring is unavailable, credentials are kept in memory for the session only and the status chip shows `Session only`.
  - Passwords are never shown, never prefilled (the password fields are always empty, `type="password"` with `autocomplete="off"`), and there is no "show password" toggle. Only the username is shown back (`Account: <username>`).
  - `Clear saved credentials` asks for confirmation and removes the keyring entry and session copy (the metadata cache is not affected).
- **Test connection** calls `ssuserInfos.php` with the saved credentials and shows `Connected` with the ScreenScraper account name, or a failure callout with the reason. The button is disabled until credentials exist, with the visible reason `Add credentials to test the connection.`
- **Metadata cache** lives at `~/.cache/r36tools/screenscraper/` (30-day TTL). Settings shows the directory, size and entry count; `Clear cache` asks for confirmation and shows how many entries and how much space it will free, then reports the emptied cache.

Developer/QA note: the environment variable `R36TOOLS_SCREENSCRAPER_BASE_URL` reroutes all ScreenScraper API calls to another base URL (local mock server for QA). Only `http://`/`https://` values are honored; it is never persisted or logged.

### Fetching metadata in the Library

- Selecting a ROM auto-loads its metadata section: `In gamelist.xml` (with the stored fields) or `Not in gamelist.xml yet.`
- **Fetch metadata** asks ScreenScraper for a match, then opens a **Review metadata** dialog before anything is written:
  - The summary shows matches, doubtful matches, fields to add and media to download. High-confidence matches are checked by default; doubtful (medium/low confidence) matches are unchecked by default with a `Doubtful match — review before applying.` note; unmatched entries show `No match found` and cannot be selected.
  - Field rows show `Keep existing: <current>` or `Add: <proposed>`. Existing non-empty `gamelist.xml` fields, values, unknown elements/attributes are never overwritten, and existing media files are never overwritten (shown as skipped). Media rows show `Download: ./images/...` or `./videos/...` targets, or `Skip existing media`.
  - **Apply metadata** is disabled until at least one ROM is selected. While applying, the dialog blocks `Esc`/backdrop close; on failure an inline alert appears and the selection is kept; on success the dialog closes with a notice that includes counts and the backup path, and the Metadata section reloads from the updated `gamelist.xml`.
  - Incomplete multi-file ROMs cannot be updated; the `Fetch metadata` button is disabled with the visible reason `Incomplete ROMs cannot be updated.`
  - Cancel/plan without applying leaves the library untouched.
- Applying writes, inside the chosen library only:
  - `<system>/gamelist.xml` — atomic write (temp file + rename), preserving unknown tags and user values.
  - `<system>/images/*` and `<system>/videos/*` — downloaded media, staged in a hidden temp folder and committed only after every download succeeds (a failure rolls back and leaves the original gamelist untouched).
  - `<root>/.r36tools/backups/metadata-*/gamelist.xml` — backup of the previous gamelist so every apply is recoverable.

## Logs and config locations

All files written by the app live under the user's own config/data directories (on Linux):

- **Logs:** `~/.local/share/r36tools/logs/r36tools.log`
  - Structured JSON Lines: one JSON object per line with `timestamp` (RFC 3339 UTC), `level`, `category`, `message`, and `details`.
  - Categories include `library`, `screenscraper` (credentials, cache, HTTP and match queries), `metadata` (plan/apply/gamelist/media) and `ui` (user actions). Secrets and credential query strings are never logged.
  - Rotates to `r36tools.log.1` when the current file reaches 5 MiB (`5 * 1024 * 1024` bytes); the previous `.log.1` is replaced. The in-app viewer reads rotated + current files and shows the latest up to 500 entries, newest first.
  - If the data directory cannot be created, the logger falls back to `$TMPDIR/r36tools/logs`.
- **Settings / recent libraries:** `~/.config/r36tools/settings.json`
  - Stores `recent_libraries` (`path`, `name`, `last_opened`), written atomically via a temporary file and rename. ScreenScraper credentials are never stored here (or anywhere on disk outside the system keyring).
- **ScreenScraper cache:** `~/.cache/r36tools/screenscraper/` (cleared from Settings; 30-day TTL).

## Development fixture

The disposable local fixture at `/home/camilo1505/roms-r36h-dev` has 30 systems, 12,546 ROMs and 10,414,376,787 bytes (~9.7 GB). `bios` and media folders are excluded, `.bin` files in `megadrive` are included, and `psx` includes CHD/PBP entries. It is not part of the repository and may change; tests use their own temporary fixtures.

## Project structure

- `Cargo.toml` — Rust workspace (`crates/r36-core`, `src-tauri`).
- `crates/r36-core/` — Tauri-independent core crate:
  - `src/library.rs` — read-only local library inventory scanner (formats, multi-file `.cue`/`.gdi`/`.m3u` grouping, warnings).
  - `src/model.rs` — inventory and format data models (`LibraryInventory`, `SystemInventory`, `RomEntry`, `RomFile`, `RomFormat`).
  - `src/logs.rs` — structured JSONL logger with rotation and recent-entry reader.
  - `src/settings.rs` — app paths (config/data/cache), recent-library settings and atomic persistence.
  - `src/screenscraper.rs` — ScreenScraper HTTP client (rate limiting, retries with backoff, connection test, media download, system ID mapping).
  - `src/scraper_cache.rs` — local ScreenScraper response cache (30-day TTL, atomic writes, clear).
  - `src/credentials.rs` — ScreenScraper credentials, system keyring (`secret-tool`) store and session-only fallback.
  - `src/gamelist.rs` — `gamelist.xml` document model (parse/preserve/update/serialize/atomic write).
  - `src/metadata.rs` — match confidence, plan building/preview and the plan/apply transaction with backup, staging and rollback.
  - `src/error.rs`, `src/lib.rs` — error types and crate exports.
  - `tests/library.rs`, `tests/screenscraper.rs`, `tests/metadata.rs` — core integration tests.
- `src-tauri/` — thin Tauri 2 layer:
  - `src/lib.rs` — app setup, logger initialization, plugin registration and command handlers.
  - `src/state.rs` — shared app state (paths, logger, settings store, credential manager, pending metadata plans).
  - `src/commands.rs` — `get_settings`, `open_library`, `get_logs`, `log_event` plus Phase 2 commands (`get_screenscraper_status`, `save/clear_screenscraper_credentials`, `test_screenscraper_connection`, `clear_screenscraper_cache`, `plan_metadata`, `apply_metadata_plan`, `get_rom_metadata`).
  - `tauri.conf.json`, `capabilities/default.json` — window and permissions configuration.
- `src/` — TypeScript/Vite frontend:
  - `types.ts` — typed mirrors of backend JSON (snake_case).
  - `api.ts` — Tauri command wrappers and native folder picker.
  - `format.ts` — byte/count/date/format display helpers.
  - `library.ts` — Library view state, rendering, filters, keyboard, virtualization, detail pane and Metadata section.
  - `metadata.ts` — metadata review dialog (summary, confidence checks, field/media diffs, apply with rollback on failure).
  - `settings.ts` — Settings view (ScreenScraper credentials dialog, connection test, cache clear).
  - `modal.ts` — accessible modal/confirm helper (focus trap, `Esc`, restore focus, busy blocking).
  - `logs.ts` — in-app log viewer sheet.
  - `main.ts` — app shell bootstrap, status bar, Library/Settings view switching, log wiring.
  - `styles.css` — design tokens and app/library/log/settings/metadata styles.
- `index.html` — app shell, icon sprite, Library/Settings view roots and log sheet markup.
- `.docs/` — design, specification, plans and QA documentation.

## Documentation

- [Phase 2 QA guide](.docs/qa/2026-12-26-phase-2-qa.md) — prerequisites, commands, QA checklist and recorded verification.
- [Phase 1 QA guide](.docs/qa/2026-12-26-phase-1-qa.md) — prerequisites, commands, QA checklist and recorded verification (historical).
- [Phase 2 implementation plan](.docs/plans/2026-12-26-r36tools-phase-2-metadata-and-gamelist.md)
- [Phase 1 implementation plan](.docs/plans/2026-12-26-r36tools-phase-1-library-and-logs.md)
- [R36Tools design specification](.docs/specs/2026-12-25-r36tools-design.md)
- [R36Tools design bible](.docs/design/2026-12-25-r36tools-design-bible.md)
