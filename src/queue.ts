// Queue view — renders the serialized operation queue (Running / Waiting /
// Finished sections), polls the backend snapshot every 250 ms while active or
// visible, listens for `queue-updated` events when running under Tauri, and
// surfaces completion toasts for operations started in this session.

import { errorMessage } from "./api";
import { formatBytes } from "./format";
import { confirmDialog } from "./modal";
import { showToast } from "./toast";
import type { OperationStatus, QueueJob, QueueOperationResult, QueueSnapshot } from "./types";

export interface QueueViewDeps {
  getSnapshot(): Promise<QueueSnapshot>;
  cancelOperation(operationId: string): Promise<QueueSnapshot>;
  removeOperation(operationId: string): Promise<QueueSnapshot>;
  dismissFinished(operationId: string): Promise<QueueSnapshot>;
  log(
    level: "debug" | "info" | "warn" | "error",
    category: string,
    message: string,
    details?: string,
  ): void;
  onStatus(text: string): void;
  onFinished(job: QueueJob): void;
  onQueueCountChange(count: number): void;
  onGoToLibrary(): void;
}

export interface QueueView {
  init(): Promise<void>;
  show(): void;
  hide(): void;
  trackJob(job: QueueJob): void;
  getSnapshot(): QueueSnapshot | null;
  destroy(): void;
}

const POLL_INTERVAL_MS = 250;

type ResultKind = OperationStatus;

function metadataSummary(result: QueueOperationResult | null): string {
  if (!result || result.operation !== "add") return "";
  const fields = result.metadata_fields_added ?? 0;
  const media = result.metadata_media_downloaded ?? 0;
  if (fields <= 0 && media <= 0) return "";
  return `metadata: ${fields} fields, ${media} media`;
}

function operationResultText(result: QueueOperationResult): string {
  switch (result.operation) {
    case "add":
      return `${result.items_added} added · ${result.items_renamed} renamed · ${result.items_replaced} replaced · ${result.files_copied} files`;
    case "trash":
      return `${result.items_trashed} moved to Trash · ${result.files_moved} files · ${formatBytes(result.bytes_moved)}`;
    case "restore":
      return `${result.items_restored} restored · ${result.files_moved} files · ${formatBytes(result.bytes_moved)}`;
    case "delete_trash":
      return `${result.items_deleted} deleted permanently · ${result.files_deleted} files · ${formatBytes(result.bytes_deleted)}`;
    case "undo":
      return `${result.items_processed} undone · ${result.files_moved} files · ${formatBytes(result.bytes_moved)}`;
  }
}

function operationTitle(kind: string): string {
  switch (kind) {
    case "add_roms": return "Add ROMs";
    case "trash": return "Move to Trash";
    case "restore": return "Restore";
    case "delete_trash": return "Permanent delete";
    case "undo": return "Undo";
    default: return "Operation";
  }
}

function resultItems(job: QueueJob): number {
  const result = job.result;
  if (!result) return 0;
  switch (result.operation) {
    case "add": return result.items_added + result.items_renamed + result.items_replaced;
    case "trash": return result.items_trashed;
    case "restore": return result.items_restored;
    case "delete_trash": return result.items_deleted;
    case "undo": return result.items_processed;
  }
}

function resultKind(job: QueueJob): ResultKind {
  const status = job.result?.status;
  if (status === "completed" || status === "cancelled" || status === "failed") {
    return status;
  }
  if (job.status === "cancelled") return "cancelled";
  if (job.status === "succeeded") return "completed";
  return "failed";
}

function chipClass(kind: ResultKind): string {
  if (kind === "completed") return "queue-chip--success";
  if (kind === "cancelled") return "queue-chip--neutral";
  return "queue-chip--danger";
}

function chipLabel(kind: ResultKind): string {
  if (kind === "completed") return "Completed";
  if (kind === "cancelled") return "Cancelled";
  return "Failed";
}

