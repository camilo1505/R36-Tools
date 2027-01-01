// Application entry point — initializes the app shell, Library, Queue and
// Settings views.

import { createLibraryView } from "./library";
import { createLogsPanel } from "./logs";
import { createQueueView, type QueueView } from "./queue";
import { createHistoryView, type HistoryView } from "./history";
import { createSettingsView, type SettingsView } from "./settings";
import {
  chooseLibraryFolder,
  applyMetadataPlan,
  getRomImage,
  getRomMetadata,
  getLaunchBoxStatus,
  getLogs,
  getSettings,
  logEvent,
  openLibrary,
  planMetadata,
  removeLaunchBoxDatabase,
  updateLaunchBoxDatabase,
  chooseRomFiles,
  planAddRom,
  startAddOperation,
  planTrash,
  startTrashOperation,
  planRestore,
  startRestoreOperation,
  planDeleteTrash,
  startDeleteTrashOperation,
  getHistorySnapshot,
  getTrashSnapshot,
  planUndo,
  startUndoOperation,
  getQueueSnapshot,
  cancelQueueOperation,
  removeQueueOperation,
  dismissFinishedOperation,
  errorMessage,
} from "./api";
import type { LibraryInventory } from "./types";

type ViewName = "library" | "queue" | "history" | "settings";

