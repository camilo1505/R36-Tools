use std::collections::HashMap;
use std::fs;
use std::path::Path;

use chrono::Utc;
use r36_core::add_roms::{
    AddAppliedItem, AddGamelistState, AddItemAction, AddItemDecision, AddOperationStatus,
    AppliedFile, execute_add_plan, plan_add_roms,
};
use r36_core::gamelist::GameList;
use r36_core::history::{HistoryOperation, HistoryOperationType, HistoryState, UndoState};
use r36_core::library::scan_library;
use r36_core::trash::{
    execute_restore_plan, execute_trash_plan, list_trash, plan_restore, plan_trash,
    read_trash_manifest,
};
use r36_core::undo::{StoredUndoData, execute_undo_plan, plan_undo, validate_undo_quick};

fn write(path: &Path, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, bytes).unwrap();
}

fn make_library(root: &Path) {
    write(&root.join("psx/game.cue"), b"FILE \"game.bin\" BINARY\n");
    write(&root.join("psx/game.bin"), b"data-123");
    write(&root.join("psx/images/cover.png"), b"cover");
    write(&root.join("psx/other.cue"), b"FILE \"other.bin\" BINARY\n");
    write(&root.join("psx/other.bin"), b"other");
    write(
        &root.join("psx/gamelist.xml"),
        br#"<gameList>
  <game><path>./game.cue</path><name>Game</name><image>./images/cover.png</image></game>
  <game><path>./other.cue</path><name>Other</name></game>
</gameList>"#,
    );
}

fn rom_id(root: &Path, primary: &str) -> String {
    scan_library(root)
        .unwrap()
        .systems
        .into_iter()
        .flat_map(|s| s.roms)
        .find(|r| r.primary_path == primary)
        .unwrap()
        .id
}

fn operation(id: &str, op_type: HistoryOperationType, data: &StoredUndoData) -> HistoryOperation {
    HistoryOperation {
        id: id.to_string(),
        created_at: "2027-01-01T10:00:00Z".to_string(),
        started_at: Some("2027-01-01T10:00:00Z".to_string()),
        finished_at: Some("2027-01-01T10:00:01Z".to_string()),
        library_root: String::new(),
        library_name: "Library".to_string(),
        operation_type: op_type,
        title: "Test operation".to_string(),
        state: HistoryState::Completed,
        plan_json: "{}".to_string(),
        result_json: Some("{}".to_string()),
        result_message: None,
        plan_summary: "1 item".to_string(),
        affected_paths: Vec::new(),
        warnings: Vec::new(),
        items_count: 1,
        files_count: 1,
        bytes: 1,
        reversible: true,
        undo_state: UndoState::Available,
        undo_reason: None,
        undo_data_json: Some(serde_json::to_string(data).unwrap()),
        undo_of: None,
        undone_by: None,
        error: None,
    }
}

