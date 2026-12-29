use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use r36_core::add_roms::{
    AddItemAction, AddItemDecision, AddOperationStatus, AddProgress, AddSourceFile, ConflictKind,
    classify_system, execute_add_plan, execute_add_plan_with_metadata, plan_add_roms,
    plan_add_roms_with_context,
};
use r36_core::gamelist::GameList;
use r36_core::http::{Clock, HttpError, HttpResponse, HttpTransport};
use r36_core::launchbox::LaunchBoxClient;
use r36_core::library::scan_library;
use r36_core::logs::{LogLevel, Logger};
use r36_core::metadata::{MatchConfidence, PreviewAction};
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

    let (sys, _, _, ambiguous) = classify_system(
        "game.sfc",
        Some("sfc"),
        None,
        &["snes".to_string(), "sfc".to_string()],
    );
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

    let nes = plan.items.iter().find(|item| item.id == beta_path).unwrap();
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

    let plan = plan_add_roms(&fx.root, &[a.clone(), b.clone()], &HashMap::new(), None).unwrap();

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
    assert!(
        item.error
            .as_deref()
            .unwrap()
            .contains("Referenced file is missing: missing.bin")
    );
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

    let plan = plan_add_roms(&fx.root, &[src_gdi_path.clone()], &HashMap::new(), None).unwrap();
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

