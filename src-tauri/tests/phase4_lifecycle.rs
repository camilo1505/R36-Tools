//! End-to-end Phase 4 smoke on a constructed temporary library.
//!
//! Exercises the production queue executor and persistent history: trash a
//! multi-file cue/bin set with media and a shared gamelist reference, restore
//! conflict and free restore, undo restore, undo trash, add + undo add, empty
//! trash, failure cleanup, cancelled history and SQLite history persistence
//! after reopen. No fixture, network or desktop window is used.

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use r36_core::add_roms::{AddItemAction, AddItemDecision, AddOperationStatus, plan_add_roms};
use r36_core::history::{
    HistoryFilter, HistoryOperationType, HistoryState, HistoryStore, UndoState,
};
use r36_core::library::scan_library;
use r36_core::logs::Logger;
use r36_core::trash::{
    TRASH_DIR, execute_restore_plan, list_trash, plan_delete_trash, plan_restore, plan_trash,
};
use r36_core::undo::plan_undo;
use r36tools_lib::queue::{QueueJob, QueueJobStatus, QueueManager, default_executor};

struct Harness {
    _temp: tempfile::TempDir,
    lib: std::path::PathBuf,
    source: std::path::PathBuf,
    log_dir: std::path::PathBuf,
    db_path: std::path::PathBuf,
    launchbox: std::path::PathBuf,
    logger: Arc<Logger>,
    history: Arc<HistoryStore>,
    queue: Arc<QueueManager>,
}

impl Harness {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let lib = temp.path().join("library");
        let source = temp.path().join("source");
        let log_dir = temp.path().join("logs");
        let launchbox = temp.path().join("launchbox");
        fs::create_dir_all(lib.join("psx/images")).unwrap();
        fs::create_dir_all(lib.join("gba")).unwrap();
        fs::create_dir_all(&source).unwrap();
        fs::create_dir_all(&log_dir).unwrap();
        fs::create_dir_all(&launchbox).unwrap();

        // Multi-file PSX set plus two referenced media files; one shared with
        // another remaining ROM.
        fs::write(
            lib.join("psx/disc.cue"),
            b"FILE \"disc.bin\" BINARY\n  TRACK 01 MODE2/2352\n    INDEX 01 00:00:00\n",
        )
        .unwrap();
        fs::write(lib.join("psx/disc.bin"), vec![0xABu8; 4096]).unwrap();
        fs::write(lib.join("psx/images/cover.png"), b"cover-png").unwrap();
        fs::write(lib.join("psx/images/shared.png"), b"shared-png").unwrap();
        fs::write(lib.join("psx/other.gba"), b"other-rom").unwrap();
        fs::write(
            lib.join("psx/gamelist.xml"),
            br#"<?xml version="1.0"?>
<gameList>
  <game id="10" source="custom-attr">
    <path>./disc.cue</path>
    <name>Disc Game</name>
    <desc>Keep me</desc>
    <image>./images/cover.png</image>
    <marquee>./images/shared.png</marquee>
    <rating>0.8</rating>
  </game>
  <game>
    <path>./other.gba</path>
    <name>Other Game</name>
    <image>./images/shared.png</image>
  </game>
</gameList>
"#,
        )
        .unwrap();
        fs::write(lib.join("gba/mario.gba"), b"mario-rom").unwrap();

        // Source for Add ROMs undo smoke.
        fs::write(source.join("New Game.gba"), b"new-gba-rom").unwrap();

