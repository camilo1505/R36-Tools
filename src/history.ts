// History and Trash view — persistent operation history with undo, plus the
// library Trash with restore and confirmed permanent deletion.

import { errorMessage } from "./api";
import { formatBytes, formatDateTime, formatSystemTag } from "./format";
import { createModal } from "./modal";
import { showToast } from "./toast";
import type {
  DeleteTrashPlan,
  HistoryEntry,
  HistoryOperationType,
  HistorySnapshot,
  HistoryState,
  QueueJob,
  QueueSnapshot,
  RestorePlan,
  TrashItemSummary,
  TrashSnapshot,
} from "./types";

export interface HistoryViewDeps {
  getHistorySnapshot(rootFilter?: string | null, limit?: number): Promise<HistorySnapshot>;
  getTrashSnapshot(root: string): Promise<TrashSnapshot>;
  getQueueSnapshot(): Promise<QueueSnapshot>;
  planRestore(root: string, trashIds: string[]): Promise<RestorePlan>;
  startRestoreOperation(planId: string): Promise<QueueJob>;
  planDeleteTrash(root: string, trashIds: string[], emptyTrash: boolean): Promise<DeleteTrashPlan>;
  startDeleteTrashOperation(planId: string): Promise<QueueJob>;
  planUndo(root: string, operationId: string): Promise<import("./types").UndoPlan>;
  startUndoOperation(planId: string): Promise<QueueJob>;
  getCurrentLibrary(): { root: string; name: string } | null;
  onStatus(text: string): void;
  onLibraryMutated(root: string): void;
  onSwitchToLibrary(): void;
  log(
    level: "debug" | "info" | "warn" | "error",
    category: string,
    message: string,
    details?: string,
  ): void;
}

export interface HistoryView {
  init(): Promise<void>;
  show(): void;
  hide(): void;
  refresh(): Promise<void>;
  destroy(): void;
}

type Tab = "history" | "trash";

interface ViewState {
  history: HistorySnapshot;
  trash: TrashSnapshot;
  activeTab: Tab;
  search: string;
  device: string;
  result: string;
  expanded: Set<string>;
  loading: boolean;
  error: string | null;
  busy: boolean;
}

const OP_LABELS: Record<HistoryOperationType, string> = {
  add_rom: "Add ROMs",
  trash: "Move to Trash",
  restore: "Restore",
  delete_permanent: "Delete permanently",
  empty_trash: "Empty trash",
  undo: "Undo",
  apply_metadata: "Apply metadata",
};

const STATE_LABELS: Record<HistoryState, string> = {
  completed: "Completed",
  cancelled: "Cancelled",
  failed: "Failed",
  partially_completed: "Partially completed",
};

function stateClass(state: HistoryState): string {
  switch (state) {
    case "completed": return "chip chip--success";
    case "cancelled": return "chip chip--neutral";
    case "partially_completed": return "chip chip--warning";
    default: return "chip chip--danger";
  }
}

function el<K extends keyof HTMLElementTagNameMap>(tag: K, className?: string, text?: string): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text !== undefined) node.textContent = text;
  return node;
}

