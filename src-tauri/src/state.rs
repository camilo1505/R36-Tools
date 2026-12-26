use std::sync::Arc;

use r36_core::logs::Logger;
use r36_core::settings::{AppPaths, SettingsStore};

#[derive(Clone)]
pub struct AppState {
    pub paths: AppPaths,
    pub logger: Arc<Logger>,
    pub settings: SettingsStore,
}
