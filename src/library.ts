// Library view module — manages the complete Library UI state and rendering.

import type {
  AppSettings,
  LibraryInventory,
  RomEntry,
  RomFormat,
} from "./types";
import {
  formatBytes,
  formatCount,
  formatDateTime,
  formatFormatLabel,
  formatSystemTag,
} from "./format";

interface LibraryViewDeps {
  chooseFolder(): Promise<string | null>;
  openLibrary(path: string): Promise<LibraryInventory>;
  getSettings(): Promise<AppSettings>;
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
}

export interface LibraryView {
  init(): Promise<void>;
  reload(): Promise<void>;
  destroy(): void;
  getState(): Readonly<LibraryViewState>;
}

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
  };

  let searchDebounceTimer: number | null = null;
  let keyHandler: ((event: KeyboardEvent) => void) | null = null;
  // Cache for virtual table scroll position
  let virtualScrollTop = 0;

  function setState(partial: Partial<LibraryViewState>) {
    state = { ...state, ...partial };
    render();
  }

  function render() {
    // Preserve virtual table scroll position before clearing
    const virtualViewport = root.querySelector(".virtual-table-viewport");
    if (virtualViewport) {
      virtualScrollTop = virtualViewport.scrollTop;
    }

    root.innerHTML = "";

    if (state.loading) {
      renderLoading();
    } else if (state.error && !state.inventory) {
      renderError();
    } else if (!state.inventory) {
      renderEmpty();
    } else {
      renderLibrary();
    }

    // Restore virtual table scroll position after render
    if (state.inventory) {
      const newViewport = root.querySelector(".virtual-table-viewport");
      if (newViewport && virtualScrollTop > 0) {
        newViewport.scrollTop = virtualScrollTop;
      }
    }
  }

  function renderEmpty() {
    const page = document.createElement("div");
    page.className = "page";

    const header = document.createElement("header");
    header.className = "page-header";
    header.innerHTML = `
      <div class="page-header__top">
        <div>
          <p class="eyebrow">LIBRARY / LOCAL FOLDER</p>
          <h1 class="page-title">Library</h1>
        </div>
      </div>
      <p class="page-meta">Select a ROM library folder to browse its contents.</p>
    `;
    page.appendChild(header);

    const emptyState = document.createElement("div");
    emptyState.className = "empty-state";

    const icon = document.createElementNS("http://www.w3.org/2000/svg", "svg");
    icon.setAttribute("class", "empty-state__icon");
    icon.setAttribute("aria-hidden", "true");
    const iconUse = document.createElementNS("http://www.w3.org/2000/svg", "use");
    iconUse.setAttributeNS("http://www.w3.org/1999/xlink", "href", "#icon-rom");
    icon.appendChild(iconUse);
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

    page.appendChild(emptyState);
    root.appendChild(page);

    // Wire up events
    page
      .querySelector('[data-action="choose-folder"]')
      ?.addEventListener("click", () => handleChooseFolder());

    page
      .querySelector('[data-action="toggle-manual"]')
      ?.addEventListener("click", () => {
        manualWrap.hidden = !manualWrap.hidden;
        if (!manualWrap.hidden) {
          manualInput.focus();
        }
      });

    page
      .querySelector('[data-action="open-manual"]')
      ?.addEventListener("click", () => {
        const path = manualInput.value.trim();
        if (path) handleOpenLibrary(path);
      });

    manualInput.addEventListener("keydown", (event) => {
      if (event.key === "Enter") {
        const path = manualInput.value.trim();
        if (path) handleOpenLibrary(path);
      }
    });

    // Recent library buttons
    const recentBtns = page.querySelectorAll<HTMLButtonElement>(".recent-library-btn");
    for (const btn of recentBtns) {
      btn.addEventListener("click", () => {
        const path = btn.dataset.path;
        if (path) handleOpenLibrary(path);
      });
    }
  }

  function renderLoading() {
    const page = document.createElement("div");
    page.className = "page";

    const header = document.createElement("header");
    header.className = "page-header";
    header.innerHTML = `
      <div class="page-header__top">
        <div>
          <p class="eyebrow">LIBRARY / LOCAL FOLDER</p>
          <h1 class="page-title">Library</h1>
        </div>
      </div>
      <p class="page-meta">Loading library…</p>
    `;
    page.appendChild(header);

    const loadingState = document.createElement("div");
    loadingState.className = "loading-state";
    loadingState.innerHTML = `
      <div class="spinner" aria-hidden="true"></div>
      <p class="loading-state__text">Scanning ROM files…</p>
    `;
    page.appendChild(loadingState);

    root.appendChild(page);
  }

  function renderError() {
    const page = document.createElement("div");
    page.className = "page";

    const header = document.createElement("header");
    header.className = "page-header";
    header.innerHTML = `
      <div class="page-header__top">
        <div>
          <p class="eyebrow">LIBRARY / LOCAL FOLDER</p>
          <h1 class="page-title">Library</h1>
        </div>
      </div>
    `;
    page.appendChild(header);

    const errorState = document.createElement("div");
    errorState.className = "error-state callout callout--danger";
    errorState.innerHTML = `
      <div class="callout__icon">
        <svg class="icon" aria-hidden="true"><use href="#icon-alert"></use></svg>
      </div>
      <div class="callout__content">
        <h3 class="callout__title">Failed to load library</h3>
        <p class="callout__message">${escapeHtml(state.error || "Unknown error")}</p>
      </div>
      <div class="callout__actions">
        <button class="btn btn--primary" data-action="choose-folder" type="button">
          Choose folder
        </button>
        <button class="btn btn--secondary" data-action="retry" type="button">
          Try again
        </button>
      </div>
    `;
    page.appendChild(errorState);

    root.appendChild(page);

    page
      .querySelector('[data-action="choose-folder"]')
      ?.addEventListener("click", () => handleChooseFolder());

    page
      .querySelector('[data-action="retry"]')
      ?.addEventListener("click", () => {
        if (state.inventory) {
          handleOpenLibrary(state.inventory.root);
        } else if (state.recent.length > 0) {
          handleOpenLibrary(state.recent[0].path);
        } else {
          handleChooseFolder();
        }
      });
  }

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

    // Toolbar
    const toolbar = document.createElement("div");
    toolbar.className = "library-toolbar";
    renderToolbar(toolbar, inv);
    main.appendChild(toolbar);

    // Table container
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

    // Wire up events
    page
      .querySelector('[data-action="choose-folder"]')
      ?.addEventListener("click", () => handleChooseFolder());

    page
      .querySelector('[data-action="reload"]')
      ?.addEventListener("click", () => handleReload());

    // Sidebar events
    const sidebarBtns = sidebar.querySelectorAll<HTMLButtonElement>("[data-system-id]");
    for (const btn of sidebarBtns) {
      btn.addEventListener("click", () => {
        const systemId = btn.dataset.systemId;
        if (systemId) {
          virtualScrollTop = 0;
          setState({
            selectedSystem: systemId,
            selectedRomId: null,
            expandedRomId: null,
          });
        }
      });
    }

    // Toolbar events
    const searchInput = toolbar.querySelector<HTMLInputElement>("[data-search]");
    searchInput?.addEventListener("input", () => {
      if (searchDebounceTimer) {
        window.clearTimeout(searchDebounceTimer);
      }
      searchDebounceTimer = window.setTimeout(() => {
        virtualScrollTop = 0;
        setState({ search: searchInput.value });
      }, 150);
    });

    toolbar
      .querySelector("[data-clear-search]")
      ?.addEventListener("click", () => {
        virtualScrollTop = 0;
        setState({ search: "" });
      });

    const formatSelect = toolbar.querySelector<HTMLSelectElement>("[data-format-filter]");
    formatSelect?.addEventListener("change", () => {
      virtualScrollTop = 0;
      setState({ formatFilter: formatSelect.value as "all" | RomFormat });
    });

    const statusSelect = toolbar.querySelector<HTMLSelectElement>("[data-status-filter]");
    statusSelect?.addEventListener("change", () => {
      virtualScrollTop = 0;
      setState({ statusFilter: statusSelect.value as "all" | "incomplete" });
    });

    toolbar
      .querySelector("[data-clear-filters]")
      ?.addEventListener("click", () => {
        virtualScrollTop = 0;
        setState({ search: "", formatFilter: "all", statusFilter: "all" });
      });

    // Table row events
    const tableRows = tableContainer.querySelectorAll<HTMLElement>("[data-rom-id]");
    for (const row of tableRows) {
      row.addEventListener("click", () => {
        const romId = row.dataset.romId;
        if (romId) setState({ selectedRomId: romId });
      });

      row.addEventListener("keydown", (event) => {
        if (event.key === "Enter" || event.key === " ") {
          event.preventDefault();
          const romId = row.dataset.romId;
          if (romId) setState({ selectedRomId: romId });
        }
      });
    }

    // Disclosure buttons
    const disclosureBtns = tableContainer.querySelectorAll<HTMLElement>("[data-disclosure]");
    for (const btn of disclosureBtns) {
      btn.addEventListener("click", (event) => {
        event.stopPropagation();
        const romId = btn.dataset.disclosure;
        if (romId) {
          setState({
            expandedRomId: state.expandedRomId === romId ? null : romId,
          });
        }
      });
    }

    // Detail pane close button
    detail
      .querySelector("[data-close-detail]")
      ?.addEventListener("click", () => {
        setState({ selectedRomId: null });
      });

    // Focus selected row and scroll into view
    if (state.selectedRomId) {
      const selectedRow = tableContainer.querySelector<HTMLElement>(
        `[data-rom-id="${cssEscape(state.selectedRomId)}"]`,
      );
      if (selectedRow) {
        selectedRow.focus({ preventScroll: true });
        selectedRow.scrollIntoView({ block: "nearest" });
      }
    }
  }

  function renderSidebar(container: HTMLElement, inv: LibraryInventory) {
    const allBtn = document.createElement("button");
    allBtn.className = "sidebar-item";
    if (state.selectedSystem === "all") {
      allBtn.classList.add("sidebar-item--active");
    }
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
        const warning = document.createElementNS("http://www.w3.org/2000/svg", "svg");
        warning.setAttribute("class", "sidebar-item__warning icon icon--small");
        warning.setAttribute("aria-hidden", "true");
        const use = document.createElementNS("http://www.w3.org/2000/svg", "use");
        use.setAttributeNS("http://www.w3.org/1999/xlink", "href", "#icon-alert");
        warning.appendChild(use);
        btn.appendChild(warning);
      }

      const countSpan = document.createElement("span");
      countSpan.className = "sidebar-item__count";
      countSpan.textContent = formatCount(system.rom_count);
      btn.appendChild(countSpan);

      container.appendChild(btn);
    }
  }

  function renderToolbar(container: HTMLElement, inv: LibraryInventory) {
    const filteredRoms = getFilteredRoms(inv);
    const totalForSystem = getSystemRomCount(inv);

    // Search
    const searchWrap = document.createElement("div");
    searchWrap.className = "toolbar-search";

    const searchIcon = document.createElementNS("http://www.w3.org/2000/svg", "svg");
    searchIcon.setAttribute("class", "toolbar-search__icon icon");
    searchIcon.setAttribute("aria-hidden", "true");
    const searchUse = document.createElementNS("http://www.w3.org/2000/svg", "use");
    searchUse.setAttributeNS("http://www.w3.org/1999/xlink", "href", "#icon-search");
    searchIcon.appendChild(searchUse);
    searchWrap.appendChild(searchIcon);

    const searchInput = document.createElement("input");
    searchInput.type = "search";
    searchInput.className = "toolbar-search__input text-input";
    searchInput.placeholder = "Search ROMs…";
    searchInput.setAttribute("aria-label", "Search ROMs");
    searchInput.dataset.search = "";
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

    // Format filter
    const formatSelect = document.createElement("select");
    formatSelect.className = "select";
    formatSelect.dataset.formatFilter = "";
    formatSelect.setAttribute("aria-label", "Filter by format");

    const allFormatsOption = document.createElement("option");
    allFormatsOption.value = "all";
    allFormatsOption.textContent = "All formats";
    if (state.formatFilter === "all") allFormatsOption.selected = true;
    formatSelect.appendChild(allFormatsOption);

    const formatOptions = getFormatOptions(inv);
    for (const { value, label } of formatOptions) {
      const option = document.createElement("option");
      option.value = value;
      option.textContent = label;
      if (state.formatFilter === value) option.selected = true;
      formatSelect.appendChild(option);
    }

    container.appendChild(formatSelect);

    // Status filter
    const statusSelect = document.createElement("select");
    statusSelect.className = "select";
    statusSelect.dataset.statusFilter = "";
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

    container.appendChild(statusSelect);

    // Count
    const countSpan = document.createElement("span");
    countSpan.className = "toolbar-count";
    countSpan.textContent = `${formatCount(filteredRoms.length)} of ${formatCount(totalForSystem)} ROMs`;
    container.appendChild(countSpan);

    // Clear filters
    if (state.search || state.formatFilter !== "all" || state.statusFilter !== "all") {
      const clearBtn = document.createElement("button");
      clearBtn.className = "btn btn--ghost";
      clearBtn.type = "button";
      clearBtn.dataset.clearFilters = "";
      clearBtn.textContent = "Clear filters";
      container.appendChild(clearBtn);
    }
  }

  function renderTable(container: HTMLElement, inv: LibraryInventory) {
    const filteredRoms = getFilteredRoms(inv);

    if (filteredRoms.length === 0) {
      const emptyState = document.createElement("div");
      emptyState.className = "table-empty-state";
      if (inv.total_roms === 0) {
        emptyState.innerHTML = `
          <svg class="table-empty-state__icon" aria-hidden="true">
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

    // Virtualization for large lists (>500 rows)
    if (filteredRoms.length > 500) {
      renderVirtualTable(container, filteredRoms);
    } else {
      renderStaticTable(container, filteredRoms);
    }
  }

  function createTableShell(): {
    tableWrap: HTMLDivElement;
    tbody: HTMLTableSectionElement;
  } {
    const tableWrap = document.createElement("div");
    tableWrap.className = "table-wrap";

    const table = document.createElement("table");
    table.className = "data-table rom-table";

    table.innerHTML = `
      <caption class="sr-only">ROMs in library</caption>
      <thead>
        <tr>
          <th scope="col">Name</th>
          <th scope="col">Format</th>
          <th scope="col" class="num">Size</th>
          <th scope="col" class="num">Files</th>
          <th scope="col">Status</th>
        </tr>
      </thead>
      <tbody></tbody>
    `;

    const tbody = table.querySelector("tbody") as HTMLTableSectionElement;
    tableWrap.appendChild(table);
    return { tableWrap, tbody };
  }

  function renderStaticTable(container: HTMLElement, roms: RomEntry[]) {
    const { tableWrap, tbody } = createTableShell();

    for (const rom of roms) {
      const row = createRomRow(rom);
      tbody.appendChild(row);
    }

    container.appendChild(tableWrap);
  }

  function renderVirtualTable(container: HTMLElement, roms: RomEntry[]) {
    const ROW_HEIGHT = 32;
    const OVERSCAN = 10;
    const VIEWPORT_HEIGHT = 600;

    const viewport = document.createElement("div");
    viewport.className = "virtual-table-viewport";
    viewport.style.height = `${VIEWPORT_HEIGHT}px`;

    const totalHeight = roms.length * ROW_HEIGHT;
    const spacer = document.createElement("div");
    spacer.className = "virtual-table-spacer";
    spacer.style.height = `${totalHeight}px`;
    spacer.style.position = "relative";

    const { tableWrap, tbody } = createTableShell();
    tableWrap.classList.add("virtual-table-wrap");

    function renderVisibleRows() {
      const scrollTop = viewport.scrollTop;
      virtualScrollTop = scrollTop;
      const startIndex = Math.max(0, Math.floor(scrollTop / ROW_HEIGHT) - OVERSCAN);
      const endIndex = Math.min(
        roms.length,
        Math.ceil((scrollTop + VIEWPORT_HEIGHT) / ROW_HEIGHT) + OVERSCAN,
      );

      tbody.innerHTML = "";
      const fragment = document.createDocumentFragment();
      for (let i = startIndex; i < endIndex; i++) {
        const row = createRomRow(roms[i]);
        fragment.appendChild(row);
      }
      tbody.appendChild(fragment);

      // Position the tbody
      tbody.style.transform = `translateY(${startIndex * ROW_HEIGHT}px)`;
    }

    spacer.appendChild(tableWrap);
    viewport.appendChild(spacer);
    container.appendChild(viewport);

    viewport.addEventListener("scroll", () => {
      renderVisibleRows();
    }, { passive: true });

    // Restore scroll position
    if (virtualScrollTop > 0) {
      viewport.scrollTop = virtualScrollTop;
    }

    renderVisibleRows();
  }

  function createRomRow(rom: RomEntry): HTMLTableRowElement {
    const row = document.createElement("tr");
    row.dataset.romId = rom.id;
    row.tabIndex = 0;
    row.setAttribute("role", "row");
    if (state.selectedRomId === rom.id) {
      row.setAttribute("aria-selected", "true");
      row.classList.add("rom-row--selected");
    }

    const showDisclosure = rom.files.length > 1;
    const isExpanded = state.expandedRomId === rom.id;

    // Name cell
    const nameCell = document.createElement("td");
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
    row.appendChild(nameCell);

    // Format cell
    const formatCell = document.createElement("td");
    formatCell.textContent = formatFormatLabel(rom.format);
    row.appendChild(formatCell);

    // Size cell
    const sizeCell = document.createElement("td");
    sizeCell.className = "num";
    sizeCell.textContent = formatBytes(rom.size_bytes);
    row.appendChild(sizeCell);

    // Files cell
    const filesCell = document.createElement("td");
    filesCell.className = "num";
    filesCell.textContent = String(rom.files.length);
    row.appendChild(filesCell);

    // Status cell
    const statusCell = document.createElement("td");
    if (rom.incomplete) {
      statusCell.innerHTML = `
        <span class="chip chip--warning">
          <svg class="icon icon--small" aria-hidden="true"><use href="#icon-alert"></use></svg>
          Incomplete
        </span>
      `;
    }
    row.appendChild(statusCell);

    return row;
  }

  function renderDetail(container: HTMLElement, inv: LibraryInventory) {
    if (!state.selectedRomId) {
      container.innerHTML = `
        <div class="detail-empty">
          <svg class="detail-empty__icon" aria-hidden="true">
            <use href="#icon-rom"></use>
          </svg>
          <p class="detail-empty__text">Select a ROM to see its files and hashes.</p>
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

    const system = inv.systems.find((s) => s.system_id === rom.system_id);

    // Close button
    const closeBtn = document.createElement("button");
    closeBtn.className = "detail-close";
    closeBtn.type = "button";
    closeBtn.dataset.closeDetail = "";
    closeBtn.setAttribute("aria-label", "Close details");
    closeBtn.innerHTML = `<svg class="icon" aria-hidden="true"><use href="#icon-close"></use></svg>`;
    container.appendChild(closeBtn);

    // Header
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

    const formatLabel = document.createElement("span");
    formatLabel.className = "detail-format";
    formatLabel.textContent = formatFormatLabel(rom.format);
    meta.appendChild(formatLabel);

    detailHeader.appendChild(meta);
    container.appendChild(detailHeader);

    // Sections
    const sections = document.createElement("div");
    sections.className = "detail-sections";

    // Overview section
    const overviewSection = document.createElement("section");
    overviewSection.className = "detail-section";

    const overviewTitle = document.createElement("h3");
    overviewTitle.className = "detail-section__title";
    overviewTitle.textContent = "Overview";
    overviewSection.appendChild(overviewTitle);

    const overviewDl = document.createElement("dl");
    overviewDl.className = "detail-dl";

    const overviewRows: Array<[string, string, boolean]> = [
      ["System", system?.name || rom.system_id, false],
      ["Format", formatFormatLabel(rom.format), false],
      ["Size", formatBytes(rom.size_bytes), true],
      ["Files", String(rom.files.length), true],
      ["Incomplete", rom.incomplete ? "Yes" : "No", false],
    ];

    for (const [label, value, isMono] of overviewRows) {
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
    }

    overviewSection.appendChild(overviewDl);

    // Incomplete callout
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

    sections.appendChild(overviewSection);

    // Files section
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
    sections.appendChild(filesSection);

    // Hashes section
    const hashesSection = document.createElement("section");
    hashesSection.className = "detail-section";

    const hashesTitle = document.createElement("h3");
    hashesTitle.className = "detail-section__title";
    hashesTitle.textContent = "Hashes";
    hashesSection.appendChild(hashesTitle);

    const hashesDl = document.createElement("dl");
    hashesDl.className = "detail-dl";

    const hashRows = ["CRC32", "MD5", "SHA-1"];
    for (const hashName of hashRows) {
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
    sections.appendChild(hashesSection);

    container.appendChild(sections);
  }

  function getFilteredRoms(inv: LibraryInventory): RomEntry[] {
    let roms: RomEntry[] = [];

    if (state.selectedSystem === "all") {
      for (const system of inv.systems) {
        roms = roms.concat(system.roms);
      }
    } else {
      const system = inv.systems.find((s) => s.system_id === state.selectedSystem);
      if (system) roms = [...system.roms];
    }

    if (state.search) {
      const searchLower = state.search.toLowerCase();
      roms = roms.filter((rom) => {
        const titleMatch = rom.title.toLowerCase().includes(searchLower);
        const fileMatch = rom.files.some((file) =>
          file.path.toLowerCase().includes(searchLower),
        );
        return titleMatch || fileMatch;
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
      for (const rom of system.roms) {
        formats.add(rom.format);
      }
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

    try {
      const inventory = await deps.openLibrary(path);
      deps.log(
        "info",
        "ui",
        "Library opened",
        `systems=${inventory.systems.length} roms=${inventory.total_roms}`,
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
      });
      deps.onStatus(`Library loaded: ${inventory.name}`);
      deps.onLibraryChanged(inventory);
    } catch (error) {
      const message = typeof error === "string" ? error : String(error);
      deps.log("error", "ui", "Failed to open library", message);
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

  async function loadSettings() {
    try {
      const settings = await deps.getSettings();
      state.recent = settings.recent_libraries;
    } catch (error) {
      deps.log("warn", "ui", "Failed to load settings", String(error));
    }
  }

  function setupKeyboardShortcuts() {
    keyHandler = (event: KeyboardEvent) => {
      const target = event.target as HTMLElement;
      const isInput =
        target.tagName === "INPUT" ||
        target.tagName === "TEXTAREA" ||
        target.tagName === "SELECT" ||
        target.isContentEditable;

      // "/" focuses search
      if (event.key === "/" && !isInput) {
        event.preventDefault();
        const searchInput = root.querySelector<HTMLInputElement>("[data-search]");
        searchInput?.focus();
        return;
      }

      // Esc clears search or selection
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
        if (state.selectedRomId) {
          setState({ selectedRomId: null });
          return;
        }
      }

      // Up/Down arrow navigation
      if ((event.key === "ArrowUp" || event.key === "ArrowDown") && state.inventory) {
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
          setState({ selectedRomId: filteredRoms[nextIndex].id });
          // After render, scroll into view
          requestAnimationFrame(() => {
            const selectedRow = root.querySelector<HTMLElement>(
              `[data-rom-id="${cssEscape(filteredRoms[nextIndex].id)}"]`,
            );
            if (selectedRow) {
              selectedRow.scrollIntoView({ block: "nearest" });
              selectedRow.focus({ preventScroll: true });
            }
          });
        }
      }
    };

    document.addEventListener("keydown", keyHandler);
  }

  function escapeHtml(text: string): string {
    const div = document.createElement("div");
    div.textContent = text;
    return div.innerHTML;
  }

  function cssEscape(value: string): string {
    // Simple CSS escape for attribute selectors
    return value.replace(/"/g, '\\"').replace(/\\/g, "\\\\");
  }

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
      if (keyHandler) {
        document.removeEventListener("keydown", keyHandler);
      }
      if (searchDebounceTimer) {
        window.clearTimeout(searchDebounceTimer);
      }
      root.innerHTML = "";
    },
    getState() {
      return state;
    },
  };
}
