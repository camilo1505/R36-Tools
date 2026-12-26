# R36Tools — Phase 1: local ROM library and application logs — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Let the user choose any local ROM library folder, inspect its systems and ROMs in the Library view, and inspect structured application logs from both a log file and an in-app panel.

**Architecture:** A Tauri-independent `r36-core` crate holds the library inventory scanner, structured file logger and settings persistence. `src-tauri` is a thin command layer that wires those services into Tauri, emits logs and exposes typed commands. The TypeScript frontend renders the Library view, recent libraries, details and log viewer following the Design Bible.

**Tech Stack:** Rust 1.101 / edition 2024, Tauri 2, TypeScript + Vite, vanilla CSS using the existing design tokens, `serde`, `serde_json`, `thiserror`, `chrono`, `dirs`, `tauri-plugin-dialog`.

**Spec:** `.docs/specs/2026-12-25-r36tools-design.md` (FR-03, FR-06, FR-15, FR-16; adapted per user decision) and `.docs/design/2026-12-25-r36tools-design-bible.md`.

## Scope and Global Constraints

- No SD-card detection, no OS profile auto-detection, no privileged helper and no mounting in Phase 1. The user explicitly selects the library root folder; top-level directories inside it are treated as systems.
- Phase 1 is **read-only on the chosen library**: it must never create, modify, rename or delete anything inside the library folder. Only app config/log files under the app's own config/data directories are written.
- UI language is **English**. All design tokens, typography, spacing, colour semantics and accessibility rules from the Design Bible apply. No emoji in UI.
- Logs are a first-class feature: structured JSON-lines log file (`~/.local/share/r36tools/logs/r36tools.log`, rotated to `r36tools.log.1`) plus an in-app log viewer. Every Tauri command and every library operation must log start/result/error with useful details, never secrets.
- Target host: desktop Linux. App window default `1280 × 800`, minimum `960 × 640`.
- Development fixture: `/home/camilo1505/roms-r36h-dev` (disposable). Tests must create their own temporary fixtures; the real fixture test must skip cleanly if that path is absent.
- Do not touch unrelated parts of the existing design docs or implement Phase 2/other roadmap phases.

## File map

- `Cargo.toml` — root workspace (`crates/r36-core`, `src-tauri`).
- `crates/r36-core/Cargo.toml`, `src/lib.rs`, `src/error.rs`, `src/model.rs`, `src/library.rs` — inventory domain and scanner.
- `crates/r36-core/src/logs.rs` — structured JSONL logger.
- `crates/r36-core/src/settings.rs` — app paths, recent-libraries settings and atomic persistence.
- `src-tauri/src/lib.rs`, `src-tauri/src/state.rs`, `src-tauri/src/commands.rs` — thin Tauri integration.
- `src/types.ts`, `src/api.ts`, `src/format.ts`, `src/library.ts`, `src/logs.ts`, `src/main.ts` — frontend.
- `index.html`, `src/styles.css` — app shell, Library view, log sheet.
- `.docs/qa/2026-12-26-phase-1-qa.md`, `README.md` — QA guide and project documentation.

---

### Task 1: Rust workspace, core models and library inventory scanner

**Files:**
- Create: `Cargo.toml` (root workspace)
- Create: `crates/r36-core/Cargo.toml`
- Create: `crates/r36-core/src/lib.rs`
- Create: `crates/r36-core/src/error.rs`
- Create: `crates/r36-core/src/model.rs`
- Create: `crates/r36-core/src/library.rs`
- Modify: `src-tauri/Cargo.toml` (use workspace version/edition)
- Delete: `src-tauri/Cargo.lock` (workspace owns a single lockfile)

**Interfaces:**
- Produces:
  - `r36_core::{CoreError, Result}` in `error.rs`.
  - `r36_core::model::{RomFormat, RomFile, RomEntry, SystemInventory, LibraryInventory}`.
  - `r36_core::library::scan_library(root: &Path) -> Result<LibraryInventory>`.
  - `RomFormat` serializes `snake_case`: `single_file`, `cue_bin`, `gdi`, `m3u`, `chd`, `iso`, `cso`, `pbp`.
  - `LibraryInventory { root: String, name: String, scanned_at: String, systems: Vec<SystemInventory>, total_roms: usize, total_size_bytes: u64, warnings: Vec<String> }`.
  - `SystemInventory { system_id: String, name: String, rom_count: usize, warning_count: usize, roms: Vec<RomEntry> }`.
  - `RomEntry { id: String, system_id: String, primary_path: String, title: String, files: Vec<RomFile>, format: RomFormat, size_bytes: u64, incomplete: bool, missing_files: Vec<String> }`, `RomFile { path: String, size_bytes: u64 }`.
  - Paths inside the inventory are relative to the library root, `/`-separated. `id == primary_path`. `title` is the primary file stem (without extension). `files[0]` is the primary file; no duplicate paths. `size_bytes` is the sum of unique file sizes. `warning_count` is the number of incomplete ROMs in that system.
  - `scanned_at` is RFC 3339 UTC (`chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)`).

