// Settings view — LaunchBox Games Database status, update and removal.

import { errorMessage } from "./api";
import { formatBytes, formatDateTime } from "./format";
import { confirmDialog } from "./modal";
import type { LaunchBoxStatus, LogLevel } from "./types";

export interface SettingsViewDeps {
  getStatus(): Promise<LaunchBoxStatus>;
  updateDatabase(): Promise<LaunchBoxStatus>;
  removeDatabase(): Promise<LaunchBoxStatus>;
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

interface Callout {
  tone: "success" | "danger";
  title: string;
  message: string;
}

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
  let status: LaunchBoxStatus | null = null;
  let updating = false;
  let removing = false;
  let callout: Callout | null = null;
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

  async function loadStatus() {
    if (destroyed) return;
    try {
      const next = await deps.getStatus();
      status = next;
      pageError = null;
    } catch (error) {
      pageError = errorMessage(error);
      deps.log("error", "ui", "Failed to load LaunchBox status", pageError);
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
        buildCallout({
          tone: "danger",
          title: status ? "Failed to update settings" : "Failed to load settings",
          message: pageError,
        }),
      );
    }

    page.appendChild(buildLaunchBoxSection());
    page.appendChild(buildAboutSection());

    root.appendChild(page);

    if (lastFocusKey) {
      const restoreTarget = root.querySelector<HTMLElement>(
        `[data-focus-key="${CSS.escape(lastFocusKey)}"]`,
      );
      const target =
        restoreTarget && !restoreTarget.hasAttribute("disabled")
          ? restoreTarget
          : // The tracked control can disappear or become disabled after an
            // action (e.g. removing the database disables its own button), so
            // fall back to the primary action instead of dropping focus.
            root.querySelector<HTMLElement>('[data-focus-key="update-database"]');
      if (target && !target.hasAttribute("disabled")) {
        target.focus();
      }
    }
  }

  function buildCallout(entry: Callout): HTMLElement {
    const callout = document.createElement("div");
    callout.className =
      entry.tone === "success"
        ? "callout callout--success settings-callout"
        : "callout callout--danger settings-callout";
    // Success announces politely, errors interrupt; both stay visible.
    callout.setAttribute("role", entry.tone === "success" ? "status" : "alert");
    callout.setAttribute("aria-live", entry.tone === "success" ? "polite" : "assertive");
    callout.innerHTML = `
      <div class="callout__icon">${iconMarkup(
        entry.tone === "success" ? "#icon-check" : "#icon-alert",
      )}</div>
      <div class="callout__content">
        <p class="callout__title">${escapeHtml(entry.title)}</p>
        <p class="callout__message">${escapeHtml(entry.message)}</p>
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
    if (status?.downloaded) {
      chip.className = "chip chip--success";
      chip.innerHTML = `${iconMarkup("#icon-check")}<span>Downloaded</span>`;
    } else {
      chip.className = "chip chip--neutral";
      chip.innerHTML = `${iconMarkup("#icon-info")}<span>Not downloaded</span>`;
    }
    return chip;
  }

  function buildLaunchBoxSection(): HTMLElement {
    const section = makeSection("settings-launchbox", "LaunchBox Games Database");

    const description = document.createElement("p");
    description.className = "settings-section__note";
    description.textContent =
      "Metadata and images are downloaded to this computer from the public " +
      "LaunchBox Games Database archive (about 107 MiB). No account, password " +
      "or API key is required.";
    section.appendChild(description);

    if (callout) section.appendChild(buildCallout(callout));

    // Status row.
    const statusRow = makeRow("Status");
    const chipRow = document.createElement("div");
    chipRow.className = "chip-row";
    chipRow.appendChild(buildStatusChip());
    statusRow.body.appendChild(chipRow);
    section.appendChild(statusRow.row);

    // Database file row.
    const pathRow = makeRow("Database file");
    const path = document.createElement("code");
    path.className = "settings-path mono";
    path.textContent = status ? status.database_path : "Unavailable";
    pathRow.body.appendChild(path);

    const usage = document.createElement("p");
    usage.className = "settings-row__value";
    if (status?.downloaded) {
      const updated =
        status.updated_at && status.updated_at.length > 0
          ? formatDateTime(status.updated_at)
          : "unknown";
      usage.textContent = `${formatBytes(status.size_bytes)} · Last updated ${updated}`;
    } else {
      usage.textContent = "Not downloaded yet";
    }
    pathRow.body.appendChild(usage);
    section.appendChild(pathRow.row);

    // Actions row.
    const actionsRow = makeRow("Maintenance");
    const actions = document.createElement("div");
    actions.className = "settings-row__actions";
    const busy = updating || removing;

    const updateButton = document.createElement("button");
    updateButton.type = "button";
    updateButton.className = "btn btn--primary";
    updateButton.dataset.focusKey = "update-database";
    updateButton.textContent = updating ? "Updating database…" : "Update database";
    updateButton.disabled = busy;
    if (updating) updateButton.setAttribute("aria-busy", "true");
    updateButton.addEventListener("click", handleUpdateDatabase);
    actions.appendChild(updateButton);

    const removeButton = document.createElement("button");
    removeButton.type = "button";
    removeButton.className = "btn btn--secondary";
    removeButton.dataset.focusKey = "remove-database";
    removeButton.textContent = removing ? "Removing database…" : "Remove database";
    removeButton.disabled = busy || !status?.downloaded;
    if (removing) removeButton.setAttribute("aria-busy", "true");
    removeButton.addEventListener("click", handleRemoveDatabase);
    actions.appendChild(removeButton);

    if (!status?.downloaded) {
      const reason = document.createElement("p");
      reason.className = "settings-row__hint";
      reason.id = "settings-remove-reason";
      reason.textContent = "Update the database to download it first.";
      removeButton.setAttribute("aria-describedby", "settings-remove-reason");
      actions.appendChild(reason);
    }
    actionsRow.body.appendChild(actions);

    const help = document.createElement("p");
    help.className = "settings-row__help";
    help.textContent =
      "The first download fetches the full public archive, so it can take a " +
      "while on a slow connection.";
    actionsRow.body.appendChild(help);
    section.appendChild(actionsRow.row);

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
  /* Database actions                                                    */
  /* ------------------------------------------------------------------ */

  async function handleUpdateDatabase() {
    if (busyAction()) return;
    updating = true;
    callout = null;
    pageError = null;
    render();
    deps.log("info", "ui", "Updating LaunchBox database");
    deps.onStatus("Updating LaunchBox database…");
    try {
      const next = await deps.updateDatabase();
      status = next;
      callout = {
        tone: "success",
        title: "LaunchBox database updated",
        message: `Archive ready · ${formatBytes(next.size_bytes)}.`,
      };
      deps.log(
        "info",
        "ui",
        "LaunchBox database updated",
        `size_bytes=${next.size_bytes} updated_at=${next.updated_at ?? "unknown"}`,
      );
      deps.onStatus("LaunchBox database updated");
    } catch (error) {
      // Keep the previous status: a failed update leaves the old archive usable.
      const message = errorMessage(error);
      callout = {
        tone: "danger",
        title: "Failed to update LaunchBox database",
        message,
      };
      deps.log("error", "ui", "Failed to update LaunchBox database", message);
      deps.onStatus("LaunchBox database update failed");
    } finally {
      updating = false;
      if (!destroyed) render();
    }
  }

  async function handleRemoveDatabase() {
    if (busyAction() || !status?.downloaded) return;
    const confirmed = await confirmDialog({
      title: "Remove LaunchBox database?",
      message:
        "R36Tools deletes the downloaded LaunchBox archive and its lookup index " +
        "from this computer. Your library files and saved metadata are not changed.",
      confirmLabel: "Remove database",
      tone: "danger",
    });
    if (!confirmed) {
      deps.log("debug", "ui", "LaunchBox database removal cancelled");
      if (!destroyed) render();
      return;
    }
    if (destroyed) return;
    removing = true;
    callout = null;
    pageError = null;
    render();
    deps.log("info", "ui", "Removing LaunchBox database");
    deps.onStatus("Removing LaunchBox database…");
    try {
      const next = await deps.removeDatabase();
      status = next;
      callout = {
        tone: "success",
        title: "LaunchBox database removed",
        message: "Update the database again to download it.",
      };
      deps.log("info", "ui", "LaunchBox database removed");
      deps.onStatus("LaunchBox database removed");
    } catch (error) {
      const message = errorMessage(error);
      callout = {
        tone: "danger",
        title: "Failed to remove LaunchBox database",
        message,
      };
      deps.log("error", "ui", "Failed to remove LaunchBox database", message);
      deps.onStatus("LaunchBox database removal failed");
    } finally {
      removing = false;
      if (!destroyed) render();
    }
  }

  function busyAction(): boolean {
    return updating || removing;
  }

  /* ------------------------------------------------------------------ */
  /* Public API                                                          */
  /* ------------------------------------------------------------------ */

  return {
    async init() {
      deps.log("debug", "ui", "Loading LaunchBox database status");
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
