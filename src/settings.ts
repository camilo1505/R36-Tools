// Settings view — ScreenScraper credentials, connection test, metadata cache.

import { errorMessage } from "./api";
import { formatBytes, formatCount } from "./format";
import { confirmDialog, createModal } from "./modal";
import type {
  ConnectionTestResult,
  LogLevel,
  SaveCredentialsInput,
  ScreenScraperStatus,
} from "./types";

export interface SettingsViewDeps {
  getStatus(): Promise<ScreenScraperStatus>;
  saveCredentials(input: SaveCredentialsInput): Promise<ScreenScraperStatus>;
  clearCredentials(): Promise<ScreenScraperStatus>;
  testConnection(): Promise<ConnectionTestResult>;
  clearCache(): Promise<ScreenScraperStatus>;
  log(
    level: LogLevel,
    category: string,
    message: string,
    details?: string,
  ): void;
  onStatus(text: string): void;
}

export interface SettingsView {
  init(): Promise<void>;
  refresh(): Promise<void>;
  show(): void;
  destroy(): void;
}

type StatusPatch = { resetConnection?: boolean };

function escapeHtml(text: string): string {
  const div = document.createElement("div");
  div.textContent = text;
  return div.innerHTML;
}

function iconMarkup(href: string, extraClass = ""): string {
  return `<svg class="icon icon--small${extraClass ? ` ${extraClass}` : ""}" aria-hidden="true"><use href="${href}"></use></svg>`;
}

