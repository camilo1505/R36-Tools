// Logs panel — in-app right-side sheet for viewing application logs.

import type { LogEntry, LogLevel, LogSnapshot } from "./types";
import { formatClock } from "./format";

interface LogsPanelDeps {
  getLogs(limit?: number): Promise<LogSnapshot>;
  log(
    level: "debug" | "info" | "warn" | "error",
    category: string,
    message: string,
    details?: string,
  ): void;
  onOpenChange?(open: boolean): void;
}

export interface LogsPanel {
  open(): void;
  close(): void;
  isOpen(): boolean;
  refresh(): Promise<void>;
  destroy(): void;
}

const MAX_ENTRIES = 500;
const AUTO_REFRESH_INTERVAL_MS = 3000;

export function createLogsPanel(
  _container: HTMLElement,
  deps: LogsPanelDeps,
): LogsPanel {
  let isOpen = false;
  let autoRefreshTimer: number | null = null;
  let levelFilter: "all" | LogLevel = "all";
  let currentSnapshot: LogSnapshot | null = null;
  let lastTrigger: HTMLElement | null = null;
  let isDestroyed = false;

  // DOM references (cached once on first open for performance)
  let sheet: HTMLElement | null = null;
  let backdrop: HTMLElement | null = null;
  let listEl: HTMLElement | null = null;
  let emptyEl: HTMLElement | null = null;
  let loadingEl: HTMLElement | null = null;
  let errorEl: HTMLElement | null = null;
  let errorMessageEl: HTMLElement | null = null;
  let countEl: HTMLElement | null = null;
  let pathEl: HTMLElement | null = null;
  let filterSelect: HTMLSelectElement | null = null;
  let autoRefreshCheckbox: HTMLInputElement | null = null;

  function cacheElements() {
    if (sheet) return;
    sheet = document.querySelector<HTMLElement>("[data-log-sheet]");
    backdrop = document.querySelector<HTMLElement>("[data-log-backdrop]");
    listEl = sheet?.querySelector<HTMLElement>("[data-log-list]") ?? null;
    emptyEl = sheet?.querySelector<HTMLElement>("[data-log-empty]") ?? null;
    loadingEl = sheet?.querySelector<HTMLElement>("[data-log-loading]") ?? null;
    errorEl = sheet?.querySelector<HTMLElement>("[data-log-error]") ?? null;
    errorMessageEl =
      sheet?.querySelector<HTMLElement>("[data-log-error-message]") ?? null;
    countEl = sheet?.querySelector<HTMLElement>("[data-log-count]") ?? null;
    pathEl = sheet?.querySelector<HTMLElement>("[data-log-path]") ?? null;
    filterSelect =
      sheet?.querySelector<HTMLSelectElement>("[data-log-level-filter]") ?? null;
    autoRefreshCheckbox =
      sheet?.querySelector<HTMLInputElement>("[data-log-auto-refresh]") ?? null;
  }

  function setVisibility(els: Array<HTMLElement | null>, visible: boolean) {
    for (const el of els) {
      if (el) el.hidden = !visible;
    }
  }

  function getFilteredEntries(entries: LogEntry[]): LogEntry[] {
    if (levelFilter === "all") return entries;
    return entries.filter((e) => e.level === levelFilter);
  }

  function renderEntries(entries: LogEntry[], totalCount: number) {
    if (!listEl || !emptyEl || !countEl) return;

    listEl.innerHTML = "";

    if (entries.length === 0) {
      emptyEl.hidden = false;
      listEl.hidden = true;
      countEl.textContent = `${totalCount} entries`;
      return;
    }

    emptyEl.hidden = true;
    listEl.hidden = false;
    countEl.textContent = `${entries.length} of ${totalCount} entries`;

    const fragment = document.createDocumentFragment();
    for (const entry of entries) {
      fragment.appendChild(createLogRow(entry));
    }
    listEl.appendChild(fragment);
  }

  function createLogRow(entry: LogEntry): HTMLLIElement {
    const li = document.createElement("li");
    li.className = "log-row";

    const time = document.createElement("time");
    time.className = "log-row__time mono";
    time.dateTime = entry.timestamp;
    time.textContent = formatClock(entry.timestamp);
    li.appendChild(time);

    const chip = document.createElement("span");
    chip.className = `log-row__level log-level--${entry.level}`;
    chip.textContent = entry.level.toUpperCase();
    li.appendChild(chip);

    const category = document.createElement("span");
    category.className = "log-row__category mono";
    category.textContent = entry.category;
    li.appendChild(category);

    const message = document.createElement("span");
    message.className = "log-row__message";
    message.textContent = entry.message;
    li.appendChild(message);

    if (entry.details) {
      const details = document.createElement("details");
      details.className = "log-row__details";

      const summary = document.createElement("summary");
      summary.className = "log-row__details-summary";
      summary.textContent = "Details";
      details.appendChild(summary);

      const pre = document.createElement("pre");
      pre.className = "log-row__details-pre mono";
      pre.textContent = entry.details;
      details.appendChild(pre);

      li.appendChild(details);
    }

    return li;
  }

  async function fetchAndRender(preserveScroll: boolean) {
    if (!sheet) return;
    cacheElements();

    const scrollTopBefore = listEl?.scrollTop ?? 0;

    setVisibility([loadingEl], true);
    setVisibility([errorEl, emptyEl], false);
    if (listEl) listEl.hidden = true;

    try {
      currentSnapshot = await deps.getLogs(MAX_ENTRIES);
      setVisibility([loadingEl], false);

      if (pathEl) {
        pathEl.textContent = currentSnapshot.path || "No log file";
        pathEl.title = currentSnapshot.path || "";
      }

      // Reverse entries so newest appears first (backend returns oldest→newest).
      // Create a copy to avoid mutating the shared snapshot.
      const reversedEntries = [...currentSnapshot.entries].reverse();
      const filtered = getFilteredEntries(reversedEntries);
      renderEntries(filtered, reversedEntries.length);

      if (preserveScroll && listEl) {
        listEl.scrollTop = scrollTopBefore;
      }
    } catch (error) {
      setVisibility([loadingEl], false);
      setVisibility([errorEl], true);
      if (errorMessageEl) {
        errorMessageEl.textContent =
          error instanceof Error ? error.message : String(error);
      }
      deps.log("warn", "ui", "Failed to load logs in panel", String(error));
    }
  }

  function startAutoRefresh() {
    stopAutoRefresh();
    autoRefreshTimer = window.setInterval(() => {
      if (isOpen) void fetchAndRender(true);
    }, AUTO_REFRESH_INTERVAL_MS);
  }

  function stopAutoRefresh() {
    if (autoRefreshTimer !== null) {
      window.clearInterval(autoRefreshTimer);
      autoRefreshTimer = null;
    }
  }

  function getFocusableElements(): HTMLElement[] {
    if (!sheet) return [];
    const selectors = [
      'button:not([disabled])',
      'input:not([disabled])',
      'select:not([disabled])',
      'textarea:not([disabled])',
      '[tabindex]:not([tabindex="-1"])',
      'a[href]',
    ].join(',');
    const elements = sheet.querySelectorAll<HTMLElement>(selectors);
    return Array.from(elements).filter(el => !el.hasAttribute('hidden'));
  }

  function closePanel() {
    if (isDestroyed || !isOpen) return;
    cacheElements();
    isOpen = false;

    stopAutoRefresh();

    if (sheet) {
      sheet.classList.remove("log-sheet--open");
      // Hide the sheet after the transition completes.
      // Use a timeout fallback to avoid relying on transitionend firing.
      const hideDelay = 220; // slightly longer than --motion-base (200ms)
      window.setTimeout(() => {
        if (sheet && !isOpen) {
          sheet.hidden = true;
        }
      }, hideDelay);
    }

    if (backdrop) {
      backdrop.classList.remove("log-sheet-backdrop--visible");
      backdrop.hidden = true;
    }

    deps.log("debug", "ui", "Logs panel closed");

    // Restore focus to the trigger.
    if (lastTrigger && typeof lastTrigger.focus === "function") {
      lastTrigger.focus({ preventScroll: true });
    }
    lastTrigger = null;

    deps.onOpenChange?.(false);
  }

  function handleKeydown(event: KeyboardEvent) {
    if (!isOpen) return;

    if (event.key === "Escape") {
      event.preventDefault();
      closePanel();
      return;
    }

    // Focus trap: Tab/Shift+Tab cycles within the sheet.
    if (event.key === "Tab") {
      const focusable = getFocusableElements();
      if (focusable.length === 0) {
        event.preventDefault();
        return;
      }
      const first = focusable[0];
      const last = focusable[focusable.length - 1];
      const active = document.activeElement as HTMLElement | null;

      if (event.shiftKey) {
        // Shift+Tab: if on first element, wrap to last.
        if (active === first || !sheet?.contains(active)) {
          event.preventDefault();
          last.focus();
        }
      } else {
        // Tab: if on last element, wrap to first.
        if (active === last || !sheet?.contains(active)) {
          event.preventDefault();
          first.focus();
        }
      }
    }
  }

  function copyToClipboard(text: string): boolean {
    // Try modern Clipboard API first.
    if (typeof navigator !== "undefined" && navigator.clipboard && navigator.clipboard.writeText) {
      navigator.clipboard.writeText(text).catch(() => {
        // Fall through to legacy fallback on rejection.
        fallbackCopyToClipboard(text);
      });
      return true;
    }
    return fallbackCopyToClipboard(text);
  }

  function fallbackCopyToClipboard(text: string): boolean {
    try {
      const textarea = document.createElement("textarea");
      textarea.value = text;
      textarea.style.position = "fixed";
      textarea.style.left = "-9999px";
      textarea.style.top = "-9999px";
      textarea.style.opacity = "0";
      document.body.appendChild(textarea);
      textarea.focus();
      textarea.select();
      const ok = document.execCommand("copy");
      document.body.removeChild(textarea);
      return ok;
    } catch {
      return false;
    }
  }

  function showCopyFeedback(success: boolean) {
    if (!sheet) return;
    const copyBtn = sheet.querySelector<HTMLElement>("[data-log-copy-path]");
    if (!copyBtn) return;

    const originalLabel = copyBtn.getAttribute("aria-label") || "Copy log file path";
    const originalTitle = copyBtn.getAttribute("title") || "Copy path";
    const feedbackText = success ? "Copied" : "Copy failed";

    copyBtn.setAttribute("aria-label", feedbackText);
    copyBtn.setAttribute("title", feedbackText);
    copyBtn.dataset.copyState = success ? "success" : "error";

    window.setTimeout(() => {
      copyBtn.setAttribute("aria-label", originalLabel);
      copyBtn.setAttribute("title", originalTitle);
      delete copyBtn.dataset.copyState;
    }, 1500);
  }

  function handleCopyPath() {
    const path = currentSnapshot?.path ?? "";
    if (!path) return;

    const ok = copyToClipboard(path);
    if (ok === false) {
      // Synchronous failure (fallback execCommand returned false).
      showCopyFeedback(false);
      deps.log("debug", "ui", "Clipboard copy failed for log path");
    } else {
      // Assume success (async Clipboard API call dispatched).
      showCopyFeedback(true);
    }
  }

  function handleBackdropClick() {
    if (isOpen) closePanel();
  }

  function wireEvents() {
    cacheElements();
    if (!sheet) return;

    const closeBtn = sheet.querySelector<HTMLElement>("[data-log-close]");
    closeBtn?.addEventListener("click", () => closePanel());

    const refreshBtn = sheet.querySelector<HTMLElement>("[data-log-refresh]");
    refreshBtn?.addEventListener("click", () => {
      void fetchAndRender(false);
    });

    const copyBtn = sheet.querySelector<HTMLElement>("[data-log-copy-path]");
    copyBtn?.addEventListener("click", () => {
      handleCopyPath();
    });

    filterSelect?.addEventListener("change", () => {
      levelFilter = (filterSelect?.value ?? "all") as "all" | LogLevel;
      if (currentSnapshot) {
        // Reverse to keep newest first, matching fetchAndRender ordering.
        const reversed = [...currentSnapshot.entries].reverse();
        const filtered = getFilteredEntries(reversed);
        renderEntries(filtered, reversed.length);
      }
    });

    autoRefreshCheckbox?.addEventListener("change", () => {
      if (autoRefreshCheckbox?.checked && isOpen) {
        startAutoRefresh();
      } else {
        stopAutoRefresh();
      }
    });

    backdrop?.addEventListener("click", handleBackdropClick);
    document.addEventListener("keydown", handleKeydown);
  }

  // Wire events immediately so handlers are ready even before first open.
  wireEvents();

  return {
    open() {
      if (isDestroyed || isOpen) return;
      cacheElements();
      if (!sheet || !backdrop) return;

      lastTrigger = document.activeElement as HTMLElement | null;
      isOpen = true;

      sheet.hidden = false;
      backdrop.hidden = false;

      // Force a reflow before adding the --open class so the transition fires.
      void sheet.offsetHeight;
      sheet.classList.add("log-sheet--open");
      backdrop.classList.add("log-sheet-backdrop--visible");

      // Move focus into the sheet.
      const closeBtn = sheet.querySelector<HTMLElement>("[data-log-close]");
      closeBtn?.focus();

      deps.log("debug", "ui", "Logs panel opened");

      void fetchAndRender(false);

      const autoOn = autoRefreshCheckbox?.checked ?? true;
      if (autoOn) startAutoRefresh();

      deps.onOpenChange?.(true);
    },

    close() {
      closePanel();
    },

    isOpen() {
      return isOpen;
    },

    async refresh() {
      if (!isOpen) return;
      await fetchAndRender(true);
    },

    destroy() {
      if (isDestroyed) return;
      isDestroyed = true;
      stopAutoRefresh();
      document.removeEventListener("keydown", handleKeydown);
      if (isOpen) {
        isOpen = false;
        cacheElements();
        if (sheet) {
          sheet.hidden = true;
          sheet.classList.remove("log-sheet--open");
        }
        if (backdrop) {
          backdrop.hidden = true;
          backdrop.classList.remove("log-sheet-backdrop--visible");
        }
      }
    },
  };
}
