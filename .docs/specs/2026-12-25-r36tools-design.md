# R36Tools — Requirements and Design Specification

- **Date:** 2026-12-25
- **Status:** Approved for planning
- **Application:** R36Tools
- **Stack:** Rust + Tauri 2, TypeScript frontend (Vite)
- **Host platform:** Desktop Linux

## 1. Vision

R36Tools is a desktop application for Linux that manages the SD cards of R36-family
handheld consoles (R36S, R36H, R36 Max and RK3326-compatible clones) from a PC: it
inspects and organizes ROM, BIOS, emulator and metadata libraries and — in a second
phase — detects, backs up, restores, creates and flashes the SD cards and their
operating systems.

The application does not run games or emulate consoles. Its value is offering a safe,
reproducible and understandable alternative to manually editing folders and devices.

## 2. Goals and success criteria

- Manage ROM libraries without data loss and with reversible operations whenever possible.
- Reliably detect the operating system and structure of each supported SD card.
- Automate repetitive tasks (DAT-based renaming, multi-disc grouping, metadata) while
  always showing a preview before modifying files.
- Isolate every privileged operation in a minimal helper that never accepts arbitrary
  commands.
- Distribute the application as RPM, DEB and AppImage packages for Linux.

## 3. Scope

### 3.1 Platform and devices

- **Host:** Desktop Linux only.
- **Target consoles:** R36 family with RK3326 (R36S, R36H, R36 Max and compatible clones).
- **Supported operating systems:** ArkOS, EmuELEC, muOS, Batocera and Knulli.
- **OS image formats for phase 2:** local `.img`, `.img.gz` and `.img.xz` files.

### 3.2 Phase 1 — ROM library (MVP)

Includes SD and OS detection, ROM/BIOS/emulator inventory, adding ROMs, deletion to a
recoverable trash folder, DAT-based renaming, multi-disc grouping into `.m3u`, optional
`.chd` conversion, ScreenScraper metadata and writing `gamelist.xml`.

### 3.3 Phase 2 — SD and operating system management

Includes device and partition details, installed OS detection, full image-based
backup/restore, lightweight data backup, creating/flashing an SD card from a local image,
post-write verification and factory reset.

### 3.4 Out of scope

- Windows and macOS.
- Running games or emulation.
- Automatically downloading operating system images.
- Cloud synchronization.
- Consoles from other families or architectures.
- Partition modification or automatic resizing after flashing.
- Signing, building or developing custom operating systems.

## 4. Architecture decisions

A **modular Rust core with a minimal privileged helper** is adopted, discarding business
logic in TypeScript or a separate CLI engine.

### 4.1 Workspace structure

- **`crates/r36-core`** — Tauri-independent domain: models, OS profiles, scanning,
  `gamelist.xml` and DAT parsers, ScreenScraper client with cache, operation planner and
  executor, trash, history, `chdman` adapter and system abstractions (filesystem,
  processes, clock, HTTP transport) that can be replaced in tests.
- **`crates/r36-ipc`** — typed contract between the application and the helper: requests,
  responses, errors, progress and confirmation tokens.
- **`src-tauri/`** — thin Tauri 2 layer: commands that delegate to the core, progress
  events toward the UI and window management. It contains no business rules.
- **`src-helper/`** — `r36tools-helper` binary, run as root only through `pkexec`/polkit.
- **`src/`** — TypeScript frontend: views, UI state and calls to the Tauri commands.

### 4.2 Declarative OS profiles

Each OS (ArkOS, EmuELEC, muOS, Batocera, Knulli) is defined as versioned data, not
scattered code. A profile describes:

- Detection markers and confidence rules.
- ROM folders per system, system identifiers and accepted extensions.
- EmulationStation and emulator configuration paths.
- Required BIOS files per system (names and expected locations).
- `gamelist.xml` path and schema, image/video folders and media conventions.
- Per-system multi-disc rules (disc extensions, `.m3u` format, CHD eligibility).

Adding or fixing a profile must not require changes to core logic.

### 4.3 Privileged helper and security model

The interface never runs as root and never invokes a privileged shell.

- The helper accepts only typed operations:
  - List block devices and partitions.
  - Mount and unmount a specific partition under an application-controlled mount point
    (`/run/r36tools/<id>`).
  - File operations confined to that mount root (read, create, rename, move, delete,
    write) required by the planned actions.
  - In phase 2: read/write images on a validated device.
- Every request revalidates device identity (path, size, partitions and available sysfs
  attributes) against the state used to plan the operation.
- The helper always rejects disks containing the host system or disks not explicitly
  selected by the user.
- Destructive writes require a confirmation token issued after previewing the plan and
  with an expiration time.
- Paths are validated and normalized; traversal, symlinks escaping the mount and
  unrecognized arguments are rejected.
- Errors are returned structurally and never interpreted as commands.
- A polkit policy and confinement tests are included.

