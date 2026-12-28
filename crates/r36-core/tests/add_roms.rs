use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use r36_core::add_roms::{
    classify_system, execute_add_plan, plan_add_roms, AddItemAction, AddItemDecision, AddProgress,
    AddOperationStatus, AddSourceFile, ConflictKind,
};
use r36_core::library::scan_library;
use r36_core::logs::{LogLevel, Logger};
use tempfile::TempDir;

fn write_file(root: &Path, relative: &str, contents: &[u8]) {
    let path = root.join(relative);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, contents).unwrap();
}

fn write_zip(path: &Path, members: &[(&str, &[u8])]) {
    let file = fs::File::create(path).unwrap();
    let mut writer = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for (name, content) in members {
        writer.start_file(*name, options).unwrap();
        writer.write_all(content).unwrap();
    }
    writer.finish().unwrap();
}

fn path_string(path: &Path) -> String {
    path.to_string_lossy().to_string()
}

/// Snapshot of every file under `root`, as sorted (relative path, contents).
fn snapshot_tree(root: &Path) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    walk(root, root, &mut out);
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>)>) {
    let entries = fs::read_dir(dir).unwrap();
    let mut paths: Vec<PathBuf> = entries.map(|entry| entry.unwrap().path()).collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            walk(root, &path, out);
        } else {
            let rel = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .to_string();
            out.push((rel, fs::read(&path).unwrap()));
        }
    }
}

/// A temporary library (root) and a separate sources directory.
struct Fixture {
    _temp: TempDir,
    root: PathBuf,
    sources: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("library");
        let sources = temp.path().join("sources");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&sources).unwrap();
        Fixture {
            _temp: temp,
            root,
            sources,
        }
    }

    fn source(&self, name: &str, contents: &[u8]) -> String {
        let path = self.sources.join(name);
        write_file(&self.sources, name, contents);
        path_string(&path)
    }
}

// ---------------------------------------------------------------------------
// 1. Classification table cases
// ---------------------------------------------------------------------------

#[test]
fn classification_table_maps_extensions() {
    // Single-candidate extension.
    let (sys, _, _, ambiguous) = classify_system("game.gba", Some("gba"), None, &[]);
    assert_eq!(sys.as_deref(), Some("gba"));
    assert!(!ambiguous);

    // sfc prefers an existing `sfc` directory, otherwise defaults to `snes`.
    let (sys, _, _, ambiguous) =
        classify_system("game.sfc", Some("sfc"), None, &["sfc".to_string()]);
    assert_eq!(sys.as_deref(), Some("sfc"));
    assert!(!ambiguous);

    let (sys, _, _, ambiguous) = classify_system("game.sfc", Some("sfc"), None, &[]);
    assert_eq!(sys.as_deref(), Some("snes"));
    assert!(ambiguous);

    let (sys, _, _, ambiguous) =
        classify_system("game.sfc", Some("sfc"), None, &["snes".to_string(), "sfc".to_string()]);
    assert_eq!(sys.as_deref(), Some("snes"));
    assert!(ambiguous);

    // bin is ambiguous by default (multiple candidates, none existing).
    let (sys, _, _, ambiguous) = classify_system("game.bin", Some("bin"), None, &[]);
    assert_eq!(sys.as_deref(), Some("megadrive"));
    assert!(ambiguous);

    // zip with a recognized inner ROM classifies by that extension.
    let entries = vec!["game.gba".to_string()];
    let (sys, _, _, ambiguous) = classify_system("game.zip", Some("zip"), Some(&entries), &[]);
    assert_eq!(sys.as_deref(), Some("gba"));
    assert!(!ambiguous);

    // zip with unknown entries is ambiguous and unknown.
    let entries = vec!["readme.txt".to_string()];
    let (sys, _, _, ambiguous) = classify_system("game.zip", Some("zip"), Some(&entries), &[]);
    assert_eq!(sys, None);
    assert!(ambiguous);

    // unsupported extension.
    let (sys, _, _, ambiguous) = classify_system("notes.txt", Some("txt"), None, &[]);
    assert_eq!(sys, None);
    assert!(!ambiguous);
}

// ---------------------------------------------------------------------------
// 2. Plan happy path for two valid files
// ---------------------------------------------------------------------------

#[test]
fn plan_two_valid_files_into_existing_systems() {
    let fx = Fixture::new();
    fs::create_dir_all(fx.root.join("gba")).unwrap();
    fs::create_dir_all(fx.root.join("nes")).unwrap();
    let alpha = b"alpha-gba-rom";
    let beta = b"beta-nes-rom";
    let alpha_path = fx.source("alpha.gba", alpha);
    let beta_path = fx.source("beta.nes", beta);

    let before = snapshot_tree(&fx.root);

    let plan = plan_add_roms(
        &fx.root,
        &[alpha_path.clone(), beta_path.clone()],
        &HashMap::new(),
        None,
    )
    .unwrap();

    assert_eq!(plan.summary.total_items, 2);
    assert_eq!(plan.summary.total_files, 2);
    assert_eq!(plan.summary.ready_items, 2);
    assert_eq!(plan.summary.conflict_items, 0);
    assert_eq!(plan.summary.blocked_items, 0);
    assert_eq!(plan.summary.total_bytes, (alpha.len() + beta.len()) as u64);
    assert!(plan.summary.free_bytes > 0);
    assert!(plan.summary.space_sufficient);

    let gba = plan
        .items
        .iter()
        .find(|item| item.id == alpha_path)
        .unwrap();
    assert_eq!(gba.system_id.as_deref(), Some("gba"));
    assert_eq!(gba.destination_paths, vec!["gba/alpha.gba"]);
    assert_eq!(gba.default_action, AddItemAction::Add);
    assert!(gba.selected_by_default);
    assert!(!gba.blocked);
    assert!(gba.conflict.is_none());
    assert_eq!(gba.source_files.len(), 1);

    let nes = plan
        .items
        .iter()
        .find(|item| item.id == beta_path)
        .unwrap();
    assert_eq!(nes.system_id.as_deref(), Some("nes"));
    assert_eq!(nes.destination_paths, vec!["nes/beta.nes"]);

    // Planning is read-only: the library tree is unchanged.
    assert_eq!(snapshot_tree(&fx.root), before);
}

// ---------------------------------------------------------------------------
// 3. Plan conflicts
// ---------------------------------------------------------------------------

