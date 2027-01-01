# R36Tools — Phase 4: Trash, Restore, Persistent History and Undo — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use `subagent-driven-development` to implement this plan task-by-task. Steps use checkbox (`- [x]`) syntax for tracking. Use only explicit free models from `AGENTS.md` for subagents.
>
> **Branch:** `feat/phase-4-trash-history` (already created from `main`). Do **not** merge or push without user approval.
>
> **Working tree warning:** `.docs/design/2026-12-25-r36tools-design-bible.md`, `.docs/specs/2026-12-25-r36tools-design.md` and untracked `AGENTS.md` already contain user/Phase 4 ruling updates. Do not discard them.

**Goal:** Implement Phase 4 of R36Tools: move complete ROM items (all multi-file set files plus multimedia referenced by their `gamelist.xml` entry) to `.r36tools/trash/` on the same library with portable manifests; restore with conflict reporting and no overwrites; permanently delete / empty trash only with explicit confirmation; persist operation history in SQLite at `<data_dir>/r36tools.db` with migrations; record Phase 3 Add ROMs, Phase 2 Apply metadata (audit only), trash/restore/delete and undo operations; implement validated undo for Trash, Restore and Add (no Replace); add History/Trash UI and Library bulk delete entry points.

**Architecture:** New core modules `trash.rs`, `history.rs` and `undo.rs` own filesystem transactions, portable trash manifests, SQLite history and undo validation. `gamelist.rs` gains safe remove/insert-entry APIs preserving unknown XML. `add_roms.rs` / `metadata.rs` record applied file, media and gamelist state needed for Add undo. `src-tauri` generalizes the serialized queue to run add/trash/restore/delete/undo operations, records finished operations in history and exposes typed Tauri commands with expiring pending plans. The frontend adds a History view (tabs History / Trash), trash/restore/delete/undo dialogs, and Library multi-select + row/detail Delete + Delete key bulk Move to Trash.

**Tech Stack:** Rust edition 2024 (`r36-core`, Tauri 2), `rusqlite` 0.44 bundled (already a direct dependency in `r36-core`), `sha2` + `chrono` + `tempfile`, TypeScript strict + Vite, vanilla CSS using existing tokens, Playwright headless with mocked Tauri IPC for UI verification.

**Spec:** `.docs/specs/2026-12-25-r36tools-design.md` (FR-09, FR-10, FR-15, FR-16, FR-17, FR-18, §4.4, §4.5, §7, §8, §9) and `.docs/design/2026-12-25-r36tools-design-bible.md` (§3.3, §4.8, §5.5, §5.6, §5.7, §6.2, §7, §8, §9). Phase 1–3 behavior and tests remain working. Phases 5–7 are out of scope.

## Global Constraints and Rulings

- UI language is **English**; no emoji; semantic CSS tokens only (no raw colors outside token definitions); accessible names, visible focus, `prefers-reduced-motion`; sentence case; existing modal/toast/format/table patterns.
- **Nothing is overwritten or permanently deleted without explicit confirmation.** Restore conflicts never overwrite; Empty trash and Delete permanently require a destructive confirmation (with explicit acknowledgement checkbox) and are irreversible. Every write is planned before execution; plans expire (15 min TTL, prune 30 min) and are held in memory in `AppState`.
- **All mutations run through the serialized operation queue** (`src-tauri/src/queue.rs`), one operation at a time. Add, Trash, Restore, Delete permanently, Empty trash and Undo are queued operations and appear in Queue + History.
- **Trash scope:** a trash item is a complete ROM item: all files listed by the scanner (`RomEntry.files`, including `.cue`/`.gdi`/`.m3u` referenced files) plus all existing media files referenced by its `gamelist.xml` `<game>` entry (`gamelist::is_media_field`). Incomplete ROMs are blocked from trash (never partial). Media referenced by another remaining `<game>` entry in the same `gamelist.xml` stays in place with a warning. Media paths outside the system folder, traversal, or symlinks are never moved (warning, left in place). ROM file paths that escape via symlink block the item.
- **Trash layout:** `<library>/.r36tools/trash/<trash-id>/manifest.json` and `<library>/.r36tools/trash/<trash-id>/files/<library-relative-original-path>`. Item directories are created under `.tmp-<trash-id>` while moving and atomically renamed to `<trash-id>` after the gamelist update and manifest write; delete `.tmp-*` on failure/cancel. Trash listing ignores hidden/incomplete directories and reports manifest warnings. Same-filesystem `fs::rename` moves; no copy/delete fallback. Manifests are portable: `library_root` is informational only, all other paths are library-relative (`system/file`) or trash-relative (`<id>/files/...`) with schema version, original path, system, type, format, size, timestamps, operation id, file checksums and the exact gamelist entry.
- **Gamelist rulings:** Trashing removes the ROM's `<game>` entry from `<system>/gamelist.xml` (backup original in `<library>/.r36tools/backups/trash/<op-id>/<system>/gamelist.xml`) and stores the exact entry XML in the manifest. Restoring re-inserts that entry (only if absent; if an entry for the same path was manually re-added, keep it and warn). Unknown XML elements/attributes are preserved. If no `<game>` existed, manifest records `existed: false` and restore does nothing to gamelist. Gamelist save failures roll back moved files and restore the backup. `gamelist.xml` hashes use the existing FNV-1a `original_hash()`; missing file hashes as `"missing"`.
- **Restore conflict ruling (user):** if any original path is occupied, report conflict; UI conflict dialog shows the occupied path(s), an explanation and **Cancel only** (no "Restore with new name"). Never overwrite. The spec allows this via "where supported by core".
- **Undo rulings:**
  - Move to Trash → undo restores the items trashed by that operation (same validation as restore plus strict unchanged checks).
  - Restore → undo moves the restored item(s) back to Trash with the same manifest/trash id and removes the gamelist entry it re-inserted.
  - Add ROMs → undo only when no Replace was used; moves all added ROM files to new Trash items and reverts the gamelist entry/media that Add applied. Reject with explanation if added files, added media, or gamelist changed since (hashes/hash check).
  - Any Add using Replace → not reversible (`reversible: false`, no Undo button).
  - Permanent delete / Empty trash → never reversible.
  - Undo operations are themselves recorded in History (`operation_type: "undo"`, `undo_of` original). They are not themselves undoable; original operation becomes `undo_state: "used"` (`undone_by` undo op id) only when the undo completed (or partially completed with processed items). Failed/cancelled undo leaves original undoable if unchanged.
  - Validation failures return a concrete reason (e.g. `Undo unavailable: files changed after this operation.`, `Undo unavailable: gamelist.xml changed after this operation.`, `Undo unavailable: an original path is occupied.`, `Undo unavailable: a trashed file is missing.`, `Undo unavailable: this operation used Replace and cannot be undone.`, `Undo unavailable: this operation was already undone.`). List view may use quick stat/hash checks; plan and execution always run full SHA-256 validation before writing. If state changed between plan and execution, execution fails before writing.
- **History rulings (user):** SQLite DB at `AppPaths::history_db_path()` = `<data_dir>/r36tools.db` (`~/.local/share/r36tools/r36tools.db` by default), with `schema_migrations` table and `PRAGMA user_version`. Record every queued operation at finish (completed / cancelled / failed / partially_completed), trash/restore/delete/undo results, and Phase 2 `Apply metadata` as a non-undoable audit entry (`operation_type: "apply_metadata"` with applied ROM/system/field/media counts). Phase 2 backups remain in `.r36tools/backups` untouched. History persists across restarts. Queue operation ids must be unique across restarts: change from `op-0001` to `op-<unix_millis>-<counter>` (update Phase 3 tests). History records date/timestamp, library root/name (device label), operation type/title, plan summary, affected paths, result/message, state, counts, reversible flag, undo state/data. History list is newest-first; filter client-side by search/device/result where useful; command returns enough detail for row expansion.
- **Logs:** add categories `trash` and `history` (existing `add`, `queue`, `library`, `launchbox`, `metadata`, `ui`, `app`, `settings` unchanged). Log each plan/execution step, item operations, gamelist updates, rollbacks, manifest writes, history records, undo validation failures. Never log secrets/file contents.
- **Preserve media/metadata:** backups retained; do not touch unrelated media or gamelist entries; unknown gamelist fields preserved; media referenced by another remaining ROM left in place.
- **Dev fixture:** `/home/camilo1505/roms-r36h-dev` must never be modified. All tests/smoke use `tempfile` copies. Record fixture snapshot checksum in QA.
- **Preserve prior behavior:** do not regress Add ROMs, metadata, queue, library, settings, logs. Run full `cargo test --workspace` and `npm run build`. Update README and create `.docs/qa/2027-01-01-phase-4-qa.md` with checklist and recorded verification.
- **No commits?** Commit task-by-task on `feat/phase-4-trash-history` is allowed; do **not** merge/push until user approves.