### 4.4 Local storage

- **Configuration:** `~/.config/r36tools/` (preferences, selected profiles, DAT and
  `chdman` paths).
- **Data:** SQLite with migrations at `~/.local/share/r36tools/r36tools.db` for metadata
  cache, known devices, library index and operation history.
- **Media cache:** `~/.cache/r36tools/`.
- **ScreenScraper credentials:** in the system keyring (Secret Service). If the keyring is
  unavailable, credentials are requested per session and never persisted to disk.
- **Trash:** `.r36tools/trash/` on the same SD card, with original path metadata next to
  each item so it can be restored even from another computer. A trashed item includes its
  ROM files and associated multimedia files (such as images referenced by its
  `gamelist.xml` entry).

### 4.5 Consistency and concurrency

- Every operation that modifies the SD card is planned before execution. The plan lists
  changes, collisions, required space and affected items.
- Operations execute atomically whenever the filesystem allows it: copy to temporary +
  rename, CHD conversion to temporary + confirmed replacement. Deletions are implemented
  as an atomic rename to the trash folder.
- Write operations are serialized per device. Read-only scans can progress per system
  without blocking the interface.
- History records the information needed to undo; if files or the device changed since
  then, the app rejects the undo with an explanation.
- Cancelling an operation leaves the SD card in a consistent state and removes incomplete
  temporary files.

## 5. Functional requirements — Phase 1

### 5.1 Detection and scanning

- **FR-01 SD selection:** the user can choose a mounted volume/partition or a detected
  removable device. The app shows model, capacity, partitions and mount points before
  continuing.
- **FR-02 OS detection:** the app identifies the most likely OS profile using structural
  markers and labels, shows the confidence level and allows the user to select or correct
  the profile manually. A doubtful profile requires confirmation before any write.
- **FR-03 Inventory:** for each profile system, ROMs, formats and sizes are listed.
  Multi-file formats (`cue+bin`, `gdi`, etc.) are treated as a single unit. Incomplete or
  unassigned ROMs are flagged as warnings.
- **FR-04 BIOS:** for each system, required BIOS files are reported as present, missing or
  unverifiable. BIOS files are never downloaded.
- **FR-05 Emulators:** the OS configuration is read to list configured emulators per
  system, the systems they cover and warnings when configuration or BIOS is missing for
  detected ROMs.
- **FR-06 Performance and progress:** scanning does not block the interface, reports
  progress and can be cancelled. Hash calculation runs in the background and is not
  required to display the basic inventory.

### 5.2 ROM operations

- **FR-07 Add ROMs:** file picker or drag and drop; system classification by extension
  and profile; duplicate detection by hash and name; preview with conflicts and required
  space; queue with progress and cancellation.
- **FR-08 Conflict resolution:** when names collide, the user explicitly chooses to skip,
  rename or replace. Nothing is overwritten by default.
- **FR-09 Delete:** moves the complete item (including all files of a multi-file ROM and
  all multimedia files associated with it, such as the images referenced by its
  `gamelist.xml` entry) to `.r36tools/trash`; never deletes partially. Restoring returns
  the ROM and its multimedia files together. Emptying the trash is an explicit action and
  permanently deletes them.
- **FR-10 Restore from trash:** returns items to their original path if available; reports
  conflicts if the path is occupied.
- **FR-11 DAT-based rename:** accepts No-Intro/Redump DAT files provided by the user;
  identifies ROMs by hash (prioritizing exact matches) and name as fallback; shows a
  preview with changes, unmatched items and collisions; executes atomic renames and
  allows undo.
- **FR-12 Multi-disc grouping:** detects multi-disc sets and generates or updates the
  corresponding `.m3u` with correct relative paths. Disc images are not modified.
- **FR-13 CHD conversion:** optional and available only if `chdman` is configured;
  converts to a temporary file, validates it and only then replaces according to the
  plan. Originals are kept or moved to trash only after explicit confirmation.
- **FR-14 ScreenScraper metadata:** allows configuring credentials; queries with rate
  limiting, local cache and retries; lets the user review doubtful matches; writes or
  updates `gamelist.xml` preserving existing user fields and values; downloads images/videos
  to the profile paths.
- **FR-15 History and undo:** records operations with date, device, plan and result; allows
  undoing operations marked as reversible and rejects those no longer applicable.

### 5.3 User experience

- **FR-16 Views:** home/SD summary, per-system library with filters and search, ROM detail
  panel, operation queue with progress, history/trash view and settings (credentials, DAT,
  `chdman` path, cache cleanup).
- **FR-17 Language:** the user interface is presented in English.
- **FR-18 Confirmations:** every destructive or bulk action shows its plan and requires
  confirmation; irreversible phase 2 actions require reinforced confirmation.

## 6. Functional requirements — Phase 2

- **FR-20 Device information:** model, capacity, partition table, filesystems, mount
  status and space usage.