#[test]
fn plan_name_conflict_defaults_to_skip() {
    let fx = Fixture::new();
    fs::create_dir_all(fx.root.join("gba")).unwrap();
    write_file(&fx.root, "gba/game.gba", b"existing-content");
    let src = fx.source("game.gba", b"new-content");

    let plan = plan_add_roms(&fx.root, &[src.clone()], &HashMap::new(), None).unwrap();
    let item = &plan.items[0];
    assert!(!item.blocked);
    let conflict = item.conflict.as_ref().unwrap();
    assert_eq!(conflict.kind, ConflictKind::Name);
    assert_eq!(conflict.existing_paths, vec!["gba/game.gba"]);
    assert_eq!(item.default_action, AddItemAction::Skip);
    assert!(!item.selected_by_default);
    assert_eq!(plan.summary.conflict_items, 1);
    assert_eq!(plan.summary.ready_items, 0);
}

#[test]
fn plan_hash_conflict_sets_duplicate_of() {
    let fx = Fixture::new();
    fs::create_dir_all(fx.root.join("gba")).unwrap();
    write_file(&fx.root, "gba/original.gba", b"identical-bytes");
    let src = fx.source("copy.gba", b"identical-bytes");

    let plan = plan_add_roms(&fx.root, &[src.clone()], &HashMap::new(), None).unwrap();
    let item = &plan.items[0];
    let conflict = item.conflict.as_ref().unwrap();
    assert_eq!(conflict.kind, ConflictKind::Hash);
    assert_eq!(conflict.duplicate_of.as_deref(), Some("gba/original.gba"));
    assert_eq!(item.default_action, AddItemAction::Skip);
}

#[test]
fn plan_name_and_hash_conflict() {
    let fx = Fixture::new();
    fs::create_dir_all(fx.root.join("gba")).unwrap();
    write_file(&fx.root, "gba/game.gba", b"same-bytes");
    let src = fx.source("game.gba", b"same-bytes");

    let plan = plan_add_roms(&fx.root, &[src.clone()], &HashMap::new(), None).unwrap();
    let conflict = plan.items[0].conflict.as_ref().unwrap();
    assert_eq!(conflict.kind, ConflictKind::NameAndHash);
    assert_eq!(conflict.duplicate_of.as_deref(), Some("gba/game.gba"));
}

#[test]
fn plan_batch_duplicate_conflicts_second_item() {
    let fx = Fixture::new();
    fs::create_dir_all(fx.root.join("gba")).unwrap();
    let a = fx.source("a.gba", b"same-content");
    let b = fx.source("b.gba", b"same-content");

    let plan = plan_add_roms(
        &fx.root,
        &[a.clone(), b.clone()],
        &HashMap::new(),
        None,
    )
    .unwrap();

    let first = plan.items.iter().find(|item| item.id == a).unwrap();
    assert!(first.conflict.is_none());

    let second = plan.items.iter().find(|item| item.id == b).unwrap();
    let conflict = second.conflict.as_ref().unwrap();
    assert_eq!(conflict.kind, ConflictKind::DuplicateInBatch);
    assert_eq!(conflict.duplicate_of.as_deref(), Some(a.as_str()));
    assert_eq!(second.default_action, AddItemAction::Skip);
}

#[test]
fn rename_proposal_avoids_existing_collisions() {
    let fx = Fixture::new();
    fs::create_dir_all(fx.root.join("gba")).unwrap();
    write_file(&fx.root, "gba/game.gba", b"existing");
    write_file(&fx.root, "gba/game (1).gba", b"also existing");
    let src = fx.source("game.gba", b"new");

    let plan = plan_add_roms(&fx.root, &[src.clone()], &HashMap::new(), None).unwrap();
    let item = &plan.items[0];
    assert_eq!(item.renamed_destination_paths, vec!["gba/game (2).gba"]);
}

#[test]
fn same_basename_across_two_systems_does_not_conflict() {
    let fx = Fixture::new();
    let a = fx.source("one/game.bin", b"AAAA");
    let b = fx.source("two/game.bin", b"BBBB");
    let overrides = HashMap::from([
        (a.clone(), "megadrive".to_string()),
        (b.clone(), "psx".to_string()),
    ]);

    let plan = plan_add_roms(&fx.root, &[a.clone(), b.clone()], &overrides, None).unwrap();
    assert_eq!(plan.summary.ready_items, 2);
    assert_eq!(plan.summary.conflict_items, 0);
    for item in &plan.items {
        assert!(item.conflict.is_none());
    }
}

// ---------------------------------------------------------------------------
// 4. Multi-file source sets
// ---------------------------------------------------------------------------

#[test]
fn cue_absorbs_track_bins_into_one_item() {
    let fx = Fixture::new();
    let cue = b"FILE \"game (Track 1).bin\" BINARY\n  TRACK 01 MODE2/2352\n    INDEX 01 00:00:00\nFILE \"game (Track 2).bin\" BINARY\n  TRACK 02 AUDIO\n    INDEX 01 00:00:00\n";
    fx.source("game.cue", cue);
    fx.source("game (Track 1).bin", b"track-one");
    fx.source("game (Track 2).bin", b"track-two-longer");
    let cue_path = path_string(&fx.sources.join("game.cue"));
    let bin1_path = path_string(&fx.sources.join("game (Track 1).bin"));
    let bin2_path = path_string(&fx.sources.join("game (Track 2).bin"));

    let plan = plan_add_roms(
        &fx.root,
        &[cue_path.clone(), bin1_path.clone(), bin2_path.clone()],
        &HashMap::new(),
        None,
    )
    .unwrap();

    // One item only: the cue absorbs both bins.
    assert_eq!(plan.summary.total_items, 1);
    let item = &plan.items[0];
    assert_eq!(item.id, cue_path);
    assert_eq!(item.system_id.as_deref(), Some("psx"));
    assert_eq!(item.source_files.len(), 3);
    assert_eq!(item.source_files[0].relative_name, "game.cue");
    assert_eq!(item.source_files[1].relative_name, "game (Track 1).bin");
    assert_eq!(item.source_files[2].relative_name, "game (Track 2).bin");
    assert!(!item.blocked);
}

#[test]
fn cue_with_missing_bin_is_blocked() {
    let fx = Fixture::new();
    let broken_cue = b"FILE \"missing.bin\" BINARY\n  TRACK 01 MODE2/2352\n";
    let cue_path = fx.source("broken.cue", broken_cue);

    let plan = plan_add_roms(&fx.root, &[cue_path.clone()], &HashMap::new(), None).unwrap();
    let item = &plan.items[0];
    assert!(item.blocked);
    let conflict = item.conflict.as_ref().unwrap();
    assert_eq!(conflict.kind, ConflictKind::MissingReference);
    assert!(item
        .error
        .as_deref()
        .unwrap()
        .contains("Referenced file is missing: missing.bin"));
}