---

## Exact Core Interfaces

### `r36-core/src/gamelist.rs` additions

```rust
impl GameList {
    /// Removes the `<game>` matching `game_path` (normalized) and returns its
    /// serialized XML (`<game>...</game>`), preserving unknown children/attrs.
    pub fn remove_game(&mut self, game_path: &str) -> Option<String>;

    /// Inserts a serialized `<game>...</game>` entry parsed without DTDs.
    /// Errors on malformed XML, non-`<game>` root, or duplicate normalized path.
    pub fn insert_game_xml(&mut self, entry_xml: &str) -> Result<()>;
}
```

Add unit tests for roundtrip remove/insert, unknown fields/attributes preservation, duplicate rejection, malformed/DOCTYPE rejection, and byte-identical serialization for unchanged docs where possible.

### `r36-core/src/trash.rs`

```rust
pub const TRASH_CATEGORY: &str = "trash";
pub const TRASH_DIR: &str = ".r36tools/trash";
pub const TRASH_MANIFEST_NAME: &str = "manifest.json";
pub const TRASH_MANIFEST_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrashFileKind { Rom, Media }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrashPlanFile { pub path: String, pub kind: TrashFileKind, pub size_bytes: u64 }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrashPlanItem {
    pub id: String,                 // library-relative rom id (scanner id)
    pub system_id: String,
    pub title: String,
    pub format: RomFormat,
    pub primary_path: String,       // library-relative
    pub files: Vec<TrashPlanFile>,  // rom + media, library-relative; deduped
    pub size_bytes: u64,
    pub warnings: Vec<String>,
    pub blocked: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct TrashPlanSummary {
    pub total_items: usize,
    pub ready_items: usize,
    pub blocked_items: usize,
    pub total_files: usize,
    pub rom_files: usize,
    pub media_files: usize,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrashPlan {
    pub id: String,
    pub root: String,
    pub created_at: String,
    pub expires_at: String,
    pub items: Vec<TrashPlanItem>,
    pub summary: TrashPlanSummary,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrashManifestFile {
    pub original_path: String, // library-relative (e.g. "psx/game.cue")
    pub trash_path: String,    // trash-relative (e.g. "<id>/files/psx/game.cue")
    pub kind: TrashFileKind,
    pub size_bytes: u64,
    pub sha256: String,
    pub modified_at: i64,      // unix seconds at trash time (for quick validation)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrashManifestGamelist {
    pub system_id: String,
    pub game_path: String,          // "./game.cue"
    pub existed: bool,
    pub entry_xml: Option<String>,  // exact serialized <game>...</game>
    pub gamelist_hash_after: String,// FNV hash after removal, or "missing"
    pub backup_path: Option<String>,// library-relative backup path
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrashManifest {
    pub schema_version: u32,
    pub id: String,             // trash-<millis>-<counter>
    pub operation_id: String,   // history/queue operation id
    pub library_root: String,   // informational only; never used to resolve paths
    pub system_id: String,
    pub rom_id: String,         // library-relative
    pub title: String,
    pub format: RomFormat,
    pub kind: String,           // "rom"
    pub size_bytes: u64,
    pub created_at: String,     // RFC3339 UTC
    pub files: Vec<TrashManifestFile>,
    pub gamelist: Option<TrashManifestGamelist>,
    pub media_warnings: Vec<String>,
}

// DTOs for Trash tab
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrashFileEntry {
    pub original_path: String,
    pub kind: TrashFileKind,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrashItemSummary {
    pub id: String,
    pub operation_id: String,
    pub system_id: String,
    pub system_name: String,
    pub title: String,
    pub primary_filename: String,
    pub primary_path: String,
    pub format: RomFormat,
    pub size_bytes: u64,
    pub created_at: String,
    pub files: Vec<TrashFileEntry>,
    pub media_count: usize,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct TrashSnapshot {
    pub root: String,
    pub items: Vec<TrashItemSummary>,
    pub total_items: usize,
    pub total_bytes: u64,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct TrashOperationResult {
    pub status: AddOperationStatus, // completed | cancelled | failed
    pub items_trashed: usize,
    pub files_moved: usize,
    pub bytes_moved: u64,
    pub items_skipped: usize,
    pub trash_ids: Vec<String>,
    pub warnings: Vec<String>,
    pub error: Option<String>,
    pub duration_ms: u64,
    pub gamelist_hashes_after: Vec<GamelistHash>, // per system touched, final state
    pub trashed_items: Vec<TrashedItemRecord>,    // for history/undo
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GamelistHash { pub system_id: String, pub gamelist_path: String, pub hash: String }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrashedItemRecord {
    pub trash_id: String,
    pub rom_id: String,
    pub system_id: String,
    pub primary_path: String,
    pub files: Vec<String>, // library-relative original paths
    pub size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestorePlanItem {
    pub trash_id: String,
    pub title: String,
    pub system_id: String,
    pub primary_path: String,
    pub size_bytes: u64,
    pub files: Vec<TrashFileEntry>,
    pub restorable: bool,
    pub conflict_paths: Vec<String>, // library-relative occupied destination paths
    pub error: Option<String>,
    pub warnings: Vec<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct RestorePlanSummary {
    pub total_items: usize, pub restorable_items: usize, pub conflicted_items: usize,
    pub total_files: usize, pub total_bytes: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestorePlan {
    pub id: String, pub root: String, pub created_at: String, pub expires_at: String,
    pub items: Vec<RestorePlanItem>, pub summary: RestorePlanSummary, pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestoredItemRecord {
    pub trash_id: String,
    pub rom_id: String,
    pub system_id: String,
    pub primary_path: String,
    pub manifest: TrashManifest,        // full snapshot for Undo Restore
    pub entry_inserted: bool,           // restore inserted gamelist entry
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct RestoreOperationResult {
    pub status: AddOperationStatus,
    pub items_restored: usize,
    pub files_moved: usize,
    pub bytes_moved: u64,
    pub items_blocked: usize,
    pub warnings: Vec<String>,
    pub error: Option<String>,
    pub duration_ms: u64,
    pub restored_items: Vec<RestoredItemRecord>,
    pub gamelist_hashes_after: Vec<GamelistHash>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeletePlanItem {
    pub trash_id: String, pub title: String, pub system_id: String,
    pub primary_path: String, pub size_bytes: u64, pub files: Vec<TrashFileEntry>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct DeletePlanSummary {
    pub total_items: usize, pub total_files: usize, pub total_bytes: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeleteTrashPlan {
    pub id: String, pub root: String, pub created_at: String, pub expires_at: String,
    pub empty_trash: bool, pub irreversible: bool,
    pub items: Vec<DeletePlanItem>, pub summary: DeletePlanSummary, pub warnings: Vec<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct DeleteTrashResult {
    pub status: AddOperationStatus,
    pub items_deleted: usize, pub files_deleted: usize, pub bytes_deleted: u64,
    pub deleted_trash_ids: Vec<String>, pub warnings: Vec<String>,
    pub error: Option<String>, pub duration_ms: u64,
}
```

Public functions:

```rust
pub fn plan_trash(root: &Path, rom_ids: &[String], logger: Option<&Logger>) -> Result<TrashPlan>;
pub fn execute_trash_plan(
    plan: &TrashPlan,
    operation_id: &str,
    logger: Option<&Logger>,
    cancel: Option<&AtomicBool>,
    progress: Option<&mut dyn FnMut(&TrashProgress)>,
) -> Result<TrashOperationResult>;
pub fn list_trash(root: &Path, logger: Option<&Logger>) -> Result<TrashSnapshot>;
pub fn read_trash_manifest(root: &Path, trash_id: &str) -> Result<TrashManifest>; // validates id/path
pub fn plan_restore(root: &Path, trash_ids: &[String], logger: Option<&Logger>) -> Result<RestorePlan>;
pub fn execute_restore_plan(
    plan: &RestorePlan, operation_id: &str, logger: Option<&Logger>,
    cancel: Option<&AtomicBool>, progress: Option<&mut dyn FnMut(&TrashProgress)>,
) -> Result<RestoreOperationResult>;
pub fn plan_delete_trash(root: &Path, trash_ids: &[String], empty_trash: bool, logger: Option<&Logger>) -> Result<DeleteTrashPlan>;
pub fn execute_delete_plan(
    plan: &DeleteTrashPlan, operation_id: &str, logger: Option<&Logger>,
    cancel: Option<&AtomicBool>, progress: Option<&mut dyn FnMut(&TrashProgress)>,
) -> Result<DeleteTrashResult>;
```

