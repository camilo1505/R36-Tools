use std::fs;
use std::path::Path;

use r36_core::error::CoreError;
use r36_core::library::scan_library;
use r36_core::model::RomFormat;
use tempfile::TempDir;

fn write_file(root: &Path, relative: &str, contents: &[u8]) {
    let path = root.join(relative);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, contents).unwrap();
}

fn rel_string(path: &Path) -> String {
    path.to_string_lossy().to_string()
}

#[test]
fn scans_fixture_library_deterministically() {
    let temp = TempDir::new().unwrap();
    let root = temp.path();

    let alpha = b"alpha-gba-rom";
    let beta = b"beta-zip-rom-bytes";
    let genesis = b"genesis-rom";
    let track1 = b"track-one-bytes";
    let track2 = b"track-two-bytes-longer";
    let disc = b"disc-chd-bytes";
    let game_cue = b"FILE \"game (Track 1).bin\" BINARY\n  TRACK 01 MODE2/2352\n    INDEX 01 00:00:00\nFILE \"game (Track 2).bin\" BINARY\n  TRACK 02 AUDIO\n    INDEX 01 00:00:00\n";
    let broken_cue = b"FILE \"missing.bin\" BINARY\n  TRACK 01 MODE2/2352\n";
    let pack_m3u = b"# multi-disc pack\ngame.cue\ndisc.chd\n";

    write_file(root, "gba/alpha.gba", alpha);
    write_file(root, "gba/beta.zip", beta);
    write_file(root, "gba/notes.txt", b"not a rom");
    write_file(root, "gba/downloaded_images/cover.png", b"png");
    write_file(root, "psx/game.cue", game_cue);
    write_file(root, "psx/game (Track 1).bin", track1);
    write_file(root, "psx/game (Track 2).bin", track2);
    write_file(root, "psx/broken.cue", broken_cue);
    write_file(root, "psx/disc.chd", disc);
    write_file(root, "psx/pack.m3u", pack_m3u);
    write_file(root, "megadrive/genesis.bin", genesis);
    write_file(root, "bios/scph5501.bin", b"bios-rom");
    write_file(root, ".hidden/rom.gba", b"hidden-rom");

    let inventory = scan_library(root).unwrap();

    assert_eq!(inventory.root, rel_string(root));
    assert_eq!(
        inventory.name,
        root.file_name().unwrap().to_string_lossy().to_string()
    );
    assert!(!inventory.scanned_at.is_empty());
    chrono::DateTime::parse_from_rfc3339(&inventory.scanned_at).unwrap();

    let system_ids: Vec<&str> = inventory
        .systems
        .iter()
        .map(|system| system.system_id.as_str())
        .collect();
    assert_eq!(system_ids, vec!["gba", "megadrive", "psx"]);

    let names: Vec<&str> = inventory
        .systems
        .iter()
        .map(|system| system.name.as_str())
        .collect();
    assert_eq!(names, vec!["Game Boy Advance", "Mega Drive", "PlayStation"]);

    let gba = &inventory.systems[0];
    assert_eq!(gba.rom_count, 2);
    assert_eq!(gba.warning_count, 0);
    assert_eq!(
        gba.roms
            .iter()
            .map(|rom| rom.title.as_str())
            .collect::<Vec<_>>(),
        vec!["alpha", "beta"]
    );
    assert_eq!(gba.roms[0].primary_path, "gba/alpha.gba");
    assert_eq!(gba.roms[0].format, RomFormat::SingleFile);
    assert_eq!(gba.roms[0].size_bytes, alpha.len() as u64);
    assert_eq!(gba.roms[1].primary_path, "gba/beta.zip");
    assert_eq!(gba.roms[1].format, RomFormat::SingleFile);
    assert_eq!(gba.roms[1].size_bytes, beta.len() as u64);

    let megadrive = &inventory.systems[1];
    assert_eq!(megadrive.rom_count, 1);
    assert_eq!(megadrive.warning_count, 0);
    assert_eq!(megadrive.roms[0].primary_path, "megadrive/genesis.bin");
    assert_eq!(megadrive.roms[0].title, "genesis");
    assert_eq!(megadrive.roms[0].format, RomFormat::SingleFile);
    assert_eq!(megadrive.roms[0].size_bytes, genesis.len() as u64);

    let psx = &inventory.systems[2];
    assert_eq!(psx.rom_count, 2);
    assert_eq!(psx.warning_count, 1);
    assert_eq!(
        psx.roms
            .iter()
            .map(|rom| rom.title.as_str())
            .collect::<Vec<_>>(),
        vec!["broken", "pack"]
    );

    let broken = psx
        .roms
        .iter()
        .find(|rom| rom.primary_path == "psx/broken.cue")
        .unwrap();
    assert_eq!(broken.format, RomFormat::CueBin);
    assert!(broken.incomplete);
    assert_eq!(broken.missing_files, vec!["psx/missing.bin"]);
    assert_eq!(
        broken
            .files
            .iter()
            .map(|f| f.path.as_str())
            .collect::<Vec<_>>(),
        vec!["psx/broken.cue"]
    );
    assert_eq!(broken.size_bytes, broken_cue.len() as u64);

    let pack = psx
        .roms
        .iter()
        .find(|rom| rom.primary_path == "psx/pack.m3u")
        .unwrap();
    assert_eq!(pack.format, RomFormat::M3u);
    assert!(!pack.incomplete);
    assert!(pack.missing_files.is_empty());
    assert_eq!(
        pack.files
            .iter()
            .map(|f| f.path.as_str())
            .collect::<Vec<_>>(),
        vec![
            "psx/pack.m3u",
            "psx/game.cue",
            "psx/game (Track 1).bin",
            "psx/game (Track 2).bin",
            "psx/disc.chd",
        ]
    );
    let expected_pack_size = pack_m3u.len() as u64
        + game_cue.len() as u64
        + track1.len() as u64
        + track2.len() as u64
        + disc.len() as u64;
    assert_eq!(pack.size_bytes, expected_pack_size);

    assert!(
        psx.roms
            .iter()
            .all(|rom| rom.primary_path != "psx/game.cue")
    );
    assert!(psx.roms.iter().all(
        |rom| !rom.files.iter().any(|f| f.path.ends_with("disc.chd"))
            || rom.primary_path == "psx/pack.m3u"
    ));

    for system in &inventory.systems {
        for rom in &system.roms {
            assert_eq!(rom.id, rom.primary_path);
            assert_eq!(rom.system_id, system.system_id);
            assert_eq!(rom.files[0].path, rom.primary_path);
            let mut unique: Vec<&str> = rom.files.iter().map(|f| f.path.as_str()).collect();
            unique.sort_unstable();
            unique.dedup();
            assert_eq!(unique.len(), rom.files.len());
            assert_eq!(
                rom.size_bytes,
                rom.files.iter().map(|f| f.size_bytes).sum::<u64>()
            );
        }
    }

    assert!(
        !inventory
            .systems
            .iter()
            .any(|s| s.system_id == "bios" || s.system_id == ".hidden")
    );
    assert!(
        !inventory
            .systems
            .iter()
            .flat_map(|s| s.roms.iter())
            .flat_map(|r| r.files.iter())
            .any(|f| f.path.contains("notes.txt")
                || f.path.contains("cover.png")
                || f.path.contains("bios")
                || f.path.contains(".hidden"))
    );

    assert_eq!(inventory.total_roms, 5);
    let expected_total = alpha.len() as u64
        + beta.len() as u64
        + genesis.len() as u64
        + broken_cue.len() as u64
        + expected_pack_size;
    assert_eq!(inventory.total_size_bytes, expected_total);
    assert_eq!(
        inventory.warnings,
        vec!["Incomplete ROM: psx/broken.cue (missing: psx/missing.bin)"]
    );
}