#[test]
fn execute_rename_avoids_occupied_planned_target_with_next_free_suffix() {
    let fx = Fixture::new();
    fs::create_dir_all(fx.root.join("gba")).unwrap();
    write_file(&fx.root, "gba/game.gba", b"existing");
    let src = fx.source("game.gba", b"new-content");

    let plan = plan_add_roms(&fx.root, &[src.clone()], &HashMap::new(), None).unwrap();
    assert_eq!(
        plan.items[0].conflict.as_ref().unwrap().kind,
        ConflictKind::Name
    );
    assert_eq!(
        plan.items[0].renamed_destination_paths,
        vec!["gba/game (1).gba"]
    );

    // A file appears at the planned rename destination before execution.
    write_file(&fx.root, "gba/game (1).gba", b"occupied-target");

    let decisions = vec![AddItemDecision {
        item_id: src,
        action: AddItemAction::Rename,
    }];
    let result = execute_add_plan(&plan, &decisions, None, None, None).unwrap();
    assert_eq!(result.status, AddOperationStatus::Completed);
    assert_eq!(result.items_renamed, 1);
    assert_eq!(result.files_copied, 1);

    // Neither existing file was overwritten; the next free suffix was used.
    assert_eq!(fs::read(fx.root.join("gba/game.gba")).unwrap(), b"existing");
    assert_eq!(
        fs::read(fx.root.join("gba/game (1).gba")).unwrap(),
        b"occupied-target"
    );
    assert_eq!(
        fs::read(fx.root.join("gba/game (2).gba")).unwrap(),
        b"new-content"
    );
    for entry in fs::read_dir(fx.root.join("gba")).unwrap() {
        let name = entry.unwrap().file_name().to_string_lossy().into_owned();
        assert!(!name.starts_with(".r36tools-add"), "leftover: {name}");
    }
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

    assert_eq!(
        fs::read(fx.root.join("gba/game.gba")).unwrap(),
        b"new-content"
    );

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

    let result =
        execute_add_plan(&plan, &decisions, None, Some(&cancel), Some(&mut callback)).unwrap();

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
    assert!(
        err.to_string()
            .contains("Non-conflicting item cannot be replaced")
    );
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

    let messages: Vec<&str> = add_entries
        .iter()
        .map(|entry| entry.message.as_str())
        .collect();
    assert!(messages.contains(&"Add plan started"));
    assert!(messages.contains(&"Add plan ready"));
    assert!(messages.contains(&"Add item copied"));
    assert!(messages.contains(&"Add operation finished"));

    // The operation-start log includes a decisions summary.
    let started = add_entries
        .iter()
        .find(|entry| entry.message == "Add operation started")
        .unwrap();
    assert!(
        started
            .details
            .as_deref()
            .unwrap_or("")
            .contains("decisions=")
    );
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
    let result =
        execute_add_plan(&plan, &decisions, None, Some(&cancel), Some(&mut callback)).unwrap();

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
    assert!(
        item.error
            .as_deref()
            .unwrap()
            .contains("Reference cycle detected")
    );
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
    execute_add_plan(
        &plan,
        &decisions,
        Some(&logger),
        Some(&cancel),
        Some(&mut callback),
    )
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

    let plan = plan_add_roms(&fx.root, &[missing.clone()], &HashMap::new(), Some(&logger)).unwrap();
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

// ---------------------------------------------------------------------------
// 15. LaunchBox SQL clues and integrated metadata
// ---------------------------------------------------------------------------

struct AddTestTransport {
    routes: Mutex<Vec<(String, HttpResponse)>>,
    requests: Mutex<Vec<String>>,
}

impl AddTestTransport {
    fn new() -> Self {
        Self {
            routes: Mutex::new(Vec::new()),
            requests: Mutex::new(Vec::new()),
        }
    }

    fn with_image(self, file_name: &str) -> Self {
        self.routes.lock().unwrap().push((
            file_name.to_string(),
            HttpResponse {
                status: 200,
                body: format!("bytes-of-{file_name}").into_bytes(),
                retry_after_secs: None,
                etag: None,
                last_modified: None,
                content_type: Some("image/png".to_string()),
            },
        ));
        self
    }

    fn request_urls(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }
}

impl HttpTransport for AddTestTransport {
    fn get(
        &self,
        url: &str,
        _headers: &[(&str, &str)],
    ) -> std::result::Result<HttpResponse, HttpError> {
        self.requests.lock().unwrap().push(url.to_string());
        let routes = self.routes.lock().unwrap();
        for (pattern, response) in routes.iter() {
            if url.contains(pattern) {
                return Ok(response.clone());
            }
        }
        Err(HttpError {
            message: "no queued response".to_string(),
        })
    }
}

struct AddTestClock {
    now: Mutex<u64>,
}

impl AddTestClock {
    fn new() -> Self {
        Self {
            now: Mutex::new(1_000_000),
        }
    }
}

impl Clock for AddTestClock {
    fn now_epoch_ms(&self) -> u64 {
        *self.now.lock().unwrap()
    }

    fn sleep_ms(&self, ms: u64) {
        *self.now.lock().unwrap() += ms;
    }
}

const ADD_METADATA_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<LaunchBox>
  <Game>
    <Name>Alpha</Name>
    <DatabaseID>9101</DatabaseID>
    <Platform>Nintendo Game Boy Advance</Platform>
    <Overview>Alpha overview.</Overview>
    <ReleaseDate>2001-01-01</ReleaseDate>
    <Developer>Alpha Studio</Developer>
    <Publisher>Alpha Pub</Publisher>
    <Genres>Action</Genres>
    <MaxPlayers>1</MaxPlayers>
  </Game>
  <Game>
    <Name>Shared</Name>
    <DatabaseID>9102</DatabaseID>
    <Platform>Nintendo Entertainment System</Platform>
    <Overview>NES shared overview.</Overview>
    <Developer>NES Studio</Developer>
  </Game>
  <Game>
    <Name>Shared</Name>
    <DatabaseID>9103</DatabaseID>
    <Platform>Super Nintendo Entertainment System</Platform>
    <Overview>SNES shared overview.</Overview>
    <Developer>SNES Studio</Developer>
  </Game>
  <Game>
    <Name>Unique</Name>
    <DatabaseID>9104</DatabaseID>
    <Platform>Super Nintendo Entertainment System</Platform>
    <Overview>Unique overview.</Overview>
    <Developer>Unique Studio</Developer>
  </Game>
  <Game>
    <Name>Broken</Name>
    <DatabaseID>9105</DatabaseID>
    <Platform>Nintendo Game Boy Advance</Platform>
    <Overview>Broken overview.</Overview>
    <Developer>Broken Studio</Developer>
  </Game>
  <GameImage>
    <DatabaseID>9101</DatabaseID>
    <FileName>alpha-add-box.png</FileName>
    <Type>Box - Front</Type>
    <Region>World</Region>
  </GameImage>
  <GameImage>
    <DatabaseID>9101</DatabaseID>
    <FileName>alpha-add-logo.png</FileName>
    <Type>Clear Logo</Type>
  </GameImage>
  <GameImage>
    <DatabaseID>9105</DatabaseID>
    <FileName>broken-add-box.png</FileName>
    <Type>Box - Front</Type>
    <Region>World</Region>
  </GameImage>
</LaunchBox>
"#;

const ADD_FILES_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<LaunchBox>
  <File>
    <Platform>Nintendo Game Boy Advance</Platform>
    <FileName>Alpha</FileName>
    <GameName>Alpha</GameName>
  </File>
  <File>
    <Platform>Nintendo Entertainment System</Platform>
    <FileName>Shared</FileName>
    <GameName>Shared</GameName>
  </File>
  <File>
    <Platform>Super Nintendo Entertainment System</Platform>
    <FileName>Shared</FileName>
    <GameName>Shared</GameName>
  </File>
  <File>
    <Platform>Super Nintendo Entertainment System</Platform>
    <FileName>Unique</FileName>
    <GameName>Unique</GameName>
  </File>
  <File>
    <Platform>Nintendo Game Boy Advance</Platform>
    <FileName>Broken</FileName>
    <GameName>Broken</GameName>
  </File>
</LaunchBox>
"#;

const ADD_PLATFORMS_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<LaunchBox>
  <Platform><Name>Nintendo Game Boy Advance</Name></Platform>
  <Platform><Name>Nintendo Entertainment System</Name></Platform>
  <Platform><Name>Super Nintendo Entertainment System</Name></Platform>
</LaunchBox>
"#;

fn write_add_archive(archive_dir: &Path) {
    let path = archive_dir.join("Metadata.zip");
    let file = fs::File::create(path).unwrap();
    let mut writer = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for (name, content) in [
        ("Metadata.xml", ADD_METADATA_XML),
        ("Files.xml", ADD_FILES_XML),
        ("Platforms.xml", ADD_PLATFORMS_XML),
    ] {
        writer.start_file(name, options).unwrap();
        writer.write_all(content.as_bytes()).unwrap();
    }
    writer.finish().unwrap();
}

fn add_launchbox_client(archive: &TempDir, transport: Arc<AddTestTransport>) -> LaunchBoxClient {
    LaunchBoxClient::new(archive.path(), transport, Arc::new(AddTestClock::new()))
}

fn hidden_temp_entries(dir: &Path) -> Vec<String> {
    if !dir.is_dir() {
        return Vec::new();
    }
    fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| {
            name.starts_with(".r36tools-add-")
                || name.starts_with(".r36tools-metadata-tmp-")
                || name.starts_with(".gamelist.xml.tmp")
        })
        .collect()
}

