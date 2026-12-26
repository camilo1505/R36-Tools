# R36Tools — Plan 1: foundation, helper, detection and scanning — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Turn the Tauri 2 scaffold into a Rust workspace with a core, an IPC contract and a privileged helper that detects the SD card, identifies the OS and displays the ROM, BIOS and emulator inventory in a functional interface.

**Architecture:** Workspace with `r36-core` (domain and read-only scanning), `r36-ipc` (JSON-lines protocol and helper client), `src-helper` (`r36tools-helper` binary, elevated via `pkexec`) and `src-tauri` (thin commands + TypeScript UI). Filesystem access goes through the `SdFs` trait: `LocalFs` in tests and `HelperFs` in the real application.

**Tech Stack:** Rust 1.101 / edition 2024, Tauri 2, TypeScript + Vite, `serde`, `thiserror`, `toml`, `roxmltree`, `sha1`, `md-5`, `crc32fast`, `base64`, `tempfile`.

**Spec:** `.docs/specs/2026-12-25-r36tools-design.md`

## Scope of this plan

Implements the technical foundation and requirements **FR-01 to FR-06** of phase 1:
SD selection, OS profile detection, ROM inventory (including multi-file formats), BIOS
status, configured emulators and scan progress/cancellation.

Requirements **FR-07 to FR-18** (library operations, trash, DAT, `.m3u`/CHD, ScreenScraper,
history and full views) and all of **phase 2** (FR-20 to FR-26) will be planned in
subsequent plans built on this foundation.

## Global Constraints

- Host platform: desktop Linux only.
- Target OSes: ArkOS, EmuELEC, muOS, Batocera and Knulli; R36-family consoles with RK3326.
- The UI never runs as root and never invokes a shell; the helper only accepts typed
  operations and is launched with `pkexec`.
- OS profiles are declarative data; adding a profile does not require touching logic.
- User interface in English.
- This entire plan phase is read-only on the SD card: the helper mounts in `ro` mode.
- Scans do not write files to the SD card.
- `SdFs` virtual path format: `<volume_id>/<relative_path>`, `/` separator, no `..`, no
  absolute paths.

## File map

- `Cargo.toml` — root workspace.
- `crates/r36-core/Cargo.toml`, `src/lib.rs`, `error.rs`, `model.rs`, `fs.rs`, `profile.rs`,
  `library.rs`, `scanner.rs` — domain, abstractions and scanning.
- `crates/r36-core/profiles/{arkos,emuelec,muos,batocera,knulli}.toml` — five profiles.
- `crates/r36-ipc/Cargo.toml`, `src/lib.rs`, `src/client.rs` — protocol and client + `HelperFs`.
- `src-helper/Cargo.toml`, `src/main.rs`, `src/system.rs`, `src/session.rs` — helper.
- `src-tauri/Cargo.toml`, `src/lib.rs`, `src/commands.rs` — Tauri integration.
- `index.html`, `src/main.ts`, `src/styles.css` — detection and scanning UI.
- `README.md` — update structure and commands.

## Task 1: Rust workspace, errors and base models

**Files:**
- Create: `Cargo.toml`
- Create: `crates/r36-core/Cargo.toml`
- Create: `crates/r36-core/src/lib.rs`
- Create: `crates/r36-core/src/error.rs`
- Create: `crates/r36-core/src/model.rs`
- Test: `crates/r36-core/tests/model_roundtrip.rs`

**Interfaces:**
- Consumes: nothing (first task).
- Produces: `r36_core::{CoreError, Result}`, `CoreError` variants `InvalidPath`, `NotFound`, `Io`, `UnknownProfile`, `InvalidData`, `Cancelled`, `Unsupported`; `model::{FileHashes: {crc32,md5,sha1}, FsEntry, EntryKind, VolumeInfo, PartitionInfo, DeviceInfo}` all `Clone + Debug + PartialEq + Serialize + Deserialize`.

- [ ] **Step 1: Write the failing test**

`crates/r36-core/tests/model_roundtrip.rs`:

```rust
use r36_core::model::{EntryKind, FileHashes, FsEntry};

#[test]
fn fs_entry_and_hashes_roundtrip_json() {
    let hashes = FileHashes {
        crc32: "3610a686".into(),
        md5: "5d41402abc4b2a76b9719d911017c592".into(),
        sha1: "aaf4c61ddcc5e8a2dabede0f3b482cd9aea9434d".into(),
    };
    let json = serde_json::to_string(&hashes).unwrap();
    assert_eq!(serde_json::from_str::<FileHashes>(&json).unwrap(), hashes);

    let entry = FsEntry {
        path: "p0/roms/gba/foo.gba".into(),
        name: "foo.gba".into(),
        kind: EntryKind::File,
        size: 42,
    };
    let json = serde_json::to_string(&entry).unwrap();
    assert_eq!(serde_json::from_str::<FsEntry>(&json).unwrap(), entry);
}
```

- [ ] **Step 2: Run the test and verify it fails**

Run: `cargo test -p r36-core --test model_roundtrip`
Expected: FAIL because the workspace and the `r36-core` crate do not exist yet.

- [ ] **Step 3: Create the workspace and base crate**

`Cargo.toml` (root):

```toml
[workspace]
members = ["crates/r36-core", "src-tauri"]
resolver = "3"

[workspace.package]
version = "0.1.0"
edition = "2024"
```

Remove the lockfile inherited from the scaffold so the workspace uses the root one:
`rm -f src-tauri/Cargo.lock`. The `crates/r36-ipc` and `src-helper` members will be added
to `members` in the tasks that create them (5A and 5B).

`crates/r36-core/Cargo.toml`:

```toml
[package]
name = "r36-core"
version.workspace = true
edition.workspace = true

[dependencies]
serde = { version = "1", features = ["derive"] }
serde_json = "1"
thiserror = "2"
toml = "0.8"
roxmltree = "0.20"
sha1 = "0.10"
md-5 = "0.10"
crc32fast = "1"

[dev-dependencies]
tempfile = "3"
```

`crates/r36-core/src/error.rs`:

```rust
#[derive(Debug, thiserror::Error)]
pub enum CoreError {
    #[error("invalid path: {0}")]
    InvalidPath(String),
    #[error("file not found: {0}")]
    NotFound(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("unrecognized operating system profile")]
    UnknownProfile,
    #[error("invalid data: {0}")]
    InvalidData(String),
    #[error("operation cancelled")]
    Cancelled,
    #[error("unsupported operation: {0}")]
    Unsupported(String),
}

pub type Result<T> = std::result::Result<T, CoreError>;
```

`crates/r36-core/src/model.rs`:

```rust
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileHashes {
    pub crc32: String,
    pub md5: String,
    pub sha1: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryKind {
    File,
    Dir,
    Symlink,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FsEntry {
    pub path: String,
    pub name: String,
    pub kind: EntryKind,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VolumeInfo {
    pub id: String,
    pub label: Option<String>,
    pub fs_type: Option<String>,
    pub total_bytes: u64,
    pub read_only: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartitionInfo {
    pub path: String,
    pub name: String,
    pub size_bytes: u64,
    pub fs_type: Option<String>,
    pub label: Option<String>,
    pub uuid: Option<String>,
    pub mountpoint: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceInfo {
    pub path: String,
    pub model: String,
    pub size_bytes: u64,
    pub removable: bool,
    pub transport: Option<String>,
    pub partitions: Vec<PartitionInfo>,
}
```

`crates/r36-core/src/lib.rs`:

```rust
pub mod error;
pub mod model;

pub use error::{CoreError, Result};
```

- [ ] **Step 4: Run the test and verify it passes**

Run: `cargo test -p r36-core --test model_roundtrip`
Expected: PASS (1 test).

- [ ] **Step 5: Commit**

```bash
git add Cargo.toml crates/r36-core
git commit -m "feat(core): add workspace base, errors and domain models"
```

## Task 2: `SdFs` abstraction and `LocalFs` with hashes

**Files:**
- Create: `crates/r36-core/src/fs.rs`
- Modify: `crates/r36-core/src/lib.rs`
- Test: `crates/r36-core/tests/local_fs.rs` (or inline tests in `fs.rs`; this plan uses inline tests)

**Interfaces:**
- Consumes: `CoreError`, `FileHashes`, `FsEntry`, `EntryKind`.
- Produces: `fs::{SdFs, LocalFs, VolumeView, validate_relative, volume_path}`.
  `SdFs` is `Send + Sync` with methods `list_dir(&self, path: &str) -> Result<Vec<FsEntry>>`, `stat(&self, path: &str) -> Result<FsEntry>`, `read_file(&self, path: &str) -> Result<Vec<u8>>`, `hash_file(&self, path: &str) -> Result<FileHashes>`.
  `VolumeView { pub volume: VolumeInfo, pub fs: Arc<dyn SdFs> }`.

- [ ] **Step 1: Write the failing test**

In `crates/r36-core/src/fs.rs`, first add the test module:

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn reads_lists_and_hashes_within_root() {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir_all(tmp.path().join("vol0/roms")).unwrap();
        fs::write(tmp.path().join("vol0/roms/a.bin"), b"hello").unwrap();
        let vfs = LocalFs::new(tmp.path());

        let entries = vfs.list_dir("vol0/roms").unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].path, "vol0/roms/a.bin");
        assert_eq!(entries[0].kind, EntryKind::File);

        let hashes = vfs.hash_file("vol0/roms/a.bin").unwrap();
        assert_eq!(hashes.crc32, "3610a686");
        assert_eq!(hashes.md5, "5d41402abc4b2a76b9719d911017c592");
        assert_eq!(hashes.sha1, "aaf4c61ddcc5e8a2dabede0f3b482cd9aea9434d");
    }

    #[test]
    fn rejects_parent_traversal() {
        let tmp = tempfile::tempdir().unwrap();
        let vfs = LocalFs::new(tmp.path());
        assert!(matches!(vfs.stat("../etc/passwd"), Err(CoreError::InvalidPath(_))));
        assert!(matches!(vfs.stat("/etc/passwd"), Err(CoreError::InvalidPath(_))));
        assert!(matches!(vfs.list_dir("a/../../x"), Err(CoreError::InvalidPath(_))));
    }
}
```

- [ ] **Step 2: Run the test and verify it fails**

Run: `cargo test -p r36-core fs::tests`
Expected: FAIL because `fs.rs` and `LocalFs` do not exist.

- [ ] **Step 3: Implement `fs.rs`**

```rust
use crate::error::{CoreError, Result};
use crate::model::{EntryKind, FileHashes, FsEntry, VolumeInfo};
use sha1::{Digest, Sha1};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

pub trait SdFs: Send + Sync {
    fn list_dir(&self, path: &str) -> Result<Vec<FsEntry>>;
    fn stat(&self, path: &str) -> Result<FsEntry>;
    fn read_file(&self, path: &str) -> Result<Vec<u8>>;
    fn hash_file(&self, path: &str) -> Result<FileHashes>;
}

#[derive(Clone)]
pub struct VolumeView {
    pub volume: VolumeInfo,
    pub fs: Arc<dyn SdFs>,
}

pub fn volume_path(volume_id: &str, relative: &str) -> String {
    let relative = relative.trim_matches('/');
    if relative.is_empty() {
        volume_id.to_string()
    } else {
        format!("{volume_id}/{relative}")
    }
}

pub fn validate_relative(path: &str) -> Result<()> {
    if path.starts_with('/') || path.contains('\0') {
        return Err(CoreError::InvalidPath(path.to_string()));
    }
    for component in Path::new(path).components() {
        match component {
            Component::Normal(_) | Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(CoreError::InvalidPath(path.to_string()));
            }
        }
    }
    Ok(())
}

fn join_virtual(path: &str, name: &str) -> String {
    let path = path.trim_matches('/');
    if path.is_empty() {
        name.to_string()
    } else {
        format!("{path}/{name}")
    }
}

fn kind_of(file_type: fs::FileType) -> EntryKind {
    if file_type.is_file() {
        EntryKind::File
    } else if file_type.is_dir() {
        EntryKind::Dir
    } else if file_type.is_symlink() {
        EntryKind::Symlink
    } else {
        EntryKind::Other
    }
}

fn to_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

pub struct LocalFs {
    root: PathBuf,
}

