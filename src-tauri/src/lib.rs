pub mod commands;
pub mod state;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use r36_core::credentials::{CredentialManager, SecretToolStore};
use r36_core::logs::Logger;
use r36_core::settings::{AppPaths, SettingsStore};
use tauri::Manager;

use crate::commands::{
    apply_metadata_plan, clear_screenscraper_cache, clear_screenscraper_credentials, get_logs,
    get_rom_metadata, get_screenscraper_status, get_settings, log_event, open_library,
    plan_metadata, save_screenscraper_credentials, test_screenscraper_connection,
};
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
            let credentials = CredentialManager::new(Box::new(SecretToolStore::new()));
            let state = AppState {
                paths,
                logger,
                settings,
                credentials: Arc::new(credentials),
                pending_plans: Arc::new(Mutex::new(HashMap::new())),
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
            get_screenscraper_status,
            save_screenscraper_credentials,
            clear_screenscraper_credentials,
            test_screenscraper_connection,
            clear_screenscraper_cache,
            plan_metadata,
            apply_metadata_plan,
            get_rom_metadata
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
