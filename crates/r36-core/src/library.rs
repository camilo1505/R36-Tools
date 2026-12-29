use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use chrono::{SecondsFormat, Utc};

use crate::error::{CoreError, Result};
use crate::model::{LibraryInventory, RomEntry, RomFile, RomFormat, SystemInventory};

pub(crate) const ROM_EXTENSIONS: &[&str] = &[
    "zip", "7z", "rar", "nes", "sfc", "smc", "gb", "gbc", "gba", "n64", "z64", "v64", "nds", "3ds",
    "md", "gen", "smd", "bin", "pce", "cso", "iso", "chd", "pbp", "cdi", "cue", "gdi", "m3u",
    "img", "scummvm", "easyrpg", "wolf", "a26", "a52", "a78", "lnx", "ngp", "ngc", "ws", "wsc",
    "vb", "vec", "int", "col", "bas", "adf", "d64", "tap", "t64", "prg", "d81", "rom",
];

pub(crate) const SKIPPED_DIRS: &[&str] = &[
    "images",
    "downloaded_images",
    "media",
    "image",
    "screenshots",
    "videos",
    "manuals",
    "gamelists",
];

pub fn scan_library(root: &Path) -> Result<LibraryInventory> {
    if !root.is_dir() {
        return Err(CoreError::InvalidRoot(root.display().to_string()));
    }

    let mut top_entries: Vec<PathBuf> = Vec::new();
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || name.eq_ignore_ascii_case("bios") {
            continue;
        }
        if !entry.file_type()?.is_dir() {
            continue;
        }
        top_entries.push(entry.path());
    }
    top_entries.sort_by(|a, b| a.file_name().cmp(&b.file_name()));

    let mut systems = Vec::new();
    let mut warnings = Vec::new();
    let mut total_roms = 0usize;
    let mut total_size_bytes = 0u64;

    for system_dir in top_entries {
        let system_id = system_dir
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();

        let mut files = Vec::new();
        collect_system_files(&system_dir, &system_id, &mut files)?;
        if files.is_empty() {
            continue;
        }

        let (system, system_warnings) = build_system(root, &system_id, files)?;
        total_roms += system.rom_count;
        total_size_bytes += system.roms.iter().map(|rom| rom.size_bytes).sum::<u64>();
        warnings.extend(system_warnings);
        systems.push(system);
    }

    systems.sort_by(|a, b| a.system_id.cmp(&b.system_id));

    let name = root
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| root.to_string_lossy().into_owned());

    Ok(LibraryInventory {
        root: root.to_string_lossy().into_owned(),
        name,
        scanned_at: Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true),
        systems,
        total_roms,
        total_size_bytes,
        warnings,
    })
}

fn collect_system_files(dir: &Path, rel_dir: &str, out: &mut Vec<(String, u64)>) -> Result<()> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(dir)? {
        entries.push(entry?);
    }
    entries.sort_by(|a, b| a.file_name().cmp(&b.file_name()));

    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let file_type = entry.file_type()?;
        let rel_path = if rel_dir.is_empty() {
            name.clone()
        } else {
            format!("{rel_dir}/{name}")
        };

        if file_type.is_dir() {
            if SKIPPED_DIRS
                .iter()
                .any(|skipped| name.eq_ignore_ascii_case(skipped))
            {
                continue;
            }
            collect_system_files(&entry.path(), &rel_path, out)?;
        } else if file_type.is_file() && has_rom_extension(&rel_path) {
            let size = entry.metadata()?.len();
            out.push((rel_path, size));
        }
    }

    Ok(())
}

pub(crate) fn has_rom_extension(path: &str) -> bool {
    extension_lower(path)
        .map(|ext| ROM_EXTENSIONS.contains(&ext.as_str()))
        .unwrap_or(false)
}

pub(crate) fn extension_lower(path: &str) -> Option<String> {
    Path::new(path)
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
}

pub(crate) fn format_from_path(path: &str) -> RomFormat {
    match extension_lower(path).as_deref() {
        Some("cue") => RomFormat::CueBin,
        Some("gdi") => RomFormat::Gdi,
        Some("m3u") => RomFormat::M3u,
        Some("chd") => RomFormat::Chd,
        Some("iso") => RomFormat::Iso,
        Some("cso") => RomFormat::Cso,
        Some("pbp") => RomFormat::Pbp,
        _ => RomFormat::SingleFile,
    }
}

