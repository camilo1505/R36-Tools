use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use r36_core::add_roms::{
    classify_system, execute_add_plan, plan_add_roms, AddItemAction, AddItemDecision, AddProgress,
    AddOperationStatus, ConflictKind,
};
use r36_core::library::scan_library;
use r36_core::logs::Logger;
use tempfile::TempDir;

fn write_file(root: &Path, relative: &str, contents: &[u8]) {
    let path = root.join(relative);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, contents).unwrap();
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
    // A zip whose entries do not identify a system.
    let zip_path = fx.source("mystery.zip", b"not-really-a-zip");
    // The zip is unreadable, so classify_system has no entries to inspect.
    let plan = plan_add_roms(&fx.root, &[zip_path.clone()], &HashMap::new(), None).unwrap();
    let item = &plan.items[0];
    assert!(item.blocked);
    assert_eq!(
        item.conflict.as_ref().unwrap().kind,
        ConflictKind::UnknownSystem
    );

    let overrides = HashMap::from([(zip_path.clone(), "psx".to_string())]);
    let plan = plan_add_roms(&fx.root, &[zip_path.clone()], &overrides, None).unwrap();
    let item = &plan.items[0];
    assert!(!item.blocked);
    assert_eq!(item.system_id.as_deref(), Some("psx"));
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
