//! Serialized operation queue for long-running library writes.
//!
//! The queue runs one operation at a time on a dedicated background worker
//! thread, tracks progress and cancellation, keeps the last few finished jobs
//! for visibility, and emits snapshots to the frontend. The execution function
//! is injectable so tests can exercise ordering, cancellation and failure
//! handling deterministically without touching the filesystem.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{SecondsFormat, Utc};
use r36_core::add_roms::{
    AddItemAction, AddItemDecision, AddOperationResult, AddOperationStatus, AddPlan, AddProgress,
    execute_add_plan_with_metadata,
};
use r36_core::error::CoreError;
use r36_core::http::{SystemClock, UreqTransport};
use r36_core::launchbox::LaunchBoxClient;
use r36_core::logs::Logger;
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
    pub result: Option<AddOperationResult>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct QueueSnapshot {
    pub active: Vec<QueueJob>,
    pub waiting: Vec<QueueJob>,
    pub finished: Vec<QueueJob>,
}

pub type QueueEmit = Arc<dyn Fn(&QueueSnapshot) + Send + Sync>;

/// Injectable worker execution function.
pub type QueueExecutor = Arc<
    dyn Fn(
            &AddPlan,
            &[AddItemDecision],
            Option<&AtomicBool>,
            &mut dyn FnMut(&AddProgress),
        ) -> Result<AddOperationResult, CoreError>
        + Send
        + Sync,
>;

/// Production executor: delegates to the core add-plan transaction, which
/// performs the staging, rollback, cancellation and `add` category logging,
/// and applies planned LaunchBox metadata after the ROMs are copied.
pub fn default_executor(logger: Arc<Logger>, launchbox_dir: PathBuf) -> QueueExecutor {
    Arc::new(
        move |plan: &AddPlan,
              decisions: &[AddItemDecision],
              cancel: Option<&AtomicBool>,
              progress: &mut dyn FnMut(&AddProgress)| {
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
        },
    )
}

struct QueueEntry {
    job: QueueJob,
    plan: AddPlan,
    decisions: Vec<AddItemDecision>,
    cancel: Arc<AtomicBool>,
}

struct QueueInner {
    active: Option<QueueEntry>,
    waiting: VecDeque<QueueEntry>,
    finished: Vec<QueueJob>,
    worker_running: bool,
    next_id: u64,
}

impl QueueInner {
    fn snapshot(&self) -> QueueSnapshot {
        QueueSnapshot {
            active: self
                .active
                .iter()
                .map(|entry| entry.job.clone())
                .collect(),
            waiting: self
                .waiting
                .iter()
                .map(|entry| entry.job.clone())
                .collect(),
            finished: self.finished.clone(),
        }
    }
}

enum CancelOutcome {
    RequestedRunning,
    CancelledWaiting,
}

pub struct QueueManager {
    inner: Mutex<QueueInner>,
    logger: Arc<Logger>,
    emit: QueueEmit,
    executor: QueueExecutor,
}

impl QueueManager {
    pub fn new(logger: Arc<Logger>, emit: QueueEmit, executor: QueueExecutor) -> Self {
        Self {
            inner: Mutex::new(QueueInner {
                active: None,
                waiting: VecDeque::new(),
                finished: Vec::new(),
                worker_running: false,
                next_id: 1,
            }),
            logger,
            emit,
            executor,
        }
    }