#[test]
fn m3u_merges_cue_and_chd() {
    let fx = Fixture::new();
    let pack_m3u = b"# pack\ngame.cue\ndisc.chd\n";
    let cue = b"FILE \"game.bin\" BINARY\n  TRACK 01 MODE2/2352\n";
    fx.source("pack.m3u", pack_m3u);
    fx.source("game.cue", cue);
    fx.source("game.bin", b"bin-data");
    fx.source("disc.chd", b"chd-data");
    let m3u_path = path_string(&fx.sources.join("pack.m3u"));

    let plan = plan_add_roms(&fx.root, &[m3u_path.clone()], &HashMap::new(), None).unwrap();
    let item = &plan.items[0];
    assert!(!item.blocked);
    assert_eq!(item.system_id.as_deref(), Some("psx"));
    assert_eq!(
        item.source_files
            .iter()
            .map(|f| f.relative_name.as_str())
            .collect::<Vec<_>>(),
        vec!["pack.m3u", "game.cue", "game.bin", "disc.chd"]
    );
}

#[test]
fn multi_file_duplicate_hash_detected_against_library() {
    let fx = Fixture::new();
    let gdi = b"1\n1 0 4 2352 track01.bin 0\n";
    let track = b"track-data-bytes";
    write_file(&fx.root, "dreamcast/disc1/game.gdi", gdi);
    write_file(&fx.root, "dreamcast/disc1/track01.bin", track);

    // A different source directory with the same content (same referenced
    // basenames) hashes identically but lands at a different destination.
    let src_gdi_path = fx.source("disc2/game.gdi", gdi);
    fx.source("disc2/track01.bin", track);

    let plan = plan_add_roms(
        &fx.root,
        &[src_gdi_path.clone()],
        &HashMap::new(),
        None,
    )
    .unwrap();
    let item = &plan.items[0];
    assert_eq!(item.system_id.as_deref(), Some("dreamcast"));
    let conflict = item.conflict.as_ref().unwrap();
    assert_eq!(conflict.kind, ConflictKind::Hash);
    assert_eq!(
        conflict.duplicate_of.as_deref(),
        Some("dreamcast/disc1/game.gdi")
    );
}

// ---------------------------------------------------------------------------
// 5. System overrides
// ---------------------------------------------------------------------------

#[test]
fn override_bin_item_to_psx() {
    let fx = Fixture::new();
    let src = fx.source("game.bin", b"bin-data");
    let overrides = HashMap::from([(src.clone(), "psx".to_string())]);
    let plan = plan_add_roms(&fx.root, &[src.clone()], &overrides, None).unwrap();
    let item = &plan.items[0];
    assert_eq!(item.system_id.as_deref(), Some("psx"));
    assert_eq!(item.destination_paths, vec!["psx/game.bin"]);
    assert!(!item.blocked);
}

#[test]
fn unknown_zip_blocked_until_overridden() {
    let fx = Fixture::new();
    // A real zip whose entries do not identify a system.
    let zip_path = fx.sources.join("mystery.zip");
    write_zip(&zip_path, &[("readme.txt", &b"hello"[..])]);
    let zip_path_str = path_string(&zip_path);

    let plan = plan_add_roms(&fx.root, &[zip_path_str.clone()], &HashMap::new(), None).unwrap();
    let item = &plan.items[0];
    assert!(item.blocked);
    assert_eq!(
        item.conflict.as_ref().unwrap().kind,
        ConflictKind::UnknownSystem
    );

    let overrides = HashMap::from([(zip_path_str.clone(), "psx".to_string())]);
    let plan = plan_add_roms(&fx.root, &[zip_path_str.clone()], &overrides, None).unwrap();
    let item = &plan.items[0];
    assert!(!item.blocked);
    assert_eq!(item.system_id.as_deref(), Some("psx"));
}

#[test]
fn real_zip_with_gba_entry_classifies_to_gba() {
    let fx = Fixture::new();
    let zip_path = fx.sources.join("game.zip");
    write_zip(&zip_path, &[("game.gba", &b"gba-rom-bytes"[..])]);
    let zip_path_str = path_string(&zip_path);

    let plan = plan_add_roms(&fx.root, &[zip_path_str.clone()], &HashMap::new(), None).unwrap();
    let item = &plan.items[0];
    assert!(!item.blocked);
    assert_eq!(item.system_id.as_deref(), Some("gba"));
    assert_eq!(item.destination_paths, vec!["gba/game.zip"]);
}

// ---------------------------------------------------------------------------
// 6. Execute happy path
// ---------------------------------------------------------------------------

#[test]
fn execute_copies_rom_and_leaves_no_staging() {
    let fx = Fixture::new();
    fs::create_dir_all(fx.root.join("gba")).unwrap();
    let alpha = b"alpha-gba-rom";
    let src = fx.source("alpha.gba", alpha);

    let plan = plan_add_roms(&fx.root, &[src.clone()], &HashMap::new(), None).unwrap();
    let decisions = vec![AddItemDecision {
        item_id: src.clone(),
        action: AddItemAction::Add,
    }];

    let result = execute_add_plan(&plan, &decisions, None, None, None).unwrap();
    assert_eq!(result.status, AddOperationStatus::Completed);
    assert_eq!(result.items_added, 1);
    assert_eq!(result.files_copied, 1);
    assert_eq!(result.bytes_copied, alpha.len() as u64);
    assert!(result.error.is_none());

    assert_eq!(fs::read(fx.root.join("gba/alpha.gba")).unwrap(), alpha);

    // No staging or backup artifacts remain.
    for entry in fs::read_dir(fx.root.join("gba")).unwrap() {
        let name = entry.unwrap().file_name().to_string_lossy().into_owned();
        assert!(!name.starts_with(".r36tools-add"), "leftover: {name}");
    }

    let inventory = scan_library(&fx.root).unwrap();
    assert_eq!(inventory.total_roms, 1);
    assert_eq!(inventory.systems[0].system_id, "gba");
    assert_eq!(inventory.systems[0].roms[0].primary_path, "gba/alpha.gba");
}