**Implementation rules:**
- Root must exist and be a directory, otherwise `CoreError::InvalidRoot` (add this variant; message `library folder not found or not a directory: {0}`).
- Top-level entries are systems. Skip files, hidden entries (starting with `.`), and any directory whose name is `bios` (case-insensitive). A top-level directory becomes a system only if it contains at least one recognized ROM file after recursive scan.
- Recursively collect files inside each system. Skip hidden directories (starting with `.`) and media/config directories named `images`, `downloaded_images`, `media`, `image`, `screenshots`, `videos`, `manuals`, `gamelists` (case-insensitive) at any depth.
- Recognized ROM extensions (case-insensitive): `zip`, `7z`, `rar`, `nes`, `sfc`, `smc`, `gb`, `gbc`, `gba`, `n64`, `z64`, `v64`, `nds`, `3ds`, `md`, `gen`, `smd`, `bin`, `pce`, `cso`, `iso`, `chd`, `pbp`, `cdi`, `cue`, `gdi`, `m3u`, `img`, `scummvm`, `easyrpg`, `wolf`, `a26`, `a52`, `a78`, `lnx`, `ngp`, `ngc`, `ws`, `wsc`, `vb`, `vec`, `int`, `col`, `bas`, `adf`, `d64`, `tap`, `t64`, `prg`, `d81`, `rom`. Everything else (`.xml`, `.txt`, `.old`, `.png`, `.dat`, `.json`, `.md`, `.py`, `.ini`, `.jar`, `.alg`, `.easyrpg` is included only for easyrpg folder as listed) is ignored.
- `RomFormat` mapping: `cue` → `CueBin`, `gdi` → `Gdi`, `m3u` → `M3u`, `chd` → `Chd`, `iso` → `Iso`, `cso` → `Cso`, `pbp` → `Pbp`, everything else → `SingleFile`.
- Multi-file grouping:
  - `.cue`: parse lines beginning with `FILE` (case-insensitive after trimming) and extract the quoted filename or first token after `FILE`; resolve relative to the cue directory. Each referenced file joins the ROM; missing referenced files set `incomplete = true` and are recorded in `missing_files`. Referenced candidate files (for example `.bin` tracks) must not also appear as standalone ROMs.
  - `.gdi`: skip the first line; for each following line take the quoted filename if present, otherwise the 5th whitespace token (index 4). Resolve relative to the gdi directory with the same missing/absorption rules.
  - `.m3u`: non-empty, non-`#` lines are paths relative to the m3u directory. An entry may reference another multi-file entry (for example `game.cue`): merge that entry's files, size, missing files and `incomplete` state, and remove the referenced entry from the final list. Referenced files that are not candidate entries are still validated for existence. Deduplicate files and missing paths; guard against cycles (a cycle marks the m3u incomplete with a warning).
  - Path resolution converts `\` to `/`, resolves `.` and `..`, and never escapes the library root; escaping references count as missing and are recorded as invalid/missing.
  - Warnings are human-readable strings like `Incomplete ROM: psx/broken.cue (missing: psx/missing.bin)`.
- Sort systems by `system_id` ascending; sort ROMs within a system by `title` case-insensitively then `primary_path`. `total_roms` is the sum of systems' `rom_count`; `total_size_bytes` is the sum of ROM sizes.
- `name` is the root folder's file name (fallback to full path if none).
- Friendly display names for known folder ids: `gba` → `Game Boy Advance`, `gb` → `Game Boy`, `gbc` → `Game Boy Color`, `nes` → `Nintendo Entertainment System`, `famicom` → `Famicom`, `snes` → `Super Nintendo`, `sfc` → `Super Famicom`, `n64` → `Nintendo 64`, `nds` → `Nintendo DS`, `psp` → `PlayStation Portable`, `psx` → `PlayStation`, `megadrive` → `Mega Drive`, `mastersystem` → `Master System`, `gamegear` → `Game Gear`, `gameandwatch` → `Game & Watch`, `atari5200` → `Atari 5200`, `atari7800` → `Atari 7800`, `atarilynx` → `Atari Lynx`, `cps1` → `CAPCOM CPS1`, `cps2` → `CAPCOM CPS2`, `cps3` → `CAPCOM CPS3`, `dreamcast` → `Dreamcast`, `mame` → `MAME`, `neogeo` → `Neo Geo`, `pcengine` → `PC Engine`, `ngp` → `Neo Geo Pocket`, `ngpc` → `Neo Geo Pocket Color`, `scummvm` → `ScummVM`, `easyrpg` → `EasyRPG`, `wolf` → `Wolfenstein 3D`, `genh` → `Genesis Hacks`. For other ids, use the folder id unchanged.

**Tests** (in `crates/r36-core/tests/library.rs`, using `tempfile`):
- Fixture with systems `gba` (`alpha.gba`, `beta.zip`, `notes.txt`), `psx` (`game.cue` + `game (Track 1).bin` + `game (Track 2).bin`, `broken.cue` referencing `missing.bin`, `disc.chd`, `pack.m3u` referencing `game.cue` and `disc.chd`), `megadrive` (`genesis.bin`), `bios/scph5501.bin`, `.hidden/rom.gba`, and `gba/downloaded_images/cover.png`.
  - Assert systems are `gba`, `megadrive`, `psx` (sorted, no `bios`, no hidden), friendly names, counts: gba 2, megadrive 1, psx 2 (`pack.m3u` absorbs `game.cue` and `disc.chd`), `pack.m3u` files include `psx/pack.m3u`, `psx/game.cue`, both bin tracks and `psx/disc.chd`; `game` entry is not present separately; `broken` has `incomplete == true` and `missing_files` contains `psx/missing.bin`; warning_count for psx equals 2 (broken + pack cycle/missing if applicable; adapt assertion to exactly the incomplete entries); `genesis.bin` remains standalone; media/notes/bios excluded; total sizes equal sum of unique files; `id == primary_path`; `root`, `name`, `scanned_at` non-empty/expected.
- A second test with `broken.cue` only and `pack.m3u` referencing it ensures incomplete propagation, missing paths deduplicated, and root path expected counts are asserted instead of assuming fixture specifics.
- A test with a non-existent root and a root that is a file returns `CoreError::InvalidRoot`.
- Keep assertions exact and deterministic (do not depend on file creation order).

**Steps:**
- [ ] Write tests first and run `cargo test -p r36-core --test library` to confirm failure (workspace/crate missing).
- [ ] Create workspace, crate, error/model/library modules and make tests pass.
- [ ] Run `cargo test -p r36-core` and `cargo check -p r36tools` (remove stale `src-tauri/Cargo.lock`).
- [ ] Commit: `feat(core): add local ROM library inventory scanner`

---

### Task 2: Structured logger and settings persistence in core

**Files:**
- Create: `crates/r36-core/src/logs.rs`
- Create: `crates/r36-core/src/settings.rs`
- Modify: `crates/r36-core/Cargo.toml` (add `dirs = "6"`)
- Modify: `crates/r36-core/src/lib.rs` (export `logs`, `settings`)

**Interfaces:**
- `logs.rs`:
  - `#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "snake_case")] pub enum LogLevel { Debug, Info, Warn, Error }`.
  - `LogEntry { timestamp: String, level: LogLevel, category: String, message: String, details: Option<String> }` (`Clone + Debug + PartialEq + Eq + Serialize + Deserialize`).
  - `pub struct Logger` with:
    - `pub fn new(log_dir: impl Into<PathBuf>, max_bytes: u64) -> Result<Self>` (creates dir).
    - `pub fn log(&self, level: LogLevel, category: &str, message: &str, details: Option<&str>)` (never panics; I/O errors are swallowed after best effort).
    - `pub fn debug/info/warn/error(&self, category: &str, message: &str, details: Option<&str>)`.
    - `pub fn read_recent(&self, limit: usize) -> Result<Vec<LogEntry>>` (oldest → newest, malformed lines skipped, reads rotated + current file).
    - `pub fn current_path(&self) -> PathBuf`.
  - Format: each log entry is one JSON object line appended to `r36tools.log` (`timestamp` RFC 3339 UTC). Use a `Mutex` to serialize writes. Before writing, if current file size ≥ `max_bytes`, remove `r36tools.log.1` if present and rename `r36tools.log` → `r36tools.log.1`. Append and flush. Create directory recursively.