    pub fn enqueue_add(
        self: &Arc<Self>,
        plan: AddPlan,
        decisions: Vec<AddItemDecision>,
    ) -> QueueJob {
        let rom_count = decisions
            .iter()
            .filter(|decision| decision.action != AddItemAction::Skip)
            .count();
        let title = if rom_count == 1 {
            "Add 1 ROM".to_string()
        } else {
            format!("Add {rom_count} ROMs")
        };

        let (job, snapshot, should_spawn) = {
            let mut inner = self.lock_inner();
            let id = format!("op-{:04}", inner.next_id);
            inner.next_id += 1;
            let created_at = now_rfc3339();
            let job = QueueJob {
                id,
                kind: "add_roms".to_string(),
                root: plan.root.clone(),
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
                plan,
                decisions,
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
                push_finished(&mut inner, entry.job);
                let snapshot = inner.snapshot();
                (CancelOutcome::CancelledWaiting, snapshot)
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
            CancelOutcome::CancelledWaiting => {
                self.logger.warn(
                    QUEUE_CATEGORY,
                    "Operation cancelled",
                    Some(&format!("id={job_id} status=cancelled")),
                );
            }
        }
        (self.emit)(&snapshot);
        Ok(snapshot)
    }

    pub fn remove_waiting(&self, job_id: &str) -> Result<QueueSnapshot, String> {
        let job_id = job_id.trim();
        let snapshot = {
            let mut inner = self.lock_inner();
            if let Some(index) = inner
                .waiting
                .iter()
                .position(|waiting| waiting.job.id == job_id)
            {
                inner.waiting.remove(index);
                let snapshot = inner.snapshot();
                self.logger.info(
                    QUEUE_CATEGORY,
                    "Operation removed from queue",
                    Some(&format!("id={job_id}")),
                );
                snapshot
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
                        entry.plan.clone(),
                        entry.decisions.clone(),
                        entry.cancel.clone(),
                    );
                    inner.active = Some(entry);
                    Some(info)
                } else {
                    inner.worker_running = false;
                    None
                }
            };

            let Some((job_id, plan, decisions, cancel)) = next else {
                break;
            };

            self.logger.info(
                QUEUE_CATEGORY,
                "Operation started",
                Some(&format!("id={job_id} kind=add_roms")),
            );
            let snapshot = self.snapshot();
            (self.emit)(&snapshot);

            let executor = self.executor.clone();
            let mut last_emit = Instant::now()
                .checked_sub(Duration::from_millis(200))
                .unwrap_or_else(Instant::now);
            let mut last_key: Option<(String, usize, usize)> = None;
            let mut progress_cb = |add_progress: &AddProgress| {
                let key = (
                    add_progress.phase.clone(),
                    add_progress.item_index,
                    add_progress.file_index,
                );
                let key_changed = last_key.as_ref() != Some(&key);
                let due = last_emit.elapsed() >= PROGRESS_EMIT_INTERVAL;
                let should_emit = key_changed || due;
                self.update_progress(&job_id, add_progress, should_emit);
                if should_emit {
                    last_key = Some(key);
                    last_emit = Instant::now();
                }
            };

            let outcome = executor(&plan, &decisions, Some(cancel.as_ref()), &mut progress_cb);
            drop(progress_cb);
            self.finish_job(&job_id, outcome);
        }
    }

    fn update_progress(&self, job_id: &str, add_progress: &AddProgress, emit: bool) {
        let snapshot = {
            let mut inner = self.lock_inner();
            let Some(entry) = inner.active.as_mut() else {
                return;
            };
            if entry.job.id != job_id {
                return;
            }
            let cancelling = entry.job.progress.cancelling;
            let next = progress_from_add(add_progress, cancelling);
            entry.job.progress = next;
            if emit {
                Some(inner.snapshot())
            } else {
                None
            }
        };
        if let Some(snapshot) = snapshot {
            (self.emit)(&snapshot);
        }
    }

    fn finish_job(&self, job_id: &str, outcome: Result<AddOperationResult, CoreError>) {
        let (snapshot, status, result_summary, error_message) = {
            let mut inner = self.lock_inner();
            let Some(entry) = inner.active.take() else {
                return;
            };
            if entry.job.id != job_id {
                // Put a mismatched entry back defensively.
                inner.active = Some(entry);
                return;
            }
            let mut job = entry.job;
            job.finished_at = Some(now_rfc3339());
            job.progress.phase = "done".to_string();
            job.progress.cancelling = false;

            match outcome {
                Ok(result) => {
                    let status = if result.error.is_some() {
                        QueueJobStatus::Failed
                    } else {
                        match result.status {
                            AddOperationStatus::Completed => QueueJobStatus::Succeeded,
                            AddOperationStatus::Cancelled => QueueJobStatus::Cancelled,
                            AddOperationStatus::Failed => QueueJobStatus::Failed,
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
                    job.error = result.error.clone();
                    let summary = format!(
                        "id={} added={} renamed={} replaced={} skipped={} files={} bytes={} duration_ms={}",
                        job.id,
                        result.items_added,
                        result.items_renamed,
                        result.items_replaced,
                        result.items_skipped,
                        result.files_copied,
                        result.bytes_copied,
                        result.duration_ms
                    );
                    job.result = Some(result);
                    let error_message = job.error.clone();
                    push_finished(&mut inner, job);
                    (inner.snapshot(), status, Some(summary), error_message)
                }
                Err(error) => {
                    let message = user_error_message(&error);
                    job.status = QueueJobStatus::Failed;
                    job.progress.message = "Failed".to_string();
                    job.error = Some(message.clone());
                    job.result = None;
                    push_finished(&mut inner, job);
                    (
                        inner.snapshot(),
                        QueueJobStatus::Failed,
                        None,
                        Some(message),
                    )
                }
            }
        };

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
            result: Some(completed_result()),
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
        assert_eq!(
            json["finished"][0]["result"]["status"], "completed"
        );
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
            Arc::new(move |plan, _decisions, _cancel, _progress| {
                events.lock().unwrap().push(format!("start:{}", plan.id));
                started_tx.send(plan.id.clone()).unwrap();
                if plan.id == "plan-1" {
                    release_rx.lock().unwrap().recv().unwrap();
                }
                events.lock().unwrap().push(format!("end:{}", plan.id));
                Ok(completed_result())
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
        assert_eq!(job1.id, "op-0001");
        assert_eq!(job1.kind, "add_roms");
        assert_eq!(job1.root, "/tmp/library");
        assert_eq!(job1.title, "Add 1 ROM");
        assert_eq!(job1.status, QueueJobStatus::Waiting);
        assert_eq!(job1.progress.percent, 0.0);
        assert!(!job1.created_at.is_empty());
        assert!(job1.started_at.is_none());
        assert!(job1.finished_at.is_none());

        assert_eq!(started_rx.recv_timeout(Duration::from_secs(5)).unwrap(), "plan-1");

        let plan2 = sample_plan("plan-2", &["b", "c"]);
        let decisions2 = add_decisions(&plan2);
        let job2 = manager.enqueue_add(plan2, decisions2);
        assert_eq!(job2.id, "op-0002");
        assert_eq!(job2.title, "Add 2 ROMs");

        let snapshot = manager.snapshot();
        assert_eq!(snapshot.active.len(), 1);
        assert_eq!(snapshot.active[0].id, "op-0001");
        assert_eq!(snapshot.active[0].status, QueueJobStatus::Running);
        assert!(snapshot.active[0].started_at.is_some());
        assert_eq!(snapshot.waiting.len(), 1);
        assert_eq!(snapshot.waiting[0].id, "op-0002");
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
        assert_eq!(snapshot.finished[0].id, "op-0001");
        assert_eq!(snapshot.finished[1].id, "op-0002");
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
            Arc::new(move |plan, _decisions, _cancel, _progress| {
                events.lock().unwrap().push(plan.id.clone());
                started_tx.send(plan.id.clone()).unwrap();
                if plan.id == "plan-1" {
                    release_rx.lock().unwrap().recv().unwrap();
                }
                Ok(completed_result())
            })
        };
        let manager = Arc::new(QueueManager::new(
            logger.clone(),
            noop_emit(),
            executor,
        ));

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
            Arc::new(move |plan, _decisions, _cancel, _progress| {
                events.lock().unwrap().push(plan.id.clone());
                started_tx.send(plan.id.clone()).unwrap();
                if plan.id == "plan-1" {
                    release_rx.lock().unwrap().recv().unwrap();
                }
                Ok(completed_result())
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
        assert_eq!(snapshot.active[0].id, "op-0001");

        release_tx.send(()).unwrap();
        assert!(wait_until(|| manager.snapshot().finished.len() == 2));
        assert_eq!(*events.lock().unwrap(), vec!["plan-1".to_string()]);
        assert_eq!(manager.snapshot().finished[1].id, "op-0001");

        let err = manager.request_cancel("op-0001").unwrap_err();
        assert_eq!(err, "Operation has already finished.");
        let missing = manager.request_cancel("op-9999").unwrap_err();
        assert!(missing.contains("not found"), "{missing}");

        let entries = logger.read_recent(100).unwrap();
        assert!(entries.iter().any(|entry| {
            entry.category == "queue" && entry.message == "Operation cancelled"
        }));
    }

    #[test]
    fn cancel_running_job_sets_flag_updates_progress_and_cancels() {
        let (_dir, logger) = test_logger();
        let (ready_tx, ready_rx) = mpsc::channel::<()>();
        let executor: QueueExecutor = Arc::new(move |_plan, _decisions, cancel, progress| {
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
            Ok(AddOperationResult {
                status: AddOperationStatus::Cancelled,
                items_skipped: 1,
                ..AddOperationResult::default()
            })
        });
        let manager = Arc::new(QueueManager::new(logger.clone(), noop_emit(), executor));

        let plan = sample_plan("plan-1", &["a", "b"]);
        let job = manager.enqueue_add(plan.clone(), add_decisions(&plan));
        ready_rx.recv_timeout(Duration::from_secs(5)).unwrap();

        let snapshot = manager.snapshot();
        assert_eq!(snapshot.active.len(), 1);
        assert_eq!(snapshot.active[0].progress.percent, 50.0);
        assert_eq!(snapshot.active[0].progress.phase, "copying");
        assert_eq!(snapshot.active[0].progress.current_file.as_deref(), Some("a.gba"));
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

        let entries = logger.read_recent(100).unwrap();
        assert!(entries.iter().any(|entry| {
            entry.category == "queue" && entry.message == "Operation cancel requested"
        }));
        assert!(entries.iter().any(|entry| {
            entry.category == "queue" && entry.message == "Operation cancelled"
        }));
    }

    #[test]
    fn progress_with_zero_bytes_uses_item_based_percent() {
        let (_dir, logger) = test_logger();
        let (ready_tx, ready_rx) = mpsc::channel::<()>();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let release_rx = Arc::new(Mutex::new(release_rx));
        let executor: QueueExecutor = Arc::new(move |_plan, _decisions, _cancel, progress| {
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
            Ok(completed_result())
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
        let executor: QueueExecutor = Arc::new(move |plan, _decisions, _cancel, _progress| {
            if plan.id == "plan-failed-result" {
                Ok(AddOperationResult {
                    status: AddOperationStatus::Failed,
                    error: Some("disk exploded".to_string()),
                    ..AddOperationResult::default()
                })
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
        assert_eq!(
            snapshot.finished[0].error.as_deref(),
            Some("disk exploded")
        );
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
            Arc::new(move |plan, _decisions, _cancel, _progress| {
                executed.lock().unwrap().push(plan.id.clone());
                Ok(completed_result())
            })
        };
        let manager = Arc::new(QueueManager::new(logger.clone(), noop_emit(), executor));

        for index in 0..25 {
            let plan = sample_plan(&format!("plan-{index}"), &["a"]);
            manager.enqueue_add(plan.clone(), add_decisions(&plan));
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
        assert_eq!(snapshot.finished.first().unwrap().id, "op-0006");
        assert_eq!(snapshot.finished.last().unwrap().id, "op-0025");

        // Dismissing one finished job removes it and leaves the rest intact.
        let dismissed = manager.dismiss_finished("op-0006").unwrap();
        assert_eq!(dismissed.finished.len(), 19);
        assert_eq!(dismissed.finished.first().unwrap().id, "op-0007");
        assert_eq!(
            manager.dismiss_finished("op-0007").unwrap().finished.len(),
            18
        );
        assert_eq!(
            manager.dismiss_finished("op-9999").unwrap_err(),
            "Operation not found: op-9999"
        );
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
        let result = snapshot.finished[0].result.as_ref().unwrap();
        assert_eq!(result.status, AddOperationStatus::Completed);
        assert_eq!(result.items_skipped, 1);
        assert_eq!(result.items_added, 0);
        assert_eq!(result.files_copied, 0);
        assert!(!library_dir.path().join("gba").exists());
    }
}
