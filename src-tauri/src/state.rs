use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use r36_core::add_roms::AddPlan;
use r36_core::history::{HistoryOperation, HistoryStore};
use r36_core::logs::Logger;
use r36_core::metadata::MetadataPlan;
use r36_core::settings::{AppPaths, SettingsStore};
use r36_core::trash::{DeleteTrashPlan, RestorePlan, TrashPlan};
use r36_core::undo::UndoPlan;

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

/// A library mutation plan awaiting confirmation, kept in memory with a short
/// expiry so stale previews are never executed.
#[derive(Clone)]
pub enum PendingOperationPlan {
    Trash(TrashPlan),
    Restore(RestorePlan),
    DeleteTrash(DeleteTrashPlan),
    Undo {
        plan: UndoPlan,
        source: HistoryOperation,
    },
}

#[derive(Clone)]
pub struct PendingOperation {
    pub plan: PendingOperationPlan,
    pub created_at: Instant,
}

#[derive(Clone)]
pub struct AppState {
    pub paths: AppPaths,
    pub logger: Arc<Logger>,
    pub settings: SettingsStore,
    pub pending_plans: Arc<Mutex<HashMap<String, PendingMetadataPlan>>>,
    pub pending_add_plans: Arc<Mutex<HashMap<String, PendingAddPlan>>>,
    pub pending_operations: Arc<Mutex<HashMap<String, PendingOperation>>>,
    pub history: Arc<HistoryStore>,
    pub queue: Arc<QueueManager>,
}
