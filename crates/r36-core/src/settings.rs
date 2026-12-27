use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::error::{CoreError, Result};

const MAX_RECENT_LIBRARIES: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct AppSettings {
    pub recent_libraries: Vec<RecentLibrary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecentLibrary {
    pub path: String,
    pub name: String,
    pub last_opened: String,
}

impl AppSettings {
    pub fn remember_library(&mut self, path: &str, name: &str, last_opened: &str) {
        self.recent_libraries.retain(|library| library.path != path);
        self.recent_libraries.insert(
            0,
            RecentLibrary {
                path: path.to_string(),
                name: name.to_string(),
                last_opened: last_opened.to_string(),
            },
        );
        self.recent_libraries.truncate(MAX_RECENT_LIBRARIES);
    }
}

#[derive(Debug, Clone)]
pub struct SettingsStore {
    path: PathBuf,
}

impl SettingsStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn load(&self) -> Result<AppSettings> {
        let text = match fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(AppSettings::default());
            }
            Err(error) => return Err(error.into()),
        };
        serde_json::from_str(&text).map_err(|error| CoreError::InvalidData(error.to_string()))
    }

    pub fn save(&self, settings: &AppSettings) -> Result<()> {
        if let Some(parent) = self.path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }

        let json = serde_json::to_string_pretty(settings)
            .map_err(|error| CoreError::InvalidData(error.to_string()))?;
        let tmp_path = self.temp_path();
        let result = fs::write(&tmp_path, json).and_then(|_| fs::rename(&tmp_path, &self.path));
        if result.is_err() {
            let _ = fs::remove_file(&tmp_path);
        }
        result.map_err(CoreError::from)
    }

    fn temp_path(&self) -> PathBuf {
        let file_name = self
            .path
            .file_name()
            .map(|name| {
                let mut tmp_name = name.to_os_string();
                tmp_name.push(".tmp");
                tmp_name
            })
            .unwrap_or_else(|| "settings.json.tmp".into());
        match self.path.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent.join(file_name),
            _ => PathBuf::from(file_name),
        }
    }
}

#[derive(Debug, Clone)]
pub struct AppPaths {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
    pub cache_dir: PathBuf,
}

