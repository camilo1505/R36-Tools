use std::path::PathBuf;
use std::time::Instant;

use chrono::{SecondsFormat, Utc};
use r36_core::library::scan_library;
use r36_core::logs::{LogEntry, LogLevel};
use r36_core::model::LibraryInventory;
use r36_core::settings::AppSettings;
use serde::Serialize;
use tauri::State;

use crate::state::AppState;

const DEFAULT_LOG_LIMIT: usize = 500;
const MAX_LOG_LIMIT: usize = 2000;
const MAX_LOG_CATEGORY_CHARS: usize = 64;
const MAX_LOG_MESSAGE_CHARS: usize = 500;
const MAX_LOG_DETAILS_CHARS: usize = 8000;

#[derive(Debug, Clone, Serialize)]
pub struct LogSnapshot {
    pub path: String,
    pub entries: Vec<LogEntry>,
}

#[tauri::command]
pub fn get_settings(state: State<'_, AppState>) -> AppSettings {
    let settings = match state.settings.load() {
        Ok(settings) => settings,
        Err(error) => {
            state.logger.warn(
                "settings",
                "Failed to load settings",
                Some(&error.to_string()),
            );
            AppSettings::default()
        }
    };
    state.logger.debug(
        "settings",
        "Loaded settings",
        Some(&format!(
            "recent_libraries={}",
            settings.recent_libraries.len()
        )),
    );
    settings
}

#[tauri::command]
pub async fn open_library(
    path: String,
    state: State<'_, AppState>,
) -> Result<LibraryInventory, String> {
    let trimmed = path.trim().to_string();
    if trimmed.is_empty() {
        let message = "Library path cannot be empty".to_string();
        state.logger.error(
            "library",
            "Failed to open library",
            Some(&format!("path={trimmed:?} error={message}")),
        );
        return Err(message);
    }

    let state = state.inner().clone();
    let root = PathBuf::from(&trimmed);
    state.logger.info(
        "library",
        "Opening library",
        Some(&format!("path={trimmed}")),
    );
    let started = Instant::now();

    let scan_result = tauri::async_runtime::spawn_blocking(move || scan_library(&root)).await;

    let inventory = match scan_result {
        Ok(Ok(inventory)) => inventory,
        Ok(Err(error)) => {
            let message = error.to_string();
            state.logger.error(
                "library",
                "Failed to open library",
                Some(&format!("path={trimmed} error={message}")),
            );
            return Err(message);
        }
        Err(error) => {
            let message = format!("Library scan task failed: {error}");
            state.logger.error(
                "library",
                "Failed to open library",
                Some(&format!("path={trimmed} error={message}")),
            );
            return Err(message);
        }
    };

    let duration_ms = started.elapsed().as_millis();
    let incomplete = inventory
        .systems
        .iter()
        .flat_map(|system| system.roms.iter())
        .filter(|rom| rom.incomplete)
        .count();
    state.logger.info(
        "library",
        "Library opened",
        Some(&format!(
            "systems={} roms={} incomplete={} bytes={} duration_ms={}",
            inventory.systems.len(),
            inventory.total_roms,
            incomplete,
            inventory.total_size_bytes,
            duration_ms
        )),
    );

    let mut settings = match state.settings.load() {
        Ok(settings) => settings,
        Err(error) => {
            state.logger.warn(
                "settings",
                "Failed to load settings",
                Some(&error.to_string()),
            );
            AppSettings::default()
        }
    };
    let now = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
    settings.remember_library(&inventory.root, &inventory.name, &now);
    if let Err(error) = state.settings.save(&settings) {
        state.logger.warn(
            "settings",
            "Failed to save settings",
            Some(&error.to_string()),
        );
    }

    Ok(inventory)
}

#[tauri::command]
pub fn get_logs(limit: Option<usize>, state: State<'_, AppState>) -> Result<LogSnapshot, String> {
    let limit = clamp_log_limit(limit);
    let entries = state
        .logger
        .read_recent(limit)
        .map_err(|error| format!("Failed to read logs: {error}"))?;
    Ok(LogSnapshot {
        path: state.logger.current_path().to_string_lossy().into_owned(),
        entries,
    })
}

#[tauri::command]
pub fn log_event(
    level: LogLevel,
    category: String,
    message: String,
    details: Option<String>,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let (category, message, details) = sanitize_log_event(category, message, details);
    state
        .logger
        .log(level, &category, &message, details.as_deref());
    Ok(())
}

fn clamp_log_limit(limit: Option<usize>) -> usize {
    limit.unwrap_or(DEFAULT_LOG_LIMIT).clamp(1, MAX_LOG_LIMIT)
}

fn sanitize_log_event(
    category: String,
    message: String,
    details: Option<String>,
) -> (String, String, Option<String>) {
    (
        truncate_chars(&category, MAX_LOG_CATEGORY_CHARS),
        truncate_chars(&message, MAX_LOG_MESSAGE_CHARS),
        details.map(|details| truncate_chars(&details, MAX_LOG_DETAILS_CHARS)),
    )
}

fn truncate_chars(value: &str, max_chars: usize) -> String {
    value.chars().take(max_chars).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamp_log_limit_defaults_and_bounds() {
        assert_eq!(clamp_log_limit(None), 500);
        assert_eq!(clamp_log_limit(Some(0)), 1);
        assert_eq!(clamp_log_limit(Some(1)), 1);
        assert_eq!(clamp_log_limit(Some(500)), 500);
        assert_eq!(clamp_log_limit(Some(2000)), 2000);
        assert_eq!(clamp_log_limit(Some(usize::MAX)), 2000);
    }

    #[test]
    fn sanitize_log_event_truncates_fields_to_character_limits() {
        let category = "c".repeat(100);
        let message = "m".repeat(600);
        let details = "d".repeat(9000);

        let (category, message, details) = sanitize_log_event(category, message, Some(details));

        assert_eq!(category.chars().count(), 64);
        assert_eq!(message.chars().count(), 500);
        assert_eq!(details.unwrap().chars().count(), 8000);
    }

    #[test]
    fn sanitize_log_event_preserves_short_values_and_multibyte_text() {
        let category = "é".repeat(64);
        let message = "😀".repeat(501);

        let (category, message, details) =
            sanitize_log_event(category, message, Some("details".to_string()));

        assert_eq!(category, "é".repeat(64));
        assert_eq!(message, "😀".repeat(500));
        assert_eq!(details.as_deref(), Some("details"));

        let (_, _, none_details) = sanitize_log_event("ui".to_string(), "short".to_string(), None);
        assert_eq!(none_details, None);
    }

    #[test]
    fn log_snapshot_serializes_path_and_entries() {
        let snapshot = LogSnapshot {
            path: "/tmp/logs/r36tools.log".to_string(),
            entries: vec![LogEntry {
                timestamp: "2026-01-01T00:00:00.000Z".to_string(),
                level: LogLevel::Info,
                category: "app".to_string(),
                message: "started".to_string(),
                details: None,
            }],
        };

        let json = serde_json::to_value(&snapshot).unwrap();
        assert_eq!(json["path"], "/tmp/logs/r36tools.log");
        assert_eq!(json["entries"][0]["level"], "info");
        assert_eq!(json["entries"][0]["message"], "started");
    }
}