- `settings.rs`:
  - `#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)] pub struct AppSettings { pub recent_libraries: Vec<RecentLibrary> }`.
  - `RecentLibrary { pub path: String, pub name: String, pub last_opened: String }`.
  - `impl AppSettings { pub fn remember_library(&mut self, path: &str, name: &str, last_opened: &str) }`: remove existing entry with same path, insert at front, truncate to 8 entries.
  - `pub struct SettingsStore { path: PathBuf }` with `new(path)`, `load(&self) -> Result<AppSettings>` (missing file → default; invalid JSON → `CoreError::InvalidData`), `save(&self, settings: &AppSettings) -> Result<()>` (create parent dirs; write pretty JSON to `settings.json.tmp` in same dir, then rename over target; clean temp on error).
  - `#[derive(Debug, Clone)] pub struct AppPaths { pub config_dir: PathBuf, pub data_dir: PathBuf }` with `discover()`, `from_dirs(config_dir, data_dir)`, `settings_file()`, `log_dir()`. `discover()` uses `dirs::config_dir()` + `r36tools` and `dirs::data_local_dir()` + `r36tools`, falling back to `.config/r36tools` and `.local/share/r36tools`.
- `lib.rs` re-exports `CoreError`, `Result` and declares `pub mod error; pub mod model; pub mod library; pub mod logs; pub mod settings;`.