#[test]
fn undo_trash_restores_files_media_and_gamelist() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    make_library(root);
    let id = rom_id(root, "psx/game.cue");
    let plan = plan_trash(root, &[id], None).unwrap();
    let trashed = execute_trash_plan(&plan, "op-trash", None, None, None).unwrap();
    let data = StoredUndoData::UndoTrash {
        items: trashed.trashed_items.clone(),
        gamelist_hashes_after: trashed.gamelist_hashes_after.clone(),
    };
    let op = operation("op-trash", HistoryOperationType::Trash, &data);
    validate_undo_quick(root, &op).unwrap();
    let undo_plan = plan_undo(root, &op, Utc::now(), None).unwrap();
    assert!(undo_plan.undoable, "{:?}", undo_plan.reason);
    assert_eq!(undo_plan.action, "undo_trash");
    assert_eq!(undo_plan.summary.total_items, 1);
    assert_eq!(undo_plan.summary.total_files, 3);
    let result = execute_undo_plan(root, &undo_plan, "op-undo", &op, None, None, None).unwrap();
    assert_eq!(result.status, AddOperationStatus::Completed);
    assert_eq!(result.items_processed, 1);
    assert_eq!(result.files_moved, 3);
    assert_eq!(result.restored_items.len(), 1);
    assert!(root.join("psx/game.cue").is_file());
    assert!(root.join("psx/game.bin").is_file());
    assert!(root.join("psx/images/cover.png").is_file());
    let gamelist = fs::read_to_string(root.join("psx/gamelist.xml")).unwrap();
    assert!(gamelist.contains("./game.cue"));
    assert!(list_trash(root, None).unwrap().items.is_empty());

    // Validation rejects changed original file size/hash and occupied path.
    let plan2 = plan_trash(root, &[rom_id(root, "psx/game.cue")], None).unwrap();
    let trashed2 = execute_trash_plan(&plan2, "op-trash2", None, None, None).unwrap();
    let data2 = StoredUndoData::UndoTrash {
        items: trashed2.trashed_items.clone(),
        gamelist_hashes_after: trashed2.gamelist_hashes_after.clone(),
    };
    let op2 = operation("op-trash2", HistoryOperationType::Trash, &data2);
    write(&root.join("psx/game.cue"), b"occupied");
    let undo2 = plan_undo(root, &op2, Utc::now(), None).unwrap();
    assert!(!undo2.undoable);
    assert!(undo2.reason.unwrap().contains("original path is occupied"));
    fs::remove_file(root.join("psx/game.cue")).unwrap();
    // Change gamelist after trash -> reject.
    let gl = fs::read_to_string(root.join("psx/gamelist.xml")).unwrap();
    write(
        &root.join("psx/gamelist.xml"),
        format!("{gl}<!-- changed -->").as_bytes(),
    );
    let undo3 = plan_undo(root, &op2, Utc::now(), None).unwrap();
    assert!(!undo3.undoable);
    assert!(undo3.reason.unwrap().contains("gamelist.xml changed"));
}

#[test]
fn undo_restore_moves_item_back_to_trash_with_same_id_and_removes_entry() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    make_library(root);
    let id = rom_id(root, "psx/game.cue");
    let plan = plan_trash(root, &[id], None).unwrap();
    let trashed = execute_trash_plan(&plan, "op-trash", None, None, None).unwrap();
    let trash_id = trashed.trash_ids[0].clone();
    let restore_plan = plan_restore(root, &[trash_id.clone()], None).unwrap();
    let restored = execute_restore_plan(&restore_plan, "op-restore", None, None, None).unwrap();
    let data = StoredUndoData::UndoRestore {
        items: restored.restored_items.clone(),
        gamelist_hashes_after: restored.gamelist_hashes_after.clone(),
    };
    let op = operation("op-restore", HistoryOperationType::Restore, &data);
    validate_undo_quick(root, &op).unwrap();
    let undo_plan = plan_undo(root, &op, Utc::now(), None).unwrap();
    assert!(undo_plan.undoable, "{:?}", undo_plan.reason);
    assert_eq!(undo_plan.action, "undo_restore");
    let result =
        execute_undo_plan(root, &undo_plan, "op-undo-restore", &op, None, None, None).unwrap();
    assert_eq!(result.status, AddOperationStatus::Completed);
    assert_eq!(result.items_processed, 1);
    assert_eq!(result.created_trash_ids, vec![trash_id.clone()]);
    assert!(!root.join("psx/game.cue").exists());
    assert!(!root.join("psx/game.bin").exists());
    assert!(!root.join("psx/images/cover.png").exists());
    let gamelist = fs::read_to_string(root.join("psx/gamelist.xml")).unwrap();
    assert!(!gamelist.contains("./game.cue"));
    assert!(gamelist.contains("./other.cue"));
    let manifest = read_trash_manifest(root, &trash_id).unwrap();
    assert_eq!(manifest.id, trash_id);
    assert_eq!(manifest.files.len(), 3);
    assert_eq!(list_trash(root, None).unwrap().total_items, 1);
    // The item can be restored again from trash.
    let plan_again = plan_restore(root, &[trash_id], None).unwrap();
    assert_eq!(plan_again.summary.restorable_items, 1);
    // Changed file after restore rejects undo.
    let restore_plan2 = plan_restore(root, &[plan_again.items[0].trash_id.clone()], None).unwrap();
    let restored2 = execute_restore_plan(&restore_plan2, "op-r2", None, None, None).unwrap();
    let data2 = StoredUndoData::UndoRestore {
        items: restored2.restored_items.clone(),
        gamelist_hashes_after: restored2.gamelist_hashes_after.clone(),
    };
    let op2 = operation("op-r2", HistoryOperationType::Restore, &data2);
    write(&root.join("psx/game.bin"), b"modified-content");
    let undo2 = plan_undo(root, &op2, Utc::now(), None).unwrap();
    assert!(!undo2.undoable);
    assert!(undo2.reason.unwrap().contains("files changed"));
}