impl LocalFs {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    fn resolve(&self, rel: &str) -> Result<PathBuf> {
        validate_relative(rel)?;
        let joined = self.root.join(rel);
        if !joined.exists() {
            return Err(CoreError::NotFound(joined.display().to_string()));
        }
        let root = fs::canonicalize(&self.root)?;
        let canonical = fs::canonicalize(&joined)?;
        if !canonical.starts_with(&root) {
            return Err(CoreError::InvalidPath(rel.to_string()));
        }
        Ok(canonical)
    }
}

impl SdFs for LocalFs {
    fn list_dir(&self, path: &str) -> Result<Vec<FsEntry>> {
        let resolved = self.resolve(path)?;
        let mut entries = Vec::new();
        for entry in fs::read_dir(resolved)? {
            let entry = entry?;
            let metadata = entry.metadata()?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let kind = kind_of(entry.file_type()?);
            let size = if kind == EntryKind::File { metadata.len() } else { 0 };
            entries.push(FsEntry {
                path: join_virtual(path, &name),
                name,
                kind,
                size,
            });
        }
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(entries)
    }

    fn stat(&self, path: &str) -> Result<FsEntry> {
        let resolved = self.resolve(path)?;
        let metadata = fs::metadata(&resolved)?;
        let name = resolved
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let kind = kind_of(metadata.file_type());
        Ok(FsEntry {
            path: path.trim_matches('/').to_string(),
            name,
            kind,
            size: if metadata.is_file() { metadata.len() } else { 0 },
        })
    }

    fn read_file(&self, path: &str) -> Result<Vec<u8>> {
        Ok(fs::read(self.resolve(path)?)?)
    }

    fn hash_file(&self, path: &str) -> Result<FileHashes> {
        let mut file = File::open(self.resolve(path)?)?;
        let mut crc = crc32fast::Hasher::new();
        let mut md5 = md5::Md5::new();
        let mut sha1 = Sha1::new();
        let mut buffer = [0u8; 64 * 1024];
        loop {
            let read = file.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            crc.update(&buffer[..read]);
            md5.update(&buffer[..read]);
            sha1.update(&buffer[..read]);
        }
        Ok(FileHashes {
            crc32: format!("{:08x}", crc.finalize()),
            md5: to_hex(&md5.finalize()),
            sha1: to_hex(&sha1.finalize()),
        })
    }
}
```

Add to `crates/r36-core/src/lib.rs`:

```rust
pub mod fs;
```

- [ ] **Step 4: Run the tests and verify they pass**

Run: `cargo test -p r36-core`
Expected: PASS (model_roundtrip + 2 `fs` tests).

- [ ] **Step 5: Commit**

```bash
git add crates/r36-core
git commit -m "feat(core): add SdFs abstraction and LocalFs fixture filesystem"
```

## Task 3: Declarative OS profiles and detection

**Files:**
- Create: `crates/r36-core/profiles/{arkos,emuelec,muos,batocera,knulli}.toml`
- Create: `crates/r36-core/src/profile.rs`
- Modify: `crates/r36-core/src/lib.rs`

**Interfaces:**
- Consumes: `SdFs`, `LocalFs`, `VolumeView`, `volume_path`.
- Produces: `profile::{OsProfile, DetectionRules, SystemProfile, Detection, load_builtin_profiles, detect_profile}`.
  `OsProfile { id, name, detection, bios_roots, systems, es_systems_paths }`,
  `SystemProfile { id, name, rom_dirs, extensions, bios }`,
  `DetectionRules { volume_labels, markers, min_score }`,
  `Detection { profile: OsProfile, volume_id: String, score: u32 }`,
  `detect_profile(volumes: &[VolumeView], profiles: &[OsProfile]) -> Option<Detection>`.

- [ ] **Step 1: Write the failing test**

Add to the end of `crates/r36-core/src/profile.rs` (first create the file with only the test to see it fail):

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::{LocalFs, VolumeView};
    use crate::model::VolumeInfo;
    use std::sync::Arc;

    #[test]
    fn builtin_profiles_parse_and_have_unique_ids() {
        let profiles = load_builtin_profiles();
        assert_eq!(profiles.len(), 5);
        let mut ids: Vec<_> = profiles.iter().map(|p| p.id.clone()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 5);
        for profile in &profiles {
            assert!(!profile.systems.is_empty(), "{} has no systems", profile.id);
        }
    }

    #[test]
    fn detects_each_builtin_profile_from_markers_and_label() {
        let profiles = load_builtin_profiles();
        for profile in &profiles {
            let tmp = tempfile::tempdir().unwrap();
            for marker in &profile.detection.markers {
                std::fs::create_dir_all(tmp.path().join("vol0").join(marker)).unwrap();
            }
            let fs = Arc::new(LocalFs::new(tmp.path()));
            let volumes = vec![VolumeView {
                volume: VolumeInfo {
                    id: "vol0".into(),
                    label: profile.detection.volume_labels.first().cloned(),
                    fs_type: Some("vfat".into()),
                    total_bytes: 1024,
                    read_only: true,
                },
                fs,
            }];
            let detected = detect_profile(&volumes, &profiles)
                .unwrap_or_else(|| panic!("did not detect {}", profile.id));
            assert_eq!(detected.profile.id, profile.id);
            assert_eq!(detected.volume_id, "vol0");
        }
    }

    #[test]
    fn returns_none_for_empty_volume() {
        let tmp = tempfile::tempdir().unwrap();
        let fs = Arc::new(LocalFs::new(tmp.path()));
        let volumes = vec![VolumeView {
            volume: VolumeInfo {
                id: "empty".into(),
                label: Some("DATA".into()),
                fs_type: Some("exfat".into()),
                total_bytes: 0,
                read_only: true,
            },
            fs,
        }];
        assert!(detect_profile(&volumes, &load_builtin_profiles()).is_none());
    }
}
```

- [ ] **Step 2: Run the test and verify it fails**

Run: `cargo test -p r36-core profile::tests`
Expected: FAIL because `profile.rs` is not declared in `lib.rs` and types/functions are missing.

- [ ] **Step 3: Create the TOML profiles**

`crates/r36-core/profiles/arkos.toml`:

```toml
id = "arkos"
name = "ArkOS"
bios_roots = ["bios"]
es_systems_paths = ["home/ark/.emulationstation/es_systems.cfg", ".emulationstation/es_systems.cfg"]

[detection]
volume_labels = ["EASYROMS", "ARKOS"]
markers = ["roms", "bios", "home/ark/.emulationstation"]
min_score = 2

[[systems]]
id = "gba"
name = "Game Boy Advance"
rom_dirs = ["roms/gba"]
extensions = ["gba", "zip", "7z"]
bios = []

[[systems]]
id = "psx"
name = "PlayStation"
rom_dirs = ["roms/psx"]
extensions = ["cue", "chd", "pbp", "m3u"]
bios = ["scph5501.bin"]

[[systems]]
id = "snes"
name = "Super Nintendo"
rom_dirs = ["roms/snes"]
extensions = ["sfc", "smc", "zip", "7z"]
bios = []
```

`crates/r36-core/profiles/emuelec.toml`:

```toml
id = "emuelec"
name = "EmuELEC"
bios_roots = ["storage/roms/bios"]
es_systems_paths = ["storage/.config/emulationstation/es_systems.cfg"]

[detection]
volume_labels = ["EMUELEC"]
markers = ["storage/roms", "storage/.config/emulationstation", "storage/.config/emuelec"]
min_score = 2

[[systems]]
id = "gba"
name = "Game Boy Advance"
rom_dirs = ["storage/roms/gba"]
extensions = ["gba", "zip", "7z"]
bios = []

[[systems]]
id = "psx"
name = "PlayStation"
rom_dirs = ["storage/roms/psx"]
extensions = ["cue", "chd", "pbp", "m3u"]
bios = ["scph5501.bin"]

[[systems]]
id = "snes"
name = "Super Nintendo"
rom_dirs = ["storage/roms/snes"]
extensions = ["sfc", "smc", "zip", "7z"]
bios = []
```

`crates/r36-core/profiles/muos.toml`:

```toml
id = "muos"
name = "muOS"
bios_roots = ["BIOS"]
es_systems_paths = ["MUOS/config/es_systems.cfg"]

[detection]
volume_labels = ["MUOS", "ROMS"]
markers = ["MUOS", "ROMS", "BIOS"]
min_score = 2

[[systems]]
id = "gba"
name = "Game Boy Advance"
rom_dirs = ["ROMS/GBA"]
extensions = ["gba", "zip", "7z"]
bios = []

[[systems]]
id = "psx"
name = "PlayStation"
rom_dirs = ["ROMS/PSX"]
extensions = ["cue", "chd", "pbp", "m3u"]
bios = ["scph5501.bin"]

[[systems]]
id = "snes"
name = "Super Nintendo"
rom_dirs = ["ROMS/SNES"]
extensions = ["sfc", "smc", "zip", "7z"]
bios = []
```

`crates/r36-core/profiles/batocera.toml`:

```toml
id = "batocera"
name = "Batocera"
bios_roots = ["bios"]
es_systems_paths = ["system/configs/emulationstation/es_systems.cfg"]

[detection]
volume_labels = ["SHARE", "BATOCERA"]
markers = ["roms", "bios", "system/batocera.conf"]
min_score = 2

[[systems]]
id = "gba"
name = "Game Boy Advance"
rom_dirs = ["roms/gba"]
extensions = ["gba", "zip", "7z"]
bios = []

[[systems]]
id = "psx"
name = "PlayStation"
rom_dirs = ["roms/psx"]
extensions = ["cue", "chd", "pbp", "m3u"]
bios = ["scph5501.bin"]

[[systems]]
id = "snes"
name = "Super Nintendo"
rom_dirs = ["roms/snes"]
extensions = ["sfc", "smc", "zip", "7z"]
bios = []
```

`crates/r36-core/profiles/knulli.toml`:

```toml
id = "knulli"
name = "Knulli"
bios_roots = ["userdata/bios"]
es_systems_paths = ["userdata/system/configs/emulationstation/es_systems.cfg"]

[detection]
volume_labels = ["SHARE", "USERDATA", "KNULLI"]
markers = ["userdata/roms", "userdata/system", "userdata/bios"]
min_score = 2

[[systems]]
id = "gba"
name = "Game Boy Advance"
rom_dirs = ["userdata/roms/gba"]
extensions = ["gba", "zip", "7z"]
bios = []

[[systems]]
id = "psx"
name = "PlayStation"
rom_dirs = ["userdata/roms/psx"]
extensions = ["cue", "chd", "pbp", "m3u"]
bios = ["scph5501.bin"]

[[systems]]
id = "snes"
name = "Super Nintendo"
rom_dirs = ["userdata/roms/snes"]
extensions = ["sfc", "smc", "zip", "7z"]
bios = []
```

- [ ] **Step 4: Implement `profile.rs`**

Place above the `tests` module:

```rust
use crate::fs::{volume_path, SdFs, VolumeView};
use serde::{Deserialize, Serialize};

const ARKOS: &str = include_str!("../profiles/arkos.toml");
const EMUELEC: &str = include_str!("../profiles/emuelec.toml");
const MUOS: &str = include_str!("../profiles/muos.toml");
const BATOCERA: &str = include_str!("../profiles/batocera.toml");
const KNULLI: &str = include_str!("../profiles/knulli.toml");

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OsProfile {
    pub id: String,
    pub name: String,
    pub detection: DetectionRules,
    pub bios_roots: Vec<String>,
    pub systems: Vec<SystemProfile>,
    pub es_systems_paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetectionRules {
    pub volume_labels: Vec<String>,
    pub markers: Vec<String>,
    pub min_score: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemProfile {
    pub id: String,
    pub name: String,
    pub rom_dirs: Vec<String>,
    pub extensions: Vec<String>,
    pub bios: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Detection {
    pub profile: OsProfile,
    pub volume_id: String,
    pub score: u32,
}

pub fn load_builtin_profiles() -> Vec<OsProfile> {
    [ARKOS, EMUELEC, MUOS, BATOCERA, KNULLI]
        .iter()
        .map(|raw| toml::from_str(raw).expect("invalid built-in TOML profile"))
        .collect()
}

fn marker_exists(fs: &dyn SdFs, volume_id: &str, marker: &str) -> bool {
    fs.stat(&volume_path(volume_id, marker)).is_ok()
}

pub fn detect_profile(volumes: &[VolumeView], profiles: &[OsProfile]) -> Option<Detection> {
    let mut best: Option<Detection> = None;
    for volume in volumes {
        let label = volume
            .volume
            .label
            .as_deref()
            .map(|value| value.to_ascii_lowercase());
        for profile in profiles {
            let label_match = label.as_ref().is_some_and(|label| {
                profile
                    .detection
                    .volume_labels
                    .iter()
                    .any(|candidate| candidate.to_ascii_lowercase() == *label)
            });
            let marker_matches = profile
                .detection
                .markers
                .iter()
                .filter(|marker| marker_exists(volume.fs.as_ref(), &volume.volume.id, marker))
                .count() as u32;
            let score = u32::from(label_match) * 2 + marker_matches;
            if score < profile.detection.min_score {
                continue;
            }
            let is_better = best.as_ref().is_none_or(|current| score > current.score);
            if is_better {
                best = Some(Detection {
                    profile: profile.clone(),
                    volume_id: volume.volume.id.clone(),
                    score,
                });
            }
        }
    }
    best
}
```