fn metadata_backups(root: &Path) -> Vec<PathBuf> {
    let dir = root.join(".r36tools/backups");
    if !dir.is_dir() {
        return Vec::new();
    }
    fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .map(|name| name.to_string_lossy().starts_with("metadata-"))
                .unwrap_or(false)
        })
        .collect()
}

#[test]
fn launchbox_sql_clues_classify_and_available_systems() {
    let fx = Fixture::new();
    let archive = TempDir::new().unwrap();
    write_add_archive(archive.path());
    let transport = Arc::new(AddTestTransport::new());
    let client = add_launchbox_client(&archive, transport);

    let unique = fx.source("Unique.sfc", b"unique-sfc-bytes");
    fs::create_dir_all(fx.sources.join("sfc")).unwrap();
    fs::create_dir_all(fx.sources.join("nes")).unwrap();
    let shared_sfc_path = fx.sources.join("sfc/Shared.zip");
    write_zip(&shared_sfc_path, &[("game.sfc", &b"sfc-zip-bytes"[..])]);
    let shared_nes_path = fx.sources.join("nes/Shared.zip");
    write_zip(&shared_nes_path, &[("game.nes", &b"nes-zip-bytes"[..])]);
    let shared_sfc = path_string(&shared_sfc_path);
    let shared_nes = path_string(&shared_nes_path);

    let plan = plan_add_roms_with_context(
        &fx.root,
        &[unique.clone(), shared_sfc.clone(), shared_nes.clone()],
        &HashMap::new(),
        Some(&client),
        None,
    )
    .unwrap();

    let unique_item = plan.items.iter().find(|item| item.id == unique).unwrap();
    assert_eq!(unique_item.system_id.as_deref(), Some("snes"));
    assert!(!unique_item.classification_ambiguous);
    assert_eq!(
        unique_item.classification_reason,
        "LaunchBox filename match: Super Nintendo Entertainment System"
    );

    let sfc_item = plan
        .items
        .iter()
        .find(|item| item.id == shared_sfc)
        .unwrap();
    assert_eq!(sfc_item.system_id.as_deref(), Some("snes"));
    assert_eq!(sfc_item.destination_paths, vec!["snes/Shared.zip"]);
    assert!(sfc_item.classification_ambiguous);
    assert!(
        sfc_item
            .classification_reason
            .contains("Multiple LaunchBox matches")
    );
    assert!(
        sfc_item
            .classification_reason
            .contains("content inspection selected snes")
    );

    let nes_item = plan
        .items
        .iter()
        .find(|item| item.id == shared_nes)
        .unwrap();
    assert_eq!(nes_item.system_id.as_deref(), Some("nes"));
    assert_eq!(nes_item.destination_paths, vec!["nes/Shared.zip"]);
    assert!(nes_item.classification_ambiguous);
    assert!(
        nes_item
            .classification_reason
            .contains("content inspection selected nes")
    );

    let options: HashMap<&str, &str> = plan
        .available_systems
        .iter()
        .map(|option| (option.system_id.as_str(), option.name.as_str()))
        .collect();
    assert_eq!(plan.available_systems.len(), 3);
    assert_eq!(
        options.get("gba").copied(),
        Some("Nintendo Game Boy Advance")
    );
    assert_eq!(
        options.get("nes").copied(),
        Some("Nintendo Entertainment System")
    );
    assert_eq!(
        options.get("snes").copied(),
        Some("Super Nintendo Entertainment System")
    );
    let mut sorted_names: Vec<String> = plan
        .available_systems
        .iter()
        .map(|option| option.name.to_lowercase())
        .collect();
    let expected_names = sorted_names.clone();
    sorted_names.sort();
    assert_eq!(sorted_names, expected_names);

    // A manual override always wins, even for a confidently classified item.
    let overrides = HashMap::from([(unique.clone(), "gba".to_string())]);
    let overridden =
        plan_add_roms_with_context(&fx.root, &[unique.clone()], &overrides, Some(&client), None)
            .unwrap();
    let item = &overridden.items[0];
    assert_eq!(item.system_id.as_deref(), Some("gba"));
    assert_eq!(item.suggested_system_id.as_deref(), Some("snes"));
    assert_eq!(
        item.classification_reason,
        "Target system selected manually"
    );

    // Without LaunchBox, available systems fall back to the full catalog and
    // metadata stays absent.
    let fallback = plan_add_roms(&fx.root, &[unique], &HashMap::new(), None).unwrap();
    assert!(fallback.available_systems.len() >= 189);
    assert!(
        fallback
            .available_systems
            .iter()
            .any(|option| option.system_id == "nes")
    );
    assert!(fallback.items[0].metadata.is_none());
}

