# R36Tools

Desktop application for R36Tools built with **Rust** and **Tauri 2**, using a **TypeScript** and **Vite** frontend.

Phase 1 lets you choose a local ROM library folder, browse its systems and ROMs read-only in the Library view, and inspect structured application logs both in-app and on disk.

Phase 2 adds metadata from the public **LaunchBox Games Database**: download the database in the Settings view (no account, password or API key required), fetch metadata for a ROM, review the proposed `gamelist.xml` fields and media before applying anything, and apply changes to the library while preserving your existing fields, values and media files. Phase 2 writes metadata and images only.

Phase 3 adds ROMs to the chosen library: use **Add ROMs** (native file picker) or drag files onto the dropzone. R36Tools classifies each file by system — first from LaunchBox SQL index filename/title clues when the database is available, otherwise by content/extension — and detects name and content (SHA-256) duplicates. The read-only review shows a per-item metadata preview (proposed `gamelist.xml` fields and media), lets you change the target system for any addable item, and defaults every conflict to **Skip**; you can explicitly choose **Rename** or **Replace** per item. Nothing is written until you confirm. Confirmed operations run one at a time in a serialized queue with progress, cancellation and a finished list. Files are copied to hidden temporary paths on the same filesystem and renamed into place only when complete; matched metadata is then applied through the safe Phase 2 flow (backup, staging and rollback), and every step is logged under the `add` and `queue` categories.

Phase 4 adds safe Trash, restore, persistent History and Undo. Selecting one or more ROMs in the Library (row checkboxes, detail action or the `Delete` key) and confirming **Move to Trash** moves the complete ROM item — all files of a `.cue`/`.gdi`/`.m3u` set plus the media files referenced by its `gamelist.xml` entry — into `<library>/.r36tools/trash/<trash-id>/` with a portable `manifest.json`, removes its exact `<game>` entry from `gamelist.xml` (with a backup), and leaves media shared by another ROM in place with a warning. **History and trash** (`Ctrl+4`) lists every operation in persistent SQLite history, including Phase 3 Add ROMs and Phase 2 Apply metadata audit entries; the **Trash** tab restores items to their original paths without ever overwriting (occupied paths show a Cancel-only conflict dialog) and permanently deletes individual items or all Trash only after an explicit acknowledgement. Undo is validated for Trash, Restore and Add ROMs (not Replace, permanent deletion or Empty trash), is rejected with an explanation if files or `gamelist.xml` changed, and is recorded in History itself. All writes run through the same serialized queue and log under the `trash` and `history` categories.

Phases 5–7 (DAT rename, multi-disc/CHD conversion and polish) are not implemented yet. There is still no SD card or device detection.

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

# Run backend/core tests (scanner, logger, settings, LaunchBox client/index,
# gamelist/metadata plan/apply, add-ROMs classification/plan/execute, queue,
# trash/history/undo, Phase 4 lifecycle, command helpers)
cargo test --workspace