#[test]
fn execute_creates_system_directory_at_execution_time() {
    let fx = Fixture::new();
    let src = fx.source("alpha.gba", b"rom-bytes");
    let plan = plan_add_roms(&fx.root, &[src.clone()], &HashMap::new(), None).unwrap();

    // Planning must not create the `gba` directory.
    assert!(!fx.root.join("gba").exists());

    let decisions = vec![AddItemDecision {
        item_id: src.clone(),
        action: AddItemAction::Add,
    }];
    execute_add_plan(&plan, &decisions, None, None, None).unwrap();
    assert!(fx.root.join("gba/alpha.gba").exists());
}

// ---------------------------------------------------------------------------
// 7. Execute skip
// ---------------------------------------------------------------------------

#[test]
fn execute_skip_copies_nothing_and_preserves_existing() {
    let fx = Fixture::new();
    fs::create_dir_all(fx.root.join("gba")).unwrap();
    write_file(&fx.root, "gba/game.gba", b"existing");
    let src = fx.source("game.gba", b"new-content");

    let plan = plan_add_roms(&fx.root, &[src.clone()], &HashMap::new(), None).unwrap();
    let decisions = vec![AddItemDecision {
        item_id: src.clone(),
        action: AddItemAction::Skip,
    }];

    let result = execute_add_plan(&plan, &decisions, None, None, None).unwrap();
    assert_eq!(result.status, AddOperationStatus::Completed);
    assert_eq!(result.items_skipped, 1);
    assert_eq!(result.items_added, 0);
    assert_eq!(result.files_copied, 0);

    assert_eq!(fs::read(fx.root.join("gba/game.gba")).unwrap(), b"existing");
}

// ---------------------------------------------------------------------------
// 8. Execute rename
// ---------------------------------------------------------------------------

#[test]
fn execute_rename_writes_suffixed_file_and_rewrites_cue_refs() {
    let fx = Fixture::new();
    fs::create_dir_all(fx.root.join("psx")).unwrap();
    write_file(&fx.root, "psx/game.cue", b"old-cue");
    write_file(&fx.root, "psx/game.bin", b"old-bin");

    let cue = b"FILE \"game.bin\" BINARY\n  TRACK 01 MODE2/2352\n    INDEX 01 00:00:00\n";
    let src_cue = fx.source("game.cue", cue);
    let src_bin = fx.source("game.bin", b"new-bin-bytes");

    let plan = plan_add_roms(&fx.root, &[src_cue.clone()], &HashMap::new(), None).unwrap();
    let decisions = vec![AddItemDecision {
        item_id: src_cue.clone(),
        action: AddItemAction::Rename,
    }];

    let result = execute_add_plan(&plan, &decisions, None, None, None).unwrap();
    assert_eq!(result.status, AddOperationStatus::Completed);
    assert_eq!(result.items_renamed, 1);
    assert_eq!(result.files_copied, 2);

    // Originals untouched.
    assert_eq!(fs::read(fx.root.join("psx/game.cue")).unwrap(), b"old-cue");
    assert_eq!(fs::read(fx.root.join("psx/game.bin")).unwrap(), b"old-bin");

    // Renamed copies present, with the cue reference rewritten.
    assert!(fx.root.join("psx/game (1).bin").exists());
    let new_cue = fs::read_to_string(fx.root.join("psx/game (1).cue")).unwrap();
    assert!(new_cue.contains("game (1).bin"), "cue content: {new_cue}");

    let _ = src_bin;
}

// ---------------------------------------------------------------------------
// 9. Execute replace and rollback
// ---------------------------------------------------------------------------

#[test]
fn execute_replace_overwrites_existing_and_cleans_backups() {
    let fx = Fixture::new();
    fs::create_dir_all(fx.root.join("gba")).unwrap();
    write_file(&fx.root, "gba/game.gba", b"old-content");
    let src = fx.source("game.gba", b"new-content");

    let plan = plan_add_roms(&fx.root, &[src.clone()], &HashMap::new(), None).unwrap();
    let decisions = vec![AddItemDecision {
        item_id: src.clone(),
        action: AddItemAction::Replace,
    }];

    let result = execute_add_plan(&plan, &decisions, None, None, None).unwrap();
    assert_eq!(result.status, AddOperationStatus::Completed);
    assert_eq!(result.items_replaced, 1);

    assert_eq!(fs::read(fx.root.join("gba/game.gba")).unwrap(), b"new-content");

    for entry in fs::read_dir(fx.root.join("gba")).unwrap() {
        let name = entry.unwrap().file_name().to_string_lossy().into_owned();
        assert!(!name.starts_with(".r36tools-add"), "leftover: {name}");
    }
}

#[test]
fn execute_failure_keeps_completed_items_and_cleans_failed_item() {
    let fx = Fixture::new();
    fs::create_dir_all(fx.root.join("gba")).unwrap();
    let alpha = b"alpha";
    let beta = b"beta";
    let alpha_path = fx.source("alpha.gba", alpha);
    let beta_path = fx.source("beta.gba", beta);

    let plan = plan_add_roms(
        &fx.root,
        &[alpha_path.clone(), beta_path.clone()],
        &HashMap::new(),
        None,
    )
    .unwrap();

    // Change the second source after planning: same length, different bytes.
    fs::write(&beta_path, b"beTA").unwrap();

    let decisions = vec![
        AddItemDecision {
            item_id: alpha_path.clone(),
            action: AddItemAction::Add,
        },
        AddItemDecision {
            item_id: beta_path.clone(),
            action: AddItemAction::Add,
        },
    ];

    let result = execute_add_plan(&plan, &decisions, None, None, None).unwrap();
    assert_eq!(result.status, AddOperationStatus::Failed);
    assert!(result.error.is_some());
    // First item was committed before the failure.
    assert_eq!(result.items_added, 1);
    assert_eq!(result.files_copied, 1);
    assert_eq!(result.bytes_copied, alpha.len() as u64);

    assert_eq!(fs::read(fx.root.join("gba/alpha.gba")).unwrap(), alpha);
    assert!(!fx.root.join("gba/beta.gba").exists());

    // No staging leftovers.
    for entry in fs::read_dir(fx.root.join("gba")).unwrap() {
        let name = entry.unwrap().file_name().to_string_lossy().into_owned();
        assert!(!name.starts_with(".r36tools-add"), "leftover: {name}");
    }
}

// ---------------------------------------------------------------------------
// 10. Cancellation
// ---------------------------------------------------------------------------