#[test]
fn launchbox_sql_clue_prefers_existing_library_alias_and_unions_systems() {
    let fx = Fixture::new();
    write_file(&fx.root, "sfc/Old.sfc", b"old-sfc");
    write_file(&fx.root, "famicom/Old.nes", b"old-nes");
    let archive = TempDir::new().unwrap();
    write_add_archive(archive.path());
    let transport = Arc::new(AddTestTransport::new());
    let client = add_launchbox_client(&archive, transport);

    let src = fx.source("Unique.sfc", b"unique-sfc-bytes");
    let plan =
        plan_add_roms_with_context(&fx.root, &[src], &HashMap::new(), Some(&client), None).unwrap();
    let item = &plan.items[0];
    assert_eq!(item.system_id.as_deref(), Some("sfc"));
    assert!(!item.classification_ambiguous);
    assert_eq!(
        item.classification_reason,
        "LaunchBox filename match: Super Nintendo Entertainment System"
    );

    let options: HashMap<&str, &str> = plan
        .available_systems
        .iter()
        .map(|option| (option.system_id.as_str(), option.name.as_str()))
        .collect();
    assert_eq!(options.get("sfc").copied(), Some("Super Famicom"));
    assert_eq!(
        options.get("snes").copied(),
        Some("Super Nintendo Entertainment System")
    );
    assert_eq!(options.get("famicom").copied(), Some("Famicom"));
    assert_eq!(
        options.get("nes").copied(),
        Some("Nintendo Entertainment System")
    );
    assert_eq!(
        options.get("gba").copied(),
        Some("Nintendo Game Boy Advance")
    );
    assert_eq!(plan.available_systems.len(), 5);
}

