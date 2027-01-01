pub mod commands;
pub mod queue;
pub mod state;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use r36_core::history::HistoryStore;
use r36_core::logs::Logger;
use r36_core::settings::{AppPaths, SettingsStore};
use tauri::{Emitter, Manager};

use crate::commands::{
    apply_metadata_plan, cancel_queue_operation, dismiss_finished_operation, get_history_snapshot,
    get_launchbox_status, get_logs, get_queue_snapshot, get_rom_image, get_rom_metadata,
    get_settings, get_trash_snapshot, log_event, open_library, plan_add_roms, plan_delete_trash,
    plan_metadata, plan_restore, plan_trash, plan_undo, remove_launchbox_database,
    remove_queue_operation, start_add_operation, start_delete_trash_operation,
    start_restore_operation, start_trash_operation, start_undo_operation,
    update_launchbox_database,
};
use crate::queue::{QueueManager, default_executor};
use crate::state::AppState;

const MAX_LOG_BYTES: u64 = 5 * 1024 * 1024;

fn create_logger(paths: &AppPaths) -> Arc<Logger> {
    match Logger::new(paths.log_dir(), MAX_LOG_BYTES) {
        Ok(logger) => Arc::new(logger),
        Err(primary_error) => {
            let fallback_dir = std::env::temp_dir().join("r36tools/logs");
            let logger = Logger::new(&fallback_dir, MAX_LOG_BYTES).unwrap_or_else(|fallback_error| {
                panic!(
                    "failed to initialize logger at {} ({primary_error}) or fallback {} ({fallback_error})",
                    paths.log_dir().display(),
                    fallback_dir.display()
                )
            });
            logger.warn(
                "app",
                "Failed to create log directory; using temporary fallback",
                Some(&format!(
                    "primary={} fallback={} error={primary_error}",
                    paths.log_dir().display(),
                    fallback_dir.display()
                )),
            );
            Arc::new(logger)
        }
    }
}

/// Opens the persistent history SQLite store. If the primary path cannot be
/// opened, logs the error and falls back to a temporary database, then memory.
fn open_history_store(paths: &AppPaths, logger: &Arc<Logger>) -> Arc<HistoryStore> {
    let primary = paths.history_db_path();
    match HistoryStore::open(&primary) {
        Ok(store) => return Arc::new(store),
        Err(error) => {
            logger.error(
                "history",
                "Failed to open history database; using fallback",
                Some(&format!("path={} error={error}", primary.display())),
            );
        }
    }
    let fallback = std::env::temp_dir().join("r36tools").join("r36tools.db");
    if let Some(parent) = fallback.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    match HistoryStore::open(&fallback) {
        Ok(store) => Arc::new(store),
        Err(error) => {
            logger.error(
                "history",
                "Failed to open fallback history database; using in-memory store",
                Some(&format!("path={} error={error}", fallback.display())),
            );
            match HistoryStore::open_in_memory() {
                Ok(store) => Arc::new(store),
                Err(error) => {
                    logger.error(
                        "history",
                        "Failed to open in-memory history database",
                        Some(&format!("error={error}")),
                    );
                    Arc::new(
                        HistoryStore::open_in_memory()
                            .expect("in-memory history database must open"),
                    )
                }
            }
        }
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let paths = AppPaths::discover();
            let logger = create_logger(&paths);
            let settings = SettingsStore::new(paths.settings_file());

            let history = open_history_store(&paths, &logger);
            let queue_handle = app.handle().clone();
            let emit = Arc::new(move |snapshot: &crate::queue::QueueSnapshot| {
                let _ = queue_handle.emit("queue-updated", snapshot);
            });
            let executor = default_executor(logger.clone(), paths.launchbox_dir());
            let queue = Arc::new(
                QueueManager::new(logger.clone(), emit, executor).with_history(history.clone()),
            );

            let state = AppState {
                paths,
                logger,
                settings,
                pending_plans: Arc::new(Mutex::new(HashMap::new())),
                pending_add_plans: Arc::new(Mutex::new(HashMap::new())),
                pending_operations: Arc::new(Mutex::new(HashMap::new())),
                history,
                queue,
            };

            state.logger.info(
                "app",
                "R36Tools started",
                Some(&format!(
                    "version={} config_dir={} data_dir={} cache_dir={}",
                    env!("CARGO_PKG_VERSION"),
                    state.paths.config_dir.display(),
                    state.paths.data_dir.display(),
                    state.paths.cache_dir.display()
                )),
            );
            app.manage(state);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_settings,
            open_library,
            get_logs,
            log_event,
            get_launchbox_status,
            update_launchbox_database,
            remove_launchbox_database,
            plan_metadata,
            apply_metadata_plan,
            get_rom_metadata,
            get_rom_image,
            plan_add_roms,
            start_add_operation,
            get_queue_snapshot,
            cancel_queue_operation,
            remove_queue_operation,
            dismiss_finished_operation,
            plan_trash,
            start_trash_operation,
            get_trash_snapshot,
            plan_restore,
            start_restore_operation,
            plan_delete_trash,
            start_delete_trash_operation,
            get_history_snapshot,
            plan_undo,
            start_undo_operation
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
