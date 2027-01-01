use std::fs;
use std::path::Path;
use std::sync::atomic::AtomicBool;

use r36_core::add_roms::AddOperationStatus;
use r36_core::library::scan_library;
use r36_core::trash::{
    TrashFileKind, execute_delete_plan, execute_restore_plan, execute_trash_plan, list_trash,
    plan_delete_trash, plan_restore, plan_trash, read_trash_manifest,
};

fn write(path: &Path, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, bytes).unwrap();
}

fn rom_id(root: &Path, system: &str, primary: &str) -> String {
    scan_library(root)
        .unwrap()
        .systems
        .into_iter()
        .find(|s| s.system_id == system)
        .unwrap()
        .roms
        .into_iter()
        .find(|r| r.primary_path == primary)
        .unwrap()
        .id
}

fn make_psx_library(root: &Path) {
    write(
        &root.join("psx/game.cue"),
        b"FILE \"game.bin\" BINARY\n  TRACK 01 MODE2/2352\n",
    );
    write(&root.join("psx/game.bin"), b"disc-data-1234567890");
    write(&root.join("psx/images/game.png"), b"png-cover");
    write(
        &root.join("psx/gamelist.xml"),
        br#"<?xml version="1.0"?>
<gameList>
  <game>
    <path>./game.cue</path>
    <name>Game</name>
    <image>./images/game.png</image>
    <extra>keep-me</extra>
  </game>
  <game>
    <path>./other.cue</path>
    <name>Other</name>
  </game>
</gameList>
"#,
    );
    write(&root.join("psx/other.cue"), b"FILE \"other.bin\" BINARY\n");
    write(&root.join("psx/other.bin"), b"other-disc");
    write(&root.join("gba/other.gba"), b"gba-rom");
}

#[test]
fn trash_moves_multifile_and_media_then_restores() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    make_psx_library(root);
    let id = rom_id(root, "psx", "psx/game.cue");
    let plan = plan_trash(root, &[id.clone()], None).unwrap();
    assert_eq!(plan.summary.ready_items, 1);
    assert_eq!(plan.summary.rom_files, 2);
    assert_eq!(plan.summary.media_files, 1);
    assert_eq!(plan.summary.total_files, 3);
    // Plan is read-only.
    assert!(root.join("psx/game.cue").is_file());

    let result = execute_trash_plan(&plan, "op-test", None, None, None).unwrap();
    assert_eq!(result.status, AddOperationStatus::Completed);
    assert_eq!(result.items_trashed, 1);
    assert_eq!(result.files_moved, 3);
    assert_eq!(result.trashed_items.len(), 1);
    assert!(
        result
            .gamelist_hashes_after
            .iter()
            .any(|h| h.system_id == "psx")
    );
    assert!(!root.join("psx/game.cue").exists());
    assert!(!root.join("psx/game.bin").exists());
    assert!(!root.join("psx/images/game.png").exists());
    let gamelist = fs::read_to_string(root.join("psx/gamelist.xml")).unwrap();
    assert!(!gamelist.contains("./game.cue"));
    assert!(gamelist.contains("./other.cue"));
    let trash_id = result.trash_ids[0].clone();
    let manifest = read_trash_manifest(root, &trash_id).unwrap();
    assert_eq!(manifest.files.len(), 3);
    assert_eq!(
        manifest
            .files
            .iter()
            .filter(|f| f.kind == TrashFileKind::Media)
            .count(),
        1
    );
    assert!(manifest.gamelist.as_ref().unwrap().existed);
    assert!(
        manifest
            .gamelist
            .as_ref()
            .unwrap()
            .entry_xml
            .as_ref()
            .unwrap()
            .contains("keep-me")
    );
    let backup = manifest
        .gamelist
        .as_ref()
        .unwrap()
        .backup_path
        .as_ref()
        .unwrap();
    assert!(root.join(backup).is_file());
    assert!(
        root.join(".r36tools/trash")
            .join(&trash_id)
            .join("files/psx/game.cue")
            .is_file()
    );

    let snapshot = list_trash(root, None).unwrap();
    assert_eq!(snapshot.total_items, 1);
    assert_eq!(snapshot.items[0].media_count, 1);
    assert_eq!(snapshot.items[0].files.len(), 3);

    let restore_plan = plan_restore(root, &[trash_id.clone()], None).unwrap();
    assert_eq!(restore_plan.summary.restorable_items, 1);
    let restored = execute_restore_plan(&restore_plan, "op-restore", None, None, None).unwrap();
    assert_eq!(restored.status, AddOperationStatus::Completed);
    assert_eq!(restored.items_restored, 1);
    assert_eq!(restored.files_moved, 3);
    assert_eq!(
        fs::read(root.join("psx/game.cue")).unwrap(),
        b"FILE \"game.bin\" BINARY\n  TRACK 01 MODE2/2352\n"
    );
    assert_eq!(
        fs::read(root.join("psx/game.bin")).unwrap(),
        b"disc-data-1234567890"
    );
    assert_eq!(
        fs::read(root.join("psx/images/game.png")).unwrap(),
        b"png-cover"
    );
    let gamelist = fs::read_to_string(root.join("psx/gamelist.xml")).unwrap();
    assert!(gamelist.contains("./game.cue"));
    assert!(gamelist.contains("keep-me"));
    assert!(gamelist.contains("./other.cue"));
    assert!(list_trash(root, None).unwrap().items.is_empty());
    assert!(!root.join(".r36tools/trash").join(&trash_id).exists());
}

