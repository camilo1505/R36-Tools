//! Serialized operation queue for long-running library writes.
//!
//! The queue runs one operation at a time on a dedicated background worker
//! thread, tracks progress and cancellation, keeps the last few finished jobs
//! for visibility, records finished operations in persistent history and emits
//! snapshots to the frontend. The execution function is injectable so tests can
//! exercise ordering, cancellation and failure handling deterministically.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{SecondsFormat, Utc};
use r36_core::add_roms::{
    AddItemAction, AddItemDecision, AddOperationResult, AddOperationStatus, AddPlan, AddProgress,
    execute_add_plan_with_metadata,
};
use r36_core::error::CoreError;
use r36_core::history::{
    HistoryOperation, HistoryOperationType, HistoryState, HistoryStore, NewHistoryOperation,
};
use r36_core::http::{SystemClock, UreqTransport};
use r36_core::launchbox::LaunchBoxClient;
use r36_core::logs::Logger;
use r36_core::trash::{
    DeleteTrashPlan, DeleteTrashResult, RestoreOperationResult, RestorePlan, TrashOperationResult,
    TrashPlan, execute_delete_plan, execute_restore_plan, execute_trash_plan,
};
use r36_core::undo::{StoredUndoData, UndoOperationResult, UndoPlan, execute_undo_plan};
use serde::{Deserialize, Serialize};

/// Log category used by this module.
const QUEUE_CATEGORY: &str = "queue";

/// Maximum number of finished jobs kept in memory for the queue view.
const FINISHED_CAP: usize = 20;