export function createSettingsView(
  root: HTMLElement,
  deps: SettingsViewDeps,
): SettingsView {
  let status: ScreenScraperStatus | null = null;
  let connectionResult: ConnectionTestResult | null = null;
  let testingConnection = false;
  let clearingCache = false;
  let pageError: string | null = null;
  let destroyed = false;

  // Keep keyboard focus on the same control across full re-renders
  // (mirrors the focus-preservation approach used by the library view).
  let lastFocusKey: string | null = null;
  function handleFocusIn(event: FocusEvent) {
    const target = event.target as HTMLElement | null;
    lastFocusKey = target?.dataset?.focusKey ?? null;
  }
  root.addEventListener("focusin", handleFocusIn);

  /* ------------------------------------------------------------------ */
  /* Status handling                                                     */
  /* ------------------------------------------------------------------ */

  function applyStatus(next: ScreenScraperStatus, patch?: StatusPatch) {
    status = next;
    if (patch?.resetConnection || !next.configured) {
      connectionResult = null;
    }
    if (!destroyed) render();
  }

  async function loadStatus() {
    if (destroyed) return;
    try {
      const next = await deps.getStatus();
      status = next;
      pageError = null;
      if (!next.configured) connectionResult = null;
    } catch (error) {
      pageError = errorMessage(error);
      deps.log("error", "ui", "Failed to load ScreenScraper status", pageError);
    }
    if (!destroyed) render();
  }

  /* ------------------------------------------------------------------ */
  /* Rendering                                                           */
  /* ------------------------------------------------------------------ */

  function render() {
    if (destroyed) return;
    root.innerHTML = "";

    const page = document.createElement("div");
    page.className = "page page--settings";

    const header = document.createElement("header");
    header.className = "page-header";
    header.innerHTML = `
      <p class="eyebrow">SETTINGS</p>
      <h1 class="page-title">Settings</h1>
      <p class="page-meta">Preferences are stored on this computer, not on the SD card.</p>
    `;
    page.appendChild(header);

    if (pageError) {
      page.appendChild(
        buildErrorCallout(
          status ? "Failed to update settings" : "Failed to load settings",
          pageError,
        ),
      );
    }

    page.appendChild(buildScraperSection());
    page.appendChild(buildCacheSection());
    page.appendChild(buildAboutSection());

    root.appendChild(page);

    if (lastFocusKey) {
      const restoreTarget = root.querySelector<HTMLElement>(
        `[data-focus-key="${CSS.escape(lastFocusKey)}"]`,
      );
      if (restoreTarget && !restoreTarget.hasAttribute("disabled")) {
        restoreTarget.focus();
      }
    }
  }

  function buildErrorCallout(title: string, message: string): HTMLElement {
    const callout = document.createElement("div");
    callout.className = "callout callout--danger";
    callout.setAttribute("role", "alert");
    callout.innerHTML = `
      <div class="callout__icon">${iconMarkup("#icon-alert")}</div>
      <div class="callout__content">
        <p class="callout__title">${escapeHtml(title)}</p>
        <p class="callout__message">${escapeHtml(message)}</p>
      </div>
    `;
    return callout;
  }

  function makeSection(id: string, title: string): HTMLElement {
    const section = document.createElement("section");
    section.className = "settings-section";
    section.setAttribute("aria-labelledby", `${id}-title`);
    const heading = document.createElement("h2");
    heading.className = "settings-section__title";
    heading.id = `${id}-title`;
    heading.textContent = title;
    section.appendChild(heading);
    return section;
  }

  function makeRow(labelText: string): {
    row: HTMLElement;
    body: HTMLElement;
  } {
    const row = document.createElement("div");
    row.className = "settings-row";
    const label = document.createElement("div");
    label.className = "settings-row__label";
    label.textContent = labelText;
    const body = document.createElement("div");
    body.className = "settings-row__body";
    row.append(label, body);
    return { row, body };
  }

  function buildStatusChip(): HTMLElement {
    const chip = document.createElement("span");
    if (!status || !status.configured || status.storage === "none") {
      chip.className = "chip chip--neutral";
      chip.innerHTML = `${iconMarkup("#icon-info")}<span>Not configured</span>`;
    } else if (status.storage === "keyring") {
      chip.className = "chip chip--success";
      chip.innerHTML = `${iconMarkup("#icon-check")}<span>Stored in system keyring</span>`;
    } else {
      chip.className = "chip chip--warning";
      chip.innerHTML = `${iconMarkup("#icon-lock")}<span>Session only</span>`;
    }
    return chip;
  }

  function buildScraperSection(): HTMLElement {
    const section = makeSection("settings-screenscraper", "ScreenScraper");

    // Credentials row.
    const credentials = makeRow("Credentials");
    const chipRow = document.createElement("div");
    chipRow.className = "chip-row";
    chipRow.appendChild(buildStatusChip());

    const editButton = document.createElement("button");
    editButton.type = "button";
    editButton.className = "btn btn--secondary";
    editButton.dataset.focusKey = "edit-credentials";
    editButton.textContent = "Edit credentials";
    editButton.addEventListener("click", openCredentialsDialog);
    chipRow.appendChild(editButton);
    credentials.body.appendChild(chipRow);

    if (status?.username) {
      const account = document.createElement("p");
      account.className = "settings-row__hint";
      account.textContent = `Account: ${status.username}`;
      credentials.body.appendChild(account);
    }

    const credentialsHelp = document.createElement("p");
    credentialsHelp.className = "settings-row__help";
    credentialsHelp.textContent =
      "Credentials are stored in the system keyring when available.";
    credentials.body.appendChild(credentialsHelp);
    section.appendChild(credentials.row);

    // Connection row.
    const connection = makeRow("Connection");
    const value = document.createElement("div");
    value.className = "settings-row__value";
    value.setAttribute("aria-live", "polite");

    if (testingConnection) {
      const testing = document.createElement("p");
      testing.className = "settings-row__muted";
      testing.textContent = "Testing connection…";
      value.appendChild(testing);
    } else if (!connectionResult) {
      const notTested = document.createElement("p");
      notTested.className = "settings-row__muted";
      notTested.textContent = "Not tested";
      value.appendChild(notTested);
    } else if (connectionResult.ok) {
      const okRow = document.createElement("div");
      okRow.className = "chip-row";
      const chip = document.createElement("span");
      chip.className = "chip chip--success";
      chip.innerHTML = `${iconMarkup("#icon-check")}<span>Connected</span>`;
      okRow.appendChild(chip);
      const message = document.createElement("span");
      message.className = "settings-row__detail";
      message.textContent = connectionResult.message;
      okRow.appendChild(message);
      value.appendChild(okRow);
    } else {
      const callout = document.createElement("div");
      callout.className = "callout callout--danger settings-callout";
      callout.innerHTML = `
        <div class="callout__icon">${iconMarkup("#icon-alert")}</div>
        <div class="callout__content">
          <p class="callout__title">Connection test failed</p>
          <p class="callout__message">${escapeHtml(connectionResult.message)}</p>
        </div>
      `;
      value.appendChild(callout);
    }
    connection.body.appendChild(value);

    const actions = document.createElement("div");
    actions.className = "settings-row__actions";

    const notConfigured = !status || !status.configured;
    const testButton = document.createElement("button");
    testButton.type = "button";
    testButton.className = "btn btn--secondary";
    testButton.dataset.focusKey = "test-connection";
    testButton.textContent = "Test connection";
    testButton.disabled = notConfigured || testingConnection;
    if (testingConnection) testButton.setAttribute("aria-busy", "true");
    testButton.addEventListener("click", handleTestConnection);
    actions.appendChild(testButton);

    if (notConfigured) {
      const reason = document.createElement("p");
      reason.className = "settings-row__hint";
      reason.id = "settings-test-reason";
      reason.textContent = "Add credentials to test the connection.";
      testButton.setAttribute("aria-describedby", "settings-test-reason");
      actions.appendChild(reason);
    }
    connection.body.appendChild(actions);
    section.appendChild(connection.row);

    return section;
  }

  function buildCacheSection(): HTMLElement {
    const section = makeSection("settings-cache", "Metadata cache");

    const location = makeRow("Location");
    const path = document.createElement("code");
    path.className = "settings-path mono";
    path.textContent = status ? status.cache_dir : "Unavailable";
    location.body.appendChild(path);
    section.appendChild(location.row);

    const usage = makeRow("Size and entries");
    const usageText = document.createElement("p");
    usageText.className = "settings-row__value";
    if (status) {
      usageText.textContent = `${formatBytes(status.cache_size_bytes)} · ${formatCount(
        status.cache_entries,
      )} entries`;
    } else {
      usageText.textContent = "Unavailable";
    }
    usage.body.appendChild(usageText);

    const actions = document.createElement("div");
    actions.className = "settings-row__actions";

    const clearButton = document.createElement("button");
    clearButton.type = "button";
    clearButton.className = "btn btn--secondary";
    clearButton.dataset.focusKey = "clear-cache";
    clearButton.textContent = clearingCache ? "Clearing…" : "Clear cache";
    const cacheEmpty = !status || status.cache_entries === 0;
    clearButton.disabled = cacheEmpty || clearingCache;
    if (clearingCache) clearButton.setAttribute("aria-busy", "true");
    clearButton.addEventListener("click", handleClearCache);
    actions.appendChild(clearButton);

    if (cacheEmpty) {
      const note = document.createElement("p");
      note.className = "settings-row__hint";
      note.id = "settings-cache-empty";
      note.textContent = "Cache is empty.";
      clearButton.setAttribute("aria-describedby", "settings-cache-empty");
      actions.appendChild(note);
    }
    usage.body.appendChild(actions);
    section.appendChild(usage.row);

    return section;
  }

  function buildAboutSection(): HTMLElement {
    const section = makeSection("settings-about", "About");
    const row = makeRow("Application");
    const name = document.createElement("p");
    name.className = "settings-row__value";
    name.textContent = "R36Tools v0.1.0";
    row.body.appendChild(name);
    const sentence = document.createElement("p");
    sentence.className = "settings-row__help";
    sentence.textContent = "Local ROM library, metadata and logs.";
    row.body.appendChild(sentence);
    section.appendChild(row.row);
    return section;
  }

  /* ------------------------------------------------------------------ */
  /* Connection test                                                     */
  /* ------------------------------------------------------------------ */

  async function handleTestConnection() {
    if (testingConnection || !status || !status.configured) return;
    testingConnection = true;
    render();
    deps.log("debug", "ui", "Testing ScreenScraper connection");
    try {
      const result = await deps.testConnection();
      connectionResult = result;
      deps.onStatus(
        result.ok ? "ScreenScraper connected" : "ScreenScraper connection failed",
      );
    } catch (error) {
      connectionResult = { ok: false, message: errorMessage(error) };
      deps.onStatus("ScreenScraper connection failed");
    } finally {
      testingConnection = false;
      if (!destroyed) render();
    }
  }

  /* ------------------------------------------------------------------ */
  /* Cache                                                               */
  /* ------------------------------------------------------------------ */

  async function handleClearCache() {
    if (clearingCache || !status || status.cache_entries === 0) return;
    const entries = status.cache_entries;
    const freed = status.cache_size_bytes;
    const confirmed = await confirmDialog({
      title: "Clear metadata cache?",
      message: `This deletes ${formatCount(entries)} cached entries and frees about ${formatBytes(
        freed,
      )}. It does not affect your library or saved metadata.`,
      confirmLabel: "Clear cache",
      tone: "danger",
    });
    if (!confirmed || destroyed) return;
    deps.log(
      "info",
      "ui",
      "Clearing ScreenScraper metadata cache",
      `entries=${entries}`,
    );
    clearingCache = true;
    render();
    try {
      const next = await deps.clearCache();
      applyStatus(next);
      deps.onStatus("Metadata cache cleared");
    } catch (error) {
      pageError = errorMessage(error);
      deps.log("error", "ui", "Failed to clear ScreenScraper cache", pageError);
      deps.onStatus("Cache clear failed");
    } finally {
      clearingCache = false;
      if (!destroyed) render();
    }
  }

  /* ------------------------------------------------------------------ */
  /* Credentials dialog                                                  */
  /* ------------------------------------------------------------------ */

  const DIALOG_FIELD_IDS = {
    username: "settings-scr-username",
    password: "settings-scr-password",
    developerId: "settings-scr-developer-id",
    developerPassword: "settings-scr-developer-password",
  } as const;

  type DialogFieldKey = keyof typeof DIALOG_FIELD_IDS;

  function openCredentialsDialog() {
    const modal = createModal({
      title: "ScreenScraper credentials",
      className: "modal--form",
    });

    modal.body.innerHTML = `
      <div class="callout callout--danger settings-dialog-alert" data-cred-summary role="alert" hidden>
        <div class="callout__icon">${iconMarkup("#icon-alert")}</div>
        <div class="callout__content">
          <p class="callout__title">Check the form</p>
          <ul class="callout__list" data-cred-summary-list></ul>
        </div>
      </div>
      <div class="callout callout--danger settings-dialog-alert" data-cred-alert role="alert" hidden>
        <div class="callout__icon">${iconMarkup("#icon-alert")}</div>
        <div class="callout__content">
          <p class="callout__title">Could not save credentials</p>
          <p class="callout__message" data-cred-alert-message></p>
        </div>
      </div>
      <form class="settings-form" id="settings-cred-form" data-cred-form novalidate>
        <div class="form-field">
          <label class="form-field__label" for="${DIALOG_FIELD_IDS.username}">Username</label>
          <input
            class="text-input"
            id="${DIALOG_FIELD_IDS.username}"
            data-cred-username
            type="text"
            autocomplete="username"
            spellcheck="false"
            aria-describedby="settings-scr-username-error"
          />
          <p class="form-field__error" id="settings-scr-username-error" data-cred-username-error hidden></p>
        </div>
        <div class="form-field">
          <label class="form-field__label" for="${DIALOG_FIELD_IDS.password}">Password</label>
          <input
            class="text-input"
            id="${DIALOG_FIELD_IDS.password}"
            data-cred-password
            type="password"
            autocomplete="off"
            aria-describedby="settings-scr-password-help settings-scr-password-error"
          />
          <p class="form-field__error" id="settings-scr-password-error" data-cred-password-error hidden></p>
          <p class="form-field__help" id="settings-scr-password-help">Never shown or prefilled.</p>
        </div>
        <details class="settings-details" data-cred-details>
          <summary>Developer credentials (optional)</summary>
          <p class="settings-details__note">
            Required by the ScreenScraper API. Leave both empty to use
            R36TOOLS_SCREENSCRAPER_DEVID and R36TOOLS_SCREENSCRAPER_DEVPASSWORD.
          </p>
          <div class="form-field">
            <label class="form-field__label" for="${DIALOG_FIELD_IDS.developerId}">Developer ID</label>
            <input
              class="text-input"
              id="${DIALOG_FIELD_IDS.developerId}"
              data-cred-developer-id
              type="text"
              autocomplete="off"
              spellcheck="false"
              aria-describedby="settings-scr-developer-id-error"
            />
            <p class="form-field__error" id="settings-scr-developer-id-error" data-cred-developer-id-error hidden></p>
          </div>
          <div class="form-field">
            <label class="form-field__label" for="${DIALOG_FIELD_IDS.developerPassword}">Developer password</label>
            <input
              class="text-input"
              id="${DIALOG_FIELD_IDS.developerPassword}"
              data-cred-developer-password
              type="password"
              autocomplete="off"
              aria-describedby="settings-scr-developer-password-error"
            />
            <p class="form-field__error" id="settings-scr-developer-password-error" data-cred-developer-password-error hidden></p>
          </div>
        </details>
        <div class="settings-dialog-footer" data-cred-clear-wrap${status?.configured ? "" : " hidden"}>
          <button class="btn btn--danger-text" type="button" data-cred-clear>Clear saved credentials</button>
        </div>
      </form>
    `;

    // Username may be prefilled from the (non-secret) status; passwords never.
    const usernameInput = modal.body.querySelector<HTMLInputElement>(
      "[data-cred-username]",
    )!;
    const passwordInput = modal.body.querySelector<HTMLInputElement>(
      "[data-cred-password]",
    )!;
    const developerIdInput = modal.body.querySelector<HTMLInputElement>(
      "[data-cred-developer-id]",
    )!;
    const developerPasswordInput = modal.body.querySelector<HTMLInputElement>(
      "[data-cred-developer-password]",
    )!;
    usernameInput.value = status?.username ?? "";
    usernameInput.setAttribute("data-autofocus", "");

    const form = modal.body.querySelector<HTMLFormElement>("[data-cred-form]")!;
    const details = modal.body.querySelector<HTMLDetailsElement>(
      "[data-cred-details]",
    )!;
    const summaryBox = modal.body.querySelector<HTMLElement>(
      "[data-cred-summary]",
    )!;
    const summaryList = modal.body.querySelector<HTMLUListElement>(
      "[data-cred-summary-list]",
    )!;
    const alertBox = modal.body.querySelector<HTMLElement>("[data-cred-alert]")!;
    const alertMessage = modal.body.querySelector<HTMLElement>(
      "[data-cred-alert-message]",
    )!;
    const clearButton = modal.body.querySelector<HTMLButtonElement>(
      "[data-cred-clear]",
    )!;

    const cancelButton = document.createElement("button");
    cancelButton.type = "button";
    cancelButton.className = "btn btn--secondary";
    cancelButton.textContent = "Cancel";
    cancelButton.addEventListener("click", () => modal.close());

    const saveButton = document.createElement("button");
    // type=submit associated with the form (the footer sits outside the form
    // element) so pressing Enter in a text field runs the same submit path.
    saveButton.type = "submit";
    saveButton.className = "btn btn--primary";
    saveButton.textContent = "Save";
    saveButton.setAttribute("form", "settings-cred-form");

    modal.footer.append(cancelButton, saveButton);

    let saving = false;

    interface FieldIssue {
      key: DialogFieldKey;
      message: string;
    }

    function fieldElements(key: DialogFieldKey) {
      const input = {
        username: usernameInput,
        password: passwordInput,
        developerId: developerIdInput,
        developerPassword: developerPasswordInput,
      }[key];
      const errorEl = modal.body.querySelector<HTMLElement>(
        `[data-cred-${key.replace(/[A-Z]/g, (c) => `-${c.toLowerCase()}`)}-error]`,
      )!;
      return { input, errorEl };
    }

    function clearFieldErrors() {
      for (const key of Object.keys(DIALOG_FIELD_IDS) as DialogFieldKey[]) {
        const { input, errorEl } = fieldElements(key);
        input.removeAttribute("aria-invalid");
        errorEl.hidden = true;
        errorEl.textContent = "";
      }
      summaryBox.hidden = true;
      summaryList.replaceChildren();
    }

    function showFieldErrors(issues: FieldIssue[]) {
      summaryList.replaceChildren();
      for (const issue of issues) {
        const { input, errorEl } = fieldElements(issue.key);
        input.setAttribute("aria-invalid", "true");
        errorEl.textContent = issue.message;
        errorEl.hidden = false;
        const item = document.createElement("li");
        item.textContent = issue.message;
        summaryList.appendChild(item);
        if (
          issue.key === "developerId" ||
          issue.key === "developerPassword"
        ) {
          details.open = true;
        }
      }
      summaryBox.hidden = false;
      const first = issues[0];
      if (first) fieldElements(first.key).input.focus();
    }

    function setSavingState(busy: boolean) {
      saving = busy;
      saveButton.disabled = busy;
      cancelButton.disabled = busy;
      saveButton.textContent = busy ? "Saving…" : "Save";
      if (busy) {
        saveButton.setAttribute("aria-busy", "true");
      } else {
        saveButton.removeAttribute("aria-busy");
      }
    }

    async function handleSave() {
      if (saving) return;
      alertBox.hidden = true;
      const username = usernameInput.value.trim();
      const password = passwordInput.value;
      const developerId = developerIdInput.value.trim();
      const developerPassword = developerPasswordInput.value;

      clearFieldErrors();
      const issues: FieldIssue[] = [];
      if (!username) {
        issues.push({
          key: "username",
          message: "Enter your ScreenScraper username.",
        });
      }
      if (!password) {
        issues.push({
          key: "password",
          message: "Enter your ScreenScraper password.",
        });
      }
      if (developerId && !developerPassword.trim()) {
        issues.push({
          key: "developerPassword",
          message: "Add the developer password, or leave both developer fields empty.",
        });
      }
      if (!developerId && developerPassword.trim()) {
        issues.push({
          key: "developerId",
          message: "Add the developer ID, or leave both developer fields empty.",
        });
      }
      if (issues.length > 0) {
        // Field names only — never the entered values.
        deps.log(
          "warn",
          "ui",
          "Credential form validation failed",
          `fields=${issues.map((issue) => issue.key).join(",")}`,
        );
        showFieldErrors(issues);
        return;
      }

      setSavingState(true);
      try {
        const next = await deps.saveCredentials({
          username,
          password,
          developer_id: developerId || null,
          developer_password: developerPassword || null,
        });
        deps.log(
          "info",
          "ui",
          "ScreenScraper credentials saved",
          `storage=${next.storage}`,
        );
        deps.onStatus("Credentials saved");
        applyStatus(next, { resetConnection: true });
        modal.close();
      } catch (error) {
        // Backend errors never contain the password value.
        const message = errorMessage(error);
        deps.log(
          "error",
          "ui",
          "Failed to save ScreenScraper credentials",
          message,
        );
        setSavingState(false);
        if (modal.root.isConnected) {
          alertMessage.textContent = message;
          alertBox.hidden = false;
        } else {
          pageError = message;
          render();
        }
      }
    }

    form.addEventListener("submit", (event) => {
      event.preventDefault();
      void handleSave();
    });

    clearButton.addEventListener("click", () => {
      void handleClearCredentials({
        close: () => modal.close(),
        showError: (message: string) => {
          if (!modal.root.isConnected) return;
          alertMessage.textContent = message;
          alertBox.hidden = false;
        },
      });
    });

    // Move focus into the form (createModal's deferred pass picks up
    // data-autofocus on the username input).
    usernameInput.focus();
  }

  async function handleClearCredentials(credentialModal: {
    close(): void;
    showError(message: string): void;
  }) {
    const confirmed = await confirmDialog({
      title: "Clear saved credentials?",
      message:
        "R36Tools removes the stored ScreenScraper credentials, including anything kept in the system keyring. The metadata cache is not affected.",
      confirmLabel: "Clear credentials",
      tone: "danger",
    });
    if (!confirmed || destroyed) return;
    try {
      const next = await deps.clearCredentials();
      deps.log("info", "ui", "ScreenScraper credentials cleared");
      deps.onStatus("Credentials cleared");
      credentialModal.close();
      applyStatus(next, { resetConnection: true });
    } catch (error) {
      const message = errorMessage(error);
      deps.log("error", "ui", "Failed to clear ScreenScraper credentials", message);
      deps.onStatus("Failed to clear credentials");
      credentialModal.showError(message);
    }
  }

  /* ------------------------------------------------------------------ */
  /* Public API                                                          */
  /* ------------------------------------------------------------------ */

  return {
    async init() {
      await loadStatus();
    },
    async refresh() {
      await loadStatus();
    },
    show() {
      root.hidden = false;
    },
    destroy() {
      destroyed = true;
      root.removeEventListener("focusin", handleFocusIn);
      root.innerHTML = "";
    },
  };
}