#[test]
fn m3u_propagates_incomplete_and_deduplicates_missing_paths() {
    let temp = TempDir::new().unwrap();
    let root = temp.path();

    let broken_cue = b"FILE \"missing.bin\" BINARY\nFILE \"missing.bin\" BINARY\n";
    let pack_m3u = b"broken.cue\n# comment\n\nbroken.cue\n";

    write_file(root, "psx/broken.cue", broken_cue);
    write_file(root, "psx/pack.m3u", pack_m3u);

    let inventory = scan_library(root).unwrap();

    assert_eq!(inventory.systems.len(), 1);
    let psx = &inventory.systems[0];
    assert_eq!(psx.system_id, "psx");
    assert_eq!(psx.name, "PlayStation");
    assert_eq!(psx.rom_count, 1);
    assert_eq!(psx.warning_count, 1);

    assert_eq!(psx.roms.len(), 1);
    let pack = &psx.roms[0];
    assert_eq!(pack.primary_path, "psx/pack.m3u");
    assert_eq!(pack.id, "psx/pack.m3u");
    assert_eq!(pack.format, RomFormat::M3u);
    assert!(pack.incomplete);
    assert_eq!(pack.missing_files, vec!["psx/missing.bin"]);
    assert_eq!(
        pack.files
            .iter()
            .map(|f| f.path.as_str())
            .collect::<Vec<_>>(),
        vec!["psx/pack.m3u", "psx/broken.cue"]
    );
    assert_eq!(
        pack.size_bytes,
        pack_m3u.len() as u64 + broken_cue.len() as u64
    );

    assert_eq!(inventory.total_roms, 1);
    assert_eq!(inventory.total_size_bytes, pack.size_bytes);
    assert_eq!(
        inventory.warnings,
        vec!["Incomplete ROM: psx/pack.m3u (missing: psx/missing.bin)"]
    );
}