#[test]
fn undo_add_moves_added_rom_and_media_to_trash_and_removes_entry() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("lib");
    fs::create_dir_all(&root).unwrap();
    let source_dir = dir.path().join("src");
    let source = source_dir.join("mario.gba");
    write(&source, b"gba-rom-bytes");
    let plan = plan_add_roms(
        &root,
        &[source.to_string_lossy().into_owned()],
        &HashMap::new(),
        None,
    )
    .unwrap();
    let item_id = plan.items[0].id.clone();
    let decisions = vec![AddItemDecision {
        item_id,
        action: AddItemAction::Add,
    }];
    let added = execute_add_plan(&plan, &decisions, None, None, None).unwrap();
    assert_eq!(added.status, AddOperationStatus::Completed);
    assert_eq!(added.added_items.len(), 1);
    assert!(!added.used_replace);
    let added_item = added.added_items[0].clone();
    let dest = added_item.files[0].path.clone();
    assert!(root.join(&dest).is_file());

    // Simulate metadata/gamelist + media applied with the Add, updating the
    // recorded state so it reflects a completed metadata application.
    write(&root.join("gba/images/mario.png"), b"mario-cover");
    let mut gamelist = GameList::load(&root.join("gba/gamelist.xml")).unwrap();
    let mut fields = r36_core::gamelist::MetadataFields::default();
    fields.set("name", "Mario".to_string());
    fields.set("image", "./images/mario.png".to_string());
    gamelist.upsert_game("./mario.gba", &fields);
    gamelist
        .save_atomic(&root.join("gba/gamelist.xml"))
        .unwrap();
    let gl = GameList::load(&root.join("gba/gamelist.xml")).unwrap();
    let gl_hash = gl.original_hash().to_string();
    let media = AppliedFile {
        path: "gba/images/mario.png".to_string(),
        size_bytes: 11,
        sha256: {
            use sha2::{Digest, Sha256};
            format!("{:x}", Sha256::digest(b"mario-cover"))
        },
    };
    let data = StoredUndoData::UndoAdd {
        added_items: vec![AddAppliedItem {
            id: added_item.id.clone(),
            system_id: added_item.system_id.clone(),
            title: added_item.title.clone(),
            format: added_item.format,
            files: added_item.files.clone(),
        }],
        media_files: vec![media],
        gamelist_states: vec![AddGamelistState {
            system_id: "gba".to_string(),
            gamelist_path: "gba/gamelist.xml".to_string(),
            hash: gl_hash.clone(),
        }],
        used_replace: false,
    };
    let op = operation("op-add", HistoryOperationType::AddRom, &data);
    validate_undo_quick(&root, &op).unwrap();
    let undo_plan = plan_undo(&root, &op, Utc::now(), None).unwrap();
    assert!(undo_plan.undoable, "{:?}", undo_plan.reason);
    assert_eq!(undo_plan.action, "undo_add");
    assert_eq!(undo_plan.summary.total_items, 1);
    assert_eq!(undo_plan.summary.total_files, 2);

    let result =
        execute_undo_plan(&root, &undo_plan, "op-undo-add", &op, None, None, None).unwrap();
    assert_eq!(result.status, AddOperationStatus::Completed);
    assert_eq!(result.items_processed, 1);
    assert_eq!(result.files_moved, 2);
    assert!(!root.join(&dest).exists());
    assert!(!root.join("gba/images/mario.png").exists());
    let gamelist = fs::read_to_string(root.join("gba/gamelist.xml")).unwrap();
    assert!(!gamelist.contains("./mario.gba"));
    let snapshot = list_trash(&root, None).unwrap();
    assert_eq!(snapshot.total_items, 1);
    assert_eq!(snapshot.items[0].media_count, 1);
    // Restore brings back the added ROM, media and gamelist entry.
    let restore_plan = plan_restore(&root, &[snapshot.items[0].id.clone()], None).unwrap();
    let restored = execute_restore_plan(&restore_plan, "op-restore", None, None, None).unwrap();
    assert_eq!(restored.status, AddOperationStatus::Completed);
    assert!(root.join(&dest).is_file());
    assert!(root.join("gba/images/mario.png").is_file());
    assert!(
        fs::read_to_string(root.join("gba/gamelist.xml"))
            .unwrap()
            .contains("./mario.gba")
    );

    // Replace operations are not reversible.
    let replace_data = StoredUndoData::UndoAdd {
        added_items: vec![added_item.clone()],
        media_files: Vec::new(),
        gamelist_states: Vec::new(),
        used_replace: true,
    };
    let replace_op = operation("op-replace", HistoryOperationType::AddRom, &replace_data);
    let replace_plan = plan_undo(&root, &replace_op, Utc::now(), None).unwrap();
    assert!(!replace_plan.undoable);
    assert!(replace_plan.reason.unwrap().contains("Replace"));
}

