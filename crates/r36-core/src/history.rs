//! Persistent operation history backed by SQLite with schema migrations.

use std::fs;
use std::path::Path;
use std::sync::Mutex;

use chrono::{SecondsFormat, Utc};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::error::{CoreError, Result};

pub const HISTORY_CATEGORY: &str = "history";
pub const HISTORY_DB_FILE: &str = "r36tools.db";
pub const HISTORY_SCHEMA_VERSION: i64 = 1;

fn db_err(error: rusqlite::Error) -> CoreError {
    CoreError::InvalidData(format!("history database error: {error}"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HistoryState {
    Completed,
    Cancelled,
    Failed,
    PartiallyCompleted,
}

impl HistoryState {
    fn as_str(self) -> &'static str {
        match self {
            HistoryState::Completed => "completed",
            HistoryState::Cancelled => "cancelled",
            HistoryState::Failed => "failed",
            HistoryState::PartiallyCompleted => "partially_completed",
        }
    }

    fn parse(text: &str) -> Self {
        match text {
            "cancelled" => HistoryState::Cancelled,
            "failed" => HistoryState::Failed,
            "partially_completed" => HistoryState::PartiallyCompleted,
            _ => HistoryState::Completed,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UndoState {
    None,
    Available,
    Used,
    Unavailable,
}

impl UndoState {
    fn as_str(self) -> &'static str {
        match self {
            UndoState::None => "none",
            UndoState::Available => "available",
            UndoState::Used => "used",
            UndoState::Unavailable => "unavailable",
        }
    }

    fn parse(text: &str) -> Self {
        match text {
            "available" => UndoState::Available,
            "used" => UndoState::Used,
            "unavailable" => UndoState::Unavailable,
            _ => UndoState::None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HistoryOperationType {
    AddRom,
    Trash,
    Restore,
    DeletePermanent,
    EmptyTrash,
    Undo,
    ApplyMetadata,
}

impl HistoryOperationType {
    fn as_str(self) -> &'static str {
        match self {
            HistoryOperationType::AddRom => "add_rom",
            HistoryOperationType::Trash => "trash",
            HistoryOperationType::Restore => "restore",
            HistoryOperationType::DeletePermanent => "delete_permanent",
            HistoryOperationType::EmptyTrash => "empty_trash",
            HistoryOperationType::Undo => "undo",
            HistoryOperationType::ApplyMetadata => "apply_metadata",
        }
    }

    fn parse(text: &str) -> Self {
        match text {
            "trash" => HistoryOperationType::Trash,
            "restore" => HistoryOperationType::Restore,
            "delete_permanent" => HistoryOperationType::DeletePermanent,
            "empty_trash" => HistoryOperationType::EmptyTrash,
            "undo" => HistoryOperationType::Undo,
            "apply_metadata" => HistoryOperationType::ApplyMetadata,
            _ => HistoryOperationType::AddRom,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewHistoryOperation {
    pub id: String,
    pub created_at: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub library_root: String,
    pub library_name: String,
    pub operation_type: HistoryOperationType,
    pub title: String,
    pub state: HistoryState,
    pub plan_json: String,
    pub result_json: Option<String>,
    pub result_message: Option<String>,
    pub plan_summary: String,
    pub affected_paths: Vec<String>,
    pub warnings: Vec<String>,
    pub items_count: usize,
    pub files_count: usize,
    pub bytes: u64,
    pub reversible: bool,
    pub undo_data_json: Option<String>,
    pub undo_of: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HistoryOperation {
    pub id: String,
    pub created_at: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub library_root: String,
    pub library_name: String,
    pub operation_type: HistoryOperationType,
    pub title: String,
    pub state: HistoryState,
    pub plan_json: String,
    pub result_json: Option<String>,
    pub result_message: Option<String>,
    pub plan_summary: String,
    pub affected_paths: Vec<String>,
    pub warnings: Vec<String>,
    pub items_count: usize,
    pub files_count: usize,
    pub bytes: u64,
    pub reversible: bool,
    pub undo_state: UndoState,
    pub undo_reason: Option<String>,
    pub undo_data_json: Option<String>,
    pub undo_of: Option<String>,
    pub undone_by: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct HistoryFilter {
    pub library_root: Option<String>,
    pub search: Option<String>,
    pub result: Option<HistoryState>,
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub id: String,
    pub created_at: String,
    pub finished_at: Option<String>,
    pub library_root: String,
    pub library_name: String,
    pub operation_type: HistoryOperationType,
    pub title: String,
    pub state: HistoryState,
    pub result_message: Option<String>,
    pub plan_summary: String,
    pub affected_paths: Vec<String>,
    pub warnings: Vec<String>,
    pub items_count: usize,
    pub files_count: usize,
    pub bytes: u64,
    pub reversible: bool,
    pub undo_state: UndoState,
    pub undo_available: bool,
    pub undo_reason: Option<String>,
    pub undo_of: Option<String>,
    pub undone_by: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistorySnapshot {
    pub operations: Vec<HistoryEntry>,
    pub devices: Vec<String>,
    pub warnings: Vec<String>,
}

pub struct HistoryStore {
    conn: Mutex<Connection>,
}

fn now_rfc3339() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}

fn migration_sql(version: i64) -> Option<&'static str> {
    match version {
        1 => Some(
            r#"
            CREATE TABLE operations (
              id TEXT PRIMARY KEY,
              created_at TEXT NOT NULL,
              started_at TEXT,
              finished_at TEXT,
              library_root TEXT NOT NULL,
              library_name TEXT NOT NULL,
              operation_type TEXT NOT NULL,
              title TEXT NOT NULL,
              state TEXT NOT NULL,
              plan_json TEXT NOT NULL,
              result_json TEXT,
              result_message TEXT,
              plan_summary TEXT NOT NULL,
              affected_paths_json TEXT NOT NULL,
              warnings_json TEXT NOT NULL,
              items_count INTEGER NOT NULL DEFAULT 0,
              files_count INTEGER NOT NULL DEFAULT 0,
              bytes INTEGER NOT NULL DEFAULT 0,
              reversible INTEGER NOT NULL DEFAULT 0,
              undo_state TEXT NOT NULL DEFAULT 'none',
              undo_reason TEXT,
              undo_data_json TEXT,
              undo_of TEXT,
              undone_by TEXT,
              error TEXT
            );
            CREATE INDEX idx_operations_created_at ON operations(created_at DESC);
            CREATE INDEX idx_operations_library ON operations(library_root, created_at DESC);
            "#,
        ),
        _ => None,
    }
}

impl HistoryStore {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path).map_err(db_err)?;
        Self::from_connection(conn)
    }

    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory().map_err(db_err)?;
        Self::from_connection(conn)
    }

    fn from_connection(conn: Connection) -> Result<Self> {
        conn.execute_batch("PRAGMA foreign_keys = ON;")
            .map_err(db_err)?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS schema_migrations (
               version INTEGER PRIMARY KEY,
               applied_at TEXT NOT NULL
             );",
        )
        .map_err(db_err)?;

        let current: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .map_err(db_err)?;
        if current < HISTORY_SCHEMA_VERSION {
            for version in (current + 1)..=HISTORY_SCHEMA_VERSION {
                let Some(sql) = migration_sql(version) else {
                    return Err(CoreError::InvalidData(format!(
                        "missing migration for version {version}"
                    )));
                };
                conn.execute_batch("BEGIN IMMEDIATE;").map_err(db_err)?;
                let applied = (|| -> std::result::Result<(), rusqlite::Error> {
                    conn.execute_batch(sql)?;
                    conn.execute(
                        "INSERT OR REPLACE INTO schema_migrations(version, applied_at) VALUES (?1, ?2)",
                        params![version, now_rfc3339()],
                    )?;
                    conn.execute_batch(&format!("PRAGMA user_version = {version};"))?;
                    Ok(())
                })();
                match applied {
                    Ok(()) => {
                        conn.execute_batch("COMMIT;").map_err(db_err)?;
                    }
                    Err(error) => {
                        let _ = conn.execute_batch("ROLLBACK;");
                        return Err(db_err(error));
                    }
                }
            }
        }
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn schema_version(&self) -> Result<i64> {
        self.lock()
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .map_err(db_err)
    }

    pub fn record(&self, entry: &NewHistoryOperation) -> Result<HistoryOperation> {
        let affected = serde_json::to_string(&entry.affected_paths)
            .map_err(|error| CoreError::InvalidData(error.to_string()))?;
        let warnings = serde_json::to_string(&entry.warnings)
            .map_err(|error| CoreError::InvalidData(error.to_string()))?;
        let undo_state = if entry.reversible {
            UndoState::Available
        } else {
            UndoState::None
        };
        self.lock()
            .execute(
                "INSERT INTO operations (
                    id, created_at, started_at, finished_at, library_root, library_name,
                    operation_type, title, state, plan_json, result_json, result_message,
                    plan_summary, affected_paths_json, warnings_json, items_count,
                    files_count, bytes, reversible, undo_state, undo_reason,
                    undo_data_json, undo_of, undone_by, error
                 ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23,?24,?25)",
                params![
                    entry.id,
                    entry.created_at,
                    entry.started_at,
                    entry.finished_at,
                    entry.library_root,
                    entry.library_name,
                    entry.operation_type.as_str(),
                    entry.title,
                    entry.state.as_str(),
                    entry.plan_json,
                    entry.result_json,
                    entry.result_message,
                    entry.plan_summary,
                    affected,
                    warnings,
                    entry.items_count as i64,
                    entry.files_count as i64,
                    entry.bytes as i64,
                    if entry.reversible { 1_i64 } else { 0_i64 },
                    undo_state.as_str(),
                    Option::<String>::None,
                    entry.undo_data_json,
                    entry.undo_of,
                    Option::<String>::None,
                    entry.error,
                ],
            )
            .map_err(db_err)?;
        self.get(&entry.id)?
            .ok_or_else(|| CoreError::InvalidData("recorded operation not found".to_string()))
    }

    pub fn get(&self, id: &str) -> Result<Option<HistoryOperation>> {
        let conn = self.lock();
        let row = conn
            .query_row(
                "SELECT id, created_at, started_at, finished_at, library_root, library_name,
                        operation_type, title, state, plan_json, result_json, result_message,
                        plan_summary, affected_paths_json, warnings_json, items_count,
                        files_count, bytes, reversible, undo_state, undo_reason,
                        undo_data_json, undo_of, undone_by, error
                 FROM operations WHERE id = ?1",
                params![id],
                map_operation_row,
            )
            .optional()
            .map_err(db_err)?;
        row.map(parse_operation_row).transpose()
    }

    pub fn list(&self, filter: &HistoryFilter) -> Result<Vec<HistoryOperation>> {
        let limit = filter.limit.unwrap_or(200).clamp(1, 1000);
        let conn = self.lock();
        let mut stmt = conn
            .prepare(
                "SELECT id, created_at, started_at, finished_at, library_root, library_name,
                        operation_type, title, state, plan_json, result_json, result_message,
                        plan_summary, affected_paths_json, warnings_json, items_count,
                        files_count, bytes, reversible, undo_state, undo_reason,
                        undo_data_json, undo_of, undone_by, error
                 FROM operations ORDER BY created_at DESC, id DESC",
            )
            .map_err(db_err)?;
        let rows = stmt
            .query_map([], map_operation_row)
            .map_err(db_err)?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(db_err)?;
        drop(stmt);
        drop(conn);

        let search = filter
            .search
            .as_deref()
            .map(|value| value.trim().to_lowercase())
            .filter(|value| !value.is_empty());
        let mut operations = Vec::new();
        for raw in rows {
            let operation = parse_operation_row(raw)?;
            if let Some(root) = filter.library_root.as_deref()
                && !root.is_empty()
                && operation.library_root != root
            {
                continue;
            }
            if let Some(result) = filter.result
                && operation.state != result
            {
                continue;
            }
            if let Some(needle) = search.as_deref() {
                let haystack = format!(
                    "{} {} {} {} {}",
                    operation.title.to_lowercase(),
                    operation.plan_summary.to_lowercase(),
                    operation
                        .result_message
                        .as_deref()
                        .unwrap_or("")
                        .to_lowercase(),
                    operation.affected_paths.join(" ").to_lowercase(),
                    operation.library_root.to_lowercase()
                );
                if !haystack.contains(needle) {
                    continue;
                }
            }
            operations.push(operation);
            if operations.len() >= limit {
                break;
            }
        }
        Ok(operations)
    }

    pub fn mark_undone(&self, operation_id: &str, undo_operation_id: &str) -> Result<()> {
        let changed = self
            .lock()
            .execute(
                "UPDATE operations SET undo_state = ?1, undone_by = ?2, undo_reason = NULL
                 WHERE id = ?3",
                params![UndoState::Used.as_str(), undo_operation_id, operation_id],
            )
            .map_err(db_err)?;
        if changed == 0 {
            return Err(CoreError::InvalidData(format!(
                "Operation not found: {operation_id}"
            )));
        }
        Ok(())
    }

    pub fn set_undo_state(
        &self,
        operation_id: &str,
        state: UndoState,
        reason: Option<&str>,
    ) -> Result<()> {
        let changed = self
            .lock()
            .execute(
                "UPDATE operations SET undo_state = ?1, undo_reason = ?2 WHERE id = ?3",
                params![state.as_str(), reason, operation_id],
            )
            .map_err(db_err)?;
        if changed == 0 {
            return Err(CoreError::InvalidData(format!(
                "Operation not found: {operation_id}"
            )));
        }
        Ok(())
    }

    pub fn set_error(&self, id: &str, error: &str) -> Result<()> {
        self.lock()
            .execute(
                "UPDATE operations SET error = ?1 WHERE id = ?2",
                params![error, id],
            )
            .map_err(db_err)?;
        Ok(())
    }
}

struct RawOperationRow {
    id: String,
    created_at: String,
    started_at: Option<String>,
    finished_at: Option<String>,
    library_root: String,
    library_name: String,
    operation_type: String,
    title: String,
    state: String,
    plan_json: String,
    result_json: Option<String>,
    result_message: Option<String>,
    plan_summary: String,
    affected_paths_json: String,
    warnings_json: String,
    items_count: i64,
    files_count: i64,
    bytes: i64,
    reversible: i64,
    undo_state: String,
    undo_reason: Option<String>,
    undo_data_json: Option<String>,
    undo_of: Option<String>,
    undone_by: Option<String>,
    error: Option<String>,
}

fn map_operation_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawOperationRow> {
    Ok(RawOperationRow {
        id: row.get(0)?,
        created_at: row.get(1)?,
        started_at: row.get(2)?,
        finished_at: row.get(3)?,
        library_root: row.get(4)?,
        library_name: row.get(5)?,
        operation_type: row.get(6)?,
        title: row.get(7)?,
        state: row.get(8)?,
        plan_json: row.get(9)?,
        result_json: row.get(10)?,
        result_message: row.get(11)?,
        plan_summary: row.get(12)?,
        affected_paths_json: row.get(13)?,
        warnings_json: row.get(14)?,
        items_count: row.get(15)?,
        files_count: row.get(16)?,
        bytes: row.get(17)?,
        reversible: row.get(18)?,
        undo_state: row.get(19)?,
        undo_reason: row.get(20)?,
        undo_data_json: row.get(21)?,
        undo_of: row.get(22)?,
        undone_by: row.get(23)?,
        error: row.get(24)?,
    })
}

fn parse_operation_row(raw: RawOperationRow) -> Result<HistoryOperation> {
    Ok(HistoryOperation {
        id: raw.id,
        created_at: raw.created_at,
        started_at: raw.started_at,
        finished_at: raw.finished_at,
        library_root: raw.library_root,
        library_name: raw.library_name,
        operation_type: HistoryOperationType::parse(&raw.operation_type),
        title: raw.title,
        state: HistoryState::parse(&raw.state),
        plan_json: raw.plan_json,
        result_json: raw.result_json,
        result_message: raw.result_message,
        plan_summary: raw.plan_summary,
        affected_paths: serde_json::from_str(&raw.affected_paths_json).unwrap_or_default(),
        warnings: serde_json::from_str(&raw.warnings_json).unwrap_or_default(),
        items_count: raw.items_count.max(0) as usize,
        files_count: raw.files_count.max(0) as usize,
        bytes: raw.bytes.max(0) as u64,
        reversible: raw.reversible != 0,
        undo_state: UndoState::parse(&raw.undo_state),
        undo_reason: raw.undo_reason,
        undo_data_json: raw.undo_data_json,
        undo_of: raw.undo_of,
        undone_by: raw.undone_by,
        error: raw.error,
    })
}