pub(crate) fn title_from_path(path: &str) -> String {
    Path::new(path)
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string())
}

pub(crate) fn display_name(system_id: &str) -> String {
    match system_id.to_ascii_lowercase().as_str() {
        "gba" => "Game Boy Advance",
        "gb" => "Game Boy",
        "gbc" => "Game Boy Color",
        "nes" => "Nintendo Entertainment System",
        "famicom" => "Famicom",
        "snes" => "Super Nintendo",
        "sfc" => "Super Famicom",
        "n64" => "Nintendo 64",
        "nds" => "Nintendo DS",
        "psp" => "PlayStation Portable",
        "psx" => "PlayStation",
        "megadrive" => "Mega Drive",
        "mastersystem" => "Master System",
        "gamegear" => "Game Gear",
        "gameandwatch" => "Game & Watch",
        "atari5200" => "Atari 5200",
        "atari7800" => "Atari 7800",
        "atarilynx" => "Atari Lynx",
        "cps1" => "CAPCOM CPS1",
        "cps2" => "CAPCOM CPS2",
        "cps3" => "CAPCOM CPS3",
        "dreamcast" => "Dreamcast",
        "mame" => "MAME",
        "neogeo" => "Neo Geo",
        "pcengine" => "PC Engine",
        "ngp" => "Neo Geo Pocket",
        "ngpc" => "Neo Geo Pocket Color",
        "scummvm" => "ScummVM",
        "easyrpg" => "EasyRPG",
        "wolf" => "Wolfenstein 3D",
        "genh" => "Genesis Hacks",
        _ => return system_id.to_string(),
    }
    .to_string()
}

fn build_system(
    root: &Path,
    system_id: &str,
    files: Vec<(String, u64)>,
) -> Result<(SystemInventory, Vec<String>)> {
    let sizes: HashMap<String, u64> = files.into_iter().collect();
    let mut candidates: Vec<String> = sizes.keys().cloned().collect();
    candidates.sort();

    let mut edges: HashMap<String, Vec<String>> = HashMap::new();
    for candidate in &candidates {
        let refs = parse_entry_references(root, candidate)?;
        let parent = parent_dir(candidate);
        let mut targets = Vec::new();
        for raw in refs {
            if let Some(resolved) = resolve_reference(parent, &raw) {
                if resolved != *candidate && sizes.contains_key(&resolved) {
                    targets.push(resolved);
                }
            }
        }
        targets.sort();
        targets.dedup();
        edges.insert(candidate.clone(), targets);
    }

    let roots = select_roots(&candidates, &edges);

    let mut entries_with_cycle: Vec<(RomEntry, bool)> = Vec::new();
    for primary_path in roots {
        let mut stack = Vec::new();
        let resolution = resolve_entry(root, &sizes, &primary_path, &mut stack)?;
        let cycle = resolution.cycle;
        let incomplete = resolution.incomplete;
        let size_bytes = resolution.files.iter().map(|file| file.size_bytes).sum();

        entries_with_cycle.push((
            RomEntry {
                id: primary_path.clone(),
                system_id: system_id.to_string(),
                title: title_from_path(&primary_path),
                format: format_from_path(&primary_path),
                primary_path,
                files: resolution.files,
                size_bytes,
                incomplete,
                missing_files: resolution.missing,
            },
            cycle,
        ));
    }

    entries_with_cycle.sort_by(|(a, _), (b, _)| {
        a.title
            .to_lowercase()
            .cmp(&b.title.to_lowercase())
            .then_with(|| a.primary_path.cmp(&b.primary_path))
    });

    let mut system_warnings = Vec::new();
    let mut warning_count = 0usize;
    for (rom, cycle) in &entries_with_cycle {
        if rom.incomplete {
            warning_count += 1;
            system_warnings.push(incomplete_warning(rom, *cycle));
        }
    }

    let roms: Vec<RomEntry> = entries_with_cycle.into_iter().map(|(rom, _)| rom).collect();

    let system = SystemInventory {
        system_id: system_id.to_string(),
        name: display_name(system_id),
        rom_count: roms.len(),
        warning_count,
        roms,
    };

    Ok((system, system_warnings))
}