In `crates/r36-core/src/lib.rs` add `pub mod profile;`.

- [ ] **Step 5: Run the tests and verify they pass**

Run: `cargo test -p r36-core`
Expected: PASS (all previous tests + 3 profile/detection tests).

- [ ] **Step 6: Commit**

```bash
git add crates/r36-core
git commit -m "feat(core): add declarative OS profiles and detection"
```

## Task 4: Library inventory (ROMs, multi-file, BIOS and emulators)

**Files:**
- Create: `crates/r36-core/src/library.rs`
- Create: `crates/r36-core/src/scanner.rs`
- Modify: `crates/r36-core/src/lib.rs`

**Interfaces:**
- Consumes: `SdFs`, `LocalFs`, `OsProfile`, `SystemProfile`, `CoreError`.
- Produces:
  - `library::{RomFormat, RomEntry, BiosStatus, ConfiguredEmulator, SystemInventory, LibraryInventory, ScanProgress}`.
  - `scanner::scan_library(fs: &dyn SdFs, profile: &OsProfile, volume_id: &str, cancel: &AtomicBool, on_progress: &mut dyn FnMut(ScanProgress)) -> Result<LibraryInventory>`.

- [ ] **Step 1: Write the failing test**

`crates/r36-core/tests/scanner.rs`:

```rust
use r36_core::fs::{LocalFs, SdFs};
use r36_core::profile::load_builtin_profiles;
use r36_core::scanner::scan_library;
use std::fs;
use std::sync::atomic::{AtomicBool, Ordering};

fn fixture() -> (tempfile::TempDir, LocalFs, r36_core::profile::OsProfile) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::create_dir_all(root.join("vol0/roms/gba")).unwrap();
    fs::create_dir_all(root.join("vol0/roms/psx")).unwrap();
    fs::create_dir_all(root.join("vol0/roms/snes")).unwrap();
    fs::create_dir_all(root.join("vol0/home/ark/.emulationstation")).unwrap();
    fs::write(root.join("vol0/roms/gba/alpha.gba"), b"GB").unwrap();
    fs::write(root.join("vol0/roms/gba/beta.zip"), b"ZIP!").unwrap();
    fs::write(root.join("vol0/roms/gba/notes.txt"), b"not a rom").unwrap();
    fs::write(
        root.join("vol0/roms/psx/game.cue"),
        "FILE \"game (Track 1).bin\" BINARY\n  TRACK 01 MODE2/2352\nFILE \"game (Track 2).bin\" BINARY\n  TRACK 02 AUDIO\n",
    )
    .unwrap();
    fs::write(root.join("vol0/roms/psx/game (Track 1).bin"), b"111").unwrap();
    fs::write(root.join("vol0/roms/psx/game (Track 2).bin"), b"22222").unwrap();
    fs::write(root.join("vol0/roms/psx/broken.cue"), "FILE \"missing.bin\" BINARY\n").unwrap();
    fs::write(root.join("vol0/roms/psx/disc.chd"), b"CHD").unwrap();
    fs::write(
        root.join("vol0/home/ark/.emulationstation/es_systems.cfg"),
        r#"<systemList>
  <system><name>gba</name><path>/roms/gba</path>
    <command>/usr/bin/retroarch -L /cores/mgba_libretro.so %ROM%</command></system>
  <system><name>psx</name><path>/roms/psx</path>
    <command>/usr/bin/retroarch -L /cores/pcsx_rearmed_libretro.so %ROM%</command></system>
</systemList>"#,
    )
    .unwrap();
    let profile = load_builtin_profiles()
        .into_iter()
        .find(|p| p.id == "arkos")
        .unwrap();
    (tmp, LocalFs::new(root), profile)
}

#[test]
fn scans_roms_bios_and_emulators() {
    let (tmp, vfs, profile) = fixture();
    let cancel = AtomicBool::new(false);
    let mut progress = Vec::new();
    let inventory = scan_library(&vfs, &profile, "vol0", &cancel, &mut |p| progress.push(p)).unwrap();

    assert_eq!(progress.len(), 3);
    assert_eq!(inventory.systems.len(), 3);
    let gba = inventory.systems.iter().find(|s| s.system_id == "gba").unwrap();
    assert_eq!(gba.roms.len(), 2);
    let psx = inventory.systems.iter().find(|s| s.system_id == "psx").unwrap();
    assert_eq!(psx.roms.len(), 3);
    let broken = psx.roms.iter().find(|r| r.title == "broken").unwrap();
    assert!(broken.incomplete);
    let game = psx.roms.iter().find(|r| r.title == "game").unwrap();
    assert!(!game.incomplete);
    assert_eq!(game.files.len(), 3);
    let cue_size = fs::metadata(tmp.path().join("vol0/roms/psx/game.cue")).unwrap().len();
    assert_eq!(game.size_bytes, cue_size + 8);
    let bios = inventory.bios.iter().find(|b| b.file == "scph5501.bin").unwrap();
    assert!(!bios.present);
    assert_eq!(bios.required_by, vec!["psx".to_string()]);
    assert_eq!(inventory.emulators.len(), 2);
    assert!(inventory.emulators.iter().any(|e| e.command.contains("mgba")));
    assert!(inventory.warnings.iter().any(|w| w.contains("broken")));

    fs::write(tmp.path().join("vol0/bios/scph5501.bin"), b"bios").unwrap();
    let inventory = scan_library(&vfs, &profile, "vol0", &cancel, &mut |_| {}).unwrap();
    assert!(inventory.bios.iter().find(|b| b.file == "scph5501.bin").unwrap().present);
}

#[test]
fn m3u_absorbs_referenced_entries_and_cancel_aborts() {
    let (tmp, vfs, profile) = fixture();
    fs::write(tmp.path().join("vol0/roms/psx/set.m3u"), "game.cue\ndisc.chd\n").unwrap();
    let cancel = AtomicBool::new(false);
    let inventory = scan_library(&vfs, &profile, "vol0", &cancel, &mut |_| {}).unwrap();
    let psx = inventory.systems.iter().find(|s| s.system_id == "psx").unwrap();
    assert_eq!(psx.roms.len(), 2);
    let set = psx.roms.iter().find(|r| r.title == "set").unwrap();
    assert!(set.files.iter().any(|f| f.ends_with("game.cue")));
    assert!(set.files.iter().any(|f| f.ends_with("disc.chd")));

    let cancelled = AtomicBool::new(true);
    let result = scan_library(&vfs, &profile, "vol0", &cancelled, &mut |_| {});
    assert!(matches!(result, Err(r36_core::CoreError::Cancelled)));
    assert!(vfs.stat("vol0/roms/psx").is_ok());
}
```

- [ ] **Step 2: Run the test and verify it fails**

Run: `cargo test -p r36-core --test scanner`
Expected: FAIL because `library` and `scanner` do not exist.

- [ ] **Step 3: Implement `library.rs`**

```rust
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RomFormat {
    SingleFile,
    CueBin,
    Gdi,
    M3u,
    Chd,
    Iso,
    Unknown,
}

impl RomFormat {
    pub fn from_extension(ext: &str) -> Self {
        match ext {
            "cue" => Self::CueBin,
            "gdi" => Self::Gdi,
            "m3u" => Self::M3u,
            "chd" => Self::Chd,
            "iso" => Self::Iso,
            _ => Self::SingleFile,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RomEntry {
    pub primary_path: String,
    pub title: String,
    pub files: Vec<String>,
    pub format: RomFormat,
    pub size_bytes: u64,
    pub incomplete: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BiosStatus {
    pub file: String,
    pub present: bool,
    pub found_path: Option<String>,
    pub required_by: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfiguredEmulator {
    pub system_id: String,
    pub path: String,
    pub command: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemInventory {
    pub system_id: String,
    pub name: String,
    pub roms: Vec<RomEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryInventory {
    pub profile_id: String,
    pub systems: Vec<SystemInventory>,
    pub bios: Vec<BiosStatus>,
    pub emulators: Vec<ConfiguredEmulator>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanProgress {
    pub system_id: String,
    pub completed: usize,
    pub total: usize,
}
```

- [ ] **Step 4: Implement `scanner.rs`**

