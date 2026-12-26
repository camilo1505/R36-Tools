// Application entry point — initializes the app shell and Library view.

import { createLibraryView } from "./library";
import {
  chooseLibraryFolder,
  getSettings,
  logEvent,
  openLibrary,
  errorMessage,
} from "./api";
import type { LibraryInventory } from "./types";

async function bootstrap() {
  const statusText = document.querySelector<HTMLSpanElement>("[data-status-text]");
  const statusBarText = document.querySelector<HTMLSpanElement>("[data-status-bar-text]");
  const liveRegion = document.querySelector<HTMLElement>("[data-status-live]");
  const contextChip = document.querySelector<HTMLElement>("[data-context-chip]");
  const contextName = contextChip?.querySelector<HTMLElement>("[data-context-name]");
  const contextPath = contextChip?.querySelector<HTMLElement>("[data-context-path]");

  function setStatus(text: string) {
    if (statusText) statusText.textContent = text;
    if (statusBarText) statusBarText.textContent = text;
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

  const view = createLibraryView(root, {
    chooseFolder: chooseLibraryFolder,
    openLibrary,
    getSettings,
    log,
    onStatus: setStatus,
    onLibraryChanged: setContext,
  });

  // Wire up header Logs button (stub for Task 5)
  const logsButton = document.querySelector<HTMLButtonElement>("[data-logs-button]");
  logsButton?.addEventListener("click", () => {
    log("info", "ui", "Logs button clicked (not yet implemented)");
    setStatus("Logs view coming in a later phase");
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

  await view.init();

  // Expose view for debugging
  (window as unknown as { __r36LibraryView: typeof view }).__r36LibraryView = view;
}

// Handle top-level errors
try {
  void bootstrap();
} catch (error) {
  const message = errorMessage(error);
  void logEvent("error", "ui", "Bootstrap failed", message);
}