**Tests** (inline `#[cfg(test)]` in each module):
- `logs`: write debug/info/warn/error entries and read them back with fields intact and chronological order; `read_recent(2)` returns last two; rotation with `max_bytes = 80` creates `r36tools.log.1` and preserves readable entries across rotation; malformed lines in log file are skipped; empty/missing log file returns empty vec; details `None` roundtrips.
- `settings`: missing file → default; save/load roundtrip; `remember_library` dedups/reorders/caps at 8; corrupted JSON returns `CoreError::InvalidData`; no `.tmp` file remains after save; `AppPaths::from_dirs` paths are correct.
- Run `cargo test -p r36-core` and commit: `feat(core): add structured logger and settings persistence`

---

### Task 3: Tauri commands, dialog plugin and app state

**Files:**
- Modify: `src-tauri/Cargo.toml` (add `r36-core = { path = "../crates/r36-core" }`, `tauri-plugin-dialog = "2"`, workspace version/edition)
- Modify: `src-tauri/src/lib.rs`
- Create: `src-tauri/src/state.rs`
- Create: `src-tauri/src/commands.rs`
- Modify: `package.json` + `package-lock.json` (add `@tauri-apps/plugin-dialog` dependency; run `npm install`)
- Modify: `src-tauri/capabilities/default.json` (add `"dialog:default"`)

**Interfaces:**
- `state.rs`: `#[derive(Clone)] pub struct AppState { pub paths: AppPaths, pub logger: Arc<Logger>, pub settings: SettingsStore }`. Construct in `lib.rs` setup: `AppPaths::discover()`, `Logger::new(paths.log_dir(), 5 * 1024 * 1024)` (if creation fails, fall back to `std::env::temp_dir().join("r36tools/logs")` and log that; only panic if both fail), `SettingsStore::new(paths.settings_file())`. Log `info` category `app` message `R36Tools started`, details version + config/data dirs. Register `tauri_plugin_dialog::init()` and keep opener plugin.
- `commands.rs` commands (all errors returned as human-readable `String`; log through `state.logger`):
  - `#[tauri::command] pub fn get_settings(state: State<'_, AppState>) -> AppSettings`: load; on load error log `warn` and return `AppSettings::default()`; log `debug` recent count.
  - `#[tauri::command] pub async fn open_library(path: String, state: State<'_, AppState>) -> Result<LibraryInventory, String>`: trim/validate non-empty; clone state; measure `Instant::now()`; log `info` category `library` `Opening library` details path; run `scan_library` inside `tauri::async_runtime::spawn_blocking`; on success log `info` `Library opened` details `systems=N roms=N incomplete=N bytes=N duration_ms=N`; load settings (warn on error), `remember_library(&inventory.root, &inventory.name, &now_rfc3339)`, save (warn on failure, do not fail command); return inventory. On scan error or join error log `error` `Failed to open library` with path + error and return `Err(message)`. Must never write inside the library folder.
  - `#[tauri::command] pub fn get_logs(limit: Option<usize>, state: State<'_, AppState>) -> Result<LogSnapshot, String>`: clamp limit to `1..=2000`, default 500; `LogSnapshot { path: String, entries: Vec<LogEntry> }` (`Serialize`); return `read_recent`. Do not log inside this command (avoid log polling noise).
  - `#[tauri::command] pub fn log_event(level: LogLevel, category: String, message: String, details: Option<String>, state: State<'_, AppState>)`: truncate category to 64 chars and message to 500, details to 8000; write through logger. Return `Result<(), String>` always Ok.
  - `LogSnapshot` lives in `commands.rs` (or `logs.rs` re-export) with `path: String, entries: Vec<LogEntry>`.