```rust
use crate::error::{CoreError, Result};
use crate::fs::{volume_path, SdFs};
use crate::library::{
    BiosStatus, ConfiguredEmulator, LibraryInventory, RomEntry, RomFormat, ScanProgress,
    SystemInventory,
};
use crate::model::{EntryKind, FsEntry};
use crate::profile::{OsProfile, SystemProfile};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

pub fn scan_library(
    fs: &dyn SdFs,
    profile: &OsProfile,
    volume_id: &str,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(ScanProgress),
) -> Result<LibraryInventory> {
    let mut systems = Vec::new();
    let mut warnings = Vec::new();
    let total = profile.systems.len();
    for (index, system) in profile.systems.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return Err(CoreError::Cancelled);
        }
        let roms = scan_system(fs, volume_id, system, &mut warnings)?;
        systems.push(SystemInventory {
            system_id: system.id.clone(),
            name: system.name.clone(),
            roms,
        });
        on_progress(ScanProgress {
            system_id: system.id.clone(),
            completed: index + 1,
            total,
        });
    }
    let bios = scan_bios(fs, profile, volume_id);
    let emulators = scan_emulators(fs, profile, volume_id, &mut warnings)?;
    Ok(LibraryInventory {
        profile_id: profile.id.clone(),
        systems,
        bios,
        emulators,
        warnings,
    })
}

fn extension(name: &str) -> String {
    Path::new(name)
        .extension()
        .map(|ext| ext.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

fn collect_files(
    fs: &dyn SdFs,
    dir: &str,
    extensions: &HashSet<String>,
    out: &mut Vec<FsEntry>,
) -> Result<()> {
    for entry in fs.list_dir(dir)? {
        match entry.kind {
            EntryKind::Dir => {
                if !entry.name.starts_with('.') {
                    collect_files(fs, &entry.path, extensions, out)?;
                }
            }
            EntryKind::File => {
                if extensions.contains(&extension(&entry.name)) {
                    out.push(entry);
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn parent_dir(path: &str) -> &str {
    path.rsplit_once('/').map(|(parent, _)| parent).unwrap_or("")
}

fn resolve_reference(base_dir: &str, reference: &str) -> String {
    let cleaned = reference.trim().replace('\\', "/");
    let mut segments: Vec<&str> = if cleaned.starts_with('/') {
        Vec::new()
    } else {
        base_dir.split('/').filter(|s| !s.is_empty()).collect()
    };
    for part in cleaned.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            other => segments.push(other),
        }
    }
    segments.join("/")
}

fn parse_cue_reference(line: &str) -> Option<String> {
    let rest = line.strip_prefix("FILE ")?.trim_start();
    if let Some(quoted) = rest.strip_prefix('"') {
        quoted.find('"').map(|end| quoted[..end].to_string())
    } else {
        rest.split_whitespace().next().map(str::to_string)
    }
}

fn parse_gdi_reference(line: &str) -> Option<String> {
    if let Some(start) = line.find('"') {
        let rest = &line[start + 1..];
        return rest.find('"').map(|end| rest[..end].to_string());
    }
    line.split_whitespace()
        .nth(4)
        .map(|token| token.trim_matches('"').to_string())
}

fn parse_references(fs: &dyn SdFs, format: RomFormat, path: &str) -> Result<Vec<String>> {
    if !matches!(format, RomFormat::CueBin | RomFormat::Gdi | RomFormat::M3u) {
        return Ok(Vec::new());
    }
    let raw = fs.read_file(path)?;
    let text = String::from_utf8_lossy(&raw);
    let base = parent_dir(path);
    let mut refs = Vec::new();
    for (line_index, line) in text.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let reference = match format {
            RomFormat::CueBin => parse_cue_reference(trimmed),
            RomFormat::Gdi => {
                if line_index == 0 {
                    None
                } else {
                    parse_gdi_reference(trimmed)
                }
            }
            RomFormat::M3u => Some(trimmed.to_string()),
            _ => None,
        };
        if let Some(reference) = reference {
            refs.push(resolve_reference(base, &reference));
        }
    }
    Ok(refs)
}

fn scan_system(
    fs: &dyn SdFs,
    volume_id: &str,
    system: &SystemProfile,
    warnings: &mut Vec<String>,
) -> Result<Vec<RomEntry>> {
    let extensions: HashSet<String> = system
        .extensions
        .iter()
        .map(|ext| ext.to_ascii_lowercase())
        .collect();
    let mut files = Vec::new();
    for candidate in &system.rom_dirs {
        let dir = volume_path(volume_id, candidate);
        match fs.stat(&dir) {
            Ok(entry) if entry.kind == EntryKind::Dir => {
                collect_files(fs, &dir, &extensions, &mut files)?;
                break;
            }
            _ => {}
        }
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let mut entries = Vec::new();
    for file in files {
        let ext = extension(&file.name);
        let format = RomFormat::from_extension(&ext);
        let refs = parse_references(fs, format, &file.path)?;
        let mut files = vec![file.path.clone()];
        let mut size = file.size;
        let mut incomplete = false;
        for reference in refs {
            match fs.stat(&reference) {
                Ok(stat) if stat.kind == EntryKind::File => size += stat.size,
                _ => incomplete = true,
            }
            files.push(reference);
        }
        let title = Path::new(&file.name)
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_else(|| file.name.clone());
        if incomplete {
            warnings.push(format!("Incomplete ROM: {}", file.path));
        }
        entries.push(RomEntry {
            primary_path: file.path,
            title,
            files,
            format,
            size_bytes: size,
            incomplete,
        });
    }
    let m3u_indices: Vec<usize> = entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| entry.format == RomFormat::M3u)
        .map(|(index, _)| index)
        .collect();
    for index in m3u_indices {
        let refs: HashSet<String> = entries[index]
            .files
            .iter()
            .filter(|path| *path != &entries[index].primary_path)
            .cloned()
            .collect();
        let mut extra_size = 0;
        let mut extra_files = Vec::new();
        for (other_index, other) in entries.iter().enumerate() {
            if other_index != index && refs.contains(&other.primary_path) {
                extra_size += other.size_bytes;
                extra_files.extend(other.files.iter().cloned());
            }
        }
        entries[index].size_bytes += extra_size;
        entries[index].files.extend(extra_files);
        entries[index].files.sort();
        entries[index].files.dedup();
    }
    let m3u_primary: HashSet<String> = entries
        .iter()
        .filter(|entry| entry.format == RomFormat::M3u)
        .map(|entry| entry.primary_path.clone())
        .collect();
    let consumed: HashSet<String> = entries
        .iter()
        .filter(|entry| entry.format == RomFormat::M3u)
        .flat_map(|entry| entry.files.iter().cloned())
        .filter(|path| !m3u_primary.contains(path))
        .collect();
    entries.retain(|entry| entry.format == RomFormat::M3u || !consumed.contains(&entry.primary_path));
    Ok(entries)
}

fn scan_bios(fs: &dyn SdFs, profile: &OsProfile, volume_id: &str) -> Vec<BiosStatus> {
    let mut available: HashMap<String, (String, String)> = HashMap::new();
    for root in &profile.bios_roots {
        if let Ok(entries) = fs.list_dir(&volume_path(volume_id, root)) {
            for entry in entries {
                if entry.kind == EntryKind::File {
                    available.insert(entry.name.to_ascii_lowercase(), (entry.name.clone(), entry.path.clone()));
                }
            }
        }
    }
    let mut required: BTreeMap<String, (String, Vec<String>)> = BTreeMap::new();
    for system in &profile.systems {
        for bios in &system.bios {
            let entry = required
                .entry(bios.to_ascii_lowercase())
                .or_insert_with(|| (bios.clone(), Vec::new()));
            entry.1.push(system.id.clone());
        }
    }
    required
        .into_iter()
        .map(|(lower, (file, required_by))| {
            let found = available.get(&lower).map(|(_, path)| path.clone());
            BiosStatus {
                file,
                present: found.is_some(),
                found_path: found,
                required_by,
            }
        })
        .collect()
}

fn collect_emulators(fs: &dyn SdFs, path: &str) -> Result<Vec<ConfiguredEmulator>> {
    let raw = fs.read_file(path)?;
    let text = String::from_utf8_lossy(&raw);
    let doc = roxmltree::Document::parse(&text)
        .map_err(|error| CoreError::InvalidData(format!("invalid es_systems.cfg: {error}")))?;
    let child_text = |node: roxmltree::Node, tag: &str| {
        node.children()
            .find(|child| child.has_tag_name(tag))
            .and_then(|child| child.text())
            .unwrap_or("")
            .trim()
            .to_string()
    };
    let mut emulators = Vec::new();
    for node in doc.descendants().filter(|node| node.has_tag_name("system")) {
        emulators.push(ConfiguredEmulator {
            system_id: child_text(node, "name"),
            path: child_text(node, "path"),
            command: child_text(node, "command"),
        });
    }
    Ok(emulators)
}

fn scan_emulators(
    fs: &dyn SdFs,
    profile: &OsProfile,
    volume_id: &str,
    warnings: &mut Vec<String>,
) -> Result<Vec<ConfiguredEmulator>> {
    for candidate in &profile.es_systems_paths {
        let path = volume_path(volume_id, candidate);
        if let Ok(entry) = fs.stat(&path) {
            if entry.kind == EntryKind::File {
                return collect_emulators(fs, &path);
            }
        }
    }
    warnings.push("es_systems.cfg not found; emulators could not be detected".to_string());
    Ok(Vec::new())
}
```

Add to `crates/r36-core/src/lib.rs`: `pub mod library; pub mod scanner;`.

- [ ] **Step 5: Run the tests and verify they pass**

Run: `cargo test -p r36-core`
Expected: PASS (all tests from tasks 1–4).

- [ ] **Step 6: Commit**

```bash
git add crates/r36-core
git commit -m "feat(core): scan ROMs, multi-file sets, BIOS and configured emulators"
```

## Task 5A: IPC contract and `HelperFs` client

**Files:**
- Create: `crates/r36-ipc/Cargo.toml`
- Create: `crates/r36-ipc/src/lib.rs`
- Create: `crates/r36-ipc/src/client.rs`

**Interfaces:**
- Consumes: `r36-core` (`SdFs`, `validate_relative`, `model::*`).
- Produces: `r36_ipc::{PROTOCOL_VERSION, HelperRequest, HelperPayload, HelperError, HelperReply, RequestEnvelope, ResponseEnvelope}`, `r36_ipc::client::{IpcError, Transport, HelperClient, HelperFs}`.
  `HelperClient::{from_transport, spawn_pkexec, call, list_devices, mount, unmount}`; `HelperFs::{new, unmount}` and implements `SdFs`.

- [ ] **Step 1: Write the failing test**

`crates/r36-ipc/Cargo.toml`:

```toml
[package]
name = "r36-ipc"
version.workspace = true
edition.workspace = true

[dependencies]
r36-core = { path = "../r36-core" }
serde = { version = "1", features = ["derive"] }
serde_json = "1"
thiserror = "2"
base64 = "0.22"

[dev-dependencies]
tempfile = "3"
```

Add `"crates/r36-ipc"` to `members` in the root `Cargo.toml`:

```toml
members = ["crates/r36-core", "crates/r36-ipc", "src-tauri"]
```

`crates/r36-ipc/src/lib.rs` (tests only at first):

```rust
mod client;
pub use client::{HelperClient, HelperFs, IpcError, Transport};
use r36_core::model::{DeviceInfo, FileHashes, FsEntry};
use serde::{Deserialize, Serialize};

pub const PROTOCOL_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum HelperRequest {
    Hello,
    ListDevices,
    Mount { volume_id: String, device_path: String, read_only: bool },
    Unmount { volume_id: String },
    ListDir { volume_id: String, path: String },
    Stat { volume_id: String, path: String },
    ReadFile { volume_id: String, path: String },
    HashFile { volume_id: String, path: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum HelperPayload {
    Ready { protocol_version: u32 },
    Devices { devices: Vec<DeviceInfo> },
    Mounted { volume_id: String, mountpoint: String, read_only: bool },
    Empty,
    Dir { entries: Vec<FsEntry> },
    Entry { entry: FsEntry },
    File { data_base64: String },
    Hashes { hashes: FileHashes },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelperError {
    pub code: String,
    pub message: String,
}

impl HelperError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self { code: code.into(), message: message.into() }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum HelperReply {
    Ok(HelperPayload),
    Err(HelperError),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestEnvelope {
    pub id: u64,
    pub request: HelperRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResponseEnvelope {
    pub id: u64,
    pub reply: HelperReply,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_and_response_roundtrip_json() {
        let request = RequestEnvelope {
            id: 7,
            request: HelperRequest::Mount {
                volume_id: "vol0".into(),
                device_path: "/dev/sdb1".into(),
                read_only: true,
            },
        };
        let encoded = serde_json::to_string(&request).unwrap();
        assert_eq!(serde_json::from_str::<RequestEnvelope>(&encoded).unwrap(), request);

        let response = ResponseEnvelope {
            id: 7,
            reply: HelperReply::Err(HelperError::new("E_DENIED", "not allowed")),
        };
        let encoded = serde_json::to_string(&response).unwrap();
        assert_eq!(serde_json::from_str::<ResponseEnvelope>(&encoded).unwrap(), response);
    }
}
```

- [ ] **Step 2: Run the test and verify it fails**

Run: `cargo test -p r36-ipc`
Expected: FAIL because `client` does not exist.

- [ ] **Step 3: Implement `crates/r36-ipc/src/client.rs`**

`crates/r36-ipc/src/client.rs`:

