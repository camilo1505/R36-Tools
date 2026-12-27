// Application entry point — initializes the app shell, Library and Settings views.

import { createLibraryView } from "./library";
import { createLogsPanel } from "./logs";
import { createSettingsView, type SettingsView } from "./settings";
import {
  chooseLibraryFolder,
  applyMetadataPlan,
  clearScreenscraperCache,
  clearScreenscraperCredentials,
  getRomMetadata,
  getScreenscraperStatus,
  getLogs,
  getSettings,
  logEvent,
  openLibrary,
  planMetadata,
  saveScreenscraperCredentials,
  testScreenscraperConnection,
  errorMessage,
} from "./api";
import type { LibraryInventory } from "./types";

type ViewName = "library" | "settings";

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

  // Create the logs panel.
  const logsPanel = createLogsPanel(root, {
    getLogs,
    log,
    onOpenChange(open) {
      if (open) {
        setStatus("Viewing application logs");
      } else if (activeView === "settings") {
        setStatus("Viewing settings");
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
    getRomMetadata,
    planMetadata,
    applyMetadataPlan,
    openSettings: () => switchView("settings"),
    log,
    onStatus: setStatus,
    onLibraryChanged: setContext,
  });

  // Create the Settings view (hidden until switched to).
  let settings: SettingsView | null = null;
  if (settingsRoot) {
    settings = createSettingsView(settingsRoot, {
      getStatus: getScreenscraperStatus,
      saveCredentials: saveScreenscraperCredentials,
      clearCredentials: clearScreenscraperCredentials,
      testConnection: testScreenscraperConnection,
      clearCache: clearScreenscraperCache,
      log,
      onStatus: setStatus,
    });
  }

  // View switching between Library and Settings.
  let activeView: ViewName = "library";
  const railPads = document.querySelectorAll<HTMLButtonElement>(".rail-pad");

  function switchView(next: ViewName) {
    if (next === activeView) return;
    if (next === "settings" && !settings) return;
    activeView = next;
    libraryRoot.hidden = next !== "library";
    if (settingsRoot) settingsRoot.hidden = next !== "settings";
    for (const pad of railPads) {
      const padView = pad.dataset.railView;
      if (padView === next) {
        pad.setAttribute("aria-current", "page");
      } else if (padView) {
        pad.removeAttribute("aria-current");
      }
    }
    log("debug", "ui", `Switched to ${next === "settings" ? "Settings" : "Library"} view`);
    if (next === "settings") {
      settings?.show();
      setStatus("Viewing settings");
      void settings?.refresh();
    } else {
      setStatus(
        libraryInventory ? `Library loaded: ${libraryInventory.name}` : "Ready",
      );
    }
  }

  // Wire up rail navigation. Pads without a view mapping stay disabled.
  for (const pad of railPads) {
    const padView = pad.dataset.railView;
    if (padView === "library" || padView === "settings") {
      pad.addEventListener("click", () => switchView(padView));
    } else {
      const label = pad.querySelector(".rail-pad__label")?.textContent || "";
      pad.disabled = true;
      pad.setAttribute("aria-disabled", "true");
      pad.title = `${label} — available in a later phase`;
    }
  }

  // Keyboard shortcuts matching the rail titles: Ctrl+1 Library, Ctrl+5 Settings.
  document.addEventListener("keydown", (event) => {
    if (!event.ctrlKey || event.altKey || event.metaKey) return;
    if (document.querySelector(".modal-backdrop")) return;
    if (event.key === "1") {
      event.preventDefault();
      switchView("library");
    } else if (event.key === "5") {
      event.preventDefault();
      switchView("settings");
    }
  });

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

  // Expose views and logs panel for debugging.
  (window as unknown as { __r36LibraryView: typeof view }).__r36LibraryView = view;
  (window as unknown as { __r36LogsPanel: typeof logsPanel }).__r36LogsPanel = logsPanel;
  if (settings) {
    (window as unknown as { __r36SettingsView: typeof settings }).__r36SettingsView =
      settings;
  }
}

// Handle top-level errors
try {
  void bootstrap();
} catch (error) {
  const message = errorMessage(error);
  void logEvent("error", "ui", "Bootstrap failed", message);
}
