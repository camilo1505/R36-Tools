// Application entry point — initializes the app shell and Library view.

import { createLibraryView } from "./library";
import { createLogsPanel } from "./logs";
import {
  chooseLibraryFolder,
  getLogs,
  getSettings,
  logEvent,
  openLibrary,
  errorMessage,
} from "./api";
import type { LibraryInventory } from "./types";

async function bootstrap() {
  const statusText = document.querySelector<HTMLSpanElement>("[data-status-text]");
  const statusBarText = document.querySelector<HTMLSpanElement>("[data-status-bar-text]");
  const taskText = document.querySelector<HTMLElement>("[data-task-text]");
  const liveRegion = document.querySelector<HTMLElement>("[data-status-live]");
  const contextChip = document.querySelector<HTMLElement>("[data-context-chip]");
  const contextName = contextChip?.querySelector<HTMLElement>("[data-context-name]");
  const contextPath = contextChip?.querySelector<HTMLElement>("[data-context-path]");

  let libraryInventory: LibraryInventory | null = null;

  function setStatus(text: string) {
    if (statusText) statusText.textContent = text;
    // Update status bar to show library path.
    if (statusBarText) {
      const libraryLabel = libraryInventory
        ? `Local library · ${libraryInventory.root}`
        : "Local library · No library";
      statusBarText.textContent = `${libraryLabel}`;
    }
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
    if (!contextChip || !contextName || !contextPath) return;
    if (!inv) {
      contextChip.hidden = true;
      // Update status bar to show no library.
      if (statusBarText) {
        statusBarText.textContent = "Local library · No library";
      }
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
    // Update status bar to show library path.
    if (statusBarText) {
      statusBarText.textContent = `Local library · ${inv.root}`;
    }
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

  // Create the logs panel.
  const logsPanel = createLogsPanel(root, {
    getLogs,
    log,
    onOpenChange(open) {
      if (open) {
        setStatus("Viewing application logs");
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

  const view = createLibraryView(root, {
    chooseFolder: chooseLibraryFolder,
    openLibrary,
    getSettings,
    log,
    onStatus: setStatus,
    onLibraryChanged: setContext,
  });

  // Wire up rail navigation (only Library is active)
  const railPads = document.querySelectorAll<HTMLButtonElement>(".rail-pad");
  for (const pad of railPads) {
    const label = pad.querySelector(".rail-pad__label")?.textContent || "";
    if (label.toLowerCase() !== "library") {
      pad.disabled = true;
      pad.setAttribute("aria-disabled", "true");
      pad.title = `${label} — available in a later phase`;
    }
  }

  log("info", "ui", "Application started");
  setStatus("Ready");

  try {
    await view.init();
  } catch (error) {
    const message = errorMessage(error);
    log("error", "ui", "Library view initialization failed", message);
  }

  // Expose view and logs panel for debugging.
  (window as unknown as { __r36LibraryView: typeof view }).__r36LibraryView = view;
  (window as unknown as { __r36LogsPanel: typeof logsPanel }).__r36LogsPanel = logsPanel;
}

// Handle top-level errors
try {
  void bootstrap();
} catch (error) {
  const message = errorMessage(error);
  void logEvent("error", "ui", "Bootstrap failed", message);
}
