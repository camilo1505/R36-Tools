// Library view module — manages the complete Library UI state and rendering.

import type {
  AddItemDecision,
  AddPlan,
  AppSettings,
  LibraryInventory,
  MetadataApplyResult,
  MetadataPlan,
  QueueJob,
  RomEntry,
  RomFile,
  RomFormat,
  RomMetadataInfo,
} from "./types";
import { errorMessage } from "./api";
import { openAddRomReviewDialog } from "./add-roms";
import { openTrashPlanDialog } from "./trash-dialog";
import { metadataFieldLabel, openMetadataReviewDialog } from "./metadata";
import { showToast } from "./toast";
import {
  formatBytes,
  formatBytesCompact,
  formatCount,
  formatDateTime,
  formatFormatLabel,
  formatFormatCompact,
  formatReleaseDate,
  formatSystemTag,
} from "./format";

interface LibraryViewDeps {
  chooseFolder(): Promise<string | null>;
  openLibrary(path: string): Promise<LibraryInventory>;
  getSettings(): Promise<AppSettings>;
  getRomMetadata(
    root: string,
    systemId: string,
    romId: string,
  ): Promise<RomMetadataInfo>;
  planMetadata(
    root: string,
    systemId: string,
    romIds: string[],
  ): Promise<MetadataPlan>;
  applyMetadataPlan(
    planId: string,
    selectedRomIds: string[],
  ): Promise<MetadataApplyResult>;
  getRomImage(
    root: string,
    systemId: string,
    romId: string,
    field: string,
  ): Promise<string | null>;
  chooseRomFiles(): Promise<string[]>;
  planAddRom(
    root: string,
    sourcePaths: string[],
    systemOverrides?: Record<string, string>,
  ): Promise<AddPlan>;
  startAddOperation(planId: string, decisions: AddItemDecision[]): Promise<QueueJob>;
  planTrash(root: string, romIds: string[]): Promise<import("./types").TrashPlan>;
  startTrashOperation(planId: string): Promise<QueueJob>;
  onAddStarted(job: QueueJob): void;
  openSettings(): void;
  log(
    level: "debug" | "info" | "warn" | "error",
    category: string,
    message: string,
    details?: string,
  ): void;
  onStatus(text: string): void;
  onLibraryChanged(inv: LibraryInventory | null): void;
}

interface LibraryViewState {
  inventory: LibraryInventory | null;
  recent: Array<{ path: string; name: string; last_opened: string }>;
  selectedSystem: "all" | string;
  search: string;
  formatFilter: "all" | RomFormat;
  statusFilter: "all" | "incomplete";
  selectedRomId: string | null;
  expandedRomId: string | null;
  loading: boolean;
  error: string | null;
  metadataRomId: string | null;
  metadataLoading: boolean;
  metadata: RomMetadataInfo | null;
  metadataError: string | null;
  metadataActionError: string | null;
  metadataBusy: boolean;
  carouselIndex: number;
  addBusy: boolean;
  addError: string | null;
  selectedRomIds: string[];
  lastSelectedRomId: string | null;
  trashBusy: boolean;
}

export interface LibraryView {
  init(): Promise<void>;
  reload(): Promise<void>;
  destroy(): void;
  getState(): Readonly<LibraryViewState>;
  addRomFiles(paths: string[]): Promise<void>;
  setDragActive(active: boolean): void;
}

// A DisplayRow is what the table actually renders. A ROM's main row is one;
// when that ROM is expanded, each of its files becomes an extra DisplayRow
// below the main row, so virtualization math stays a fixed 32px per row.
type DisplayRow =
  | { kind: "rom"; rom: RomEntry }
  | { kind: "file"; rom: RomEntry; file: RomFile };

const ROW_HEIGHT = 32;

