use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use r36_core::credentials::CredentialManager;
use r36_core::logs::Logger;
use r36_core::metadata::MetadataPlan;
use r36_core::settings::{AppPaths, SettingsStore};

/// A metadata plan awaiting user confirmation, kept in memory with a short
/// expiry so stale previews are never applied.
#[derive(Clone)]
pub struct PendingMetadataPlan {
    pub plan: MetadataPlan,
    pub created_at: Instant,
}

#[derive(Clone)]
pub struct AppState {
    pub paths: AppPaths,
    pub logger: Arc<Logger>,
    pub settings: SettingsStore,
    pub credentials: Arc<CredentialManager>,
    pub pending_plans: Arc<Mutex<HashMap<String, PendingMetadataPlan>>>,
}
