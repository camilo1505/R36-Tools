# R36Tools

Desktop application for R36Tools built with **Rust** and **Tauri 2**, using a **TypeScript** and **Vite** frontend.

Phase 1 lets you choose a local ROM library folder, browse its systems and ROMs read-only in the Library view, and inspect structured application logs both in-app and on disk. There is no SD card detection, device scanning or ROM writing yet.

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

# Run backend/core tests (scanner, logger, settings, command helpers)
cargo test --workspace

# Build the desktop application bundle
npm run tauri build
```

`cargo test -p r36-core` runs the core crate tests on their own. The scanner tests create temporary fixtures and do not need the dev fixture.

## Choosing a library

- On first launch, use **Choose folder** in the empty state (native directory picker) or expand **Enter path manually** to type a folder path and press `Enter` / click **Open**. Cancelling the native picker leaves the current state unchanged.
- Top-level directories inside the chosen folder are treated as systems. `bios`, hidden entries, media/config directories (`images`, `downloaded_images`, `media`, `image`, `screenshots`, `videos`, `manuals`, `gamelists`) and unsupported extensions are skipped.
- The library is **read-only**: R36Tools never creates, modifies, renames or deletes files inside it.
- Successfully opened libraries are saved to **Recent libraries** (most recent first, deduplicated, up to 8 entries) and can be reopened from the empty state after an app restart. A failed open shows an error and keeps the recent list visible.
- In the Library view:
  - Sidebar/system select filters by system (falls back to a toolbar `System:` select at narrow widths).
  - Search matches ROM titles and referenced file names; format and status filters (including `Incomplete only`) can be combined, and **Clear filters** resets them.
  - Keyboard: `/` focuses search, `Up`/`Down` moves selection, `Esc` clears search or selection, `Enter`/`Space` toggles multi-file expansion.
  - Selecting a row opens the detail pane with overview, file list, incomplete callout and hashes (`Not calculated`).
  - Tables are virtualized for large libraries (>500 rows).
- **Logs** in the header and status bar opens the in-app log viewer (level filter, refresh, auto-refresh every 3 s, copy path, newest first, `Esc`/backdrop/close button to dismiss).

## Logs and config locations

All files written by the app live under the user's own config/data directories (on Linux):

- **Logs:** `~/.local/share/r36tools/logs/r36tools.log`
  - Structured JSON Lines: one JSON object per line with `timestamp` (RFC 3339 UTC), `level`, `category`, `message`, and `details`.
  - Rotates to `r36tools.log.1` when the current file reaches 5 MiB (`5 * 1024 * 1024` bytes); the previous `.log.1` is replaced. The in-app viewer reads rotated + current files and shows the latest up to 500 entries, newest first.
  - If the data directory cannot be created, the logger falls back to `$TMPDIR/r36tools/logs`.
- **Settings / recent libraries:** `~/.config/r36tools/settings.json`
  - Stores `recent_libraries` (`path`, `name`, `last_opened`), written atomically via a temporary file and rename.

## Development fixture

The disposable local fixture at `/home/camilo1505/roms-r36h-dev` has 30 systems, 12,546 ROMs and 10,414,376,787 bytes (~9.70 GB). `bios` and media folders are excluded, `.bin` files in `megadrive` are included, and `psx` includes CHD/PBP entries. It is not part of the repository and may change; tests use their own temporary fixtures.

## Project structure

- `Cargo.toml` — Rust workspace (`crates/r36-core`, `src-tauri`).
- `crates/r36-core/` — Tauri-independent core crate:
  - `src/library.rs` — read-only local library inventory scanner (formats, multi-file `.cue`/`.gdi`/`.m3u` grouping, warnings).
  - `src/model.rs` — inventory and format data models (`LibraryInventory`, `SystemInventory`, `RomEntry`, `RomFile`, `RomFormat`).
  - `src/logs.rs` — structured JSONL logger with rotation and recent-entry reader.
  - `src/settings.rs` — app paths, recent-library settings and atomic persistence.
  - `src/error.rs`, `src/lib.rs` — error types and crate exports.
  - `tests/library.rs` — scanner integration tests.
- `src-tauri/` — thin Tauri 2 layer:
  - `src/lib.rs` — app setup, logger initialization, plugin registration and command handlers.
  - `src/state.rs` — shared app state (paths, logger, settings store).
  - `src/commands.rs` — `get_settings`, `open_library`, `get_logs`, `log_event`.
  - `tauri.conf.json`, `capabilities/default.json` — window and permissions configuration.
- `src/` — TypeScript/Vite frontend:
  - `types.ts` — typed mirrors of backend JSON (snake_case).
  - `api.ts` — Tauri command wrappers and native folder picker.
  - `format.ts` — byte/count/date/format display helpers.
  - `library.ts` — Library view state, rendering, filters, keyboard, virtualization, detail pane.
  - `logs.ts` — in-app log viewer sheet.
  - `main.ts` — app shell bootstrap, status bar, log wiring.
  - `styles.css` — design tokens and app/library/log styles.
- `index.html` — app shell, icon sprite, Library view and log sheet markup.
- `.docs/` — design, specification, plans and QA documentation.

## Documentation

- [Phase 1 QA guide](.docs/qa/2026-12-26-phase-1-qa.md) — prerequisites, commands, QA checklist and recorded verification.
- [Phase 1 implementation plan](.docs/plans/2026-12-26-r36tools-phase-1-library-and-logs.md)
- [R36Tools design specification](.docs/specs/2026-12-25-r36tools-design.md)
- [R36Tools design bible](.docs/design/2026-12-25-r36tools-design-bible.md)