- **FR-21 Installed OS detection:** identifies the OS and its version when detectable from
  partitions and system files, consistent with phase 1 profiles.
- **FR-22 Full backup:** creates a verifiable compressed image of the entire SD card with
  checksum calculation and progress; allows restoring it to a device with sufficient
  capacity with checksum verification.
- **FR-23 Lightweight data backup:** independently backs up and restores ROMs, save
  files, BIOS and configuration.
- **FR-24 Create/flash SD card from local image:** selects `.img`, `.img.gz` or `.img.xz`,
  validates integrity and checksum when provided, plans the write with size and target
  device, flashes with progress/cancellation and verifies afterwards by reading back.
- **FR-25 Factory reset:** offers two explicit variants: erase all partitions on the SD
  card leaving it ready for a clean installation, or directly flash a local image. Both
  require reinforced confirmation and are never applied to host system disks.
- **FR-26 Device protection:** the helper refuses to write if the device identity changes
  during the operation, if there is not enough space, if the image is invalid or if the
  target is a host system disk.

## 7. Data model

- **SD device:** identifier, path, model, capacity, partitions, filesystems, mount points,
  identity fingerprint and status.
- **Detected OS profile:** OS identifier, optional version, confidence and origin
  (automatic or manual).
- **System:** identifier, ROM folder, accepted extensions, configured emulators and
  required BIOS files.
- **ROM:** identifier, system, files that compose it, format, size, hashes and DAT match
  result.
- **Metadata:** game fields, associated media, origin of each field (user or provider) and
  synchronization status with `gamelist.xml`.
- **Operation:** identifier, type, device, plan, state, progress, result, date and undo
  data.
- **Trash entry:** original path, trash path, associated multimedia paths, associated
  operation and date.

## 8. Error handling and edge cases

- SD card disconnected or unmounted during an operation: abort safely, record the partial
  state, clean up temporary files and do not mark the operation as completed.
- Name collisions: resolved explicitly in the plan before writing.
- Incomplete or corrupt multi-file ROM: flagged and blocked from partial operations.
- Unrecognized or ambiguous OS profile: read-only mode until manual confirmation.
- No network, ScreenScraper error or limit reached: retries with exponential backoff;
  local operations do not depend on the network and the cache remains available.
- Missing `chdman` or conversion failure: the operation is disabled in the plan or rolled
  back by deleting only temporary files; originals remain intact.
- Insufficient space: detected during planning before modifying files.
- Undo not applicable due to later changes: rejected with an explanation.
- Host system disk selection: always rejected by the helper, even if the UI fails.
- Invalid or missing credentials: the app continues in local mode and requests credentials
  only when using ScreenScraper.

## 9. Testing strategy

- **Unit tests:** OS profiles, `gamelist.xml` and DAT parsers, hash calculation, multi-file
  format detection, `.m3u` generation, planner and conflict rules, ScreenScraper client
  with a simulated transport.
- **Fixture integration tests:** simulated SD trees for ArkOS, EmuELEC, muOS, Batocera and
  Knulli; verification of read-only scanning, plans, atomic execution, trash, restore,
  history and undo.
- **Helper security tests:** path confinement, traversal rejection, unauthorized devices,
  host system disks, invalid or expired tokens and malformed requests.
- **Images and devices:** loop-device and simulated image file tests for backup, restore,
  flashing and verification; manual tests with real SD cards.
- **Manual acceptance:** real SD card with ArkOS and another with EmuELEC for phase 1;
  real SD backup, restore and flashing operations for phase 2.

## 10. Acceptance criteria

### Phase 1

- Correctly detect all five OS profiles on their fixtures without modifying the SD card
  during scanning.
- The inventory matches the fixture, groups multi-file formats as one ROM and flags
  incomplete ones.
- Add, delete, restore, rename, group and convert are atomic, show a plan beforehand,
  allow safe cancellation and offer verifiable undo when applicable.
- The generated `gamelist.xml` is valid and preserves user fields; media is placed in the
  profile paths.
- History persists across restarts and does not allow undoing if the device or files no
  longer match.
- The helper rejects paths outside the mount, unauthorized devices, host system disks and
  requests without valid confirmation.
- Successful manual test with a real ArkOS SD card and another with EmuELEC.

### Phase 2

- Every flash validates checksum/integrity when available, shows a plan, verifies the write
  and rejects host system disks.
- A restored full backup reproduces an equivalent SD card verified by checksum.
- Lightweight backup restores ROMs, save files, BIOS and configuration.
- "Factory reset" leaves the SD card empty and ready for a clean installation, or installs
  the selected local image, always with reinforced confirmation.

## 11. Distribution

- **RPM**, **DEB** and **AppImage** packages generated with Tauri.
- The privileged helper is included in native packages together with its polkit policy; in
  the AppImage, the requirement to invoke it through `pkexec` is documented.
- The application is distributed for desktop Linux and requires no long-running services.