#[test]
fn execute_cancellation_cleans_staging_and_keeps_completed_items() {
    let fx = Fixture::new();
    fs::create_dir_all(fx.root.join("gba")).unwrap();
    let alpha = b"alpha";
    let big = vec![b'B'; 256 * 1024];
    let alpha_path = fx.source("alpha.gba", alpha);
    let big_path = fx.source("beta.gba", &big);

    let plan = plan_add_roms(
        &fx.root,
        &[alpha_path.clone(), big_path.clone()],
        &HashMap::new(),
        None,
    )
    .unwrap();
    let decisions = vec![
        AddItemDecision {
            item_id: alpha_path.clone(),
            action: AddItemAction::Add,
        },
        AddItemDecision {
            item_id: big_path.clone(),
            action: AddItemAction::Add,
        },
    ];

    let cancel = AtomicBool::new(false);
    let mut callback = |progress: &AddProgress| {
        if progress.item_index >= 2 {
            cancel.store(true, Ordering::Relaxed);
        }
    };

    let result = execute_add_plan(
        &plan,
        &decisions,
        None,
        Some(&cancel),
        Some(&mut callback),
    )
    .unwrap();

    assert_eq!(result.status, AddOperationStatus::Cancelled);
    assert_eq!(result.items_added, 1);
    assert!(fs::read(fx.root.join("gba/alpha.gba")).unwrap() == alpha);
    assert!(!fx.root.join("gba/beta.gba").exists());

    for entry in fs::read_dir(fx.root.join("gba")).unwrap() {
        let name = entry.unwrap().file_name().to_string_lossy().into_owned();
        assert!(!name.starts_with(".r36tools-add"), "leftover: {name}");
    }
}

// ---------------------------------------------------------------------------
// 11. Space accounting
// ---------------------------------------------------------------------------

#[test]
fn plan_space_sufficient_matches_bytes_vs_free() {
    let fx = Fixture::new();
    fs::create_dir_all(fx.root.join("gba")).unwrap();
    let src = fx.source("alpha.gba", b"some-bytes");

    let plan = plan_add_roms(&fx.root, &[src.clone()], &HashMap::new(), None).unwrap();
    assert!(plan.summary.free_bytes > 0);
    assert_eq!(
        plan.summary.space_sufficient,
        plan.summary.total_bytes <= plan.summary.free_bytes
    );
}

#[test]
fn execute_rejects_empty_decisions() {
    let fx = Fixture::new();
    fs::create_dir_all(fx.root.join("gba")).unwrap();
    write_file(&fx.root, "gba/game.gba", b"existing");
    let src = fx.source("game.gba", b"new-content");

    let plan = plan_add_roms(&fx.root, &[src.clone()], &HashMap::new(), None).unwrap();

    // An empty decision list (nothing selected to add) is rejected.
    let err = execute_add_plan(&plan, &[], None, None, None).unwrap_err();
    assert!(err.to_string().contains("Select at least one ROM to add"));
}

#[test]
fn execute_rejects_invalid_actions() {
    let fx = Fixture::new();
    fs::create_dir_all(fx.root.join("gba")).unwrap();
    write_file(&fx.root, "gba/game.gba", b"existing");
    let conflict_src = fx.source("game.gba", b"new-content");
    let plain_src = fx.source("plain.gba", b"plain");

    let conflict_plan =
        plan_add_roms(&fx.root, &[conflict_src.clone()], &HashMap::new(), None).unwrap();
    // A conflicting item cannot be added directly.
    let err = execute_add_plan(
        &conflict_plan,
        &[AddItemDecision {
            item_id: conflict_src.clone(),
            action: AddItemAction::Add,
        }],
        None,
        None,
        None,
    )
    .unwrap_err();
    assert!(err.to_string().contains("Conflicting item cannot be added"));

    let plain_plan = plan_add_roms(&fx.root, &[plain_src.clone()], &HashMap::new(), None).unwrap();
    // A non-conflicting item cannot be replaced.
    let err = execute_add_plan(
        &plain_plan,
        &[AddItemDecision {
            item_id: plain_src.clone(),
            action: AddItemAction::Replace,
        }],
        None,
        None,
        None,
    )
    .unwrap_err();
    assert!(err.to_string().contains("Non-conflicting item cannot be replaced"));
}

// ---------------------------------------------------------------------------
// 12. Logging
// ---------------------------------------------------------------------------

#[test]
fn logging_records_plan_copy_and_finish_under_add_category() {
    let fx = Fixture::new();
    fs::create_dir_all(fx.root.join("gba")).unwrap();
    let src = fx.source("alpha.gba", b"alpha-rom");
    let log_dir = fx.root.join("logs");
    let logger = Logger::new(&log_dir, 1024 * 1024).unwrap();

    let plan = plan_add_roms(&fx.root, &[src.clone()], &HashMap::new(), Some(&logger)).unwrap();
    let decisions = vec![AddItemDecision {
        item_id: src.clone(),
        action: AddItemAction::Add,
    }];
    execute_add_plan(&plan, &decisions, Some(&logger), None, None).unwrap();

    let entries = logger.read_recent(100).unwrap();
    let add_entries: Vec<_> = entries
        .iter()
        .filter(|entry| entry.category == "add")
        .collect();
    assert!(!add_entries.is_empty());

    let messages: Vec<&str> = add_entries.iter().map(|entry| entry.message.as_str()).collect();
    assert!(messages.contains(&"Add plan started"));
    assert!(messages.contains(&"Add plan ready"));
    assert!(messages.contains(&"Add item copied"));
    assert!(messages.contains(&"Add operation finished"));

    // The operation-start log includes a decisions summary.
    let started = add_entries
        .iter()
        .find(|entry| entry.message == "Add operation started")
        .unwrap();
    assert!(started.details.as_deref().unwrap_or("").contains("decisions="));
}

#[test]
fn logging_records_failure() {
    let fx = Fixture::new();
    fs::create_dir_all(fx.root.join("gba")).unwrap();
    let alpha = fx.source("alpha.gba", b"alpha");
    let beta = fx.source("beta.gba", b"beta");
    let log_dir = fx.root.join("logs");
    let logger = Logger::new(&log_dir, 1024 * 1024).unwrap();

    let plan = plan_add_roms(
        &fx.root,
        &[alpha.clone(), beta.clone()],
        &HashMap::new(),
        Some(&logger),
    )
    .unwrap();
    fs::write(&beta, b"beTA").unwrap();
    let decisions = vec![
        AddItemDecision {
            item_id: alpha.clone(),
            action: AddItemAction::Add,
        },
        AddItemDecision {
            item_id: beta.clone(),
            action: AddItemAction::Add,
        },
    ];
    execute_add_plan(&plan, &decisions, Some(&logger), None, None).unwrap();

    let entries = logger.read_recent(100).unwrap();
    let messages: Vec<&str> = entries
        .iter()
        .filter(|entry| entry.category == "add")
        .map(|entry| entry.message.as_str())
        .collect();
    assert!(messages.contains(&"Add operation failed"));
}

