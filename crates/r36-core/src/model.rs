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
    Cso,
    Pbp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RomFile {
    pub path: String,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RomEntry {
    pub id: String,
    pub system_id: String,
    pub primary_path: String,
    pub title: String,
    pub files: Vec<RomFile>,
    pub format: RomFormat,
    pub size_bytes: u64,
    pub incomplete: bool,
    pub missing_files: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemInventory {
    pub system_id: String,
    pub name: String,
    pub rom_count: usize,
    pub warning_count: usize,
    pub roms: Vec<RomEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryInventory {
    pub root: String,
    pub name: String,
    pub scanned_at: String,
    pub systems: Vec<SystemInventory>,
    pub total_roms: usize,
    pub total_size_bytes: u64,
    pub warnings: Vec<String>,
}
