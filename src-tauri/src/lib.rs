pub mod commands;
pub mod queue;
pub mod state;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use r36_core::logs::Logger;
use r36_core::settings::{AppPaths, SettingsStore};
use tauri::{Emitter, Manager};

use crate::commands::{
    apply_metadata_plan, cancel_queue_operation, dismiss_finished_operation, get_launchbox_status,
    get_logs, get_queue_snapshot, get_rom_image, get_rom_metadata, get_settings, log_event,
    open_library, plan_add_roms, plan_metadata, remove_launchbox_database, remove_queue_operation,
    start_add_operation, update_launchbox_database,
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

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let paths = AppPaths::discover();
            let logger = create_logger(&paths);
            let settings = SettingsStore::new(paths.settings_file());

            let queue_handle = app.handle().clone();
            let emit = Arc::new(move |snapshot: &crate::queue::QueueSnapshot| {
                let _ = queue_handle.emit("queue-updated", snapshot);
            });
            let executor = default_executor(logger.clone(), paths.launchbox_dir());
            let queue = Arc::new(QueueManager::new(logger.clone(), emit, executor));

            let state = AppState {
                paths,
                logger,
                settings,
                pending_plans: Arc::new(Mutex::new(HashMap::new())),
                pending_add_plans: Arc::new(Mutex::new(HashMap::new())),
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
            dismiss_finished_operation
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