// ---------------------------------------------------------------------------
// 13. Regression tests (review fixes)
// ---------------------------------------------------------------------------

#[test]
fn replace_restores_when_later_destination_is_a_directory() {
    let fx = Fixture::new();
    fs::create_dir_all(fx.root.join("psx")).unwrap();
    write_file(&fx.root, "psx/game.cue", b"old-cue");
    // A *directory* at the second destination path.
    fs::create_dir_all(fx.root.join("psx/game.bin")).unwrap();

    let cue = b"FILE \"game.bin\" BINARY\n  TRACK 01 MODE2/2352\n";
    let src_cue = fx.source("game.cue", cue);
    let src_bin = fx.source("game.bin", b"new-bin");

    let plan = plan_add_roms(&fx.root, &[src_cue.clone()], &HashMap::new(), None).unwrap();
    assert!(plan.items[0].conflict.is_some());

    let decisions = vec![AddItemDecision {
        item_id: src_cue.clone(),
        action: AddItemAction::Replace,
    }];
    let result = execute_add_plan(&plan, &decisions, None, None, None).unwrap();
    assert_eq!(result.status, AddOperationStatus::Failed);
    assert!(result.error.is_some());

    // The first file is untouched (never left as a hidden backup), the
    // directory is intact, and no hidden backup/temp artifacts remain.
    assert_eq!(fs::read(fx.root.join("psx/game.cue")).unwrap(), b"old-cue");
    assert!(fx.root.join("psx/game.bin").is_dir());
    for entry in fs::read_dir(fx.root.join("psx")).unwrap() {
        let name = entry.unwrap().file_name().to_string_lossy().into_owned();
        assert!(!name.starts_with(".r36tools-add"), "leftover: {name}");
    }
    let _ = src_bin;
}

#[test]
fn execute_cleans_created_system_dir_on_failed() {
    let fx = Fixture::new();
    let src = fx.source("alpha.gba", b"alpha");
    let plan = plan_add_roms(&fx.root, &[src.clone()], &HashMap::new(), None).unwrap();

    // Change the source so the copy fails; the `gba` directory was created
    // during execution and must be removed (it is empty).
    fs::write(&src, b"changed-content-longer").unwrap();
    let decisions = vec![AddItemDecision {
        item_id: src.clone(),
        action: AddItemAction::Add,
    }];
    let result = execute_add_plan(&plan, &decisions, None, None, None).unwrap();
    assert_eq!(result.status, AddOperationStatus::Failed);
    assert!(!fx.root.join("gba").exists());
}

#[test]
fn execute_rename_rewrites_quoted_gdi_refs() {
    let fx = Fixture::new();
    fs::create_dir_all(fx.root.join("dreamcast")).unwrap();
    write_file(&fx.root, "dreamcast/game.gdi", b"old-gdi");
    write_file(&fx.root, "dreamcast/track01.bin", b"old-track");

    let gdi = b"1\n1 0 4 2352 \"track01.bin\" 0\n";
    let src_gdi = fx.source("game.gdi", gdi);
    let src_track = fx.source("track01.bin", b"new-track");

    let plan = plan_add_roms(&fx.root, &[src_gdi.clone()], &HashMap::new(), None).unwrap();
    let decisions = vec![AddItemDecision {
        item_id: src_gdi.clone(),
        action: AddItemAction::Rename,
    }];
    let result = execute_add_plan(&plan, &decisions, None, None, None).unwrap();
    assert_eq!(result.status, AddOperationStatus::Completed);
    assert_eq!(result.items_renamed, 1);

    let new_gdi = fs::read_to_string(fx.root.join("dreamcast/game (1).gdi")).unwrap();
    assert!(
        new_gdi.contains("\"track01 (1).bin\""),
        "gdi content: {new_gdi}"
    );
    assert!(!new_gdi.contains("\"\""), "double quote in gdi: {new_gdi}");
    assert!(fx.root.join("dreamcast/track01 (1).bin").exists());
    let _ = src_track;
}

#[test]
fn execute_rename_rewrites_m3u_refs() {
    let fx = Fixture::new();
    fs::create_dir_all(fx.root.join("psx")).unwrap();
    write_file(&fx.root, "psx/pack.m3u", b"old-m3u");
    write_file(&fx.root, "psx/game.cue", b"old-cue");
    write_file(&fx.root, "psx/game.bin", b"old-bin");

    let m3u = b"game.cue\n";
    let cue = b"FILE \"game.bin\" BINARY\n";
    let src_m3u = fx.source("pack.m3u", m3u);
    let src_cue = fx.source("game.cue", cue);
    let src_bin = fx.source("game.bin", b"new-bin");

    let plan = plan_add_roms(&fx.root, &[src_m3u.clone()], &HashMap::new(), None).unwrap();
    let decisions = vec![AddItemDecision {
        item_id: src_m3u.clone(),
        action: AddItemAction::Rename,
    }];
    let result = execute_add_plan(&plan, &decisions, None, None, None).unwrap();
    assert_eq!(result.status, AddOperationStatus::Completed);
    assert_eq!(result.items_renamed, 1);

    let new_m3u = fs::read_to_string(fx.root.join("psx/pack (1).m3u")).unwrap();
    assert!(new_m3u.contains("game (1).cue"), "m3u content: {new_m3u}");
    let new_cue = fs::read_to_string(fx.root.join("psx/game (1).cue")).unwrap();
    assert!(new_cue.contains("game (1).bin"), "cue content: {new_cue}");
    let _ = (src_cue, src_bin);
}

#[test]
fn execute_rejects_add_and_replace_same_destination() {
    let fx = Fixture::new();
    let a = fx.source("one/game.gba", b"AAAA");
    let b = fx.source("two/game.gba", b"BBBB");
    let plan = plan_add_roms(&fx.root, &[a.clone(), b.clone()], &HashMap::new(), None).unwrap();

    let decisions = vec![
        AddItemDecision {
            item_id: a.clone(),
            action: AddItemAction::Add,
        },
        AddItemDecision {
            item_id: b.clone(),
            action: AddItemAction::Replace,
        },
    ];
    let err = execute_add_plan(&plan, &decisions, None, None, None).unwrap_err();
    assert!(err.to_string().contains("same destination"));
}