#[test]
fn launchbox_plan_previews_metadata_and_keeps_existing_gamelist() {
    let fx = Fixture::new();
    let existing_gamelist = r#"<?xml version="1.0"?>
<gameList>
  <game>
    <path>./Alpha.gba</path>
    <name>Custom Alpha</name>
    <desc>Keep me.</desc>
    <image>./images/custom.png</image>
  </game>
</gameList>
"#;
    write_file(&fx.root, "gba/gamelist.xml", existing_gamelist.as_bytes());
    write_file(&fx.root, "gba/images/custom.png", b"existing-image");
    let archive = TempDir::new().unwrap();
    write_add_archive(archive.path());
    let transport = Arc::new(AddTestTransport::new());
    let client = add_launchbox_client(&archive, transport);

    let src = fx.source("Alpha.gba", b"alpha-gba-bytes");
    let before = snapshot_tree(&fx.root);
    let plan =
        plan_add_roms_with_context(&fx.root, &[src], &HashMap::new(), Some(&client), None).unwrap();
    assert_eq!(
        snapshot_tree(&fx.root),
        before,
        "planning must be read-only"
    );

    let item = &plan.items[0];
    let metadata = item.metadata.as_ref().expect("metadata preview");
    assert_eq!(metadata.game_name, "Alpha");
    assert_eq!(metadata.database_id, "9101");
    assert_eq!(metadata.platform, "Nintendo Game Boy Advance");
    assert_eq!(metadata.confidence, MatchConfidence::High);
    assert!(!metadata.doubtful);

    let by_field: HashMap<&str, &r36_core::metadata::FieldPreview> = metadata
        .fields
        .iter()
        .map(|field| (field.field.as_str(), field))
        .collect();
    assert_eq!(by_field["name"].action, PreviewAction::KeepExisting);
    assert_eq!(by_field["name"].current.as_deref(), Some("Custom Alpha"));
    assert_eq!(by_field["desc"].action, PreviewAction::KeepExisting);
    assert_eq!(by_field["desc"].current.as_deref(), Some("Keep me."));
    assert_eq!(by_field["developer"].action, PreviewAction::Add);
    assert_eq!(
        by_field["developer"].proposed.as_deref(),
        Some("Alpha Studio")
    );
    assert!(
        metadata
            .media
            .iter()
            .any(|media| media.field == "thumbnail" && media.action == PreviewAction::Add)
    );

    let expected_fields = metadata
        .fields
        .iter()
        .filter(|field| field.action == PreviewAction::Add)
        .count();
    let expected_media = metadata
        .media
        .iter()
        .filter(|media| media.action == PreviewAction::Add)
        .count();
    assert_eq!(plan.summary.metadata_items, 1);
    assert_eq!(plan.summary.metadata_fields, expected_fields);
    assert_eq!(plan.summary.metadata_media, expected_media);
    assert!(plan.summary.metadata_fields > 0);
    assert!(plan.summary.metadata_media > 0);
}

