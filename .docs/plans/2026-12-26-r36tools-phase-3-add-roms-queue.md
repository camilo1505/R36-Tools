# R36Tools — Phase 3: Add ROMs, conflicts and operation queue — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use `subagent-driven-development` (recommended) or `executing-plans` to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Let the user add ROM files to the chosen local library through the native file picker or drag & drop, with system classification, duplicate/name conflict preview, explicit per-item conflict resolution (skip by default, rename or replace), a serialized operation queue with progress and cancellation, safe temp+rename copies and structured logs for every step.

**Architecture:** A new Tauri-independent core module `r36_core::add_roms` owns source-set discovery (including `.cue`/`.gdi`/`.m3u` referenced files), system classification, SHA-256 duplicate detection, read-only planning, and the safe copy transaction with staging, rollback, cancellation and cleanup. `src-tauri` adds a queue manager (`queue.rs`) that serializes operations, tracks progress/cancellation, emits snapshots and exposes typed commands. The TypeScript frontend adds an Add ROMs review dialog, a Queue view and Library/header/dropzone integration. No Phase 4–7 work (trash/history/undo, DAT rename, m3u/CHD) is included.

**Tech Stack:** Rust edition 2024 (`r36-core`, Tauri 2), `sha2` (already in lockfile as a transitive dependency, add as direct dep), `libc` (already in lockfile, direct dep for `statvfs` free-space check), TypeScript strict + Vite, vanilla CSS with existing Design Bible tokens, Playwright for headless UI verification.

**Spec:** `.docs/specs/2026-12-25-r36tools-design.md` (FR-07, FR-08, FR-16, FR-17, FR-18, §4.5, §8) and `.docs/design/2026-12-25-r36tools-design-bible.md`.

## Global Constraints

- UI language is **English**; no emoji in UI. Use semantic design tokens only (no raw hex outside token definitions), sentence case, accessible names, visible focus, `prefers-reduced-motion`.
- **Nothing is overwritten by default.** Every conflict defaults to `Skip`; `Replace` is explicit per item and must show a coral `Overwrites existing file` warning. Every write operation is previewed and confirmed first.
- No partial files are ever left in the library: copy to a hidden temporary file/dir on the same filesystem, then rename. On cancel/failure remove temporaries and roll back any in-progress item (including restoring replaced originals).
- Writes are serialized (queue runs one operation at a time); a write lock/queue is owned in `src-tauri`. Core read-only planning may run concurrently but must not write.
- Existing library invariants remain: system = top-level directory; scanner skips `bios`, hidden entries and media/config folders; `.cue`/`.gdi`/`.m3u` referenced files belong to one ROM.
- New logs: category `add` (plan, conflict decisions, item copy/skip/replace/cancel/failure, operation result) and category `queue` (enqueued/started/cancel requested/finished/removed). Existing categories stay `library`, `launchbox`, `metadata`, `ui`, `app`, `settings`, `launchbox`.
- Phase 3 scope only: no trash/restore/history/undo (Phase 4), no DAT rename (Phase 5), no `.m3u`/CHD conversion (Phase 6), no SD-card/device detection. Multi-file `.cue`/`.gdi`/`.m3u` files are copied as a unit with their existing references; no conversion.
- Dev fixture `/home/camilo1505/roms-r36h-dev` is disposable and must not be modified by tests. Tests use `tempfile`; any manual fixture QA uses a temporary copy.
- Do not commit screenshots, the LaunchBox archive or temporary runtime artifacts.
- Preserve all existing Phase 1/2 behavior and tests (`cargo test --workspace` 113 tests baseline; `npm run build` baseline).

## Design decisions (brainstorming outcome, recorded as rulings)