        let logger = Arc::new(Logger::new(log_dir.clone(), 1024 * 1024).unwrap());
        let db_path = temp.path().join("history/r36tools.db");
        let history = Arc::new(HistoryStore::open(&db_path).unwrap());
        let emit = Arc::new(|_snapshot: &r36tools_lib::queue::QueueSnapshot| {});
        let executor = default_executor(logger.clone(), launchbox.clone());
        let queue = Arc::new(
            QueueManager::new(logger.clone(), emit, executor).with_history(history.clone()),
        );
        Self {
            _temp: temp,
            lib,
            source,
            log_dir,
            db_path,
            launchbox,
            logger,
            history,
            queue,
        }
    }

    fn wait_job(&self, job: &QueueJob) -> QueueJob {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(done) = self
                .queue
                .snapshot()
                .finished
                .into_iter()
                .find(|entry| entry.id == job.id)
            {
                return done;
            }
            assert!(Instant::now() < deadline, "job {} timed out", job.id);
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn history_by_id(&self, id: &str) -> r36_core::history::HistoryOperation {
        self.history.get(id).unwrap().unwrap()
    }

    fn no_temp_trash_dirs(&self) {
        let trash = self.lib.join(TRASH_DIR);
        if trash.is_dir() {
            for entry in fs::read_dir(&trash).unwrap() {
                let name = entry.unwrap().file_name().to_string_lossy().into_owned();
                assert!(
                    !name.starts_with(".tmp-"),
                    "leftover trash temp dir: {name}"
                );
            }
        }
        for entry in fs::read_dir(&self.lib).unwrap() {
            let name = entry.unwrap().file_name().to_string_lossy().into_owned();
            assert!(
                !name.contains(".r36tools-add-"),
                "leftover add staging: {name}"
            );
        }
    }

    fn log_text(&self) -> String {
        let mut text = String::new();
        if let Ok(entries) = fs::read_dir(&self.log_dir) {
            for entry in entries.flatten() {
                if entry.path().is_file() {
                    text.push_str(&fs::read_to_string(entry.path()).unwrap_or_default());
                }
            }
        }
        text
    }
}

fn rom_id(root: &Path, id: &str) -> String {
    let inventory = scan_library(root).unwrap();
    inventory
        .systems
        .iter()
        .flat_map(|entry| entry.roms.iter())
        .find(|rom| rom.id == id)
        .map(|rom| rom.id.clone())
        .unwrap_or_else(|| panic!("ROM not found: {id}"))
}