fn incomplete_warning(rom: &RomEntry, cycle: bool) -> String {
    if !rom.missing_files.is_empty() {
        if cycle {
            format!(
                "Incomplete ROM: {} (missing: {}; cycle detected)",
                rom.primary_path,
                rom.missing_files.join(", ")
            )
        } else {
            format!(
                "Incomplete ROM: {} (missing: {})",
                rom.primary_path,
                rom.missing_files.join(", ")
            )
        }
    } else if cycle {
        format!("Incomplete ROM: {} (cycle detected)", rom.primary_path)
    } else {
        format!("Incomplete ROM: {} (incomplete)", rom.primary_path)
    }
}

fn select_roots(candidates: &[String], edges: &HashMap<String, Vec<String>>) -> Vec<String> {
    let mut indegree: HashMap<String, usize> = candidates
        .iter()
        .map(|candidate| (candidate.clone(), 0))
        .collect();
    for targets in edges.values() {
        for target in targets {
            if let Some(count) = indegree.get_mut(target) {
                *count += 1;
            }
        }
    }

    let mut covered: HashSet<String> = HashSet::new();
    let mut roots = Vec::new();

    for candidate in candidates {
        if indegree.get(candidate).copied().unwrap_or(0) == 0 && !covered.contains(candidate) {
            roots.push(candidate.clone());
            cover_reachable(candidate, edges, &mut covered);
        }
    }

    while covered.len() < candidates.len() {
        let chosen = candidates
            .iter()
            .find(|candidate| {
                !covered.contains(*candidate) && can_reach_self(candidate, edges, &covered)
            })
            .or_else(|| {
                candidates
                    .iter()
                    .find(|candidate| !covered.contains(*candidate))
            })
            .cloned();
        let Some(chosen) = chosen else {
            break;
        };
        roots.push(chosen.clone());
        cover_reachable(&chosen, edges, &mut covered);
    }

    roots.sort();
    roots
}

fn cover_reachable(
    start: &str,
    edges: &HashMap<String, Vec<String>>,
    covered: &mut HashSet<String>,
) {
    let mut stack = vec![start.to_string()];
    while let Some(node) = stack.pop() {
        if !covered.insert(node.clone()) {
            continue;
        }
        if let Some(targets) = edges.get(&node) {
            for target in targets {
                if !covered.contains(target) {
                    stack.push(target.clone());
                }
            }
        }
    }
}

fn can_reach_self(
    start: &str,
    edges: &HashMap<String, Vec<String>>,
    covered: &HashSet<String>,
) -> bool {
    let mut stack: Vec<&str> = Vec::new();
    if let Some(targets) = edges.get(start) {
        for target in targets {
            if !covered.contains(target) {
                stack.push(target.as_str());
            }
        }
    }
    let mut visited: HashSet<&str> = HashSet::new();
    while let Some(node) = stack.pop() {
        if node == start {
            return true;
        }
        if !visited.insert(node) {
            continue;
        }
        if let Some(targets) = edges.get(node) {
            for target in targets {
                if !covered.contains(target) {
                    stack.push(target.as_str());
                }
            }
        }
    }
    false
}

struct Resolution {
    files: Vec<RomFile>,
    missing: Vec<String>,
    incomplete: bool,
    cycle: bool,
    seen_files: HashSet<String>,
    seen_missing: HashSet<String>,
}

impl Resolution {
    fn new() -> Self {
        Self {
            files: Vec::new(),
            missing: Vec::new(),
            incomplete: false,
            cycle: false,
            seen_files: HashSet::new(),
            seen_missing: HashSet::new(),
        }
    }

    fn push_file(&mut self, path: String, size_bytes: u64) {
        if self.seen_files.insert(path.clone()) {
            self.files.push(RomFile { path, size_bytes });
        }
    }

    fn push_missing(&mut self, path: String) {
        if self.seen_missing.insert(path.clone()) {
            self.missing.push(path);
        }
    }

    fn merge(&mut self, child: Resolution) {
        for file in child.files {
            if self.seen_files.insert(file.path.clone()) {
                self.files.push(file);
            }
        }
        for missing in child.missing {
            if self.seen_missing.insert(missing.clone()) {
                self.missing.push(missing);
            }
        }
        self.incomplete |= child.incomplete;
        self.cycle |= child.cycle;
    }
}