#[test]
fn shared_media_stays_with_warning() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(&root.join("snes/a.sfc"), b"a");
    write(&root.join("snes/b.sfc"), b"b");
    write(&root.join("snes/images/shared.png"), b"shared");
    write(
        &root.join("snes/gamelist.xml"),
        br#"<gameList>
  <game><path>./a.sfc</path><name>A</name><image>./images/shared.png</image></game>
  <game><path>./b.sfc</path><name>B</name><image>./images/shared.png</image></game>
</gameList>"#,
    );
    let id = rom_id(root, "snes", "snes/a.sfc");
    let plan = plan_trash(root, &[id], None).unwrap();
    assert_eq!(plan.summary.rom_files, 1);
    assert_eq!(plan.summary.media_files, 0);
    assert!(
        plan.items[0]
            .warnings
            .iter()
            .any(|w| w.contains("still referenced by another ROM"))
    );
    let result = execute_trash_plan(&plan, "op-shared", None, None, None).unwrap();
    assert_eq!(result.status, AddOperationStatus::Completed);
    assert!(root.join("snes/images/shared.png").is_file());
    assert!(!root.join("snes/a.sfc").exists());
}

#[test]
fn restore_conflict_never_overwrites() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    make_psx_library(root);
    let id = rom_id(root, "psx", "psx/game.cue");
    let plan = plan_trash(root, &[id], None).unwrap();
    let result = execute_trash_plan(&plan, "op-c", None, None, None).unwrap();
    let trash_id = result.trash_ids[0].clone();
    write(&root.join("psx/game.cue"), b"new user file");
    let restore_plan = plan_restore(root, &[trash_id.clone()], None).unwrap();
    let item = &restore_plan.items[0];
    assert!(!item.restorable);
    assert_eq!(item.conflict_paths, vec!["psx/game.cue".to_string()]);
    assert!(
        item.error
            .as_ref()
            .unwrap()
            .contains("original path is occupied")
            || item
                .error
                .as_ref()
                .unwrap()
                .contains("Original path is occupied")
    );
    assert!(execute_restore_plan(&restore_plan, "op-r", None, None, None).is_err());
    assert_eq!(
        fs::read(root.join("psx/game.cue")).unwrap(),
        b"new user file"
    );
    assert!(!root.join("psx/game.bin").exists());
    assert_eq!(list_trash(root, None).unwrap().total_items, 1);
    assert!(read_trash_manifest(root, &trash_id).is_ok());
}