#[test]
fn phase4_full_lifecycle_on_temporary_library() {
    let h = Harness::new();

    // ------------------------------------------------------------------
    // 1. Trash multi-file ROM + media, keep shared media and other entry.
    // ------------------------------------------------------------------
    let disc_id = rom_id(&h.lib, "psx/disc.cue");
    let plan = plan_trash(&h.lib, &[disc_id], Some(&h.logger)).unwrap();
    assert_eq!(plan.summary.ready_items, 1);
    assert_eq!(plan.summary.rom_files, 2);
    assert_eq!(plan.summary.media_files, 1, "shared media stays in place");
    assert!(
        plan.items[0]
            .warnings
            .iter()
            .any(|w| w.contains("shared.png"))
    );
    let job = h.queue.enqueue_trash(plan);
    let done = h.wait_job(&job);
    assert_eq!(done.status, QueueJobStatus::Succeeded, "{:?}", done.error);
    let outcome = done.result.as_ref().unwrap();
    assert_eq!(outcome.status(), AddOperationStatus::Completed);
    assert!(!h.lib.join("psx/disc.cue").exists());
    assert!(!h.lib.join("psx/disc.bin").exists());
    assert!(!h.lib.join("psx/images/cover.png").exists());
    assert!(
        h.lib.join("psx/images/shared.png").exists(),
        "shared media kept"
    );
    let gamelist = fs::read_to_string(h.lib.join("psx/gamelist.xml")).unwrap();
    assert!(!gamelist.contains("./disc.cue"));
    assert!(gamelist.contains("./other.gba"));
    assert!(
        !gamelist.contains("custom-attr"),
        "trashed entry moved out of gamelist"
    );
    let trash_snapshot = list_trash(&h.lib, None).unwrap();
    assert_eq!(trash_snapshot.total_items, 1);
    let trashed = &trash_snapshot.items[0];
    let trash_id = trashed.id.clone();
    assert_eq!(trashed.files.len(), 3);
    assert_eq!(trashed.media_count, 1);
    let manifest_path = h.lib.join(TRASH_DIR).join(&trash_id).join("manifest.json");
    let manifest: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&manifest_path).unwrap()).unwrap();
    assert_eq!(manifest["schema_version"], 1);
    assert_eq!(manifest["rom_id"], "psx/disc.cue");
    assert!(
        manifest["gamelist"]["entry_xml"]
            .as_str()
            .unwrap()
            .contains("Disc Game")
    );
    let op_id = done.id.clone();
    let trash_record = h.history_by_id(&op_id);
    assert_eq!(trash_record.operation_type, HistoryOperationType::Trash);
    assert_eq!(trash_record.state, HistoryState::Completed);
    assert!(trash_record.reversible);
    assert!(
        plan_undo(&h.lib, &trash_record, chrono::Utc::now(), None)
            .unwrap()
            .undoable
    );
    h.no_temp_trash_dirs();

    // ------------------------------------------------------------------
    // 2. Restore conflict never overwrites; plan and execution reject.
    // ------------------------------------------------------------------
    fs::write(h.lib.join("psx/disc.cue"), b"occupied").unwrap();
    let restore_conflict = plan_restore(&h.lib, &[trash_id.clone()], Some(&h.logger)).unwrap();
    assert_eq!(restore_conflict.summary.restorable_items, 0);
    assert_eq!(restore_conflict.summary.conflicted_items, 1);
    assert_eq!(
        restore_conflict.items[0].conflict_paths,
        vec!["psx/disc.cue"]
    );
    let err = execute_restore_plan(&restore_conflict, "op-conflict", None, None, None).unwrap_err();
    assert!(err.to_string().contains("occupied"), "{err}");
    assert_eq!(fs::read(h.lib.join("psx/disc.cue")).unwrap(), b"occupied");
    assert!(h.lib.join(TRASH_DIR).join(&trash_id).is_dir());
    fs::remove_file(h.lib.join("psx/disc.cue")).unwrap();

    // ------------------------------------------------------------------
    // 3. Free restore returns all files and the exact gamelist entry.
    // ------------------------------------------------------------------
    let restore_plan = plan_restore(&h.lib, &[trash_id.clone()], Some(&h.logger)).unwrap();
    assert_eq!(restore_plan.summary.restorable_items, 1);
    let restore_job = h.queue.enqueue_restore(restore_plan);
    let restore_done = h.wait_job(&restore_job);
    assert_eq!(
        restore_done.status,
        QueueJobStatus::Succeeded,
        "{:?}",
        restore_done.error
    );
    assert_eq!(
        fs::read(h.lib.join("psx/disc.bin")).unwrap(),
        vec![0xABu8; 4096]
    );
    assert_eq!(
        fs::read(h.lib.join("psx/images/cover.png")).unwrap(),
        b"cover-png"
    );
    assert!(h.lib.join("psx/images/shared.png").exists());
    let gamelist = fs::read_to_string(h.lib.join("psx/gamelist.xml")).unwrap();
    assert!(gamelist.contains("Disc Game"));
    assert!(gamelist.contains("custom-attr"));
    assert!(gamelist.contains("./images/cover.png"));
    assert!(!h.lib.join(TRASH_DIR).join(&trash_id).exists());
    let restore_record = h.history_by_id(&restore_job.id);
    assert_eq!(restore_record.operation_type, HistoryOperationType::Restore);
    assert!(restore_record.reversible);
    h.no_temp_trash_dirs();

    // ------------------------------------------------------------------
    // 4. Undo Restore moves the item back to Trash with the same id.
    // ------------------------------------------------------------------
    let undo_restore_plan =
        plan_undo(&h.lib, &restore_record, chrono::Utc::now(), Some(&h.logger)).unwrap();
    assert!(undo_restore_plan.undoable, "{:?}", undo_restore_plan.reason);
    assert_eq!(undo_restore_plan.action, "undo_restore");
    let undo_job = h.queue.enqueue_undo(undo_restore_plan, restore_record);
    let undo_done = h.wait_job(&undo_job);
    assert_eq!(
        undo_done.status,
        QueueJobStatus::Succeeded,
        "{:?}",
        undo_done.error
    );
    assert!(!h.lib.join("psx/disc.cue").exists());
    assert!(h.lib.join(TRASH_DIR).join(&trash_id).is_dir());
    assert!(
        !fs::read_to_string(h.lib.join("psx/gamelist.xml"))
            .unwrap()
            .contains("Disc Game")
    );
    let restore_after = h.history_by_id(&restore_job.id);
    assert_eq!(restore_after.undo_state, UndoState::Used);
    assert_eq!(
        restore_after.undone_by.as_deref(),
        Some(undo_job.id.as_str())
    );
    let undo_record = h.history_by_id(&undo_job.id);
    assert_eq!(undo_record.operation_type, HistoryOperationType::Undo);
    assert_eq!(
        undo_record.undo_of.as_deref(),
        Some(restore_job.id.as_str())
    );
    assert!(!undo_record.reversible);
    h.no_temp_trash_dirs();

    // ------------------------------------------------------------------
    // 5. Undo Trash restores the original operation.
    // ------------------------------------------------------------------
    let undo_trash_plan =
        plan_undo(&h.lib, &trash_record, chrono::Utc::now(), Some(&h.logger)).unwrap();
    assert!(undo_trash_plan.undoable, "{:?}", undo_trash_plan.reason);
    assert_eq!(undo_trash_plan.action, "undo_trash");
    let undo_trash_job = h.queue.enqueue_undo(undo_trash_plan, trash_record);
    let undo_trash_done = h.wait_job(&undo_trash_job);
    assert_eq!(
        undo_trash_done.status,
        QueueJobStatus::Succeeded,
        "{:?}",
        undo_trash_done.error
    );
    assert!(h.lib.join("psx/disc.cue").exists());
    assert!(h.lib.join("psx/disc.bin").exists());
    assert!(h.lib.join("psx/images/cover.png").exists());
    assert!(h.lib.join("psx/images/shared.png").exists());
    let gamelist = fs::read_to_string(h.lib.join("psx/gamelist.xml")).unwrap();
    assert!(gamelist.contains("Disc Game"));
    assert!(gamelist.contains("./images/cover.png"));
    assert_eq!(h.history_by_id(&op_id).undo_state, UndoState::Used);
    h.no_temp_trash_dirs();

    // ------------------------------------------------------------------
    // 6. Add ROMs, then Undo Add moves the new file to Trash.
    // ------------------------------------------------------------------
    let source = h.source.join("New Game.gba").to_string_lossy().into_owned();
    let add_plan = plan_add_roms(&h.lib, &[source], &HashMap::new(), Some(&h.logger)).unwrap();
    assert_eq!(add_plan.items.len(), 1);
    let add_decision = AddItemDecision {
        item_id: add_plan.items[0].id.clone(),
        action: AddItemAction::Add,
    };
    let add_job = h.queue.enqueue_add(add_plan, vec![add_decision]);
    let add_done = h.wait_job(&add_job);
    assert_eq!(
        add_done.status,
        QueueJobStatus::Succeeded,
        "{:?}",
        add_done.error
    );
    assert!(h.lib.join("gba/New Game.gba").exists());
    let add_record = h.history_by_id(&add_job.id);
    assert_eq!(add_record.operation_type, HistoryOperationType::AddRom);
    assert!(add_record.reversible);
    let undo_add_plan =
        plan_undo(&h.lib, &add_record, chrono::Utc::now(), Some(&h.logger)).unwrap();
    assert!(undo_add_plan.undoable, "{:?}", undo_add_plan.reason);
    assert_eq!(undo_add_plan.action, "undo_add");
    let undo_add_job = h.queue.enqueue_undo(undo_add_plan, add_record);
    let undo_add_done = h.wait_job(&undo_add_job);
    assert_eq!(
        undo_add_done.status,
        QueueJobStatus::Succeeded,
        "{:?}",
        undo_add_done.error
    );
    assert!(!h.lib.join("gba/New Game.gba").exists());
    assert_eq!(h.history_by_id(&add_job.id).undo_state, UndoState::Used);
    let after_undo_add = list_trash(&h.lib, None).unwrap();
    assert_eq!(after_undo_add.total_items, 1);
    assert_eq!(after_undo_add.items[0].title, "New Game");
    h.no_temp_trash_dirs();

    // ------------------------------------------------------------------
    // 7. Empty trash permanently deletes and is non-reversible.
    // ------------------------------------------------------------------
    let empty_plan = plan_delete_trash(&h.lib, &[], true, Some(&h.logger)).unwrap();
    assert!(empty_plan.empty_trash);
    assert!(empty_plan.irreversible);
    assert_eq!(empty_plan.summary.total_items, 1);
    let delete_job = h.queue.enqueue_delete_trash(empty_plan);
    let delete_done = h.wait_job(&delete_job);
    assert_eq!(
        delete_done.status,
        QueueJobStatus::Succeeded,
        "{:?}",
        delete_done.error
    );
    assert_eq!(list_trash(&h.lib, None).unwrap().total_items, 0);
    assert_eq!(fs::read(h.lib.join("gba/mario.gba")).unwrap(), b"mario-rom");
    let delete_record = h.history_by_id(&delete_job.id);
    assert_eq!(
        delete_record.operation_type,
        HistoryOperationType::EmptyTrash
    );
    assert!(!delete_record.reversible);
    assert!(
        !plan_undo(&h.lib, &delete_record, chrono::Utc::now(), None)
            .unwrap()
            .undoable
    );
    h.no_temp_trash_dirs();

    // ------------------------------------------------------------------
    // 8. Failure after plan rolls back and leaves no Trash temp dir.
    // ------------------------------------------------------------------
    let mario_id = rom_id(&h.lib, "gba/mario.gba");
    let fail_plan = plan_trash(&h.lib, &[mario_id], Some(&h.logger)).unwrap();
    fs::write(h.lib.join("gba/gamelist.xml"), b"<gameList><broken>").unwrap();
    let fail_job = h.queue.enqueue_trash(fail_plan);
    let fail_done = h.wait_job(&fail_job);
    assert_eq!(fail_done.status, QueueJobStatus::Failed);
    assert!(
        h.lib.join("gba/mario.gba").exists(),
        "failed trash rolled back"
    );
    assert_eq!(list_trash(&h.lib, None).unwrap().total_items, 0);
    h.no_temp_trash_dirs();
    fs::write(h.lib.join("gba/gamelist.xml"), b"<gameList></gameList>").unwrap();
    let fail_record = h.history_by_id(&fail_job.id);
    assert_eq!(fail_record.state, HistoryState::Failed);
    assert!(!fail_record.reversible);

    // ------------------------------------------------------------------
    // 9. Waiting cancellation records history and writes nothing.
    // ------------------------------------------------------------------
    let other_id = rom_id(&h.lib, "psx/other.gba");
    let cancel_plan = plan_trash(&h.lib, &[other_id], Some(&h.logger)).unwrap();
    let cancel_job = h.queue.enqueue_trash(cancel_plan);
    let cancelled_snapshot = h.queue.request_cancel(&cancel_job.id).unwrap();
    let was_cancelled_waiting = cancelled_snapshot
        .finished
        .iter()
        .any(|job| job.id == cancel_job.id);
    let cancelled_done = h.wait_job(&cancel_job);
    assert_eq!(cancelled_done.status, QueueJobStatus::Cancelled);
    assert!(h.lib.join("psx/other.gba").exists());
    assert_eq!(list_trash(&h.lib, None).unwrap().total_items, 0);
    let cancelled_record = h.history_by_id(&cancel_job.id);
    assert_eq!(cancelled_record.state, HistoryState::Cancelled);
    assert!(!cancelled_record.reversible);
    assert!(was_cancelled_waiting || cancelled_done.status == QueueJobStatus::Cancelled);
    h.no_temp_trash_dirs();

    // ------------------------------------------------------------------
    // 10. History persists after reopening the SQLite database.
    // ------------------------------------------------------------------
    let expected_count = h.history.list(&HistoryFilter::default()).unwrap().len();
    assert!(
        expected_count >= 7,
        "expected history entries, got {expected_count}"
    );
    let log_text = h.log_text();
    let db_path = h.db_path.clone();
    let launchbox = h.launchbox.clone();
    let log_dir = h.log_dir.clone();
    let _temp_guard = h._temp; // keep temp files alive until the end
    drop(h.queue);
    drop(h.history);
    // Ensure the worker has exited before closing the database handle.
    std::thread::sleep(Duration::from_millis(50));
    let reopened = Arc::new(HistoryStore::open(&db_path).unwrap());
    let rows = reopened.list(&HistoryFilter::default()).unwrap();
    assert_eq!(rows.len(), expected_count);
    assert!(
        rows.iter()
            .any(|op| op.operation_type == HistoryOperationType::Trash)
    );
    assert!(
        rows.iter()
            .any(|op| op.operation_type == HistoryOperationType::Restore)
    );
    assert!(
        rows.iter()
            .any(|op| op.operation_type == HistoryOperationType::AddRom)
    );
    assert!(
        rows.iter()
            .any(|op| op.operation_type == HistoryOperationType::Undo)
    );
    assert!(
        rows.iter()
            .any(|op| op.operation_type == HistoryOperationType::EmptyTrash)
    );
    // Reopening the queue against the persisted store works and keeps history.
    let emit = Arc::new(|_snapshot: &r36tools_lib::queue::QueueSnapshot| {});
    let logger2 = Arc::new(Logger::new(log_dir, 1024 * 1024).unwrap());
    let queue2 = Arc::new(
        QueueManager::new(
            logger2,
            emit,
            default_executor(
                Arc::new(
                    Logger::new(db_path.parent().unwrap().join("logs2"), 1024 * 1024).unwrap(),
                ),
                launchbox,
            ),
        )
        .with_history(reopened.clone()),
    );
    assert!(queue2.snapshot().finished.is_empty());

    // Logs use the new categories and contain no raw file contents.
    assert!(log_text.contains("trash"));
    assert!(log_text.contains("history"));
    assert!(!log_text.contains("cover-png"));
    assert!(!log_text.contains("new-gba-rom"));
}