#[test]
fn launchbox_execute_applies_metadata_and_preserves_existing_gamelist() {
    let fx = Fixture::new();
    let existing_gamelist = r#"<?xml version="1.0"?>
<gameList>
  <game>
    <path>./Other.gba</path>
    <name>Other</name>
  </game>
</gameList>
"#;
    write_file(&fx.root, "gba/gamelist.xml", existing_gamelist.as_bytes());
    let archive = TempDir::new().unwrap();
    write_add_archive(archive.path());
    let transport = Arc::new(
        AddTestTransport::new()
            .with_image("alpha-add-box.png")
            .with_image("alpha-add-logo.png"),
    );
    let client = add_launchbox_client(&archive, transport.clone());

    let src = fx.source("Alpha.gba", b"alpha-gba-bytes");
    let plan = plan_add_roms_with_context(
        &fx.root,
        &[src.clone()],
        &HashMap::new(),
        Some(&client),
        None,
    )
    .unwrap();
    let metadata = plan.items[0].metadata.as_ref().unwrap();
    let expected_media = metadata
        .media
        .iter()
        .filter(|media| media.action == PreviewAction::Add)
        .count();
    assert_eq!(expected_media, 2);
    let expected_fields = metadata
        .fields
        .iter()
        .filter(|field| field.action == PreviewAction::Add)
        .count();

    let decisions = vec![AddItemDecision {
        item_id: src,
        action: AddItemAction::Add,
    }];
    let mut phases: Vec<(String, String, usize, usize, u64, u64)> = Vec::new();
    let mut callback = |progress: &AddProgress| {
        phases.push((
            progress.phase.clone(),
            progress.message.clone(),
            progress.item_index,
            progress.item_total,
            progress.bytes_done,
            progress.bytes_total,
        ));
    };
    let result = execute_add_plan_with_metadata(
        &plan,
        &decisions,
        Some(&client),
        None,
        None,
        Some(&mut callback),
    )
    .unwrap();

    assert_eq!(result.status, AddOperationStatus::Completed);
    assert_eq!(result.items_added, 1);
    assert_eq!(result.files_copied, 1);
    assert_eq!(result.error, None);
    assert_eq!(result.metadata_applied, 1);
    assert_eq!(result.metadata_fields_added, expected_fields);
    assert_eq!(result.metadata_media_downloaded, expected_media);
    assert_eq!(
        fs::read(fx.root.join("gba/Alpha.gba")).unwrap(),
        b"alpha-gba-bytes"
    );

    let metadata_progress = phases
        .iter()
        .find(|(phase, _, _, _, _, _)| phase == "metadata")
        .expect("metadata progress event");
    assert_eq!(metadata_progress.1, "Applying metadata for 1 ROMs");
    assert_eq!(metadata_progress.2, 1);
    assert_eq!(metadata_progress.3, 1);
    assert_eq!(metadata_progress.4, metadata_progress.5);
    assert_eq!(phases.last().unwrap().0, "done");

    let gamelist = GameList::load(&fx.root.join("gba/gamelist.xml")).unwrap();
    let fields = gamelist.get_game_fields("./Alpha.gba").unwrap();
    assert_eq!(fields.name.as_deref(), Some("Alpha"));
    assert_eq!(fields.desc.as_deref(), Some("Alpha overview."));
    assert_eq!(fields.developer.as_deref(), Some("Alpha Studio"));
    assert_eq!(fields.image.as_deref(), Some("./images/Alpha-image.png"));
    assert_eq!(
        fields.thumbnail.as_deref(),
        Some("./images/Alpha-thumb.png")
    );
    let other = gamelist.get_game_fields("./Other.gba").unwrap();
    assert_eq!(other.name.as_deref(), Some("Other"));
    assert_eq!(
        fs::read(fx.root.join("gba/images/Alpha-image.png")).unwrap(),
        b"bytes-of-alpha-add-box.png"
    );
    assert_eq!(
        fs::read(fx.root.join("gba/images/Alpha-thumb.png")).unwrap(),
        b"bytes-of-alpha-add-logo.png"
    );

    let backups = metadata_backups(&fx.root);
    assert_eq!(backups.len(), 1);
    let backup_gamelist = fs::read_to_string(backups[0].join("gamelist.xml")).unwrap();
    assert!(backup_gamelist.contains("<name>Other</name>"));
    assert!(hidden_temp_entries(&fx.root.join("gba")).is_empty());
    assert!(
        transport
            .request_urls()
            .iter()
            .any(|url| url.ends_with("alpha-add-box.png"))
    );
}