```rust
use crate::{
    HelperError, HelperPayload, HelperReply, HelperRequest, RequestEnvelope, ResponseEnvelope,
};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use r36_core::fs::{validate_relative, SdFs};
use r36_core::model::{DeviceInfo, EntryKind, FileHashes, FsEntry};
use r36_core::{CoreError, Result as CoreResult};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::Mutex;

#[derive(Debug, thiserror::Error)]
pub enum IpcError {
    #[error("helper I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid helper response: {0}")]
    Protocol(String),
    #[error("helper rejected the operation ({code}): {message}")]
    Helper { code: String, message: String },
    #[error("helper returned an unexpected response type")]
    UnexpectedPayload,
}

type Result<T> = std::result::Result<T, IpcError>;

pub trait Transport: Send {
    fn exchange(&mut self, line: &str) -> Result<String>;
}

struct ProcessTransport {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl ProcessTransport {
    fn spawn(mut command: Command) -> Result<Self> {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| IpcError::Protocol("stdin unavailable".into()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| IpcError::Protocol("stdout unavailable".into()))?;
        Ok(Self {
            child,
            stdin,
            stdout: BufReader::new(stdout),
        })
    }
}

impl Drop for ProcessTransport {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Transport for ProcessTransport {
    fn exchange(&mut self, line: &str) -> Result<String> {
        writeln!(self.stdin, "{line}")?;
        self.stdin.flush()?;
        let mut response = String::new();
        let read = self.stdout.read_line(&mut response)?;
        if read == 0 {
            return Err(IpcError::Protocol("helper closed the connection".into()));
        }
        Ok(response.trim_end().to_string())
    }
}

pub struct HelperClient {
    transport: Box<dyn Transport>,
    next_id: u64,
    mounted: HashMap<String, String>,
}

impl HelperClient {
    pub fn from_transport(transport: Box<dyn Transport>) -> Self {
        Self { transport, next_id: 1, mounted: HashMap::new() }
    }

    pub fn spawn_pkexec() -> Result<Self> {
        let helper = std::env::var_os("R36TOOLS_HELPER")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                std::env::current_exe()
                    .ok()
                    .and_then(|exe| exe.parent().map(|dir| dir.join("r36tools-helper")))
                    .unwrap_or_else(|| PathBuf::from("r36tools-helper"))
            });
        let mut command = Command::new("pkexec");
        command.arg(&helper).arg("serve");
        let mut client = Self::from_transport(Box::new(ProcessTransport::spawn(command)?));
        match client.call(HelperRequest::Hello)? {
            HelperPayload::Ready { protocol_version }
                if protocol_version == crate::PROTOCOL_VERSION => Ok(client),
            _ => Err(IpcError::Protocol("incompatible protocol version".into())),
        }
    }

    pub fn call(&mut self, request: HelperRequest) -> Result<HelperPayload> {
        let id = self.next_id;
        self.next_id += 1;
        let line = serde_json::to_string(&RequestEnvelope { id, request })
            .map_err(|error| IpcError::Protocol(error.to_string()))?;
        let raw = self.transport.exchange(&line)?;
        let response: ResponseEnvelope = serde_json::from_str(&raw)
            .map_err(|error| IpcError::Protocol(format!("invalid JSON: {error}")))?;
        if response.id != id {
            return Err(IpcError::Protocol("response id mismatch".into()));
        }
        match response.reply {
            HelperReply::Ok(payload) => Ok(payload),
            HelperReply::Err(HelperError { code, message }) => {
                Err(IpcError::Helper { code, message })
            }
        }
    }

    pub fn list_devices(&mut self) -> Result<Vec<DeviceInfo>> {
        match self.call(HelperRequest::ListDevices)? {
            HelperPayload::Devices { devices } => Ok(devices),
            _ => Err(IpcError::UnexpectedPayload),
        }
    }

    pub fn mount(&mut self, volume_id: &str, device_path: &str, read_only: bool) -> Result<()> {
        match self.call(HelperRequest::Mount {
            volume_id: volume_id.into(),
            device_path: device_path.into(),
            read_only,
        })? {
            HelperPayload::Mounted { .. } => {
                self.mounted.insert(volume_id.into(), device_path.into());
                Ok(())
            }
            _ => Err(IpcError::UnexpectedPayload),
        }
    }

    pub fn unmount(&mut self, volume_id: &str) -> Result<()> {
        self.call(HelperRequest::Unmount { volume_id: volume_id.into() })?;
        self.mounted.remove(volume_id);
        Ok(())
    }
}

pub struct HelperFs {
    client: Mutex<HelperClient>,
}

impl HelperFs {
    pub fn new(client: HelperClient) -> Self {
        Self { client: Mutex::new(client) }
    }

    pub fn unmount(&self, volume_id: &str) -> CoreResult<()> {
        let mut guard = self
            .client
            .lock()
            .map_err(|_| CoreError::InvalidData("helper client lock poisoned".into()))?;
        guard.unmount(volume_id).map_err(map_ipc)
    }

    fn call(&self, request: HelperRequest) -> CoreResult<HelperPayload> {
        let mut guard = self
            .client
            .lock()
            .map_err(|_| CoreError::InvalidData("helper client lock poisoned".into()))?;
        guard.call(request).map_err(map_ipc)
    }

    fn split_path(path: &str) -> CoreResult<(String, String)> {
        let trimmed = path.trim_matches('/');
        let (volume_id, rest) = trimmed
            .split_once('/')
            .ok_or_else(|| CoreError::InvalidPath(path.to_string()))?;
        if volume_id.is_empty() {
            return Err(CoreError::InvalidPath(path.to_string()));
        }
        validate_relative(rest)?;
        Ok((volume_id.to_string(), rest.to_string()))
    }
}

fn map_ipc(error: IpcError) -> CoreError {
    match error {
        IpcError::Io(io) => CoreError::Io(io),
        other => CoreError::Unsupported(other.to_string()),
    }
}

impl SdFs for HelperFs {
    fn list_dir(&self, path: &str) -> CoreResult<Vec<FsEntry>> {
        let (volume_id, rel) = Self::split_path(path)?;
        match self.call(HelperRequest::ListDir { volume_id, path: rel })? {
            HelperPayload::Dir { entries } => Ok(entries),
            _ => Err(CoreError::InvalidData("expected Dir response".into())),
        }
    }

    fn stat(&self, path: &str) -> CoreResult<FsEntry> {
        let (volume_id, rel) = Self::split_path(path)?;
        match self.call(HelperRequest::Stat { volume_id, path: rel })? {
            HelperPayload::Entry { entry } => Ok(entry),
            _ => Err(CoreError::InvalidData("expected Entry response".into())),
        }
    }

    fn read_file(&self, path: &str) -> CoreResult<Vec<u8>> {
        let (volume_id, rel) = Self::split_path(path)?;
        match self.call(HelperRequest::ReadFile { volume_id, path: rel })? {
            HelperPayload::File { data_base64 } => STANDARD
                .decode(data_base64)
                .map_err(|error| CoreError::InvalidData(format!("invalid base64: {error}"))),
            _ => Err(CoreError::InvalidData("expected File response".into())),
        }
    }

    fn hash_file(&self, path: &str) -> CoreResult<FileHashes> {
        let (volume_id, rel) = Self::split_path(path)?;
        match self.call(HelperRequest::HashFile { volume_id, path: rel })? {
            HelperPayload::Hashes { hashes } => Ok(hashes),
            _ => Err(CoreError::InvalidData("expected Hashes response".into())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    struct ScriptTransport {
        responses: VecDeque<String>,
    }

    impl Transport for ScriptTransport {
        fn exchange(&mut self, _line: &str) -> Result<String> {
            Ok(self.responses.pop_front().expect("scripted response exhausted"))
        }
    }

    #[test]
    fn helper_fs_decodes_file_and_rejects_bad_paths() {
        let response = ResponseEnvelope {
            id: 1,
            reply: HelperReply::Ok(HelperPayload::File {
                data_base64: STANDARD.encode(b"abc"),
            }),
        };
        let client = HelperClient::from_transport(Box::new(ScriptTransport {
            responses: VecDeque::from([serde_json::to_string(&response).unwrap()]),
        }));
        let fs = HelperFs::new(client);
        assert_eq!(fs.read_file("vol0/a.bin").unwrap(), b"abc");
        assert!(matches!(fs.read_file("vol0/../escape"), Err(CoreError::InvalidPath(_))));
        assert!(matches!(fs.read_file("no_volume"), Err(CoreError::InvalidPath(_))));
    }
}
```

- [ ] **Step 4: Run the tests and verify they pass**

Run: `cargo test -p r36-ipc`
Expected: PASS (2 tests).

- [ ] **Step 5: Commit**

```bash
git add crates/r36-ipc
git commit -m "feat(ipc): add helper protocol, client and HelperFs"
```

## Task 5B: Privileged helper — system access and confined session

**Files:**
- Create: `src-helper/Cargo.toml`
- Create: `src-helper/src/system.rs`
- Create: `src-helper/src/session.rs`

**Interfaces:**
- Consumes: `r36_ipc::{HelperRequest, HelperPayload, HelperError, PROTOCOL_VERSION}`, `r36_core::{fs::validate_relative, model::*}`.
- Produces: `system::{SystemAccess, LinuxSystem}`, `session::{Session, Session::new, Session::handle}`.
  `Session::handle(&mut self, request: HelperRequest) -> Result<HelperPayload, HelperError>`;
  `Session::new(system: S, mount_root: PathBuf)`.

- [ ] **Step 1: Write the failing test (inside `session.rs`)**

`src-helper/Cargo.toml`:

```toml
[package]
name = "r36tools-helper"
version.workspace = true
edition.workspace = true

[[bin]]
name = "r36tools-helper"
path = "src/main.rs"

[dependencies]
r36-core = { path = "../crates/r36-core" }
r36-ipc = { path = "../crates/r36-ipc" }
serde_json = "1"
base64 = "0.22"
sha1 = "0.10"
md-5 = "0.10"
crc32fast = "1"

[dev-dependencies]
tempfile = "3"
```

Add `"src-helper"` to `members` in the root `Cargo.toml`:

```toml
members = ["crates/r36-core", "crates/r36-ipc", "src-helper", "src-tauri"]
```

At the end of `src-helper/src/session.rs`, first write only the tests:

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::SystemAccess;
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    use r36_core::model::DeviceInfo;
    use std::fs;
    use std::path::Path;

    struct FakeSystem;

    impl SystemAccess for FakeSystem {
        fn list_devices(&self) -> Result<Vec<DeviceInfo>, String> {
            Ok(vec![DeviceInfo {
                path: "/dev/sdb".into(),
                model: "Fake SD".into(),
                size_bytes: 1024,
                removable: true,
                transport: Some("usb".into()),
                partitions: vec![],
            }])
        }

        fn is_system_disk(&self, device_path: &str) -> bool {
            device_path.starts_with("/dev/sda")
        }

        fn mount(&self, _device: &str, _mountpoint: &Path, _ro: bool) -> Result<(), String> {
            Ok(())
        }

        fn unmount(&self, _mountpoint: &Path) -> Result<(), String> {
            Ok(())
        }
    }

    fn mount_request(volume_id: &str, device: &str) -> HelperRequest {
        HelperRequest::Mount {
            volume_id: volume_id.into(),
            device_path: device.into(),
            read_only: true,
        }
    }

    #[test]
    fn mounts_and_reads_confined_files() {
        let tmp = tempfile::tempdir().unwrap();
        let mount_root = tmp.path().join("mounts");
        let mut session = Session::new(FakeSystem, mount_root);
        let reply = session.handle(mount_request("vol0", "/dev/sdb1")).unwrap();
        assert!(matches!(reply, HelperPayload::Mounted { .. }));
        let volume_dir = tmp.path().join("mounts/vol0");
        fs::write(volume_dir.join("hello.txt"), b"hello").unwrap();
        fs::create_dir_all(volume_dir.join("sub")).unwrap();
        fs::write(volume_dir.join("sub/inner.bin"), b"12").unwrap();

        let entries = match session
            .handle(HelperRequest::ListDir { volume_id: "vol0".into(), path: "".into() })
            .unwrap()
        {
            HelperPayload::Dir { entries } => entries,
            other => panic!("unexpected payload: {other:?}"),
        };
        assert!(entries.iter().any(|e| e.path == "vol0/hello.txt"));
        assert!(entries.iter().any(|e| e.path == "vol0/sub"));

        let data = match session
            .handle(HelperRequest::ReadFile {
                volume_id: "vol0".into(),
                path: "hello.txt".into(),
            })
            .unwrap()
        {
            HelperPayload::File { data_base64 } => STANDARD.decode(data_base64).unwrap(),
            other => panic!("unexpected payload: {other:?}"),
        };
        assert_eq!(data, b"hello");

        let hashes = match session
            .handle(HelperRequest::HashFile {
                volume_id: "vol0".into(),
                path: "hello.txt".into(),
            })
            .unwrap()
        {
            HelperPayload::Hashes { hashes } => hashes,
            other => panic!("unexpected payload: {other:?}"),
        };
        assert_eq!(hashes.crc32, "3610a686");
        assert_eq!(hashes.sha1, "aaf4c61ddcc5e8a2dabede0f3b482cd9aea9434d");
    }

    #[test]
    fn rejects_unmounted_traversal_system_disk_and_bad_ids() {
        let tmp = tempfile::tempdir().unwrap();
        let mut session = Session::new(FakeSystem, tmp.path().join("mounts"));
        assert_eq!(
            session
                .handle(HelperRequest::ListDir {
                    volume_id: "vol0".into(),
                    path: "".into()
                })
                .unwrap_err()
                .code,
            "E_NOT_MOUNTED"
        );
        assert_eq!(
            session.handle(mount_request("vol0", "/dev/sda1")).unwrap_err().code,
            "E_SYSTEM_DISK"
        );
        assert_eq!(
            session.handle(mount_request("../x", "/dev/sdb1")).unwrap_err().code,
            "E_INVALID_VOLUME_ID"
        );
        session.handle(mount_request("vol0", "/dev/sdb1")).unwrap();
        assert_eq!(
            session
                .handle(HelperRequest::Stat {
                    volume_id: "vol0".into(),
                    path: "../etc/passwd".into(),
                })
                .unwrap_err()
                .code,
            "E_INVALID_PATH"
        );
        assert_eq!(
            session
                .handle(HelperRequest::Stat {
                    volume_id: "vol0".into(),
                    path: "no_existe".into(),
                })
                .unwrap_err()
                .code,
            "E_NOT_FOUND"
        );
    }

    #[test]
    fn rejects_symlink_escape_and_allows_unmount() {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir().unwrap();
        let mut session = Session::new(FakeSystem, tmp.path().join("mounts"));
        session.handle(mount_request("vol0", "/dev/sdb1")).unwrap();
        symlink("/etc", tmp.path().join("mounts/vol0/escape")).unwrap();
        let error = session
            .handle(HelperRequest::Stat {
                volume_id: "vol0".into(),
                path: "escape/passwd".into(),
            })
            .unwrap_err();
        assert_eq!(error.code, "E_PATH_ESCAPE");
        assert!(matches!(
            session.handle(HelperRequest::Unmount { volume_id: "vol0".into() }).unwrap(),
            HelperPayload::Empty
        ));
        assert_eq!(
            session
                .handle(HelperRequest::ListDir {
                    volume_id: "vol0".into(),
                    path: "".into()
                })
                .unwrap_err()
                .code,
            "E_NOT_MOUNTED"
        );
    }
}
```

- [ ] **Step 2: Run the test and verify it fails**

Run: `cargo test -p r36tools-helper`
Expected: FAIL because `session.rs`, `system.rs` and `main.rs` do not exist yet.

- [ ] **Step 3: Implement `src-helper/src/system.rs`**

`src-helper/src/system.rs`

```rust
use r36_core::model::{DeviceInfo, PartitionInfo};
use serde_json::Value;
use std::path::Path;
use std::process::Command;