- `lib.rs` `run()` uses `.manage(state)` and `generate_handler![get_settings, open_library, get_logs, log_event]`; remove `greet`.
- Frontend dependency must be installed so `import { open } from "@tauri-apps/plugin-dialog"` resolves in Vite.

**Verification:**
- `cargo test --workspace` (core tests + compile of Tauri crate).
- `cargo check -p r36tools` and `npm run build` still succeed after npm install (frontend build may still be old static UI at this task).
- Add at least one unit test in `commands.rs` for the pure limit-clamping/log truncation helper if extracted (optional but preferred); no Tauri runtime test required.
- Commit: `feat(tauri): wire library scanner, settings and logs commands`

---

### Task 4: Frontend API, app shell and Library view

**Files:**
- Create: `src/types.ts`, `src/api.ts`, `src/format.ts`, `src/library.ts`
- Modify: `src/main.ts`
- Rewrite: `index.html` (app shell + icon sprite; keep fonts/preload/design tokens)
- Rewrite: `src/styles.css` (keep token/font definitions at top; replace static Devices styles with shell + Library + logs sheet compatible styles; logs sheet styling can be completed in Task 5)
- Modify: `tsconfig.json` only if needed (must stay strict)

**Interfaces:**
- `types.ts`: mirrors backend JSON (`LibraryInventory`, `SystemInventory`, `RomEntry`, `RomFile`, `RomFormat`, `AppSettings`, `RecentLibrary`, `LogLevel`, `LogEntry`, `LogSnapshot`) using snake_case field names matching Rust serialization.
- `api.ts`:
  - `chooseLibraryFolder(): Promise<string | null>` using `@tauri-apps/plugin-dialog` `open({ directory: true, multiple: false, title: "Choose ROM library folder" })`; returns null on cancel.
  - `openLibrary(path: string): Promise<LibraryInventory>` → `invoke("open_library", { path })`.
  - `getSettings(): Promise<AppSettings>` → `invoke("get_settings")`.
  - `getLogs(limit?: number): Promise<LogSnapshot>` → `invoke("get_logs", { limit })`.
  - `logEvent(level: LogLevel, category: string, message: string, details?: string): Promise<void>` → invoke and swallow transport failures (never break UI if logging fails).
  - `errorMessage(error: unknown): string` normalizes string/Error/object into readable text.
- `format.ts`: `formatBytes`, `formatCount`, `formatDateTime` (local `DD Mon YYYY · HH:mm`), `formatClock` (local `HH:mm:ss`), `formatFormatLabel(RomFormat)`, `fileExtension(path)`, `formatSystemTag(systemId)` (uppercase for mono tag).
- `library.ts`: cohesive Library view module; exact internal structure up to implementer, but must expose something equivalent to:
  - `createLibraryView(root: HTMLElement, deps: { chooseFolder(): Promise<string|null>; openLibrary(path: string): Promise<LibraryInventory>; getSettings(): Promise<AppSettings>; log(level, category, message, details?): void; onStatus(text: string): void; onLibraryChanged(inv: LibraryInventory|null): void; })`
  - methods `init()`, `reload()`, `destroy()` and state: `inventory`, `recent`, `selectedSystem` (`"all"` or id), `search`, `formatFilter` (`"all"` or format), `statusFilter` (`"all"|"incomplete"`), `selectedRomId`, `expandedRomId`, `loading`, `error`.
- `main.ts`: initializes app shell status elements and mounts Library view; wires header context chip, status bar, recent settings; logs UI-level events (`ui` category): choosing/cancelled folder dialog, manual open, reload. No `console.log` spam; use `logEvent`.