#[test]
fn launchbox_execute_metadata_failure_keeps_roms_and_rolls_back_metadata() {
    let fx = Fixture::new();
    let existing_gamelist = r#"<?xml version="1.0"?>
<gameList>
  <game>
    <path>./Other.gba</path>
    <name>Other</name>
  </game>
</gameList>
"#;
    write_file(&fx.root, "gba/gamelist.xml", existing_gamelist.as_bytes());
    let archive = TempDir::new().unwrap();
    write_add_archive(archive.path());
    let transport = Arc::new(AddTestTransport::new());
    let client = add_launchbox_client(&archive, transport);

    let src = fx.source("Broken.gba", b"broken-gba-bytes");
    let plan = plan_add_roms_with_context(
        &fx.root,
        &[src.clone()],
        &HashMap::new(),
        Some(&client),
        None,
    )
    .unwrap();
    assert!(plan.items[0].metadata.is_some());

    let decisions = vec![AddItemDecision {
        item_id: src,
        action: AddItemAction::Add,
    }];
    let result =
        execute_add_plan_with_metadata(&plan, &decisions, Some(&client), None, None, None).unwrap();

    assert_eq!(result.status, AddOperationStatus::Failed);
    assert_eq!(result.items_added, 1);
    assert_eq!(result.files_copied, 1);
    assert_eq!(result.metadata_applied, 0);
    assert_eq!(result.metadata_fields_added, 0);
    assert_eq!(result.metadata_media_downloaded, 0);
    let error = result.error.as_deref().expect("metadata error");
    assert!(
        error.contains("metadata could not be applied"),
        "unexpected error: {error}"
    );
    assert_eq!(
        fs::read(fx.root.join("gba/Broken.gba")).unwrap(),
        b"broken-gba-bytes"
    );
    assert_eq!(
        fs::read_to_string(fx.root.join("gba/gamelist.xml")).unwrap(),
        existing_gamelist
    );
    assert!(!fx.root.join("gba/images").exists());
    assert!(hidden_temp_entries(&fx.root.join("gba")).is_empty());
    assert!(metadata_backups(&fx.root).is_empty());
}

#[test]
fn launchbox_execute_rename_uses_final_path_for_metadata() {
    let fx = Fixture::new();
    write_file(&fx.root, "gba/Alpha.gba", b"existing-alpha");
    write_file(
        &fx.root,
        "gba/gamelist.xml",
        br#"<?xml version="1.0"?>
<gameList>
  <game>
    <path>./Alpha.gba</path>
    <name>Existing Alpha</name>
  </game>
</gameList>
"#,
    );
    let archive = TempDir::new().unwrap();
    write_add_archive(archive.path());
    let transport = Arc::new(
        AddTestTransport::new()
            .with_image("alpha-add-box.png")
            .with_image("alpha-add-logo.png"),
    );
    let client = add_launchbox_client(&archive, transport);

    let src = fx.source("Alpha.gba", b"new-alpha-bytes");
    let plan = plan_add_roms_with_context(
        &fx.root,
        &[src.clone()],
        &HashMap::new(),
        Some(&client),
        None,
    )
    .unwrap();
    let item = &plan.items[0];
    assert_eq!(item.system_id.as_deref(), Some("gba"));
    assert!(item.conflict.is_some());
    assert!(
        item.metadata.is_some(),
        "conflict items keep the metadata preview"
    );

    let decisions = vec![AddItemDecision {
        item_id: src,
        action: AddItemAction::Rename,
    }];
    let result =
        execute_add_plan_with_metadata(&plan, &decisions, Some(&client), None, None, None).unwrap();

    assert_eq!(result.status, AddOperationStatus::Completed);
    assert_eq!(result.items_renamed, 1);
    assert_eq!(result.metadata_applied, 1);
    assert_eq!(result.metadata_media_downloaded, 2);
    assert_eq!(
        fs::read(fx.root.join("gba/Alpha.gba")).unwrap(),
        b"existing-alpha"
    );
    assert_eq!(
        fs::read(fx.root.join("gba/Alpha (1).gba")).unwrap(),
        b"new-alpha-bytes"
    );

    let gamelist = GameList::load(&fx.root.join("gba/gamelist.xml")).unwrap();
    let existing = gamelist.get_game_fields("./Alpha.gba").unwrap();
    assert_eq!(existing.name.as_deref(), Some("Existing Alpha"));
    let renamed = gamelist.get_game_fields("./Alpha (1).gba").unwrap();
    assert_eq!(renamed.name.as_deref(), Some("Alpha"));
    assert_eq!(renamed.desc.as_deref(), Some("Alpha overview."));
    assert_eq!(renamed.image.as_deref(), Some("./images/Alpha-1-image.png"));
    assert_eq!(
        renamed.thumbnail.as_deref(),
        Some("./images/Alpha-1-thumb.png")
    );
    assert_eq!(
        fs::read(fx.root.join("gba/images/Alpha-1-image.png")).unwrap(),
        b"bytes-of-alpha-add-box.png"
    );
    assert_eq!(
        fs::read(fx.root.join("gba/images/Alpha-1-thumb.png")).unwrap(),
        b"bytes-of-alpha-add-logo.png"
    );
    assert!(hidden_temp_entries(&fx.root.join("gba")).is_empty());
}