#[test]
fn execute_rejects_two_replaces_same_destination() {
    let fx = Fixture::new();
    fs::create_dir_all(fx.root.join("gba")).unwrap();
    write_file(&fx.root, "gba/game.gba", b"existing");
    let a = fx.source("one/game.gba", b"AAAA");
    let b = fx.source("two/game.gba", b"BBBB");
    let plan = plan_add_roms(&fx.root, &[a.clone(), b.clone()], &HashMap::new(), None).unwrap();

    let decisions = vec![
        AddItemDecision {
            item_id: a.clone(),
            action: AddItemAction::Replace,
        },
        AddItemDecision {
            item_id: b.clone(),
            action: AddItemAction::Replace,
        },
    ];
    let err = execute_add_plan(&plan, &decisions, None, None, None).unwrap_err();
    assert!(err.to_string().contains("same destination"));
}

#[test]
fn execute_cancels_during_finalizing_and_cleans_up() {
    let fx = Fixture::new();
    let src = fx.source("alpha.gba", b"alpha-bytes");
    let plan = plan_add_roms(&fx.root, &[src.clone()], &HashMap::new(), None).unwrap();
    let decisions = vec![AddItemDecision {
        item_id: src.clone(),
        action: AddItemAction::Add,
    }];

    let cancel = AtomicBool::new(false);
    let mut callback = |progress: &AddProgress| {
        if progress.phase == "finalizing" {
            cancel.store(true, Ordering::Relaxed);
        }
    };
    let result = execute_add_plan(&plan, &decisions, None, Some(&cancel), Some(&mut callback))
        .unwrap();

    assert_eq!(result.status, AddOperationStatus::Cancelled);
    assert!(!fx.root.join("gba/alpha.gba").exists());
    // The created (now empty) system directory is cleaned up.
    assert!(!fx.root.join("gba").exists());
}

#[test]
fn blocked_set_does_not_absorb_explicitly_selected_files() {
    let fx = Fixture::new();
    let m3u = b"game.cue\nmissing.bin\n";
    let cue = b"FILE \"game.bin\" BINARY\n";
    let m3u_path = fx.source("pack.m3u", m3u);
    let cue_path = fx.source("game.cue", cue);
    let bin_path = fx.source("game.bin", b"bin-data");

    let plan = plan_add_roms(
        &fx.root,
        &[m3u_path.clone(), cue_path.clone(), bin_path.clone()],
        &HashMap::new(),
        None,
    )
    .unwrap();

    // Two items: the blocked m3u and the valid cue (which absorbs game.bin).
    assert_eq!(plan.summary.total_items, 2);
    let blocked = plan.items.iter().find(|item| item.blocked).unwrap();
    assert_eq!(blocked.id, m3u_path);
    assert_eq!(
        blocked.conflict.as_ref().unwrap().kind,
        ConflictKind::MissingReference
    );

    let cue_item = plan.items.iter().find(|item| item.id == cue_path).unwrap();
    assert!(!cue_item.blocked);
    assert_eq!(cue_item.source_files.len(), 2);
    assert!(plan.items.iter().all(|item| item.id != bin_path));
}

#[test]
fn batch_name_conflict_message_says_another_selected_file() {
    let fx = Fixture::new();
    let a = fx.source("one/game.gba", b"AAAA");
    let b = fx.source("two/game.gba", b"BBBB");
    let plan = plan_add_roms(&fx.root, &[a.clone(), b.clone()], &HashMap::new(), None).unwrap();

    let second = plan.items.iter().find(|item| item.id == b).unwrap();
    let conflict = second.conflict.as_ref().unwrap();
    assert_eq!(conflict.kind, ConflictKind::Name);
    assert_eq!(
        conflict.message,
        "Another selected file targets gba/game.gba"
    );
}

#[test]
fn cue_escaping_and_absolute_refs_are_blocked() {
    let fx = Fixture::new();
    let escape = fx.source("escape.cue", b"FILE \"../outside.bin\" BINARY\n");
    let absolute = fx.source("absolute.cue", b"FILE \"/tmp/outside.bin\" BINARY\n");

    let plan = plan_add_roms(&fx.root, &[escape.clone()], &HashMap::new(), None).unwrap();
    let item = &plan.items[0];
    assert!(item.blocked);
    assert_eq!(
        item.conflict.as_ref().unwrap().kind,
        ConflictKind::MissingReference
    );

    let plan = plan_add_roms(&fx.root, &[absolute.clone()], &HashMap::new(), None).unwrap();
    let item = &plan.items[0];
    assert!(item.blocked);
    assert_eq!(
        item.conflict.as_ref().unwrap().kind,
        ConflictKind::MissingReference
    );
}

#[test]
fn cue_reference_cycle_is_blocked() {
    let fx = Fixture::new();
    let a_m3u = fx.source("a.m3u", b"b.m3u\n");
    let b_m3u = fx.source("b.m3u", b"a.m3u\n");

    let plan = plan_add_roms(&fx.root, &[a_m3u.clone()], &HashMap::new(), None).unwrap();
    let item = &plan.items[0];
    assert!(item.blocked);
    assert_eq!(
        item.conflict.as_ref().unwrap().kind,
        ConflictKind::MissingReference
    );
    assert!(item
        .error
        .as_deref()
        .unwrap()
        .contains("Reference cycle detected"));
    let _ = b_m3u;
}

#[test]
fn unsafe_system_overrides_are_rejected() {
    let fx = Fixture::new();
    let src = fx.source("game.bin", b"bin-data");
    for bad in ["../psx", "", "/abs", "a\\b", ".hidden", " gba "] {
        let overrides = HashMap::from([(src.clone(), bad.to_string())]);
        let err = plan_add_roms(&fx.root, &[src.clone()], &overrides, None).unwrap_err();
        assert!(
            err.to_string().contains("Invalid system override"),
            "override {bad:?} was accepted"
        );
    }
}

#[test]
fn execute_rejects_hand_built_plan_with_missing_system_id() {
    let fx = Fixture::new();
    let src = fx.source("alpha.gba", b"alpha");
    let mut plan = plan_add_roms(&fx.root, &[src.clone()], &HashMap::new(), None).unwrap();
    // Corrupt the plan: remove the target system.
    plan.items[0].system_id = None;

    let decisions = vec![AddItemDecision {
        item_id: src.clone(),
        action: AddItemAction::Add,
    }];
    let err = execute_add_plan(&plan, &decisions, None, None, None).unwrap_err();
    assert!(err.to_string().contains("no target system"));
}