**Required Library UI behavior:**
- App shell per Design Bible: header (brand mark + wordmark, current library context chip, `Logs` button can be wired in Task 5), 76px test-pad rail with Library active and other pads disabled/“Available in a later phase”, main content, 28px status bar, toast region, icon sprite extended with custom 24px 1.5-stroke icons (`folder`, `search`, `close`, `alert`, `info`, `file`, `rom`/disc, `chevron-down`, `chevron-right`, `refresh`, `copy`, `logs`).
- Empty state when no library: panel with `rom` icon, `No library selected`, guidance, primary `Choose folder` (native picker), secondary disclosure `Enter path manually` revealing mono input + `Open` button (useful for QA/power users), and recent libraries list (`Recent libraries`) where each entry shows name + path and opens on click. If a recent path fails, show error and keep list.
- Loading state: page header/status `Loading library…`, skeleton/status panel with spinner or reduced-motion-safe indicator, controls disabled; errors shown as danger callout with message + `Choose folder`/`Try again`, never unhandled rejection.
- Loaded library page header: eyebrow `LIBRARY / LOCAL FOLDER`, title `Library`, metadata line with path, system count, ROM count, total size, loaded time; actions `Choose folder` secondary and refresh icon button (`Reload library` with aria-label/title). Context chip shows library name and root path tooltip.
- Layout: left systems sidebar (~208px: `All` with total count + systems with counts and warning indicators), centre toolbar + virtualized table, right detail pane 360px. At compact widths (`<1120px`) detail pane becomes a right overlay sheet with close button and sidebar collapses into a `System: All` select in toolbar (or equivalent responsive layout that keeps all actions reachable at 960px). No page-level horizontal scroll.
- Toolbar: search field (leading icon, clear button, 150ms debounce, case-insensitive match on title and files' names), format select, status select (`All statuses` / `Incomplete only`), result count `X of Y ROMs`; empty filter result state `No ROMs match these filters.` + `Clear filters`; no-ROMs-in-library state.
- ROM table columns: Name (with disclosure button `▸/▾` for multi-file ROMs, accessible label + `aria-expanded`), Format, Size right-aligned mono, Files right-aligned mono, Status (warning chip icon+`Incomplete` only when incomplete). No checkboxes required in Phase 1.
- Virtualize tables with >500 rows: only render visible rows plus overscan using fixed 32px rows and variable expanded-row offset; preserve header, scroll, and keyboard focus. With the dev fixture (~10k ROMs) scrolling/filtering must stay smooth.
- Row selection: single selection, selected row gets selection background, 2px amber leading rule and `aria-selected="true"`; selecting updates detail pane without animation. Initial no selection; detail pane shows instruction `Select a ROM to see its files and hashes.` with icon.
- Detail pane sections: header title + system tag + format; `Overview` definition list (System, Format, Size, Files, Incomplete yes/no), yellow callout if incomplete with missing paths in mono; `Files` list of each file path + size (mono, wrap anywhere); `Hashes` rows CRC32, MD5, SHA-1 with `Not calculated` in mono/secondary. Full relative path visible.
- Keyboard: `/` focuses search when not already typing; `Up`/`Down` move selection through visible filtered ROMs and scroll into view; `Esc` clears search if focused else clears selection; `Space`/`Enter` on disclosure toggles expansion; table rows focusable/selectable via click.
- Accessibility: semantic table with `<caption class="sr-only">`, `aria-selected`, buttons have visible labels or `aria-label` + title, status messages in `aria-live="polite"`, focus rings visible, no emoji, sentence case. Respect `prefers-reduced-motion: reduce`.
- Light theme tokens from existing CSS can remain; default `data-theme="dark"`. Keep fonts locally bundled.

**Verification:**
- `npm run build` passes strict TypeScript and Vite build.
- Run the app with the dev fixture and verify empty state, manual/native selection of `/home/camilo1505/roms-r36h-dev`, systems list, search/filter, incomplete handling, detail pane, keyboard navigation, reload, recent libraries persistence (restart or simulate). Controller will additionally run the Tauri app and capture evidence.
- Commit: `feat(ui): add local library view with filters, details and virtualization`

---

### Task 5: In-app log viewer and UI instrumentation

**Files:**
- Create: `src/logs.ts`
- Modify: `index.html` (logs button/status bar item + log sheet markup + backdrop)
- Modify: `src/styles.css` (log sheet, log rows, level chips, toolbar, responsive overlay)
- Modify: `src/main.ts` (wire logs panel, status bar log state, UI event logging)
- Possibly modify: `src/api.ts` only if needed

**Interfaces:**
- `logs.ts`: `createLogsPanel(container: HTMLElement, deps: { getLogs(limit?: number): Promise<LogSnapshot>; log(level, category, message, details?): void; onOpenChange?(open: boolean): void })` with methods `open()`, `close()`, `isOpen()`, `refresh()`, `destroy()`.
- Status bar: left `Local library · <path or No library>`, centre task/status text, right app version `v0.1.0` + `Logs` button (icon + label, or icon button with accessible name/tooltip; keep visible text `Logs` to satisfy design). Header can also expose logs button if helpful; ensure one obvious trigger.
- Log sheet: right side sheet 480px (full width minus margins on narrow), backdrop `--color-overlay`, `role="dialog" aria-modal="true" aria-labelledby`, chamfer top-right 12px, semi-transparent? solid `--color-bg-raised`; header `Application logs` + close icon button; subtitle shows log file path in mono with `Copy path` icon button (clipboard with fallback); toolbar: level filter select/segmented (`All`, `Debug`, `Info`, `Warn`, `Error`), refresh icon button, optional auto-refresh toggle (default on while open, every 3s, stop when closed); list max 500 entries newest first, each row: timestamp local `HH:mm:ss` mono, level chip semantic tone (debug neutral, info blue, warn yellow, error coral), category mono, message, optional details disclosure `<details>` with pre-wrap mono text; empty state `No log entries yet.`; loading/error inline callout.
- Behavior: opening panel fetches logs and logs `debug`/`ui` `Logs panel opened`? Do NOT log every poll/refresh click at info (avoid noise); log opening/closing at `debug` only. Focus moves into sheet on open, `Esc` closes, backdrop click closes, focus restored to trigger. Auto-refresh only refreshes list and preserves filter/scroll position (or keeps near top); no flicker.
- Instrument UI: main.ts wraps severe errors from library operations with `logEvent("error", "ui", ...)`; `logs.ts` logs copy failures only at debug? Avoid recursive noise. Ensure library backend logs also appear in panel via `get_logs`.
- Review visual quality against Design Bible: tokens only (no raw hex outside token definitions), no gradients/shadows except allowed float shadow, chamfer, focus rings, disabled states not opacity-only.

**Verification:**
- `npm run build` passes.
- Run app against fixture, open Logs, verify entries include app start, opening library completion summary and duration, filter levels, refresh/auto-update, copy path, Escape/backdrop close, focus restore; verify log file exists under `~/.local/share/r36tools/logs/r36tools.log` and lines are valid JSON.
- Commit: `feat(ui): add in-app application log viewer and UI logging`

---

### Task 6: Documentation, QA guide and end-to-end verification

**Files:**
- Create: `.docs/qa/2026-12-26-phase-1-qa.md`
- Modify: `README.md`

**Content:**
- README: update project structure (core crate, Tauri commands, frontend modules), how to run (`npm install`, `npm run tauri dev`), how to choose a library folder, log file location/rotation, config location (`~/.config/r36tools/settings.json`), dev fixture mention, test commands.
- QA guide: prerequisites, commands to run tests/app, QA checklist covering:
  1. Empty state and native folder picker; cancel leaves state unchanged.
  2. Select `/home/camilo1505/roms-r36h-dev`; summary counts match backend log (`systems`, `roms`, bytes) and library remains unmodified.
  3. Systems sidebar counts/filtering; `psx` shows CHD/PBP entries and formats; `megadrive` `.bin` ROMs; `bios`/media folders not listed.
  4. Search (title + referenced file names), format/status filters, clear filters, keyboard shortcuts, row selection/detail pane, multi-file expansion, virtualized scrolling with >500 rows.
  5. Reload and recent libraries persistence across app restart; corrupted/missing path error handling.
  6. Logs button/panel: entries present, filters, auto-refresh, copy path, close/Esc/focus; log file JSON lines and rotation behavior (optional unit test reference).
  7. Scope notes: read-only library, no scanning/detection, no write operations yet.
- Final verification commands/results recorded by controller: `cargo test --workspace`, `npm run build`, app launch against fixture with screenshot + log evidence, log file inspection. No screenshots committed to repo.
- Commit: `docs: add phase 1 QA guide and usage documentation`