#[test]
fn undo_add_rejects_changed_file_or_gamelist() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    make_library(root);
    // Build undo data for manual added file in existing psx system.
    let dest = "psx/new.cue";
    let incomplete_cue: &[u8] = b"FILE \"missing.bin\" BINARY\n";
    write(&root.join(dest), incomplete_cue);
    let hash = {
        use sha2::{Digest, Sha256};
        format!("{:x}", Sha256::digest(incomplete_cue))
    };
    let gl = GameList::load(&root.join("psx/gamelist.xml")).unwrap();
    let gl_hash = gl.original_hash().to_string();
    let data = StoredUndoData::UndoAdd {
        added_items: vec![AddAppliedItem {
            id: dest.to_string(),
            system_id: "psx".to_string(),
            title: "New".to_string(),
            format: r36_core::model::RomFormat::CueBin,
            files: vec![AppliedFile {
                path: dest.to_string(),
                size_bytes: incomplete_cue.len() as u64,
                sha256: hash,
            }],
        }],
        media_files: Vec::new(),
        gamelist_states: vec![AddGamelistState {
            system_id: "psx".to_string(),
            gamelist_path: "psx/gamelist.xml".to_string(),
            hash: gl_hash.clone(),
        }],
        used_replace: false,
    };
    let op = operation("op-add", HistoryOperationType::AddRom, &data);
    // Incomplete cue file -> scanner marks incomplete -> reject.
    let plan = plan_undo(root, &op, Utc::now(), None).unwrap();
    assert!(!plan.undoable);
    // Make it a valid standalone file and check success; then gamelist change.
    fs::remove_file(root.join(dest)).unwrap();
    write(&root.join("psx/new.gba"), b"new");
    let hash2 = {
        use sha2::{Digest, Sha256};
        format!("{:x}", Sha256::digest(b"new"))
    };
    let data2 = StoredUndoData::UndoAdd {
        added_items: vec![AddAppliedItem {
            id: "psx/new.gba".to_string(),
            system_id: "psx".to_string(),
            title: "New".to_string(),
            format: r36_core::model::RomFormat::SingleFile,
            files: vec![AppliedFile {
                path: "psx/new.gba".to_string(),
                size_bytes: 3,
                sha256: hash2,
            }],
        }],
        media_files: Vec::new(),
        gamelist_states: vec![AddGamelistState {
            system_id: "psx".to_string(),
            gamelist_path: "psx/gamelist.xml".to_string(),
            hash: gl_hash.clone(),
        }],
        used_replace: false,
    };
    let op2 = operation("op-add2", HistoryOperationType::AddRom, &data2);
    let plan2 = plan_undo(root, &op2, Utc::now(), None).unwrap();
    assert!(plan2.undoable, "{:?}", plan2.reason);
    // Change gamelist -> reject.
    let gl_text = fs::read_to_string(root.join("psx/gamelist.xml")).unwrap();
    write(
        &root.join("psx/gamelist.xml"),
        format!("{gl_text}<!-- x -->").as_bytes(),
    );
    let plan3 = plan_undo(root, &op2, Utc::now(), None).unwrap();
    assert!(!plan3.undoable);
    assert!(plan3.reason.unwrap().contains("gamelist.xml changed"));
    // Also test already-used state.
    let mut used_op = op2.clone();
    used_op.undo_state = UndoState::Used;
    let reason = validate_undo_quick(root, &used_op).unwrap_err();
    assert!(reason.contains("already undone"));
}