#[test]
fn logging_records_skip_and_cancellation() {
    let fx = Fixture::new();
    fs::create_dir_all(fx.root.join("gba")).unwrap();
    write_file(&fx.root, "gba/game.gba", b"existing");
    let src = fx.source("game.gba", b"new-content");
    let log_dir = fx.root.join("logs");
    let logger = Logger::new(&log_dir, 1024 * 1024).unwrap();

    let plan = plan_add_roms(&fx.root, &[src.clone()], &HashMap::new(), Some(&logger)).unwrap();
    let decisions = vec![AddItemDecision {
        item_id: src.clone(),
        action: AddItemAction::Skip,
    }];
    execute_add_plan(&plan, &decisions, Some(&logger), None, None).unwrap();

    let entries = logger.read_recent(100).unwrap();
    let messages: Vec<&str> = entries
        .iter()
        .filter(|entry| entry.category == "add")
        .map(|entry| entry.message.as_str())
        .collect();
    assert!(messages.contains(&"Add item skipped"));
    assert!(messages.contains(&"Add operation finished"));
}

#[test]
fn logging_records_cancellation() {
    let fx = Fixture::new();
    let src = fx.source("alpha.gba", b"alpha-bytes");
    let log_dir = fx.root.join("logs");
    let logger = Logger::new(&log_dir, 1024 * 1024).unwrap();

    let plan = plan_add_roms(&fx.root, &[src.clone()], &HashMap::new(), Some(&logger)).unwrap();
    let decisions = vec![AddItemDecision {
        item_id: src.clone(),
        action: AddItemAction::Add,
    }];
    let cancel = AtomicBool::new(false);
    let mut callback = |progress: &AddProgress| {
        if progress.phase == "finalizing" {
            cancel.store(true, Ordering::Relaxed);
        }
    };
    execute_add_plan(&plan, &decisions, Some(&logger), Some(&cancel), Some(&mut callback))
        .unwrap();

    let entries = logger.read_recent(100).unwrap();
    let messages: Vec<&str> = entries
        .iter()
        .filter(|entry| entry.category == "add")
        .map(|entry| entry.message.as_str())
        .collect();
    assert!(messages.contains(&"Add item cancelled"));
    assert!(messages.contains(&"Add operation cancelled"));
}

#[test]
fn logging_records_source_missing_as_warning() {
    let fx = Fixture::new();
    let missing = path_string(&fx.sources.join("does-not-exist.gba"));
    let log_dir = fx.root.join("logs");
    let logger = Logger::new(&log_dir, 1024 * 1024).unwrap();

    let plan = plan_add_roms(&fx.root, &[missing.clone()], &HashMap::new(), Some(&logger))
        .unwrap();
    assert!(plan.items[0].blocked);
    assert_eq!(
        plan.items[0].conflict.as_ref().unwrap().kind,
        ConflictKind::SourceMissing
    );

    let entries = logger.read_recent(100).unwrap();
    let warned = entries.iter().any(|entry| {
        entry.category == "add"
            && entry.message == "Add item blocked"
            && entry.level == LogLevel::Warn
    });
    assert!(warned, "expected a Warn-level 'Add item blocked' entry");
}

// ---------------------------------------------------------------------------
// 14. Scoped re-review residuals
// ---------------------------------------------------------------------------

#[test]
fn blocked_m3u_does_not_absorb_explicitly_selected_cue() {
    let fx = Fixture::new();
    // A mixed-system m3u (cue -> psx, gdi -> dreamcast) classifies as unknown
    // and is blocked, but all of its references exist on disk.
    let m3u = b"disc1/game.cue\ndisc2/game.gdi\n";
    let cue = b"FILE \"game.bin\" BINARY\n";
    let gdi = b"1\n1 0 4 2352 track01.bin 0\n";
    let m3u_path = fx.source("pack.m3u", m3u);
    let cue_path = fx.source("disc1/game.cue", cue);
    fx.source("disc1/game.bin", b"bin-data");
    fx.source("disc2/game.gdi", gdi);
    fx.source("disc2/track01.bin", b"track-data");

    let plan = plan_add_roms(
        &fx.root,
        &[m3u_path.clone(), cue_path.clone()],
        &HashMap::new(),
        None,
    )
    .unwrap();

    assert_eq!(plan.summary.total_items, 2);
    let blocked = plan.items.iter().find(|item| item.id == m3u_path).unwrap();
    assert!(blocked.blocked);
    assert_eq!(
        blocked.conflict.as_ref().unwrap().kind,
        ConflictKind::UnknownSystem
    );

    // The explicitly selected cue must remain its own valid plan item.
    let cue_item = plan.items.iter().find(|item| item.id == cue_path).unwrap();
    assert!(!cue_item.blocked);
    assert_eq!(cue_item.system_id.as_deref(), Some("psx"));
    assert_eq!(cue_item.source_files.len(), 2);
}

#[test]
fn execute_rejects_malformed_hand_built_plans() {
    let fx = Fixture::new();
    let src = fx.source("alpha.gba", b"alpha");
    let base_plan = plan_add_roms(&fx.root, &[src.clone()], &HashMap::new(), None).unwrap();
    let decisions = vec![AddItemDecision {
        item_id: src.clone(),
        action: AddItemAction::Add,
    }];

    // source_files.len() != destination_paths.len() must be rejected, not panic.
    let mut plan = base_plan.clone();
    plan.items[0].source_files.push(AddSourceFile {
        source_path: path_string(&fx.sources.join("ghost.gba")),
        relative_name: "ghost.gba".to_string(),
        size_bytes: 1,
        sha256: "x".to_string(),
    });
    let err = execute_add_plan(&plan, &decisions, None, None, None).unwrap_err();
    assert!(err.to_string().contains("Source file count does not match"));

    // Empty source_files must be rejected, not panic.
    let mut plan = base_plan.clone();
    plan.items[0].source_files.clear();
    let err = execute_add_plan(&plan, &decisions, None, None, None).unwrap_err();
    assert!(err.to_string().contains("no source files"));
}

#[test]
fn unknown_contents_reason_strings() {
    let zip_entries = vec!["readme.txt".to_string()];
    let (sys, _, reason, _) = classify_system("game.zip", Some("zip"), Some(&zip_entries), &[]);
    assert_eq!(sys, None);
    assert_eq!(reason, "Zip contents do not identify a system");

    let m3u_entries = vec!["readme.txt".to_string()];
    let (sys, _, reason, _) = classify_system("game.m3u", Some("m3u"), Some(&m3u_entries), &[]);
    assert_eq!(sys, None);
    assert_eq!(reason, "Playlist contents do not identify a system");
}