#[test]
fn invalid_root_returns_invalid_root_error() {
    let temp = TempDir::new().unwrap();
    let missing_root = temp.path().join("does-not-exist");
    let err = scan_library(&missing_root).unwrap_err();
    assert!(matches!(err, CoreError::InvalidRoot(_)));
    assert_eq!(
        err.to_string(),
        format!(
            "library folder not found or not a directory: {}",
            missing_root.display()
        )
    );

    let file_root = temp.path().join("not-a-directory.txt");
    fs::write(&file_root, b"hello").unwrap();
    let err = scan_library(&file_root).unwrap_err();
    assert!(matches!(err, CoreError::InvalidRoot(_)));
    assert_eq!(
        err.to_string(),
        format!(
            "library folder not found or not a directory: {}",
            file_root.display()
        )
    );
}

#[test]
fn gdi_groups_tracks_and_supports_backslash_and_quoted_paths() {
    let temp = TempDir::new().unwrap();
    let root = temp.path();

    let gdi = b"1 0 4 2352 header.bin 0\n1 0 4 2352 \"sub\\track one.bin\" 0\n2 100 4 2352 track2.bin 0\n";
    write_file(root, "psx/game.gdi", gdi);
    write_file(root, "psx/sub/track one.bin", b"one");
    write_file(root, "psx/track2.bin", b"two-two");

    let inventory = scan_library(root).unwrap();
    let psx = &inventory.systems[0];
    assert_eq!(psx.rom_count, 1);
    let rom = &psx.roms[0];
    assert_eq!(rom.primary_path, "psx/game.gdi");
    assert_eq!(rom.format, RomFormat::Gdi);
    assert!(!rom.incomplete);
    assert_eq!(
        rom.files
            .iter()
            .map(|f| f.path.as_str())
            .collect::<Vec<_>>(),
        vec!["psx/game.gdi", "psx/sub/track one.bin", "psx/track2.bin"]
    );
    assert_eq!(rom.size_bytes, gdi.len() as u64 + 3 + 7);
}

#[test]
fn m3u_cycle_is_detected_and_escaping_references_are_missing() {
    let temp = TempDir::new().unwrap();
    let root = temp.path();

    write_file(root, "psx/a.m3u", b"b.m3u\n");
    write_file(root, "psx/b.m3u", b"a.m3u\n");
    write_file(root, "psx/evil.cue", b"FILE \"../../outside.bin\" BINARY\n");

    let inventory = scan_library(root).unwrap();
    let psx = &inventory.systems[0];
    let ids: Vec<&str> = psx
        .roms
        .iter()
        .map(|rom| rom.primary_path.as_str())
        .collect();
    assert_eq!(ids, vec!["psx/a.m3u", "psx/evil.cue"]);

    let cycle = psx
        .roms
        .iter()
        .find(|rom| rom.primary_path == "psx/a.m3u")
        .unwrap();
    assert!(cycle.incomplete);
    assert_eq!(
        cycle
            .files
            .iter()
            .map(|f| f.path.as_str())
            .collect::<Vec<_>>(),
        vec!["psx/a.m3u", "psx/b.m3u"]
    );

    let escape = psx
        .roms
        .iter()
        .find(|rom| rom.primary_path == "psx/evil.cue")
        .unwrap();
    assert!(escape.incomplete);
    assert_eq!(escape.missing_files.len(), 1);
    assert!(escape.missing_files[0].contains("../../outside.bin"));
    assert_eq!(psx.warning_count, 2);
    assert_eq!(inventory.warnings.len(), 2);
}

#[test]
fn rom_format_serializes_as_snake_case() {
    let cases = [
        (RomFormat::SingleFile, "\"single_file\""),
        (RomFormat::CueBin, "\"cue_bin\""),
        (RomFormat::Gdi, "\"gdi\""),
        (RomFormat::M3u, "\"m3u\""),
        (RomFormat::Chd, "\"chd\""),
        (RomFormat::Iso, "\"iso\""),
        (RomFormat::Cso, "\"cso\""),
        (RomFormat::Pbp, "\"pbp\""),
    ];
    for (format, expected) in cases {
        assert_eq!(serde_json::to_string(&format).unwrap(), expected);
        assert_eq!(serde_json::from_str::<RomFormat>(expected).unwrap(), format);
    }
}