async function bootstrap() {
  const statusText = document.querySelector<HTMLSpanElement>("[data-status-text]");
  const statusBarText = document.querySelector<HTMLSpanElement>("[data-status-bar-text]");
  const taskText = document.querySelector<HTMLElement>("[data-task-text]");
  const liveRegion = document.querySelector<HTMLElement>("[data-status-live]");
  const contextChip = document.querySelector<HTMLElement>("[data-context-chip]");
  const contextName = contextChip?.querySelector<HTMLElement>("[data-context-name]");
  const contextPath = contextChip?.querySelector<HTMLElement>("[data-context-path]");

  let libraryInventory: LibraryInventory | null = null;

  function updateStatusBar() {
    if (statusBarText) {
      const libraryLabel = libraryInventory
        ? `Local library · ${libraryInventory.root}`
        : "Local library · No library";
      statusBarText.textContent = libraryLabel;
    }
  }

  function setStatus(text: string) {
    if (statusText) statusText.textContent = text;
    updateStatusBar();
    if (taskText) taskText.textContent = text;
    // Also push to the aria-live region so screen readers announce status changes.
    if (liveRegion) {
      // Clear then set so repeated identical messages still re-announce.
      liveRegion.textContent = "";
      requestAnimationFrame(() => {
        liveRegion.textContent = text;
      });
    }
  }

  function setContext(inv: LibraryInventory | null) {
    libraryInventory = inv;
    updateStatusBar();
    if (!contextChip || !contextName || !contextPath) return;
    if (!inv) {
      contextChip.hidden = true;
      return;
    }
    contextChip.hidden = false;
    contextName.textContent = inv.name;
    contextPath.textContent = inv.root;
    contextChip.setAttribute(
      "aria-label",
      `Current library: ${inv.name}, path ${inv.root}, read-only`,
    );
    contextChip.setAttribute("title", inv.root);
  }

  function log(
    level: "debug" | "info" | "warn" | "error",
    category: string,
    message: string,
    details?: string,
  ) {
    void logEvent(level, category, message, details);
  }

  const root = document.querySelector<HTMLElement>("[data-library-root]");
  if (!root) {
    log("error", "ui", "Library root element not found");
    return;
  }
  const libraryRoot: HTMLElement = root;
  const settingsRoot = document.querySelector<HTMLElement>("[data-settings-root]");
  if (!settingsRoot) {
    log("error", "ui", "Settings root element not found");
  }
  const queueRoot = document.querySelector<HTMLElement>("[data-queue-root]");
  if (!queueRoot) {
    log("error", "ui", "Queue root element not found");
  }
  const queueBadge = document.querySelector<HTMLElement>("[data-queue-badge]");
  const historyRoot = document.querySelector<HTMLElement>("[data-history-root]");
  if (!historyRoot) {
    log("error", "ui", "History root element not found");
  }

  // Create the logs panel.
  const logsPanel = createLogsPanel(root, {
    getLogs,
    log,
    onOpenChange(open) {
      if (open) {
        setStatus("Viewing application logs");
      } else if (activeView === "settings") {
        setStatus("Viewing settings");
      } else if (activeView === "queue") {
        setStatus("Queue idle");
      } else {
        setStatus(libraryInventory ? `Library loaded: ${libraryInventory.name}` : "Ready");
      }
    },
  });

  // Wire up header Logs button.
  const headerLogsButton = document.querySelector<HTMLButtonElement>("[data-logs-button]");
  headerLogsButton?.addEventListener("click", () => {
    if (logsPanel.isOpen()) {
      logsPanel.close();
    } else {
      logsPanel.open();
    }
  });

  // Wire up status bar Logs button.
  const statusLogsButton = document.querySelector<HTMLButtonElement>("[data-status-logs-button]");
  statusLogsButton?.addEventListener("click", () => {
    if (logsPanel.isOpen()) {
      logsPanel.close();
    } else {
      logsPanel.open();
    }
  });

  let queueView: QueueView | null = null;
  let historyView: HistoryView | null = null;

  const view = createLibraryView(root, {
    chooseFolder: chooseLibraryFolder,
    openLibrary,
    getSettings,
    getRomImage,
    getRomMetadata,
    planMetadata,
    applyMetadataPlan,
    chooseRomFiles,
    planAddRom,
    startAddOperation,
    planTrash,
    startTrashOperation,
    onAddStarted: (job) => {
      queueView?.trackJob(job);
      switchView("queue");
    },
    openSettings: () => switchView("settings"),
    log,
    onStatus: setStatus,
    onLibraryChanged: setContext,
  });

  // Create the Settings view (hidden until switched to).
  let settings: SettingsView | null = null;
  if (settingsRoot) {
    settings = createSettingsView(settingsRoot, {
      getStatus: getLaunchBoxStatus,
      updateDatabase: updateLaunchBoxDatabase,
      removeDatabase: removeLaunchBoxDatabase,
      log,
      onStatus: setStatus,
    });
  }

  // Create the Queue view (hidden until switched to).
  if (queueRoot) {
    queueView = createQueueView(queueRoot, {
      getSnapshot: getQueueSnapshot,
      cancelOperation: cancelQueueOperation,
      removeOperation: removeQueueOperation,
      dismissFinished: dismissFinishedOperation,
      log,
      onStatus: setStatus,
      onFinished: (job) => {
        if (
          job.status === "succeeded" &&
          libraryInventory &&
          job.root === libraryInventory.root
        ) {
          log("debug", "ui", "Operation succeeded, reloading library", `operation_id=${job.id}`);
          void view.reload();
        }
        void historyView?.refresh();
      },
      onQueueCountChange: (count) => {
        if (queueBadge) {
          if (count > 0) {
            queueBadge.textContent = String(count);
            queueBadge.hidden = false;
          } else {
            queueBadge.textContent = "";
            queueBadge.hidden = true;
          }
        }
      },
      onGoToLibrary: () => switchView("library"),
    });
  }

  if (historyRoot) {
    historyView = createHistoryView(historyRoot, {
      getHistorySnapshot,
      getTrashSnapshot,
      getQueueSnapshot,
      planRestore,
      startRestoreOperation,
      planDeleteTrash,
      startDeleteTrashOperation,
      planUndo,
      startUndoOperation,
      getCurrentLibrary: () =>
        libraryInventory
          ? { root: libraryInventory.root, name: libraryInventory.name }
          : null,
      onStatus: setStatus,
      onLibraryMutated: (root) => {
        if (libraryInventory && libraryInventory.root === root) {
          void view.reload();
        }
      },
      onSwitchToLibrary: () => switchView("library"),
      log,
    });
  }

  // View switching between Library, Queue, History and Settings.
  let activeView: ViewName = "library";
  const railPads = document.querySelectorAll<HTMLButtonElement>(".rail-pad");

  function switchView(next: ViewName) {
    if (next === activeView) return;
    if (next === "settings" && !settings) return;
    if (next === "queue" && !queueView) return;
    if (next === "history" && !historyView) return;
    activeView = next;
    libraryRoot.hidden = next !== "library";
    if (settingsRoot) settingsRoot.hidden = next !== "settings";
    if (historyRoot) historyRoot.hidden = next !== "history";
    if (queueView) {
      if (next === "queue") queueView.show();
      else queueView.hide();
    }
    if (historyView) {
      if (next === "history") historyView.show();
      else historyView.hide();
    }
    for (const pad of railPads) {
      const padView = pad.dataset.railView;
      if (padView === next) {
        pad.setAttribute("aria-current", "page");
      } else if (padView) {
        pad.removeAttribute("aria-current");
      }
    }
    log(
      "debug",
      "ui",
      `Switched to ${
        next === "settings"
          ? "Settings"
          : next === "queue"
            ? "Queue"
            : next === "history"
              ? "History"
              : "Library"
      } view`,
    );
    if (next === "settings") {
      settings?.show();
      setStatus("Viewing settings");
      void settings?.refresh();
    } else if (next === "queue") {
      // The Queue view sets its own status via `onStatus` (progress / idle).
    } else if (next === "history") {
      // The History view sets its own status via `onStatus`.
    } else {
      setStatus(
        libraryInventory ? `Library loaded: ${libraryInventory.name}` : "Ready",
      );
    }
  }

  // Wire up rail navigation. Pads without a view mapping stay disabled.
  for (const pad of railPads) {
    const padView = pad.dataset.railView;
    if (
      padView === "library" ||
      padView === "queue" ||
      padView === "history" ||
      padView === "settings"
    ) {
      pad.addEventListener("click", () => switchView(padView));
    } else {
      const label = pad.querySelector(".rail-pad__label")?.textContent || "";
      pad.disabled = true;
      pad.setAttribute("aria-disabled", "true");
      pad.title = `${label} — available in a later phase`;
    }
  }

  // Keyboard shortcuts matching the rail titles: Ctrl+1 Library, Ctrl+3 Queue,
  // Ctrl+4 History, Ctrl+5 Settings.
  document.addEventListener("keydown", (event) => {
    if (!event.ctrlKey || event.altKey || event.metaKey) return;
    if (document.querySelector(".modal-backdrop")) return;
    if (event.key === "1") {
      event.preventDefault();
      switchView("library");
    } else if (event.key === "3") {
      event.preventDefault();
      switchView("queue");
    } else if (event.key === "4") {
      event.preventDefault();
      switchView("history");
    } else if (event.key === "5") {
      event.preventDefault();
      switchView("settings");
    }
  });

  // Register Tauri webview drag & drop once. The browser (Playwright) uses the
  // HTML5 approach on the dropzone element instead; errors are silent there.
  void (async () => {
    try {
      const { getCurrentWebview } = await import("@tauri-apps/api/webview");
      await getCurrentWebview().onDragDropEvent((event) => {
        const payload = event.payload;
        if (payload.type === "enter" || payload.type === "over") {
          if (activeView === "library" && libraryInventory) {
            view.setDragActive(true);
          }
        } else if (payload.type === "leave") {
          view.setDragActive(false);
        } else if (payload.type === "drop") {
          view.setDragActive(false);
          if (activeView === "library" && libraryInventory) {
            void view.addRomFiles(payload.paths);
          }
        }
      });
    } catch (error) {
      log("debug", "ui", "Tauri drag and drop registration skipped", errorMessage(error));
    }
  })();

  log("info", "ui", "Application started");
  setStatus("Ready");

  try {
    await settings?.init();
  } catch (error) {
    const message = errorMessage(error);
    log("error", "ui", "Settings view initialization failed", message);
  }

  try {
    await view.init();
  } catch (error) {
    const message = errorMessage(error);
    log("error", "ui", "Library view initialization failed", message);
  }

  try {
    await queueView?.init();
  } catch (error) {
    const message = errorMessage(error);
    log("error", "ui", "Queue view initialization failed", message);
  }

  try {
    await historyView?.init();
  } catch (error) {
    const message = errorMessage(error);
    log("error", "ui", "History view initialization failed", message);
  }

  // Expose views and logs panel for debugging.
  (window as unknown as { __r36LibraryView: typeof view }).__r36LibraryView = view;
  (window as unknown as { __r36LogsPanel: typeof logsPanel }).__r36LogsPanel = logsPanel;
  if (settings) {
    (window as unknown as { __r36SettingsView: typeof settings }).__r36SettingsView =
      settings;
  }
  if (queueView) {
    (window as unknown as { __r36QueueView: QueueView }).__r36QueueView = queueView;
  }
  if (historyView) {
    (window as unknown as { __r36HistoryView: HistoryView }).__r36HistoryView = historyView;
  }
}

// Handle top-level errors
try {
  void bootstrap();
} catch (error) {
  const message = errorMessage(error);
  void logEvent("error", "ui", "Bootstrap failed", message);
}