1. **Classification without OS profiles:** Use a built-in extension → system candidate table (ordered, preferring an existing system directory when a candidate exists, otherwise the default id). For `.zip`, inspect entry names with the `zip` crate: a single recognizable ROM extension inside classifies by that extension (`.gba`→`gba`, `.sfc`/`.smc`→`snes`, `.nes`→`nes`, etc.); unreadable/ambiguous archives are marked ambiguous. Ambiguous/unknown items expose a per-item target-system `<select>` in the review dialog (over existing library systems) and are blocked until a system is chosen (unknown) or use the suggested system (ambiguous). An explicit override re-plans read-only (`plan_add_roms` with `system_overrides`), preserving conflict choices for unchanged item ids.
2. **Source sets:** `.cue`/`.gdi`/`.m3u` selected files absorb their referenced sibling files (recursively for `.m3u`, cycle-safe, relative paths that never escape the primary's source directory). Missing/escaping references block the item; they are never copied partially. Absorbed files are not planned as separate items.
3. **Hashing:** SHA-256 each source file. Duplicate-by-hash against the library is checked only against existing files with the same byte size (from the scanner inventory), and for multi-file items only existing ROMs with the same total size and file count — avoids hashing the whole 10 GB fixture. Item hash = SHA-256 of sorted per-file hashes. Identical source items within a batch also trigger a hash conflict on the later item.
4. **Conflict model:** A destination path exists or is claimed by an earlier planned item → `Name` conflict (`message` explains). Same content already in the library/batch → `Hash` conflict with `duplicate_of`. Both → `NameAndHash`. Blocked items (unsupported extension, source missing, missing reference, unknown system) have `error` and cannot be included. Non-conflict valid items default to `Add` (checkbox checked); conflicts default to `Skip`; explicit choices are `Skip`, `Rename`, `Replace`.
5. **Rename semantics:** `Rename` applies ` (n)` before the extension to each file in the set (preserving subdirectories) choosing the smallest `n` that keeps every destination path free of library, disk and batch reservations. `.cue`/`.gdi`/`.m3u` text references are rewritten to the renamed basenames during copy. `Replace` overwrites existing destination files only for that explicit item, using temp files plus hidden backups of replaced originals for rollback.
6. **Space check:** `statvfs` via `libc` on the library root. Plan returns `free_bytes`; the dialog recomputes required bytes from the current selection and disables the confirm with a danger callout when insufficient. Execution rechecks free space and revalidates sources/destinations before copying.
7. **Queue completion visibility:** Until Phase 4 History exists, the Queue view renders `Running`, `Waiting` and a compact `Finished` list (last 20 in-memory) so failures stay readable; completed/failed/cancelled jobs are still logged under `queue`/`add`. UI polls `get_queue_snapshot` every 250 ms while active/visible and also listens for the backend `queue-updated` event when available.
8. **System folders:** Adding into a classified system that does not yet exist in the library creates that top-level directory only at execution time (never during planning).

---

### Task 1: Core add-ROMs classifier, planner and safe copy executor

**Files:**
- Create: `crates/r36-core/src/add_roms.rs`
- Modify: `crates/r36-core/Cargo.toml` (add `sha2 = "0.10"`, `libc = "0.2"`)
- Modify: `crates/r36-core/src/lib.rs` (`pub mod add_roms;`)
- Modify: `crates/r36-core/src/library.rs` (expose `pub(crate)` helpers needed by add_roms: `ROM_EXTENSIONS`, `has_rom_extension`, `extension_lower`, `format_from_path`, `title_from_path`, `parse_cue_refs`, `parse_gdi_refs`, `parse_m3u_refs`, `resolve_reference`, `SKIPPED_DIRS`; keep behavior unchanged)
- Create: `crates/r36-core/tests/add_roms.rs`

**Interfaces (exact):**

```rust
// add_roms.rs
pub const ADD_CATEGORY: &str = "add";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictKind { Name, Hash, NameAndHash, DuplicateInBatch, Unsupported, MissingReference, SourceMissing, UnknownSystem }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AddItemAction { Add, Skip, Rename, Replace }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddSourceFile { pub source_path: String, pub relative_name: String, pub size_bytes: u64, pub sha256: String }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddConflict {
    pub kind: ConflictKind,
    pub existing_paths: Vec<String>,
    pub duplicate_of: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddPlanItem {
    pub id: String, // primary source absolute path
    pub primary_source_path: String,
    pub title: String,
    pub format: RomFormat,
    pub system_id: Option<String>,
    pub suggested_system_id: Option<String>,
    pub classification_reason: String,
    pub classification_ambiguous: bool,
    pub source_files: Vec<AddSourceFile>, // primary file first
    pub primary_destination_path: Option<String>,
    pub destination_paths: Vec<String>,
    pub renamed_destination_paths: Vec<String>,
    pub size_bytes: u64,
    pub sha256: String,
    pub conflict: Option<AddConflict>,
    pub default_action: AddItemAction,
    pub blocked: bool,
    pub error: Option<String>,
    pub warnings: Vec<String>,
    pub selected_by_default: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct AddPlanSummary {
    pub total_items: usize,
    pub total_files: usize,
    pub ready_items: usize,
    pub conflict_items: usize,
    pub blocked_items: usize,
    pub total_bytes: u64,
    pub free_bytes: u64,
    pub space_sufficient: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddPlan {
    pub id: String,
    pub root: String,
    pub created_at: String,
    pub expires_at: String,
    pub items: Vec<AddPlanItem>,
    pub summary: AddPlanSummary,
    pub library_systems: Vec<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddItemDecision { pub item_id: String, pub action: AddItemAction }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddProgress {
    pub phase: String, // preparing | copying | finalizing | done
    pub item_index: usize,
    pub item_total: usize,
    pub file_index: usize,
    pub file_total: usize,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub current_file: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AddOperationStatus { Completed, Cancelled, Failed }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct AddOperationResult {
    pub status: AddOperationStatus,
    pub items_added: usize,
    pub items_renamed: usize,
    pub items_replaced: usize,
    pub items_skipped: usize,
    pub files_copied: usize,
    pub bytes_copied: u64,
    pub warnings: Vec<String>,
    pub error: Option<String>,
    pub duration_ms: u64,
}

pub fn classify_system(
    file_name: &str,
    extension: Option<&str>,
    zip_entry_names: Option<&[String]>,
    existing_systems: &[String],
) -> (Option<String>, Option<String>, String, bool); // (system_id, suggested_system_id, reason, ambiguous)

pub fn plan_add_roms(
    root: &Path,
    source_paths: &[String],
    system_overrides: &HashMap<String, String>,
    logger: Option<&Logger>,
) -> Result<AddPlan>;

pub fn execute_add_plan(
    plan: &AddPlan,
    decisions: &[AddItemDecision],
    logger: Option<&Logger>,
    cancel: Option<&std::sync::atomic::AtomicBool>,
    progress: Option<&mut dyn FnMut(&AddProgress)>,
) -> Result<AddOperationResult>;
```

**Implementation rules:**
- Validate `root` is a directory (`CoreError::InvalidRoot`). Empty `source_paths` → `CoreError::InvalidData("Select at least one ROM file to add.")`.
- Classification table (`extension -> ordered candidate system ids`): `gba→[gba]`, `gb→[gb]`, `gbc→[gbc]`, `nes→[nes]`, `fds→[famicom]`, `sfc|smc→[snes, sfc]`, `n64|z64|v64→[n64]`, `nds→[nds]`, `3ds→[3ds]`, `md|gen|smd→[megadrive]`, `pce→[pcengine]`, `pbp→[psx]`, `cso→[psp]`, `chd→[psx]`, `cue→[psx]`, `gdi|cdi→[dreamcast]`, `iso→[psx, dreamcast]`, `bin→[megadrive, psx, dreamcast]`, `img→[psx]`, `a26→[atari2600]`, `a52→[atari5200]`, `a78→[atari7800]`, `lnx→[atarilynx]`, `ngp→[ngp]`, `ngc→[ngpc]`, `ws|wsc→[wonderswan, wonderswancolor]`, `vb→[virtualboy]`, `vec→[vectrex]`, `int|col→[intellivision, colecovision]`, `bas→[c64]`, `adf|d64|tap|t64→[amiga, c64]`, `prg→[c64]`, `d81→[c64]`, `rom→[mame]`, `7z|rar→[mame]`, `scummvm→[scummvm]`, `easyrpg→[easyrpg]`, `wolf→[wolf]`. If candidate list contains an existing library system, choose the first existing candidate (ambiguous when >1 candidate and >1 existing or candidate list length >1 and default chosen? Set `ambiguous = candidates.len() > 1` unless exactly one candidate exists in library); otherwise choose the first candidate as default with `ambiguous = candidates.len() > 1`. For `.zip`: inspect entry basenames (skip dirs, `__MACOSX`, hidden, mac metadata) for a recognized inner ROM extension; if all recognized entries map to one system id use it; if multiple candidate systems or none → `system_id = None`, `suggested_system_id = None`, `ambiguous = true`, reason `Zip contents do not identify a system` (no auto default). Unsupported extension → `error = Some("Unsupported file type: <name>")`, blocked kind `Unsupported`. Apply `system_overrides` keyed by item id (primary source path) before conflict evaluation; overridden system must be a non-empty safe directory name (no `/`, `\\`, `.`, `..`) else `InvalidData`.
- Source-set discovery: for each selected path (trim, skip empty; dedupe preserving first order then sort by primary path), verify it is a file (`SourceMissing` blocked item if not). For `.cue/.gdi/.m3u`, parse refs via library helpers; resolve relative to primary's directory; reject absolute refs and any ref escaping the primary's directory tree (normalized path must not start with `..`); recursively absorb referenced `.cue/.gdi/.m3u` files for `.m3u`; detect cycles → blocked `MissingReference` message `Reference cycle detected`. Missing ref → blocked item with `error = Some("Referenced file is missing: <ref>")` and `relative_name` of missing ref in warnings/message. Selected files that are absorbed by an earlier set are removed from standalone items. `relative_name` for each source file is its path relative to the primary's parent directory (use original relative ref path where applicable, `/` separated). `size_bytes` = sum sizes; `sha256` item hash as described. `title` = `title_from_path(primary)`; `format` = `format_from_path(primary)`.
- Library scan via `scan_library(root)` once per plan. Build `existing_paths: HashSet<String>` of all relative file paths from inventory (plus referenced files). Build `size -> Vec<(relative_path, ...)>` for hash candidates from inventory files. Hash existing candidate files lazily and cache; if a candidate file no longer exists on disk ignore it. Batch duplicate map by item `sha256` for valid items; later item gets `Hash` conflict with `duplicate_of = Some(first_item.id)` (`DuplicateInBatch` kind) unless it also has a name collision (use `NameAndHash`? keep `DuplicateInBatch` priority for batch-only; if destination exists use `Name`/`NameAndHash`).
- Name conflict: for each destination relative path `system/file_relative_name` (system must be Some), check `existing_paths.contains` OR `root.join(&dest).exists()` OR claimed by an earlier valid planned item. Set `Name` (or `NameAndHash` if hash duplicate too) with `existing_paths` list and message `Name collision: <dest> already exists` / `Another selected file targets <dest>`.
- Proposed rename paths: run unique suffix algorithm against existing paths + all earlier claimed original/rename paths; compute for every item with a system_id (even without conflict) so the dialog can show it. `default_action = Add` when no conflict/blocked, else `Skip`; `selected_by_default = default_action == Add`; blocked items `default_action = Skip`, `selected_by_default = false`.
- `blocked` if any error: unsupported, source missing, missing reference, unknown system (no system after override). Ambiguous classification with a suggested/system id is not blocked (user can override). Overridden unknown system is accepted (creates folder at execution).
- Summary counts/bytes; `free_bytes = available_space(root)` (statvfs; on failure use 0 and add warning, space_sufficient false unless required 0). `space_sufficient = total_bytes <= free_bytes` (total_bytes over non-blocked items; blocked items excluded). Log `add` info `Add plan started` (root, sources), `Add plan ready` (items, ready, conflicts, blocked, bytes, free, duration); warn for rejected/error.
- Execution:
  - Revalidate plan root, decisions non-empty, no duplicate item ids; unknown item id → `InvalidData`. Validate actions: blocked item cannot be Add/Rename/Replace; non-conflict item cannot Replace (allow Rename explicitly even without conflict, producing unique name); conflict item cannot Add. Reject empty `decisions` with `InvalidData("Select at least one ROM to add.")`; a non-empty list of explicit `Skip` decisions is valid and returns `Completed` with `items_skipped = N` and zero writes.
  - Re-scan library/existing paths and recompute each included item's final destination paths: Add → original (if now exists → return Err `CoreError::InvalidData("A destination changed since the preview. Create a new preview.")`) ; Rename → unique paths recomputed against disk/library + previously reserved destinations in this run, also avoid destinations of later included Add items by pre-reserving all Add destinations first; Replace → original paths (must not be a directory; existing files backed up in commit). Recompute required bytes, re-check `available_space(root)`; insufficient → Err `CoreError::InvalidData("Not enough free space in the library.")`.
  - Source revalidation: each source file exists, is a file, size matches plan; during streaming compute SHA-256 and compare to planned sha256; mismatch abort item + operation as Failed with cleanup.
  - Pre-reserve all Add destinations; process included items in plan order (same order as decisions filtered by plan order). Skip items not mentioned in decisions (count skipped? `items_skipped` counts explicit Skip decisions only).
  - Staging/commit per item: create hidden staging dir `<system_dir>/.r36tools-add-<plan_suffix>-<item_idx>-<unique>/` inside destination system dir (create system dir only at execution, track created dirs and remove if empty on failure); copy each source file into staging with 64 KiB buffer, checking cancel flag before/after each chunk and calling progress; for Rename rewrite cue/gdi/m3u text refs mapping old relative names → new relative names; fsync? optional; after all files copied, commit: for Replace back up existing final files to hidden backup names in same dir (`.r36tools-add-bak-...`), rename staged files into final positions (create parent dirs for relative subpaths), on any error restore backups/remove new files; on success delete backups + staging dir. For Add/Rename no backups; on error delete already-renamed new files + staging dir. Cancellation before commit: delete staging, return `Cancelled` result. Cancellation during copy: cleanup staging and return `Cancelled` result. I/O error: cleanup, return `Ok(result with status Failed, error Some, counts of completed items)`. Always remove staging/temp/backup artifacts on all paths. `bytes_copied` counts bytes written for committed items? Increment per copied file/bytes maybe only after commit; progress tracks live bytes. Use result counts of committed items only; skipped counts explicit Skip decisions; items not included not counted.
  - Log per item start/copy/skip/replace/cancel/failure and final `Add operation finished` / `cancelled` / `failed` with details under `add`.
  - `AddOperationStatus` is `Copy`, so implement `Display`? Not required; serialize snake_case.

- **Tests** `crates/r36-core/tests/add_roms.rs` (tempfile fixtures, no real fixture/network):
  1. Classification table cases (`gba`, `sfc`→snes preferring existing sfc when only sfc exists, `bin` ambiguous, `zip` with `.gba` inside → gba, zip with unknown entries → unknown, unsupported `txt`).
  2. Plan: two valid files (`.gba` into existing `gba`, `.nes` into existing `nes`), summary counts/bytes/free>0, destinations, default Add/selected true; no files written to library during plan (snapshot hash/entries unchanged).
  3. Plan conflicts: existing dest same name different content → Name + default Skip; existing identical content different name → Hash with duplicate_of; same name + same content → NameAndHash; two selected files with same content → second DuplicateInBatch/Hash default Skip; rename proposal avoids collision; batch same basename across two systems separate no conflict.
  4. Multi-file set: cue with two bins selected (absorbed, one item); missing bin → blocked MissingReference; m3u referencing cue + chd merges; duplicate hash for multi-file; cue rename rewrites refs.
  5. System overrides: override `bin` item to `psx`; unknown zip without override blocked UnknownSystem; override enables it.
  6. Execute happy path: copies bytes, no `.r36tools-add-*` leftovers, result counts, library scan sees new ROMs and no overwrite.
  7. Execute skip default: decision Skip → nothing copied; conflict not included stays untouched.
  8. Execute rename: existing `game.gba` different content; Rename writes `game (1).gba`, original untouched, cue refs rewritten for multi-file.
  9. Execute replace: explicit Replace overwrites existing bytes; backup/temp cleaned; failure rollback test using a source file changed between plan and execute (or unreadable second file) → operation Failed, no partial temp, existing target intact and first item state consistent (completed items allowed, failing item cleaned).
  10. Cancellation: pre-set cancel flag / cancel from progress callback on a large item → status Cancelled, staging/temp cleaned, no partial final file; previously committed items remain complete.
  11. Insufficient space: construct plan with fake huge total? (unit test helper) or set `free_bytes`? Test validation using a plan with total bytes > free by monkeypatching plan item size/sha? Better test `available_space` returns >0 and insufficient check via crafting plan clone with inflated `size_bytes`/source? Execution revalidates source size mismatch before space. Add a pure helper test for `space_sufficient` and plan summary. Keep one test asserting plan `space_sufficient == (total_bytes <= free_bytes)`.
  12. Logging: pass Logger temp dir, assert JSONL entries category `add` contain plan ready, item copied, operation finished; cancellation/failure logged.
- Run `cargo test -p r36-core --test add_roms`, then `cargo test --workspace`.
- Commit: `feat(core): add ROM classification, planning and safe copy executor`

---

### Task 2: Tauri queue manager and Add ROMs commands

**Files:**
- Create: `src-tauri/src/queue.rs`
- Modify: `src-tauri/src/state.rs`
- Modify: `src-tauri/src/commands.rs`
- Modify: `src-tauri/src/lib.rs`
- (tests in `src-tauri/src/queue.rs` and `commands.rs`)

**Interfaces:**
- `queue.rs`:
```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueueJobStatus { Waiting, Running, Succeeded, Failed, Cancelled }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct QueueProgress {
    pub percent: f64,
    pub item_index: usize,
    pub item_total: usize,
    pub file_index: usize,
    pub file_total: usize,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub current_file: Option<String>,
    pub phase: String,
    pub message: String,
    pub cancelling: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueueJob {
    pub id: String,
    pub kind: String, // "add_roms"
    pub root: String,
    pub title: String, // e.g. "Add 3 ROMs"
    pub status: QueueJobStatus,
    pub progress: QueueProgress,
    pub created_at: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub result: Option<AddOperationResult>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct QueueSnapshot { pub active: Vec<QueueJob>, pub waiting: Vec<QueueJob>, pub finished: Vec<QueueJob> }

pub type QueueEmit = Arc<dyn Fn(&QueueSnapshot) + Send + Sync>;

pub struct QueueManager { /* Mutex<QueueInner>, cancel flags in jobs, logger, emit */ }
impl QueueManager {
    pub fn new(logger: Arc<Logger>, emit: QueueEmit) -> Self;
    pub fn enqueue_add(self: &Arc<Self>, plan: AddPlan, decisions: Vec<AddItemDecision>) -> QueueJob;
    pub fn snapshot(&self) -> QueueSnapshot;
    pub fn request_cancel(&self, job_id: &str) -> Result<QueueSnapshot, String>();
    pub fn remove_waiting(&self, job_id: &str) -> Result<QueueSnapshot, String>;
    pub fn dismiss_finished(&self, job_id: &str) -> Result<QueueSnapshot, String>; // optional convenience
    // worker internal: pop_next_waiting, update_progress, finish; spawns a std::thread worker when enqueued if none running
}
```
  - Enqueue assigns `op-0001` style id (`AtomicU64` or state counter), status Waiting, progress zeros, created_at RFC3339; logs `queue` info `Operation queued`; emits snapshot; spawns worker thread (using `std::thread::spawn`, no Tauri runtime dependency) if none running. Worker loops `pop_next_waiting`; if none sets running=false and exits (under lock to avoid race with enqueue; hold lock when checking/spawning). Mark Running with started_at; emit; log `queue` `Operation started`. Build progress callback that computes percent `bytes_done/bytes_total` (or item-based when 0 bytes), phase/message, updates job, emits at most ~10/s (always emit on phase/item/file change and final), logs debug at item boundaries maybe (core logs details). Call `execute_add_plan(&plan, &decisions, Some(&logger), None/flag, Some(&mut cb))`; on `Ok(result)`: status Succeeded if Completed, Cancelled if Cancelled, Failed if Failed or error Some; on Err(error): Failed + error message. Set finished_at, progress percent 100 for succeeded; append to `finished` (cap 20, drop oldest); log `queue` finished/cancelled/failed; emit snapshot. Cancellation: `request_cancel` sets job's `Arc<AtomicBool>` and `progress.cancelling = true` if Running (emits, logs `queue` `Operation cancel requested`), if Waiting mark Cancelled, finished, remove from waiting, append finished, emit/log (or return Err if not found/finished). `remove_waiting` only for Waiting jobs → remove from queue without finished? Design says Remove to dequeue only if not started; log `Operation removed from queue`; return snapshot; error `Only waiting operations can be removed.`. `dismiss_finished` removes a finished job (optional). Keep `finished` in snapshot newest first or chronological; UI can render newest first.
  - Serialization guarantee: one worker thread processes jobs sequentially; enqueue while worker running only appends. Unit tests: enqueue two jobs with fake? To test worker without real I/O, use a tiny valid AddPlan + source files temp; verify order/statuses eventually (wait with timeout loop); remove waiting; cancel running (use large-ish file or plan with many files; maybe test request_cancel on a waiting job and cancel on running with big file 8 MiB and tight loop; avoid flaky: use a callback? Could expose `QueueManager::new` with an injectable executor closure? Keep simpler: test pure state transitions by calling internal methods (`enqueue` would spawn actual worker; use temp source and poll up to 5s). For deterministic cancel test, enqueue job with source file e.g. 32 MiB created via `set_len`/write zeros? Writing 32 MiB copy fast in tmpfs; cancellation race. Better add internal test-only pause: `#[cfg(test)]` hook or make worker executor injectable: `QueueManager::new_with_executor(logger, emit, executor)` where default executor calls `execute_add_plan`; test executor blocks on a barrier/channel and returns chosen result. Define `type QueueExecutor = Arc<dyn Fn(&AddPlan, &[AddItemDecision], Option<Arc<AtomicBool>>, &mut dyn FnMut(&AddProgress)) + Send + Sync>`? Complicated lifetimes; instead test core cancel; queue tests cover enqueue/remove/cancel waiting/status mapping via helper functions `mark_finished`, serialization. Worker happy path can be tested with tiny temp file and polling. For running cancel determinism, use test executor hook optional behind `#[cfg(test)] pub fn set_test_hook(...)`? We can specify a simple injectable `execute: Arc<dyn Fn(&AddPlan, &[AddItemDecision], Option<&AtomicBool>, &mut dyn FnMut(&AddProgress)) -> Result<AddOperationResult> + Send + Sync>` stored in QueueManager; production passes a closure calling `execute_add_plan`; tests pass a blocking closure. That's clean. Define constructor `QueueManager::new(logger, emit, executor)` and helper `default_executor()`. Public? `src-tauri` internal crate, fine. Unit tests can intercept.
- `state.rs`: add `PendingAddPlan { plan: AddPlan, created_at: Instant }`; `AppState` fields `pending_add_plans: Arc<Mutex<HashMap<String, PendingAddPlan>>>`, `queue: Arc<QueueManager>`.
- `lib.rs`: setup builds `Arc<QueueManager>` with `Logger` clone and emit callback using `app.handle().clone()` + `tauri::Emitter` (`let _ = handle.emit("queue-updated", snapshot);`). Initialize new state fields. Register new commands. Keep existing commands/state behavior.
- `commands.rs`:
  - Constants `ADD_PLAN_TTL = 15 min`, `ADD_PLAN_PRUNE_TTL = 30 min`; reuse plan id generation or separate prefix `add-plan-<millis>-<count>`.
  - `plan_add_roms(root: String, source_paths: Vec<String>, system_overrides: Option<HashMap<String, String>>, state) -> Result<AddPlan, String>`: validate root non-empty and sources non-empty with friendly errors; log `add` info started; spawn_blocking `plan_add_roms(&PathBuf::from(root), &source_paths, &overrides.unwrap_or_default(), Some(&logger))`; assign plan.id = `next_add_plan_id()`; store in `pending_add_plans` with Instant; prune stale; log `add` `Add plan ready` summary; errors log error and return user-friendly message (`CoreError::InvalidRoot` keeps message). 
  - `start_add_operation(plan_id: String, decisions: Vec<AddItemDecision>, state) -> Result<QueueJob, String>`: take pending add plan (prune first); missing → `Err("The add preview is no longer available. Create a new preview.")`; expired → `Err("The add preview expired. Create a new preview.")`; validate decisions non-empty (core revalidates at execution too; maybe quick check all skip? let worker/core fail; better if decisions empty error `"Select at least one ROM to add."`); log `queue`/`add`; enqueue via `state.queue.enqueue_add(plan, decisions)`; return job. (Worker validates plan fully.)
  - `get_queue_snapshot(state) -> QueueSnapshot` (no logging noise).
  - `cancel_queue_operation(operation_id: String, state) -> Result<QueueSnapshot, String>`: trim; `state.queue.request_cancel`; log UI/queue error on failure.
  - `remove_queue_operation(operation_id: String, state) -> Result<QueueSnapshot, String>`: `state.queue.remove_waiting`.
  - Maybe `dismiss_finished_operation(operation_id)` for finished list clear/dismiss: implement `dismiss_finished` in queue + command.
  - Tests in `commands.rs`: add plan expiry helper reuse; `QueueJob`/`QueueSnapshot`/`AddPlan` DTO serde snake_case; error friendly; no launchbox regression. In `queue.rs`: sequential ordering with fake executor (log start/end order), remove waiting only, cancel waiting/running sets flag and status, finished cap 20, snapshot fields.
- Run `cargo test --workspace`.
- Commit: `feat(tauri): add serialized ROM-add queue and commands`

---

### Task 3: Frontend types, API wrappers and Add ROMs review dialog

**Files:**
- Modify: `src/types.ts`
- Modify: `src/api.ts`
- Create: `src/add-roms.ts`

**Interfaces:**
- `types.ts` add exact mirrors of Task 1/2 DTOs (`ConflictKind`, `AddItemAction`, `AddSourceFile`, `AddConflict`, `AddPlanItem`, `AddPlanSummary`, `AddPlan`, `AddItemDecision`, `AddProgress`, `AddOperationStatus`, `AddOperationResult`, `QueueJobStatus`, `QueueProgress`, `QueueJob`, `QueueSnapshot`). All snake_case fields.
- `api.ts`: `chooseRomFiles(): Promise<string[]>` using `open({ multiple: true, directory: false, title: "Add ROMs" })` normalize null/string/array; `planAddRom(root, sourcePaths, systemOverrides?)` → `invoke("plan_add_roms", { root, sourcePaths, systemOverrides: systemOverrides ?? null })`; `startAddOperation(planId, decisions)`; `getQueueSnapshot()`; `cancelQueueOperation(operationId)`; `removeQueueOperation(operationId)`; `dismissFinishedOperation(operationId)`.
- `add-roms.ts`:
```ts
export interface AddRomDialogDeps {
  replan(overrides: Record<string, string>): Promise<AddPlan>;
  start(planId: string, decisions: AddItemDecision[]): Promise<QueueJob>;
  log(level: "debug"|"info"|"warn"|"error", category: string, message: string, details?: string): void;
  onStarted(job: QueueJob): void;
}
export function openAddRomReviewDialog(plan: AddPlan, deps: AddRomDialogDeps): void;
```
  - Use `createModal` (`modal--wide`, title `Add ${n} ROM${n===1?"":"s"}`, subtitle `${plan.items.length} items · ${root}` or `root`). Keep current plan in local variable; modal body rebuilt on replan.
  - Summary strip 4 facts: items / files / space required (selected bytes) / conflicts (count of conflict items with non-skip resolution or total conflicts? show `conflictItems` total and label `conflicts`). Update live with selection/resolutions. Space line: `Free: <formatBytes(free_bytes)>` and `Required: <formatBytes(requiredBytes)>`; if requiredBytes > free_bytes show danger callout `Not enough free space in the library.` and disable confirm. Use `role="progressbar"`? space not required meter; simple text.
  - Sections: `Needs a decision` for items with conflict or error (blocked); `Ready to add` for other items. Each item row: checkbox or resolution select. For blocked: no checkbox, warning/danger icon + `error` text + (if system classification unknown/ambiguous) system select. For ambiguous items with system id: show system select (`Target system` label/aria-label) populated from `plan.library_systems` plus current/suggested system if not present; changing calls `replan` with all overrides. For conflicts: checkbox hidden, `<select aria-label="Resolution for <title>">` with options `Skip` (default), `Rename` (`Rename → <renamed primary destination>`), `Replace` (`Replace`); when Replace selected show coral tag `Overwrites existing file` (use class chip/chip--danger? design: coral warning tag). Show conflict message; show current → proposed path in mono for Rename; show `Duplicate of <path>` if duplicate_of. For ready items: checkbox checked default; label includes title, system tag, size, target path, multi-file `+N files`.
  - Clicking `Add ROMs` primary: build decisions from current state: ready checked → Add; conflict resolution Rename/Replace → action; Skip/omitted excluded. Disable button if 0 actionable or insufficient space or busy. Busy label `Starting…`; while busy block close; on error show inline danger alert `Could not start adding ROMs` with message and re-enable controls/selections preserved. On success: log UI `Add ROMs operation queued` details; call `deps.onStarted(job)`; close modal. Cancel button calls modal.close() (if not busy); `data-autofocus` on Cancel to be safe for writes? Plan preview is non-destructive until confirm; put autofocus on Cancel as existing metadata dialog does.
  - Replan flow: when a system override select changes, set busy/replanning (disable controls, keep alert hidden, call deps.replan(newOverrides)); on success replace plan and re-render body preserving `resolutions` map (by item id) and `included` map for items still present; on error show alert `Could not update systems` and revert select to previous value? Simpler re-render previous plan. Log debug UI.
  - All DOM text escaped via helper or textContent; no raw HTML injection with user filenames.
- `npm run build` must pass strict TS.
- Commit: `feat(ui): add ROMs types, API and review dialog`

---

### Task 4: Queue view, Library Add ROMs/dropzone integration and shell wiring

**Files:**
- Create: `src/queue.ts`
- Modify: `src/library.ts`
- Modify: `src/main.ts`
- Modify: `index.html`
- Modify: `src/styles.css`

**Interfaces:**
- `queue.ts`:
```ts
export interface QueueViewDeps {
  getSnapshot(): Promise<QueueSnapshot>;
  cancelOperation(operationId: string): Promise<QueueSnapshot>;
  removeOperation(operationId: string): Promise<QueueSnapshot>;
  dismissFinished(operationId: string): Promise<QueueSnapshot>;
  log(level: "debug"|"info"|"warn"|"error", category: string, message: string, details?: string): void;
  onStatus(text: string): void;
  onFinished(job: QueueJob): void;
  onQueueCountChange(count: number): void;
  onGoToLibrary(): void;
}
export interface QueueView {
  init(): Promise<void>;
  show(): void;
  hide(): void;
  trackJob(job: QueueJob): void;
  getSnapshot(): QueueSnapshot | null;
  destroy(): void;
}
export function createQueueView(root: HTMLElement, deps: QueueViewDeps): QueueView;
```
  - Render page header eyebrow `OPERATIONS / ${active+waiting} ACTIVE` or `OPERATIONS / IDLE`, title `Queue`, meta `Operations run one at a time per library.` (or two lines at narrow). Sections: `Running` cards (job title, root path mono, `OP <id>` eyebrow, progress bar with `role="progressbar"` `aria-valuemin=0` `aria-valuemax=100` `aria-valuenow`, label `${percent}% · item ${item_index} of ${item_total} · ${formatBytes(bytes_done)} / ${formatBytes(bytes_total)}`, current file truncated mono, `Stop operation` secondary button; when cancelling label `Stopping…` disabled), `Waiting` cards (title, root, `Waiting for the current operation to finish.`, `Remove` button), `Finished` section (if any) with rows: title, result chip (`Completed` success / `Cancelled` neutral / `Failed` danger), counts/error, `Dismiss` ghost icon/button; if snapshot empty render empty state `No operations running` / `Operations you start will appear here.` action `Go to Library`. Keep scroll/focus sensibly; avoid full rerender when snapshot unchanged (store JSON key) to preserve focus; on rerender preserve focus id (Stop/Remove button dataset).
  - Stop click opens confirm modal: title `Stop this operation?`, body names operation and cleanup: `Temporary files from the current item will be removed. Items already added stay in the library.`, buttons `Keep running` (secondary, `data-autofocus`) and `Stop operation` (btn--danger); on confirm call `cancelOperation(job.id)`; log `ui` `Queue stop confirmed`; on error show toast error + log. Remove waiting calls `removeOperation` and log. Dismiss finished calls `dismissFinished` and log.
  - Polling: start an interval (250ms) on `init`/`show`/`trackJob`; each tick calls `getSnapshot` if not in-flight; update snapshot/render/callbacks. Stop polling when hidden and no active/waiting jobs and no tracked pending job; keep a timeout after track. Listen to Tauri event `queue-updated` via dynamic `import("@tauri-apps/api/event")` and `listen<QueueSnapshot>("queue-updated", ...)`, catch errors silently (browser tests); unlisten on destroy. Detect new finished job IDs vs seen set (initialize seen with snapshot on first load to avoid stale toasts on startup? Show toast for new completed after tracking; maintain `seenFinished`; when tracked job transitions to finished, toast: success `Added ${items_added+items_renamed+items_replaced} ROMs to ${root}` with details `${files_copied} files · ${formatBytes(bytes_copied)}`; cancelled info `Operation cancelled`; failed error `Add ROMs failed` details error). For any newly finished (including waiting? only jobs tracked/started in this session) call `deps.onFinished(job)`; update status bar (`Adding ROMs · 42%`, idle `Queue idle` when Queue view visible, otherwise leave status to view); update rail badge count with active+waiting (`onQueueCountChange`).
- `library.ts`:
  - Deps add `chooseRomFiles(): Promise<string[]>`; `planAddRom(root, sourcePaths, systemOverrides?): Promise<AddPlan>`; `startAddOperation(planId, decisions): Promise<QueueJob>`; `onAddStarted(job: QueueJob): void`.
  - LibraryView interface add `addRomFiles(paths: string[]): Promise<void>` and `setDragActive(active: boolean): void`.
  - In loaded library page header actions, add primary button `Add ROMs` (`data-action="add-roms"`) with `icon-add`; keep `Choose folder` secondary + reload icon. Wire click → handleChooseRomFiles → choose native files; if empty log cancelled; else `addRomFiles(paths)`.
  - Add a compact dropzone strip between page header and layout: `<div class="add-dropzone" data-dropzone role="group" aria-label="Add ROMs dropzone">` with icon, `Drop ROMs here`, secondary `or choose files with Add ROMs`, caption `Supported: zip, 7z, cue/bin, gdi, m3u, iso, cso, chd, pbp, nes, sfc, gba, ...` (short list). Dragover class `add-dropzone--active` handled by `setDragActive` (also update via HTML5 dragenter/over/leave on the element; drop reads `(file as any).path` if present else log warn + toast `Could not read dropped file paths. Use Add ROMs to choose files.`). Dropzone click? Not a button; secondary text; maybe click opens picker? Add a small ghost button `Choose files` inside dropzone for convenience/accessibility. Requirement native picker exists via Add ROMs.
  - `addRomFiles(paths)`: trim/filter non-empty; if none return; if no inventory return; log ui `Planning ROM additions` (count); status `Planning additions…`; set `addBusy` state? We need render maybe show busy button? Use state field `addBusy` disable Add button? Add minimal `addBusy: boolean`, `addError: string | null`; render library shows busy label `Planning…` on Add button, inline danger callout under header if addError with Dismiss. Call `deps.planAddRom(root, paths, {})`; success log ui `Add ROM plan ready`, set busy false, status `Add ROM plan ready`, open dialog:
    - `replan: (overrides) => deps.planAddRom(root, paths, overrides)`
    - `start: (planId, decisions) => { log ui `Adding ROMs confirmed`; return deps.startAddOperation(planId, decisions); }`
    - `onStarted(job)`: log ui `Add operation queued`; deps.onAddStarted(job)
    - on failure: log error ui `Add ROM plan failed`, set addError message, status `Could not plan ROM additions`, show toast error? Keep inline callout; maybe toast too. Do not throw unhandled.
  - After operation finished, main calls `view.reload()` (existing method) to refresh inventory; existing `reload` uses `openLibrary` and resets state; okay. Maybe add method `reload()` already public; main calls `void view.reload()`.
- `main.ts`:
  - ViewName includes `"queue"`; queueRoot `[data-queue-root]`; create queue view with deps using api functions; wire `onFinished(job)`: if succeeded && libraryInventory && job.root === libraryInventory.root -> `void view.reload()`; status; log ui debug? (queue controller/showToast already).
  - Pass add deps (`chooseRomFiles`, `planAddRom`, `startAddOperation`, `onAddStarted: (job) => { queueView.trackJob(job); switchView("queue"); }`) to createLibraryView.
  - Enable Queue rail pad (`data-rail-view="queue"`), badge (`[data-queue-badge]`), view switch show/hide roots, update status; Ctrl+3 → Queue; Ctrl+1 Library; Ctrl+5 Settings. Keep Devices/History disabled.
  - Register Tauri webview drag/drop once (dynamic import `@tauri-apps/api/webview` `getCurrentWebview().onDragDropEvent`): on enter/over if activeView === "library" && libraryInventory → view.setDragActive(true); on leave → false; on drop → false and if activeView library && inventory → `void view.addRomFiles(event.payload.paths)`. Catch import errors silently (browser/Playwright will use HTML5 path/test hook). Expose queue view on window for tests `__r36QueueView`.
- `index.html`: add `icon-add` symbol; enable Queue rail pad with `data-rail-view="queue"`, title `Queue (Ctrl+3)`, `<span class="rail-pad__badge" data-queue-badge hidden></span>`; add `<div class="queue-view" data-queue-root hidden></div>` in main after settings root.
- `styles.css`: add styles for `.add-dropzone`, `.add-dropzone--active`, `.add-review` summary/rows/sections/conflict tag, `.queue-view`, `.queue-card`, `.progress` determinate bar (8px track, amber fill, reduced-motion static), `.queue-chip`, `.rail-pad__badge`, responsive/960px, focus rings, light theme tokens only. No raw hex.
- `npm run build` strict passes; existing UI tests unaffected (if any, none committed).
- Commit: `feat(ui): add ROM dropzone, review flow and operation queue view`

---

### Task 5: Documentation, QA guide and end-to-end verification

**Files:**
- Modify: `README.md`
- Create: `.docs/qa/2026-12-26-phase-3-qa.md`

**Content:**
- README: Phase 3 summary (Add ROMs picker + drag & drop, classification, hash/name duplicates, review with skip/rename/replace, queue/progress/cancel, safe temp+rename, logs), updated write-scope statement (`<system>/<file>` additions/replacements only when confirmed; metadata writes unchanged), logs categories `add`/`queue`, project structure new modules, QA link, scope note no phases 4–7.
- QA guide: prerequisites, commands (`cargo test --workspace`, `npm run build`, optional Python log check, fixture snapshot), manual/automated checklist covering:
  1. Add ROMs button opens native picker (cancel leaves library unchanged, logged), dropzone/drag over visual and drop opens preview (no writes before confirm), unsupported/missing refs blocked.
  2. Classification per extension/zip/multi-file; ambiguous/unknown system override select re-plans.
  3. Review dialog summary (items/files/space/conflicts), conflict defaults skip, explicit Rename (proposed ` (1)` target + cue refs), Replace (coral overwrite warning), free-space insufficiency disables confirm, cancel/close leaves library unchanged (snapshot hash equal), Esc/backdrop/focus trap/a11y.
  4. Queue: after confirm switches to Queue; serialized operations, determinate progress/bytes/items, Stop confirmation with Keep running default focus, stopping cleans temp and leaves committed items; waiting Remove; Finished list chips/results; empty state Go to Library; rail badge; status bar.
  5. Filesystem safety: verify copied ROMs appear after reload; no `.r36tools-add-*` temp/backup leftovers; existing files untouched on skip; replace only explicit; source hash/size revalidation; cancel/failure cleanup; logs `add`/`queue` JSONL entries; no temp in library hidden dirs.
  6. Scope notes Phase 4–7 not implemented; fixture copy test not modifying `/home/camilo1505/roms-r36h-dev`.
  7. Recorded verification table with actual commands/results from Task 5 (Rust test count, build, Playwright checks, temporary fixture copy smoke test, logs).
- Verification controller must run:
  - `cargo test --workspace`
  - `npm run build`
  - Headless Playwright script against built app/preview with Tauri IPC mocked: library loaded state, Add ROMs button/picker cancel + plan, review dialog summary/conflicts/default skip/rename/replace/space callout/system override replan, start operation switches Queue, queue rendering Running/Waiting/Finished, stop confirmation, remove waiting, finished toast, dropzone drag class + `view.addRomFiles`, accessible names/focus, 960px no horizontal scroll, dark/light tokens; record checks/screenshots under /tmp only.
  - End-to-end real core smoke on a temporary copy of a small part of the dev fixture (or temporary fixture): plan + execute add (new file, conflict skip/rename/replace, cancel) and inspect logs JSONL; never modify `/home/camilo1505/roms-r36h-dev`.
- Commit: `docs: add phase 3 QA guide and documentation`