pub trait SystemAccess: Send {
    fn list_devices(&self) -> Result<Vec<DeviceInfo>, String>;
    fn is_system_disk(&self, device_path: &str) -> bool;
    fn mount(&self, device_path: &str, mountpoint: &Path, read_only: bool) -> Result<(), String>;
    fn unmount(&self, mountpoint: &Path) -> Result<(), String>;
}

pub struct LinuxSystem;

fn text_field(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
}

fn number_field(value: &Value, key: &str) -> u64 {
    match value.get(key) {
        Some(Value::Number(number)) => number.as_u64().unwrap_or(0),
        Some(Value::String(text)) => text.parse().unwrap_or(0),
        _ => 0,
    }
}

fn bool_field(value: &Value, key: &str) -> bool {
    match value.get(key) {
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_u64().unwrap_or(0) != 0,
        Some(Value::String(text)) => text == "1" || text.eq_ignore_ascii_case("true"),
        _ => false,
    }
}

impl SystemAccess for LinuxSystem {
    fn list_devices(&self) -> Result<Vec<DeviceInfo>, String> {
        let output = Command::new("lsblk")
            .args([
                "-J", "-b", "-o",
                "NAME,PATH,TYPE,SIZE,MODEL,TRAN,RM,FSTYPE,LABEL,UUID,MOUNTPOINT",
            ])
            .output()
            .map_err(|error| format!("failed to run lsblk: {error}"))?;
        if !output.status.success() {
            return Err("lsblk exited with an error".into());
        }
        let value: Value = serde_json::from_slice(&output.stdout)
            .map_err(|error| format!("invalid lsblk output: {error}"))?;
        let blockdevices = value
            .get("blockdevices")
            .and_then(Value::as_array)
            .ok_or_else(|| "lsblk returned no blockdevices".to_string())?;
        let mut devices = Vec::new();
        for disk in blockdevices {
            if text_field(disk, "type").as_deref() != Some("disk") {
                continue;
            }
            let mut partitions = Vec::new();
            if let Some(children) = disk.get("children").and_then(Value::as_array) {
                for part in children {
                    if text_field(part, "type").as_deref() != Some("part") {
                        continue;
                    }
                    let name = text_field(part, "name").unwrap_or_default();
                    let path = text_field(part, "path").unwrap_or_else(|| format!("/dev/{name}"));
                    partitions.push(PartitionInfo {
                        path,
                        name,
                        size_bytes: number_field(part, "size"),
                        fs_type: text_field(part, "fstype"),
                        label: text_field(part, "label"),
                        uuid: text_field(part, "uuid"),
                        mountpoint: text_field(part, "mountpoint"),
                    });
                }
            }
            let name = text_field(disk, "name").unwrap_or_default();
            let path = text_field(disk, "path").unwrap_or_else(|| format!("/dev/{name}"));
            devices.push(DeviceInfo {
                path,
                model: text_field(disk, "model").unwrap_or_default(),
                size_bytes: number_field(disk, "size"),
                removable: bool_field(disk, "rm"),
                transport: text_field(disk, "tran"),
                partitions,
            });
        }
        Ok(devices)
    }

    fn is_system_disk(&self, device_path: &str) -> bool {
        let root_source = match Command::new("findmnt").args(["-n", "-o", "SOURCE", "/"]).output() {
            Ok(output) if output.status.success() => {
                String::from_utf8_lossy(&output.stdout).trim().to_string()
            }
            _ => return true,
        };
        if root_source.starts_with(device_path) || device_path.starts_with(&root_source) {
            return true;
        }
        let parent_of = |path: &str| -> Option<String> {
            let output = Command::new("lsblk").args(["-n", "-o", "PKNAME", path]).output().ok()?;
            if !output.status.success() {
                return None;
            }
            let parent = String::from_utf8_lossy(&output.stdout).trim().to_string();
            (!parent.is_empty()).then_some(format!("/dev/{parent}"))
        };
        match (parent_of(device_path), parent_of(&root_source)) {
            (Some(a), Some(b)) => a == b,
            _ => true,
        }
    }

    fn mount(&self, device_path: &str, mountpoint: &Path, read_only: bool) -> Result<(), String> {
        let options = if read_only { "ro,nosuid,nodev" } else { "rw,nosuid,nodev" };
        let output = Command::new("mount")
            .args(["-o", options, device_path])
            .arg(mountpoint)
            .output()
            .map_err(|error| format!("failed to run mount: {error}"))?;
        if output.status.success() {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
        }
    }

    fn unmount(&self, mountpoint: &Path) -> Result<(), String> {
        let output = Command::new("umount")
            .arg(mountpoint)
            .output()
            .map_err(|error| format!("failed to run umount: {error}"))?;
        if output.status.success() {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
        }
    }
}
```

- [ ] **Step 4: Implement `src-helper/src/session.rs` (above the tests)**

```rust
use crate::system::SystemAccess;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use r36_core::fs::validate_relative;
use r36_core::model::{EntryKind, FileHashes, FsEntry};
use r36_ipc::{HelperError, HelperPayload, HelperRequest, PROTOCOL_VERSION};
use sha1::{Digest, Sha1};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

struct MountState {
    mountpoint: PathBuf,
}

pub struct Session<S: SystemAccess> {
    system: S,
    mount_root: PathBuf,
    mounts: HashMap<String, MountState>,
}

fn error(code: &str, message: impl Into<String>) -> HelperError {
    HelperError::new(code, message)
}

fn valid_volume_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn valid_device_path(path: &str) -> bool {
    path.starts_with("/dev/")
        && !path.contains("..")
        && path
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "/_-.".contains(c))
}

fn kind_of(file_type: fs::FileType) -> EntryKind {
    if file_type.is_file() {
        EntryKind::File
    } else if file_type.is_dir() {
        EntryKind::Dir
    } else if file_type.is_symlink() {
        EntryKind::Symlink
    } else {
        EntryKind::Other
    }
}

fn to_hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

impl<S: SystemAccess> Session<S> {
    pub fn new(system: S, mount_root: PathBuf) -> Self {
        Self { system, mount_root, mounts: HashMap::new() }
    }

    fn resolve_root(&self, volume_id: &str) -> Result<&Path, HelperError> {
        self.mounts
            .get(volume_id)
            .map(|state| state.mountpoint.as_path())
            .ok_or_else(|| error("E_NOT_MOUNTED", format!("volume not mounted: {volume_id}")))
    }

    fn resolve_confined(&self, volume_id: &str, rel: &str) -> Result<PathBuf, HelperError> {
        let root = self.resolve_root(volume_id)?;
        validate_relative(rel).map_err(|_| error("E_INVALID_PATH", rel))?;
        let candidate = root.join(rel);
        if !candidate.exists() {
            return Err(error("E_NOT_FOUND", rel));
        }
        let canonical_root = fs::canonicalize(root)
            .map_err(|io| error("E_IO", format!("failed to resolve mount point: {io}")))?;
        let canonical = fs::canonicalize(&candidate)
            .map_err(|io| error("E_IO", format!("failed to resolve path: {io}")))?;
        if !canonical.starts_with(&canonical_root) {
            return Err(error("E_PATH_ESCAPE", rel));
        }
        Ok(canonical)
    }

    pub fn handle(&mut self, request: HelperRequest) -> Result<HelperPayload, HelperError> {
        match request {
            HelperRequest::Hello => Ok(HelperPayload::Ready { protocol_version: PROTOCOL_VERSION }),
            HelperRequest::ListDevices => self
                .system
                .list_devices()
                .map(|devices| HelperPayload::Devices { devices })
                .map_err(|message| error("E_IO", message)),
            HelperRequest::Mount { volume_id, device_path, read_only } => {
                if !valid_volume_id(&volume_id) {
                    return Err(error("E_INVALID_VOLUME_ID", volume_id));
                }
                if !valid_device_path(&device_path) {
                    return Err(error("E_INVALID_DEVICE", device_path));
                }
                if self.system.is_system_disk(&device_path) {
                    return Err(error("E_SYSTEM_DISK", "the device contains the host system"));
                }
                if self.mounts.contains_key(&volume_id) {
                    return Err(error("E_ALREADY_MOUNTED", volume_id));
                }
                let mountpoint = self.mount_root.join(&volume_id);
                fs::create_dir_all(&mountpoint)
                    .map_err(|io| error("E_IO", format!("failed to create mount point: {io}")))?;
                if let Err(message) = self.system.mount(&device_path, &mountpoint, read_only) {
                    let _ = fs::remove_dir(&mountpoint);
                    return Err(error("E_MOUNT", message));
                }
                let mountpoint_text = mountpoint.to_string_lossy().into_owned();
                self.mounts.insert(volume_id.clone(), MountState { mountpoint });
                Ok(HelperPayload::Mounted {
                    volume_id,
                    mountpoint: mountpoint_text,
                    read_only,
                })
            }
            HelperRequest::Unmount { volume_id } => {
                let state = self
                    .mounts
                    .remove(&volume_id)
                    .ok_or_else(|| error("E_NOT_MOUNTED", volume_id.clone()))?;
                self.system
                    .unmount(&state.mountpoint)
                    .map_err(|message| error("E_UNMOUNT", message))?;
                let _ = fs::remove_dir(&state.mountpoint);
                Ok(HelperPayload::Empty)
            }
            HelperRequest::ListDir { volume_id, path } => {
                let target = self.resolve_confined(&volume_id, &path)?;
                let base = if path.trim_matches('/').is_empty() {
                    volume_id.clone()
                } else {
                    format!("{volume_id}/{}", path.trim_matches('/'))
                };
                let mut entries = Vec::new();
                let read_dir = fs::read_dir(&target)
                    .map_err(|io| error("E_IO", format!("failed to read directory: {io}")))?;
                for entry in read_dir {
                    let entry = entry.map_err(|io| error("E_IO", io.to_string()))?;
                    let metadata = entry.metadata().map_err(|io| error("E_IO", io.to_string()))?;
                    let name = entry.file_name().to_string_lossy().into_owned();
                    let kind = kind_of(entry.file_type().map_err(|io| error("E_IO", io.to_string()))?);
                    let size = if kind == EntryKind::File { metadata.len() } else { 0 };
                    entries.push(FsEntry {
                        path: format!("{base}/{name}"),
                        name,
                        kind,
                        size,
                    });
                }
                entries.sort_by(|a, b| a.name.cmp(&b.name));
                Ok(HelperPayload::Dir { entries })
            }
            HelperRequest::Stat { volume_id, path } => {
                let target = self.resolve_confined(&volume_id, &path)?;
                let metadata = fs::metadata(&target)
                    .map_err(|io| error("E_IO", format!("failed to get metadata: {io}")))?;
                let name = target
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let kind = kind_of(metadata.file_type());
                let virtual_path = if path.trim_matches('/').is_empty() {
                    volume_id
                } else {
                    format!("{volume_id}/{}", path.trim_matches('/'))
                };
                Ok(HelperPayload::Entry {
                    entry: FsEntry {
                        path: virtual_path,
                        name,
                        kind,
                        size: if metadata.is_file() { metadata.len() } else { 0 },
                    },
                })
            }
            HelperRequest::ReadFile { volume_id, path } => {
                let target = self.resolve_confined(&volume_id, &path)?;
                let bytes = fs::read(&target)
                    .map_err(|io| error("E_IO", format!("failed to read file: {io}")))?;
                Ok(HelperPayload::File { data_base64: STANDARD.encode(bytes) })
            }
            HelperRequest::HashFile { volume_id, path } => {
                let target = self.resolve_confined(&volume_id, &path)?;
                let mut file = File::open(&target)
                    .map_err(|io| error("E_IO", format!("failed to open file: {io}")))?;
                let mut crc = crc32fast::Hasher::new();
                let mut md5 = md5::Md5::new();
                let mut sha1 = Sha1::new();
                let mut buffer = [0u8; 64 * 1024];
                loop {
                    let read = file
                        .read(&mut buffer)
                        .map_err(|io| error("E_IO", format!("read error: {io}")))?;
                    if read == 0 {
                        break;
                    }
                    crc.update(&buffer[..read]);
                    md5.update(&buffer[..read]);
                    sha1.update(&buffer[..read]);
                }
                Ok(HelperPayload::Hashes {
                    hashes: FileHashes {
                        crc32: format!("{:08x}", crc.finalize()),
                        md5: to_hex(&md5.finalize()),
                        sha1: to_hex(&sha1.finalize()),
                    },
                })
            }
        }
    }
}
```

- [ ] **Step 5: Implement `src-helper/src/main.rs`**

```rust
mod session;
mod system;

