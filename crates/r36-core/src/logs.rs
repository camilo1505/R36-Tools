use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

use chrono::{SecondsFormat, Utc};
use serde::{Deserialize, Serialize};

use crate::error::Result;

const LOG_FILE_NAME: &str = "r36tools.log";
const ROTATED_FILE_NAME: &str = "r36tools.log.1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogLevel {
    Debug,
    Info,
    Warn,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogEntry {
    pub timestamp: String,
    pub level: LogLevel,
    pub category: String,
    pub message: String,
    pub details: Option<String>,
}

pub struct Logger {
    log_dir: PathBuf,
    max_bytes: u64,
    write_lock: Mutex<()>,
}

impl Logger {
    pub fn new(log_dir: impl Into<PathBuf>, max_bytes: u64) -> Result<Self> {
        let log_dir = log_dir.into();
        fs::create_dir_all(&log_dir)?;
        Ok(Self {
            log_dir,
            max_bytes,
            write_lock: Mutex::new(()),
        })
    }

    pub fn log(&self, level: LogLevel, category: &str, message: &str, details: Option<&str>) {
        let entry = LogEntry {
            timestamp: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
            level,
            category: category.to_string(),
            message: message.to_string(),
            details: details.map(str::to_string),
        };
        let Ok(mut line) = serde_json::to_string(&entry) else {
            return;
        };
        line.push('\n');

        let _guard = self
            .write_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        let current = self.current_path();
        let should_rotate = fs::metadata(&current)
            .map(|metadata| metadata.len() >= self.max_bytes)
            .unwrap_or(false);
        if should_rotate {
            let rotated = self.log_dir.join(ROTATED_FILE_NAME);
            let _ = fs::remove_file(&rotated);
            let _ = fs::rename(&current, &rotated);
        }

        let write_result = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&current)
            .and_then(|mut file| {
                file.write_all(line.as_bytes())?;
                file.flush()
            });
        let _ = write_result;
    }

    pub fn debug(&self, category: &str, message: &str, details: Option<&str>) {
        self.log(LogLevel::Debug, category, message, details);
    }

    pub fn info(&self, category: &str, message: &str, details: Option<&str>) {
        self.log(LogLevel::Info, category, message, details);
    }

    pub fn warn(&self, category: &str, message: &str, details: Option<&str>) {
        self.log(LogLevel::Warn, category, message, details);
    }

    pub fn error(&self, category: &str, message: &str, details: Option<&str>) {
        self.log(LogLevel::Error, category, message, details);
    }

    pub fn read_recent(&self, limit: usize) -> Result<Vec<LogEntry>> {
        let mut entries = Vec::new();
        for file_name in [ROTATED_FILE_NAME, LOG_FILE_NAME] {
            let path = self.log_dir.join(file_name);
            let bytes = match fs::read(&path) {
                Ok(bytes) => bytes,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error.into()),
            };
            let text = String::from_utf8_lossy(&bytes);
            for line in text.lines() {
                if let Ok(entry) = serde_json::from_str::<LogEntry>(line) {
                    entries.push(entry);
                }
            }
        }

        if entries.len() > limit {
            entries.drain(..entries.len() - limit);
        }
        Ok(entries)
    }

    pub fn current_path(&self) -> PathBuf {
        self.log_dir.join(LOG_FILE_NAME)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn logs_all_levels_and_reads_back_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let logger = Logger::new(dir.path().join("logs"), 1024 * 1024).unwrap();

        logger.debug("app", "debug message", None);
        logger.info("library", "info message", Some("details here"));
        logger.warn("settings", "warn message", None);
        logger.error("io", "error message", Some("stack"));

        let entries = logger.read_recent(10).unwrap();
        assert_eq!(entries.len(), 4);
        assert_eq!(entries[0].level, LogLevel::Debug);
        assert_eq!(entries[0].category, "app");
        assert_eq!(entries[0].message, "debug message");
        assert_eq!(entries[0].details, None);
        assert_eq!(entries[1].level, LogLevel::Info);
        assert_eq!(entries[1].details.as_deref(), Some("details here"));
        assert_eq!(entries[2].level, LogLevel::Warn);
        assert_eq!(entries[3].level, LogLevel::Error);
        assert_eq!(entries[3].details.as_deref(), Some("stack"));
        assert!(entries.iter().all(|entry| entry.timestamp.ends_with('Z')));
    }

    #[test]
    fn read_recent_limits_to_last_entries() {
        let dir = tempfile::tempdir().unwrap();
        let logger = Logger::new(dir.path().join("logs"), 1024 * 1024).unwrap();
        logger.info("cat", "one", None);
        logger.info("cat", "two", None);
        logger.info("cat", "three", None);

        let entries = logger.read_recent(2).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].message, "two");
        assert_eq!(entries[1].message, "three");
    }

    #[test]
    fn rotation_creates_backup_and_preserves_entries() {
        let dir = tempfile::tempdir().unwrap();
        let log_dir = dir.path().join("logs");
        let logger = Logger::new(&log_dir, 80).unwrap();

        logger.info("cat", "first entry", None);
        logger.info("cat", "second entry", None);

        assert!(log_dir.join("r36tools.log.1").exists());
        assert!(logger.current_path().exists());

        let entries = logger.read_recent(10).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].message, "first entry");
        assert_eq!(entries[1].message, "second entry");
    }

    #[test]
    fn malformed_lines_are_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let logger = Logger::new(dir.path().join("logs"), 1024 * 1024).unwrap();

        let valid_one = LogEntry {
            timestamp: "2026-01-01T00:00:00Z".to_string(),
            level: LogLevel::Info,
            category: "cat".to_string(),
            message: "one".to_string(),
            details: None,
        };
        let valid_two = LogEntry {
            timestamp: "2026-01-01T00:00:01Z".to_string(),
            level: LogLevel::Warn,
            category: "cat".to_string(),
            message: "two".to_string(),
            details: Some("d".to_string()),
        };
        let content = format!(
            "{}\nnot json at all\n{}\n",
            serde_json::to_string(&valid_one).unwrap(),
            serde_json::to_string(&valid_two).unwrap()
        );
        fs::write(logger.current_path(), content).unwrap();

        let entries = logger.read_recent(10).unwrap();
        assert_eq!(entries, vec![valid_one, valid_two]);
    }

    #[test]
    fn empty_or_missing_log_returns_empty() {
        let dir = tempfile::tempdir().unwrap();
        let logger = Logger::new(dir.path().join("logs"), 1024 * 1024).unwrap();
        assert_eq!(logger.read_recent(10).unwrap(), Vec::<LogEntry>::new());

        fs::write(logger.current_path(), "").unwrap();
        assert_eq!(logger.read_recent(10).unwrap(), Vec::<LogEntry>::new());
    }

    #[test]
    fn details_none_roundtrips() {
        let dir = tempfile::tempdir().unwrap();
        let logger = Logger::new(dir.path().join("logs"), 1024 * 1024).unwrap();
        logger.log(LogLevel::Debug, "cat", "msg", None);

        let entries = logger.read_recent(10).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].details, None);
    }
}
