//! Ignored smoke test meant to run on a **temporary copy** of the development
//! fixture (`R36_FIXTURE_LIBRARY`), never on the fixture itself.
//!
//! Example:
//! `R36_FIXTURE_LIBRARY=/tmp/opencode/phase4-fixture/library cargo test -p r36tools --test phase4_fixture_smoke -- --ignored --nocapture`

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use r36_core::add_roms::AddOperationStatus;
use r36_core::history::{
    HistoryFilter, HistoryOperationType, HistoryState, HistoryStore, UndoState,
};
use r36_core::library::scan_library;
use r36_core::logs::Logger;
use r36_core::trash::{
    TRASH_DIR, execute_restore_plan, list_trash, plan_delete_trash, plan_restore, plan_trash,
    read_trash_manifest,
};
use r36_core::undo::plan_undo;
use r36tools_lib::queue::{QueueJob, QueueJobStatus, QueueManager, default_executor};

fn wait_job(queue: &Arc<QueueManager>, job: &QueueJob) -> QueueJob {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(done) = queue
            .snapshot()
            .finished
            .into_iter()
            .find(|entry| entry.id == job.id)
        {
            return done;
        }
        assert!(Instant::now() < deadline, "job {} timed out", job.id);
        std::thread::sleep(Duration::from_millis(25));
    }
}

