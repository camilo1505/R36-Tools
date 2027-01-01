use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use r36_core::add_roms::AddPlan;
use r36_core::logs::Logger;
use r36_core::metadata::MetadataPlan;
use r36_core::settings::{AppPaths, SettingsStore};

use crate::queue::QueueManager;

/// A metadata plan awaiting user confirmation, kept in memory with a short
/// expiry so stale previews are never applied.
#[derive(Clone)]
pub struct PendingMetadataPlan {
    pub plan: MetadataPlan,
    pub created_at: Instant,
}

/// An add-ROMs preview awaiting user confirmation, kept in memory with a short
/// expiry so stale previews are never queued for execution.
#[derive(Clone)]
pub struct PendingAddPlan {
    pub plan: AddPlan,
    pub created_at: Instant,
}

#[derive(Clone)]
pub struct AppState {
    pub paths: AppPaths,
    pub logger: Arc<Logger>,
    pub settings: SettingsStore,
    pub pending_plans: Arc<Mutex<HashMap<String, PendingMetadataPlan>>>,
    pub pending_add_plans: Arc<Mutex<HashMap<String, PendingAddPlan>>>,
    pub queue: Arc<QueueManager>,
}