export function createLibraryView(
  root: HTMLElement,
  deps: LibraryViewDeps,
): LibraryView {
  let state: LibraryViewState = {
    inventory: null,
    recent: [],
    selectedSystem: "all",
    search: "",
    formatFilter: "all",
    statusFilter: "all",
    selectedRomId: null,
    expandedRomId: null,
    loading: false,
    error: null,
    metadataRomId: null,
    metadataLoading: false,
    metadata: null,
    metadataError: null,
    metadataActionError: null,
    metadataBusy: false,
    carouselIndex: 0,
    addBusy: false,
    addError: null,
    selectedRomIds: [],
    lastSelectedRomId: null,
    trashBusy: false,
  };

  let searchDebounceTimer: number | null = null;
  // Whether the dropzone is currently showing its dragover state. Kept out of
  // `state` so toggling it never triggers a full view re-render.
  let dragActive = false;
  let keyHandler: ((event: KeyboardEvent) => void) | null = null;
  let virtualScrollTop = 0;
  let tableWrapScrollTop = 0;
  let sidebarScrollTop = 0;

  // Set once destroy() runs so async callbacks never re-render a dead view.
  let destroyed = false;

  // Monotonic token for gamelist-metadata loads. Incremented whenever a new
  // load starts or the ROM selection changes, so stale responses are ignored.
  let metadataLoadSeq = 0;
  let metadataLoadScheduled = false;
  // Carousel artwork cache keyed by rom id + field + gamelist path.
  const carouselImageCache = new Map<string, string | null>();
  const carouselImagePending = new Set<string>();
  let carouselRequestSeq = 0;
  let descriptionExpanded = false;

  // Viewport resize observer and window resize handler — cleaned up on re-render
  // and on destroy so we never leak listeners.
  let viewportResizeObserver: ResizeObserver | null = null;
  let viewportWindowResizeHandler: (() => void) | null = null;

  function cleanupViewportObservers() {
    if (viewportResizeObserver) {
      viewportResizeObserver.disconnect();
      viewportResizeObserver = null;
    }
    if (viewportWindowResizeHandler) {
      window.removeEventListener("resize", viewportWindowResizeHandler);
      viewportWindowResizeHandler = null;
    }
  }

  // Focus preservation across re-renders (search debounce, filter change, etc.)
  interface FocusSnapshot {
    focusId: string | null;
    selectionStart: number | null;
    selectionEnd: number | null;
  }

  function snapshotFocus(): FocusSnapshot {
    const active = document.activeElement as HTMLElement | null;
    if (!active || !root.contains(active)) {
      return { focusId: null, selectionStart: null, selectionEnd: null };
    }
    const focusId =
      active.dataset.focusId ??
      (active.dataset.search !== undefined ? "search" : null) ??
      (active.dataset.manualPath !== undefined ? "manual-path" : null) ??
      (active.dataset.formatFilter !== undefined ? "format-filter" : null) ??
      (active.dataset.statusFilter !== undefined ? "status-filter" : null) ??
      (active.dataset.romId !== undefined
        ? `rom:${active.dataset.romId}`
        : null);
    const input = active as HTMLInputElement;
    const selectionStart =
      typeof input.selectionStart === "number" ? input.selectionStart : null;
    const selectionEnd =
      typeof input.selectionEnd === "number" ? input.selectionEnd : null;
    return { focusId, selectionStart, selectionEnd };
  }

  function restoreFocus(snapshot: FocusSnapshot): void {
    if (!snapshot.focusId) return;
    let selector: string | null = null;
    if (snapshot.focusId === "search") selector = "[data-search]";
    else if (snapshot.focusId === "manual-path") selector = "[data-manual-path]";
    else if (snapshot.focusId === "format-filter")
      selector = "[data-format-filter]";
    else if (snapshot.focusId === "status-filter")
      selector = "[data-status-filter]";
    else if (snapshot.focusId.startsWith("rom:")) {
      const id = snapshot.focusId.slice(4);
      selector = `[data-rom-id="${cssEscape(id)}"]`;
    } else {
      selector = `[data-focus-id="${cssEscape(snapshot.focusId)}"]`;
    }
    const el = root.querySelector(selector) as HTMLElement | null;
    if (!el) return;
    el.focus({ preventScroll: true });
    if (
      snapshot.selectionStart !== null &&
      typeof (el as HTMLInputElement).setSelectionRange === "function"
    ) {
      (el as HTMLInputElement).setSelectionRange(
        snapshot.selectionStart,
        snapshot.selectionEnd ?? snapshot.selectionStart,
      );
    }
  }

  function setState(partial: Partial<LibraryViewState>) {
    const nextSelected =
      partial.selectedRomId !== undefined
        ? partial.selectedRomId
        : state.selectedRomId;
    const selectedChanged = nextSelected !== state.selectedRomId;
    state = {
      ...state,
      ...partial,
      // Selecting a different ROM (or clearing the selection) resets all
      // metadata state: the detail pane reloads for the new selection.
      ...(selectedChanged
        ? {
            metadataRomId: null,
            metadataLoading: false,
            metadata: null,
            metadataError: null,
            metadataActionError: null,
                    metadataBusy: false,
            carouselIndex: 0,
          }
        : {}),
    };
    if (selectedChanged) {
      // Invalidate any in-flight getRomMetadata / artwork responses.
      metadataLoadSeq += 1;
      carouselRequestSeq += 1;
      carouselImagePending.clear();
      descriptionExpanded = false;
    }
    render();
  }

  function render() {
    if (destroyed) return;

    // Preserve scroll and focus before clearing.
    const virtualViewport = root.querySelector(".virtual-table-viewport");
    if (virtualViewport) {
      virtualScrollTop = virtualViewport.scrollTop;
    }
    const tableWrap = root.querySelector<HTMLElement>(
      ".table-wrap:not(.virtual-table-wrap)",
    );
    if (tableWrap) {
      tableWrapScrollTop = tableWrap.scrollTop;
    }
    const sidebar = root.querySelector(".library-sidebar");
    if (sidebar) {
      sidebarScrollTop = sidebar.scrollTop;
    }
    const focusSnap = snapshotFocus();
    // Snapshot the value; renderVirtualTable's initial disconnected pass can
    // otherwise overwrite the module-level virtualScrollTop with 0.
    const preservedVirtualScrollTop = virtualScrollTop;

    root.innerHTML = "";

    if (state.loading) {
      renderLoading();
    } else if (state.error && !state.inventory) {
      // No library loaded yet: keep empty-state + recent list visible,
      // and surface the error as an inline callout on top.
      renderEmptyWithError();
    } else if (!state.inventory) {
      renderEmpty();
    } else if (state.error) {
      // Library was previously loaded — show library with an inline error banner.
      renderLibrary();
    } else {
      renderLibrary();
    }

    // Restore scroll position for virtual table
    virtualScrollTop = preservedVirtualScrollTop;
    const newViewport = root.querySelector(".virtual-table-viewport");
    if (newViewport && preservedVirtualScrollTop > 0) {
      newViewport.scrollTop = preservedVirtualScrollTop;
      newViewport.dispatchEvent(new Event("scroll"));
    }
    // Restore scroll position for static tables
    const newTableWrap = root.querySelector<HTMLElement>(
      ".table-wrap:not(.virtual-table-wrap)",
    );
    if (newTableWrap && tableWrapScrollTop > 0) {
      newTableWrap.scrollTop = tableWrapScrollTop;
    }

    // Restore sidebar scroll position
    const newSidebar = root.querySelector(".library-sidebar");
    if (newSidebar && sidebarScrollTop > 0) {
      newSidebar.scrollTop = sidebarScrollTop;
    }

    restoreFocus(focusSnap);
  }

  /* ------------------------------------------------------------------ */
  /* Empty / loading / error states                                     */
  /* ------------------------------------------------------------------ */

  function buildPageHeader(metaText: string | null): HTMLElement {
    const page = document.createElement("div");
    page.className = "page";

    const header = document.createElement("header");
    header.className = "page-header";

    const top = document.createElement("div");
    top.className = "page-header__top";
    const left = document.createElement("div");
    left.innerHTML = `
      <p class="eyebrow">LIBRARY / LOCAL FOLDER</p>
      <h1 class="page-title">Library</h1>
    `;
    top.appendChild(left);
    header.appendChild(top);

    if (metaText) {
      const meta = document.createElement("p");
      meta.className = "page-meta";
      meta.textContent = metaText;
      header.appendChild(meta);
    }

    page.appendChild(header);
    return page;
  }

  function renderEmpty() {
    const page = buildPageHeader("Select a ROM library folder to browse its contents.");
    const emptyState = buildEmptyStatePanel(null);
    page.appendChild(emptyState);
    root.appendChild(page);
    wireEmptyStateEvents(page);
  }

  function renderEmptyWithError() {
    const page = buildPageHeader("Select a ROM library folder to browse its contents.");
    const emptyState = buildEmptyStatePanel(state.error);
    page.appendChild(emptyState);
    root.appendChild(page);
    wireEmptyStateEvents(page);
  }

  function buildEmptyStatePanel(errorText: string | null): HTMLElement {
    const wrap = document.createElement("div");
    wrap.className = "empty-state-wrap";

    if (errorText) {
      const callout = document.createElement("div");
      callout.className = "callout callout--danger empty-state-error";
      callout.innerHTML = `
        <div class="callout__icon">
          <svg class="icon" aria-hidden="true"><use href="#icon-alert"></use></svg>
        </div>
        <div class="callout__content">
          <h3 class="callout__title">Failed to load library</h3>
          <p class="callout__message">${escapeHtml(errorText)}</p>
        </div>
      `;
      wrap.appendChild(callout);
    }

    const emptyState = document.createElement("div");
    emptyState.className = "empty-state";

    const icon = makeSvgIcon("empty-state__icon icon", "#icon-rom");
    emptyState.appendChild(icon);

    const title = document.createElement("h2");
    title.className = "empty-state__title";
    title.textContent = "No library selected";
    emptyState.appendChild(title);

    const text = document.createElement("p");
    text.className = "empty-state__text";
    text.textContent =
      "Choose a folder containing your ROM files to browse systems and games.";
    emptyState.appendChild(text);

    const actions = document.createElement("div");
    actions.className = "empty-state__actions";

    const chooseBtn = document.createElement("button");
    chooseBtn.className = "btn btn--primary";
    chooseBtn.type = "button";
    chooseBtn.dataset.action = "choose-folder";
    chooseBtn.innerHTML = `<svg class="icon" aria-hidden="true"><use href="#icon-folder"></use></svg> Choose folder`;
    actions.appendChild(chooseBtn);

    const manualToggle = document.createElement("button");
    manualToggle.className = "btn btn--secondary";
    manualToggle.type = "button";
    manualToggle.dataset.action = "toggle-manual";
    manualToggle.textContent = "Enter path manually";
    actions.appendChild(manualToggle);

    emptyState.appendChild(actions);

    const manualWrap = document.createElement("div");
    manualWrap.className = "manual-input";
    manualWrap.hidden = true;

    const manualInput = document.createElement("input");
    manualInput.type = "text";
    manualInput.className = "text-input";
    manualInput.placeholder = "/path/to/roms";
    manualInput.setAttribute("aria-label", "Library folder path");
    manualInput.dataset.manualPath = "";
    manualInput.dataset.focusId = "manual-path";
    manualWrap.appendChild(manualInput);

    const openBtn = document.createElement("button");
    openBtn.className = "btn btn--secondary";
    openBtn.type = "button";
    openBtn.dataset.action = "open-manual";
    openBtn.textContent = "Open";
    manualWrap.appendChild(openBtn);

    emptyState.appendChild(manualWrap);

    if (state.recent.length > 0) {
      const recentSection = document.createElement("div");
      recentSection.className = "recent-libraries";

      const recentTitle = document.createElement("h3");
      recentTitle.className = "recent-libraries__title";
      recentTitle.textContent = "Recent libraries";
      recentSection.appendChild(recentTitle);

      const recentList = document.createElement("ul");
      recentList.className = "recent-libraries__list";

      for (const recent of state.recent) {
        const li = document.createElement("li");
        li.className = "recent-library-item";

        const btn = document.createElement("button");
        btn.className = "recent-library-btn";
        btn.type = "button";
        btn.dataset.path = recent.path;

        const nameSpan = document.createElement("span");
        nameSpan.className = "recent-library-name";
        nameSpan.textContent = recent.name;
        btn.appendChild(nameSpan);

        const pathSpan = document.createElement("span");
        pathSpan.className = "recent-library-path mono";
        pathSpan.textContent = recent.path;
        btn.appendChild(pathSpan);

        li.appendChild(btn);
        recentList.appendChild(li);
      }

      recentSection.appendChild(recentList);
      emptyState.appendChild(recentSection);
    }

    wrap.appendChild(emptyState);
    return wrap;
  }

  function wireEmptyStateEvents(scope: HTMLElement) {
    scope
      .querySelector('[data-action="choose-folder"]')
      ?.addEventListener("click", () => handleChooseFolder());

    scope
      .querySelector('[data-action="toggle-manual"]')
      ?.addEventListener("click", () => {
        const wrap = scope.querySelector(".manual-input") as HTMLElement | null;
        if (!wrap) return;
        wrap.hidden = !wrap.hidden;
        if (!wrap.hidden) {
          const input = wrap.querySelector("input") as HTMLInputElement;
          input?.focus();
        }
      });

    scope
      .querySelector('[data-action="open-manual"]')
      ?.addEventListener("click", () => {
        const input = scope.querySelector("[data-manual-path]") as HTMLInputElement;
        const path = input?.value.trim();
        if (path) handleOpenLibrary(path);
      });

    const manualInput = scope.querySelector("[data-manual-path]") as HTMLInputElement | null;
    manualInput?.addEventListener("keydown", (event) => {
      if (event.key === "Enter") {
        const path = manualInput.value.trim();
        if (path) handleOpenLibrary(path);
      }
    });

    const recentBtns = scope.querySelectorAll<HTMLButtonElement>(".recent-library-btn");
    for (const btn of recentBtns) {
      btn.addEventListener("click", () => {
        const path = btn.dataset.path;
        if (path) handleOpenLibrary(path);
      });
    }
  }

  function renderLoading() {
    const page = buildPageHeader("Loading library…");

    const loadingState = document.createElement("div");
    loadingState.className = "loading-state";
    loadingState.innerHTML = `
      <div class="spinner" aria-hidden="true"></div>
      <p class="loading-state__text">Scanning ROM files…</p>
    `;
    page.appendChild(loadingState);

    root.appendChild(page);
  }

  /* ------------------------------------------------------------------ */
  /* Loaded library                                                      */
  /* ------------------------------------------------------------------ */

  function renderLibrary() {
    if (!state.inventory) return;
    const inv = state.inventory;

    const page = document.createElement("div");
    page.className = "page page--library";

    // Page header
    const header = document.createElement("header");
    header.className = "page-header";
    header.innerHTML = `
      <div class="page-header__top">
        <div>
          <p class="eyebrow">LIBRARY / LOCAL FOLDER</p>
          <h1 class="page-title">Library</h1>
        </div>
        <div class="page-actions">
          <button
            class="btn btn--primary"
            data-action="add-roms"
            type="button"
            ${state.addBusy ? "disabled" : ""}
          >
            <svg class="icon" aria-hidden="true"><use href="#icon-add"></use></svg>
            <span data-add-roms-label>${state.addBusy ? "Planning…" : "Add ROMs"}</span>
          </button>
          <button class="btn btn--secondary" data-action="choose-folder" type="button">
            Choose folder
          </button>
          <button
            class="icon-btn icon-btn--outlined"
            data-action="reload"
            type="button"
            aria-label="Reload library"
            title="Reload library"
          >
            <svg class="icon" aria-hidden="true"><use href="#icon-refresh"></use></svg>
          </button>
        </div>
      </div>
      <p class="page-meta">
        <span class="mono">${escapeHtml(inv.root)}</span>
        <span class="page-meta__sep" aria-hidden="true">·</span>
        <span>${formatCount(inv.systems.length)} systems</span>
        <span class="page-meta__sep" aria-hidden="true">·</span>
        <span>${formatCount(inv.total_roms)} ROMs</span>
        <span class="page-meta__sep" aria-hidden="true">·</span>
        <span>${formatBytes(inv.total_size_bytes)}</span>
        <span class="page-meta__sep" aria-hidden="true">·</span>
        <span>Loaded ${formatDateTime(inv.scanned_at)}</span>
      </p>
    `;
    page.appendChild(header);

    // Compact dropzone strip for drag & drop additions (falls back to the
    // native file picker for keyboard / mouse users).
    page.appendChild(buildDropzone());

    // Inline error for a failed Add ROMs plan (dismissible, non-blocking).
    if (state.addError) {
      const addErrorCallout = document.createElement("div");
      addErrorCallout.className = "callout callout--danger library-error-banner";
      addErrorCallout.setAttribute("role", "alert");
      addErrorCallout.innerHTML = `
        <div class="callout__icon">
          <svg class="icon" aria-hidden="true"><use href="#icon-alert"></use></svg>
        </div>
        <div class="callout__content">
          <h3 class="callout__title">Could not plan ROM additions</h3>
          <p class="callout__message">${escapeHtml(state.addError)}</p>
        </div>
        <div class="callout__actions">
          <button class="btn btn--ghost" data-action="dismiss-add-error" type="button">
            Dismiss
          </button>
        </div>
      `;
      page.appendChild(addErrorCallout);
    }

    // Inline error banner when a reload failed but we still have inventory
    if (state.error) {
      const banner = document.createElement("div");
      banner.className = "callout callout--danger library-error-banner";
      banner.innerHTML = `
        <div class="callout__icon">
          <svg class="icon" aria-hidden="true"><use href="#icon-alert"></use></svg>
        </div>
        <div class="callout__content">
          <h3 class="callout__title">Reload failed</h3>
          <p class="callout__message">${escapeHtml(state.error)}</p>
        </div>
        <div class="callout__actions">
          <button class="btn btn--secondary" data-action="retry" type="button">
            Try again
          </button>
          <button class="btn btn--ghost" data-action="dismiss-error" type="button">
            Dismiss
          </button>
        </div>
      `;
      page.appendChild(banner);
    }

    // Library layout
    const layout = document.createElement("div");
    layout.className = "library-layout";

    // Sidebar
    const sidebar = document.createElement("aside");
    sidebar.className = "library-sidebar";
    sidebar.setAttribute("aria-label", "Systems");
    renderSidebar(sidebar, inv);
    layout.appendChild(sidebar);

    // Main content
    const main = document.createElement("div");
    main.className = "library-main";

    const toolbar = document.createElement("div");
    toolbar.className = "library-toolbar";
    renderToolbar(toolbar, inv);
    main.appendChild(toolbar);

    const tableContainer = document.createElement("div");
    tableContainer.className = "library-table-container";
    renderTable(tableContainer, inv);
    main.appendChild(tableContainer);

    layout.appendChild(main);

    // Detail pane
    const detail = document.createElement("aside");
    detail.className = "library-detail";
    if (state.selectedRomId) {
      detail.classList.add("library-detail--open");
    }
    detail.setAttribute("aria-label", "ROM details");
    renderDetail(detail, inv);
    layout.appendChild(detail);

    page.appendChild(layout);
    root.appendChild(page);

    // Defensive: ensure the outer content area isn't scrolled on the loaded
    // library page. The full-height flex chain should prevent scroll, but if
    // a previous empty/error state left scrollTop > 0 we need to reset it.
    const appContent = root.closest(".app-content");
    if (appContent) appContent.scrollTop = 0;

    /* ---------------- Event wiring ---------------- */

    // Header actions
    page
      .querySelector('[data-action="choose-folder"]')
      ?.addEventListener("click", () => handleChooseFolder());
    page
      .querySelector('[data-action="reload"]')
      ?.addEventListener("click", () => handleReload());
    page
      .querySelector('[data-action="retry"]')
      ?.addEventListener("click", () => handleReload());
    page
      .querySelector('[data-action="dismiss-error"]')
      ?.addEventListener("click", () => setState({ error: null }));

    // Add ROMs actions (header primary button + dropzone "Choose files").
    for (const addButton of page.querySelectorAll<HTMLButtonElement>(
      '[data-action="add-roms"], [data-action="add-roms-dropzone"]',
    )) {
      addButton.addEventListener("click", () => void handleChooseRomFiles());
    }
    page
      .querySelector('[data-action="dismiss-add-error"]')
      ?.addEventListener("click", () => setState({ addError: null }));

    // Dropzone: HTML5 drag & drop fallback (reads `(file as any).path` when
    // the webview doesn't forward Tauri-specific drag/drop events).
    const dropzone = page.querySelector<HTMLElement>("[data-dropzone]");
    if (dropzone) wireDropzone(dropzone);

    // Sidebar — delegated on the sidebar container
    sidebar.addEventListener("click", (event) => {
      const target = event.target as HTMLElement;
      const btn = target.closest<HTMLButtonElement>("[data-system-id]");
      if (!btn || !sidebar.contains(btn)) return;
      const systemId = btn.dataset.systemId;
      if (systemId) {
        virtualScrollTop = 0;
        setState({
          selectedSystem: systemId,
          selectedRomId: null,
          expandedRomId: null,
          selectedRomIds: [],
          lastSelectedRomId: null,
        });
      }
    });

    // Scroll active sidebar item into view
    const activeSidebarItem = sidebar.querySelector<HTMLElement>(".sidebar-item--active");
    if (activeSidebarItem) {
      activeSidebarItem.scrollIntoView({ block: "nearest", behavior: "instant" });
    }

    // Toolbar
    wireToolbarEvents(toolbar, inv);

    // Table — delegated listeners on the table container so that virtualized
    // rows (rebuilt on scroll) and empty-state clear-filters buttons all work.
    wireTableEvents(tableContainer);

    // Empty-state clear-filters (when no ROMs match)
    const emptyClear = tableContainer.querySelector("[data-clear-filters]");
    emptyClear?.addEventListener("click", handleClearFilters);

    // Detail pane close
    detail
      .querySelector("[data-close-detail]")
      ?.addEventListener("click", () => setState({ selectedRomId: null }));

    // Focus selected row
    if (state.selectedRomId) {
      const selectedRow = tableContainer.querySelector<HTMLElement>(
        `[data-rom-id="${cssEscape(state.selectedRomId)}"]`,
      );
      if (selectedRow) {
        selectedRow.focus({ preventScroll: true });
      }
    }
  }

  function wireToolbarEvents(toolbar: HTMLElement, inv: LibraryInventory) {
    const searchInput = toolbar.querySelector<HTMLInputElement>("[data-search]");
    searchInput?.addEventListener("input", () => {
      if (searchDebounceTimer) window.clearTimeout(searchDebounceTimer);
      const newValue = searchInput.value;
      searchDebounceTimer = window.setTimeout(() => {
        if (state.search === newValue) return;
        virtualScrollTop = 0;
        setState({ search: newValue });
      }, 150);
    });

    toolbar
      .querySelector("[data-clear-search]")
      ?.addEventListener("click", () => {
        virtualScrollTop = 0;
        setState({ search: "" });
        // Restore focus to search after re-render
        requestAnimationFrame(() => {
          const input = root.querySelector<HTMLInputElement>("[data-search]");
          input?.focus({ preventScroll: true });
        });
      });

    const systemSelect = toolbar.querySelector<HTMLSelectElement>(
      "[data-system-filter]",
    );
    systemSelect?.addEventListener("change", () => {
      virtualScrollTop = 0;
      setState({
        selectedSystem: systemSelect.value,
        selectedRomId: null,
        expandedRomId: null,
        selectedRomIds: [],
        lastSelectedRomId: null,
      });
    });

    const formatSelect = toolbar.querySelector<HTMLSelectElement>(
      "[data-format-filter]",
    );
    formatSelect?.addEventListener("change", () => {
      virtualScrollTop = 0;
      setState({ formatFilter: formatSelect.value as "all" | RomFormat });
    });

    const statusSelect = toolbar.querySelector<HTMLSelectElement>(
      "[data-status-filter]",
    );
    statusSelect?.addEventListener("change", () => {
      virtualScrollTop = 0;
      setState({ statusFilter: statusSelect.value as "all" | "incomplete" });
    });

    toolbar
      .querySelector("[data-clear-filters]")
      ?.addEventListener("click", (event) => {
        const target = event.currentTarget as HTMLButtonElement;
        if (target.disabled) {
          event.preventDefault();
          return;
        }
        handleClearFilters();
      });

    // Keep toolbar count in sync with inv (used for initial render only)
    void inv;
  }

  function handleClearFilters() {
    virtualScrollTop = 0;
    setState({
      search: "",
      formatFilter: "all",
      statusFilter: "all",
      selectedSystem: "all",
    });
  }

  /* ------------------------------------------------------------------ */
  /* Sidebar / toolbar builders                                         */
  /* ------------------------------------------------------------------ */

  function renderSidebar(container: HTMLElement, inv: LibraryInventory) {
    const allBtn = document.createElement("button");
    allBtn.className = "sidebar-item";
    if (state.selectedSystem === "all") allBtn.classList.add("sidebar-item--active");
    allBtn.dataset.systemId = "all";
    allBtn.type = "button";
    allBtn.innerHTML = `
      <span class="sidebar-item__name">All</span>
      <span class="sidebar-item__count">${formatCount(inv.total_roms)}</span>
    `;
    container.appendChild(allBtn);

    for (const system of inv.systems) {
      const btn = document.createElement("button");
      btn.className = "sidebar-item";
      if (state.selectedSystem === system.system_id) {
        btn.classList.add("sidebar-item--active");
      }
      btn.dataset.systemId = system.system_id;
      btn.type = "button";

      const nameSpan = document.createElement("span");
      nameSpan.className = "sidebar-item__name";
      nameSpan.textContent = system.name;
      btn.appendChild(nameSpan);

      if (system.warning_count > 0) {
        const warning = makeSvgIcon(
          "sidebar-item__warning icon icon--small",
          "#icon-alert",
        );
        btn.appendChild(warning);
      }

      const countSpan = document.createElement("span");
      countSpan.className = "sidebar-item__count";
      countSpan.textContent = formatCount(system.rom_count);
      btn.appendChild(countSpan);

      container.appendChild(btn);
    }
  }

  function renderSelectionToolbar(container: HTMLElement, inv: LibraryInventory) {
    const count = state.selectedRomIds.length;
    container.classList.add("library-toolbar--selection");
    const label = document.createElement("span");
    label.className = "selection-toolbar__count";
    label.setAttribute("aria-live", "polite");
    label.textContent = `${count} selected`;
    container.appendChild(label);

    const trashBtn = document.createElement("button");
    trashBtn.type = "button";
    trashBtn.className = "btn btn--danger";
    trashBtn.dataset.bulkTrash = "";
    trashBtn.disabled = state.trashBusy;
    trashBtn.innerHTML = `<svg class="icon icon--small" aria-hidden="true"><use href="#icon-trash"></use></svg><span>Move to Trash</span>`;
    trashBtn.addEventListener("click", () => {
      void handleMoveToTrash([...state.selectedRomIds]);
    });
    container.appendChild(trashBtn);

    const clear = document.createElement("button");
    clear.type = "button";
    clear.className = "btn btn--secondary";
    clear.dataset.clearSelection = "";
    clear.textContent = "Clear selection";
    clear.addEventListener("click", () => {
      setState({ selectedRomIds: [], lastSelectedRomId: null });
    });
    container.appendChild(clear);
    void inv;
  }

  /* ------------------------------------------------------------------ */
  /* Selection helpers                                                  */
  /* ------------------------------------------------------------------ */

  function isRomSelected(id: string): boolean {
    return state.selectedRomIds.includes(id);
  }

  function handleRomCheckboxClick(event: MouseEvent, rom: RomEntry): void {
    event.stopPropagation();
    const input = event.currentTarget as HTMLInputElement;
    const filtered = state.inventory ? getFilteredRoms(state.inventory) : [];
    let next = [...state.selectedRomIds];
    if (event.shiftKey && state.lastSelectedRomId) {
      const start = filtered.findIndex((entry) => entry.id === state.lastSelectedRomId);
      const end = filtered.findIndex((entry) => entry.id === rom.id);
      if (start >= 0 && end >= 0) {
        const [from, to] = start <= end ? [start, end] : [end, start];
        const rangeIds = filtered.slice(from, to + 1).map((entry) => entry.id);
        if (input.checked) {
          for (const id of rangeIds) if (!next.includes(id)) next.push(id);
        } else {
          next = next.filter((id) => !rangeIds.includes(id));
        }
      }
    } else if (input.checked) {
      if (!next.includes(rom.id)) next.push(rom.id);
    } else {
      next = next.filter((id) => id !== rom.id);
    }
    setState({
      selectedRomIds: next,
      lastSelectedRomId: rom.id,
      selectedRomId: rom.id,
    });
  }

  function handleSelectAllVisible(checked: boolean, roms: RomEntry[]): void {
    if (checked) {
      const next = new Set(state.selectedRomIds);
      for (const rom of roms) next.add(rom.id);
      setState({ selectedRomIds: [...next] });
    } else {
      const visible = new Set(roms.map((rom) => rom.id));
      setState({
        selectedRomIds: state.selectedRomIds.filter((id) => !visible.has(id)),
        lastSelectedRomId: null,
      });
    }
  }

  async function handleMoveToTrash(romIds: string[]): Promise<void> {
    if (!state.inventory || romIds.length === 0 || state.trashBusy) return;
    const root = state.inventory.root;
    state = { ...state, trashBusy: true };
    render();
    try {
      const plan = await deps.planTrash(root, romIds);
      const job = await openTrashPlanDialog(plan, {
        startTrashOperation: deps.startTrashOperation,
      });
      state = { ...state, trashBusy: false };
      if (job) {
        deps.log(
          "info",
          "ui",
          "Move to Trash queued",
          `operation_id=${job.id} items=${romIds.length} root=${root}`,
        );
        state = { ...state, selectedRomIds: [], lastSelectedRomId: null, selectedRomId: null };
        render();
        deps.onAddStarted(job);
      } else {
        render();
      }
    } catch (error) {
      state = { ...state, trashBusy: false };
      const message = errorMessage(error);
      deps.log("error", "ui", "Move to Trash plan failed", message);
      showToast("Could not prepare Move to Trash", { tone: "error", details: message });
      render();
    }
  }

  function renderToolbar(container: HTMLElement, inv: LibraryInventory) {
    if (state.selectedRomIds.length > 0) {
      renderSelectionToolbar(container, inv);
      return;
    }
    const filteredRoms = getFilteredRoms(inv);
    const totalForSystem = getSystemRomCount(inv);

    // Search
    const searchWrap = document.createElement("div");
    searchWrap.className = "toolbar-search";
    searchWrap.appendChild(makeSvgIcon("toolbar-search__icon icon", "#icon-search"));

    const searchInput = document.createElement("input");
    searchInput.type = "search";
    searchInput.className = "toolbar-search__input text-input";
    searchInput.placeholder = "Search ROMs…";
    searchInput.setAttribute("aria-label", "Search ROMs");
    searchInput.dataset.search = "";
    searchInput.dataset.focusId = "search";
    searchInput.value = state.search;
    searchWrap.appendChild(searchInput);

    if (state.search) {
      const clearBtn = document.createElement("button");
      clearBtn.className = "toolbar-search__clear";
      clearBtn.type = "button";
      clearBtn.setAttribute("aria-label", "Clear search");
      clearBtn.dataset.clearSearch = "";
      clearBtn.innerHTML = `<svg class="icon" aria-hidden="true"><use href="#icon-close"></use></svg>`;
      searchWrap.appendChild(clearBtn);
    }

    container.appendChild(searchWrap);

    // System filter (compact widths only — mirrors the sidebar at <=1119px)
    const systemWrap = document.createElement("div");
    systemWrap.className = "select-wrap library-system-filter";
    const systemSelect = document.createElement("select");
    systemSelect.className = "select";
    systemSelect.dataset.systemFilter = "";
    systemSelect.dataset.focusId = "system-filter";
    systemSelect.setAttribute("aria-label", "Filter by system");

    const allSystemsOption = document.createElement("option");
    allSystemsOption.value = "all";
    allSystemsOption.textContent = `All systems (${formatCount(inv.total_roms)})`;
    if (state.selectedSystem === "all") allSystemsOption.selected = true;
    systemSelect.appendChild(allSystemsOption);

    for (const system of inv.systems) {
      const option = document.createElement("option");
      option.value = system.system_id;
      option.textContent = `${system.name} (${formatCount(system.rom_count)})`;
      if (state.selectedSystem === system.system_id) option.selected = true;
      systemSelect.appendChild(option);
    }

    systemWrap.appendChild(systemSelect);
    container.appendChild(systemWrap);

    // Format filter (wrapped so ::after can draw a token-driven arrow)
    const formatWrap = document.createElement("div");
    formatWrap.className = "select-wrap";
    const formatSelect = document.createElement("select");
    formatSelect.className = "select";
    formatSelect.dataset.formatFilter = "";
    formatSelect.dataset.focusId = "format-filter";
    formatSelect.setAttribute("aria-label", "Filter by format");

    const allFormatsOption = document.createElement("option");
    allFormatsOption.value = "all";
    allFormatsOption.textContent = "All formats";
    if (state.formatFilter === "all") allFormatsOption.selected = true;
    formatSelect.appendChild(allFormatsOption);

    for (const { value, label } of getFormatOptions(inv)) {
      const option = document.createElement("option");
      option.value = value;
      option.textContent = label;
      if (state.formatFilter === value) option.selected = true;
      formatSelect.appendChild(option);
    }

    formatWrap.appendChild(formatSelect);
    container.appendChild(formatWrap);

    // Status filter (wrapped so ::after can draw a token-driven arrow)
    const statusWrap = document.createElement("div");
    statusWrap.className = "select-wrap";
    const statusSelect = document.createElement("select");
    statusSelect.className = "select";
    statusSelect.dataset.statusFilter = "";
    statusSelect.dataset.focusId = "status-filter";
    statusSelect.setAttribute("aria-label", "Filter by status");

    const allStatusesOption = document.createElement("option");
    allStatusesOption.value = "all";
    allStatusesOption.textContent = "All statuses";
    if (state.statusFilter === "all") allStatusesOption.selected = true;
    statusSelect.appendChild(allStatusesOption);

    const incompleteOption = document.createElement("option");
    incompleteOption.value = "incomplete";
    incompleteOption.textContent = "Incomplete only";
    if (state.statusFilter === "incomplete") incompleteOption.selected = true;
    statusSelect.appendChild(incompleteOption);

    statusWrap.appendChild(statusSelect);
    container.appendChild(statusWrap);

    // Count
    const countSpan = document.createElement("span");
    countSpan.className = "toolbar-count";
    countSpan.setAttribute("aria-live", "polite");
    countSpan.textContent = `${formatCount(filteredRoms.length)} of ${formatCount(totalForSystem)} ROMs`;
    container.appendChild(countSpan);

    // Clear filters (always rendered for stable toolbar height, disabled when no filters active)
    const hasFilters =
      state.search ||
      state.formatFilter !== "all" ||
      state.statusFilter !== "all" ||
      state.selectedSystem !== "all";
    const clearBtn = document.createElement("button");
    clearBtn.className = "btn btn--ghost";
    clearBtn.type = "button";
    clearBtn.dataset.clearFilters = "";
    clearBtn.textContent = "Clear filters";
    clearBtn.disabled = !hasFilters;
    if (!hasFilters) {
      clearBtn.setAttribute("aria-disabled", "true");
    }
    container.appendChild(clearBtn);
  }

  /* ------------------------------------------------------------------ */
  /* Table rendering                                                    */
  /* ------------------------------------------------------------------ */

  function renderTable(container: HTMLElement, inv: LibraryInventory) {
    const filteredRoms = getFilteredRoms(inv);

    if (filteredRoms.length === 0) {
      const emptyState = document.createElement("div");
      emptyState.className = "table-empty-state";
      if (inv.total_roms === 0) {
        emptyState.innerHTML = `
          <svg class="table-empty-state__icon icon" aria-hidden="true">
            <use href="#icon-rom"></use>
          </svg>
          <p class="table-empty-state__text">No ROMs in this library.</p>
        `;
      } else {
        emptyState.innerHTML = `
          <p class="table-empty-state__text">No ROMs match these filters.</p>
          <button class="btn btn--ghost" data-clear-filters type="button">Clear filters</button>
        `;
      }
      container.appendChild(emptyState);
      return;
    }

    const displayRows = buildDisplayRows(filteredRoms);

    if (displayRows.length > 500) {
      renderVirtualTable(container, displayRows);
    } else {
      renderStaticTable(container, displayRows);
    }
  }

  function buildDisplayRows(roms: RomEntry[]): DisplayRow[] {
    const rows: DisplayRow[] = [];
    for (const rom of roms) {
      rows.push({ kind: "rom", rom });
      if (state.expandedRomId === rom.id) {
        for (const file of rom.files) {
          rows.push({ kind: "file", rom, file });
        }
      }
    }
    return rows;
  }

  function createTableShell(roms: RomEntry[]): {
    tableWrap: HTMLDivElement;
    table: HTMLTableElement;
    tbody: HTMLTableSectionElement;
  } {
    const tableWrap = document.createElement("div");
    tableWrap.className = "table-wrap";

    const table = document.createElement("table");
    table.className = "data-table rom-table";
    table.setAttribute("role", "grid");

    table.innerHTML = `
      <caption class="sr-only">ROMs in library</caption>
      <colgroup>
        <col class="rom-table__col-select" />
        <col class="rom-table__col-name" />
        <col class="rom-table__col-format" />
        <col class="rom-table__col-size" />
        <col class="rom-table__col-files" />
        <col class="rom-table__col-status" />
      </colgroup>
      <thead role="rowgroup">
        <tr role="row">
          <th scope="col" role="columnheader" class="rom-select-cell">
            <input type="checkbox" data-select-all aria-label="Select all visible ROMs" />
          </th>
          <th scope="col" role="columnheader">Name</th>
          <th scope="col" role="columnheader">Format</th>
          <th scope="col" role="columnheader" class="num">Size</th>
          <th scope="col" role="columnheader" class="num">Files</th>
          <th scope="col" role="columnheader">Status</th>
        </tr>
      </thead>
      <tbody role="rowgroup"></tbody>
    `;

    const tbody = table.querySelector("tbody") as HTMLTableSectionElement;
    const selectAll = table.querySelector<HTMLInputElement>("[data-select-all]");
    if (selectAll) {
      const selectedVisible = roms.filter((rom) => isRomSelected(rom.id)).length;
      selectAll.checked = roms.length > 0 && selectedVisible === roms.length;
      selectAll.indeterminate = selectedVisible > 0 && selectedVisible < roms.length;
      selectAll.addEventListener("click", (event) => event.stopPropagation());
      selectAll.addEventListener("change", () => {
        handleSelectAllVisible(selectAll.checked, roms);
      });
    }
    tableWrap.appendChild(table);
    return { tableWrap, table, tbody };
  }

  function renderStaticTable(container: HTMLElement, rows: DisplayRow[]) {
    const roms = rows.filter((row) => row.kind === "rom").map((row) => row.rom);
    const { tableWrap, tbody } = createTableShell(roms);
    const fragment = document.createDocumentFragment();
    for (const row of rows) {
      fragment.appendChild(createDisplayRowElement(row));
    }
    tbody.appendChild(fragment);
    container.appendChild(tableWrap);
  }

  function renderVirtualTable(container: HTMLElement, rows: DisplayRow[]) {
    const OVERSCAN = 10;

    // Clean up observers from any previous virtual table render.
    cleanupViewportObservers();

    const viewport = document.createElement("div");
    viewport.className = "virtual-table-viewport";
    // No inline height — CSS fills the container via height:100%.

    const totalHeight = rows.length * ROW_HEIGHT;
    const spacer = document.createElement("div");
    spacer.className = "virtual-table-spacer";
    spacer.style.height = `${totalHeight}px`;
    spacer.style.position = "relative";

    const roms = rows.filter((row) => row.kind === "rom").map((row) => row.rom);
    const { tableWrap, tbody } = createTableShell(roms);
    tableWrap.classList.add("virtual-table-wrap");

    function renderVisibleRows() {
      const scrollTop = viewport.scrollTop;
      virtualScrollTop = scrollTop;
      // Measure the real viewport height each time. clientHeight is 0 before
      // layout; fall back to the container's clientHeight, then window height.
      let viewportHeight = viewport.clientHeight;
      if (!viewportHeight) {
        viewportHeight = container.clientHeight || window.innerHeight;
      }
      const startIndex = Math.max(0, Math.floor(scrollTop / ROW_HEIGHT) - OVERSCAN);
      const endIndex = Math.min(
        rows.length,
        Math.ceil((scrollTop + viewportHeight) / ROW_HEIGHT) + OVERSCAN,
      );

      tbody.innerHTML = "";
      const fragment = document.createDocumentFragment();
      for (let i = startIndex; i < endIndex; i++) {
        fragment.appendChild(createDisplayRowElement(rows[i]));
      }
      tbody.appendChild(fragment);
      tbody.style.transform = `translateY(${startIndex * ROW_HEIGHT}px)`;
    }

    spacer.appendChild(tableWrap);
    viewport.appendChild(spacer);
    container.appendChild(viewport);

    viewport.addEventListener("scroll", renderVisibleRows, { passive: true });

    // Observe viewport resize so overscan rows update when the window shrinks
    // or grows (e.g. sidebar toggle, window resize, detail pane open/close).
    if (typeof ResizeObserver !== "undefined") {
      viewportResizeObserver = new ResizeObserver(() => renderVisibleRows());
      viewportResizeObserver.observe(viewport);
    }

    // Window resize as a fallback for environments without ResizeObserver.
    viewportWindowResizeHandler = () => renderVisibleRows();
    window.addEventListener("resize", viewportWindowResizeHandler, { passive: true });

    // Initial render — synchronous first pass (may use fallback height), then
    // a rAF pass once layout has settled so the real clientHeight is used.
    if (virtualScrollTop > 0) viewport.scrollTop = virtualScrollTop;
    renderVisibleRows();
    requestAnimationFrame(() => {
      // Only re-render if the viewport is still in the DOM (it may have been
      // replaced by a subsequent render before rAF fires).
      if (!root.contains(viewport)) return;
      if (virtualScrollTop > 0) viewport.scrollTop = virtualScrollTop;
      renderVisibleRows();
    });
  }

  function createDisplayRowElement(row: DisplayRow): HTMLTableRowElement {
    if (row.kind === "rom") return createRomRow(row.rom);
    return createFileRow(row.rom, row.file);
  }

  function createRomRow(rom: RomEntry): HTMLTableRowElement {
    const tr = document.createElement("tr");
    tr.dataset.romId = rom.id;
    tr.setAttribute("role", "row");
    tr.tabIndex = 0;
    if (state.selectedRomId === rom.id) {
      tr.setAttribute("aria-selected", "true");
      tr.classList.add("rom-row--selected");
    }

    const showDisclosure = rom.files.length > 1;
    const isExpanded = state.expandedRomId === rom.id;
    const expandedRegionId = `rom-files-${rom.id}`;

    const selectCell = document.createElement("td");
    selectCell.className = "rom-select-cell";
    selectCell.setAttribute("role", "gridcell");
    const checkbox = document.createElement("input");
    checkbox.type = "checkbox";
    checkbox.className = "rom-select-checkbox";
    checkbox.dataset.romSelect = rom.id;
    checkbox.checked = isRomSelected(rom.id);
    checkbox.setAttribute("aria-label", `Select ${rom.title}`);
    checkbox.addEventListener("click", (event) => handleRomCheckboxClick(event, rom));
    selectCell.appendChild(checkbox);
    tr.appendChild(selectCell);

    // Name cell
    const nameCell = document.createElement("td");
    nameCell.setAttribute("role", "gridcell");
    const nameDiv = document.createElement("div");
    nameDiv.className = "rom-name-cell";

    if (showDisclosure) {
      const disclosureBtn = document.createElement("button");
      disclosureBtn.className = "disclosure-btn";
      disclosureBtn.type = "button";
      disclosureBtn.dataset.disclosure = rom.id;
      disclosureBtn.setAttribute(
        "aria-label",
        `${isExpanded ? "Collapse" : "Expand"} files for ${rom.title}`,
      );
      disclosureBtn.setAttribute("aria-expanded", String(isExpanded));
      disclosureBtn.setAttribute("aria-controls", expandedRegionId);
      disclosureBtn.innerHTML = `
        <svg class="icon icon--small" aria-hidden="true">
          <use href="#icon-chevron-${isExpanded ? "down" : "right"}"></use>
        </svg>
      `;
      nameDiv.appendChild(disclosureBtn);
    }

    const nameSpan = document.createElement("span");
    nameSpan.className = "rom-name";
    nameSpan.textContent = rom.title;
    nameDiv.appendChild(nameSpan);
    nameCell.appendChild(nameDiv);
    tr.appendChild(nameCell);

    const formatCell = document.createElement("td");
    formatCell.setAttribute("role", "gridcell");
    formatCell.className = "rom-table__format";
    formatCell.textContent = formatFormatCompact(rom.format, rom.primary_path);
    tr.appendChild(formatCell);

    const sizeCell = document.createElement("td");
    sizeCell.className = "num";
    sizeCell.setAttribute("role", "gridcell");
    sizeCell.textContent = formatBytesCompact(rom.size_bytes);
    tr.appendChild(sizeCell);

    const filesCell = document.createElement("td");
    filesCell.className = "num";
    filesCell.setAttribute("role", "gridcell");
    filesCell.textContent = String(rom.files.length);
    tr.appendChild(filesCell);

    const statusCell = document.createElement("td");
    statusCell.setAttribute("role", "gridcell");
    if (rom.incomplete) {
      statusCell.innerHTML = `
        <span class="chip chip--warning">
          <svg class="icon icon--small" aria-hidden="true"><use href="#icon-alert"></use></svg>
          Incomplete
        </span>
      `;
    }
    tr.appendChild(statusCell);

    return tr;
  }

  function createFileRow(rom: RomEntry, file: RomFile): HTMLTableRowElement {
    const tr = document.createElement("tr");
    tr.className = "rom-file-row";
    tr.dataset.fileOf = rom.id;
    tr.setAttribute("role", "row");
    // Only the first file row gets the id (aria-controls target); subsequent
    // file rows for the same ROM must not duplicate it.
    if (rom.files[0] === file) {
      tr.id = `rom-files-${rom.id}`;
    }

    const pathCell = document.createElement("td");
    pathCell.className = "rom-file-row__path";
    pathCell.setAttribute("role", "gridcell");
    pathCell.colSpan = 5;
    const pathSpan = document.createElement("span");
    pathSpan.className = "mono";
    pathSpan.textContent = file.path;
    pathCell.appendChild(pathSpan);
    tr.appendChild(pathCell);

    const sizeCell = document.createElement("td");
    sizeCell.className = "num rom-file-row__size";
    sizeCell.setAttribute("role", "gridcell");
    sizeCell.textContent = formatBytesCompact(file.size_bytes);
    tr.appendChild(sizeCell);

    return tr;
  }

  /* ------------------------------------------------------------------ */
  /* Delegated table events (survives virtual row rebuilds)             */
  /* ------------------------------------------------------------------ */

  function wireTableEvents(container: HTMLElement) {
    container.addEventListener("click", (event) => {
      const target = event.target as HTMLElement;

      // Disclosure button wins over row click (button is inside the row).
      const disclosure = target.closest<HTMLElement>("[data-disclosure]");
      if (disclosure && container.contains(disclosure)) {
        event.preventDefault();
        event.stopPropagation();
        const romId = disclosure.dataset.disclosure;
        if (romId) {
          setState({
            expandedRomId: state.expandedRomId === romId ? null : romId,
          });
        }
        return;
      }

      if (target.closest("[data-rom-select]") || target.closest("[data-select-all]")) return;
      const row = target.closest<HTMLElement>("[data-rom-id]");
      if (row && container.contains(row)) {
        const romId = row.dataset.romId;
        if (romId) setState({ selectedRomId: romId });
      }
    });

    container.addEventListener("keydown", (event) => {
      if (event.key !== "Enter" && event.key !== " ") return;
      const target = event.target as HTMLElement;
      if (target.closest("input, [data-disclosure]")) return;
      const row = target.closest<HTMLElement>("[data-rom-id]");
      if (!row || !container.contains(row)) return;
      const romId = row.dataset.romId;
      if (!romId) return;
      event.preventDefault();
      if (event.key === " ") {
        const rom = state.inventory ? findRom(state.inventory, romId) : null;
        if (!rom) return;
        const next = isRomSelected(romId)
          ? state.selectedRomIds.filter((id) => id !== romId)
          : [...state.selectedRomIds, romId];
        setState({ selectedRomIds: next, lastSelectedRomId: romId, selectedRomId: romId });
      } else {
        setState({ selectedRomId: romId });
      }
    });
  }

  /* ------------------------------------------------------------------ */
  /* Detail pane                                                        */
  /* ------------------------------------------------------------------ */

  function renderRatingBadge(ratingRaw: string | null | undefined): HTMLElement {
    const badge = document.createElement("span");
    badge.className = "rating-badge";
    const star = makeSvgIcon("icon rating-star", "#icon-star");
    const value = document.createElement("span");
    value.className = "rating-value mono";
    let rating5: number | null = null;
    if (typeof ratingRaw === "string" && ratingRaw.trim() !== "") {
      const parsed = Number.parseFloat(ratingRaw);
      if (Number.isFinite(parsed) && parsed > 0) {
        rating5 = Math.min(1, parsed) * 5;
      }
    }
    if (rating5 === null) {
      badge.classList.add("rating-badge--none");
      star.classList.add("rating-star--none");
      badge.setAttribute("aria-label", "No rating available");
      badge.title = "No rating available";
      value.textContent = "—";
    } else {
      const tier = rating5 >= 4 ? "high" : rating5 >= 2.5 ? "mid" : "low";
      star.classList.add(`rating-star--${tier}`);
      const rounded = (Math.round(rating5 * 10) / 10).toFixed(1);
      value.textContent = rounded;
      badge.setAttribute("aria-label", `Rated ${rounded} out of 5`);
      badge.title = `Rated ${rounded} out of 5`;
    }
    badge.append(star, value);
    return badge;
  }

  function renderDetail(container: HTMLElement, inv: LibraryInventory) {
    if (!state.selectedRomId) {
      container.innerHTML = `
        <div class="detail-empty">
          <svg class="detail-empty__icon icon" aria-hidden="true">
            <use href="#icon-rom"></use>
          </svg>
          <p class="detail-empty__text">Select a ROM to see its files, hashes, and metadata.</p>
        </div>
      `;
      return;
    }

    const rom = findRom(inv, state.selectedRomId);
    if (!rom) {
      container.innerHTML = `
        <div class="detail-empty">
          <p class="detail-empty__text">ROM not found.</p>
        </div>
      `;
      return;
    }

    const closeBtn = document.createElement("button");
    closeBtn.className = "detail-close";
    closeBtn.type = "button";
    closeBtn.dataset.closeDetail = "";
    closeBtn.setAttribute("aria-label", "Close details");
    closeBtn.innerHTML = `<svg class="icon" aria-hidden="true"><use href="#icon-close"></use></svg>`;
    container.appendChild(closeBtn);

    const detailHeader = document.createElement("div");
    detailHeader.className = "detail-header";

    const title = document.createElement("h2");
    title.className = "detail-title";
    title.textContent = rom.title;
    detailHeader.appendChild(title);

    const meta = document.createElement("div");
    meta.className = "detail-meta";
    const systemTag = document.createElement("span");
    systemTag.className = "system-tag";
    systemTag.textContent = formatSystemTag(rom.system_id);
    meta.appendChild(systemTag);
    meta.appendChild(
      renderRatingBadge(
        state.metadata?.game_found ? state.metadata.fields.rating : null,
      ),
    );
    const formatLabel = document.createElement("span");
    formatLabel.className = "detail-format";
    formatLabel.tabIndex = 0;
    formatLabel.setAttribute("role", "note");
    const fileCount = rom.files.length;
    const formatText = `${formatFormatLabel(rom.format)} (${fileCount} ${fileCount === 1 ? "file" : "files"})`;
    formatLabel.setAttribute("aria-label", formatText);
    formatLabel.title = formatText;
    const formatIcon = makeSvgIcon(
      "icon icon--small",
      rom.format === "single_file" ? "#icon-file" : "#icon-disc",
    );
    const formatFileCount = document.createElement("span");
    formatFileCount.className = "detail-format__count mono";
    formatFileCount.textContent = String(fileCount);
    formatLabel.append(formatIcon, formatFileCount);
    meta.appendChild(formatLabel);
    detailHeader.appendChild(meta);

    container.appendChild(detailHeader);

    const detailActions = document.createElement("div");
    detailActions.className = "detail-actions";
    const trashButton = document.createElement("button");
    trashButton.type = "button";
    trashButton.className = "btn btn--secondary detail-trash-btn";
    trashButton.setAttribute("aria-label", `Move to Trash: ${rom.title}`);
    trashButton.innerHTML = `<svg class="icon icon--small" aria-hidden="true"><use href="#icon-trash"></use></svg><span>Move to Trash</span>`;
    trashButton.addEventListener("click", () => {
      void handleMoveToTrash([rom.id]);
    });
    detailActions.appendChild(trashButton);
    container.appendChild(detailActions);

    const sections = document.createElement("div");
    sections.className = "detail-sections";

    // Artwork carousel sits right before Overview.
    renderImageCarousel(sections, rom, inv);

    // Overview (relevant, non-duplicated facts; Incomplete comes last so
    // Metadata follows it directly).
    const overviewSection = document.createElement("section");
    overviewSection.className = "detail-section";
    const overviewTitle = document.createElement("h3");
    overviewTitle.className = "detail-section__title";
    overviewTitle.textContent = "Overview";
    overviewSection.appendChild(overviewTitle);

    const overviewDl = document.createElement("dl");
    overviewDl.className = "detail-dl";
    const appendOverviewRow = (
      label: string,
      value: string,
      isMono = false,
    ) => {
      const row = document.createElement("div");
      row.className = "detail-dl__row";
      const dt = document.createElement("dt");
      dt.textContent = label;
      const dd = document.createElement("dd");
      dd.textContent = value;
      if (isMono) dd.className = "mono";
      row.appendChild(dt);
      row.appendChild(dd);
      overviewDl.appendChild(row);
    };
    appendOverviewRow("Size", formatBytes(rom.size_bytes), true);
    appendOverviewRow("Files", String(rom.files.length), true);
    appendOverviewRow("Incomplete", rom.incomplete ? "Yes" : "No", false);
    overviewSection.appendChild(overviewDl);

    if (rom.incomplete) {
      const callout = document.createElement("div");
      callout.className = "callout callout--warning";
      callout.style.marginTop = "12px";
      callout.innerHTML = `
        <div class="callout__icon">
          <svg class="icon" aria-hidden="true"><use href="#icon-alert"></use></svg>
        </div>
        <div class="callout__content">
          <p class="callout__title">Incomplete multi-file ROM</p>
          <p class="callout__message">
            ${rom.files.length} of ${rom.files.length + rom.missing_files.length} referenced files were found.
            Restore the missing files before modifying this ROM.
          </p>
        </div>
      `;
      if (rom.missing_files.length > 0) {
        const list = document.createElement("ul");
        list.className = "callout__list mono";
        for (const missing of rom.missing_files) {
          const li = document.createElement("li");
          li.textContent = missing;
          list.appendChild(li);
        }
        callout.querySelector(".callout__content")?.appendChild(list);
      }
      overviewSection.appendChild(callout);
    }

    // Metadata is the primary information, followed by Overview.
    renderMetadataSection(sections, rom);
    sections.appendChild(overviewSection);

    // Technical details are secondary and collapsed by default.
    const technical = document.createElement("details");
    technical.className = "detail-section detail-technical";
    const summary = document.createElement("summary");
    summary.className = "detail-section__title detail-technical__summary";
    const chevron = makeSvgIcon(
      "icon icon--small detail-technical__chevron",
      "#icon-chevron-right",
    );
    const summaryText = document.createElement("span");
    summaryText.textContent = `Files and hashes (${rom.files.length})`;
    summary.append(chevron, summaryText);
    technical.appendChild(summary);

    const technicalBody = document.createElement("div");
    technicalBody.className = "detail-technical__body";

    const filesSection = document.createElement("section");
    filesSection.className = "detail-section";
    const filesTitle = document.createElement("h3");
    filesTitle.className = "detail-section__title";
    filesTitle.textContent = "Files";
    filesSection.appendChild(filesTitle);

    const filesList = document.createElement("ul");
    filesList.className = "detail-files";
    for (const file of rom.files) {
      const fileItem = document.createElement("li");
      fileItem.className = "detail-file";
      const pathSpan = document.createElement("span");
      pathSpan.className = "detail-file__path mono";
      pathSpan.textContent = file.path;
      fileItem.appendChild(pathSpan);
      const sizeSpan = document.createElement("span");
      sizeSpan.className = "detail-file__size mono";
      sizeSpan.textContent = formatBytes(file.size_bytes);
      fileItem.appendChild(sizeSpan);
      filesList.appendChild(fileItem);
    }
    filesSection.appendChild(filesList);
    technicalBody.appendChild(filesSection);

    const hashesSection = document.createElement("section");
    hashesSection.className = "detail-section";
    const hashesTitle = document.createElement("h3");
    hashesTitle.className = "detail-section__title";
    hashesTitle.textContent = "Hashes";
    hashesSection.appendChild(hashesTitle);

    const hashesDl = document.createElement("dl");
    hashesDl.className = "detail-dl";
    for (const hashName of ["CRC32", "MD5", "SHA-1"]) {
      const row = document.createElement("div");
      row.className = "detail-dl__row";
      const dt = document.createElement("dt");
      dt.textContent = hashName;
      const dd = document.createElement("dd");
      dd.className = "mono detail-dl__muted";
      dd.textContent = "Not calculated";
      row.appendChild(dt);
      row.appendChild(dd);
      hashesDl.appendChild(row);
    }
    hashesSection.appendChild(hashesDl);
    technicalBody.appendChild(hashesSection);

    technical.appendChild(technicalBody);
    sections.appendChild(technical);

    container.appendChild(sections);

    // Schedule an async gamelist-metadata load for this ROM. renderDetail runs
    // synchronously inside render(), so the load is deferred to the next
    // animation frame and guarded against duplicate scheduling.
    ensureRomMetadataLoaded(rom);
  }

  /* ------------------------------------------------------------------ */
  /* Image carousel (applied library metadata only)                     */
  /* ------------------------------------------------------------------ */

  const IMAGE_CAROUSEL_FIELDS: Array<{ field: string; label: string }> = [
    { field: "image", label: "Cover art" },
    { field: "titleshot", label: "Title screen" },
    { field: "screenshot", label: "Screenshot" },
    { field: "thumbnail", label: "Logo" },
  ];

  function renderImageCarousel(
    container: HTMLElement,
    rom: RomEntry,
    inv: LibraryInventory,
  ) {
    const section = document.createElement("section");
    section.className = "detail-carousel";
    section.setAttribute("aria-label", "Artwork");
    section.tabIndex = 0;

    const slides: Array<{ field: string; label: string; path: string }> = [];
    const meta = state.metadata;
    if (meta?.game_found) {
      const available = new Set(meta.available_images ?? []);
      for (const item of IMAGE_CAROUSEL_FIELDS) {
        if (!available.has(item.field)) continue;
        const value = meta.fields[item.field as keyof typeof meta.fields];
        if (typeof value === "string" && value.trim() !== "") {
          slides.push({ field: item.field, label: item.label, path: value });
        }
      }
    }

    const stage = document.createElement("div");
    stage.className = "detail-carousel__stage";

    if (slides.length === 0) {
      const loading = !meta && !state.metadataError && !rom.incomplete;
      const placeholder = document.createElement("div");
      placeholder.className = "detail-carousel__placeholder";
      placeholder.innerHTML = `
        <svg class="icon" aria-hidden="true"><use href="#icon-image"></use></svg>
        <p data-carousel-placeholder-text>${loading ? "Loading artwork…" : "No image available"}</p>
      `;
      stage.appendChild(placeholder);
      section.appendChild(stage);
      container.appendChild(section);
      return;
    }

    const index = Math.min(
      Math.max(state.carouselIndex, 0),
      slides.length - 1,
    );
    if (index !== state.carouselIndex) {
      state = { ...state, carouselIndex: index };
    }
    const slide = slides[index];
    const key = `${rom.id}:${slide.field}:${slide.path}`;
    const cached = carouselImageCache.get(key);

    const img = document.createElement("img");
    img.className = "detail-carousel__image";
    img.alt = `${slide.label} for ${rom.title}`;
    img.dataset.carouselImage = slide.field;
    img.dataset.carouselKey = key;
    img.hidden = true;

    const placeholder = document.createElement("div");
    placeholder.className = "detail-carousel__placeholder";
    placeholder.innerHTML = `
      <svg class="icon" aria-hidden="true"><use href="#icon-image"></use></svg>
      <p data-carousel-placeholder-text></p>
    `;
    const placeholderText = placeholder.querySelector<HTMLElement>(
      "[data-carousel-placeholder-text]",
    )!;

    if (cached === undefined) {
      placeholder.hidden = false;
      placeholderText.textContent = "Loading image…";
      void loadCarouselImage(rom, inv.root, slide, key);
    } else if (cached === null) {
      placeholder.hidden = false;
      placeholderText.textContent = "No image available";
    } else {
      img.src = cached;
      img.hidden = false;
      placeholder.hidden = true;
    }

    stage.append(img, placeholder);
    section.appendChild(stage);

    const footer = document.createElement("div");
    footer.className = "detail-carousel__footer";

    if (slides.length > 1) {
      const prev = document.createElement("button");
      prev.type = "button";
      prev.className = "icon-btn icon-btn--outlined detail-carousel__nav";
      prev.dataset.focusId = "carousel-prev";
      prev.setAttribute("aria-label", "Previous image");
      prev.title = "Previous image";
      prev.innerHTML = `<svg class="icon icon--small" aria-hidden="true"><use href="#icon-chevron-left"></use></svg>`;
      prev.addEventListener("click", () => {
        setState({
          carouselIndex: (index - 1 + slides.length) % slides.length,
        });
      });
      footer.appendChild(prev);
    }

    const caption = document.createElement("span");
    caption.className = "detail-carousel__caption";
    caption.textContent =
      slides.length > 1
        ? `${slide.label} · ${index + 1} / ${slides.length}`
        : slide.label;
    footer.appendChild(caption);

    if (slides.length > 1) {
      const next = document.createElement("button");
      next.type = "button";
      next.className = "icon-btn icon-btn--outlined detail-carousel__nav";
      next.dataset.focusId = "carousel-next";
      next.setAttribute("aria-label", "Next image");
      next.title = "Next image";
      next.innerHTML = `<svg class="icon icon--small" aria-hidden="true"><use href="#icon-chevron-right"></use></svg>`;
      next.addEventListener("click", () => {
        setState({ carouselIndex: (index + 1) % slides.length });
      });
      footer.appendChild(next);
    }

    section.appendChild(footer);
    if (slides.length > 1) {
      section.addEventListener("keydown", (event) => {
        if (event.key === "ArrowLeft") {
          event.preventDefault();
          setState({
            carouselIndex: (index - 1 + slides.length) % slides.length,
          });
        } else if (event.key === "ArrowRight") {
          event.preventDefault();
          setState({
            carouselIndex: (index + 1) % slides.length,
          });
        }
      });
    }
    container.appendChild(section);
  }

  async function loadCarouselImage(
    rom: RomEntry,
    libraryRoot: string,
    slide: { field: string; label: string; path: string },
    key: string,
  ) {
    if (carouselImagePending.has(key)) return;
    carouselImagePending.add(key);
    const seq = carouselRequestSeq;
    let data: string | null = null;
    try {
      data = await deps.getRomImage(
        libraryRoot,
        rom.system_id,
        rom.id,
        slide.field,
      );
    } catch (error) {
      deps.log(
        "debug",
        "ui",
        "Failed to load ROM image",
        `system=${rom.system_id} field=${slide.field} ${errorMessage(error)}`,
      );
      data = null;
    } finally {
      carouselImagePending.delete(key);
    }
    carouselImageCache.set(key, data);
    if (destroyed || seq !== carouselRequestSeq) return;
    if (state.selectedRomId !== rom.id) return;
    const carousel = root.querySelector<HTMLElement>(".detail-carousel");
    const img = carousel?.querySelector<HTMLImageElement>(
      "[data-carousel-image]",
    );
    if (!carousel || !img || img.dataset.carouselKey !== key) return;
    const placeholder = carousel.querySelector<HTMLElement>(
      ".detail-carousel__placeholder",
    );
    const placeholderText = carousel.querySelector<HTMLElement>(
      "[data-carousel-placeholder-text]",
    );
    if (data) {
      img.src = data;
      img.hidden = false;
      if (placeholder) placeholder.hidden = true;
    } else {
      img.hidden = true;
      if (placeholder) placeholder.hidden = false;
      if (placeholderText) placeholderText.textContent = "No image available";
    }
  }

  /* ------------------------------------------------------------------ */
  /* Metadata section (detail pane)                                     */
  /* ------------------------------------------------------------------ */

  function renderMetadataSection(container: HTMLElement, rom: RomEntry) {
    const section = document.createElement("section");
    section.className = "detail-section detail-section--metadata";

    const title = document.createElement("h3");
    title.className = "detail-section__title";
    title.textContent = "Metadata";

    const fetchButton = document.createElement("button");
    fetchButton.className = "btn btn--secondary";
    fetchButton.type = "button";
    fetchButton.dataset.focusId = "fetch-metadata";
    fetchButton.setAttribute("aria-label", `Fetch metadata for ${rom.title}`);
    fetchButton.innerHTML = `<svg class="icon icon--small" aria-hidden="true"><use href="#icon-download"></use></svg> ${state.metadataBusy ? "Fetching…" : "Fetch metadata"}`;
    const busy = state.metadataBusy;
    fetchButton.disabled = rom.incomplete || busy;
    if (busy) {
      fetchButton.setAttribute("aria-busy", "true");
    }
    fetchButton.addEventListener("click", () => void handleFetchMetadata(rom));

    const titleRow = document.createElement("div");
    titleRow.className = "detail-section__title-row";
    titleRow.append(title, fetchButton);
    section.appendChild(titleRow);

    if (rom.incomplete) {
      const note = document.createElement("p");
      note.className = "detail-section__note";
      note.textContent = "Incomplete ROMs cannot be updated.";
      section.appendChild(note);
    }

    // Action error callout (plan failure) with Open Settings + Dismiss.
    if (state.metadataActionError) {
      const callout = document.createElement("div");
      callout.className = "callout callout--danger detail-section__callout";
      callout.setAttribute("role", "alert");
      callout.innerHTML = `
        <div class="callout__icon"><svg class="icon" aria-hidden="true"><use href="#icon-alert"></use></svg></div>
        <div class="callout__content">
          <p class="callout__title">Could not fetch metadata</p>
          <p class="callout__message">${escapeHtml(state.metadataActionError)}</p>
        </div>
      `;
      const actions = document.createElement("div");
      actions.className = "callout__actions";
      const settingsBtn = document.createElement("button");
      settingsBtn.className = "btn btn--secondary";
      settingsBtn.type = "button";
      settingsBtn.textContent = "Open Settings";
      settingsBtn.addEventListener("click", () => deps.openSettings());
      const dismissBtn = document.createElement("button");
      dismissBtn.className = "btn btn--ghost";
      dismissBtn.type = "button";
      dismissBtn.textContent = "Dismiss";
      dismissBtn.addEventListener("click", () =>
        setState({ metadataActionError: null }),
      );
      actions.append(settingsBtn, dismissBtn);
      callout.appendChild(actions);
      section.appendChild(callout);
    }

    // Gamelist sync status body. Incomplete ROMs skip the read entirely; the
    // note above already explains why the action is blocked.
    if (!rom.incomplete) {
      if (state.metadataError) {
        const err = document.createElement("p");
        err.className = "detail-section__note detail-section__note--danger";
        err.textContent = `Could not read metadata: ${state.metadataError}`;
        err.setAttribute("role", "status");
        section.appendChild(err);
      } else if (state.metadata) {
        const meta = state.metadata;
        if (meta.game_found) {
          let description: string | null = null;
          const dl = document.createElement("dl");
          dl.className = "detail-dl detail-metadata";
          for (const [key, value] of Object.entries(meta.fields)) {
            if (value === null || value === undefined || value === "") continue;
            // Media values are shown in the artwork carousel, not repeated as
            // technical paths in the metadata fact list.
            if (isMediaField(key)) continue;
            // Rating lives in Overview as stars; description has its own
            // justified, clampable block below.
            if (key === "rating") continue;
            if (key === "desc") {
              description = value;
              continue;
            }
            const row = document.createElement("div");
            row.className = "detail-dl__row";
            const dt = document.createElement("dt");
            dt.textContent = metadataFieldLabel(key);
            const dd = document.createElement("dd");
            dd.textContent = key === "releasedate" ? formatReleaseDate(value) : value;
            if (key === "releasedate") dd.classList.add("mono");
            row.append(dt, dd);
            dl.appendChild(row);
          }
          if (description) {
            const block = document.createElement("div");
            block.className = "detail-description-block";
            const label = document.createElement("p");
            label.className = "detail-description__label";
            label.textContent = "Description";
            const paragraph = document.createElement("p");
            paragraph.className = "detail-description";
            paragraph.textContent = description;
            if (!descriptionExpanded) {
              paragraph.classList.add("detail-description--clamped");
            }
            const toggle = document.createElement("button");
            toggle.type = "button";
            toggle.className = "btn btn--ghost detail-description__toggle";
            toggle.textContent = descriptionExpanded ? "Show less" : "Show more";
            toggle.hidden = true;
            toggle.setAttribute("aria-expanded", String(descriptionExpanded));
            toggle.addEventListener("click", () => {
              descriptionExpanded = !descriptionExpanded;
              paragraph.classList.toggle(
                "detail-description--clamped",
                !descriptionExpanded,
              );
              toggle.textContent = descriptionExpanded ? "Show less" : "Show more";
              toggle.setAttribute("aria-expanded", String(descriptionExpanded));
            });
            block.append(label, paragraph, toggle);
            section.appendChild(block);
            // Show the toggle only when the collapsed text exceeds 5 lines.
            requestAnimationFrame(() => {
              if (!paragraph.isConnected) return;
              if (!descriptionExpanded && paragraph.scrollHeight > paragraph.clientHeight + 1) {
                toggle.hidden = false;
              } else if (descriptionExpanded) {
                toggle.hidden = false;
              }
            });
          }
          if (dl.childElementCount === 0 && !description) {
            const empty = document.createElement("p");
            empty.className = "detail-section__note";
            empty.textContent = "No fields in gamelist.xml yet.";
            section.appendChild(empty);
          } else if (dl.childElementCount > 0) {
            section.appendChild(dl);
          }
        } else {
          const notFound = document.createElement("p");
          notFound.className = "detail-section__note";
          notFound.textContent = "Not in gamelist.xml yet.";
          section.appendChild(notFound);
        }
      } else {
        // Loading or about to be scheduled.
        const loading = document.createElement("p");
        loading.className = "detail-section__note";
        loading.textContent = "Loading metadata…";
        loading.setAttribute("aria-live", "polite");
        section.appendChild(loading);
      }
    }

    container.appendChild(section);
  }

  /* ------------------------------------------------------------------ */
  /* Gamelist metadata loading (race-safe)                              */
  /* ------------------------------------------------------------------ */

  const MEDIA_METADATA_FIELDS = new Set([
    "image",
    "thumbnail",
    "marquee",
    "video",
    "fanart",
    "titleshot",
    "screenshot",
  ]);

  function isMediaField(field: string): boolean {
    return MEDIA_METADATA_FIELDS.has(field);
  }

  // renderDetail runs synchronously inside render(); schedule the load on the
  // next frame so state updates never re-enter an in-progress render. The
  // callback always processes the LATEST selected ROM (not the captured one),
  // so an A→B selection change within the same frame cannot leave B stuck on
  // "Loading metadata…": the single pending rAF simply loads B instead.
  // metadataRomId is claimed before the request starts, so a re-render with
  // an unchanged selection never issues a duplicate request.
  function ensureRomMetadataLoaded(rom: RomEntry) {
    if (rom.incomplete) return;
    if (state.metadataRomId === rom.id) return; // loading, loaded or errored
    if (metadataLoadScheduled) return;
    metadataLoadScheduled = true;
    requestAnimationFrame(() => {
      metadataLoadScheduled = false;
      const inventory = state.inventory;
      if (destroyed || !inventory) return;
      const selectedId = state.selectedRomId;
      if (!selectedId) return;
      const selected = findRom(inventory, selectedId);
      if (!selected || selected.incomplete) return;
      if (state.metadataRomId === selected.id) return;

      const seq = ++metadataLoadSeq;
      state = {
        ...state,
        metadataRomId: selected.id,
        metadataLoading: true,
        metadata: null,
        metadataError: null,
      };
      render();

      deps
        .getRomMetadata(inventory.root, selected.system_id, selected.id)
        .then((info) => {
          if (destroyed) return;
          if (seq !== metadataLoadSeq) return; // stale — selection changed
          setState({
            metadataLoading: false,
            metadata: info,
            metadataError: null,
          });
        })
        .catch((error) => {
          const message = errorMessage(error);
          if (destroyed) return;
          deps.log(
            "warn",
            "ui",
            "Failed to read ROM metadata",
            `system=${selected.system_id} rom=${selected.primary_path} ${message}`,
          );
          if (seq !== metadataLoadSeq) return; // stale — selection changed
          setState({ metadataLoading: false, metadataError: message });
        });
    });
  }

  /* ------------------------------------------------------------------ */
  /* Queries                                                            */
  /* ------------------------------------------------------------------ */

  function getFilteredRoms(inv: LibraryInventory): RomEntry[] {
    let roms: RomEntry[] = [];
    if (state.selectedSystem === "all") {
      for (const system of inv.systems) roms = roms.concat(system.roms);
    } else {
      const system = inv.systems.find((s) => s.system_id === state.selectedSystem);
      if (system) roms = [...system.roms];
    }
    if (state.search) {
      const needle = state.search.toLowerCase();
      roms = roms.filter((rom) => {
        if (rom.title.toLowerCase().includes(needle)) return true;
        return rom.files.some((f) => f.path.toLowerCase().includes(needle));
      });
    }
    if (state.formatFilter !== "all") {
      roms = roms.filter((rom) => rom.format === state.formatFilter);
    }
    if (state.statusFilter === "incomplete") {
      roms = roms.filter((rom) => rom.incomplete);
    }
    return roms;
  }

  function getSystemRomCount(inv: LibraryInventory): number {
    if (state.selectedSystem === "all") return inv.total_roms;
    const system = inv.systems.find((s) => s.system_id === state.selectedSystem);
    return system?.rom_count || 0;
  }

  function getFormatOptions(
    inv: LibraryInventory,
  ): Array<{ value: string; label: string }> {
    const formats = new Set<RomFormat>();
    const systems =
      state.selectedSystem === "all"
        ? inv.systems
        : inv.systems.filter((s) => s.system_id === state.selectedSystem);
    for (const system of systems) {
      for (const rom of system.roms) formats.add(rom.format);
    }
    return Array.from(formats)
      .sort()
      .map((format) => ({ value: format, label: formatFormatLabel(format) }));
  }

  function findRom(inv: LibraryInventory, romId: string): RomEntry | null {
    for (const system of inv.systems) {
      const rom = system.roms.find((r) => r.id === romId);
      if (rom) return rom;
    }
    return null;
  }

  /* ------------------------------------------------------------------ */
  /* Actions                                                            */
  /* ------------------------------------------------------------------ */

  async function handleChooseFolder() {
    deps.log("info", "ui", "Choosing library folder");
    const path = await deps.chooseFolder();
    if (!path) {
      deps.log("info", "ui", "Library folder dialog cancelled");
      return;
    }
    deps.log("info", "ui", "Library folder chosen", `path=${path}`);
    await handleOpenLibrary(path);
  }

  async function handleOpenLibrary(path: string) {
    deps.log("info", "ui", "Opening library", `path=${path}`);
    virtualScrollTop = 0;
    setState({ loading: true, error: null });
    deps.onStatus("Loading library…");

    const startedAt = Date.now();
    try {
      const inventory = await deps.openLibrary(path);
      const durationMs = Date.now() - startedAt;
      deps.log(
        "info",
        "ui",
        "Library opened",
        `systems=${inventory.systems.length} roms=${inventory.total_roms} duration=${durationMs}ms`,
      );
      setState({
        inventory,
        loading: false,
        error: null,
        selectedSystem: "all",
        search: "",
        formatFilter: "all",
        statusFilter: "all",
        selectedRomId: null,
        expandedRomId: null,
        selectedRomIds: [],
        lastSelectedRomId: null,
      });
      deps.onStatus(`Library loaded: ${inventory.name}`);
      deps.onLibraryChanged(inventory);
    } catch (error) {
      const message = errorMessage(error);
      const durationMs = Date.now() - startedAt;
      deps.log("error", "ui", "Failed to open library", `${message} duration=${durationMs}ms`);
      // Keep recent list visible when no library has been loaded yet.
      setState({ loading: false, error: message });
      deps.onStatus("Failed to load library");
      deps.onLibraryChanged(null);
    }
  }

  async function handleReload() {
    if (!state.inventory) return;
    deps.log("info", "ui", "Reloading library", `path=${state.inventory.root}`);
    await handleOpenLibrary(state.inventory.root);
  }

  /* ------------------------------------------------------------------ */
  /* Add ROMs actions (Phase 3)                                          */
  /* ------------------------------------------------------------------ */

  function buildDropzone(): HTMLElement {
    const dropzone = document.createElement("div");
    dropzone.className = dragActive
      ? "add-dropzone add-dropzone--active"
      : "add-dropzone";
    dropzone.dataset.dropzone = "";
    dropzone.setAttribute("role", "group");
    dropzone.setAttribute("aria-label", "Add ROMs dropzone");

    const line = document.createElement("div");
    line.className = "add-dropzone__line";

    const icon = makeSvgIcon("add-dropzone__icon icon", "#icon-add");
    line.appendChild(icon);

    const body = document.createElement("div");
    body.className = "add-dropzone__body";

    const title = document.createElement("p");
    title.className = "add-dropzone__title";
    title.textContent = "Drop ROMs here";
    body.appendChild(title);

    const hint = document.createElement("p");
    hint.className = "add-dropzone__hint";
    hint.textContent = "or choose files with Add ROMs";
    body.appendChild(hint);

    line.appendChild(body);

    const chooseButton = document.createElement("button");
    chooseButton.type = "button";
    chooseButton.className = "btn btn--ghost add-dropzone__button";
    chooseButton.dataset.action = "add-roms-dropzone";
    chooseButton.textContent = "Choose files";
    line.appendChild(chooseButton);

    dropzone.appendChild(line);

    const caption = document.createElement("p");
    caption.className = "add-dropzone__caption";
    caption.textContent =
      "Supported: zip, 7z, cue/bin, gdi, m3u, iso, cso, chd, pbp, nes, sfc, gba, …";
    dropzone.appendChild(caption);

    return dropzone;
  }

  function setDragActive(active: boolean): void {
    dragActive = active;
    const dropzone = root.querySelector<HTMLElement>("[data-dropzone]");
    dropzone?.classList.toggle("add-dropzone--active", active);
  }

  function wireDropzone(dropzone: HTMLElement): void {
    let dragDepth = 0;

    dropzone.addEventListener("dragenter", (event) => {
      event.preventDefault();
      dragDepth += 1;
      if (dragDepth === 1) setDragActive(true);
    });
    dropzone.addEventListener("dragover", (event) => {
      event.preventDefault();
      setDragActive(true);
    });
    dropzone.addEventListener("dragleave", (event) => {
      event.preventDefault();
      dragDepth = Math.max(0, dragDepth - 1);
      if (dragDepth === 0) setDragActive(false);
    });
    dropzone.addEventListener("drop", (event) => {
      event.preventDefault();
      dragDepth = 0;
      setDragActive(false);
      const files = event.dataTransfer?.files;
      if (!files || files.length === 0) return;
      const paths: string[] = [];
      for (const file of Array.from(files)) {
        const path = (file as unknown as { path?: string }).path;
        if (path) paths.push(path);
      }
      if (paths.length === 0) {
        deps.log(
          "warn",
          "ui",
          "Could not read dropped file paths",
          "Use the Add ROMs button to choose files instead.",
        );
        showToast(
          "Could not read dropped file paths. Use Add ROMs to choose files.",
          { tone: "error" },
        );
        return;
      }
      void addRomFiles(paths);
    });
  }

  async function handleChooseRomFiles(): Promise<void> {
    if (!state.inventory || state.addBusy) return;
    deps.log("info", "ui", "Choosing ROM files");
    let paths: string[];
    try {
      paths = await deps.chooseRomFiles();
    } catch (error) {
      const message = errorMessage(error);
      deps.log("warn", "ui", "ROM file picker failed", message);
      return;
    }
    if (paths.length === 0) {
      deps.log("info", "ui", "ROM file picker cancelled");
      return;
    }
    await addRomFiles(paths);
  }

  async function addRomFiles(paths: string[]): Promise<void> {
    if (destroyed) return;
    const clean = paths.map((path) => path.trim()).filter((path) => path.length > 0);
    if (clean.length === 0) return;
    if (!state.inventory) {
      deps.log("warn", "ui", "Cannot add ROMs without a library");
      return;
    }
    if (state.addBusy) return;

    const rootPath = state.inventory.root;
    deps.log("info", "ui", "Planning ROM additions", `count=${clean.length}`);
    deps.onStatus("Planning additions…");
    setState({ addBusy: true, addError: null });

    try {
      const plan = await deps.planAddRom(rootPath, clean, {});
      if (destroyed) return;
      deps.log(
        "info",
        "ui",
        "Add ROM plan ready",
        `plan_id=${plan.id} items=${plan.items.length}`,
      );
      setState({ addBusy: false });
      deps.onStatus("Add ROM plan ready");
      openAddRomReviewDialog(plan, {
        replan: (overrides) => deps.planAddRom(rootPath, clean, overrides),
        start: (planId, decisions) => {
          deps.log(
            "info",
            "ui",
            "Adding ROMs confirmed",
            `plan_id=${planId} items=${decisions.length}`,
          );
          return deps.startAddOperation(planId, decisions);
        },
        onStarted: (job) => {
          deps.log("info", "ui", "Add operation queued", `operation_id=${job.id}`);
          deps.onAddStarted(job);
        },
        log: deps.log,
      });
    } catch (error) {
      const message = errorMessage(error);
      deps.log("error", "ui", "Add ROM plan failed", message);
      if (destroyed) return;
      setState({ addBusy: false, addError: message });
      deps.onStatus("Could not plan ROM additions");
      showToast("Could not plan ROM additions", { tone: "error", details: message });
    }
  }

  /* ------------------------------------------------------------------ */
  /* Metadata actions (Phase 2)                                         */
  /* ------------------------------------------------------------------ */

  async function handleFetchMetadata(rom: RomEntry) {
    if (state.metadataBusy || !state.inventory || rom.incomplete) return;
    setState({ metadataBusy: true, metadataActionError: null });
    deps.onStatus("Fetching metadata…");
    deps.log(
      "info",
      "ui",
      "Requesting metadata plan",
      `system=${rom.system_id} rom=${rom.primary_path}`,
    );
    const libraryRoot = state.inventory.root;
    try {
      const plan = await deps.planMetadata(
        libraryRoot,
        rom.system_id,
        [rom.id],
      );
      if (destroyed) return;
      if (state.selectedRomId !== rom.id) {
        // Selection moved on while the plan was building; drop the result.
        deps.log(
          "debug",
          "ui",
          "Metadata plan discarded (selection changed)",
          `system=${plan.system_id} plan_id=${plan.id}`,
        );
        // The "Fetching metadata…" status would otherwise stick. Restore the
        // idle label only when no newer fetch is in flight (a selection
        // change clears metadataBusy, a new fetch sets it again).
        if (!state.metadataBusy) {
          deps.onStatus(
            state.inventory
              ? `Library loaded: ${state.inventory.name}`
              : "Ready",
          );
        }
        return;
      }
      deps.log(
        "info",
        "ui",
        "Metadata plan ready",
        `system=${plan.system_id} entries=${plan.summary.total}` +
          ` matched=${plan.summary.matched} doubtful=${plan.summary.doubtful}` +
          ` unmatched=${plan.summary.unmatched} errors=${plan.summary.errors}`,
      );
      setState({ metadataBusy: false });
      deps.onStatus("Metadata plan ready");
      openMetadataReviewDialog(plan, {
        applyPlan: (planId, selectedRomIds) =>
          deps.applyMetadataPlan(planId, selectedRomIds),
        log: (level, category, message, details) =>
          deps.log(level, category, message, details),
        onApplied: handleMetadataApplied,
      });
    } catch (error) {
      const message = errorMessage(error);
      deps.log("error", "ui", "Metadata plan failed", message);
      if (destroyed) return;
      if (state.selectedRomId !== rom.id) {
        // The error belonged to a ROM that is no longer selected. The
        // selection-change reset already cleared the busy flag; restore the
        // idle status unless a newer fetch is running.
        if (!state.metadataBusy) {
          deps.onStatus(
            state.inventory
              ? `Library loaded: ${state.inventory.name}`
              : "Ready",
          );
        }
        return;
      }
      setState({ metadataBusy: false, metadataActionError: message });
      deps.onStatus("Could not fetch metadata");
    }
  }

  function handleMetadataApplied(result: MetadataApplyResult): void {
    // Invalidate any in-flight gamelist read so the refetch starts fresh.
    metadataLoadSeq += 1;
    let notice =
      `Added ${formatCount(result.fields_added)} fields and downloaded ` +
      `${formatCount(result.media_downloaded.length)} media to gamelist.xml.`;
    if (result.backup_path) {
      notice += ` Backup saved at ${result.backup_path}.`;
    }
    deps.log(
      "info",
      "ui",
      "Metadata applied",
      `roms=${result.applied_rom_ids.length} gamelist=${result.gamelist_path}` +
        `${result.backup_path ? ` backup=${result.backup_path}` : ""}`,
    );
    deps.onStatus("Metadata applied");
    showToast(
      `Metadata applied: ${formatCount(result.fields_added)} fields added, ${formatCount(result.media_downloaded.length)} media downloaded.`,
      {
        tone: "success",
        details: result.backup_path ? `Backup: ${result.backup_path}` : undefined,
      },
    );
    // metadataRomId = null makes the detail pane reload the gamelist state.
    setState({
      metadataRomId: null,
      metadataLoading: false,
      metadata: null,
      metadataError: null,
      metadataActionError: null,
      metadataBusy: false,
    });
  }

  async function loadSettings() {
    try {
      const settings = await deps.getSettings();
      state.recent = settings.recent_libraries;
    } catch (error) {
      deps.log("warn", "ui", "Failed to load settings", errorMessage(error));
    }
  }

  function revealSelectedRomInTable(romId: string) {
    if (!state.inventory) return;
    const viewport = root.querySelector<HTMLElement>(
      ".virtual-table-viewport",
    );
    if (viewport) {
      const displayRows = buildDisplayRows(getFilteredRoms(state.inventory));
      const index = displayRows.findIndex(
        (row) => row.kind === "rom" && row.rom.id === romId,
      );
      if (index < 0) return;
      const headerHeight = ROW_HEIGHT;
      const rowTop = index * ROW_HEIGHT;
      const rowBottom = rowTop + ROW_HEIGHT;
      const visibleTop = viewport.scrollTop + headerHeight;
      const visibleBottom = viewport.scrollTop + viewport.clientHeight;
      let target = viewport.scrollTop;
      if (rowTop < visibleTop) {
        target = Math.max(0, rowTop - headerHeight);
      } else if (rowBottom > visibleBottom) {
        target = rowBottom - viewport.clientHeight;
      }
      if (target !== viewport.scrollTop) {
        viewport.scrollTop = target;
        virtualScrollTop = target;
        viewport.dispatchEvent(new Event("scroll"));
      }
      const row = root.querySelector<HTMLElement>(
        `tr[data-rom-id="${cssEscape(romId)}"]`,
      );
      row?.focus({ preventScroll: true });
      return;
    }
    const staticWrap = root.querySelector<HTMLElement>(
      ".table-wrap:not(.virtual-table-wrap)",
    );
    const row = root.querySelector<HTMLElement>(
      `tr[data-rom-id="${cssEscape(romId)}"]`,
    );
    if (row) {
      row.focus({ preventScroll: true });
      row.scrollIntoView({ block: "nearest" });
    }
    void staticWrap;
  }

  /* ------------------------------------------------------------------ */
  /* Keyboard                                                           */
  /* ------------------------------------------------------------------ */

  function setupKeyboardShortcuts() {
    keyHandler = (event: KeyboardEvent) => {
      // Library shortcuts belong to the Library view only. While another
      // view is displayed (library root hidden) or a modal dialog is open,
      // they must not act — the Settings view and dialogs manage their own
      // keyboard interaction.
      if (destroyed || root.hidden) return;
      if (document.querySelector(".modal-backdrop")) return;

      const target = event.target as HTMLElement;
      const inputType = target instanceof HTMLInputElement ? target.type : "";
      const isNonTextInput =
        target.tagName === "INPUT" &&
        ["checkbox", "radio", "button", "submit", "reset", "file", "range", "color"].includes(
          inputType,
        );
      const isTypingTarget =
        (target.tagName === "INPUT" && !isNonTextInput) ||
        target.tagName === "TEXTAREA" ||
        target.tagName === "SELECT" ||
        target.isContentEditable;
      const isTextEntryTarget =
        target.tagName === "TEXTAREA" ||
        target.isContentEditable ||
        (target.tagName === "INPUT" && !isNonTextInput);

      // "/" focuses search when not already typing
      if (event.key === "/" && !isTypingTarget) {
        event.preventDefault();
        const searchInput = root.querySelector<HTMLInputElement>("[data-search]");
        searchInput?.focus();
        return;
      }

      // Esc clears search (if focused) else clears selection
      if (event.key === "Escape") {
        const searchInput = root.querySelector<HTMLInputElement>("[data-search]");
        if (searchInput && document.activeElement === searchInput) {
          if (state.search) {
            virtualScrollTop = 0;
            setState({ search: "" });
          } else {
            searchInput.blur();
          }
          return;
        }
        if (state.selectedRomIds.length > 0 || state.selectedRomId) {
          setState({ selectedRomId: null, selectedRomIds: [], lastSelectedRomId: null });
          return;
        }
      }

      // Delete moves checked ROMs (or the selected detail ROM) to Trash.
      if (event.key === "Delete" && !isTextEntryTarget) {
        const ids =
          state.selectedRomIds.length > 0
            ? [...state.selectedRomIds]
            : state.selectedRomId
              ? [state.selectedRomId]
              : [];
        if (ids.length > 0) {
          event.preventDefault();
          void handleMoveToTrash(ids);
          return;
        }
      }

      // Up/Down moves selection through visible filtered ROMs — but only
      // when focus is NOT in a typing control.
      if ((event.key === "ArrowUp" || event.key === "ArrowDown") && state.inventory) {
        if (isTypingTarget) return;
        const filteredRoms = getFilteredRoms(state.inventory);
        if (filteredRoms.length === 0) return;

        const currentIndex = state.selectedRomId
          ? filteredRoms.findIndex((r) => r.id === state.selectedRomId)
          : -1;

        let nextIndex = currentIndex;
        if (event.key === "ArrowUp") {
          nextIndex = currentIndex > 0 ? currentIndex - 1 : filteredRoms.length - 1;
        } else {
          nextIndex =
            currentIndex < filteredRoms.length - 1 ? currentIndex + 1 : 0;
        }

        if (nextIndex >= 0 && nextIndex < filteredRoms.length) {
          event.preventDefault();
          const nextRom = filteredRoms[nextIndex];
          setState({ selectedRomId: nextRom.id });
          requestAnimationFrame(() => {
            revealSelectedRomInTable(nextRom.id);
          });
        }
      }
    };

    document.addEventListener("keydown", keyHandler);
  }

  /* ------------------------------------------------------------------ */
  /* Helpers                                                            */
  /* ------------------------------------------------------------------ */

  function escapeHtml(text: string): string {
    const div = document.createElement("div");
    div.textContent = text;
    return div.innerHTML;
  }

  function cssEscape(value: string): string {
    return value.replace(/\\/g, "\\\\").replace(/"/g, '\\"');
  }

  function makeSvgIcon(className: string, href: string): SVGSVGElement {
    const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
    svg.setAttribute("class", className);
    svg.setAttribute("aria-hidden", "true");
    const use = document.createElementNS("http://www.w3.org/2000/svg", "use");
    use.setAttributeNS("http://www.w3.org/1999/xlink", "href", href);
    svg.appendChild(use);
    return svg;
  }

  /* ------------------------------------------------------------------ */
  /* Public API                                                         */
  /* ------------------------------------------------------------------ */

  return {
    async init() {
      await loadSettings();
      render();
      setupKeyboardShortcuts();
    },
    async reload() {
      await handleReload();
    },
    destroy() {
      destroyed = true;
      if (keyHandler) document.removeEventListener("keydown", keyHandler);
      if (searchDebounceTimer) window.clearTimeout(searchDebounceTimer);
      cleanupViewportObservers();
      root.innerHTML = "";
    },
    getState() {
      return state;
    },
    async addRomFiles(paths: string[]) {
      await addRomFiles(paths);
    },
    setDragActive(active: boolean) {
      setDragActive(active);
    },
  };
}