export function createHistoryView(root: HTMLElement, deps: HistoryViewDeps): HistoryView {
  let state: ViewState = {
    history: { operations: [], devices: [], warnings: [] },
    trash: { root: "", items: [], total_items: 0, total_bytes: 0, warnings: [] },
    activeTab: "history",
    search: "",
    device: "",
    result: "all",
    expanded: new Set(),
    loading: false,
    error: null,
    busy: false,
  };
  let destroyed = false;
  let initialized = false;
  let eventsBound = false;

  function activeRoot(): string | null {
    return deps.getCurrentLibrary()?.root ?? null;
  }

  async function load(): Promise<void> {
    if (destroyed) return;
    state.loading = true;
    state.error = null;
    render();
    try {
      const root = activeRoot();
      const [history, trash] = await Promise.all([
        deps.getHistorySnapshot(null, 300),
        root
          ? deps.getTrashSnapshot(root)
          : Promise.resolve<TrashSnapshot>({
              root: "",
              items: [],
              total_items: 0,
              total_bytes: 0,
              warnings: [],
            }),
      ]);
      if (destroyed) return;
      state.history = history;
      state.trash = trash;
    } catch (error) {
      if (destroyed) return;
      state.error = errorMessage(error);
      deps.log("error", "ui", "Failed to load history or Trash", state.error);
    } finally {
      if (!destroyed) {
        state.loading = false;
        render();
      }
    }
  }

  function filteredHistory(): HistoryEntry[] {
    const needle = state.search.trim().toLowerCase();
    return state.history.operations.filter((op) => {
      if (state.device && op.library_name !== state.device) return false;
      if (state.result !== "all" && op.state !== state.result) return false;
      if (!needle) return true;
      const haystack = [
        op.title,
        op.operation_type,
        op.plan_summary,
        op.result_message ?? "",
        op.error ?? "",
        op.undo_reason ?? "",
        op.id,
        op.library_name,
        op.affected_paths.join(" "),
      ]
        .join(" ")
        .toLowerCase();
      return haystack.includes(needle);
    });
  }

  function render(): void {
    if (destroyed) return;
    const active = document.activeElement as HTMLElement | null;
    const focusId = active && root.contains(active) ? active.dataset.focusId : undefined;
    const selectionStart =
      active instanceof HTMLInputElement && typeof active.selectionStart === "number"
        ? active.selectionStart
        : null;

    root.innerHTML = "";
    const page = el("div", "page history-page");
    const header = el("header", "page-header");
    header.innerHTML = `
      <div class="page-header__top">
        <div>
          <p class="eyebrow">LIBRARY / HISTORY</p>
          <h1 class="page-title">History and trash</h1>
        </div>
      </div>
      <p class="page-meta">Every change made by R36Tools is recorded here.</p>
    `;
    page.appendChild(header);

    const tabs = el("div", "history-tabs");
    tabs.setAttribute("role", "tablist");
    tabs.setAttribute("aria-label", "History and trash");
    const historyTab = el("button", "history-tab", `History (${state.history.operations.length})`);
    historyTab.type = "button";
    historyTab.role = "tab";
    historyTab.id = "history-tab-history";
    historyTab.setAttribute("aria-selected", String(state.activeTab === "history"));
    historyTab.setAttribute("aria-controls", "history-panel-history");
    historyTab.tabIndex = state.activeTab === "history" ? 0 : -1;
    historyTab.dataset.historyTab = "history";
    const trashTab = el("button", "history-tab", `Trash (${state.trash.total_items})`);
    trashTab.type = "button";
    trashTab.role = "tab";
    trashTab.id = "history-tab-trash";
    trashTab.setAttribute("aria-selected", String(state.activeTab === "trash"));
    trashTab.setAttribute("aria-controls", "history-panel-trash");
    trashTab.tabIndex = state.activeTab === "trash" ? 0 : -1;
    trashTab.dataset.historyTab = "trash";
    tabs.append(historyTab, trashTab);
    page.appendChild(tabs);

    if (state.error) {
      const err = el("div", "callout callout--danger history-error");
      err.innerHTML = `
        <div class="callout__icon"><svg class="icon" aria-hidden="true"><use href="#icon-alert"></use></svg></div>
        <div class="callout__content">
          <p class="callout__title">Could not load history</p>
          <p class="callout__message"></p>
        </div>
      `;
      err.querySelector(".callout__message")!.textContent = state.error;
      page.appendChild(err);
    }

    const panel = el("div", "history-panel");
    panel.id = `history-panel-${state.activeTab}`;
    panel.setAttribute("role", "tabpanel");
    panel.setAttribute("aria-labelledby", `history-tab-${state.activeTab}`);
    panel.tabIndex = 0;
    if (state.activeTab === "history") renderHistoryPanel(panel);
    else renderTrashPanel(panel);
    page.appendChild(panel);
    root.appendChild(page);

    if (focusId) {
      const target = root.querySelector<HTMLElement>(`[data-focus-id="${CSS.escape(focusId)}"]`);
      if (target) {
        target.focus();
        if (target instanceof HTMLInputElement && selectionStart !== null) {
          target.setSelectionRange(selectionStart, selectionStart);
        }
      }
    }
  }

  function renderHistoryPanel(panel: HTMLElement): void {
    const filters = el("div", "history-filters");
    const searchWrap = el("div", "toolbar-search history-search");
    searchWrap.innerHTML = `<svg class="toolbar-search__icon icon" aria-hidden="true"><use href="#icon-search"></use></svg>`;
    const searchInput = el("input", "toolbar-search__input text-input") as HTMLInputElement;
    searchInput.type = "search";
    searchInput.placeholder = "Search history";
    searchInput.setAttribute("aria-label", "Search history");
    searchInput.value = state.search;
    searchInput.dataset.historySearch = "";
    searchInput.dataset.focusId = "history-search";
    searchWrap.appendChild(searchInput);
    filters.appendChild(searchWrap);

    const deviceSelect = el("select", "select") as HTMLSelectElement;
    deviceSelect.setAttribute("aria-label", "Filter by device");
    deviceSelect.dataset.historyDevice = "";
    deviceSelect.dataset.focusId = "history-device";
    const allDevices = el("option", undefined, "All devices");
    allDevices.value = "";
    deviceSelect.appendChild(allDevices);
    for (const device of state.history.devices) {
      const option = el("option", undefined, device);
      option.value = device;
      deviceSelect.appendChild(option);
    }
    deviceSelect.value = state.device;
    filters.appendChild(deviceSelect);

    const resultSelect = el("select", "select") as HTMLSelectElement;
    resultSelect.setAttribute("aria-label", "Filter by result");
    resultSelect.dataset.historyResult = "";
    resultSelect.dataset.focusId = "history-result";
    for (const [value, label] of [
      ["all", "All results"],
      ["completed", "Completed"],
      ["partially_completed", "Partially completed"],
      ["cancelled", "Cancelled"],
      ["failed", "Failed"],
    ]) {
      const option = el("option", undefined, label);
      option.value = value;
      resultSelect.appendChild(option);
    }
    resultSelect.value = state.result;
    filters.appendChild(resultSelect);
    panel.appendChild(filters);

    const filtered = filteredHistory();
    if (state.loading && state.history.operations.length === 0) {
      panel.appendChild(el("p", "history-empty", "Loading history…"));
      return;
    }
    if (state.history.operations.length === 0) {
      const empty = el("div", "empty-state history-empty");
      empty.innerHTML = `
        <svg class="empty-state__icon icon" aria-hidden="true"><use href="#icon-history"></use></svg>
        <h2 class="empty-state__title">No operations yet</h2>
        <p class="empty-state__text">Changes you make will be listed here.</p>
      `;
      panel.appendChild(empty);
      return;
    }
    if (filtered.length === 0) {
      const empty = el("div", "empty-state history-empty");
      empty.innerHTML = `<h2 class="empty-state__title">No history matches these filters.</h2>`;
      const clear = el("button", "btn btn--secondary", "Clear filters");
      clear.type = "button";
      clear.dataset.historyClearFilters = "";
      clear.addEventListener("click", () => {
        state.search = "";
        state.device = "";
        state.result = "all";
        render();
      });
      empty.appendChild(clear);
      panel.appendChild(empty);
      return;
    }

    const table = el("table", "data-table history-table");
    table.innerHTML = `
      <caption class="sr-only">Operation history</caption>
      <thead>
        <tr>
          <th scope="col" class="history-col-expand"><span class="sr-only">Details</span></th>
          <th scope="col">Time</th>
          <th scope="col">Operation</th>
          <th scope="col">Device</th>
          <th scope="col">Result</th>
          <th scope="col">Undo</th>
        </tr>
      </thead>
      <tbody></tbody>
    `;
    const tbody = table.querySelector("tbody")!;
    for (const op of filtered) {
      const expanded = state.expanded.has(op.id);
      const tr = el("tr", "history-row");
      tr.dataset.historyId = op.id;
      tr.dataset.expanded = String(expanded);

      const expandCell = el("td", "history-col-expand");
      const expandBtn = el("button", "icon-btn history-expand-btn");
      expandBtn.type = "button";
      expandBtn.setAttribute("aria-expanded", String(expanded));
      expandBtn.setAttribute("aria-label", `${expanded ? "Collapse" : "Expand"} details for ${op.title}`);
      expandBtn.innerHTML = `<svg class="icon icon--small" aria-hidden="true"><use href="#icon-chevron-${expanded ? "down" : "right"}"></use></svg>`;
      expandBtn.addEventListener("click", (event) => {
        event.stopPropagation();
        toggleExpanded(op.id);
      });
      expandCell.appendChild(expandBtn);
      tr.appendChild(expandCell);

      const time = el("td", "history-time");
      time.textContent = formatDateTime(op.created_at);
      tr.appendChild(time);

      const operation = el("td");
      const title = el("p", "history-operation-title", op.title);
      const kind = el("p", "history-operation-kind", OP_LABELS[op.operation_type] ?? op.operation_type);
      operation.append(title, kind);
      tr.appendChild(operation);

      const device = el("td", "mono history-device");
      device.textContent = op.library_name;
      tr.appendChild(device);

      const result = el("td");
      const chip = el("span", stateClass(op.state), STATE_LABELS[op.state]);
      result.appendChild(chip);
      tr.appendChild(result);

      const undo = el("td", "history-undo-cell");
      if (!op.reversible) {
        undo.appendChild(el("span", "history-undo-none", "—"));
      } else if (op.undo_state === "used") {
        const used = el("span", "history-undo-used", "Undone");
        used.title = op.undo_reason ?? "This operation was already undone.";
        undo.appendChild(used);
      } else {
        const undoBtn = el("button", "btn btn--ghost history-undo-btn", "Undo");
        undoBtn.type = "button";
        undoBtn.disabled = state.busy || !op.undo_available;
        undoBtn.setAttribute("aria-label", `Undo: ${op.title}`);
        if (op.undo_reason) undoBtn.title = op.undo_reason;
        undoBtn.addEventListener("click", (event) => {
          event.stopPropagation();
          void handleUndo(op);
        });
        undo.appendChild(undoBtn);
        if (!op.undo_available && op.undo_reason) {
          const reason = el("span", "history-undo-reason", op.undo_reason);
          undo.appendChild(reason);
        }
      }
      tr.appendChild(undo);

      tr.addEventListener("click", () => toggleExpanded(op.id));
      tbody.appendChild(tr);

      if (expanded) {
        const detailTr = el("tr", "history-detail-row");
        detailTr.dataset.historyDetail = op.id;
        const detailTd = el("td", "history-detail-cell");
        detailTd.colSpan = 6;
        const detail = el("div", "history-detail");
        const summary = el("p", "history-detail__summary", op.plan_summary);
        detail.appendChild(summary);
        if (op.result_message) {
          const msg = el("p", "history-detail__message", op.result_message);
          detail.appendChild(msg);
        }
        if (op.error) {
          const error = el("div", "callout callout--danger history-detail__error");
          error.innerHTML = `<div class="callout__icon"><svg class="icon" aria-hidden="true"><use href="#icon-alert"></use></svg></div><div class="callout__content"><p class="callout__title">Operation failed</p><p class="callout__message"></p></div>`;
          error.querySelector(".callout__message")!.textContent =
            `${op.error} Check the affected paths, fix the issue, then retry.`;
          detail.appendChild(error);
        }
        if (op.affected_paths.length > 0) {
          const pathsLabel = el("p", "history-detail__label", "Affected paths");
          detail.appendChild(pathsLabel);
          const list = el("ul", "history-detail__paths mono");
          for (const path of op.affected_paths) {
            list.appendChild(el("li", undefined, path));
          }
          detail.appendChild(list);
        }
        if (op.warnings.length > 0) {
          const warn = el("ul", "history-detail__warnings");
          for (const warning of op.warnings) warn.appendChild(el("li", undefined, warning));
          detail.appendChild(warn);
        }
        const meta = el("p", "history-detail__meta mono");
        meta.textContent = `Operation ${op.id} · ${op.created_at}`;
        detail.appendChild(meta);
        detailTd.appendChild(detail);
        detailTr.appendChild(detailTd);
        tbody.appendChild(detailTr);
      }
    }
    panel.appendChild(table);
  }

  function renderTrashPanel(panel: HTMLElement): void {
    const toolbar = el("div", "trash-toolbar");
    const summary = el("p", "trash-summary", `Trash · ${state.trash.total_items} item${state.trash.total_items === 1 ? "" : "s"} · ${formatBytes(state.trash.total_bytes)}`);
    const emptyBtn = el("button", "btn btn--danger", "Empty trash");
    emptyBtn.type = "button";
    emptyBtn.dataset.emptyTrash = "";
    emptyBtn.disabled = state.busy || state.trash.total_items === 0 || !activeRoot();
    emptyBtn.addEventListener("click", () => void handleEmptyTrash());
    toolbar.append(summary, emptyBtn);
    panel.appendChild(toolbar);

    if (state.loading && state.trash.items.length === 0) {
      panel.appendChild(el("p", "history-empty", "Loading Trash…"));
      return;
    }
    if (state.trash.items.length === 0) {
      const empty = el("div", "empty-state history-empty");
      empty.innerHTML = `
        <svg class="empty-state__icon icon" aria-hidden="true"><use href="#icon-trash"></use></svg>
        <h2 class="empty-state__title">Trash is empty</h2>
        <p class="empty-state__text">Items moved to Trash will appear here.</p>
      `;
      panel.appendChild(empty);
      return;
    }
    const table = el("table", "data-table trash-table");
    table.innerHTML = `
      <caption class="sr-only">Items in Trash</caption>
      <thead>
        <tr>
          <th scope="col" class="history-col-expand"><span class="sr-only">Details</span></th>
          <th scope="col">Name</th>
          <th scope="col">System</th>
          <th scope="col" class="num">Size</th>
          <th scope="col">Original path</th>
          <th scope="col">Deleted</th>
          <th scope="col">Actions</th>
        </tr>
      </thead>
      <tbody></tbody>
    `;
    const tbody = table.querySelector("tbody")!;
    for (const item of state.trash.items) {
      const expanded = state.expanded.has(`trash:${item.id}`);
      const tr = el("tr", "trash-row");
      tr.dataset.trashId = item.id;

      const expandCell = el("td", "history-col-expand");
      const expandBtn = el("button", "icon-btn history-expand-btn");
      expandBtn.type = "button";
      expandBtn.setAttribute("aria-expanded", String(expanded));
      expandBtn.setAttribute("aria-label", `${expanded ? "Collapse" : "Expand"} details for ${item.title}`);
      expandBtn.innerHTML = `<svg class="icon icon--small" aria-hidden="true"><use href="#icon-chevron-${expanded ? "down" : "right"}"></use></svg>`;
      expandBtn.addEventListener("click", (event) => {
        event.stopPropagation();
        toggleExpanded(`trash:${item.id}`);
      });
      expandCell.appendChild(expandBtn);
      tr.appendChild(expandCell);

      const name = el("td", "history-operation-title", item.title);
      tr.appendChild(name);
      const system = el("td", "mono", formatSystemTag(item.system_id));
      tr.appendChild(system);
      const size = el("td", "num", formatBytes(item.size_bytes));
      tr.appendChild(size);
      const path = el("td", "mono trash-path", item.primary_path);
      tr.appendChild(path);
      const deleted = el("td", "history-time", formatDateTime(item.created_at));
      tr.appendChild(deleted);

      const actions = el("td", "trash-actions");
      const restoreBtn = el("button", "btn btn--secondary", "Restore");
      restoreBtn.type = "button";
      restoreBtn.disabled = state.busy;
      restoreBtn.setAttribute("aria-label", `Restore: ${item.title}`);
      restoreBtn.addEventListener("click", (event) => {
        event.stopPropagation();
        void handleRestore(item);
      });
      const deleteBtn = el("button", "btn btn--danger", "Delete permanently");
      deleteBtn.type = "button";
      deleteBtn.disabled = state.busy;
      deleteBtn.setAttribute("aria-label", `Delete permanently: ${item.title}`);
      deleteBtn.addEventListener("click", (event) => {
        event.stopPropagation();
        void handleDeleteItem(item);
      });
      actions.append(restoreBtn, deleteBtn);
      tr.appendChild(actions);

      tr.addEventListener("click", () => toggleExpanded(`trash:${item.id}`));
      tbody.appendChild(tr);

      if (expanded) {
        const detailTr = el("tr", "trash-detail-row");
        const td = el("td", "history-detail-cell");
        td.colSpan = 7;
        const detail = el("div", "history-detail");
        const filesLabel = el("p", "history-detail__label", `Files (${item.files.length}) · ${item.media_count} media · operation ${item.operation_id}`);
        detail.appendChild(filesLabel);
        const list = el("ul", "history-detail__paths mono");
        for (const file of item.files) {
          const li = el("li");
          li.textContent = `${file.original_path} · ${file.kind} · ${formatBytes(file.size_bytes)}`;
          list.appendChild(li);
        }
        detail.appendChild(list);
        if (item.warnings.length > 0) {
          const warn = el("ul", "history-detail__warnings");
          for (const warning of item.warnings) warn.appendChild(el("li", undefined, warning));
          detail.appendChild(warn);
        }
        td.appendChild(detail);
        detailTr.appendChild(td);
        tbody.appendChild(detailTr);
      }
    }
    panel.appendChild(table);
  }

  function toggleExpanded(id: string): void {
    if (state.expanded.has(id)) state.expanded.delete(id);
    else state.expanded.add(id);
    render();
  }

  function bindRootEvents(): void {
    if (eventsBound) return;
    eventsBound = true;
    root.addEventListener("click", (event) => {
      const target = event.target as HTMLElement;
      const tab = target.closest<HTMLElement>("[data-history-tab]");
      if (tab?.dataset.historyTab) {
        state.activeTab = tab.dataset.historyTab as Tab;
        render();
      }
    });
    root.addEventListener("input", (event) => {
      const target = event.target as HTMLInputElement;
      if (target.dataset.historySearch !== undefined) {
        state.search = target.value;
        render();
      }
    });
    root.addEventListener("change", (event) => {
      const target = event.target as HTMLSelectElement;
      if (target.dataset.historyDevice !== undefined) {
        state.device = target.value;
        render();
      } else if (target.dataset.historyResult !== undefined) {
        state.result = target.value;
        render();
      }
    });
    root.addEventListener("keydown", (event) => {
      const target = event.target as HTMLElement;
      const tab = target.closest<HTMLElement>("[data-history-tab]");
      if (tab && (event.key === "ArrowLeft" || event.key === "ArrowRight")) {
        event.preventDefault();
        state.activeTab = state.activeTab === "history" ? "trash" : "history";
        render();
        root.querySelector<HTMLElement>(`[data-history-tab="${state.activeTab}"]`)?.focus();
        return;
      }
      const row = target.closest<HTMLElement>("[data-history-id]");
      if (row && (event.key === "Enter" || event.key === " ")) {
        if (target.closest("button")) return;
        event.preventDefault();
        toggleExpanded(row.dataset.historyId!);
      }
    });
  }

  /* ------------------------------------------------------------------ */
  /* Operation completion watcher                                        */
  /* ------------------------------------------------------------------ */

  async function waitForJob(job: QueueJob): Promise<QueueJob | null> {
    const deadline = Date.now() + 10 * 60 * 1000;
    while (!destroyed && Date.now() < deadline) {
      try {
        const snapshot = await deps.getQueueSnapshot();
        const finished = snapshot.finished.find((entry) => entry.id === job.id);
        if (finished) return finished;
        const pending = [...snapshot.active, ...snapshot.waiting].some((entry) => entry.id === job.id);
        if (!pending) return null;
      } catch {
        // Retry on transient polling failures.
      }
      await new Promise((resolve) => window.setTimeout(resolve, 250));
    }
    return null;
  }

  async function runQueued(job: QueueJob, successMessage: (done: QueueJob) => string): Promise<void> {
    state.busy = true;
    render();
    const done = await waitForJob(job);
    state.busy = false;
    if (destroyed) return;
    if (done) {
      const status = done.result?.status ?? (done.status === "succeeded" ? "completed" : done.status === "cancelled" ? "cancelled" : "failed");
      if (status === "completed") {
        showToast(successMessage(done), {
          tone: "success",
          action: { label: "View in Library", onClick: () => deps.onSwitchToLibrary() },
        });
        deps.onLibraryMutated(done.root);
      } else if (status === "cancelled") {
        showToast("Operation cancelled", { tone: "info" });
      } else {
        showToast("Operation failed", {
          tone: "error",
          details: done.error ?? done.result?.error ?? "No error details.",
        });
      }
    } else {
      showToast("Operation did not finish", { tone: "error" });
    }
    await load();
  }

  /* ------------------------------------------------------------------ */
  /* Actions                                                             */
  /* ------------------------------------------------------------------ */

  async function handleUndo(op: HistoryEntry): Promise<void> {
    const root = op.library_root;
    if (!root) {
      showToast("Undo unavailable", {
        tone: "error",
        details: "This operation has no recorded library path.",
      });
      return;
    }
    if (state.busy) return;
    try {
      const plan = await deps.planUndo(root, op.id);
      if (!plan.undoable) {
        showToast("Undo unavailable", {
          tone: "error",
          details: plan.reason ?? "This operation can no longer be undone.",
        });
        deps.log("warn", "ui", "Undo unavailable", `operation_id=${op.id} reason=${plan.reason ?? ""}`);
        await load();
        return;
      }
      openUndoDialog(plan);
    } catch (error) {
      const message = errorMessage(error);
      showToast("Could not prepare undo", { tone: "error", details: message });
      deps.log("error", "ui", "Plan undo failed", message);
    }
  }

  function openUndoDialog(plan: import("./types").UndoPlan): void {
    state.busy = true;
    let started = false;
    const modal = createModal({
      title: `Undo “${plan.operation_title}”?`,
      subtitle: "Review what will be moved before confirming.",
      className: "modal--wide history-dialog",
      onClose: () => {
        if (!started) {
          state.busy = false;
          render();
        }
      },
    });
    const facts = el("p", "history-dialog__facts",
      `${plan.summary.total_items} item${plan.summary.total_items === 1 ? "" : "s"} · ${plan.summary.total_files} files · ${formatBytes(plan.summary.total_bytes)}`);
    modal.body.appendChild(facts);
    const list = el("div", "history-dialog__changes");
    for (const item of plan.items) {
      const row = el("div", "history-dialog__change");
      const head = el("p", "history-dialog__change-head");
      head.textContent = `${item.title} · ${formatSystemTag(item.system_id)} · ${formatBytes(item.size_bytes)}`;
      row.appendChild(head);
      const paths = el("ul", "history-dialog__paths mono");
      for (const path of item.paths) paths.appendChild(el("li", undefined, path));
      row.appendChild(paths);
      list.appendChild(row);
    }
    modal.body.appendChild(list);
    const note = el("p", "history-dialog__note",
      "Undo returns the library to its state before this operation. If files or gamelist.xml changed since, R36Tools will refuse undo.");
    modal.body.appendChild(note);
    if (plan.warnings.length > 0) {
      const warn = el("ul", "history-dialog__warnings");
      for (const warning of plan.warnings) warn.appendChild(el("li", undefined, warning));
      modal.body.appendChild(warn);
    }
    const cancel = el("button", "btn btn--secondary", "Cancel");
    cancel.type = "button";
    cancel.setAttribute("data-autofocus", "");
    cancel.addEventListener("click", () => modal.close());
    const confirm = el("button", "btn btn--primary", "Undo");
    confirm.type = "button";
    confirm.addEventListener("click", () => {
      started = true;
      modal.setCloseBlocked(true);
      confirm.disabled = true;
      cancel.disabled = true;
      void (async () => {
        try {
          const job = await deps.startUndoOperation(plan.id);
          modal.close();
          await runQueued(job, (done) => {
            const count = done.result && done.result.operation === "undo" ? done.result.items_processed : 0;
            return `Undid ${count} item${count === 1 ? "" : "s"}`;
          });
        } catch (error) {
          started = false;
          modal.setCloseBlocked(false);
          confirm.disabled = false;
          cancel.disabled = false;
          state.busy = false;
          const message = errorMessage(error);
          showToast("Could not start undo", { tone: "error", details: message });
        }
      })();
    });
    modal.footer.append(cancel, confirm);
  }

  async function handleRestore(item: TrashItemSummary): Promise<void> {
    const root = activeRoot();
    if (!root) {
      showToast("Open a library first", { tone: "error" });
      return;
    }
    if (state.busy) return;
    try {
      const plan = await deps.planRestore(root, [item.id]);
      const blockedItem = plan.items.find((entry) => !entry.restorable);
      const conflicts = plan.items.flatMap((entry) => entry.conflict_paths);
      if (plan.summary.restorable_items === 0 || conflicts.length > 0) {
        openRestoreConflictDialog(conflicts, blockedItem?.error ?? null);
        return;
      }
      openRestoreDialog(plan);
    } catch (error) {
      const message = errorMessage(error);
      showToast("Could not prepare restore", { tone: "error", details: message });
      deps.log("error", "ui", "Plan restore failed", message);
    }
  }

  function openRestoreConflictDialog(paths: string[], error: string | null): void {
    const modal = createModal({
      title: "Cannot restore item",
      subtitle: paths.length > 0 ? "Original path is occupied" : undefined,
      className: "modal--confirm",
    });
    const explanation = el("p", "confirm-message",
      "Restore will not overwrite existing files. Move or rename the existing file, then try again.");
    modal.body.appendChild(explanation);
    if (paths.length > 0) {
      const list = el("ul", "history-dialog__paths mono");
      for (const path of paths) list.appendChild(el("li", undefined, path));
      modal.body.appendChild(list);
    } else if (error) {
      modal.body.appendChild(el("p", "confirm-detail mono", error));
    }
    const cancel = el("button", "btn btn--secondary", "Cancel");
    cancel.type = "button";
    cancel.setAttribute("data-autofocus", "");
    cancel.addEventListener("click", () => modal.close());
    modal.footer.appendChild(cancel);
  }

  function openRestoreDialog(plan: RestorePlan): void {
    state.busy = true;
    let started = false;
    const modal = createModal({
      title: `Restore ${plan.summary.total_items} item${plan.summary.total_items === 1 ? "" : "s"}?`,
      subtitle: "Files return to their original paths.",
      className: "modal--wide history-dialog",
      onClose: () => {
        if (!started) {
          state.busy = false;
          render();
        }
      },
    });
    const facts = el("p", "history-dialog__facts",
      `${plan.summary.total_items} item${plan.summary.total_items === 1 ? "" : "s"} · ${plan.summary.total_files} files · ${formatBytes(plan.summary.total_bytes)}`);
    modal.body.appendChild(facts);
    const list = el("div", "history-dialog__changes");
    for (const item of plan.items) {
      const row = el("div", "history-dialog__change");
      row.appendChild(el("p", "history-dialog__change-head",
        `${item.title} · ${formatSystemTag(item.system_id)} · ${formatBytes(item.size_bytes)}`));
      const paths = el("ul", "history-dialog__paths mono");
      for (const file of item.files) paths.appendChild(el("li", undefined, file.original_path));
      row.appendChild(paths);
      list.appendChild(row);
    }
    modal.body.appendChild(list);
    modal.body.appendChild(el("p", "history-dialog__note",
      "Existing files are never overwritten."));
    const cancel = el("button", "btn btn--secondary", "Cancel");
    cancel.type = "button";
    cancel.addEventListener("click", () => modal.close());
    const confirm = el("button", "btn btn--primary", "Restore");
    confirm.type = "button";
    confirm.setAttribute("data-autofocus", "");
    confirm.addEventListener("click", () => {
      started = true;
      modal.setCloseBlocked(true);
      confirm.disabled = true;
      cancel.disabled = true;
      void (async () => {
        try {
          const job = await deps.startRestoreOperation(plan.id);
          modal.close();
          await runQueued(job, (done) => {
            const count = done.result && done.result.operation === "restore" ? done.result.items_restored : 0;
            return `Restored ${count} item${count === 1 ? "" : "s"} to the library`;
          });
        } catch (error) {
          started = false;
          modal.setCloseBlocked(false);
          confirm.disabled = false;
          cancel.disabled = false;
          state.busy = false;
          showToast("Could not start restore", { tone: "error", details: errorMessage(error) });
        }
      })();
    });
    modal.footer.append(cancel, confirm);
  }

  async function handleDeleteItem(item: TrashItemSummary): Promise<void> {
    const root = activeRoot();
    if (!root || state.busy) return;
    try {
      const plan = await deps.planDeleteTrash(root, [item.id], false);
      openDeleteDialog(plan);
    } catch (error) {
      showToast("Could not prepare permanent delete", { tone: "error", details: errorMessage(error) });
    }
  }

  async function handleEmptyTrash(): Promise<void> {
    const root = activeRoot();
    if (!root || state.busy) return;
    try {
      const plan = await deps.planDeleteTrash(root, [], true);
      openDeleteDialog(plan);
    } catch (error) {
      showToast("Could not prepare empty trash", { tone: "error", details: errorMessage(error) });
    }
  }

  function openDeleteDialog(plan: DeleteTrashPlan): void {
    state.busy = true;
    let started = false;
    const count = plan.summary.total_items;
    const title = plan.empty_trash
      ? `Empty trash? (${count} item${count === 1 ? "" : "s"})`
      : `Delete ${count} item${count === 1 ? "" : "s"} permanently?`;
    const modal = createModal({
      title,
      subtitle: "Permanent deletion cannot be reversed.",
      className: "modal--wide history-dialog history-dialog--danger",
      onClose: () => {
        if (!started) {
          state.busy = false;
          render();
        }
      },
    });
    const callout = el("div", "callout callout--danger");
    callout.innerHTML = `
      <div class="callout__icon"><svg class="icon" aria-hidden="true"><use href="#icon-alert"></use></svg></div>
      <div class="callout__content">
        <p class="callout__title">This action cannot be undone.</p>
        <p class="callout__message"></p>
      </div>
    `;
    callout.querySelector(".callout__message")!.textContent =
      `${plan.summary.total_items} item${plan.summary.total_items === 1 ? "" : "s"} · ${plan.summary.total_files} files · ${formatBytes(plan.summary.total_bytes)} will be permanently deleted from this library.`;
    modal.body.appendChild(callout);
    const list = el("div", "history-dialog__changes");
    for (const item of plan.items) {
      const row = el("div", "history-dialog__change");
      row.appendChild(el("p", "history-dialog__change-head",
        `${item.title} · ${formatSystemTag(item.system_id)} · ${formatBytes(item.size_bytes)}`));
      const paths = el("ul", "history-dialog__paths mono");
      for (const file of item.files) paths.appendChild(el("li", undefined, file.original_path));
      row.appendChild(paths);
      list.appendChild(row);
    }
    modal.body.appendChild(list);

    const ackWrap = el("label", "history-dialog__ack");
    const ack = el("input") as HTMLInputElement;
    ack.type = "checkbox";
    ack.dataset.deleteAck = "";
    ackWrap.append(ack, el("span", undefined, "I understand these files will be permanently deleted"));
    modal.body.appendChild(ackWrap);

    const cancel = el("button", "btn btn--secondary", "Cancel");
    cancel.type = "button";
    cancel.setAttribute("data-autofocus", "");
    cancel.addEventListener("click", () => modal.close());
    const confirm = el("button", "btn btn--danger", "Delete permanently");
    confirm.type = "button";
    confirm.disabled = true;
    ack.addEventListener("change", () => {
      confirm.disabled = !ack.checked;
    });
    confirm.addEventListener("click", () => {
      if (!ack.checked) return;
      started = true;
      modal.setCloseBlocked(true);
      confirm.disabled = true;
      cancel.disabled = true;
      void (async () => {
        try {
          const job = await deps.startDeleteTrashOperation(plan.id);
          modal.close();
          await runQueued(job, (done) => {
            const deleted = done.result && done.result.operation === "delete_trash" ? done.result.items_deleted : 0;
            return `Deleted ${deleted} item${deleted === 1 ? "" : "s"} permanently`;
          });
        } catch (error) {
          started = false;
          modal.setCloseBlocked(false);
          confirm.disabled = !ack.checked;
          cancel.disabled = false;
          state.busy = false;
          showToast("Could not start permanent delete", { tone: "error", details: errorMessage(error) });
        }
      })();
    });
    modal.footer.append(cancel, confirm);
  }

  return {
    async init() {
      if (initialized) return;
      initialized = true;
      bindRootEvents();
      await load();
    },
    show() {
      root.hidden = false;
      deps.onStatus("Viewing history and Trash");
      if (!initialized) {
        initialized = true;
        bindRootEvents();
      }
      void load();
    },
    hide() {
      root.hidden = true;
    },
    refresh() {
      return load();
    },
    destroy() {
      destroyed = true;
      root.innerHTML = "";
    },
  };
}