#[test]
fn zip_and_m3u_classification_use_existing_systems_and_actual_extension() {
    let entries = vec!["game.sfc".to_string()];
    let (sys, _, reason, ambiguous) = classify_system("game.zip", Some("zip"), Some(&entries), &[]);
    assert_eq!(sys.as_deref(), Some("snes"));
    assert_eq!(reason, "Zip contains a .sfc file");
    assert!(ambiguous);

    let (sys, _, reason, _) = classify_system(
        "game.zip",
        Some("zip"),
        Some(&entries),
        &["sfc".to_string()],
    );
    assert_eq!(sys.as_deref(), Some("sfc"));
    assert_eq!(reason, "Zip contains a .sfc file");

    let m3u_entries = vec!["game.cue".to_string()];
    let (sys, _, reason, ambiguous) =
        classify_system("pack.m3u", Some("m3u"), Some(&m3u_entries), &[]);
    assert_eq!(sys.as_deref(), Some("psx"));
    assert_eq!(reason, "Playlist contains a .cue file");
    assert!(!ambiguous);
}

#[test]
fn launchbox_execute_creates_gamelist_when_missing() {
    let fx = Fixture::new();
    let archive = TempDir::new().unwrap();
    write_add_archive(archive.path());
    let transport = Arc::new(
        AddTestTransport::new()
            .with_image("alpha-add-box.png")
            .with_image("alpha-add-logo.png"),
    );
    let client = add_launchbox_client(&archive, transport);

    let src = fx.source("Alpha.gba", b"fresh-alpha-bytes");
    let plan = plan_add_roms_with_context(
        &fx.root,
        &[src.clone()],
        &HashMap::new(),
        Some(&client),
        None,
    )
    .unwrap();
    assert!(!fx.root.join("gba").exists());

    let decisions = vec![AddItemDecision {
        item_id: src,
        action: AddItemAction::Add,
    }];
    let result =
        execute_add_plan_with_metadata(&plan, &decisions, Some(&client), None, None, None).unwrap();

    assert_eq!(result.status, AddOperationStatus::Completed);
    assert_eq!(result.metadata_applied, 1);
    assert_eq!(result.metadata_media_downloaded, 2);
    let gamelist = GameList::load(&fx.root.join("gba/gamelist.xml")).unwrap();
    assert!(gamelist.exists());
    assert_eq!(
        gamelist
            .get_game_fields("./Alpha.gba")
            .unwrap()
            .name
            .as_deref(),
        Some("Alpha")
    );
    assert!(metadata_backups(&fx.root).is_empty());
    assert!(hidden_temp_entries(&fx.root.join("gba")).is_empty());
}