/// Minimum interval between throttled progress snapshot emissions.
const PROGRESS_EMIT_INTERVAL: Duration = Duration::from_millis(100);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueueJobStatus {
    Waiting,
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct QueueProgress {
    pub percent: f64,
    pub item_index: usize,
    pub item_total: usize,
    pub file_index: usize,
    pub file_total: usize,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub current_file: Option<String>,
    pub phase: String,
    pub message: String,
    pub cancelling: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
pub enum QueueOperationResult {
    Add(AddOperationResult),
    Trash(TrashOperationResult),
    Restore(RestoreOperationResult),
    DeleteTrash(DeleteTrashResult),
    Undo(UndoOperationResult),
}

impl QueueOperationResult {
    pub fn status(&self) -> AddOperationStatus {
        match self {
            QueueOperationResult::Add(result) => result.status,
            QueueOperationResult::Trash(result) => result.status,
            QueueOperationResult::Restore(result) => result.status,
            QueueOperationResult::DeleteTrash(result) => result.status,
            QueueOperationResult::Undo(result) => result.status,
        }
    }

    pub fn error(&self) -> Option<&str> {
        match self {
            QueueOperationResult::Add(result) => result.error.as_deref(),
            QueueOperationResult::Trash(result) => result.error.as_deref(),
            QueueOperationResult::Restore(result) => result.error.as_deref(),
            QueueOperationResult::DeleteTrash(result) => result.error.as_deref(),
            QueueOperationResult::Undo(result) => result.error.as_deref(),
        }
    }

    pub fn duration_ms(&self) -> u64 {
        match self {
            QueueOperationResult::Add(result) => result.duration_ms,
            QueueOperationResult::Trash(result) => result.duration_ms,
            QueueOperationResult::Restore(result) => result.duration_ms,
            QueueOperationResult::DeleteTrash(result) => result.duration_ms,
            QueueOperationResult::Undo(result) => result.duration_ms,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
pub enum QueueTask {
    Add {
        plan: AddPlan,
        decisions: Vec<AddItemDecision>,
    },
    Trash {
        plan: TrashPlan,
    },
    Restore {
        plan: RestorePlan,
    },
    DeleteTrash {
        plan: DeleteTrashPlan,
    },
    Undo {
        plan: UndoPlan,
        source: HistoryOperation,
    },
}

impl QueueTask {
    fn root(&self) -> &str {
        match self {
            QueueTask::Add { plan, .. } => &plan.root,
            QueueTask::Trash { plan } => &plan.root,
            QueueTask::Restore { plan } => &plan.root,
            QueueTask::DeleteTrash { plan } => &plan.root,
            QueueTask::Undo { plan, .. } => &plan.root,
        }
    }

    fn kind(&self) -> &'static str {
        match self {
            QueueTask::Add { .. } => "add_roms",
            QueueTask::Trash { .. } => "trash",
            QueueTask::Restore { .. } => "restore",
            QueueTask::DeleteTrash { .. } => "delete_trash",
            QueueTask::Undo { .. } => "undo",
        }
    }

    fn plan_id(&self) -> &str {
        match self {
            QueueTask::Add { plan, .. } => &plan.id,
            QueueTask::Trash { plan } => &plan.id,
            QueueTask::Restore { plan } => &plan.id,
            QueueTask::DeleteTrash { plan } => &plan.id,
            QueueTask::Undo { plan, .. } => &plan.id,
        }
    }

    fn operation_type(&self) -> HistoryOperationType {
        match self {
            QueueTask::Add { .. } => HistoryOperationType::AddRom,
            QueueTask::Trash { .. } => HistoryOperationType::Trash,
            QueueTask::Restore { .. } => HistoryOperationType::Restore,
            QueueTask::DeleteTrash { plan } => {
                if plan.empty_trash {
                    HistoryOperationType::EmptyTrash
                } else {
                    HistoryOperationType::DeletePermanent
                }
            }
            QueueTask::Undo { .. } => HistoryOperationType::Undo,
        }
    }

    fn title_for(&self) -> String {
        match self {
            QueueTask::Add { plan, decisions } => {
                let count = decisions
                    .iter()
                    .filter(|decision| decision.action != AddItemAction::Skip)
                    .count()
                    .min(plan.items.len());
                if count == 1 {
                    "Add 1 ROM".to_string()
                } else {
                    format!("Add {count} ROMs")
                }
            }
            QueueTask::Trash { plan } => {
                let count = plan.summary.ready_items.max(plan.items.len());
                if count <= 1 {
                    "Move 1 item to Trash".to_string()
                } else {
                    format!("Move {count} items to Trash")
                }
            }
            QueueTask::Restore { plan } => {
                let count = plan.summary.total_items;
                if count <= 1 {
                    "Restore 1 item".to_string()
                } else {
                    format!("Restore {count} items")
                }
            }
            QueueTask::DeleteTrash { plan } => {
                if plan.empty_trash {
                    "Empty trash".to_string()
                } else if plan.summary.total_items <= 1 {
                    "Delete 1 item permanently".to_string()
                } else {
                    format!("Delete {} items permanently", plan.summary.total_items)
                }
            }
            QueueTask::Undo { plan, .. } => format!("Undo {}", plan.operation_title),
        }
    }

    fn plan_summary(&self) -> String {
        let (items, files, bytes) = self.plan_counts();
        match self {
            QueueTask::Trash { plan } if plan.summary.media_files > 0 => format!(
                "{items} items · {files} files ({} media) · {bytes} bytes",
                plan.summary.media_files
            ),
            _ => format!("{items} items · {files} files · {bytes} bytes"),
        }
    }

    fn plan_counts(&self) -> (usize, usize, u64) {
        match self {
            QueueTask::Add { plan, decisions } => {
                let included: Vec<&r36_core::add_roms::AddPlanItem> = plan
                    .items
                    .iter()
                    .filter(|item| {
                        decisions.iter().any(|decision| {
                            decision.item_id == item.id && decision.action != AddItemAction::Skip
                        })
                    })
                    .collect();
                (
                    included.len(),
                    included.iter().map(|item| item.source_files.len()).sum(),
                    included.iter().map(|item| item.size_bytes).sum(),
                )
            }
            QueueTask::Trash { plan } => (
                plan.summary.ready_items,
                plan.summary.total_files,
                plan.summary.total_bytes,
            ),
            QueueTask::Restore { plan } => (
                plan.summary.total_items,
                plan.summary.total_files,
                plan.summary.total_bytes,
            ),
            QueueTask::DeleteTrash { plan } => (
                plan.summary.total_items,
                plan.summary.total_files,
                plan.summary.total_bytes,
            ),
            QueueTask::Undo { plan, .. } => (
                plan.summary.total_items,
                plan.summary.total_files,
                plan.summary.total_bytes,
            ),
        }
    }

    fn affected_paths(&self) -> Vec<String> {
        match self {
            QueueTask::Add { plan, decisions } => {
                let mut paths = Vec::new();
                for item in &plan.items {
                    let Some(decision) = decisions
                        .iter()
                        .find(|decision| decision.item_id == item.id)
                    else {
                        continue;
                    };
                    if decision.action == AddItemAction::Skip {
                        continue;
                    }
                    let action_paths = if decision.action == AddItemAction::Rename {
                        &item.renamed_destination_paths
                    } else {
                        &item.destination_paths
                    };
                    paths.extend(action_paths.iter().cloned());
                }
                paths
            }
            QueueTask::Trash { plan } => plan
                .items
                .iter()
                .filter(|item| !item.blocked)
                .flat_map(|item| item.files.iter().map(|file| file.path.clone()))
                .collect(),
            QueueTask::Restore { plan } => plan
                .items
                .iter()
                .flat_map(|item| item.files.iter().map(|file| file.original_path.clone()))
                .collect(),
            QueueTask::DeleteTrash { plan } => plan
                .items
                .iter()
                .flat_map(|item| item.files.iter().map(|file| file.original_path.clone()))
                .collect(),
            QueueTask::Undo { plan, .. } => plan
                .items
                .iter()
                .flat_map(|item| item.paths.iter().cloned())
                .collect(),
        }
    }

    fn plan_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| "{}".to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueueJob {
    pub id: String,
    pub kind: String,
    pub root: String,
    pub title: String,
    pub status: QueueJobStatus,
    pub progress: QueueProgress,
    pub created_at: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub result: Option<QueueOperationResult>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct QueueSnapshot {
    pub active: Vec<QueueJob>,
    pub waiting: Vec<QueueJob>,
    pub finished: Vec<QueueJob>,
}

pub type QueueEmit = Arc<dyn Fn(&QueueSnapshot) + Send + Sync>;

/// Injectable worker execution function. The first argument is the queue
/// operation id so filesystem operations can tag backups and manifests.
pub type QueueExecutor = Arc<
    dyn Fn(
            &str,
            &QueueTask,
            Option<&AtomicBool>,
            &mut dyn FnMut(&AddProgress),
        ) -> Result<QueueOperationResult, CoreError>
        + Send
        + Sync,
>;

/// Production executor: dispatches every queued operation to the core
/// transaction implementation.
pub fn default_executor(logger: Arc<Logger>, launchbox_dir: PathBuf) -> QueueExecutor {
    Arc::new(
        move |job_id: &str,
              task: &QueueTask,
              cancel: Option<&AtomicBool>,
              progress: &mut dyn FnMut(&AddProgress)| {
            match task {
                QueueTask::Add { plan, decisions } => {
                    let client = LaunchBoxClient::new(
                        launchbox_dir.clone(),
                        Arc::new(UreqTransport::new()),
                        Arc::new(SystemClock),
                    )
                    .with_logger(logger.clone());
                    execute_add_plan_with_metadata(
                        plan,
                        decisions,
                        Some(&client),
                        Some(&logger),
                        cancel,
                        Some(progress),
                    )
                    .map(QueueOperationResult::Add)
                }
                QueueTask::Trash { plan } => {
                    execute_trash_plan(plan, job_id, Some(&logger), cancel, Some(progress))
                        .map(QueueOperationResult::Trash)
                }
                QueueTask::Restore { plan } => {
                    execute_restore_plan(plan, job_id, Some(&logger), cancel, Some(progress))
                        .map(QueueOperationResult::Restore)
                }
                QueueTask::DeleteTrash { plan } => {
                    execute_delete_plan(plan, job_id, Some(&logger), cancel, Some(progress))
                        .map(QueueOperationResult::DeleteTrash)
                }
                QueueTask::Undo { plan, source } => execute_undo_plan(
                    Path::new(&plan.root),
                    plan,
                    job_id,
                    source,
                    Some(&logger),
                    cancel,
                    Some(progress),
                )
                .map(QueueOperationResult::Undo),
            }
        },
    )
}

struct QueueEntry {
    job: QueueJob,
    task: QueueTask,
    cancel: Arc<AtomicBool>,
}

struct QueueInner {
    active: Option<QueueEntry>,
    waiting: VecDeque<QueueEntry>,
    finished: Vec<QueueJob>,
    worker_running: bool,
}

impl QueueInner {
    fn snapshot(&self) -> QueueSnapshot {
        QueueSnapshot {
            active: self.active.iter().map(|entry| entry.job.clone()).collect(),
            waiting: self.waiting.iter().map(|entry| entry.job.clone()).collect(),
            finished: self.finished.clone(),
        }
    }
}

enum CancelOutcome {
    RequestedRunning,
    CancelledWaiting(QueueTask, QueueJob),
}

pub struct QueueManager {
    inner: Mutex<QueueInner>,
    logger: Arc<Logger>,
    emit: QueueEmit,
    executor: QueueExecutor,
    history: Option<Arc<HistoryStore>>,
}

impl QueueManager {
    pub fn new(logger: Arc<Logger>, emit: QueueEmit, executor: QueueExecutor) -> Self {
        Self {
            inner: Mutex::new(QueueInner {
                active: None,
                waiting: VecDeque::new(),
                finished: Vec::new(),
                worker_running: false,
            }),
            logger,
            emit,
            executor,
            history: None,
        }
    }

    pub fn with_history(mut self, history: Arc<HistoryStore>) -> Self {
        self.history = Some(history);
        self
    }

    pub fn enqueue_add(
        self: &Arc<Self>,
        plan: AddPlan,
        decisions: Vec<AddItemDecision>,
    ) -> QueueJob {
        self.enqueue_task(QueueTask::Add { plan, decisions })
    }

    pub fn enqueue_trash(self: &Arc<Self>, plan: TrashPlan) -> QueueJob {
        self.enqueue_task(QueueTask::Trash { plan })
    }

    pub fn enqueue_restore(self: &Arc<Self>, plan: RestorePlan) -> QueueJob {
        self.enqueue_task(QueueTask::Restore { plan })
    }

    pub fn enqueue_delete_trash(self: &Arc<Self>, plan: DeleteTrashPlan) -> QueueJob {
        self.enqueue_task(QueueTask::DeleteTrash { plan })
    }

    pub fn enqueue_undo(self: &Arc<Self>, plan: UndoPlan, source: HistoryOperation) -> QueueJob {
        self.enqueue_task(QueueTask::Undo { plan, source })
    }

    fn enqueue_task(self: &Arc<Self>, task: QueueTask) -> QueueJob {
        let title = task.title_for();
        let root = task.root().to_string();
        let kind = task.kind().to_string();
        let (job, snapshot, should_spawn) = {
            let mut inner = self.lock_inner();
            let id = next_operation_id();
            let created_at = now_rfc3339();
            let job = QueueJob {
                id,
                kind,
                root,
                title,
                status: QueueJobStatus::Waiting,
                progress: QueueProgress {
                    phase: "waiting".to_string(),
                    message: "Waiting in queue".to_string(),
                    ..QueueProgress::default()
                },
                created_at,
                started_at: None,
                finished_at: None,
                result: None,
                error: None,
            };
            inner.waiting.push_back(QueueEntry {
                job: job.clone(),
                task,
                cancel: Arc::new(AtomicBool::new(false)),
            });
            let snapshot = inner.snapshot();
            let should_spawn = if inner.worker_running {
                false
            } else {
                inner.worker_running = true;
                true
            };
            (job, snapshot, should_spawn)
        };

        self.logger.info(
            QUEUE_CATEGORY,
            "Operation queued",
            Some(&format!(
                "id={} kind={} title={}",
                job.id, job.kind, job.title
            )),
        );
        (self.emit)(&snapshot);

        if should_spawn {
            let manager = Arc::clone(self);
            std::thread::spawn(move || manager.worker_loop());
        }

        job
    }

    pub fn snapshot(&self) -> QueueSnapshot {
        self.lock_inner().snapshot()
    }

    pub fn request_cancel(&self, job_id: &str) -> Result<QueueSnapshot, String> {
        let job_id = job_id.trim();
        let (outcome, snapshot) = {
            let mut inner = self.lock_inner();
            if inner
                .active
                .as_ref()
                .is_some_and(|entry| entry.job.id == job_id)
            {
                let entry = inner.active.as_mut().expect("checked above");
                entry.cancel.store(true, Ordering::SeqCst);
                entry.job.progress.cancelling = true;
                let snapshot = inner.snapshot();
                (CancelOutcome::RequestedRunning, snapshot)
            } else if let Some(index) = inner
                .waiting
                .iter()
                .position(|waiting| waiting.job.id == job_id)
            {
                let mut entry = inner.waiting.remove(index).expect("index in range");
                entry.job.status = QueueJobStatus::Cancelled;
                entry.job.finished_at = Some(now_rfc3339());
                entry.job.progress.phase = "done".to_string();
                entry.job.progress.message = "Cancelled before start".to_string();
                let task = entry.task;
                let job = entry.job;
                push_finished(&mut inner, job.clone());
                let snapshot = inner.snapshot();
                (CancelOutcome::CancelledWaiting(task, job), snapshot)
            } else if inner.finished.iter().any(|job| job.id == job_id) {
                return Err("Operation has already finished.".to_string());
            } else {
                return Err(format!("Operation not found: {job_id}"));
            }
        };

        match outcome {
            CancelOutcome::RequestedRunning => {
                self.logger.info(
                    QUEUE_CATEGORY,
                    "Operation cancel requested",
                    Some(&format!("id={job_id}")),
                );
            }
            CancelOutcome::CancelledWaiting(task, job) => {
                self.logger.warn(
                    QUEUE_CATEGORY,
                    "Operation cancelled",
                    Some(&format!("id={job_id} status=cancelled")),
                );
                self.record_cancelled(&task, &job, "Cancelled before start");
            }
        }
        (self.emit)(&snapshot);
        Ok(snapshot)
    }

    pub fn remove_waiting(&self, job_id: &str) -> Result<QueueSnapshot, String> {
        let job_id = job_id.trim();
        let (snapshot, removed) = {
            let mut inner = self.lock_inner();
            if let Some(index) = inner
                .waiting
                .iter()
                .position(|waiting| waiting.job.id == job_id)
            {
                let mut entry = inner.waiting.remove(index).expect("index in range");
                entry.job.status = QueueJobStatus::Cancelled;
                entry.job.finished_at = Some(now_rfc3339());
                entry.job.progress.phase = "done".to_string();
                entry.job.progress.message = "Removed before start".to_string();
                let task = entry.task.clone();
                let mut job_for_history = entry.job.clone();
                job_for_history.finished_at = entry.job.finished_at.clone();
                let snapshot = inner.snapshot();
                self.logger.info(
                    QUEUE_CATEGORY,
                    "Operation removed from queue",
                    Some(&format!("id={job_id}")),
                );
                (snapshot, Some((task, job_for_history)))
            } else if inner
                .active
                .as_ref()
                .is_some_and(|entry| entry.job.id == job_id)
                || inner.finished.iter().any(|job| job.id == job_id)
            {
                return Err("Only waiting operations can be removed.".to_string());
            } else {
                return Err(format!("Operation not found: {job_id}"));
            }
        };
        if let Some((task, job)) = removed {
            self.record_cancelled(&task, &job, "Removed before start");
        }
        (self.emit)(&snapshot);
        Ok(snapshot)
    }

    pub fn dismiss_finished(&self, job_id: &str) -> Result<QueueSnapshot, String> {
        let job_id = job_id.trim();
        let snapshot = {
            let mut inner = self.lock_inner();
            if let Some(index) = inner.finished.iter().position(|job| job.id == job_id) {
                inner.finished.remove(index);
                let snapshot = inner.snapshot();
                self.logger.info(
                    QUEUE_CATEGORY,
                    "Operation dismissed",
                    Some(&format!("id={job_id}")),
                );
                snapshot
            } else if inner
                .active
                .as_ref()
                .is_some_and(|entry| entry.job.id == job_id)
                || inner.waiting.iter().any(|entry| entry.job.id == job_id)
            {
                return Err("Only finished operations can be dismissed.".to_string());
            } else {
                return Err(format!("Operation not found: {job_id}"));
            }
        };
        (self.emit)(&snapshot);
        Ok(snapshot)
    }

    fn lock_inner(&self) -> std::sync::MutexGuard<'_, QueueInner> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn worker_loop(self: Arc<Self>) {
        loop {
            let next = {
                let mut inner = self.lock_inner();
                if let Some(mut entry) = inner.waiting.pop_front() {
                    entry.job.status = QueueJobStatus::Running;
                    entry.job.started_at = Some(now_rfc3339());
                    entry.job.progress.phase = "preparing".to_string();
                    entry.job.progress.message = "Preparing".to_string();
                    let info = (
                        entry.job.id.clone(),
                        entry.task.clone(),
                        entry.cancel.clone(),
                    );
                    inner.active = Some(entry);
                    Some(info)
                } else {
                    inner.worker_running = false;
                    None
                }
            };

            let Some((job_id, task, cancel)) = next else {
                break;
            };

            self.logger.info(
                QUEUE_CATEGORY,
                "Operation started",
                Some(&format!(
                    "id={job_id} kind={} plan={}",
                    task.kind(),
                    task.plan_id()
                )),
            );
            let snapshot = self.snapshot();
            (self.emit)(&snapshot);

            let executor = self.executor.clone();
            let mut last_emit = Instant::now()
                .checked_sub(Duration::from_millis(200))
                .unwrap_or_else(Instant::now);
            let mut last_key: Option<(String, usize, usize)> = None;
            let mut progress_cb = |operation_progress: &AddProgress| {
                let key = (
                    operation_progress.phase.clone(),
                    operation_progress.item_index,
                    operation_progress.file_index,
                );
                let key_changed = last_key.as_ref() != Some(&key);
                let due = last_emit.elapsed() >= PROGRESS_EMIT_INTERVAL;
                let should_emit = key_changed || due;
                self.update_progress(&job_id, operation_progress, should_emit);
                if should_emit {
                    last_key = Some(key);
                    last_emit = Instant::now();
                }
            };

            let outcome = executor(&job_id, &task, Some(cancel.as_ref()), &mut progress_cb);
            drop(progress_cb);
            self.finish_job(&job_id, outcome);
        }
    }

    fn update_progress(&self, job_id: &str, progress: &AddProgress, emit: bool) {
        let snapshot = {
            let mut inner = self.lock_inner();
            let Some(entry) = inner.active.as_mut() else {
                return;
            };
            if entry.job.id != job_id {
                return;
            }
            let cancelling = entry.job.progress.cancelling;
            let next = progress_from_add(progress, cancelling);
            entry.job.progress = next;
            if emit { Some(inner.snapshot()) } else { None }
        };
        if let Some(snapshot) = snapshot {
            (self.emit)(&snapshot);
        }
    }

    fn finish_job(&self, job_id: &str, outcome: Result<QueueOperationResult, CoreError>) {
        let (snapshot, status, result_summary, error_message, history_record, undo_source_to_mark) = {
            let mut inner = self.lock_inner();
            let Some(entry) = inner.active.take() else {
                return;
            };
            if entry.job.id != job_id {
                inner.active = Some(entry);
                return;
            }
            let task = entry.task;
            let mut job = entry.job;
            job.finished_at = Some(now_rfc3339());
            job.progress.phase = "done".to_string();
            job.progress.cancelling = false;

            let (status, result, error_message_for_record) = match outcome {
                Ok(result) => {
                    let status = if result.error().is_some() {
                        QueueJobStatus::Failed
                    } else {
                        match result.status() {
                            AddOperationStatus::Completed => QueueJobStatus::Succeeded,
                            AddOperationStatus::Cancelled => QueueJobStatus::Cancelled,
                            AddOperationStatus::Failed => QueueJobStatus::Failed,
                        }
                    };
                    let error = result.error().map(str::to_string);
                    (status, Some(result), error)
                }
                Err(error) => {
                    let message = user_error_message(&error);
                    (QueueJobStatus::Failed, None, Some(message))
                }
            };
            if status == QueueJobStatus::Succeeded {
                job.progress.percent = 100.0;
            }
            job.progress.message = match status {
                QueueJobStatus::Succeeded => "Completed".to_string(),
                QueueJobStatus::Cancelled => "Cancelled".to_string(),
                QueueJobStatus::Failed => "Failed".to_string(),
                QueueJobStatus::Waiting | QueueJobStatus::Running => String::new(),
            };
            job.status = status;
            job.error = error_message_for_record.clone();
            job.result = result.clone();
            let summary = result.as_ref().map(|result| {
                format!(
                    "id={} operation={} status={} processed={} files={} bytes={} duration_ms={}",
                    job.id,
                    task.kind(),
                    job.status_text(),
                    result_processed(result),
                    result_files(result),
                    result_bytes(result),
                    result.duration_ms()
                )
            });
            let history_record = build_history_record(
                &task,
                &job,
                result.as_ref(),
                error_message_for_record.as_deref(),
            );
            let undo_source_to_mark = match (&task, &result) {
                (QueueTask::Undo { source, .. }, Some(QueueOperationResult::Undo(undo))) => {
                    if undo.items_processed > 0 {
                        Some(source.id.clone())
                    } else {
                        None
                    }
                }
                _ => None,
            };
            let error_message = error_message_for_record;
            push_finished(&mut inner, job);
            (
                inner.snapshot(),
                status,
                summary,
                error_message,
                history_record,
                undo_source_to_mark,
            )
        };

        if let Some(history) = &self.history {
            if let Err(error) = history.record(&history_record) {
                self.logger.error(
                    "history",
                    "Failed to record operation in history",
                    Some(&format!("id={job_id} error={error}")),
                );
            }
            if let Some(source_id) = undo_source_to_mark {
                if let Err(error) = history.mark_undone(&source_id, job_id) {
                    self.logger.error(
                        "history",
                        "Failed to mark source operation undone",
                        Some(&format!("id={job_id} source={source_id} error={error}")),
                    );
                }
            }
        }

        match status {
            QueueJobStatus::Succeeded => {
                self.logger.info(
                    QUEUE_CATEGORY,
                    "Operation finished",
                    result_summary.as_deref(),
                );
            }
            QueueJobStatus::Cancelled => {
                self.logger.warn(
                    QUEUE_CATEGORY,
                    "Operation cancelled",
                    result_summary.as_deref(),
                );
            }
            QueueJobStatus::Failed => {
                let details = match (result_summary, error_message) {
                    (Some(summary), Some(error)) => format!("{summary} error={error}"),
                    (Some(summary), None) => summary,
                    (None, Some(error)) => format!("id={job_id} error={error}"),
                    (None, None) => format!("id={job_id}"),
                };
                self.logger
                    .error(QUEUE_CATEGORY, "Operation failed", Some(&details));
            }
            QueueJobStatus::Waiting | QueueJobStatus::Running => {}
        }
        (self.emit)(&snapshot);
    }

    fn record_cancelled(&self, task: &QueueTask, job: &QueueJob, message: &str) {
        if let Some(history) = &self.history {
            let record = build_history_record(task, job, None, None);
            let mut record = record;
            record.state = HistoryState::Cancelled;
            record.result_message = Some(message.to_string());
            record.reversible = false;
            record.undo_data_json = None;
            if let Err(error) = history.record(&record) {
                self.logger.error(
                    "history",
                    "Failed to record cancelled operation in history",
                    Some(&format!("id={} error={error}", job.id)),
                );
            }
        }
    }
}

fn build_history_record(
    task: &QueueTask,
    job: &QueueJob,
    result: Option<&QueueOperationResult>,
    error_message: Option<&str>,
) -> NewHistoryOperation {
    let (plan_items, plan_files, plan_bytes) = task.plan_counts();
    let mut record = NewHistoryOperation {
        id: job.id.clone(),
        created_at: job.created_at.clone(),
        started_at: job.started_at.clone(),
        finished_at: job.finished_at.clone(),
        library_root: job.root.clone(),
        library_name: library_name(&job.root),
        operation_type: task.operation_type(),
        title: job.title.clone(),
        state: HistoryState::Failed,
        plan_json: task.plan_json(),
        result_json: None,
        result_message: None,
        plan_summary: task.plan_summary(),
        affected_paths: task.affected_paths(),
        warnings: Vec::new(),
        items_count: plan_items,
        files_count: plan_files,
        bytes: plan_bytes,
        reversible: false,
        undo_data_json: None,
        undo_of: match task {
            QueueTask::Undo { source, .. } => Some(source.id.clone()),
            _ => None,
        },
        error: error_message.map(str::to_string),
    };

    let Some(result) = result else {
        record.state = if job.status == QueueJobStatus::Cancelled {
            HistoryState::Cancelled
        } else {
            HistoryState::Failed
        };
        record.result_message = Some(match record.state {
            HistoryState::Cancelled => "Cancelled".to_string(),
            _ => "Failed".to_string(),
        });
        return record;
    };

    record.result_json = serde_json::to_string(result).ok();
    let processed = result_processed(result);
    record.state = match result.status() {
        AddOperationStatus::Completed => HistoryState::Completed,
        AddOperationStatus::Cancelled => HistoryState::Cancelled,
        AddOperationStatus::Failed => {
            if processed > 0 {
                HistoryState::PartiallyCompleted
            } else {
                HistoryState::Failed
            }
        }
    };
    record.items_count = if processed > 0 { processed } else { plan_items };
    record.files_count = {
        let files = result_files(result);
        if files > 0 { files } else { plan_files }
    };
    record.bytes = {
        let bytes = result_bytes(result);
        if bytes > 0 { bytes } else { plan_bytes }
    };
    if let Some(error) = result.error() {
        record.error = Some(error.to_string());
    }
    record.result_message = Some(result_message(task, result));
    record.warnings = result_warnings(result);
    let undoable_state = matches!(
        record.state,
        HistoryState::Completed | HistoryState::PartiallyCompleted
    );
    match (task, result) {
        (_, QueueOperationResult::Add(add)) => {
            if undoable_state && !add.used_replace && !add.added_items.is_empty() {
                let data = StoredUndoData::UndoAdd {
                    added_items: add.added_items.clone(),
                    media_files: add.media_files.clone(),
                    gamelist_states: add.gamelist_states.clone(),
                    used_replace: add.used_replace,
                };
                if let Ok(json) = serde_json::to_string(&data) {
                    record.reversible = true;
                    record.undo_data_json = Some(json);
                }
            }
        }
        (_, QueueOperationResult::Trash(trash)) => {
            if undoable_state && !trash.trashed_items.is_empty() {
                let data = StoredUndoData::UndoTrash {
                    items: trash.trashed_items.clone(),
                    gamelist_hashes_after: trash.gamelist_hashes_after.clone(),
                };
                if let Ok(json) = serde_json::to_string(&data) {
                    record.reversible = true;
                    record.undo_data_json = Some(json);
                }
            }
        }
        (_, QueueOperationResult::Restore(restore)) => {
            if undoable_state && !restore.restored_items.is_empty() {
                let data = StoredUndoData::UndoRestore {
                    items: restore.restored_items.clone(),
                    gamelist_hashes_after: restore.gamelist_hashes_after.clone(),
                };
                if let Ok(json) = serde_json::to_string(&data) {
                    record.reversible = true;
                    record.undo_data_json = Some(json);
                }
            }
        }
        _ => {}
    }
    record
}

fn result_processed(result: &QueueOperationResult) -> usize {
    match result {
        QueueOperationResult::Add(add) => add.items_added + add.items_renamed + add.items_replaced,
        QueueOperationResult::Trash(trash) => trash.items_trashed,
        QueueOperationResult::Restore(restore) => restore.items_restored,
        QueueOperationResult::DeleteTrash(delete) => delete.items_deleted,
        QueueOperationResult::Undo(undo) => undo.items_processed,
    }
}

fn result_files(result: &QueueOperationResult) -> usize {
    match result {
        QueueOperationResult::Add(add) => add.files_copied,
        QueueOperationResult::Trash(trash) => trash.files_moved,
        QueueOperationResult::Restore(restore) => restore.files_moved,
        QueueOperationResult::DeleteTrash(delete) => delete.files_deleted,
        QueueOperationResult::Undo(undo) => undo.files_moved,
    }
}

fn result_bytes(result: &QueueOperationResult) -> u64 {
    match result {
        QueueOperationResult::Add(add) => add.bytes_copied,
        QueueOperationResult::Trash(trash) => trash.bytes_moved,
        QueueOperationResult::Restore(restore) => restore.bytes_moved,
        QueueOperationResult::DeleteTrash(delete) => delete.bytes_deleted,
        QueueOperationResult::Undo(undo) => undo.bytes_moved,
    }
}

fn result_warnings(result: &QueueOperationResult) -> Vec<String> {
    match result {
        QueueOperationResult::Add(add) => add.warnings.clone(),
        QueueOperationResult::Trash(trash) => trash.warnings.clone(),
        QueueOperationResult::Restore(restore) => restore.warnings.clone(),
        QueueOperationResult::DeleteTrash(delete) => delete.warnings.clone(),
        QueueOperationResult::Undo(undo) => undo.warnings.clone(),
    }
}

fn result_message(task: &QueueTask, result: &QueueOperationResult) -> String {
    match result {
        QueueOperationResult::Add(add) => match add.status {
            AddOperationStatus::Completed => format!(
                "Added {} ROMs, renamed {}, replaced {}",
                add.items_added, add.items_renamed, add.items_replaced
            ),
            AddOperationStatus::Cancelled => "Cancelled".to_string(),
            AddOperationStatus::Failed => add.error.clone().unwrap_or_else(|| "Failed".to_string()),
        },
        QueueOperationResult::Trash(trash) => match trash.status {
            AddOperationStatus::Completed => {
                format!("Moved {} items to Trash", trash.items_trashed)
            }
            AddOperationStatus::Cancelled => "Cancelled".to_string(),
            AddOperationStatus::Failed => {
                trash.error.clone().unwrap_or_else(|| "Failed".to_string())
            }
        },
        QueueOperationResult::Restore(restore) => match restore.status {
            AddOperationStatus::Completed => {
                format!("Restored {} items", restore.items_restored)
            }
            AddOperationStatus::Cancelled => "Cancelled".to_string(),
            AddOperationStatus::Failed => restore
                .error
                .clone()
                .unwrap_or_else(|| "Failed".to_string()),
        },
        QueueOperationResult::DeleteTrash(delete) => match delete.status {
            AddOperationStatus::Completed => {
                if matches!(task, QueueTask::DeleteTrash { plan } if plan.empty_trash) {
                    format!("Deleted {} items permanently", delete.items_deleted)
                } else {
                    format!("Deleted {} items permanently", delete.items_deleted)
                }
            }
            AddOperationStatus::Cancelled => "Cancelled".to_string(),
            AddOperationStatus::Failed => {
                delete.error.clone().unwrap_or_else(|| "Failed".to_string())
            }
        },
        QueueOperationResult::Undo(undo) => match undo.status {
            AddOperationStatus::Completed => {
                format!("Undid {} items", undo.items_processed)
            }
            AddOperationStatus::Cancelled => "Cancelled".to_string(),
            AddOperationStatus::Failed => {
                undo.error.clone().unwrap_or_else(|| "Failed".to_string())
            }
        },
    }
}

impl QueueJob {
    fn status_text(&self) -> &'static str {
        match self.status {
            QueueJobStatus::Waiting => "waiting",
            QueueJobStatus::Running => "running",
            QueueJobStatus::Succeeded => "succeeded",
            QueueJobStatus::Failed => "failed",
            QueueJobStatus::Cancelled => "cancelled",
        }
    }
}

fn library_name(root: &str) -> String {
    Path::new(root)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| root.to_string())
}

fn next_operation_id() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0);
    let count = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("op-{millis}-{count}")
}

fn push_finished(inner: &mut QueueInner, job: QueueJob) {
    inner.finished.push(job);
    if inner.finished.len() > FINISHED_CAP {
        let overflow = inner.finished.len() - FINISHED_CAP;
        inner.finished.drain(0..overflow);
    }
}

fn now_rfc3339() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}