#[test]
#[ignore = "requires R36_FIXTURE_LIBRARY pointing to a temporary copy of the dev fixture"]
fn phase4_real_fixture_copy_smoke() {
    let root =
        PathBuf::from(std::env::var("R36_FIXTURE_LIBRARY").expect(
            "set R36_FIXTURE_LIBRARY to a temporary copy of /home/camilo1505/roms-r36h-dev",
        ));
    let canonical = fs::canonicalize(&root).expect("fixture copy path must exist");
    assert!(
        canonical.starts_with(std::env::temp_dir()),
        "refusing to run on non-temporary path: {}",
        canonical.display()
    );
    assert!(
        canonical != Path::new("/home/camilo1505/roms-r36h-dev"),
        "refusing to run on the dev fixture itself"
    );

    let workspace = canonical.parent().unwrap().join("smoke-state");
    let _ = fs::remove_dir_all(&workspace);
    let log_dir = workspace.join("logs");
    let db_path = workspace.join("history/r36tools.db");
    let launchbox = workspace.join("launchbox");
    fs::create_dir_all(&log_dir).unwrap();
    fs::create_dir_all(&launchbox).unwrap();

    let logger = Arc::new(Logger::new(log_dir.clone(), 2 * 1024 * 1024).unwrap());
    let history = Arc::new(HistoryStore::open(&db_path).unwrap());
    let emit = Arc::new(|_snapshot: &r36tools_lib::queue::QueueSnapshot| {});
    let queue = Arc::new(
        QueueManager::new(
            logger.clone(),
            emit,
            default_executor(logger.clone(), launchbox.clone()),
        )
        .with_history(history.clone()),
    );

    let primary_rel = "atari5200/Barroom Baseball (USA) (Proto).zip";
    let gamelist_path = canonical.join("atari5200/gamelist.xml");
    let gamelist_before = fs::read_to_string(&gamelist_path).unwrap();
    assert!(gamelist_before.contains("./Barroom Baseball (USA) (Proto).zip"));
    assert!(gamelist_before.contains("./images/Barroom Baseball (USA) (Proto)-image.png"));

    let inventory = scan_library(&canonical).unwrap();
    let rom = inventory
        .systems
        .iter()
        .flat_map(|system| system.roms.iter())
        .find(|rom| rom.primary_path == primary_rel)
        .expect("target fixture ROM must exist in the copy");
    let rom_id = rom.id.clone();

    // 1. Plan and Trash the real fixture ROM + gamelist media.
    let trash_plan = plan_trash(&canonical, &[rom_id.clone()], Some(&logger)).unwrap();
    let total_items = trash_plan.summary.total_items;
    let ready_items = trash_plan.summary.ready_items;
    let rom_files = trash_plan.summary.rom_files;
    let media_files = trash_plan.summary.media_files;
    let total_files = trash_plan.summary.total_files;
    let total_bytes = trash_plan.summary.total_bytes;
    assert_eq!(total_items, 1);
    assert_eq!(ready_items, 1);
    assert_eq!(rom_files, 1);
    assert!(media_files >= 1, "gamelist media must be included");
    println!(
        "TRASH_PLAN items={} files={} rom_files={} media_files={} bytes={} warnings={}",
        total_items,
        total_files,
        rom_files,
        media_files,
        total_bytes,
        trash_plan.items[0].warnings.len()
    );
    let media_paths: Vec<String> = trash_plan.items[0]
        .files
        .iter()
        .filter(|file| file.kind == r36_core::trash::TrashFileKind::Media)
        .map(|file| file.path.clone())
        .collect();
    let original_bytes: Vec<(String, Vec<u8>)> = trash_plan.items[0]
        .files
        .iter()
        .map(|file| {
            (
                file.path.clone(),
                fs::read(canonical.join(&file.path)).unwrap(),
            )
        })
        .collect();
    assert_eq!(original_bytes.len(), total_files);

    let trash_job = queue.enqueue_trash(trash_plan);
    let trash_done = wait_job(&queue, &trash_job);
    assert_eq!(
        trash_done.status,
        QueueJobStatus::Succeeded,
        "{:?}",
        trash_done.error
    );
    assert_eq!(
        trash_done.result.as_ref().unwrap().status(),
        AddOperationStatus::Completed
    );
    for (path, _) in &original_bytes {
        assert!(!canonical.join(path).exists(), "moved out: {path}");
    }
    let gamelist_after_trash = fs::read_to_string(&gamelist_path).unwrap();
    assert!(!gamelist_after_trash.contains("./Barroom Baseball (USA) (Proto).zip"));
    assert!(!gamelist_after_trash.contains("./images/Barroom Baseball (USA) (Proto)-image.png"));
    let trash_snapshot = list_trash(&canonical, None).unwrap();
    assert_eq!(trash_snapshot.total_items, 1);
    let trash_item = &trash_snapshot.items[0];
    let trash_id = trash_item.id.clone();
    assert_eq!(trash_item.files.len(), total_files);
    assert_eq!(trash_item.media_count, media_files);
    let manifest = read_trash_manifest(&canonical, &trash_id).unwrap();
    assert_eq!(manifest.schema_version, 1);
    assert_eq!(manifest.rom_id, primary_rel);
    assert!(
        manifest
            .gamelist
            .as_ref()
            .unwrap()
            .entry_xml
            .as_deref()
            .unwrap()
            .contains("Barroom Baseball")
    );
    let backup = canonical
        .join(".r36tools/backups/trash")
        .join(&trash_job.id)
        .join("atari5200/gamelist.xml");
    assert!(
        backup.is_file(),
        "gamelist backup missing at {}",
        backup.display()
    );
    assert_eq!(fs::read_to_string(&backup).unwrap(), gamelist_before);
    println!(
        "TRASH_DONE op={} trash_id={} moved_files={} media={} backup={} manifest_files={}",
        trash_job.id,
        trash_id,
        trash_item.files.len(),
        trash_item.media_count,
        backup.strip_prefix(&canonical).unwrap().display(),
        manifest.files.len()
    );

    // 2. Restore conflict: occupied path, never overwrite.
    let occupied_path = canonical.join(primary_rel);
    fs::write(&occupied_path, b"occupied-by-smoke").unwrap();
    let conflict_plan = plan_restore(&canonical, &[trash_id.clone()], Some(&logger)).unwrap();
    assert_eq!(conflict_plan.summary.restorable_items, 0);
    assert_eq!(conflict_plan.summary.conflicted_items, 1);
    assert_eq!(conflict_plan.items[0].conflict_paths, vec![primary_rel]);
    let conflict_err =
        execute_restore_plan(&conflict_plan, "smoke-conflict", None, None, None).unwrap_err();
    assert!(
        conflict_err.to_string().contains("occupied"),
        "{conflict_err}"
    );
    assert_eq!(fs::read(&occupied_path).unwrap(), b"occupied-by-smoke");
    assert!(canonical.join(TRASH_DIR).join(&trash_id).is_dir());
    println!(
        "RESTORE_CONFLICT restorable={} conflicted={} path={} occupied_preserved=true",
        conflict_plan.summary.restorable_items,
        conflict_plan.summary.conflicted_items,
        conflict_plan.items[0].conflict_paths.join(",")
    );
    fs::remove_file(&occupied_path).unwrap();

    // 3. Restore free returns every file byte-identically and the gamelist entry.
    let restore_plan = plan_restore(&canonical, &[trash_id.clone()], Some(&logger)).unwrap();
    assert_eq!(restore_plan.summary.restorable_items, 1);
    let restore_job = queue.enqueue_restore(restore_plan);
    let restore_done = wait_job(&queue, &restore_job);
    assert_eq!(
        restore_done.status,
        QueueJobStatus::Succeeded,
        "{:?}",
        restore_done.error
    );
    for (path, bytes) in &original_bytes {
        assert_eq!(&fs::read(canonical.join(path)).unwrap(), bytes, "{path}");
    }
    let gamelist_after_restore = fs::read_to_string(&gamelist_path).unwrap();
    for tag in [
        "Barroom Baseball (USA) (Proto).zip",
        "./images/Barroom Baseball (USA) (Proto)-image.png",
        "./images/Barroom-Baseball-USA-Proto-marquee.png",
        "./images/Barroom-Baseball-USA-Proto-screenshot.png",
        "./images/Barroom-Baseball-USA-Proto-titleshot.png",
        "./images/Barroom-Baseball-USA-Proto-fanart.jpg",
    ] {
        assert!(
            gamelist_after_restore.contains(tag),
            "restored gamelist missing {tag}"
        );
    }
    assert!(!canonical.join(TRASH_DIR).join(&trash_id).exists());
    println!(
        "RESTORE_FREE op={} restored_files={} media={} gamelist_restored=true",
        restore_job.id,
        original_bytes.len(),
        media_paths.len()
    );

    // 4. Undo Restore moves the item back to Trash (same id), then Undo Trash restores it.
    let restore_record = history.get(&restore_job.id).unwrap().unwrap();
    let undo_restore_plan = plan_undo(
        &canonical,
        &restore_record,
        chrono::Utc::now(),
        Some(&logger),
    )
    .unwrap();
    assert!(undo_restore_plan.undoable, "{:?}", undo_restore_plan.reason);
    let undo_restore_job = queue.enqueue_undo(undo_restore_plan, restore_record);
    let undo_restore_done = wait_job(&queue, &undo_restore_job);
    assert_eq!(
        undo_restore_done.status,
        QueueJobStatus::Succeeded,
        "{:?}",
        undo_restore_done.error
    );
    assert!(!canonical.join(primary_rel).exists());
    assert!(canonical.join(TRASH_DIR).join(&trash_id).is_dir());
    assert_eq!(
        history.get(&restore_job.id).unwrap().unwrap().undo_state,
        UndoState::Used
    );

    let trash_record = history.get(&trash_job.id).unwrap().unwrap();
    let undo_trash_plan =
        plan_undo(&canonical, &trash_record, chrono::Utc::now(), Some(&logger)).unwrap();
    assert!(undo_trash_plan.undoable, "{:?}", undo_trash_plan.reason);
    let undo_trash_job = queue.enqueue_undo(undo_trash_plan, trash_record);
    let undo_trash_done = wait_job(&queue, &undo_trash_job);
    assert_eq!(
        undo_trash_done.status,
        QueueJobStatus::Succeeded,
        "{:?}",
        undo_trash_done.error
    );
    assert!(canonical.join(primary_rel).is_file());
    assert!(gamelist_path.is_file());
    assert_eq!(list_trash(&canonical, None).unwrap().total_items, 0);
    assert_eq!(
        history.get(&trash_job.id).unwrap().unwrap().undo_state,
        UndoState::Used
    );
    println!(
        "UNDO restore_op={} undo_restore_op={} undo_trash_op={} trash_items_after=0",
        restore_job.id, undo_restore_job.id, undo_trash_job.id
    );

    // 5. Trash one media item again and Empty trash permanently deletes it.
    let trash_plan2 = plan_trash(&canonical, &[rom_id], Some(&logger)).unwrap();
    let trash_job2 = queue.enqueue_trash(trash_plan2);
    let trash_done2 = wait_job(&queue, &trash_job2);
    assert_eq!(trash_done2.status, QueueJobStatus::Succeeded);
    let empty_plan = plan_delete_trash(&canonical, &[], true, Some(&logger)).unwrap();
    assert!(empty_plan.empty_trash && empty_plan.irreversible);
    let empty_items = empty_plan.summary.total_items;
    let empty_job = queue.enqueue_delete_trash(empty_plan);
    let empty_done = wait_job(&queue, &empty_job);
    assert_eq!(
        empty_done.status,
        QueueJobStatus::Succeeded,
        "{:?}",
        empty_done.error
    );
    assert_eq!(list_trash(&canonical, None).unwrap().total_items, 0);
    assert!(!canonical.join(TRASH_DIR).join(&trash_id).exists());
    let empty_record = history.get(&empty_job.id).unwrap().unwrap();
    assert_eq!(
        empty_record.operation_type,
        HistoryOperationType::EmptyTrash
    );
    assert!(!empty_record.reversible);
    println!(
        "EMPTY_TRASH op={} deleted_items={} trash_items_after={} reversible={}",
        empty_job.id, empty_items, 0, empty_record.reversible
    );

    // 6. History persists in SQLite after reopening.
    let expected: Vec<_> = history
        .list(&HistoryFilter::default())
        .unwrap()
        .into_iter()
        .map(|op| (op.id.clone(), op.operation_type, op.state))
        .collect();
    let counts = |ops: &[(String, HistoryOperationType, HistoryState)]| {
        let count = |kind: HistoryOperationType| {
            ops.iter()
                .filter(|(_, op_type, _)| *op_type == kind)
                .count()
        };
        format!(
            "trash={} restore={} undo={} empty_trash={} total={}",
            count(HistoryOperationType::Trash),
            count(HistoryOperationType::Restore),
            count(HistoryOperationType::Undo),
            count(HistoryOperationType::EmptyTrash),
            ops.len()
        )
    };
    let before_counts = counts(&expected);
    drop(queue);
    drop(history);
    std::thread::sleep(Duration::from_millis(100));
    let reopened = HistoryStore::open(&db_path).unwrap();
    let rows = reopened.list(&HistoryFilter::default()).unwrap();
    let after: Vec<_> = rows
        .iter()
        .map(|op| (op.id.clone(), op.operation_type, op.state))
        .collect();
    assert_eq!(after, expected);
    assert!(rows.iter().all(|op| op.state == HistoryState::Completed));
    let trash_after_reopen = list_trash(&canonical, None).unwrap();
    assert_eq!(trash_after_reopen.total_items, 0);
    println!(
        "HISTORY_REOPEN db={} rows={} {}",
        db_path.display(),
        rows.len(),
        before_counts
    );

    // No leftover trash temp dirs.
    if canonical.join(TRASH_DIR).is_dir() {
        for entry in fs::read_dir(canonical.join(TRASH_DIR)).unwrap() {
            let name = entry.unwrap().file_name().to_string_lossy().into_owned();
            assert!(!name.starts_with(".tmp-"), "leftover temp dir: {name}");
        }
    }

    // Log categories present and no raw bytes.
    let mut log_text = String::new();
    for entry in fs::read_dir(&log_dir).unwrap().flatten() {
        if entry.path().is_file() {
            log_text.push_str(&fs::read_to_string(entry.path()).unwrap_or_default());
        }
    }
    assert!(log_text.contains("\"category\":\"trash\""));
    assert!(log_text.contains("\"category\":\"history\""));
    assert!(!log_text.contains("occupied-by-smoke"));
    println!(
        "LOGS_PATH={} has_trash_category=true has_history_category=true",
        log_dir.join("r36tools.log").display()
    );
}