impl AppPaths {
    pub fn discover() -> Self {
        let config_dir = dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from(".config"))
            .join("r36tools");
        let data_dir = dirs::data_local_dir()
            .unwrap_or_else(|| PathBuf::from(".local/share"))
            .join("r36tools");
        let cache_dir = dirs::cache_dir()
            .unwrap_or_else(|| PathBuf::from(".cache"))
            .join("r36tools");
        Self {
            config_dir,
            data_dir,
            cache_dir,
        }
    }

    pub fn from_dirs(config_dir: impl Into<PathBuf>, data_dir: impl Into<PathBuf>) -> Self {
        let data_dir = data_dir.into();
        let cache_dir = data_dir.join("cache");
        Self {
            config_dir: config_dir.into(),
            data_dir,
            cache_dir,
        }
    }

    pub fn from_dirs_with_cache(
        config_dir: impl Into<PathBuf>,
        data_dir: impl Into<PathBuf>,
        cache_dir: impl Into<PathBuf>,
    ) -> Self {
        Self {
            config_dir: config_dir.into(),
            data_dir: data_dir.into(),
            cache_dir: cache_dir.into(),
        }
    }

    pub fn settings_file(&self) -> PathBuf {
        self.config_dir.join("settings.json")
    }

    pub fn log_dir(&self) -> PathBuf {
        self.data_dir.join("logs")
    }

    pub fn screenscraper_cache_dir(&self) -> PathBuf {
        self.cache_dir.join("screenscraper")
    }

    pub fn launchbox_dir(&self) -> PathBuf {
        self.cache_dir.join("launchbox")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn sample_settings() -> AppSettings {
        AppSettings {
            recent_libraries: vec![RecentLibrary {
                path: "/roms".to_string(),
                name: "ROMs".to_string(),
                last_opened: "2026-01-01T00:00:00Z".to_string(),
            }],
        }
    }

    #[test]
    fn missing_file_returns_default() {
        let dir = tempfile::tempdir().unwrap();
        let store = SettingsStore::new(dir.path().join("settings.json"));
        assert_eq!(store.load().unwrap(), AppSettings::default());
    }

    #[test]
    fn save_and_load_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let store = SettingsStore::new(dir.path().join("nested").join("settings.json"));
        let settings = sample_settings();

        store.save(&settings).unwrap();
        assert_eq!(store.load().unwrap(), settings);
    }

    #[test]
    fn remember_library_dedups_reorders_and_caps_at_eight() {
        let mut settings = AppSettings::default();
        for index in 0..10 {
            settings.remember_library(
                &format!("/roms/{index}"),
                &format!("ROMs {index}"),
                &format!("2026-01-01T00:00:{index:02}Z"),
            );
        }

        assert_eq!(settings.recent_libraries.len(), 8);
        assert_eq!(settings.recent_libraries[0].path, "/roms/9");
        assert_eq!(settings.recent_libraries[7].path, "/roms/2");

        settings.remember_library("/roms/5", "ROMs 5 reopened", "2026-01-02T00:00:00Z");
        assert_eq!(settings.recent_libraries.len(), 8);
        assert_eq!(settings.recent_libraries[0].path, "/roms/5");
        assert_eq!(settings.recent_libraries[0].name, "ROMs 5 reopened");
        assert_eq!(
            settings
                .recent_libraries
                .iter()
                .filter(|library| library.path == "/roms/5")
                .count(),
            1
        );
    }

    #[test]
    fn corrupted_json_returns_invalid_data() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        fs::write(&path, "{not valid json").unwrap();
        let store = SettingsStore::new(path);

        match store.load() {
            Err(CoreError::InvalidData(_)) => {}
            other => panic!("expected InvalidData, got {other:?}"),
        }
    }

    #[test]
    fn save_leaves_no_tmp_file() {
        let dir = tempfile::tempdir().unwrap();
        let store = SettingsStore::new(dir.path().join("settings.json"));

        store.save(&sample_settings()).unwrap();

        assert!(!dir.path().join("settings.json.tmp").exists());
        assert!(dir.path().join("settings.json").exists());
    }

    #[test]
    fn save_cleans_tmp_on_error() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("settings.json");
        fs::create_dir(&target).unwrap();
        let store = SettingsStore::new(target);

        assert!(store.save(&sample_settings()).is_err());
        assert!(!dir.path().join("settings.json.tmp").exists());
    }

    #[test]
    fn app_paths_from_dirs() {
        let paths = AppPaths::from_dirs("/tmp/r36-config", "/tmp/r36-data");
        assert_eq!(paths.config_dir, PathBuf::from("/tmp/r36-config"));
        assert_eq!(paths.data_dir, PathBuf::from("/tmp/r36-data"));
        assert_eq!(paths.cache_dir, PathBuf::from("/tmp/r36-data/cache"));
        assert_eq!(
            paths.settings_file(),
            PathBuf::from("/tmp/r36-config/settings.json")
        );
        assert_eq!(paths.log_dir(), PathBuf::from("/tmp/r36-data/logs"));
    }

    #[test]
    fn app_paths_from_dirs_with_cache() {
        let paths =
            AppPaths::from_dirs_with_cache("/tmp/r36-config", "/tmp/r36-data", "/tmp/r36-cache");
        assert_eq!(paths.config_dir, PathBuf::from("/tmp/r36-config"));
        assert_eq!(paths.data_dir, PathBuf::from("/tmp/r36-data"));
        assert_eq!(paths.cache_dir, PathBuf::from("/tmp/r36-cache"));
    }

    #[test]
    fn app_paths_screenscraper_cache_dir() {
        let paths = AppPaths::from_dirs("/tmp/r36-config", "/tmp/r36-data");
        assert_eq!(
            paths.screenscraper_cache_dir(),
            PathBuf::from("/tmp/r36-data/cache/screenscraper")
        );
    }

    #[test]
    fn app_paths_launchbox_dir() {
        let paths = AppPaths::from_dirs("/tmp/r36-config", "/tmp/r36-data");
        assert_eq!(
            paths.launchbox_dir(),
            PathBuf::from("/tmp/r36-data/cache/launchbox")
        );
        let with_cache =
            AppPaths::from_dirs_with_cache("/tmp/r36-config", "/tmp/r36-data", "/tmp/r36-cache");
        assert_eq!(
            with_cache.launchbox_dir(),
            PathBuf::from("/tmp/r36-cache/launchbox")
        );
    }

    #[test]
    fn app_paths_discover_uses_r36tools_cache_dir() {
        let paths = AppPaths::discover();
        assert!(paths.cache_dir.ends_with("r36tools"));
        assert_eq!(
            paths.screenscraper_cache_dir(),
            paths.cache_dir.join("screenscraper")
        );
    }
}
