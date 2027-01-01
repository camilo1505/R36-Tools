use r36_core::history::{
    HistoryFilter, HistoryOperationType, HistoryState, HistoryStore, NewHistoryOperation, UndoState,
};

fn sample(id: &str, root: &str, state: HistoryState, reversible: bool) -> NewHistoryOperation {
    NewHistoryOperation {
        id: id.to_string(),
        created_at: format!("2027-01-01T10:00:0{}Z", id.len() % 10),
        started_at: None,
        finished_at: Some("2027-01-01T10:00:05Z".to_string()),
        library_root: root.to_string(),
        library_name: "Library".to_string(),
        operation_type: HistoryOperationType::Trash,
        title: "Move 1 item to Trash".to_string(),
        state,
        plan_json: "{}".to_string(),
        result_json: Some("{}".to_string()),
        result_message: Some("Moved 1 item".to_string()),
        plan_summary: "1 item · 2 files".to_string(),
        affected_paths: vec!["gba/game.gba".to_string()],
        warnings: vec!["warn".to_string()],
        items_count: 1,
        files_count: 2,
        bytes: 1024,
        reversible,
        undo_data_json: reversible.then(|| "{}".to_string()),
        undo_of: None,
        error: None,
    }
}

#[test]
fn migrations_apply_and_reopen_persists() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data").join("r36tools.db");
    {
        let store = HistoryStore::open(&path).unwrap();
        assert_eq!(store.schema_version().unwrap(), 1);
        store
            .record(&sample("op-1", "/lib", HistoryState::Completed, true))
            .unwrap();
    }
    let store = HistoryStore::open(&path).unwrap();
    assert_eq!(store.schema_version().unwrap(), 1);
    let op = store.get("op-1").unwrap().unwrap();
    assert_eq!(op.title, "Move 1 item to Trash");
    assert_eq!(op.undo_state, UndoState::Available);
    assert_eq!(op.affected_paths, vec!["gba/game.gba"]);
}

#[test]
fn duplicate_id_is_rejected() {
    let store = HistoryStore::open_in_memory().unwrap();
    let entry = sample("op-1", "/lib", HistoryState::Completed, false);
    store.record(&entry).unwrap();
    assert!(store.record(&entry).is_err());
}

#[test]
fn list_filters_search_result_library_and_limit() {
    let store = HistoryStore::open_in_memory().unwrap();
    store
        .record(&sample("op-1", "/a", HistoryState::Completed, true))
        .unwrap();
    let mut failed = sample("op-2", "/a", HistoryState::Failed, false);
    failed.title = "Empty trash".to_string();
    failed.affected_paths = vec!["psx/disc.cue".to_string()];
    store.record(&failed).unwrap();
    store
        .record(&sample("op-3", "/b", HistoryState::Cancelled, false))
        .unwrap();

    assert_eq!(store.list(&HistoryFilter::default()).unwrap().len(), 3);
    let by_root = store
        .list(&HistoryFilter {
            library_root: Some("/a".to_string()),
            ..HistoryFilter::default()
        })
        .unwrap();
    assert_eq!(by_root.len(), 2);
    let by_state = store
        .list(&HistoryFilter {
            result: Some(HistoryState::Failed),
            ..HistoryFilter::default()
        })
        .unwrap();
    assert_eq!(by_state.len(), 1);
    assert_eq!(by_state[0].id, "op-2");
    let by_search = store
        .list(&HistoryFilter {
            search: Some("disc.cue".to_string()),
            ..HistoryFilter::default()
        })
        .unwrap();
    assert_eq!(by_search.len(), 1);
    let limited = store
        .list(&HistoryFilter {
            limit: Some(2),
            ..HistoryFilter::default()
        })
        .unwrap();
    assert_eq!(limited.len(), 2);
}

#[test]
fn mark_undone_updates_state_and_undone_by() {
    let store = HistoryStore::open_in_memory().unwrap();
    store
        .record(&sample("op-1", "/lib", HistoryState::Completed, true))
        .unwrap();
    store.mark_undone("op-1", "op-2").unwrap();
    let op = store.get("op-1").unwrap().unwrap();
    assert_eq!(op.undo_state, UndoState::Used);
    assert_eq!(op.undone_by.as_deref(), Some("op-2"));
    assert!(store.mark_undone("missing", "op-2").is_err());
}

#[test]
fn dto_serializes_snake_case() {
    let store = HistoryStore::open_in_memory().unwrap();
    let op = store
        .record(&sample(
            "op-1",
            "/lib",
            HistoryState::PartiallyCompleted,
            true,
        ))
        .unwrap();
    let json = serde_json::to_value(&op).unwrap();
    assert_eq!(json["operation_type"], "trash");
    assert_eq!(json["state"], "partially_completed");
    assert_eq!(json["undo_state"], "available");
    assert_eq!(json["reversible"], true);
}