use r36_ipc::{
    HelperError, HelperReply, RequestEnvelope, ResponseEnvelope,
};
use session::Session;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use system::LinuxSystem;

fn main() {
    if std::env::args().nth(1).as_deref() != Some("serve") {
        eprintln!("usage: r36tools-helper serve");
        std::process::exit(2);
    }
    let uid = std::env::var("PKEXEC_UID").unwrap_or_else(|_| "0".into());
    let mount_root = PathBuf::from(format!("/run/r36tools/{uid}"));
    let mut session = Session::new(LinuxSystem, mount_root);
    let stdin = io::stdin();
    let mut stdout = io::stdout().lock();
    for line in stdin.lock().lines() {
        let line = match line {
            Ok(line) if !line.trim().is_empty() => line,
            _ => break,
        };
        let response = match serde_json::from_str::<RequestEnvelope>(&line) {
            Ok(envelope) => ResponseEnvelope {
                id: envelope.id,
                reply: match session.handle(envelope.request) {
                    Ok(payload) => HelperReply::Ok(payload),
                    Err(error) => HelperReply::Err(error),
                },
            },
            Err(parse_error) => ResponseEnvelope {
                id: 0,
                reply: HelperReply::Err(HelperError::new(
                    "E_PROTOCOL",
                    parse_error.to_string(),
                )),
            },
        };
        let encoded = match serde_json::to_string(&response) {
            Ok(encoded) => encoded,
            Err(_) => continue,
        };
        if writeln!(stdout, "{encoded}").is_err() || stdout.flush().is_err() {
            break;
        }
    }
}
```

- [ ] **Step 6: Run the helper tests and verify they pass**

Run: `cargo test -p r36tools-helper`
Expected: PASS (3 session/confinement tests).

- [ ] **Step 7: Verify the binary builds**

Run: `cargo build -p r36tools-helper`
Expected: clean build and binary at `target/debug/r36tools-helper`.

- [ ] **Step 8: Commit**

```bash
git add Cargo.toml Cargo.lock src-helper
git commit -m "feat(helper): add privileged JSON-lines helper with confined FS access"
```

## Task 6: Tauri integration and detection/scanning UI

**Files:**
- Modify: `src-tauri/Cargo.toml`
- Create: `src-tauri/src/commands.rs`
- Modify: `src-tauri/src/lib.rs`
- Modify: `index.html`, `src/main.ts`, `src/styles.css`
- Modify: `README.md`

**Interfaces:**
- Consumes: `r36_core::{fs::{SdFs, VolumeView}, library::LibraryInventory, model::*, profile::{detect_profile, load_builtin_profiles}, scanner::scan_library}`, `r36_ipc::{HelperClient, HelperFs}`.
- Produces: Tauri commands `list_devices() -> Result<Vec<DeviceInfo>, String>` and `scan_device(device_path: String) -> Result<ScanReport, String>`; `ScanReport` serializable for the frontend.

- [ ] **Step 1: Write the failing test/check**

Add to `src-tauri/Cargo.toml` under `[dependencies]`:

```toml
r36-core = { path = "../crates/r36-core" }
r36-ipc = { path = "../crates/r36-ipc" }
```

Create `src-tauri/src/commands.rs` with this test at the end (no implementation yet):

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_report_serializes_profile_and_inventory() {
        let report = ScanReport {
            device: DeviceInfo {
                path: "/dev/sdb".into(),
                model: "Fake".into(),
                size_bytes: 10,
                removable: true,
                transport: Some("usb".into()),
                partitions: vec![],
            },
            profile_id: "arkos".into(),
            profile_name: "ArkOS".into(),
            confidence: 4,
            volume_id: "p0".into(),
            volumes: vec![],
            inventory: LibraryInventory {
                profile_id: "arkos".into(),
                systems: vec![],
                bios: vec![],
                emulators: vec![],
                warnings: vec![],
            },
            warnings: vec![],
        };
        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(json["profile_id"], "arkos");
        assert_eq!(json["inventory"]["profile_id"], "arkos");
    }
}
```

- [ ] **Step 2: Run the check and verify it fails**

Run: `cargo test -p r36tools --lib scan_report_serializes`
Expected: FAIL because `ScanReport`, `commands` and their imports do not exist yet.

- [ ] **Step 3: Implement `src-tauri/src/commands.rs`**

Place above the tests module:

```rust
use r36_core::fs::{SdFs, VolumeView};
use r36_core::library::LibraryInventory;
use r36_core::model::{DeviceInfo, VolumeInfo};
use r36_core::profile::{detect_profile, load_builtin_profiles};
use r36_core::scanner::scan_library;
use r36_ipc::{HelperClient, HelperFs};
use serde::Serialize;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

#[derive(Debug, Clone, Serialize)]
pub struct ScanReport {
    pub device: DeviceInfo,
    pub profile_id: String,
    pub profile_name: String,
    pub confidence: u32,
    pub volume_id: String,
    pub volumes: Vec<VolumeInfo>,
    pub inventory: LibraryInventory,
    pub warnings: Vec<String>,
}

fn error_text(error: impl std::fmt::Display) -> String {
    error.to_string()
}

#[tauri::command]
pub async fn list_devices() -> Result<Vec<DeviceInfo>, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let mut client = HelperClient::spawn_pkexec().map_err(error_text)?;
        client.list_devices().map_err(error_text)
    })
    .await
    .map_err(error_text)?
}

#[tauri::command]
pub async fn scan_device(device_path: String) -> Result<ScanReport, String> {
    tauri::async_runtime::spawn_blocking(move || scan_device_blocking(device_path))
        .await
        .map_err(error_text)?
}

fn scan_device_blocking(device_path: String) -> Result<ScanReport, String> {
    let mut client = HelperClient::spawn_pkexec().map_err(error_text)?;
    let devices = client.list_devices().map_err(error_text)?;
    let device = devices
        .into_iter()
        .find(|device| device.path == device_path)
        .ok_or_else(|| "device not found".to_string())?;
    if device.partitions.is_empty() {
        return Err("the device has no partitions".to_string());
    }

    let mut mounted_ids = Vec::new();
    let mut volumes = Vec::new();
    let mut warnings = Vec::new();
    for (index, partition) in device.partitions.iter().enumerate() {
        let volume_id = format!("p{index}");
        match client.mount(&volume_id, &partition.path, true) {
            Ok(()) => {
                mounted_ids.push(volume_id.clone());
                volumes.push(VolumeInfo {
                    id: volume_id,
                    label: partition.label.clone(),
                    fs_type: partition.fs_type.clone(),
                    total_bytes: partition.size_bytes,
                    read_only: true,
                });
            }
            Err(error) => warnings.push(format!(
                "Could not mount {}: {error}",
                partition.path
            )),
        }
    }
    if volumes.is_empty() {
        return Err("could not mount any SD partition".to_string());
    }

    let fs = Arc::new(HelperFs::new(client));
    let views: Vec<VolumeView> = volumes
        .iter()
        .cloned()
        .map(|volume| VolumeView { volume, fs: fs.clone() as Arc<dyn SdFs> })
        .collect();
    let profiles = load_builtin_profiles();

    let result = (|| -> Result<ScanReport, String> {
        let detection = detect_profile(&views, &profiles)
            .ok_or_else(|| "no supported OS recognized on the SD card".to_string())?;
        let cancel = AtomicBool::new(false);
        let inventory = scan_library(
            fs.as_ref(),
            &detection.profile,
            &detection.volume_id,
            &cancel,
            &mut |_| {},
        )
        .map_err(error_text)?;
        Ok(ScanReport {
            device: device.clone(),
            profile_id: detection.profile.id.clone(),
            profile_name: detection.profile.name.clone(),
            confidence: detection.score,
            volume_id: detection.volume_id.clone(),
            volumes: volumes.clone(),
            inventory,
            warnings: warnings.clone(),
        })
    })();

    for volume_id in mounted_ids {
        let _ = fs.unmount(&volume_id);
    }
    result
}
```

Replace `src-tauri/src/lib.rs` with:

```rust
mod commands;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .invoke_handler(tauri::generate_handler![
            commands::list_devices,
            commands::scan_device
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
```

- [ ] **Step 4: Run the test and verify it passes**

Run: `cargo test -p r36tools --lib`
Expected: PASS (1 test), with `dist/` already generated by the scaffold (`npm run build` if needed).

- [ ] **Step 5: Partial commit**

```bash
git add src-tauri/Cargo.toml src-tauri/src
git commit -m "feat(app): wire Tauri commands to helper and scanner"
```

- [ ] **Step 6: Replace the demo UI with the detection and scanning view**

`index.html`:

```html
<!doctype html>
<html lang="en">
  <head>
    <meta charset="UTF-8" />
    <link rel="stylesheet" href="/src/styles.css" />
    <meta name="viewport" content="width=device-width, initial-scale=1.0" />
    <title>R36Tools</title>
    <script type="module" src="/src/main.ts" defer></script>
  </head>
  <body>
    <main class="app">
      <header>
        <h1>R36Tools</h1>
        <p class="subtitle">SD card and ROM library manager for R36 consoles</p>
      </header>

      <section class="panel">
        <div class="row">
          <h2>Devices</h2>
          <button id="refresh-btn" type="button">Find SD</button>
        </div>
        <p id="status" class="status"></p>
        <div id="devices" class="devices"></div>
      </section>

      <section class="panel hidden" id="report-panel">
        <h2 id="report-title"></h2>
        <div id="report-warnings" class="warnings"></div>
        <div id="systems"></div>
        <h3>BIOS</h3>
        <ul id="bios-list"></ul>
        <h3>Configured emulators</h3>
        <ul id="emulators-list"></ul>
      </section>
    </main>
  </body>
</html>
```

`src/main.ts`:

```ts
import { invoke } from "@tauri-apps/api/core";

interface PartitionInfo {
  path: string;
  name: string;
  size_bytes: number;
  fs_type: string | null;
  label: string | null;
  uuid: string | null;
  mountpoint: string | null;
}

interface DeviceInfo {
  path: string;
  model: string;
  size_bytes: number;
  removable: boolean;
  transport: string | null;
  partitions: PartitionInfo[];
}

interface VolumeInfo {
  id: string;
  label: string | null;
  fs_type: string | null;
  total_bytes: number;
  read_only: boolean;
}

interface RomEntry {
  primary_path: string;
  title: string;
  files: string[];
  format: string;
  size_bytes: number;
  incomplete: boolean;
}

interface SystemInventory {
  system_id: string;
  name: string;
  roms: RomEntry[];
}

interface BiosStatus {
  file: string;
  present: boolean;
  found_path: string | null;
  required_by: string[];
}

interface ConfiguredEmulator {
  system_id: string;
  path: string;
  command: string;
}

interface LibraryInventory {
  profile_id: string;
  systems: SystemInventory[];
  bios: BiosStatus[];
  emulators: ConfiguredEmulator[];
  warnings: string[];
}

interface ScanReport {
  device: DeviceInfo;
  profile_id: string;
  profile_name: string;
  confidence: number;
  volume_id: string;
  volumes: VolumeInfo[];
  inventory: LibraryInventory;
  warnings: string[];
}

const statusEl = document.querySelector<HTMLParagraphElement>("#status")!;
const devicesEl = document.querySelector<HTMLDivElement>("#devices")!;
const refreshBtn = document.querySelector<HTMLButtonElement>("#refresh-btn")!;
const reportPanel = document.querySelector<HTMLElement>("#report-panel")!;
const reportTitle = document.querySelector<HTMLHeadingElement>("#report-title")!;
const reportWarnings = document.querySelector<HTMLDivElement>("#report-warnings")!;
const systemsEl = document.querySelector<HTMLDivElement>("#systems")!;
const biosList = document.querySelector<HTMLUListElement>("#bios-list")!;
const emulatorsList = document.querySelector<HTMLUListElement>("#emulators-list")!;

let busy = false;

function el<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  className?: string,
  text?: string,
): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text !== undefined) node.textContent = text;
  return node;
}

function formatBytes(bytes: number): string {
  const units = ["B", "KB", "MB", "GB", "TB"];
  let value = bytes;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  return `${value.toFixed(unit === 0 ? 0 : 1)} ${units[unit]}`;
}

function setStatus(message: string, isError = false): void {
  statusEl.textContent = message;
  statusEl.classList.toggle("error", isError);
}

function setBusy(value: boolean): void {
  busy = value;
  refreshBtn.disabled = value;
  devicesEl.querySelectorAll<HTMLButtonElement>("button").forEach((button) => {
    button.disabled = value;
  });
}

function renderDevices(devices: DeviceInfo[]): void {
  devicesEl.replaceChildren();
  if (devices.length === 0) {
    devicesEl.append(el("p", "muted", "No block devices found."));
    return;
  }
  for (const device of devices) {
    const card = el("div", "device-card");
    const title = el("strong", undefined, device.model || "Removable device");
    const meta = el(
      "span",
      "muted",
      `${device.path} · ${formatBytes(device.size_bytes)} · ${device.partitions.length} partition(s)`,
    );
    const button = el("button", undefined, "Scan");
    button.type = "button";
    button.disabled = busy || device.partitions.length === 0;
    button.addEventListener("click", () => {
      void scanDevice(device);
    });
    card.append(title, meta, button);
    devicesEl.append(card);
  }
}

async function loadDevices(): Promise<void> {
  if (busy) return;
  setBusy(true);
  setStatus("Requesting permissions and listing devices…");
  try {
    const devices = await invoke<DeviceInfo[]>("list_devices");
    renderDevices(devices);
    setStatus("Select an SD card and click Scan.");
  } catch (error) {
    setStatus(`Error listing devices: ${String(error)}`, true);
  } finally {
    setBusy(false);
  }
}

async function scanDevice(device: DeviceInfo): Promise<void> {
  if (busy) return;
  setBusy(true);
  setStatus(`Mounting and scanning ${device.path} in read-only mode…`);
  try {
    const report = await invoke<ScanReport>("scan_device", {
      devicePath: device.path,
    });
    renderReport(report);
    setStatus("Scan completed (read-only).");
  } catch (error) {
    setStatus(`Error scanning: ${String(error)}`, true);
  } finally {
    setBusy(false);
  }
}

function renderReport(report: ScanReport): void {
  reportPanel.classList.remove("hidden");
  reportTitle.textContent = `${report.profile_name} detected on ${report.device.path} (confidence ${report.confidence})`;
  reportWarnings.replaceChildren();
  const warnings = [...report.warnings, ...report.inventory.warnings];
  for (const warning of warnings) {
    reportWarnings.append(el("p", "warning", warning));
  }

  systemsEl.replaceChildren();
  for (const system of report.inventory.systems) {
    const card = el("article", "system-card");
    card.append(el("h3", undefined, `${system.name} (${system.roms.length} ROMs)`));
    if (system.roms.length === 0) {
      card.append(el("p", "muted", "No ROMs detected."));
    } else {
      const list = el("ul", "rom-list");
      for (const rom of system.roms) {
        const item = el("li");
        const label = `${rom.title} · ${rom.format} · ${formatBytes(rom.size_bytes)}`;
        item.append(el("span", undefined, label));
        if (rom.incomplete) {
          item.append(el("span", "badge", "incomplete"));
        }
        item.title = rom.files.join("\n");
        list.append(item);
      }
      card.append(list);
    }
    systemsEl.append(card);
  }

  biosList.replaceChildren();
  if (report.inventory.bios.length === 0) {
    biosList.append(el("li", "muted", "No BIOS required by the profile."));
  }
  for (const bios of report.inventory.bios) {
    const item = el("li");
    item.append(
      el(
        "span",
        bios.present ? "ok" : "missing",
        bios.present ? "✓" : "✗",
      ),
      el(
        "span",
        undefined,
        ` ${bios.file} — ${bios.present ? "present" : "missing"} (${bios.required_by.join(", ")})`,
      ),
    );
    biosList.append(item);
  }

  emulatorsList.replaceChildren();
  if (report.inventory.emulators.length === 0) {
    emulatorsList.append(el("li", "muted", "No es_systems.cfg detected."));
  }
  for (const emulator of report.inventory.emulators) {
    emulatorsList.append(
      el("li", undefined, `${emulator.system_id}: ${emulator.command}`),
    );
  }
}

refreshBtn.addEventListener("click", () => {
  void loadDevices();
});
```

`src/styles.css`:

```css
:root {
  font-family: system-ui, -apple-system, "Segoe UI", sans-serif;
  color: #e7ecf3;
  background: #10141b;
  font-synthesis: none;
}

* { box-sizing: border-box; }

body { margin: 0; }

.app {
  max-width: 1000px;
  margin: 0 auto;
  padding: 2rem 1.25rem 4rem;
}

h1 { margin: 0; font-size: 2rem; }
h2 { margin: 0 0 0.75rem; font-size: 1.25rem; }
h3 { margin: 1.25rem 0 0.5rem; font-size: 1rem; }

.subtitle, .muted { color: #8b98aa; }
.row { display: flex; align-items: center; justify-content: space-between; gap: 1rem; }

.panel {
  margin-top: 1.5rem;
  padding: 1.25rem;
  background: #171d27;
  border: 1px solid #283244;
  border-radius: 10px;
}

.hidden { display: none; }

button {
  padding: 0.5rem 0.9rem;
  border: 1px solid #3b82f6;
  border-radius: 6px;
  background: #2563eb;
  color: white;
  font-weight: 600;
  cursor: pointer;
}
button:disabled { opacity: 0.45; cursor: not-allowed; }

.status { min-height: 1.5rem; }
.status.error { color: #f87171; }

.devices { display: grid; gap: 0.75rem; }
.device-card {
  display: flex;
  align-items: center;
  gap: 1rem;
  padding: 0.75rem;
  border: 1px solid #283244;
  border-radius: 8px;
  background: #121821;
}
.device-card .muted { flex: 1; font-size: 0.875rem; }

.warnings { display: grid; gap: 0.25rem; }
.warning { margin: 0; padding: 0.5rem 0.75rem; border-radius: 6px; background: #3a2a12; color: #fbbf24; }

.system-card { margin-top: 1rem; padding: 0.75rem; border: 1px solid #283244; border-radius: 8px; }
.rom-list { margin: 0; padding-left: 1.25rem; display: grid; gap: 0.35rem; }
.badge { margin-left: 0.5rem; padding: 0.1rem 0.4rem; border-radius: 4px; background: #7f1d1d; color: #fecaca; font-size: 0.75rem; }
.ok { color: #4ade80; }
.missing { color: #f87171; }
ul { padding-left: 1.25rem; }
```

- [ ] **Step 7: Build the frontend and verify**

Run: `npm run build`
Expected: clean Vite build with no TypeScript errors.

- [ ] **Step 8: Update the README**

Replace `README.md` to document the workspace and the commands for this phase:

````markdown
# R36Tools

Linux desktop application to manage SD cards for R36-family consoles
(R36S, R36H, R36 Max and RK3326 clones), built with **Rust** and **Tauri 2**.

Current state: SD detection, OS identification (ArkOS, EmuELEC, muOS, Batocera,
Knulli) and read-only inventory of ROMs, BIOS and emulators.

## Requirements

- Rust and Cargo
- Node.js and npm
- Tauri 2 dependencies for Linux (GTK 3, WebKitGTK 4.1)
- `pkexec`, `lsblk`, `findmnt`, `mount`/`umount` (util-linux)

## Structure

- `crates/r36-core` — domain, OS profiles, scanning and parsers.
- `crates/r36-ipc` — JSON-lines protocol and helper client.
- `src-helper` — `r36tools-helper` binary (runs as root via `pkexec`).
- `src-tauri` — Tauri commands and app configuration.
- `src` — TypeScript/Vite interface.
- `.docs/specs` and `.docs/plans` — specification and implementation plans.

## Development

```bash
npm install
npm run build
cargo test --workspace
cargo build -p r36tools-helper
cargo build --workspace
npm run tauri dev
```

The helper is located through the `R36TOOLS_HELPER` variable or as a sibling binary of the
app; in development, build `cargo build -p r36tools-helper` and export its path if needed:

```bash
export R36TOOLS_HELPER="$PWD/target/debug/r36tools-helper"
npm run tauri dev
```
````

- [ ] **Step 9: Final verification and commit**

Run: `cargo test --workspace && cargo build -p r36tools-helper && npm run build`
Expected: all tests pass (core, ipc, helper and app) and the frontend builds.

Run: `cargo check --workspace`
Expected: no blocking errors or warnings.

Manual verification note (does not block automation): with a real SD card connected,
run `npm run tauri dev`, click "Find SD", authorize `pkexec`, select the SD card and check
that the detected OS, systems with their ROMs, BIOS status and `es_systems.cfg` emulators
are shown. The SD card must not be mounted in write mode.

```bash
git add index.html src README.md src-tauri
git commit -m "feat(app): add SD scan UI and detection workflow"
```

## Plan coverage verification

- FR-01 SD selection: Tasks 5/6 (`list_devices`, `scan_device`, device UI).
- FR-02 OS detection: Task 3 (`load_builtin_profiles`, `detect_profile`).
- FR-03 ROM and multi-file inventory: Task 4 (`scan_library`, CUE/GDI/M3U grouping).
- FR-04 BIOS status: Task 4 (`scan_bios`) and Task 6 UI.
- FR-05 configured emulators: Task 4 (`scan_emulators`) and Task 6 UI.
- FR-06 progress and cancellation: Task 4 (`on_progress` callback and `AtomicBool`) exposed
  in the core; streaming progress rendering in the UI is left for the full
  operations/views plan (FR-16) without affecting the read-only scan.
- Helper security (typed operations only, confinement, host system disk rejection):
  Task 5B with tests.

## Risks and notes for the implementer

- The markers and paths in the five TOML profiles are the initial configuration validated
  against fixtures; when testing with real SD cards, only the profile TOML may need
  adjustment if a path differs, without touching code.
- `HelperClient::spawn_pkexec` requires `pkexec` and an active polkit authentication agent
  on the desktop. For manual developer runs, `R36TOOLS_HELPER` may point to the built
  binary; elevation is still requested through `pkexec`.
- The helper tests use `FakeSystem`, so they need neither root nor real devices. Real
  mounting is only checked during manual verification.
- If the system has no `dist/` before building `src-tauri`, run `npm run build`.