`TrashProgress` can be `pub type TrashProgress = AddProgress;` (reuse phase/message/counts) or a small struct with same fields. Implementer should keep queue progress shape (`phase`, item/file indices/totals, bytes, current_file, message).

Internal shared helpers (pub(crate) or in `trash.rs`):
- Path validation: reuse/centralize `validate_relative_path` + containment such that any moved/manifest path rejects absolute, `\`, NUL, empty/`.`/`..` components, paths escaping canonical root/system, and symlinks (use `symlink_metadata`; symlink ROM blocks; symlink media skipped with warning; manifest files must be regular files inside allowed dirs).
- `collect_media_for_rom(system_dir, gamelist, game_path, rom_files, root_canonical)` reads the `<game>` media fields via `GameList`/`MetadataFields`, resolves each value relative to the system dir (strip leading `./`, reject escapes), skips non-existent with warning, skips files referenced by any other remaining `<game>` (warning `Media file is still referenced by another ROM and was left in place: <path>`), dedupes, never duplicates ROM files.
- `trash_gamelist_backup(root, operation_id, system_id, gamelist_path)` -> library-relative path under `.r36tools/backups/trash/<operation_id>/<system_id>/gamelist.xml`.
- Atomic gamelist writes via `GameList::save_atomic`; temp+rename manifest write; per-item rollback of moved files and gamelist restore from backup.
- `sha256_file(path)` implemented in core (duplicate small helper or expose from add_roms as `pub(crate)`).

**Execution semantics (must be tested):**
- Trash planning validates paths/ROM completeness and never writes. Unknown rom id → blocked item with error; all items blocked still returns plan (UI disables confirm). Incomplete ROM blocked with error `Incomplete multi-file ROM: <id>`. Missing media not listed; warnings recorded. If no `<game>` entry, no gamelist change.
- Trash execution revalidates each item (files exist/inside root, not symlinks, no conflict with existing trash dir; unique trash id generated `trash-<millis>-<counter>`), computes SHA-256 and moves files with `fs::rename` into `.tmp-<id>/files/...`, removes gamelist entry in one atomic save per item (backup before), updates manifest with entry XML/hash_after, writes manifest atomically, renames `.tmp-<id>` → `<id>`. On any failure/cancel mid-item, move files back, restore gamelist from backup if written, remove temp dir, leave library unchanged for that item. Completed earlier items stay; stop and report `Failed`/`Cancelled` with records. Report `error` and `warnings`; never mark failed item trashed.
- Trash manifest `trash_path` is relative to `.r36tools/trash` (no traversal) and includes all moved files. `modified_at` and hashes enable undo validation.
- Restore plan reads manifests; validates manifest schema/paths/files existence (inside trash id dir) and destination availability; occupied destination → `restorable: false`, `conflict_paths` list, `error: "Original path is occupied: <path>"`. Missing trash file/manifest → error. Never writes. Duplicate trash ids deduped; unknown id error item/blocked. Plan includes warnings for missing media etc. Restore plan can include conflicts; command allows plan creation; UI shows conflict dialog Cancel-only when selected item conflicted.
- Restore execution revalidates per item, moves files back to originals (creating parent dirs only for existing library structure), re-inserts stored `<game>` entry when `existed` and current gamelist lacks it (if present, keep existing and warn), writes gamelist atomically after backup under `.r36tools/backups/restore/<op-id>/`, then deletes trash item dir. On failure rollback moved files (back to trash), gamelist backup restore; temp clean; completed earlier items stay. Result records full manifest snapshot + `entry_inserted` for undo.
- Delete plan lists exact items/files/bytes; `empty_trash` grabs all valid trash items (error if empty); `irreversible: true`. Execution revalidates each trash dir lies under `.r36tools/trash` and removes only that item dir with `fs::remove_dir_all` (reject symlinks escaping), checks cancellation between items; partial cancellation returns cancelled with deleted records; never touches library files.
- `list_trash` ignores `.tmp-*`; malformed manifests are skipped and reported in `warnings` (with file name), not fatal. Sort newest-first by created_at then id.

### `r36-core/src/history.rs`

```rust
pub const HISTORY_CATEGORY: &str = "history";
pub const HISTORY_DB_FILE: &str = "r36tools.db";
pub const HISTORY_SCHEMA_VERSION: i64 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HistoryState { Completed, Cancelled, Failed, PartiallyCompleted }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UndoState { None, Available, Used, Unavailable }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HistoryOperationType { AddRom, Trash, Restore, DeletePermanent, EmptyTrash, Undo, ApplyMetadata }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewHistoryOperation {
    pub id: String,                  // queue operation id (unique across restarts)
    pub created_at: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub library_root: String,
    pub library_name: String,
    pub operation_type: HistoryOperationType,
    pub title: String,
    pub state: HistoryState,
    pub plan_json: String,           // serialized plan/summary
    pub result_json: Option<String>, // serialized result
    pub result_message: Option<String>,
    pub plan_summary: String,        // human summary for UI
    pub affected_paths: Vec<String>, // library-relative or descriptive; stored JSON
    pub warnings: Vec<String>,
    pub items_count: usize,
    pub files_count: usize,
    pub bytes: u64,
    pub reversible: bool,
    pub undo_data_json: Option<String>, // required when reversible
    pub undo_of: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HistoryOperation { /* all persisted fields above plus
    pub undo_state: UndoState,
    pub undo_reason: Option<String>,
    pub undone_by: Option<String>,
*/ }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct HistoryFilter {
    pub library_root: Option<String>,
    pub search: Option<String>,
    pub result: Option<HistoryState>,
    pub limit: Option<usize>, // default 200, max 1000
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub id: String,
    pub created_at: String,
    pub finished_at: Option<String>,
    pub library_root: String,
    pub library_name: String,
    pub operation_type: HistoryOperationType,
    pub title: String,
    pub state: HistoryState,
    pub result_message: Option<String>,
    pub plan_summary: String,
    pub affected_paths: Vec<String>,
    pub warnings: Vec<String>,
    pub items_count: usize,
    pub files_count: usize,
    pub bytes: u64,
    pub reversible: bool,
    pub undo_state: UndoState,
    pub undo_available: bool,
    pub undo_reason: Option<String>,
    pub undo_of: Option<String>,
    pub undone_by: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistorySnapshot {
    pub operations: Vec<HistoryEntry>,
    pub devices: Vec<String>, // distinct library_root/library_name labels present
    pub warnings: Vec<String>,
}

pub struct HistoryStore { /* Mutex<rusqlite::Connection> */ }
impl HistoryStore {
    pub fn open(path: &Path) -> Result<Self>;
    pub fn open_in_memory() -> Result<Self>;
    pub fn schema_version(&self) -> Result<i64>;
    pub fn record(&self, entry: &NewHistoryOperation) -> Result<HistoryOperation>;
    pub fn get(&self, id: &str) -> Result<Option<HistoryOperation>>;
    pub fn list(&self, filter: &HistoryFilter) -> Result<Vec<HistoryOperation>>;
    pub fn mark_undone(&self, operation_id: &str, undo_operation_id: &str) -> Result<()>;
    pub fn set_undo_state(&self, operation_id: &str, state: UndoState, reason: Option<&str>) -> Result<()>;
    pub fn set_error(&self, id: &str, error: &str) -> Result<()>; // optional audit update
}
```

**SQLite migrations (v1):**

```sql
CREATE TABLE IF NOT EXISTS schema_migrations (
  version INTEGER PRIMARY KEY,
  applied_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS operations (
  id TEXT PRIMARY KEY,
  created_at TEXT NOT NULL,
  started_at TEXT,
  finished_at TEXT,
  library_root TEXT NOT NULL,
  library_name TEXT NOT NULL,
  operation_type TEXT NOT NULL,
  title TEXT NOT NULL,
  state TEXT NOT NULL,
  plan_json TEXT NOT NULL,
  result_json TEXT,
  result_message TEXT,
  plan_summary TEXT NOT NULL,
  affected_paths_json TEXT NOT NULL,
  warnings_json TEXT NOT NULL,
  items_count INTEGER NOT NULL DEFAULT 0,
  files_count INTEGER NOT NULL DEFAULT 0,
  bytes INTEGER NOT NULL DEFAULT 0,
  reversible INTEGER NOT NULL DEFAULT 0,
  undo_state TEXT NOT NULL DEFAULT 'none',
  undo_reason TEXT,
  undo_data_json TEXT,
  undo_of TEXT,
  undone_by TEXT,
  error TEXT
);
CREATE INDEX IF NOT EXISTS idx_operations_created_at ON operations(created_at DESC);
CREATE INDEX IF NOT EXISTS idx_operations_library ON operations(library_root, created_at DESC);
```

- `HistoryStore::open` creates parent dir, opens connection, enables `foreign_keys`/WAL where possible, applies unapplied migration versions in transactions, sets `PRAGMA user_version = 1`, records `schema_migrations`. Idempotent reopen. Expose `schema_version()` returning user_version. Tests: fresh DB schema/migrations, reopen persistence, record/get/list/filter ordering, mark_undone, unique id conflict error, malformed filter handling, in-memory.
- `AppPaths::history_db_path(&self) -> PathBuf` = `data_dir.join("r36tools.db")` with test.

### `r36-core/src/undo.rs`

```rust
pub const UNDO_CATEGORY: &str = "history";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UndoPlanItem {
    pub kind: String, // "trash_restore" | "restore_to_trash" | "add_to_trash"
    pub title: String,
    pub system_id: String,
    pub paths: Vec<String>,
    pub files: Vec<TrashFileEntry>, // sizes/kinds
    pub size_bytes: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct UndoPlanSummary {
    pub total_items: usize, pub total_files: usize, pub total_bytes: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UndoPlan {
    pub id: String,
    pub root: String,
    pub operation_id: String,
    pub operation_title: String,
    pub operation_type: HistoryOperationType,
    pub action: String, // "undo_trash" | "undo_restore" | "undo_add"
    pub items: Vec<UndoPlanItem>,
    pub summary: UndoPlanSummary,
    pub undoable: bool,
    pub reason: Option<String>,
    pub created_at: String,
    pub expires_at: String,
    pub warnings: Vec<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct UndoOperationResult {
    pub status: AddOperationStatus,
    pub items_processed: usize,
    pub files_moved: usize,
    pub bytes_moved: u64,
    pub warnings: Vec<String>,
    pub error: Option<String>,
    pub duration_ms: u64,
    pub trashed_items: Vec<TrashedItemRecord>,   // for undo trash -> restore, or undo add -> new trash
    pub restored_items: Vec<RestoredItemRecord>, // for undo restore -> trash
    pub created_trash_ids: Vec<String>,
    pub gamelist_hashes_after: Vec<GamelistHash>,
}

pub fn plan_undo(
    root: &Path,
    operation: &HistoryOperation,
    now: chrono::DateTime<chrono::Utc>,
    logger: Option<&Logger>,
) -> Result<UndoPlan>; // validates availability and gathers item details; id filled by command
pub fn validate_undo_quick(root: &Path, operation: &HistoryOperation) -> Result<(), String>; // for history list: existence/size/mtime/gamelist hash, no hashing
pub fn validate_undo_full(root: &Path, operation: &HistoryOperation, logger: Option<&Logger>) -> Result<UndoPlan, String>;
pub fn execute_undo_plan(
    root: &Path,
    plan: &UndoPlan,
    operation_id: &str, // new undo operation history id
    source_operation: &HistoryOperation,
    logger: Option<&Logger>,
    cancel: Option<&AtomicBool>,
    progress: Option<&mut dyn FnMut(&TrashProgress)>,
) -> Result<UndoOperationResult>;
```

Undo data JSON shapes (stored in `operations.undo_data_json`, serde tagged by action):

```rust
#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum StoredUndoData {
    UndoTrash {
        items: Vec<TrashedItemRecord>,
        gamelist_hashes_after: Vec<GamelistHash>,
    },
    UndoRestore {
        items: Vec<RestoredItemRecord>,
        gamelist_hashes_after: Vec<GamelistHash>,
    },
    UndoAdd {
        added_items: Vec<AddAppliedItem>,       // destinations + file hashes
        media_files: Vec<AppliedFile>,          // library-relative media with hashes
        gamelist_states: Vec<AddGamelistState>, // hash per touched system after Add
        used_replace: bool,
    },
}
```

Validation rules:
- `UndoTrash`: source state completed/partially_completed; not already used; undo data items non-empty. For each TrashedItemRecord read manifest by trash_id; manifest files exist under trash dir, sha256 + size match manifest, original destination paths free, gamelist current hash equals expected `gamelist_hashes_after` for each touched system (for quick: file exists/size/mtime and gamelist hash; full: sha256). Quick mode failure reasons same. If any fails, `validate_undo_full` returns Err(reason). Execution revalidates full; then restores items (like restore execution but strict hash check; re-insert gamelist entries with hash checks; remove trash dirs), records result; on completion queue/history marks source used. Undo op history has `undo_of`, non-reversible.
- `UndoRestore`: validate each `RestoredItemRecord.manifest` files exist at original paths with hashes, trash id dir absent, gamelist current hash equals recorded `gamelist_hashes_after`; then create `.tmp-<id>/files`/manifest (move files back to trash), remove gamelist entry if `entry_inserted` (save with backup), rename temp to `<id>`, result `trashed_items`/`restored_items`? Use `restored_items`? For undo restore, report `trashed_items` as list of trashed records and `created_trash_ids`; UI result message "Moved 1 item back to Trash". Queue result can wrap `UndoOperationResult`.
- `UndoAdd`: if `used_replace` true reject reason. Validate added destination files exist and hashes match `AddAppliedItem.files`; validate `media_files` exist and hashes match (if any); validate each `gamelist_states` current hash equals recorded hash; every added rom currently exists in library scan and not incomplete; then perform trash transaction (same internal routine as normal trash) for added items using current `<game>` entry/media (or if no gamelist entry, manifest gamelist exists=false), using new trash ids and `operation_id = undo operation id`, remove gamelist entries, write manifests; library reverts added ROMs/media/gamelist. Note: since `gamelist_states` unchanged since Add, whatever Add applied is still there and is removed/trashed atomically. Undo Add trash items are restorable via Trash tab (restoring brings back added ROM + media + gamelist entry). Record `trashed_items`/`created_trash_ids` and gamelist hashes after. For quick validation use sizes/mtimes and gamelist hashes; full uses sha256.
- When `plan_undo` called for unavailable operation, return Ok(UndoPlan { undoable:false, reason: Some(...) }) so command/UI can show concrete reason; execution never called when unavailable. Commands must revalidate full in `plan_undo` and again execution.

### `add_roms.rs` / `metadata.rs` extensions for Add undo

Add to `add_roms.rs` (serde defaults so existing tests/constructors compile with `..Default::default()` where possible; update all literal constructors in tests/commands):

```rust
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppliedFile { pub path: String, pub size_bytes: u64, pub sha256: String } // path library-relative
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddAppliedItem {
    pub id: String, pub system_id: String, pub title: String, pub format: RomFormat,
    pub files: Vec<AppliedFile>, // destination files with content hashes (add/rename only)
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddGamelistState { pub system_id: String, pub gamelist_path: String, pub hash: String }
// fields added to AddOperationResult:
#[serde(default)] pub added_items: Vec<AddAppliedItem>,
#[serde(default)] pub media_files: Vec<AppliedFile>, // media newly written by metadata apply (system/rel)
#[serde(default)] pub gamelist_states: Vec<AddGamelistState>,
#[serde(default)] pub used_replace: bool,
```

- During copy for Add/Rename, record destination library-relative paths + computed SHA-256 of written content (if existing copy already computes source sha, capture written bytes hash; rewritten `.cue`/`.gdi`/`.m3u` must hash rewritten output). For Replace set `used_replace = true` and do not include replaced item in `added_items` (or include but reversible false). If an item is cancelled during copy, don't record partial item; record only committed items.
- After metadata apply (after all system groups), if `media_downloaded` non-empty for a system, for each `system_id/<rel>` compute size + SHA-256 and collect `media_files`; preserve warnings. Then for every affected system (systems of committed Add/Rename items, or all systems touched by metadata) load `<root>/<system>/gamelist.xml` and record `AddGamelistState { system_id, gamelist_path: "<system>/gamelist.xml", hash }` (`GameList::load(...).original_hash()` or `"missing"`). Record even if metadata not applied to detect later gamelist edits.
- Ensure default `AddOperationResult` handles new fields empty. Update `AddOperationResult` JSON tests and src-tauri queue tests.

Metadata apply: no signature break required for Phase 4 undo if add executor computes media hashes using result.media_downloaded and plan/gamelist; but consider adding `pub fn metadata_gamelist_hash` helper or use `GameList::load`. If `media_downloaded` strings are system-relative for each call (verify) prefix `system_id`. Phase 2 `apply_metadata_plan` command records audit entry with `applied_rom_ids.len()`, `fields_added`, `media_downloaded.len()`, system, gamelist path; does not become reversible.

### `src-tauri` queue generalization

`QueueJob.result` changes from `Option<AddOperationResult>` to `Option<QueueOperationResult>`:

```rust
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
pub enum QueueOperationResult {
    Add(AddOperationResult),
    Trash(TrashOperationResult),
    Restore(RestoreOperationResult),
    DeleteTrash(DeleteTrashResult),
    Undo(UndoOperationResult),
}
```

Union serializes as `{"operation":"add","status":"completed",...}` (or tag name `operation`; keep TS types in sync). Queue `kind` strings: `"add_roms"`, `"trash"`, `"restore"`, `"delete_trash"` (title `Delete N items permanently` or `Empty trash`), `"undo"`.

- Operation ids `op-<unix_millis>-<counter>` (process-global atomic counter; update tests, QA docs). Include kind/root/title. Existing QueueJob/QueueProgress/QueueSnapshot fields preserved; result type updated. Update `src/queue.ts` handling by operation kind; keep Running/Waiting/Finished cards, progress, cancel/remove/dismiss, toasts, status; add result formatting for trash/restore/delete/undo. Error/status semantics preserved.
- Queue manager accepts generic task enum:

```rust
pub enum QueueTask {
  Add { plan: AddPlan, decisions: Vec<AddItemDecision> },
  Trash { plan: TrashPlan },
  Restore { plan: RestorePlan },
  DeleteTrash { plan: DeleteTrashPlan },
  Undo { plan: UndoPlan, source: HistoryOperation },
}
```
  `enqueue_add` remains as convenience; add enqueue methods for each. Worker executes via executor closure with generic progress callback `OperationProgress` (fields same as QueueProgress input; adapt `AddProgress`/trash progress). Production executor dispatches to core functions:
  - Add: existing launchbox metadata apply via `execute_add_plan_with_metadata`.
  - Trash: `execute_trash_plan(plan, operation_id, logger, cancel, progress)`.
  - Restore: `execute_restore_plan(...)`.
  - Delete: `execute_delete_plan(...)`.
  - Undo: `execute_undo_plan(root, plan, operation_id, source, logger, cancel, progress)`.
- Queue needs `HistoryStore` Arc and history recording on finish. For each operation, build `NewHistoryOperation` with finished state mapping:
  - result status completed + no error → Completed; cancelled → Cancelled; failed → Failed; partially completed? Determine for Add: `AddOperationResult.status` failed/cancelled but `items_added+items_renamed >0` → PartiallyCompleted (if failed) / Cancelled maybe with partial? For UI chip `Partially completed` use PartiallyCompleted when any processed >0 and status failed. For Trash/Restore/Undo same: processed>0 + failed/cancelled → PartiallyCompleted? Spec chip has Partially completed; keep Cancelled when user cancelled? Requirement says cancelled chip; use Cancelled if status Cancelled regardless processed, PartiallyCompleted if Failed with processed>0. History state UI maps.
  - `plan_json`: serialize plan/task; `result_json`: serialize QueueOperationResult; `plan_summary` human string from plan; `affected_paths` from plan; `reversible`: From successful/partial result:
    - Trash: true if `trashed_items` non-empty; undo_data = StoredUndoData::UndoTrash { items: trashed_items, gamelist_hashes_after }.
    - Restore: true if `restored_items` non-empty; undo_data = UndoRestore { items, gamelist_hashes_after }.
    - Add: true if `!used_replace && !added_items.is_empty()`; undo_data = UndoAdd { added_items, media_files, gamelist_states, used_replace:false }; if used_replace false. If metadata failed after copy still reversible for added items? yes if added_items non-empty and no replace; allow undo. If only metadata failed and no items added, not reversible.
    - DeleteTrash: false.
    - Undo: false, undo_of = Some(source id).
  - `mark_undone(source_id, undo_job_id)` when Undo result status completed or partially with items_processed>0? Only if undo result processed >0; if failed with zero no. Ensure HistoryStore error doesn't fail queue operation fatally: log `history` error and continue (or fallback), but commands expect records. Tests should assert.
  - Start time: `started_at` from job; created_at job.created_at. History finished_at job finished_at.
  - Phase 2 Apply metadata command records audit directly via `HistoryStore::record` with state Completed, title `Apply metadata`, operation_type ApplyMetadata, plan summary `Applied metadata to N ROMs`, affected paths system/roms, counts fields/media, reversible false; log failures under `history` but don't fail apply response if history write fails (return warning? just log).
- Queue integration tests: generic tasks serialize, ordering, cancel waiting/running, history record on finish for add/trash, unique ids, failure/cancel record states, result union JSON.

### Tauri commands and state

Add `AppPaths::history_db_path()` and `AppState` fields:
```rust
pub history: Arc<HistoryStore>,
pub pending_ops: Arc<Mutex<HashMap<String, PendingOperationPlan>>>, // or separate maps
```
`PendingOperationPlan` enum holding plan + created_at for TrashPlan/RestorePlan/DeleteTrashPlan/UndoPlan; store with expiry 15 min, prune 30 min; plan ids `trash-plan-...`, `restore-plan-...`, `delete-plan-...`, `undo-plan-...` unique via existing timestamp+counter helper. In `lib.rs::run` open history store: try `paths.history_db_path()`; on error log `history` error fallback to temp dir until success or in-memory; wrap Arc; pass into queue manager and state. Register new commands in `tauri::generate_handler!`.

Exact commands (snake_case; Tauri arguments camelCase JS):
- `plan_trash(root: String, rom_ids: Vec<String>, state) -> Result<TrashPlan, String>` — validate root/ids, run `plan_trash` in spawn_blocking, store pending plan, log `trash` plan ready, return.
- `start_trash_operation(plan_id: String, state) -> Result<QueueJob, String>` — take pending plan, expiry check, error if all items blocked (`Select at least one valid ROM to move to Trash.`), enqueue, log.
- `get_trash_snapshot(root: String, state) -> Result<TrashSnapshot, String>` — list trash (async/spawn_blocking optional), log `trash` snapshot.
- `plan_restore(root: String, trash_ids: Vec<String>, state) -> Result<RestorePlan, String>` — plan, store pending even with conflicts so UI can show; reject empty ids.
- `start_restore_operation(plan_id: String, state) -> Result<QueueJob, String>` — take pending, reject if summary.restorable_items == 0 (error "This item cannot be restored because its original path is occupied." or generic), enqueue; conflict should never overwrite.
- `plan_delete_trash(root: String, trash_ids: Vec<String>, empty_trash: bool, state) -> Result<DeleteTrashPlan, String>` — if empty_trash list all trash ids (if none error `Trash is empty.`); require nonempty ids; store pending.
- `start_delete_trash_operation(plan_id: String, state) -> Result<QueueJob, String>` — take, enqueue.
- `get_history_snapshot(root_filter: Option<String>, limit: Option<usize>, state) -> Result<HistorySnapshot, String>` — list DB, compute undo availability via `validate_undo_quick` for reversible operations (never mark state; set `undo_state` Available/Unavailable/Used and `undo_reason`), log `history`.
- `plan_undo(root: String, operation_id: String, state) -> Result<UndoPlan, String>` — load operation from history, ensure library_root matches? Use sent `root` as active library; validate full `plan_undo` (returns plan with undoable false/reason rather than error if unavailable; but store pending only if undoable; fill id; log `history`), store pending if undoable; return.
- `start_undo_operation(plan_id: String, state) -> Result<QueueJob, String>` — take pending, verify source operation still exists and undoable full validation before enqueuing? execution also validates; enqueue `QueueTask::Undo { plan, source }`.
- Update `apply_metadata_plan` command to record audit entry after success (using HistoryStore) with fields/media counts. Update `plan_add_roms` / `start_add_operation` unaffected except queue result type; pass history via queue manager.
- Add helper tests in commands.rs for plan expiry/prune with pending ops, plan id shape, new DTO snake_case serialization, error messages.

### Frontend types / API

Update `src/types.ts`:
- `QueueJob.result: QueueOperationResult | null`; define:
```ts
export interface AddOperationResult { status, items_added, items_renamed, items_replaced, items_skipped, files_copied, bytes_copied, warnings, error, duration_ms, metadata_applied, metadata_fields_added, metadata_media_downloaded, added_items?, ... } // full fields optional/defaulted
export type OperationStatus = "completed" | "cancelled" | "failed";
export interface TrashPlanFile { path, kind: "rom" | "media", size_bytes }
export interface TrashPlanItem {...}
export interface TrashPlanSummary {...}
export interface TrashPlan {...}
export interface TrashManifestFile? not needed UI except restored? TrashItemSummary
export interface TrashFileEntry { original_path, kind, size_bytes }
export interface TrashItemSummary {...}
export interface TrashSnapshot {...}
export interface TrashOperationResult {...}
export interface RestorePlanItem {...}; RestorePlanSummary; RestorePlan; RestoreOperationResult
export interface DeletePlanItem/Summary/DeleteTrashPlan/DeleteTrashResult
export interface UndoPlanItem/Summary/UndoPlan/UndoOperationResult
export type HistoryState = "completed"|"cancelled"|"failed"|"partially_completed"
export type UndoState = "none"|"available"|"used"|"unavailable"
export type HistoryOperationType = "add_rom"|"trash"|"restore"|"delete_permanent"|"empty_trash"|"undo"|"apply_metadata"
export interface HistoryEntry {... as Rust}
export interface HistorySnapshot { operations: HistoryEntry[]; devices: string[]; warnings: string[] }
export type QueueOperationResult =
  | ({ operation: "add" } & AddOperationResult)
  | ({ operation: "trash" } & TrashOperationResult)
  | ({ operation: "restore" } & RestoreOperationResult)
  | ({ operation: "delete_trash" } & DeleteTrashResult)
  | ({ operation: "undo" } & UndoOperationResult);
```
`src/api.ts` add wrappers:
`planTrash(root, romIds)`, `startTrashOperation(planId)`, `getTrashSnapshot(root)`, `planRestore(root, trashIds)`, `startRestoreOperation(planId)`, `planDeleteTrash(root, trashIds, emptyTrash)`, `startDeleteTrashOperation(planId)`, `getHistorySnapshot(rootFilter?, limit?)`, `planUndo(root, operationId)`, `startUndoOperation(planId)`.

### Frontend History/Trash view (`src/history.ts` + `index.html` + `src/main.ts` + styles)

- Enable History rail pad: replace disabled placeholder with `data-rail-view="history"`, `title="History and trash (Ctrl+4)"`; keep icon; add `<div class="history-view" data-history-root hidden></div>` inside `<main>`; add Ctrl+4 shortcut (modal guard), view switch type includes `"history"`; update rail event wiring and status/log strings. Queue/Library/Settings still work.
- `HistoryView` deps: `getHistorySnapshot`, `getTrashSnapshot`, `planTrash? no`, `planRestore`, `startRestoreOperation`, `planDeleteTrash`, `startDeleteTrashOperation`, `planUndo`, `startUndoOperation`, `getCurrentLibrary(): {root,name}|null`, `refreshLibrary?`/`onLibraryChanged`, `log`, `onStatus`, `onSwitchToLibrary`, `switchToQueue?` maybe not needed as queued op toasts; queue polling automatically goes to Queue view if user wants. Need refresh library after restore/undo/trash? History/Trash operate on active library; Library view should reload when switching back or through callback `onLibraryMutated` calling `view.reload()` if root matches and inventory root matches. History itself reloads snapshot/trash on show and after polling queue operation completion.
- Header: eyebrow `LIBRARY / HISTORY`, h1 `History and trash`, subtitle `Every change made by R36Tools is recorded here.`; tabs `History (n)` and `Trash (n)` (role=tablist/tab, keyboard arrow support, aria-selected, panel ids). Default History tab.
- History tab:
  - Filters: search input (client-side over loaded rows: title, paths, result message), device select (`All devices` + `snapshot.devices`, using library name/root), result select (`All results`, Completed, Cancelled, Failed, Partially completed). Clear filters action on filtered empty.
  - Table columns Time, Operation, Device, Result, Undo (`data-history-id` rows); timestamp formatted `25 Dec 2026 · 21:42` local via existing format helper or add `formatHistoryDate`; device mono label; result chip classes success/warning/danger/neutral; Undo button ghost only if entry.reversible && undo_state !== used; disabled button with adjacent inline/tooltip reason when unavailable; non-reversible show dash `—`; used show `Undone`/dash with reason. Row expandable by click/Enter (aria-expanded, chevron/button accessible label) showing plan summary, affected paths in mono list, result/message, failure callout danger with error/recovery guidance, ISO timestamp mono. Empty history: `No operations yet` / `Changes you make will be listed here.` Filtered empty: `No history matches these filters.` + `Clear filters`.
  - Undo flow: clicking Undo calls `planUndo(activeRoot, id)`; if `undoable` false show error/inline reason and refresh; if true open confirmation dialog `Undo “<title>”?` / summary facts (items, files, space), list paths, note effects, Cancel default + primary `Undo`; confirm calls `startUndoOperation(plan.id)`; close; show queued toast? Switch? Keep view, poll queue snapshot or use event? Simpler after start, call `deps.onOperationQueued?`? History view can poll `getQueueSnapshot` every 300ms until job finishes? Or main passes `onOperationStarted(job)` and tracks job via queue view; queue view `trackJob` to expose toast and reload; main has queueView.trackJob. But switching to Queue view not necessary; we can switch to Queue view like Add? For restore/undo maybe stay and poll. Requirement queue shows running/waiting; tests can assert. Let's have `onOperationStarted(job)` call `queueView.trackJob(job)`; History view starts a lightweight completion watcher polling `getQueueSnapshot` while visible or until job terminal, then refreshes history/trash and calls `onLibraryMutated(root)` and shows toast? Queue view already shows toasts only if tracked and polls? Queue view polls only when visible or active? `trackJob` starts? Check queue.ts: `trackJob` likely ensures polling? Let's inspect quickly mentally: `trackJob` adds trackedIds, sets visible? We can rely on queue view event/poll maybe. To avoid complexity, History view after start operation can call `deps.onOperationStarted(job)` which switches to Queue view (like Add) OR stay and show inline status. UX spec: Restore/move results update table and show toast; not necessarily switch to Queue. We can implement History view polling `getQueueSnapshot` while pending job in-flight; when finished, refresh snapshots, refresh library via callback, show toast, release. But toast duplicates if Queue view notification also? Queue view only notifies tracked jobs if polling/visible? It tracks `trackedIds` and on snapshot finish notifies if tracked; if History calls trackJob then switch? If History itself polls and shows toast while queue also poll maybe duplicate. Choose simple: History does not call queueView.trackJob; it polls snapshot until job no longer active/waiting and terminal found in finished; then shows specific toasts (`Restored N items`, `Moved N items to Trash`, `Deleted N items permanently`, `Undid ...`), refresh history/trash, call onLibraryMutated; logs `ui`. Queue view still shows job in Finished during its own polling when user visits; its `seenFinished` seeded when first snapshot includes so no duplicate. Good. Use helper `waitForJob(jobId)` in history.ts with 250ms polling, disable action while pending; handle errors/timeouts.
  - Trash tab:
    - Toolbar summary `Trash · N items · <size>` and `Empty trash` destructive button (`btn btn--danger` or existing `.btn--danger`? check styles classes; plan use existing button variants if `btn--danger` exists; otherwise add token-based class) disabled when empty. Table with row checkboxes? Design blueprint shows checkboxes; requirement doesn't mandate trash bulk but blueprint has [ ] column. Implement row checkboxes for selecting trash items? `Delete permanently` per row and Empty trash sufficient; blueprint shows checkboxes. Could include selection checkbox column with bulk delete permanently? Scope says Trash tab table with checkbox; user ruling only library bulk. To keep manageable implement row expansion + Restore + Delete permanently + Empty trash; optionally checkbox not necessary but blueprint. Plan include row checkbox and bulk `Delete permanently`? It adds work; maybe include checkbox only if time. Let's specify Trash table columns Name, Type/System, Size, Original path, Deleted, with expandable rows showing all files + operation id + actions Restore (primary/secondary in expanded) and Delete permanently (destructive). Blueprint says actions in expanded row; also clicking Restore row button accessible. Add checkbox column only if implementing; not required by user ruling. Keep empty state `Trash is empty` / `Items moved to Trash will appear here.`; restore updates table, shows toast `Restored N item(s) to <system>` with action? Toast helper has no action; omit or simple toast; requirement says toast with View in Library when relevant. Could extend toast to optional action? Simpler after restore/undo refresh library & show toast; maybe add toast action optional later. Spec blueprints; queue no action support. We can add `View in Library` action to toast? Not necessary? It is in design bible §5.7 "show a toast with View in Library when relevant". Let's extend `showToast` options with optional `action?: { label: string; onClick: () => void }` if easy; used by restore. Good.
    - Restore flow: click Restore → call planRestore; if item has conflict_paths -> open conflict dialog title `Cannot restore item` / `Original path is occupied`, shows mono occupied path(s), explanation `Restore will not overwrite existing files. Move or rename the existing file, then try again.`, only `Cancel` button (autofocus); no restore action. If other error similar. If restorable -> confirmation dialog `Restore 1 item?` subtitle action; summary facts items/files/bytes; change list files with paths; note `Files return to their original paths. Existing files are never overwritten.`; Cancel default? Non-destructive plan primary focus maybe Restore. Confirm start restore; dialog closes; wait job.
    - Delete permanently flow: click → `planDeleteTrash(root, [id], false)` -> confirmation modal title `Delete 1 item permanently?`, subtitle warning; coral accent/icon; summary items/files/freed; file list; danger callout `This action cannot be undone.`; checkbox `I understand these files will be permanently deleted` required to enable destructive `Delete permanently`; focus starts on Cancel; confirm calls startDeleteTrashOperation. Empty trash: plan with empty_trash=true -> modal `Empty trash?` with exact item count/files/size, same checkbox acknowledgment and destructive `Delete permanently` (per bible button label exact verb; could label `Delete permanently` or `Empty trash`; bible says dialog requires `Delete permanently`; use `Delete permanently`). Confirm start delete; wait.
- Accessibility: tab keyboard, row expansion, dialogs via `createModal` focus trap; `data-autofocus` on Cancel/least destructive; busy blocks close; aria-live status; unique accessible names for repeated `Restore`, `Delete permanently` include item name (`aria-label="Restore: <name>"`), checkboxes labelled.
- Styles: add `.history-view`, tabs, filters, tables, expandable rows/detail, chip variants, destructive button/dialog acknowledgement, toast action, library selection checkbox/toolbar/detail delete/dialog styles using existing tokens and responsive rules; no raw hex; 960x640 no horizontal scroll; light/dark.

### Library view changes (`src/library.ts`)

- State additions: `selectedRomIds: Set<string>` (or `string[]`), `lastSelectedRomId: string|null` for Shift range, `trashPlanLoading: boolean`, `trashError: string|null` maybe dialog handles. Keep `selectedRomId` for detail/single selection. Add checkbox column in table header and each row (`aria-label="Select <title>"`, checkbox; header select all visible/filtered? spec header checkbox for all visible rows; implement current filtered rows, indeterminate state). Clicking row selects detail; clicking checkbox toggles multi-select; Space toggles focused row checkbox; Shift+click checkbox range selects; `Esc` clears selection + detail; keyboard Up/Down stays detail selection; Delete key when selection nonempty (or detail selected) opens Move to Trash plan dialog for selected rom ids. Do not trigger when focus in input/select/textarea or modal open.
- Selection toolbar: replaces filter toolbar visually when `selectedRomIds.size > 0` (keep filters hidden or overlay) showing `N selected`, actions `Move to Trash` (destructive-ish secondary? primary action in confirm dialog; toolbar button danger-style? Bible: selection toolbar contains contextual actions; use `btn btn--danger` or `btn--secondary` with trash icon? Add icon `icon-trash` in index.html sprite if needed; label `Move to Trash`), `Clear selection`. Bulk request: `planTrash(root, selectedRomIds)`. Also detail pane action `Move to Trash` button (with `Move to Trash` label, aria-label include title) for selected ROM. Row delete shortcut: Delete/Backspace? Use Delete key only per requirement ("Delete key"); ensure no conflict with text input.
- Move to Trash flow: `openTrashPlanDialog(plan, deps)` new `src/trash.ts` or in history.ts; helper `confirmTrashPlanDialog(plan, deps)` opens modal width 720, title `Move N items to Trash?` (singular/plural), subtitle `<library name/root> · N items`, summary strip (items, files, freed bytes, conflicts/blocked), change list grouped rows showing name + `+N files`/media count, system tag, size, paths; blocked items callout/list; warning callout notes `Items move to .r36tools/trash and can be restored from History → Trash.`; note media removal; footer Cancel (autofocus per destructive action? Bible says focus starts Cancel for destructive actions; yes destructive to library, Cancel focus) + primary/destructive? Bible button variants says Move to Trash (in confirm dialog) Primary; use `.btn--primary` label `Move to Trash`; disabled if ready_items==0. Confirm calls `startTrashOperation(plan.id)` via deps, closes dialog, calls `onOperationStarted(job)` → queueView.trackJob(job), switchView("queue") like Add; if no items ready plan? show error inline; failure keeps dialog open with alert. After queue finishes, library reload (main onFinished checks job.root matches and status succeeded for any operation kind? Currently logs "Add operation succeeded"; generalize: on finished job for any mutation kind with succeeded/partial and root matches → view.reload(); also History view refresh). Selection cleared on success/after plan? Clear selections when reload returns maybe keep if items gone; clear before switch or after start.
- API deps additions in LibraryViewDeps: `planTrash(root, romIds)`, `startTrashOperation(planId)`. `main.ts` pass from api.
- Keep existing single selection/detail/metadata behavior, virtualized table row height (add 40px checkbox column? adjust column widths, header space). Delete key listener currently in library keyHandler; add Delete handling, ensure not when modal open. Add detail action button wired. Ensure `Space` toggles checkbox not row selection conflict (existing keydown Enter/Space selects detail row; adjust: Enter selects detail, Space toggles checkbox and prevents default). Selection toolbar actions event wiring. Table render row selected class based on `selectedRomIds`? Use `aria-selected` for detail selection; checkbox checked for multi; maybe row highlight for checked? Use `rom-row--checked` subtle; tokens.
- Update `main.ts` `onAddStarted` and new `onOperationStarted`? Queue view `onFinished` should handle any operation type: if job.root matches inventory and job.status === "succeeded" (or result status completed/cancelled partial?) reload library; history view refresh callback `historyView?.refresh()` after any operation finished; queue view notifyFinished toasts based on kind. Define `HistoryView` deps and wire view; `switchView` supports history. After History restore/undo mutation, call `view.reload()` if active library root matches; History view can call provided `reloadLibrary()`.

### Documentation

- Update `README.md` features/architecture/testing/roadmap (Phase 4 complete, Phase 5+ pending), mention trash layout, history DB path, new log categories, new commands, undo restrictions, delete UI.
- Create `.docs/qa/2027-01-01-phase-4-qa.md` modeled on Phase 3 QA: scope, prerequisites, paths (`.r36tools/trash`, `.r36tools/backups`, `~/.local/share/r36tools/r36tools.db`, logs categories), commands, comprehensive checklist (delete complete multi-file+media, bulk select, detail/Delete key, cancel, manifest portability, restore free/conflict Cancel-only, empty trash/permanent confirmation, history filters/expansion/undo states, undo trash/restore/add, Add Replace not reversible, apply metadata audit, persistence across restart, cancel/fail no leftovers, symlink/traversal validation, queue integration, accessibility/theme), and Recorded Verification table with actual evidence/checksums/fixture snapshot.

---

## Tasks (implement in order; review after each)

### Task 1: Gamelist safe entry manipulation + history store foundation
**Files:** modify `crates/r36-core/src/gamelist.rs`, `crates/r36-core/src/settings.rs`, create `crates/r36-core/src/history.rs`, `crates/r36-core/tests/history.rs`, modify `crates/r36-core/src/lib.rs`.
- [x] Add `GameList::remove_game`, `insert_game_xml`, tests.
- [x] Add `AppPaths::history_db_path` + test.
- [x] Implement `HistoryStore` migrations (v1 SQL above), open/open_in_memory/record/get/list/mark_undone/set_undo_state, DTO serde. Unit/integration tests in `tests/history.rs` (fresh schema, idempotent reopen/migration version, persistence, filters including search/result/library/limit, ordering, mark_undone, duplicate id error, malformed rows handling).
- [x] Add `history` category constant, `pub mod history; pub mod trash; pub mod undo;` placeholders only when files exist (or add in later task; keep module declarations in sync).
- [x] Run `cargo test -p r36-core --test history` and `cargo test -p r36-core --lib`.

### Task 2: Trash core (plan/execute/list/manifest/restore/delete)
**Files:** create `crates/r36-core/src/trash.rs`, `crates/r36-core/tests/trash.rs`, modify `gamelist.rs` if helpers needed, `metadata.rs` expose path validation helpers (`pub(crate)`) or duplicate carefully, `lib.rs`.
- [x] Implement path validation/containment/symlink checks, SHA-256 helper, unique ids, manifest read/write/validation, media resolution (game fields via gamelist, other-reference check), plan_trash, execute_trash_plan with atomic temp dirs + per-item rollback + gamelist backup/removal/hash, list_trash, plan_restore/execute_restore_plan with conflict reporting/no overwrite + gamelist backup/insertion, plan_delete_trash/execute_delete_plan with empty flag and containment.
- [x] Logging under `trash`: plan started/ready/rejected, item trashed/restored/deleted/blocked, gamelist updated, manifest written, rollback, operation finished/cancelled/failed; no content logs.
- [x] Tests in `tests/trash.rs`: single ROM trash/restore; multi-file cue+bin (all files, primary + refs) and m3u/gdi; media files referenced by gamelist moved with ROM and restored together; media shared by another remaining ROM stays + warning; missing media ignored/warn; missing gamelist entry; gamelist unknown fields/attrs preserved; restore free; restore conflict occupied path (no writes, conflict_paths); execute conflict after plan rejected; manifest portable path validation and traversal/symlink rejection; trash incomplete ROM blocked; plan never writes; cancellation mid-batch cleanup no temp/partial item; failure rollback (e.g. simulate read-only/dir or missing file / gamelist invalid) leaves library intact; list ignores `.tmp` and reports malformed; delete single/empty trash irreversible, never touches library, containment protects outside paths; empty trash error when empty; progress callbacks; serialization snake_case; manifest roundtrip; gamelist backup exists and preserved. Use `tempfile`; no fixture.

### Task 3: Add/metadata undo data capture + undo core
**Files:** modify `crates/r36-core/src/add_roms.rs`, `crates/r36-core/src/metadata.rs` (if needed), create `crates/r36-core/src/undo.rs`, `crates/r36-core/tests/undo.rs`, update add/metadata tests.
- [x] Add `AppliedFile`, `AddAppliedItem`, `AddGamelistState`, new `AddOperationResult` fields and tracking during Add/Rename/Replace copy (written SHA-256; rewrite cases), media files written after metadata apply, gamelist states per affected system after operation; keep existing API behavior. Update literal constructors in tests/commands compile.
- [x] Implement `validate_undo_quick`, `validate_undo_full`/`plan_undo`, `execute_undo_plan` for UndoTrash, UndoRestore, UndoAdd using trash helpers; reasons/strings; cancellation/rollback; logging `history`/`trash`; StoredUndoData serde. For Undo Add use trash transaction with new trash ids, operation_id = undo op, strict validations (hashes, gamelist states), reject used_replace.
- [x] Tests in `tests/undo.rs`: undo trash restores ROM+media+gamelist and rejects changed file/hash, occupied path, missing trash file, changed gamelist, already used, missing trash dir; undo restore moves back to trash with same manifest/trash id and rejects changed restored file/occupied trash id/gamelist changed; undo add moves added files (single + multi-file + media) to trash, removes gamelist entry/fields, rejects if added file changed/missing, media changed, gamelist changed, or Replace used; quick vs full validation; cancelled/failed undo partial; serialization.
- [x] Update/extend `tests/add_roms.rs` for result fields (`added_items`, `used_replace`, `gamelist_states`, `media_files` when metadata mocked? metadata network not needed; verify file fields in core add tests; existing add metadata tests maybe use fake LaunchBox? inspect).

### Task 4: Queue generalization, history recording, Tauri commands and state
**Files:** modify `src-tauri/src/queue.rs`, `state.rs`, `commands.rs`, `lib.rs`; tests in queue.rs/commands.rs.
- [x] Refactor queue task/result generic per interfaces; unique op ids; keep old tests updated; inject HistoryStore; record history on finish with undo data/state/undo_of; mark source undone on successful undo; history errors logged not fatal. Update Add op history details from new result fields.
- [x] AppState pending ops map, history Arc, state init in lib.rs (fallback/open error handling), register commands. Implement all new commands + apply_metadata audit + plan TTL/prune tests, DTO serialization/error tests. Ensure Tauri state clone and blocking calls like Phase 3.
- [x] Tests: queue generic ordering/cancel/failure/results/serialization/history recording/unique ids; commands plan storage/expiry/start rejection/conflict restore/deletion/undo/history snapshot/undo availability; apply metadata audit record; use temp dirs and in-memory/temp DB; no fixture/network.
- [x] `cargo test --workspace` passes at this point (backend complete).

### Task 5: Frontend API/types + Queue view support for operation kinds
**Files:** modify `src/types.ts`, `src/api.ts`, `src/queue.ts`, `index.html` if needed.
- [x] Add all Phase 4 DTOs and API wrappers; fix existing duplicate `name` field if present (verify TypeScript).
- [x] Update queue view for `QueueOperationResult` union: formatting/toasts/status by job.kind (`trash`, `restore`, `delete_trash`, `undo`, add); error/complete text; keep Phase 3 behavior and Add result fields; progress labels by kind (`Moving to Trash`, `Restoring`, `Deleting`, `Undoing`); `result.status` access. `npm run build` strict.

### Task 6: History and Trash view + dialogs + routing/styles
**Files:** create `src/history.ts` (and optionally `src/trash.ts` for shared plan dialogs), modify `index.html`, `src/main.ts`, `src/styles.css`, `src/toast.ts` (optional action).
- [x] Implement `HistoryView` with History/Trash tabs, filters, tables/expansion, confirmations (restore, restore conflict Cancel-only, delete permanent reinforced checkbox, empty trash, undo confirm), watchers/toasts/refresh callbacks, empty states, accessibility.
- [x] Enable rail pad + Ctrl+4 + view container/switching; wire deps and library reload on operations.
- [x] Styles using tokens, responsive 960x640, themes, reduced motion.
- [x] `npm run build` passes.

### Task 7: Library bulk selection + Move to Trash flow
**Files:** modify `src/library.ts`, `src/trash.ts`/dialog module, `src/main.ts` deps, `src/styles.css`, maybe `index.html` icon.
- [x] Checkbox column/header select all visible, Shift range, Space toggle, selection toolbar with count/Move to Trash/Clear, detail action, Delete key, Esc clear selection, focus preservation/virtual rows. Keep single selection/detail/metadata behavior.
- [x] `openTrashPlanDialog`: summary/items/files/media/files warnings/blocked, Cancel default, Move to Trash confirm, inline error, start op → queue + switch view; library reload after operation; errors/toasts.
- [x] Styles/accessibility; `npm run build`.

### Task 8: Verification, Playwright mocked UI, real temp-copy smoke, QA docs/README
**Files:** create `.docs/qa/2027-01-01-phase-4-qa.md`, update `README.md`; no committed screenshots/temp artifacts.
- [x] Run `cargo test --workspace` (record counts), `npm run build`, verify no leftover temp `.r36tools/trash/.tmp-*` and fixture snapshot unchanged.
- [x] Playwright/Chromium headless against built Vite app with mocked Tauri IPC covering: History rail enabled + Ctrl+4; History/Trash tabs counts; History rows/filter/expand/Undo disabled reason and enabled confirmation → start_undo; Trash rows/expand/Restore free confirmation; Restore conflict Cancel-only with occupied path (no overwrite action); Delete permanently + Empty trash reinforced checkbox confirm gating; Library multi-select checkboxes/Shift/Space/selection toolbar/Delete key/detail Move to Trash → plan modal facts/files/media → confirm start_trash_operation → queue switch; queue generic results/toasts; themes/light; 960x640 no horizontal scroll; accessibility labels/focus. Save screenshots only under `/tmp/opencode` (not committed). Mock IPC for all commands.
- [x] Real core/Tauri-independent smoke on temp copy of a fixture library (or constructed temp library): trash multi-file cue+bin with media + gamelist entry; verify files moved, gamelist updated/backup, manifest valid; list/restore conflict occupied (no overwrite, Cancel-only path in core); restore free restores all + gamelist entry; Add undo using real core Add with LaunchBox unavailable? Add files via core Add plan/exec then undo; History SQLite persists reopen; Empty trash deletes; cancel/fail no leftovers; restart history persistence via reopen DB; verify fixture checksum unchanged. Record exact evidence/counts/checksums.
- [x] Write QA guide with checklist + recorded verification + known limitations; update README. Ensure git status includes only intended files (plus preserved spec/bible/AGENTS changes); commit tasks on branch; do not merge/push. Final report to user with summary, tests, evidence, paid-model note if any (should be none).

---

## Design Notes for Implementers

- Avoid new crates; use existing dependencies only (`rusqlite`, `sha2`, `chrono`, `serde`, `tempfile` for tests).
- Keep core functions Tauri-independent and deterministic; all filesystem writes inside `spawn_blocking` or queue worker.
- Use `fs::symlink_metadata` and canonical containment; never trust manifest paths or gamelist paths. Validate every path before move/delete; reject traversal, empty/dot components, backslash, NUL, absolute, escapes; skip/reject symlinks appropriately.
- Use atomic rename for same-filesystem moves and temp+rename for JSON/XML; fsync files where existing code does (gamelist save_atomic); clean temp on every error/cancel path.
- Never mutate source/gamelist outside planned lock/transaction; revalidate plan state at execution; no overwrite on restore; fail before writing if any validation fails for strict undo.
- Preserve unknown gamelist XML; backup before editing; never delete backups.
- History recording must not replace queue failure reporting; if DB write fails log error and continue user-visible result.
- UI uses `escapeHtml`/textContent for dynamic values; no innerHTML with paths; `data-*` hooks for tests; existing `createModal`/`showToast`; token-only CSS; English strings.
- QA fixture snapshot hash from Phase 3: `2858bdbc1d339f6f8e7d59800175b901d0681f08bd654e0657b266942f573b36` (verify before and after if fixture present; never write to fixture).