# Build the desktop application bundle
npm run tauri build
```

`cargo test -p r36-core` runs the core crate tests on their own. The scanner, LaunchBox and metadata tests create temporary fixtures and use a fake HTTP transport and clock; they do not need the dev fixture, the real LaunchBox archive or any network access. The metadata tests build their own temporary LaunchBox archives.

## Choosing a library

- On first launch, use **Choose folder** in the empty state (native directory picker) or expand **Enter path manually** to type a folder path and press `Enter` / click **Open**. Cancelling the native picker leaves the current state unchanged.
- Top-level directories inside the chosen folder are treated as systems. `bios`, hidden entries, media/config directories (`images`, `downloaded_images`, `media`, `image`, `screenshots`, `videos`, `manuals`, `gamelists`) and unsupported extensions are skipped.
- The Library view stays **read-only for browsing**. Inside a chosen library, R36Tools writes only:

- the LaunchBox metadata writes described below (`<system>/gamelist.xml`, `<system>/images/*` and `<root>/.r36tools/backups/metadata-*/gamelist.xml`), including metadata applied after Add ROMs copies its files;
- added ROM files under `<system>/...` (new files, renamed copies, or explicit replacements), and only after you review the preview and confirm it in the Add ROMs dialog. An explicit **Replace** overwrites only the destination file you chose for that item. Add and Rename never overwrite an existing destination (destinations are re-checked before commit). Temporary files are removed when an operation is cancelled or fails, and a failed item is rolled back. If metadata application fails after the ROM copy, the copied ROMs stay in the library and the operation is marked **Failed** with the metadata error;
- Trash, restore, permanent delete and undo writes, only after confirmation: moving a ROM item relocates its files and referenced media to `<root>/.r36tools/trash/<trash-id>/files/...`, writes a portable `manifest.json` beside them, removes its `<game>` entry from `<system>/gamelist.xml` and backs up the original under `<root>/.r36tools/backups/trash/<op-id>/<system>/gamelist.xml`. Restore returns the files/media to their original paths, reinserts the recorded `<game>` entry and backs up the current gamelist under `<root>/.r36tools/backups/restore/<op-id>/<system>/gamelist.xml`, then removes the trash item directory. Permanent delete and Empty trash remove only `<root>/.r36tools/trash/<trash-id>/` directories. Undo performs the validated inverse operation and creates/removes Trash items as appropriate.

Planning an add, Trash, Restore, delete or undo never writes anything. Nothing else is created, modified, renamed or deleted. No videos are downloaded (LaunchBox `VideoURL` is an external YouTube link, not local media), and there are no `<system>/videos/*` writes; existing video files in a library are simply left untouched.
- Successfully opened libraries are saved to **Recent libraries** (most recent first, deduplicated, up to 8 entries) and can be reopened from the empty state after an app restart. A failed open shows an error and keeps the recent list visible.
- In the Library view:
  - Sidebar/system select filters by system (falls back to a toolbar `System:` select at narrow widths).
  - Search matches ROM titles and referenced file names; format and status filters (including `Incomplete only`) can be combined, and **Clear filters** resets them.
  - Keyboard: `/` focuses search, `Up`/`Down` moves selection, `Esc` clears search or selection, `Enter`/`Space` toggles multi-file expansion.
  - Selecting a row opens the detail pane in priority order: fixed-height artwork carousel (cover art, title screen, screenshot, logo; images scale inside the fixed frame with `object-fit: contain`, placeholder when no image file exists), Metadata (no redundant `In gamelist.xml` chip; readable release date, justified description clamped to 5 lines with `Show more`, media paths only in the carousel), Overview (Size, Files, Incomplete) and a collapsed `Files and hashes` technical section. The header under the title shows console tag, star rating (one star + 0–5 number; color tiers; gray star + `—` when missing), and format icon + file count with tooltip (`Single file (1 file)`, `CUE/BIN (3 files)`, etc.). Metadata-apply confirmation appears as a bottom-right snackbar/toast instead of a persistent inline callout. Table scroll is preserved when selecting a row, and arrow-key selection scrolls the list to follow the chosen ROM.
  - Tables are virtualized for large libraries (>500 rows).
- **Logs** in the header and status bar opens the in-app log viewer (level filter, refresh, auto-refresh every 3 s, copy path, newest first, `Esc`/backdrop/close button to dismiss).

## Adding ROMs

Add ROMs is available from the Library view once a library is open (primary **Add ROMs** button, or the dropzone strip below the page header). Keyboard users can reach the same flow through the button; drag & drop uses the operating system's file drop.

### Flow

1. **Add ROMs** opens the native file picker (multi-select). Cancelling leaves the library unchanged and is logged under `ui`.
2. Dropping files onto the dropzone highlights it while dragging and, on drop, plans the additions. Selecting or dropping files only builds a read-only preview; no file is written before you confirm.
3. The **Add N ROMs** review dialog (`role="dialog"`, `aria-modal`) shows a summary of items, files, required space, free space and conflicts. Items are split into **Needs a decision** and **Ready to add**.
4. Each addable item has a **Target system** select and, when LaunchBox matches it, an expandable metadata preview (game name, confidence/doubtful flag, proposed fields and media downloads). Choosing a system re-plans read-only and keeps the conflict choices of unchanged items.
5. Press **Add ROMs** in the dialog to confirm. The operation is queued, the app switches to the **Queue** view and the copy starts; matched metadata is applied after the ROM files are committed. **Cancel** or `Esc` closes the dialog with the library unchanged.

### Classification

When the LaunchBox SQL index (`~/.cache/r36tools/launchbox/index.sqlite`) is available, classification first queries it with the loaded file name/title clues (`files_map` exact filename/title, then `games`/`alternate_names` exact or normalized names). A unique platform match is used with the reason `LaunchBox filename match: <platform>`. When multiple platforms match, R36Tools inspects the file content (zip entries, `.cue`/`.gdi`/`.m3u` contents or direct extension) to disambiguate and marks the item ambiguous for review. If there are no SQL clues or the database/index is missing or unreadable, classification falls back to the extension/content table below without failing planning:

| Input | Target system |
|---|---|
| `gba` | `gba` |
| `gb` / `gbc` | `gb` / `gbc` |
| `nes` | `nes` |
| `fds` | `famicom` |
| `sfc` / `smc` | `snes` (or `sfc` when only `sfc` exists in the library) |
| `n64` / `z64` / `v64` | `n64` |
| `nds` / `3ds` | `nds` / `3ds` |
| `md` / `gen` / `smd` | `megadrive` |
| `pce` | `pcengine` |
| `pbp` / `chd` / `cue` | `psx` |
| `cso` | `psp` |
| `gdi` / `cdi` | `dreamcast` |
| `iso` | `psx` or `dreamcast` (ambiguous) |
| `bin` | `megadrive`, `psx` or `dreamcast` (ambiguous) |
| `a26` / `a52` / `a78` / `lnx` | `atari2600` / `atari5200` / `atari7800` / `atarilynx` |
| `ngp` / `ngc` / `ws` / `wsc` / `vb` / `vec` | `ngp` / `ngpc` / `wonderswan` or `wonderswancolor` / `virtualboy` / `vectrex` |
| `rom` / `7z` / `rar` | `mame` |
| `scummvm` / `easyrpg` / `wolf` | `scummvm` / `easyrpg` / `wolf` |

- A candidate system that already exists in the library is preferred. Ambiguous extensions show the suggested system and can be changed.
- A `.zip` is inspected by entry name: a single recognizable ROM extension inside (for example `.gba`) classifies it. Archives whose contents do not identify a system are marked **ambiguous** and must be assigned a target system.
- Every addable item (ready, ambiguous, conflicting or unknown) shows a **Target system** select. Its options include all consoles from the SQL index mapped through a comprehensive 190-platform LaunchBox→ES/R36 table (197 option ids including library aliases on the recorded fixture), plus any existing library systems; when the database is missing it falls back to the full static LaunchBox catalog. Choosing a system re-plans the preview read-only and keeps the conflict choices of items that did not change.
- Unsupported extensions, missing source files and missing `.cue`/`.gdi`/`.m3u` references are blocked with a message and cannot be added.
- When LaunchBox has a match for the chosen system, the plan includes a metadata preview: matched game name, confidence (with a **Doubtful match — review** note when applicable), proposed `gamelist.xml` fields and image downloads. The review row shows `Metadata: <game> · <N> fields · <M> media` and expandable details of fields, media targets (`./images/...`) and warnings. Existing fields and media are preserved; planning stays read-only.
- On confirmation, R36Tools copies the ROM files first and then applies matched metadata through the safe Phase 2 apply flow (`gamelist.xml` + images with backup, staging and rollback). If metadata application fails, the copied ROMs remain but the operation is marked **Failed** with a clear `ROMs were added, but metadata could not be applied: …` error. The finished row and success toast include metadata counts when fields or media were applied. Missing LaunchBox data simply produces no metadata without failing the add.
- Multi-file sets (`.cue` + `.bin`, `.gdi` + tracks, `.m3u` + referenced discs) are added as one item with their references; they are copied unchanged, not converted.
- The system folder (top-level directory) is created only when the operation runs, never during planning.

### Duplicates and conflicts

- **Name conflict:** the destination (`<system>/<file>`) already exists in the library or is claimed by another selected item.
- **Hash conflict:** the same content already exists in the library, or appears twice in the same selection (`Duplicate of <path>`). Only existing files of the same size are hashed, so large libraries are not fully hashed.
- Every conflict defaults to **Skip**. Choose per item:
  - **Skip** (default): nothing is written for that item.
  - **Rename**: the copy is written as `name (1).ext` (or the smallest free `(n)`); the preview shows the proposed path. For `.cue`, `.gdi` and `.m3u` sets, the text references are rewritten to the renamed files. If all suffixes up to `(10000)` are occupied, planning/execution fails with a friendly `Could not find a free name for <file>.` error instead of reusing the base name; if a renamed target becomes occupied before execution, the next free suffix is chosen and Add/Rename final destinations are re-checked before commit.
  - **Replace**: overwrites the existing destination. The item shows a coral **Overwrites existing file** warning. The original is kept only as a temporary backup until the operation finishes, so a failure restores it.
- Ready items are selected by default. Unselected items are not written.
- If the selected files need more space than the library has free, the confirm button is disabled with a danger callout.

### Queue

- Confirmed operations are serialized: one runs at a time, and later ones wait.
- The **Queue** view (rail pad, `Ctrl+3`) shows:
  - **Running**: title, library path, operation id, a determinate progress bar with percent, item and byte counts, and the current file. **Stop operation** opens a confirmation whose default button is **Keep running**. Confirming stops the copy, removes its temporary files and keeps items that were already added.
  - **Waiting**: queued operations with **Remove**, which dequeues an operation that has not started.
  - **Finished**: the last 20 operations from this session with a result chip (**Completed**, **Cancelled**, **Failed**, **Partially completed**), counts or the error message, metadata counts when fields/media were applied (`metadata: <fields> fields, <media> media`), and **Dismiss**. This in-memory list is separate from persistent History, which records operations across restarts.
  - An empty state with **Go to Library** when nothing is running or waiting.
- The rail badge shows the number of active and waiting operations, and the status bar shows progress such as `Adding ROMs · 42%`.
- After a successful operation the library reloads to show the new ROMs, metadata or Trash changes, and the success toast includes counts. Queued operations do not survive an app restart; finished operations are persisted in History.

## Trash, restore, history and undo

### Moving ROMs to Trash

- In the Library, select one or more ROMs with the row checkboxes (the header checkbox selects all visible/filtered rows; `Shift+click` selects a range and `Space` toggles the focused row). The selection toolbar shows `N selected` with **Move to Trash** and **Clear selection**.
- The selected ROM's detail pane also has **Move to Trash**, and pressing `Delete` with a selection opens the bulk Trash plan. `Esc` clears the selection.
- The confirmation dialog is a read-only preview: it lists the complete item files, media counts, paths, size and any blocked items/warnings. Nothing is written until you confirm **Move to Trash**; **Cancel** is focused by default and closes without writing.
- A Trash item is the complete ROM item: all scanner files (including `.cue`/`.gdi`/`.m3u` references) plus all existing media referenced by its `gamelist.xml` entry. Incomplete multi-file ROMs are blocked. Media shared with another remaining ROM stays in place with a warning; escaping paths and symlinks are skipped/blocked.
- Trash items live under `<library>/.r36tools/trash/<trash-id>/files/<library-relative-path>` with a portable schema-v1 `manifest.json` next to them (original path, system, title, format, type, size, date, operation id, SHA-256 hashes and the exact `<game>` XML). The manifest uses library/trash-relative paths, so the library and Trash can be restored on another PC with the same layout.
- Moving to Trash removes the ROM's `<game>` entry from `<system>/gamelist.xml` after backing it up under `.r36tools/backups/trash/<op-id>/<system>/gamelist.xml`; unknown XML and unrelated entries are preserved.

### Restore, permanent delete and Empty trash

- The **History and trash** view (`Ctrl+4` or the History rail pad) has tabs **History (n)** and **Trash (n)**. Trash rows are expandable to show every file, media count and operation id.
- **Restore** moves the item back to its original paths only if they are free; R36Tools never overwrites. If any original path is occupied, a conflict dialog shows the occupied path(s), explains that restore will not overwrite, and offers **Cancel only**.
- Free restore returns all files and media byte-identically, reinserts the stored `<game>` entry into `gamelist.xml` (preserving unrelated content and keeping a manually re-added entry with a warning), writes a restore backup under `.r36tools/backups/restore/<op-id>/<system>/gamelist.xml`, removes the Trash item and refreshes the Library.
- **Delete permanently** and **Empty trash** are irreversible. Both require a destructive confirmation with an exact file/size summary, the warning `This action cannot be undone.`, **Cancel** focused by default, and an acknowledgement checkbox that must be checked before **Delete permanently** becomes enabled. They delete only Trash item directories, never library files.

### Persistent history and undo

- Every queued operation (Add ROMs, Move to Trash, Restore, Delete permanently, Empty trash, Undo) is recorded in SQLite at `~/.local/share/r36tools/r36tools.db` (schema version 1 with `schema_migrations` and `PRAGMA user_version`). Phase 2 **Apply metadata** is recorded as a non-undoable audit entry with applied ROM/system/field/media counts; its backups remain in `.r36tools/backups`.
- History is newest-first, persists across app restarts, and can be filtered by search (titles, errors, undo reasons, ids, paths, library names), device/library and result. Expandable rows show the plan summary, affected paths, result/error and ISO timestamp; failed rows include recovery guidance.
- Undo rules:
  - **Move to Trash** → undo restores the trashed item(s), subject to the same validation as restore plus strict unchanged checks.
  - **Restore** → undo moves the restored item(s) back to Trash with the same manifest/trash id and removes the gamelist entry it reinserted.
  - **Add ROMs** → undo only when the operation did not use **Replace**; it moves added ROM/media files into new Trash items and removes the gamelist entry/media Add applied. Add using **Replace** is not reversible.
  - **Permanent delete / Empty trash** are never undoable. **Undo** operations are themselves recorded in History as non-undoable and mark the source operation `Used`/`Undone` when they complete.
  - Undo is rejected with a concrete explanation if affected files, media or `gamelist.xml` changed since the operation, a trashed file is missing, an original path is occupied or the operation was already undone. Execution revalidates before writing, and a failed/stale undo leaves the source undoable if unchanged.
- Undo confirmation dialogs show the operation title, items/files/bytes and paths, explain the effect and focus **Cancel** by default. Success/failure outcomes are shown in History, Queue and toasts (restore/undo toasts include a **View in Library** action where relevant).

## LaunchBox metadata

### Settings

The **Settings** rail pad (also `Ctrl+5`) opens the Settings view with a `LaunchBox Games Database` section.

- The metadata provider is the public **LaunchBox Games Database** archive `https://gamesdb.launchbox-app.com/Metadata.zip` (~107 MiB compressed, ~592 MB uncompressed). **No account, password, API key or registration is required** — there are no credential forms anywhere in the app.
- The **Database file** row shows the archive path `~/.cache/r36tools/launchbox/Metadata.zip` (mono), its size and `Last updated <date>` when downloaded, or `Not downloaded yet`. The status chip reads `Downloaded` or `Not downloaded`.
- The same folder holds the local SQLite lookup index `index.sqlite`, built automatically on the first database update (or the first metadata fetch).
- `Update database` downloads the archive and builds the index; while running, the button shows the busy label `Updating database…` and is disabled. A success callout reports `Archive ready · <size>`. On failure the previous `Downloaded` status is kept and a danger callout shows the reason.
- `Remove database` is disabled while nothing is downloaded (with the visible reason `Update the database to download it first.`); when available it asks for confirmation and deletes the archive, the index and the saved ETag validator — your library files and saved metadata are not changed.
- Archive updates send `If-None-Match` / `If-Modified-Since` validators and keep the stored copy when the server answers `304 Not Modified`. If the network fails during an update with an archive already on disk, the stored copy stays usable and the failure is logged as a warning.

### Fetching metadata in the Library

- Selecting a ROM auto-loads its metadata section: `In gamelist.xml` (with the stored fields) or `Not in gamelist.xml yet.`
- **Fetch metadata** matches the ROM against the LaunchBox database, then opens a **Review metadata** dialog before anything is written:
  - Matching tries the exact `Files.xml` filename mapping, exact game/alternate names, a normalized title comparison and finally a fuzzy token-similarity fallback; low-confidence and ambiguous matches land in the doubtful bucket for review.
  - The summary shows matches, doubtful matches, fields to add and media to download. High-confidence matches are checked by default; doubtful (medium/low confidence) matches are unchecked by default with a `Doubtful match — review before applying.` note; unmatched entries show `No match found` and cannot be selected.
  - Field rows show `Keep existing: <current>` or `Add: <proposed>`, and media rows show the LaunchBox image source type (`Source: Box - Front`, `Source: Clear Logo`, …) with the `Download: ./images/...` target, or `Skip existing media`. There is no video row: no videos are downloaded (LaunchBox `VideoURL` is an external YouTube link, not local media).
  - Existing non-empty `gamelist.xml` fields, values, unknown elements/attributes are never overwritten, and existing media files are never overwritten (shown as skipped).
  - **Apply metadata** is disabled until at least one ROM is selected. While applying, the dialog blocks `Esc`/backdrop close; on failure an inline alert appears and the selection is kept; on success the dialog closes with a notice that includes counts and the backup path, and the Metadata section reloads from the updated `gamelist.xml`.
  - The artwork carousel only counts images whose files actually exist in the system folder; fields pointing to missing files are ignored (single `No image available` placeholder when none exist). If an existing `gamelist.xml` media field points to a missing file and LaunchBox has that image, the plan proposes downloading it to the same relative path (keeping the existing field value) so the image can be repaired without changing user metadata.
  - Incomplete multi-file ROMs cannot be updated; the `Fetch metadata` button is disabled with the visible reason `Incomplete ROMs cannot be updated.`
  - Cancel/plan without applying leaves the library untouched.
- Applying writes, inside the chosen library only:
  - `<system>/gamelist.xml` — atomic write (temp file + rename), preserving unknown tags and user values.
  - `<system>/images/*` — downloaded images from `https://images.launchbox-app.com/` (direct GET, no auth), staged in a hidden temp folder and committed only after every download succeeds (a failure rolls back and leaves the original gamelist untouched). Image types: `image` (box front), `thumbnail` (clear logo), `marquee`, `fanart`, `titleshot` and `screenshot` (gameplay screenshot).
  - `<root>/.r36tools/backups/metadata-*/gamelist.xml` — backup of the previous gamelist so every apply is recoverable.
- Metadata works **read-only** against the LaunchBox database: it is downloaded from the public archive, never contributed to. Before redistributing extracted metadata or images, check the LaunchBox Games Database terms.

## Logs and config locations

All files written by the app live under the user's own config/data directories (on Linux):

- **Logs:** `~/.local/share/r36tools/logs/r36tools.log`
  - Structured JSON Lines: one JSON object per line with `timestamp` (RFC 3339 UTC), `level`, `category`, `message`, and `details`.
  - Categories include `library`, `launchbox` (archive download/update, index build, image download events), `metadata` (plan/apply/gamelist/media), `add` (add plan, conflict decisions, item copy/skip/replace/cancel/failure, operation result), `trash` (trash/restore/delete plans and execution, gamelist updates, manifest writes, rollbacks, failures), `history` (SQLite open/fallback, history snapshots, undo validation/plan, metadata audit, record errors), `queue` (enqueued, started, cancel requested, finished, removed) and `ui` (user actions). No secrets exist to log — the provider needs no credentials.
  - Rotates to `r36tools.log.1` when the current file reaches 5 MiB (`5 * 1024 * 1024` bytes); the previous `.log.1` is replaced. The in-app viewer reads rotated + current files and shows the latest up to 500 entries, newest first.
  - If the data directory cannot be created, the logger falls back to `$TMPDIR/r36tools/logs`.
- **Settings / recent libraries:** `~/.config/r36tools/settings.json`
  - Stores only `recent_libraries` (`path`, `name`, `last_opened`), written atomically via a temporary file and rename. The LaunchBox database needs no configuration, so nothing else is stored.
- **Operation history:** `~/.local/share/r36tools/r36tools.db` — persistent SQLite history (WAL where supported, `schema_migrations`, `PRAGMA user_version = 1`) recording Add ROMs, Trash, Restore, Delete permanently, Empty trash, Undo and non-undoable Apply metadata audit entries. If the primary path cannot be opened, the app logs under `history` and falls back to a temporary/in-memory store.
- **Library Trash and backups:** inside each library, `<library>/.r36tools/trash/<trash-id>/` holds `manifest.json` and `files/...`; `<library>/.r36tools/backups/trash/<op-id>/<system>/gamelist.xml` and `<library>/.r36tools/backups/restore/<op-id>/<system>/gamelist.xml` hold gamelist backups. In-progress Trash staging uses `.tmp-<trash-id>` and is cleaned up on success, cancel or failure.
- **LaunchBox database:** `~/.cache/r36tools/launchbox/` — `Metadata.zip` (the public archive, ~107 MiB), the SQLite index `index.sqlite` built from it on first use, and the optional `Metadata.zip.etag` validator file (ETag + Last-Modified) used for conditional re-downloads. Removed together from Settings.

## Development fixture

The disposable local fixture at `/home/camilo1505/roms-r36h-dev` has 30 systems, 12,546 ROMs and 10,414,376,787 bytes (~9.7 GB). `bios` and media folders are excluded, `.bin` files in `megadrive` are included, and `psx` includes CHD/PBP entries. It is not part of the repository and may change; tests use their own temporary fixtures.

## Project structure

- `Cargo.toml` — Rust workspace (`crates/r36-core`, `src-tauri`).
- `crates/r36-core/` — Tauri-independent core crate:
  - `src/library.rs` — read-only local library inventory scanner (formats, multi-file `.cue`/`.gdi`/`.m3u` grouping, warnings).
  - `src/model.rs` — inventory and format data models (`LibraryInventory`, `SystemInventory`, `RomEntry`, `RomFile`, `RomFormat`).
  - `src/logs.rs` — structured JSONL logger with rotation and recent-entry reader.
  - `src/settings.rs` — app paths (config/data/cache), recent-library settings and atomic persistence.
  - `src/http.rs` — HTTP transport abstraction (`HttpTransport`, `UreqTransport`) and clock abstraction used by the LaunchBox client.
  - `src/launchbox.rs` — LaunchBox Games Database client: archive download/update with ETag validators, streaming XML parsing (quick-xml), the persistent SQLite lookup index (rusqlite), title matching (Files.xml/exact/normalized/fuzzy), the 190-platform LaunchBox→ES/R36 catalog, SQL platform listing and filename/title clue methods, and image downloads (`zip`, `quick-xml`, `rusqlite`).
  - `src/gamelist.rs` — `gamelist.xml` document model (parse/preserve/update/serialize/atomic write, safe `<game>` entry removal/insertion and FNV hashes).
  - `src/metadata.rs` — match confidence, plan building/preview, the plan/apply transaction with backup, staging and rollback, and add-ROM metadata preview/plan helpers that reuse the same safe apply path.
  - `src/add_roms.rs` — add ROMs: LaunchBox SQL-guided classification with content/extension fallback, always-available system catalog, source-set discovery for `.cue`/`.gdi`/`.m3u`, SHA-256 duplicate detection, metadata preview/apply integration, read-only planning, safe copy executor (hidden staging, collision re-checks, rollback, cancellation, cleanup) and applied-file/media/gamelist capture for undo.
  - `src/history.rs` — persistent SQLite operation history store (migrations, schema version, record/get/list/filter, undo-state updates).
  - `src/trash.rs` — complete ROM item Trash/restore/permanent delete: portable manifests, path/symlink containment, media collection and shared-media warnings, gamelist backup/remove/reinsert, atomic temp+rename moves, rollback, cancellation and cleanup.
  - `src/undo.rs` — validated Undo plans/execution for Trash, Restore and Add ROMs (strict unchanged checks, quick/full validation, Replace and permanent-delete restrictions, `StoredUndoData`).
  - `src/error.rs`, `src/lib.rs` — error types and crate exports.
  - `tests/launchbox.rs`, `tests/library.rs`, `tests/metadata.rs`, `tests/add_roms.rs`, `tests/history.rs`, `tests/trash.rs`, `tests/undo.rs` — core integration tests.
- `src-tauri/` — thin Tauri 2 layer:
  - `src/lib.rs` — app setup, logger initialization, history SQLite open/fallback, plugin registration and command handlers.
  - `src/state.rs` — shared app state (paths, logger, settings store, history store, pending metadata/add/operation plans, queue manager).
  - `src/commands.rs` — `get_settings`, `open_library`, `get_logs`, `log_event` plus Phase 2 commands (`get_launchbox_status`, `update_launchbox_database`, `remove_launchbox_database`, `plan_metadata`, `apply_metadata_plan`, `get_rom_metadata`, with metadata audit history), Phase 3 commands (`plan_add_roms`, `start_add_operation`, `get_queue_snapshot`, `cancel_queue_operation`, `remove_queue_operation`, `dismiss_finished_operation`) and Phase 4 commands (`plan_trash`, `start_trash_operation`, `get_trash_snapshot`, `plan_restore`, `start_restore_operation`, `plan_delete_trash`, `start_delete_trash_operation`, `get_history_snapshot`, `plan_undo`, `start_undo_operation`).
  - `src/queue.rs` — serialized operation queue (one worker at a time) for Add, Trash, Restore, Delete permanently, Empty trash and Undo: waiting/running/finished jobs, generic tagged results, unique restart-safe op ids, progress, cancellation, history recording/undo-state updates, `queue`/`history` logs and `queue-updated` events.
  - `tests/phase4_lifecycle.rs` (constructed temp-library lifecycle), `tests/phase4_fixture_smoke.rs` (ignored temp-fixture-copy smoke requiring `R36_FIXTURE_LIBRARY`).
  - `tauri.conf.json`, `capabilities/default.json` — window and permissions configuration.
- `src/` — TypeScript/Vite frontend:
  - `types.ts` — typed mirrors of backend JSON (snake_case), including Phase 4 trash/history/undo DTOs and tagged queue results.
  - `api.ts` — Tauri command wrappers, native folder and file pickers, and Phase 4 plan/start/snapshot commands.
  - `format.ts` — byte/count/date/format display helpers.
  - `library.ts` — Library view state, rendering, filters, keyboard, virtualization, scroll-preserving detail pane, artwork carousel, Metadata section, Add ROMs button/dropzone, multi-select checkboxes, `Shift`/`Space`/`Delete` handling, selection toolbar and detail Move to Trash.
  - `add-roms.ts` — Add ROMs review dialog (summary, always-available target system select with SQL catalog, conflict resolution, expandable metadata preview, free-space check, confirm and queue start).
  - `trash-dialog.ts` — Move to Trash confirmation dialog (complete item files/media, warnings, blocked items, Cancel default, queue start and inline failure handling).
  - `history.ts` — History/Trash view (tabs, history filters/search/expand, undo and restore flows, Cancel-only restore conflict dialog, acknowledgement-gated permanent delete/Empty trash, toasts with View in Library and queue polling).
  - `queue.ts` — Queue view (Running, Waiting, Finished, generic Add/Trash/Restore/Delete/Undo results and toasts, metadata counts, stop/remove/dismiss confirmations, progress polling and `queue-updated` listener).
  - `metadata.ts` — metadata review dialog (summary, confidence checks, field/media diffs, apply with rollback on failure).
  - `settings.ts` — Settings view (LaunchBox database status, update and removal).
  - `modal.ts` — accessible modal/confirm helper (focus trap, `Esc`, restore focus, busy blocking).
  - `toast.ts` — toast notifications with optional action (for example **View in Library**).
  - `logs.ts` — in-app log viewer sheet.
  - `main.ts` — app shell bootstrap, status bar, Library/Queue/History/Settings view switching (`Ctrl+1`/`Ctrl+3`/`Ctrl+4`/`Ctrl+5`), operation/queue/history wiring.
  - `styles.css` — design tokens and app/library/queue/history/trash/log/settings/metadata styles.
- `index.html` — app shell, icon sprite, Library/Queue/History/Settings view roots and log sheet markup.
- `.docs/` — design, specification, plans and QA documentation.

## Documentation

- [Phase 4 QA guide](.docs/qa/2027-01-01-phase-4-qa.md) — Trash, restore, permanent delete, persistent history, undo, Library selection and filesystem safety: prerequisites, commands, QA checklist and recorded verification.
- [Phase 4 plan — Trash, restore, persistent history and undo](.docs/plans/2027-01-01-r36tools-phase-4-trash-history.md)
- [Phase 3 QA guide](.docs/qa/2026-12-26-phase-3-qa.md) — Add ROMs, conflicts, operation queue and filesystem safety: prerequisites, commands, QA checklist and recorded verification.
- [Phase 3 plan — Add ROMs, conflicts and operation queue](.docs/plans/2026-12-26-r36tools-phase-3-add-roms-queue.md)
- [Phase 2 QA guide](.docs/qa/2026-12-26-phase-2-qa.md) — prerequisites, commands, QA checklist and recorded verification.
- [Phase 1 QA guide](.docs/qa/2026-12-26-phase-1-qa.md) — prerequisites, commands, QA checklist and recorded verification (historical).
- [Phase 2 replacement plan — LaunchBox Games Database](.docs/plans/2026-12-26-r36tools-phase-2-launchbox-replacement.md) (current provider decision)
- [Phase 2 implementation plan](.docs/plans/2026-12-26-r36tools-phase-2-metadata-and-gamelist.md) (historical; superseded by the replacement plan for the provider parts)
- [Phase 1 implementation plan](.docs/plans/2026-12-26-r36tools-phase-1-library-and-logs.md)
- [R36Tools design specification](.docs/specs/2026-12-25-r36tools-design.md)
- [R36Tools design bible](.docs/design/2026-12-25-r36tools-design-bible.md)
