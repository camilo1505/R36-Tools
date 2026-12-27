use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::error::{CoreError, Result};
use crate::screenscraper::ScraperGame;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScraperCacheEntry {
    pub fetched_at_unix_ms: u64,
    pub system_id: String,
    pub scraper_system_id: u32,
    pub rom_filename: String,
    pub rom_size: u64,
    pub game: Option<ScraperGame>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LookupSource {
    Cache,
    Network,
    StaleCache,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CacheInfo {
    pub dir: String,
    pub entries: usize,
    pub size_bytes: u64,
}

pub struct ScraperCache {
    dir: PathBuf,
}

impl ScraperCache {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    pub fn dir(&self) -> &std::path::Path {
        &self.dir
    }

    pub fn read(&self, key: &str) -> Option<ScraperCacheEntry> {
        ensure_hex_key(key).ok()?;
        let bytes = fs::read(self.dir.join(key)).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    pub fn write(&self, key: &str, entry: &ScraperCacheEntry) -> Result<()> {
        ensure_hex_key(key)?;
        fs::create_dir_all(&self.dir)?;
        let data =
            serde_json::to_vec(entry).map_err(|error| CoreError::InvalidData(error.to_string()))?;
        let final_path = self.dir.join(key);
        let tmp_path = self.dir.join(format!("{key}.tmp"));
        let result = fs::write(&tmp_path, data).and_then(|_| fs::rename(&tmp_path, &final_path));
        if result.is_err() {
            let _ = fs::remove_file(&tmp_path);
        }
        result.map_err(CoreError::from)
    }

    pub fn info(&self) -> CacheInfo {
        let mut entries = 0usize;
        let mut size_bytes = 0u64;
        if let Ok(dir_entries) = fs::read_dir(&self.dir) {
            for entry in dir_entries.flatten() {
                let Ok(metadata) = entry.metadata() else {
                    continue;
                };
                if metadata.is_file() && !entry.file_name().to_string_lossy().ends_with(".tmp") {
                    entries += 1;
                    size_bytes += metadata.len();
                }
            }
        }
        CacheInfo {
            dir: self.dir.to_string_lossy().to_string(),
            entries,
            size_bytes,
        }
    }

    pub fn clear(&self) -> Result<(usize, u64)> {
        fs::create_dir_all(&self.dir)?;
        let mut removed = 0usize;
        let mut freed_bytes = 0u64;
        for entry in fs::read_dir(&self.dir)?.flatten() {
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if !file_type.is_file() {
                continue;
            }
            let size = entry.metadata().map(|metadata| metadata.len()).unwrap_or(0);
            fs::remove_file(entry.path())?;
            removed += 1;
            freed_bytes += size;
        }
        Ok((removed, freed_bytes))
    }
}

fn ensure_hex_key(key: &str) -> Result<()> {
    if key.is_empty() || !key.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(CoreError::InvalidData(
            "cache key must be a non-empty hex string".to_string(),
        ));
    }
    Ok(())
}

pub fn cache_key(
    system_id: &str,
    scraper_system_id: u32,
    rom_filename: &str,
    rom_size: u64,
) -> String {
    let payload = format!("{system_id}|{scraper_system_id}|{rom_filename}|{rom_size}");
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in payload.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_entry() -> ScraperCacheEntry {
        ScraperCacheEntry {
            fetched_at_unix_ms: 1_000,
            system_id: "megadrive".to_string(),
            scraper_system_id: 1,
            rom_filename: "Sonic the Hedgehog.bin".to_string(),
            rom_size: 524_288,
            game: None,
        }
    }

    #[test]
    fn cache_key_is_deterministic_hex() {
        let first = cache_key("megadrive", 1, "Sonic.bin", 524_288);
        let second = cache_key("megadrive", 1, "Sonic.bin", 524_288);
        assert_eq!(first, second);
        assert_eq!(first.len(), 16);
        assert!(first.bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert_ne!(
            first,
            cache_key("megadrive", 1, "Sonic.bin", 524_289),
            "different rom size must change the key"
        );
        assert_ne!(
            first,
            cache_key("nes", 3, "Sonic.bin", 524_288),
            "different system must change the key"
        );
    }

    #[test]
    fn write_read_roundtrip_and_clear() {
        let dir = tempfile::tempdir().unwrap();
        let cache = ScraperCache::new(dir.path());
        let key = cache_key("megadrive", 1, "Sonic.bin", 524_288);

        cache.write(&key, &sample_entry()).unwrap();
        assert_eq!(cache.read(&key), Some(sample_entry()));

        let info = cache.info();
        assert_eq!(info.entries, 1);
        assert!(info.size_bytes > 0);

        let (removed, freed) = cache.clear().unwrap();
        assert_eq!(removed, 1);
        assert_eq!(freed, info.size_bytes);
        assert_eq!(cache.info().entries, 0);
        assert_eq!(cache.read(&key), None);
    }

    #[test]
    fn malformed_entry_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let cache = ScraperCache::new(dir.path());
        let key = cache_key("nes", 3, "Mario.bin", 40_976);
        fs::write(dir.path().join(&key), "{not json").unwrap();
        assert_eq!(cache.read(&key), None);
        assert_eq!(
            cache.info().entries,
            1,
            "malformed file still counts in info"
        );
    }

    #[test]
    fn non_hex_key_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let cache = ScraperCache::new(dir.path());
        assert!(cache.read("../escape").is_none());
        assert!(cache.write("../escape", &sample_entry()).is_err());
    }

    #[test]
    fn missing_dir_reads_empty() {
        let cache = ScraperCache::new("/tmp/r36tools-nonexistent-cache-dir-for-tests");
        assert_eq!(cache.read("abcd"), None);
        assert_eq!(cache.info().entries, 0);
    }
}