fn resolve_entry(
    root: &Path,
    sizes: &HashMap<String, u64>,
    path: &str,
    stack: &mut Vec<String>,
) -> Result<Resolution> {
    let mut resolution = Resolution::new();
    let size = sizes
        .get(path)
        .copied()
        .unwrap_or_else(|| existing_file_size(root, path).unwrap_or(0));
    resolution.push_file(path.to_string(), size);

    stack.push(path.to_string());

    let refs = parse_entry_references(root, path)?;
    let parent = parent_dir(path);
    for raw in refs {
        match resolve_reference(parent, &raw) {
            Some(resolved) => {
                if sizes.contains_key(&resolved) {
                    if resolved == path || stack.contains(&resolved) {
                        resolution.incomplete = true;
                        resolution.cycle = true;
                        let size = sizes.get(&resolved).copied().unwrap_or(0);
                        resolution.push_file(resolved, size);
                    } else {
                        let child = resolve_entry(root, sizes, &resolved, stack)?;
                        resolution.merge(child);
                    }
                } else if let Some(size) = existing_file_size(root, &resolved) {
                    resolution.push_file(resolved, size);
                } else {
                    resolution.incomplete = true;
                    resolution.push_missing(resolved);
                }
            }
            None => {
                resolution.incomplete = true;
                resolution.push_missing(missing_label(&raw));
            }
        }
    }

    stack.pop();
    Ok(resolution)
}

fn parse_entry_references(root: &Path, path: &str) -> Result<Vec<String>> {
    match extension_lower(path).as_deref() {
        Some("cue") => Ok(parse_cue_refs(&read_text(root, path)?)),
        Some("gdi") => Ok(parse_gdi_refs(&read_text(root, path)?)),
        Some("m3u") => Ok(parse_m3u_refs(&read_text(root, path)?)),
        _ => Ok(Vec::new()),
    }
}

fn read_text(root: &Path, rel_path: &str) -> Result<String> {
    let bytes = fs::read(root.join(rel_path))?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    Ok(text.strip_prefix('\u{feff}').unwrap_or(&text).to_string())
}

pub(crate) fn parse_cue_refs(text: &str) -> Vec<String> {
    let mut refs = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        let Some(first) = trimmed.split_whitespace().next() else {
            continue;
        };
        if !first.eq_ignore_ascii_case("FILE") {
            continue;
        }
        let rest = trimmed[first.len()..].trim_start();
        if rest.is_empty() {
            continue;
        }
        if let Some(after_quote) = rest.strip_prefix('"') {
            let name = match after_quote.find('"') {
                Some(end) => &after_quote[..end],
                None => after_quote,
            };
            if !name.is_empty() {
                refs.push(name.to_string());
            }
        } else if let Some(token) = rest.split_whitespace().next() {
            if !token.is_empty() {
                refs.push(token.to_string());
            }
        }
    }
    refs
}

pub(crate) fn parse_gdi_refs(text: &str) -> Vec<String> {
    let mut refs = Vec::new();
    for (index, line) in text.lines().enumerate() {
        if index == 0 {
            continue;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(quote_start) = trimmed.find('"') {
            let after_quote = &trimmed[quote_start + 1..];
            if let Some(quote_end) = after_quote.find('"') {
                let name = &after_quote[..quote_end];
                if !name.is_empty() {
                    refs.push(name.to_string());
                }
                continue;
            }
        }
        if let Some(name) = trimmed.split_whitespace().nth(4) {
            let name = name.trim_matches('"');
            if !name.is_empty() {
                refs.push(name.to_string());
            }
        }
    }
    refs
}

pub(crate) fn parse_m3u_refs(text: &str) -> Vec<String> {
    let mut refs = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        refs.push(trimmed.to_string());
    }
    refs
}

fn parent_dir(path: &str) -> &str {
    match path.rsplit_once('/') {
        Some((parent, _)) => parent,
        None => "",
    }
}

pub(crate) fn resolve_reference(parent_dir: &str, raw: &str) -> Option<String> {
    let normalized = raw.replace('\\', "/");
    if normalized.is_empty() || normalized.starts_with('/') {
        return None;
    }

    let mut components: Vec<&str> = Vec::new();
    for part in parent_dir.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                components.pop()?;
            }
            other => components.push(other),
        }
    }

    for part in normalized.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                components.pop()?;
            }
            other => components.push(other),
        }
    }

    if components.is_empty() {
        None
    } else {
        Some(components.join("/"))
    }
}

fn missing_label(raw: &str) -> String {
    let normalized = raw.replace('\\', "/");
    if normalized.is_empty() {
        "<empty>".to_string()
    } else {
        normalized
    }
}

fn existing_file_size(root: &Path, rel_path: &str) -> Option<u64> {
    let metadata = fs::metadata(root.join(rel_path)).ok()?;
    metadata.is_file().then(|| metadata.len())
}