function cssEscape(value: string): string {
  return value.replace(/\\/g, "\\\\").replace(/"/g, '\\"');
}

function escapeHtml(text: string): string {
  const div = document.createElement("div");
  div.textContent = text;
  return div.innerHTML;
}

export function createQueueView(root: HTMLElement, deps: QueueViewDeps): QueueView {
  let currentSnapshot: QueueSnapshot | null = null;
  let lastKey = "";
  let lastCount = -1;
  let visible = false;
  let destroyed = false;
  let pollTimer: number | null = null;
  let pollInFlight = false;
  let eventUnlisten: (() => void) | null = null;

  // Finished job ids already processed (toast + onFinished). Seeded from the
  // first snapshot so jobs finished in a previous session never re-toast.
  let seenFinished: Set<string> | null = null;
  // Jobs started (tracked) in this session.
  const trackedIds = new Set<string>();

  /* ------------------------------------------------------------------ */
  /* Polling                                                             */
  /* ------------------------------------------------------------------ */

  function ensurePolling(): void {
    if (destroyed || pollTimer !== null) return;
    pollTimer = window.setInterval(() => {
      void tick();
    }, POLL_INTERVAL_MS);
  }

  function stopPolling(): void {
    if (pollTimer !== null) {
      window.clearInterval(pollTimer);
      pollTimer = null;
    }
  }

  function maybeStopPolling(): void {
    if (pollTimer === null) return;
    if (visible) return;
    const snapshot = currentSnapshot;
    const hasActive = (snapshot?.active.length ?? 0) > 0;
    const hasWaiting = (snapshot?.waiting.length ?? 0) > 0;
    const trackedPending = snapshot
      ? snapshot.active.concat(snapshot.waiting).some((job) => trackedIds.has(job.id))
      : false;
    if (!hasActive && !hasWaiting && !trackedPending) stopPolling();
  }

  async function tick(): Promise<void> {
    if (destroyed || pollInFlight) return;
    pollInFlight = true;
    try {
      const snapshot = await deps.getSnapshot();
      if (destroyed) return;
      applySnapshot(snapshot);
    } catch (error) {
      if (!destroyed) {
        deps.log(
          "warn",
          "queue",
          "Queue snapshot fetch failed",
          errorMessage(error),
        );
      }
    } finally {
      pollInFlight = false;
      maybeStopPolling();
    }
  }

  /* ------------------------------------------------------------------ */
  /* Tauri event listener (optional, silently skipped in browser)         */
  /* ------------------------------------------------------------------ */

  function setupEventListener(): void {
    void import("@tauri-apps/api/event")
      .then(({ listen }) => listen<QueueSnapshot>("queue-updated", (event) => {
        if (destroyed) return;
        applySnapshot(event.payload);
      }))
      .then((unlisten) => {
        eventUnlisten = unlisten;
      })
      .catch(() => {
        // Not running under Tauri (browser / Playwright). Polling still works.
      });
  }

  /* ------------------------------------------------------------------ */
  /* Snapshot handling                                                   */
  /* ------------------------------------------------------------------ */

  function refreshStatus(): void {
    if (!visible) return;
    const active = currentSnapshot?.active[0] ?? null;
    if (active) {
      deps.onStatus(`${active.title} · ${Math.round(active.progress.percent)}%`);
    } else {
      deps.onStatus("Queue idle");
    }
  }

  function notifyFinished(job: QueueJob): void {
    const kind = resultKind(job);
    const result = job.result;
    deps.log(
      "info",
      "ui",
      "Queue operation finished",
      `operation_id=${job.id} result=${kind}`,
    );
    const label = operationTitle(job.kind);
    if (kind === "completed") {
      const items = resultItems(job);
      let message = `Added ${items} ROMs to ${job.root}`;
      let details: string | undefined;
      if (result) {
        if (result.operation === "trash") {
          message = `Moved ${items} item${items === 1 ? "" : "s"} to Trash`;
          details = `${result.files_moved} files · ${formatBytes(result.bytes_moved)}`;
        } else if (result.operation === "restore") {
          message = `Restored ${items} item${items === 1 ? "" : "s"}`;
          details = `${result.files_moved} files · ${formatBytes(result.bytes_moved)}`;
        } else if (result.operation === "delete_trash") {
          message = `Deleted ${items} item${items === 1 ? "" : "s"} permanently`;
          details = `${result.files_deleted} files · ${formatBytes(result.bytes_deleted)}`;
        } else if (result.operation === "undo") {
          message = `Undid ${job.title.replace(/^Undo\s*/i, "")}`;
          details = `${result.files_moved} files · ${formatBytes(result.bytes_moved)}`;
        } else {
          details = `${result.files_copied} files · ${formatBytes(result.bytes_copied)}`;
          const metadata = metadataSummary(result);
          if (metadata) details += ` · ${metadata}`;
        }
      }
      showToast(message, { tone: "success", details });
    } else if (kind === "cancelled") {
      showToast("Operation cancelled", { tone: "info" });
    } else {
      showToast(`${label} failed`, {
        tone: "error",
        details: job.error ?? result?.error ?? "No error details.",
      });
    }
    deps.onFinished(job);
  }

  function applySnapshot(snapshot: QueueSnapshot): void {
    const key = JSON.stringify(snapshot);
    const changed = key !== lastKey;
    if (changed) lastKey = key;

    if (seenFinished === null) {
      seenFinished = new Set(
        snapshot.finished
          .map((job) => job.id)
          .filter((id) => !trackedIds.has(id)),
      );
    }

    const newlyFinished: QueueJob[] = [];
    for (const job of snapshot.finished) {
      if (!seenFinished.has(job.id)) newlyFinished.push(job);
      seenFinished.add(job.id);
    }

    currentSnapshot = snapshot;

    const count = snapshot.active.length + snapshot.waiting.length;
    if (count !== lastCount) {
      lastCount = count;
      deps.onQueueCountChange(count);
    }

    refreshStatus();

    for (const job of newlyFinished) {
      if (trackedIds.has(job.id)) notifyFinished(job);
    }

    if (changed) render();
  }

  /* ------------------------------------------------------------------ */
  /* Rendering                                                           */
  /* ------------------------------------------------------------------ */

  interface FocusRef {
    qaction: string;
    jobId: string;
  }

  function snapshotFocus(): FocusRef | null {
    const active = document.activeElement as HTMLElement | null;
    if (!active || !root.contains(active)) return null;
    const qaction = active.dataset.qaction;
    const jobId = active.dataset.jobId;
    if (!qaction || !jobId) return null;
    return { qaction, jobId };
  }

  function restoreFocus(ref: FocusRef | null): void {
    if (!ref) return;
    const el = root.querySelector<HTMLElement>(
      `[data-qaction="${cssEscape(ref.qaction)}"][data-job-id="${cssEscape(ref.jobId)}"]`,
    );
    el?.focus({ preventScroll: true });
  }

  function render(): void {
    const snapshot = currentSnapshot;
    const focusRef = snapshotFocus();

    root.innerHTML = "";

    const page = document.createElement("div");
    page.className = "page queue-page";

    const header = document.createElement("header");
    header.className = "page-header";
    const activeWaiting = snapshot
      ? snapshot.active.length + snapshot.waiting.length
      : 0;
    const eyebrow = `OPERATIONS / ${activeWaiting > 0 ? `${activeWaiting} ACTIVE` : "IDLE"}`;
    header.innerHTML = `
      <div class="page-header__top">
        <div>
          <p class="eyebrow">${eyebrow}</p>
          <h1 class="page-title">Queue</h1>
        </div>
      </div>
      <p class="page-meta">Operations run one at a time per library.</p>
    `;
    page.appendChild(header);

    const hasAny =
      !!snapshot &&
      snapshot.active.length + snapshot.waiting.length + snapshot.finished.length > 0;

    if (!hasAny) {
      page.appendChild(buildEmptyState());
    } else if (snapshot) {
      if (snapshot.active.length > 0) {
        page.appendChild(buildRunningSection(snapshot.active));
      }
      if (snapshot.waiting.length > 0) {
        page.appendChild(buildWaitingSection(snapshot.waiting));
      }
      if (snapshot.finished.length > 0) {
        page.appendChild(buildFinishedSection(snapshot.finished));
      }
    }

    root.appendChild(page);
    restoreFocus(focusRef);
  }

  function buildEmptyState(): HTMLElement {
    const empty = document.createElement("div");
    empty.className = "empty-state queue-empty";
    empty.innerHTML = `
      <svg class="empty-state__icon icon" aria-hidden="true">
        <use href="#icon-queue"></use>
      </svg>
      <h2 class="empty-state__title">No operations running</h2>
      <p class="empty-state__text">Operations you start will appear here.</p>
    `;
    const actions = document.createElement("div");
    actions.className = "empty-state__actions";
    const goButton = document.createElement("button");
    goButton.type = "button";
    goButton.className = "btn btn--secondary";
    goButton.textContent = "Go to Library";
    goButton.addEventListener("click", () => deps.onGoToLibrary());
    actions.appendChild(goButton);
    empty.appendChild(actions);
    return empty;
  }

  function buildSectionTitle(text: string): HTMLHeadingElement {
    const heading = document.createElement("h2");
    heading.className = "queue-section__title";
    heading.textContent = text;
    return heading;
  }

  function buildRunningSection(jobs: QueueJob[]): HTMLElement {
    const section = document.createElement("section");
    section.className = "queue-section";
    section.appendChild(buildSectionTitle("Running"));
    for (const job of jobs) section.appendChild(buildRunningCard(job));
    return section;
  }

  function buildRunningCard(job: QueueJob): HTMLElement {
    const card = document.createElement("article");
    card.className = "queue-card queue-card--running";
    card.dataset.jobId = job.id;

    const head = document.createElement("div");
    head.className = "queue-card__head";

    const id = document.createElement("div");
    id.className = "queue-card__id";
    id.innerHTML = `
      <span class="queue-card__op eyebrow">OP ${escapeHtml(job.id)}</span>
      <h3 class="queue-card__title">${escapeHtml(job.title)}</h3>
      <p class="queue-card__root mono">${escapeHtml(job.root)}</p>
    `;

    const stop = document.createElement("button");
    stop.type = "button";
    stop.className = "btn btn--secondary";
    stop.dataset.qaction = "stop";
    stop.dataset.jobId = job.id;
    stop.textContent = job.progress.cancelling ? "Stopping…" : "Stop operation";
    stop.disabled = job.progress.cancelling;
    stop.addEventListener("click", () => void handleStop(job));

    head.append(id, stop);
    card.appendChild(head);

    const progress = job.progress;
    const percent = Math.round(progress.percent);
    const label =
      `${percent}% · item ${progress.item_index} of ${progress.item_total} · ` +
      `${formatBytes(progress.bytes_done)} / ${formatBytes(progress.bytes_total)}`;

    const bar = document.createElement("div");
    bar.className = "progress";
    bar.setAttribute("role", "progressbar");
    bar.setAttribute("aria-valuemin", "0");
    bar.setAttribute("aria-valuemax", "100");
    bar.setAttribute("aria-valuenow", String(percent));
    bar.setAttribute("aria-valuetext", label);
    bar.setAttribute(
      "aria-label",
      progress.cancelling ? "Stopping operation" : `${job.title} progress`,
    );
    const fill = document.createElement("div");
    fill.className = "progress__bar";
    fill.style.width = `${Math.min(100, Math.max(0, percent))}%`;
    bar.appendChild(fill);

    const progressLabel = document.createElement("p");
    progressLabel.className = "queue-card__progress-label";
    progressLabel.textContent = label;

    const currentFile = document.createElement("p");
    currentFile.className = "queue-card__file mono";
    currentFile.textContent = progress.current_file ?? "";

    card.append(bar, progressLabel, currentFile);
    return card;
  }

  function buildWaitingSection(jobs: QueueJob[]): HTMLElement {
    const section = document.createElement("section");
    section.className = "queue-section";
    section.appendChild(buildSectionTitle("Waiting"));
    for (const job of jobs) section.appendChild(buildWaitingCard(job));
    return section;
  }

  function buildWaitingCard(job: QueueJob): HTMLElement {
    const card = document.createElement("article");
    card.className = "queue-card queue-card--waiting";
    card.dataset.jobId = job.id;

    const head = document.createElement("div");
    head.className = "queue-card__head";

    const id = document.createElement("div");
    id.className = "queue-card__id";
    id.innerHTML = `
      <span class="queue-card__op eyebrow">OP ${escapeHtml(job.id)}</span>
      <h3 class="queue-card__title">${escapeHtml(job.title)}</h3>
      <p class="queue-card__root mono">${escapeHtml(job.root)}</p>
    `;

    const remove = document.createElement("button");
    remove.type = "button";
    remove.className = "btn btn--ghost";
    remove.dataset.qaction = "remove";
    remove.dataset.jobId = job.id;
    remove.textContent = "Remove";
    remove.addEventListener("click", () => void handleRemove(job));

    head.append(id, remove);
    card.appendChild(head);

    const note = document.createElement("p");
    note.className = "queue-card__note";
    note.textContent = "Waiting for the current operation to finish.";
    card.appendChild(note);

    return card;
  }

  function buildFinishedSection(jobs: QueueJob[]): HTMLElement {
    const section = document.createElement("section");
    section.className = "queue-section";
    section.appendChild(buildSectionTitle("Finished"));
    const list = document.createElement("ul");
    list.className = "queue-finished";
    for (const job of jobs) list.appendChild(buildFinishedRow(job));
    section.appendChild(list);
    return section;
  }

  function buildFinishedRow(job: QueueJob): HTMLElement {
    const li = document.createElement("li");
    li.className = "queue-finished__row";
    li.dataset.jobId = job.id;

    const info = document.createElement("div");
    info.className = "queue-finished__info";

    const title = document.createElement("p");
    title.className = "queue-finished__title";
    title.textContent = job.title;
    info.appendChild(title);

    const detail = document.createElement("p");
    detail.className = "queue-finished__detail";
    const result = job.result;
    if (resultKind(job) === "failed") {
      detail.textContent = job.error ?? result?.error ?? "No error details.";
    } else if (result) {
      let text = operationResultText(result);
      const metadata = metadataSummary(result);
      if (metadata) text += ` · ${metadata}`;
      detail.textContent = text;
    } else {
      detail.textContent = "";
    }
    info.appendChild(detail);

    const chip = document.createElement("span");
    chip.className = `queue-chip ${chipClass(resultKind(job))}`;
    chip.textContent = chipLabel(resultKind(job));

    const dismiss = document.createElement("button");
    dismiss.type = "button";
    dismiss.className = "btn btn--ghost";
    dismiss.dataset.qaction = "dismiss";
    dismiss.dataset.jobId = job.id;
    dismiss.textContent = "Dismiss";
    dismiss.addEventListener("click", () => void handleDismiss(job));

    li.append(info, chip, dismiss);
    return li;
  }

  /* ------------------------------------------------------------------ */
  /* Actions                                                             */
  /* ------------------------------------------------------------------ */

  async function handleStop(job: QueueJob): Promise<void> {
    const confirmed = await confirmDialog({
      title: "Stop this operation?",
      message: `Stop \u201C${job.title}\u201D?`,
      detail:
        "Temporary files from the current item will be removed. Items already added stay in the library.",
      confirmLabel: "Stop operation",
      cancelLabel: "Keep running",
      tone: "danger",
    });
    if (!confirmed) {
      deps.log("debug", "ui", "Queue stop cancelled", `operation_id=${job.id}`);
      return;
    }
    deps.log("info", "ui", "Queue stop confirmed", `operation_id=${job.id}`);
    try {
      const snapshot = await deps.cancelOperation(job.id);
      if (destroyed) return;
      applySnapshot(snapshot);
    } catch (error) {
      const message = errorMessage(error);
      deps.log("error", "ui", "Queue stop failed", message);
      showToast("Could not stop operation", { tone: "error", details: message });
    }
  }

  async function handleRemove(job: QueueJob): Promise<void> {
    deps.log("info", "ui", "Removing queued operation", `operation_id=${job.id}`);
    try {
      const snapshot = await deps.removeOperation(job.id);
      if (destroyed) return;
      applySnapshot(snapshot);
    } catch (error) {
      const message = errorMessage(error);
      deps.log("error", "ui", "Could not remove queued operation", message);
      showToast("Could not remove operation", { tone: "error", details: message });
    }
  }

  async function handleDismiss(job: QueueJob): Promise<void> {
    deps.log("info", "ui", "Dismissing finished operation", `operation_id=${job.id}`);
    try {
      const snapshot = await deps.dismissFinished(job.id);
      if (destroyed) return;
      applySnapshot(snapshot);
    } catch (error) {
      const message = errorMessage(error);
      deps.log("error", "ui", "Could not dismiss finished operation", message);
      showToast("Could not dismiss operation", { tone: "error", details: message });
    }
  }

  /* ------------------------------------------------------------------ */
  /* Public API                                                          */
  /* ------------------------------------------------------------------ */

  return {
    async init() {
      try {
        applySnapshot(await deps.getSnapshot());
      } catch (error) {
        deps.log("warn", "queue", "Queue snapshot init failed", errorMessage(error));
      }
      ensurePolling();
      setupEventListener();
    },
    show() {
      visible = true;
      root.hidden = false;
      refreshStatus();
      ensurePolling();
      void tick();
    },
    hide() {
      visible = false;
      root.hidden = true;
      maybeStopPolling();
    },
    trackJob(job) {
      trackedIds.add(job.id);
      ensurePolling();
      void tick();
    },
    getSnapshot() {
      return currentSnapshot;
    },
    destroy() {
      destroyed = true;
      stopPolling();
      if (eventUnlisten) {
        eventUnlisten();
        eventUnlisten = null;
      }
      root.innerHTML = "";
    },
  };
}