#[test]
fn empty_trash_and_delete_permanent_remove_only_trash() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    make_psx_library(root);
    let a = rom_id(root, "psx", "psx/game.cue");
    let b = rom_id(root, "psx", "psx/other.cue");
    let plan = plan_trash(root, &[a, b], None).unwrap();
    let result = execute_trash_plan(&plan, "op-del", None, None, None).unwrap();
    assert_eq!(result.items_trashed, 2);
    let snapshot = list_trash(root, None).unwrap();
    assert_eq!(snapshot.total_items, 2);
    let one = snapshot.items[0].id.clone();
    let delete_one = plan_delete_trash(root, &[one.clone()], false, None).unwrap();
    assert!(delete_one.irreversible);
    let deleted = execute_delete_plan(&delete_one, "op-d1", None, None, None).unwrap();
    assert_eq!(deleted.items_deleted, 1);
    assert_eq!(list_trash(root, None).unwrap().total_items, 1);
    assert!(root.join("gba/other.gba").is_file());

    let empty = plan_delete_trash(root, &[], true, None).unwrap();
    assert!(empty.empty_trash);
    assert_eq!(empty.summary.total_items, 1);
    let deleted = execute_delete_plan(&empty, "op-d2", None, None, None).unwrap();
    assert_eq!(deleted.items_deleted, 1);
    assert!(list_trash(root, None).unwrap().items.is_empty());
    assert!(plan_delete_trash(root, &[], true, None).is_err());
    assert!(!root.join(".r36tools/trash").join(&one).exists());
}

#[test]
fn cancelled_and_failed_trash_leave_no_residue() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    make_psx_library(root);
    let id = rom_id(root, "psx", "psx/game.cue");
    let plan = plan_trash(root, &[id.clone()], None).unwrap();
    let cancel = AtomicBool::new(true);
    let result = execute_trash_plan(&plan, "op-cancel", None, Some(&cancel), None).unwrap();
    assert_eq!(result.status, AddOperationStatus::Cancelled);
    assert_eq!(result.items_trashed, 0);
    assert!(root.join("psx/game.cue").is_file());
    assert!(!root.join(".r36tools/trash/.tmp").exists());
    if let Ok(entries) = fs::read_dir(root.join(".r36tools/trash")) {
        assert_eq!(entries.count(), 0);
    }

    // Failure after files moved: corrupt gamelist after planning so execution
    // must roll back the moves and remove the temp dir.
    let plan2 = plan_trash(root, &[id], None).unwrap();
    fs::write(root.join("psx/gamelist.xml"), b"<gameList><game>").unwrap();
    let failed = execute_trash_plan(&plan2, "op-fail", None, None, None).unwrap();
    assert_eq!(failed.status, AddOperationStatus::Failed);
    assert_eq!(failed.items_trashed, 0);
    assert!(failed.error.is_some());
    assert!(root.join("psx/game.cue").is_file());
    assert!(root.join("psx/game.bin").is_file());
    assert!(root.join("psx/images/game.png").is_file());
    let entries = fs::read_dir(root.join(".r36tools/trash"))
        .map(|it| it.count())
        .unwrap_or(0);
    assert_eq!(entries, 0);
}

#[test]
fn invalid_manifest_paths_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    make_psx_library(root);
    let id = rom_id(root, "psx", "psx/game.cue");
    let plan = plan_trash(root, &[id], None).unwrap();
    let result = execute_trash_plan(&plan, "op-v", None, None, None).unwrap();
    let trash_id = result.trash_ids[0].clone();
    assert!(read_trash_manifest(root, "../escape").is_err());
    let manifest_path = root
        .join(".r36tools/trash")
        .join(&trash_id)
        .join("manifest.json");
    let mut json: serde_json::Value =
        serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();
    json["files"][0]["trash_path"] = serde_json::Value::String("../outside".to_string());
    fs::write(&manifest_path, serde_json::to_vec(&json).unwrap()).unwrap();
    assert!(read_trash_manifest(root, &trash_id).is_err());
}

#[test]
fn dtos_serialize_snake_case() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    make_psx_library(root);
    let id = rom_id(root, "psx", "psx/game.cue");
    let plan = plan_trash(root, &[id], None).unwrap();
    let value = serde_json::to_value(&plan).unwrap();
    assert_eq!(value["summary"]["media_files"], 1);
    assert_eq!(value["items"][0]["files"][0]["kind"], "rom");
    let result = execute_trash_plan(&plan, "op-s", None, None, None).unwrap();
    let value = serde_json::to_value(&result).unwrap();
    assert_eq!(value["status"], "completed");
    assert_eq!(value["trashed_items"][0]["system_id"], "psx");
}