fn progress_from_add(add_progress: &AddProgress, cancelling: bool) -> QueueProgress {
    let percent = if add_progress.bytes_total > 0 {
        (add_progress.bytes_done as f64 / add_progress.bytes_total as f64 * 100.0).clamp(0.0, 100.0)
    } else if add_progress.item_total > 0 {
        (add_progress.item_index as f64 / add_progress.item_total as f64 * 100.0).clamp(0.0, 100.0)
    } else {
        0.0
    };
    QueueProgress {
        percent,
        item_index: add_progress.item_index,
        item_total: add_progress.item_total,
        file_index: add_progress.file_index,
        file_total: add_progress.file_total,
        bytes_done: add_progress.bytes_done,
        bytes_total: add_progress.bytes_total,
        current_file: add_progress.current_file.clone(),
        phase: add_progress.phase.clone(),
        message: add_progress.message.clone(),
        cancelling,
    }
}

fn user_error_message(error: &CoreError) -> String {
    let text = error.to_string();
    text.strip_prefix("invalid data: ")
        .unwrap_or(&text)
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    use r36_core::add_roms::{AddPlanItem, AddPlanSummary, AddSourceFile};
    use r36_core::model::RomFormat;
    use tempfile::tempdir;

    fn test_logger() -> (tempfile::TempDir, Arc<Logger>) {
        let dir = tempdir().unwrap();
        let logger = Logger::new(dir.path().join("logs"), 1024 * 1024).unwrap();
        (dir, Arc::new(logger))
    }

    fn sample_item(id: &str, root: &str) -> AddPlanItem {
        AddPlanItem {
            id: id.to_string(),
            primary_source_path: format!("{root}/source/{id}.gba"),
            title: id.to_string(),
            format: RomFormat::SingleFile,
            system_id: Some("gba".to_string()),
            suggested_system_id: Some("gba".to_string()),
            classification_reason: "Extension .gba maps to gba".to_string(),
            classification_ambiguous: false,
            source_files: vec![AddSourceFile {
                source_path: format!("{root}/source/{id}.gba"),
                relative_name: format!("{id}.gba"),
                size_bytes: 4,
                sha256: format!("hash-{id}"),
            }],
            primary_destination_path: Some(format!("gba/{id}.gba")),
            destination_paths: vec![format!("gba/{id}.gba")],
            renamed_destination_paths: vec![format!("gba/{id} (1).gba")],
            size_bytes: 4,
            sha256: format!("hash-{id}"),
            conflict: None,
            default_action: AddItemAction::Add,
            blocked: false,
            error: None,
            warnings: Vec::new(),
            selected_by_default: true,
            metadata: None,
        }
    }

    fn sample_plan(id: &str, item_ids: &[&str]) -> AddPlan {
        let root = "/tmp/library".to_string();
        let items: Vec<AddPlanItem> = item_ids
            .iter()
            .map(|item_id| sample_item(item_id, &root))
            .collect();
        AddPlan {
            id: id.to_string(),
            root,
            created_at: "2026-01-01T00:00:00Z".to_string(),
            expires_at: "2026-01-01T00:15:00Z".to_string(),
            summary: AddPlanSummary {
                total_items: items.len(),
                total_files: items.len(),
                ready_items: items.len(),
                ..AddPlanSummary::default()
            },
            items,
            library_systems: vec!["gba".to_string()],
            available_systems: Vec::new(),
            warnings: Vec::new(),
        }
    }

    fn add_decisions(plan: &AddPlan) -> Vec<AddItemDecision> {
        plan.items
            .iter()
            .map(|item| AddItemDecision {
                item_id: item.id.clone(),
                action: AddItemAction::Add,
            })
            .collect()
    }

    fn completed_result() -> AddOperationResult {
        AddOperationResult {
            status: AddOperationStatus::Completed,
            items_added: 1,
            files_copied: 1,
            bytes_copied: 4,
            duration_ms: 1,
            ..AddOperationResult::default()
        }
    }

    fn completed_operation_result() -> QueueOperationResult {
        QueueOperationResult::Add(completed_result())
    }

    fn task_plan_id(task: &QueueTask) -> String {
        match task {
            QueueTask::Add { plan, .. } => plan.id.clone(),
            QueueTask::Trash { plan } => plan.id.clone(),
            QueueTask::Restore { plan } => plan.id.clone(),
            QueueTask::DeleteTrash { plan } => plan.id.clone(),
            QueueTask::Undo { plan, .. } => plan.id.clone(),
        }
    }

    fn add_result(job: &QueueJob) -> &AddOperationResult {
        match job.result.as_ref().expect("result") {
            QueueOperationResult::Add(result) => result,
            other => panic!("expected add result, got {other:?}"),
        }
    }

    fn noop_emit() -> QueueEmit {
        Arc::new(|_| {})
    }

    fn wait_until(mut predicate: impl FnMut() -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if predicate() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        predicate()
    }

    #[test]
    fn status_and_snapshot_serialize_snake_case() {
        let job = QueueJob {
            id: "op-0001".to_string(),
            kind: "add_roms".to_string(),
            root: "/lib".to_string(),
            title: "Add 1 ROM".to_string(),
            status: QueueJobStatus::Succeeded,
            progress: QueueProgress {
                percent: 100.0,
                item_index: 1,
                item_total: 1,
                file_index: 1,
                file_total: 1,
                bytes_done: 4,
                bytes_total: 4,
                current_file: Some("a.gba".to_string()),
                phase: "done".to_string(),
                message: "Completed".to_string(),
                cancelling: false,
            },
            created_at: "2026-01-01T00:00:00Z".to_string(),
            started_at: Some("2026-01-01T00:00:00Z".to_string()),
            finished_at: Some("2026-01-01T00:00:01Z".to_string()),
            result: Some(completed_operation_result()),
            error: None,
        };
        let snapshot = QueueSnapshot {
            active: Vec::new(),
            waiting: Vec::new(),
            finished: vec![job],
        };
        let json = serde_json::to_value(&snapshot).unwrap();
        assert_eq!(json["finished"][0]["status"], "succeeded");
        assert_eq!(json["finished"][0]["kind"], "add_roms");
        assert_eq!(json["finished"][0]["progress"]["item_index"], 1);
        assert_eq!(json["finished"][0]["progress"]["bytes_total"], 4);
        assert_eq!(json["finished"][0]["result"]["status"], "completed");
        assert_eq!(json["finished"][0]["result"]["operation"], "add");
        let roundtrip: QueueSnapshot = serde_json::from_value(json).unwrap();
        assert_eq!(roundtrip, snapshot);
    }

    #[test]
    fn enqueue_returns_waiting_job_with_metadata_and_sequential_execution() {
        let (_dir, logger) = test_logger();
        let (started_tx, started_rx) = mpsc::channel::<String>();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let release_rx = Arc::new(Mutex::new(release_rx));
        let events = Arc::new(Mutex::new(Vec::<String>::new()));

        let executor: QueueExecutor = {
            let events = events.clone();
            let release_rx = release_rx.clone();
            Arc::new(move |_job_id, task, _cancel, _progress| {
                let plan_id = task_plan_id(task);
                events.lock().unwrap().push(format!("start:{plan_id}"));
                started_tx.send(plan_id.clone()).unwrap();
                if plan_id == "plan-1" {
                    release_rx.lock().unwrap().recv().unwrap();
                }
                events
                    .lock()
                    .unwrap()
                    .push(format!("end:{}", task_plan_id(task)));
                Ok(completed_operation_result())
            })
        };

        let emitted = Arc::new(Mutex::new(Vec::<QueueSnapshot>::new()));
        let emit_events = emitted.clone();
        let emit: QueueEmit = Arc::new(move |snapshot| {
            emit_events.lock().unwrap().push(snapshot.clone());
        });
        let manager = Arc::new(QueueManager::new(logger.clone(), emit, executor));

        let plan1 = sample_plan("plan-1", &["a"]);
        let decisions1 = add_decisions(&plan1);
        let job1 = manager.enqueue_add(plan1, decisions1);
        assert!(job1.id.starts_with("op-"), "{}", job1.id);
        assert_ne!(job1.id, "op-0001");
        assert_eq!(job1.kind, "add_roms");
        assert_eq!(job1.root, "/tmp/library");
        assert_eq!(job1.title, "Add 1 ROM");
        assert_eq!(job1.status, QueueJobStatus::Waiting);
        assert_eq!(job1.progress.percent, 0.0);
        assert!(!job1.created_at.is_empty());
        assert!(job1.started_at.is_none());
        assert!(job1.finished_at.is_none());

        assert_eq!(
            started_rx.recv_timeout(Duration::from_secs(5)).unwrap(),
            "plan-1"
        );

        let plan2 = sample_plan("plan-2", &["b", "c"]);
        let decisions2 = add_decisions(&plan2);
        let job2 = manager.enqueue_add(plan2, decisions2);
        assert_ne!(job2.id, job1.id);
        assert_eq!(job2.title, "Add 2 ROMs");

        let snapshot = manager.snapshot();
        assert_eq!(snapshot.active.len(), 1);
        assert_eq!(snapshot.active[0].id, job1.id);
        assert_eq!(snapshot.active[0].status, QueueJobStatus::Running);
        assert!(snapshot.active[0].started_at.is_some());
        assert_eq!(snapshot.waiting.len(), 1);
        assert_eq!(snapshot.waiting[0].id, job2.id);
        assert_eq!(snapshot.waiting[0].status, QueueJobStatus::Waiting);
        assert!(snapshot.finished.is_empty());

        release_tx.send(()).unwrap();
        assert!(wait_until(|| manager.snapshot().finished.len() == 2));

        assert_eq!(
            *events.lock().unwrap(),
            vec![
                "start:plan-1".to_string(),
                "end:plan-1".to_string(),
                "start:plan-2".to_string(),
                "end:plan-2".to_string()
            ]
        );
        let snapshot = manager.snapshot();
        assert!(snapshot.active.is_empty());
        assert!(snapshot.waiting.is_empty());
        assert_eq!(snapshot.finished[0].id, job1.id);
        assert_eq!(snapshot.finished[1].id, job2.id);
        assert_eq!(snapshot.finished[0].status, QueueJobStatus::Succeeded);
        assert_eq!(snapshot.finished[0].progress.percent, 100.0);
        assert!(snapshot.finished[0].result.is_some());
        assert!(snapshot.finished[0].finished_at.is_some());
        assert_eq!(snapshot.finished[1].status, QueueJobStatus::Succeeded);
        assert!(!emitted.lock().unwrap().is_empty());

        let entries = logger.read_recent(100).unwrap();
        let messages: Vec<&str> = entries
            .iter()
            .filter(|entry| entry.category == "queue")
            .map(|entry| entry.message.as_str())
            .collect();
        assert!(messages.contains(&"Operation queued"));
        assert!(messages.contains(&"Operation started"));
        assert!(messages.contains(&"Operation finished"));
    }

    #[test]
    fn remove_waiting_only_removes_waiting_jobs() {
        let (_dir, logger) = test_logger();
        let (started_tx, started_rx) = mpsc::channel::<String>();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let release_rx = Arc::new(Mutex::new(release_rx));
        let events = Arc::new(Mutex::new(Vec::<String>::new()));
        let executor: QueueExecutor = {
            let events = events.clone();
            let release_rx = release_rx.clone();
            Arc::new(move |_job_id, task, _cancel, _progress| {
                let plan_id = task_plan_id(task);
                events.lock().unwrap().push(plan_id.clone());
                started_tx.send(plan_id.clone()).unwrap();
                if plan_id == "plan-1" {
                    release_rx.lock().unwrap().recv().unwrap();
                }
                Ok(completed_operation_result())
            })
        };
        let manager = Arc::new(QueueManager::new(logger.clone(), noop_emit(), executor));

        let plan1 = sample_plan("plan-1", &["a"]);
        let job1 = manager.enqueue_add(plan1.clone(), add_decisions(&plan1));
        started_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let plan2 = sample_plan("plan-2", &["b"]);
        let job2 = manager.enqueue_add(plan2.clone(), add_decisions(&plan2));

        let snapshot = manager.remove_waiting(&job2.id).unwrap();
        assert!(snapshot.waiting.is_empty());
        assert!(snapshot.finished.is_empty());
        assert_eq!(snapshot.active[0].id, job1.id);

        let err = manager.remove_waiting(&job1.id).unwrap_err();
        assert_eq!(err, "Only waiting operations can be removed.");
        let missing = manager.remove_waiting("op-9999").unwrap_err();
        assert!(missing.contains("not found"), "{missing}");

        release_tx.send(()).unwrap();
        assert!(wait_until(|| manager.snapshot().finished.len() == 1));
        assert_eq!(*events.lock().unwrap(), vec!["plan-1".to_string()]);
        let snapshot = manager.snapshot();
        assert_eq!(snapshot.finished[0].id, job1.id);
        assert!(!snapshot.finished.iter().any(|job| job.id == job2.id));

        let entries = logger.read_recent(100).unwrap();
        assert!(entries.iter().any(|entry| {
            entry.category == "queue" && entry.message == "Operation removed from queue"
        }));
    }

    #[test]
    fn cancel_waiting_job_marks_it_cancelled_and_finished() {
        let (_dir, logger) = test_logger();
        let (started_tx, started_rx) = mpsc::channel::<String>();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let release_rx = Arc::new(Mutex::new(release_rx));
        let events = Arc::new(Mutex::new(Vec::<String>::new()));
        let executor: QueueExecutor = {
            let events = events.clone();
            let release_rx = release_rx.clone();
            Arc::new(move |_job_id, task, _cancel, _progress| {
                let plan_id = task_plan_id(task);
                events.lock().unwrap().push(plan_id.clone());
                started_tx.send(plan_id.clone()).unwrap();
                if plan_id == "plan-1" {
                    release_rx.lock().unwrap().recv().unwrap();
                }
                Ok(completed_operation_result())
            })
        };
        let manager = Arc::new(QueueManager::new(logger.clone(), noop_emit(), executor));

        let plan1 = sample_plan("plan-1", &["a"]);
        manager.enqueue_add(plan1.clone(), add_decisions(&plan1));
        started_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let plan2 = sample_plan("plan-2", &["b"]);
        let job2 = manager.enqueue_add(plan2.clone(), add_decisions(&plan2));

        let snapshot = manager.request_cancel(&job2.id).unwrap();
        assert!(snapshot.waiting.is_empty());
        assert_eq!(snapshot.finished.len(), 1);
        assert_eq!(snapshot.finished[0].id, job2.id);
        assert_eq!(snapshot.finished[0].status, QueueJobStatus::Cancelled);
        assert!(snapshot.finished[0].finished_at.is_some());
        let active_id = snapshot.active[0].id.clone();
        assert!(active_id.starts_with("op-"));

        release_tx.send(()).unwrap();
        assert!(wait_until(|| manager.snapshot().finished.len() == 2));
        assert_eq!(*events.lock().unwrap(), vec!["plan-1".to_string()]);
        assert_eq!(manager.snapshot().finished[1].id, active_id);

        let err = manager.request_cancel(&active_id).unwrap_err();
        assert_eq!(err, "Operation has already finished.");
        let missing = manager.request_cancel("op-9999").unwrap_err();
        assert!(missing.contains("not found"), "{missing}");

        let entries = logger.read_recent(100).unwrap();
        assert!(
            entries.iter().any(|entry| {
                entry.category == "queue" && entry.message == "Operation cancelled"
            })
        );
    }

    #[test]
    fn cancel_running_job_sets_flag_updates_progress_and_cancels() {
        let (_dir, logger) = test_logger();
        let (ready_tx, ready_rx) = mpsc::channel::<()>();
        let executor: QueueExecutor = Arc::new(move |_job_id, _task, cancel, progress| {
            progress(&AddProgress {
                phase: "copying".to_string(),
                item_index: 1,
                item_total: 2,
                file_index: 1,
                file_total: 2,
                bytes_done: 50,
                bytes_total: 100,
                current_file: Some("a.gba".to_string()),
                message: "a.gba".to_string(),
            });
            ready_tx.send(()).unwrap();
            let cancel = cancel.expect("cancel flag");
            wait_until(|| cancel.load(Ordering::SeqCst));
            Ok(QueueOperationResult::Add(AddOperationResult {
                status: AddOperationStatus::Cancelled,
                items_skipped: 1,
                ..AddOperationResult::default()
            }))
        });
        let manager = Arc::new(QueueManager::new(logger.clone(), noop_emit(), executor));

        let plan = sample_plan("plan-1", &["a", "b"]);
        let job = manager.enqueue_add(plan.clone(), add_decisions(&plan));
        ready_rx.recv_timeout(Duration::from_secs(5)).unwrap();

        let snapshot = manager.snapshot();
        assert_eq!(snapshot.active.len(), 1);
        assert_eq!(snapshot.active[0].progress.percent, 50.0);
        assert_eq!(snapshot.active[0].progress.phase, "copying");
        assert_eq!(
            snapshot.active[0].progress.current_file.as_deref(),
            Some("a.gba")
        );
        assert!(!snapshot.active[0].progress.cancelling);

        let snapshot = manager.request_cancel(&job.id).unwrap();
        assert!(snapshot.active[0].progress.cancelling);
        assert!(wait_until(|| manager.snapshot().finished.len() == 1));
        let snapshot = manager.snapshot();
        assert!(snapshot.active.is_empty());
        assert_eq!(snapshot.finished[0].id, job.id);
        assert_eq!(snapshot.finished[0].status, QueueJobStatus::Cancelled);
        assert_eq!(snapshot.finished[0].progress.phase, "done");
        assert_eq!(snapshot.finished[0].progress.percent, 50.0);
        assert!(!snapshot.finished[0].progress.cancelling);
        assert!(snapshot.finished[0].result.is_some());

        assert!(wait_until(|| {
            logger
                .read_recent(100)
                .map(|entries| {
                    entries.iter().any(|entry| {
                        entry.category == "queue" && entry.message == "Operation cancelled"
                    })
                })
                .unwrap_or(false)
        }));
        let entries = logger.read_recent(100).unwrap();
        assert!(entries.iter().any(|entry| {
            entry.category == "queue" && entry.message == "Operation cancel requested"
        }));
    }

    #[test]
    fn progress_with_zero_bytes_uses_item_based_percent() {
        let (_dir, logger) = test_logger();
        let (ready_tx, ready_rx) = mpsc::channel::<()>();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let release_rx = Arc::new(Mutex::new(release_rx));
        let executor: QueueExecutor = Arc::new(move |_job_id, _task, _cancel, progress| {
            progress(&AddProgress {
                phase: "preparing".to_string(),
                item_index: 1,
                item_total: 4,
                file_index: 0,
                file_total: 0,
                bytes_done: 0,
                bytes_total: 0,
                current_file: None,
                message: "Preparing".to_string(),
            });
            ready_tx.send(()).unwrap();
            release_rx.lock().unwrap().recv().unwrap();
            Ok(completed_operation_result())
        });
        let manager = Arc::new(QueueManager::new(logger.clone(), noop_emit(), executor));
        let plan = sample_plan("plan-1", &["a", "b", "c", "d"]);
        manager.enqueue_add(plan.clone(), add_decisions(&plan));
        ready_rx.recv_timeout(Duration::from_secs(5)).unwrap();

        let snapshot = manager.snapshot();
        assert_eq!(snapshot.active[0].progress.percent, 25.0);
        release_tx.send(()).unwrap();
        assert!(wait_until(|| manager.snapshot().finished.len() == 1));
        assert_eq!(manager.snapshot().finished[0].progress.percent, 100.0);
    }

    #[test]
    fn failures_map_to_failed_status_with_error() {
        let (_dir, logger) = test_logger();
        let executor: QueueExecutor = Arc::new(move |_job_id, task, _cancel, _progress| {
            if task_plan_id(task) == "plan-failed-result" {
                Ok(QueueOperationResult::Add(AddOperationResult {
                    status: AddOperationStatus::Failed,
                    error: Some("disk exploded".to_string()),
                    ..AddOperationResult::default()
                }))
            } else {
                Err(CoreError::InvalidData(
                    "A destination changed since the preview. Create a new preview.".to_string(),
                ))
            }
        });
        let manager = Arc::new(QueueManager::new(logger.clone(), noop_emit(), executor));

        let plan1 = sample_plan("plan-failed-result", &["a"]);
        let job1 = manager.enqueue_add(plan1.clone(), add_decisions(&plan1));
        let plan2 = sample_plan("plan-error", &["b"]);
        let job2 = manager.enqueue_add(plan2.clone(), add_decisions(&plan2));

        assert!(wait_until(|| manager.snapshot().finished.len() == 2));
        let snapshot = manager.snapshot();
        assert_eq!(snapshot.finished[0].id, job1.id);
        assert_eq!(snapshot.finished[0].status, QueueJobStatus::Failed);
        assert_eq!(snapshot.finished[0].error.as_deref(), Some("disk exploded"));
        assert!(snapshot.finished[0].result.is_some());

        assert_eq!(snapshot.finished[1].id, job2.id);
        assert_eq!(snapshot.finished[1].status, QueueJobStatus::Failed);
        assert_eq!(
            snapshot.finished[1].error.as_deref(),
            Some("A destination changed since the preview. Create a new preview.")
        );
        assert!(snapshot.finished[1].result.is_none());

        let entries = logger.read_recent(100).unwrap();
        let failed_logs: Vec<&str> = entries
            .iter()
            .filter(|entry| entry.category == "queue" && entry.message == "Operation failed")
            .map(|entry| entry.details.as_deref().unwrap_or(""))
            .collect();
        assert_eq!(failed_logs.len(), 2);
        assert!(failed_logs[0].contains("disk exploded"));
        assert!(failed_logs[1].contains("destination changed"));
    }

    #[test]
    fn finished_jobs_are_capped_at_twenty_oldest_dropped() {
        let (_dir, logger) = test_logger();
        let executed = Arc::new(Mutex::new(Vec::<String>::new()));
        let executor: QueueExecutor = {
            let executed = executed.clone();
            Arc::new(move |_job_id, task, _cancel, _progress| {
                executed.lock().unwrap().push(task_plan_id(task));
                Ok(completed_operation_result())
            })
        };
        let manager = Arc::new(QueueManager::new(logger.clone(), noop_emit(), executor));

        let mut ids = Vec::new();
        for index in 0..25 {
            let plan = sample_plan(&format!("plan-{index}"), &["a"]);
            ids.push(manager.enqueue_add(plan.clone(), add_decisions(&plan)).id);
        }

        assert!(wait_until(|| {
            let snapshot = manager.snapshot();
            snapshot.active.is_empty()
                && snapshot.waiting.is_empty()
                && snapshot.finished.len() == 20
                && executed.lock().unwrap().len() == 25
        }));

        let snapshot = manager.snapshot();
        assert_eq!(snapshot.finished.len(), 20);
        assert_eq!(snapshot.finished.first().unwrap().id, ids[5]);
        assert_eq!(snapshot.finished.last().unwrap().id, ids[24]);

        // Dismissing one finished job removes it and leaves the rest intact.
        let dismissed = manager.dismiss_finished(&ids[5]).unwrap();
        assert_eq!(dismissed.finished.len(), 19);
        assert_eq!(dismissed.finished.first().unwrap().id, ids[6]);
        assert_eq!(
            manager.dismiss_finished(&ids[6]).unwrap().finished.len(),
            18
        );
        let missing = manager.dismiss_finished("op-9999").unwrap_err();
        assert_eq!(missing, "Operation not found: op-9999");
    }

    #[test]
    fn default_executor_completes_explicit_all_skip_plan_without_writes() {
        let (_log_dir, logger) = test_logger();
        let library_dir = tempdir().unwrap();
        let source_dir = tempdir().unwrap();
        let source_path = source_dir.path().join("Game.gba");
        std::fs::write(&source_path, b"rom-bytes").unwrap();

        let plan = r36_core::add_roms::plan_add_roms(
            library_dir.path(),
            &[source_path.to_string_lossy().into_owned()],
            &std::collections::HashMap::new(),
            Some(&logger),
        )
        .unwrap();
        assert_eq!(plan.items.len(), 1);
        let decisions = vec![AddItemDecision {
            item_id: plan.items[0].id.clone(),
            action: AddItemAction::Skip,
        }];

        let launchbox_dir = library_dir.path().join("launchbox");
        let manager = Arc::new(QueueManager::new(
            logger.clone(),
            noop_emit(),
            default_executor(logger.clone(), launchbox_dir),
        ));
        let job = manager.enqueue_add(plan, decisions);
        assert!(wait_until(|| manager.snapshot().finished.len() == 1));
        let snapshot = manager.snapshot();
        assert_eq!(snapshot.finished[0].id, job.id);
        assert_eq!(snapshot.finished[0].status, QueueJobStatus::Succeeded);
        let result = add_result(&snapshot.finished[0]);
        assert_eq!(result.status, AddOperationStatus::Completed);
        assert_eq!(result.items_skipped, 1);
        assert_eq!(result.items_added, 0);
        assert_eq!(result.files_copied, 0);
        assert!(!library_dir.path().join("gba").exists());
    }

    #[test]
    fn operation_result_union_serializes_operation_tag() {
        let result = QueueOperationResult::Trash(TrashOperationResult {
            status: AddOperationStatus::Completed,
            items_trashed: 1,
            ..TrashOperationResult::default()
        });
        let json = serde_json::to_value(&result).unwrap();
        assert_eq!(json["operation"], "trash");
        assert_eq!(json["status"], "completed");
        assert_eq!(json["items_trashed"], 1);
    }

    #[test]
    fn trash_operation_finishes_and_records_undoable_history() {
        let (log_dir, logger) = test_logger();
        let lib = tempdir().unwrap();
        std::fs::create_dir_all(lib.path().join("psx")).unwrap();
        std::fs::write(lib.path().join("psx/game.gba"), b"rom-bytes").unwrap();
        std::fs::write(
            lib.path().join("psx/gamelist.xml"),
            b"<gameList><game><path>./game.gba</path><name>Game</name></game></gameList>",
        )
        .unwrap();
        let history = Arc::new(r36_core::history::HistoryStore::open_in_memory().unwrap());
        let launchbox_dir = log_dir.path().join("launchbox");
        let manager = Arc::new(
            QueueManager::new(
                logger.clone(),
                noop_emit(),
                default_executor(logger.clone(), launchbox_dir),
            )
            .with_history(history.clone()),
        );
        let rom_id = r36_core::library::scan_library(lib.path()).unwrap().systems[0].roms[0]
            .id
            .clone();
        let plan = r36_core::trash::plan_trash(lib.path(), &[rom_id], None).unwrap();
        let job = manager.enqueue_trash(plan);
        assert!(wait_until(|| manager.snapshot().finished.len() == 1));
        let snapshot = manager.snapshot();
        assert_eq!(snapshot.finished[0].status, QueueJobStatus::Succeeded);
        let result = snapshot.finished[0].result.as_ref().unwrap();
        assert_eq!(result.status(), AddOperationStatus::Completed);
        let records = history
            .list(&r36_core::history::HistoryFilter::default())
            .unwrap();
        assert_eq!(records.len(), 1);
        let record = &records[0];
        assert_eq!(record.id, job.id);
        assert_eq!(
            record.operation_type,
            r36_core::history::HistoryOperationType::Trash
        );
        assert_eq!(record.state, r36_core::history::HistoryState::Completed);
        assert!(record.reversible);
        assert!(record.undo_data_json.is_some());
        assert!(r36_core::undo::validate_undo_quick(lib.path(), record).is_ok());
    }
}
