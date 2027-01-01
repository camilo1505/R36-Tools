// Add ROMs review dialog — previews a read-only AddPlan (including proposed
// LaunchBox metadata), lets the user pick a target system for every addable
// item, resolve conflicts explicitly (skip by default, rename or replace) and
// confirm only the selected items into the serialized operation queue. Built
// on the accessible modal helper (focus trap, Esc/backdrop close while not
// busy, focus restore).

import { errorMessage } from "./api";
import { formatBytes, formatCount, formatSystemTag } from "./format";
import { createModal } from "./modal";
import type {
  AddItemAction,
  AddItemDecision,
  AddMetadataPreview,
  AddPlan,
  AddPlanItem,
  QueueJob,
} from "./types";

export interface AddRomDialogDeps {
  replan(overrides: Record<string, string>): Promise<AddPlan>;
  start(planId: string, decisions: AddItemDecision[]): Promise<QueueJob>;
  log(
    level: "debug" | "info" | "warn" | "error",
    category: string,
    message: string,
    details?: string,
  ): void;
  onStarted(job: QueueJob): void;
}

const SVG_NS = "http://www.w3.org/2000/svg";

type IconName = "alert" | "info";

function createIcon(name: IconName): SVGSVGElement {
  const svg = document.createElementNS(SVG_NS, "svg");
  svg.setAttribute("class", "icon icon--small");
  svg.setAttribute("aria-hidden", "true");
  const use = document.createElementNS(SVG_NS, "use");
  use.setAttribute("href", `#icon-${name}`);
  svg.appendChild(use);
  return svg;
}

function isBlocked(item: AddPlanItem): boolean {
  return item.blocked || item.error !== null;
}

function needsDecision(item: AddPlanItem): boolean {
  return isBlocked(item) || item.conflict !== null;
}

/**
 * Every addable item (ready, conflict, ambiguous or unknown) exposes the
 * system selector so the user can always change the target console manually.
 * Only blocked items that cannot be fixed by choosing a system (unsupported
 * type, missing source, missing reference) skip it.
 */
function needsSystemChoice(item: AddPlanItem): boolean {
  const kind = item.conflict?.kind;
  if (
    kind === "unsupported" ||
    kind === "source_missing" ||
    kind === "missing_reference"
  ) {
    return false;
  }
  return true;
}

function targetPathFor(item: AddPlanItem): string {
  return (
    item.primary_destination_path ??
    item.destination_paths[0] ??
    item.primary_source_path
  );
}

function renamedPrimaryFor(item: AddPlanItem): string {
  return item.renamed_destination_paths[0] ?? targetPathFor(item);
}

interface SystemChoice {
  value: string;
  label: string;
}

function systemOptionsFor(item: AddPlanItem, plan: AddPlan): SystemChoice[] {
  const seen = new Set<string>();
  const result: SystemChoice[] = [];
  const push = (value: string | null | undefined, label?: string): void => {
    if (!value || seen.has(value)) return;
    seen.add(value);
    result.push({ value, label: label && label !== value ? `${label} (${value})` : value });
  };
  const available = plan.available_systems ?? [];
  if (available.length > 0) {
    for (const option of available) {
      push(option.system_id, option.name);
    }
  } else {
    for (const system of plan.library_systems ?? []) push(system);
  }
  // Preserve the item's current and suggested systems even if a backend/mock
  // plan predates the available_systems catalog.
  push(item.system_id);
  push(item.suggested_system_id);
  return result;
}

function makeOption(value: string, label: string): HTMLOptionElement {
  const option = document.createElement("option");
  option.value = value;
  option.textContent = label;
  return option;
}

interface SummaryRefs {
  items: HTMLElement;
  files: HTMLElement;
  space: HTMLElement;
  conflicts: HTMLElement;
  free: HTMLElement;
  required: HTMLElement;
  spaceWarning: HTMLElement;
}

export function openAddRomReviewDialog(
  plan: AddPlan,
  deps: AddRomDialogDeps,
): void {
  let currentPlan = plan;
  let systemOverrides = new Map<string, string>();
  // Conflict resolutions keyed by item id ("skip" | "rename" | "replace").
  // Never defaults to replace/rename: conflicts default to skip.
  const resolutions = new Map<string, AddItemAction>();
  // Ready-item checkbox states keyed by item id.
  const included = new Map<string, boolean>();

  let starting = false;
  let replanning = false;
  let closed = false;
  let idCounter = 0;
  let summaryRefs: SummaryRefs | null = null;

  const isBusy = (): boolean => starting || replanning;

  const modal = createModal({
    className: "modal--wide",
    title: `Add ${plan.items.length} ROM${plan.items.length === 1 ? "" : "s"}`,
    subtitle: `${plan.items.length} items · ${plan.root}`,
    onClose: () => {
      closed = true;
    },
  });

  // Persistent inline alert (start failure / system replan failure). Lives
  // outside `planContent` so body re-renders never wipe it.
  const alertBox = document.createElement("div");
  alertBox.className = "callout callout--danger add-review__alert";
  alertBox.setAttribute("role", "alert");
  alertBox.hidden = true;

  const alertIcon = document.createElement("div");
  alertIcon.className = "callout__icon";
  alertIcon.appendChild(createIcon("alert"));

  const alertContent = document.createElement("div");
  alertContent.className = "callout__content";
  const alertTitle = document.createElement("p");
  alertTitle.className = "callout__title";
  const alertMessage = document.createElement("p");
  alertMessage.className = "callout__message";
  alertContent.append(alertTitle, alertMessage);
  alertBox.append(alertIcon, alertContent);

  const planContent = document.createElement("div");
  planContent.className = "add-review";
  modal.body.append(alertBox, planContent);

  const footerStatus = document.createElement("span");
  footerStatus.className = "add-review__selected";
  footerStatus.setAttribute("aria-live", "polite");

  const cancelButton = document.createElement("button");
  cancelButton.type = "button";
  cancelButton.className = "btn btn--secondary";
  cancelButton.textContent = "Cancel";
  cancelButton.setAttribute("data-autofocus", "");
  cancelButton.addEventListener("click", () => {
    if (isBusy()) return;
    modal.close();
  });

  const applyButton = document.createElement("button");
  applyButton.type = "button";
  applyButton.className = "btn btn--primary";
  applyButton.textContent = "Add ROMs";
  applyButton.addEventListener("click", () => {
    void handleStart();
  });

  modal.footer.append(footerStatus, cancelButton, applyButton);

  function showAlert(title: string, message: string): void {
    alertTitle.textContent = title;
    alertMessage.textContent = message;
    alertBox.hidden = false;
  }

  function getResolution(item: AddPlanItem): AddItemAction {
    return resolutions.get(item.id) ?? "skip";
  }

  function getIncluded(item: AddPlanItem): boolean {
    return included.get(item.id) ?? item.selected_by_default !== false;
  }

  function syncMapsForPlan(targetPlan: AddPlan): void {
    const validIds = new Set(targetPlan.items.map((item) => item.id));
    for (const key of Array.from(resolutions.keys())) {
      if (!validIds.has(key)) resolutions.delete(key);
    }
    for (const key of Array.from(included.keys())) {
      if (!validIds.has(key)) included.delete(key);
    }
    for (const item of targetPlan.items) {
      if (isBlocked(item)) continue;
      if (item.conflict !== null) {
        // Preserve prior explicit conflict choices; otherwise default to skip.
        if (!resolutions.has(item.id)) resolutions.set(item.id, "skip");
      } else if (!included.has(item.id)) {
        included.set(item.id, item.selected_by_default !== false);
      }
    }
  }

  function computeSelectionState(): {
    decisions: AddItemDecision[];
    selectedCount: number;
    selectedFiles: number;
    selectedBytes: number;
  } {
    const decisions: AddItemDecision[] = [];
    let selectedCount = 0;
    let selectedFiles = 0;
    let selectedBytes = 0;

    for (const item of currentPlan.items) {
      if (isBlocked(item)) continue;
      let action: AddItemAction | null = null;
      if (item.conflict !== null) {
        const resolution = getResolution(item);
        if (resolution === "rename" || resolution === "replace") {
          action = resolution;
        }
      } else if (getIncluded(item)) {
        action = "add";
      }
      if (action !== null) {
        decisions.push({ item_id: item.id, action });
        selectedCount += 1;
        selectedFiles += item.source_files.length;
        selectedBytes += item.size_bytes;
      }
    }

    return { decisions, selectedCount, selectedFiles, selectedBytes };
  }

  function updateModalHeadings(): void {
    const count = currentPlan.items.length;
    modal.setTitle(`Add ${count} ROM${count === 1 ? "" : "s"}`);
    const subtitle = modal.dialog.querySelector<HTMLElement>(".modal__subtitle");
    if (subtitle) {
      subtitle.textContent = `${currentPlan.items.length} items · ${currentPlan.root}`;
    }
  }

  function syncDisabledState(): void {
    const busy = isBusy();
    for (const control of planContent.querySelectorAll<
      HTMLInputElement | HTMLSelectElement
    >("input, select")) {
      control.disabled = busy;
    }
    cancelButton.disabled = busy;
    modal.setCloseBlocked(busy);
  }

  function updateSummaryAndActions(): void {
    const { decisions, selectedCount, selectedFiles, selectedBytes } =
      computeSelectionState();
    const freeBytes = currentPlan.summary.free_bytes;
    const insufficientSpace = selectedBytes > freeBytes;

    if (summaryRefs) {
      const conflictCount = currentPlan.items.filter(
        (item) => !isBlocked(item) && item.conflict !== null,
      ).length;
      summaryRefs.items.textContent = formatCount(selectedCount);
      summaryRefs.files.textContent = formatCount(selectedFiles);
      summaryRefs.space.textContent = formatBytes(selectedBytes);
      summaryRefs.conflicts.textContent = formatCount(conflictCount);
      summaryRefs.free.textContent = `Free: ${formatBytes(freeBytes)}`;
      summaryRefs.required.textContent = `Required: ${formatBytes(selectedBytes)}`;
      summaryRefs.spaceWarning.hidden = !insufficientSpace;
    }

    applyButton.textContent = starting ? "Starting…" : "Add ROMs";
    applyButton.disabled =
      isBusy() || decisions.length === 0 || insufficientSpace;

    if (starting) {
      footerStatus.textContent = "Starting…";
    } else if (replanning) {
      footerStatus.textContent = "Updating systems…";
    } else {
      footerStatus.textContent = `${formatCount(selectedCount)} ${
        selectedCount === 1 ? "ROM" : "ROMs"
      } selected`;
    }
  }

  function buildFact(
    labelText: string,
  ): { box: HTMLElement; value: HTMLElement } {
    const box = document.createElement("div");
    box.className = "add-review__fact";
    const value = document.createElement("span");
    value.className = "add-review__fact-value";
    const label = document.createElement("span");
    label.className = "add-review__fact-label";
    label.textContent = labelText;
    box.append(value, label);
    return { box, value };
  }

  function buildSpaceWarning(): HTMLElement {
    const callout = document.createElement("div");
    callout.className = "callout callout--danger add-review__space-warning";
    callout.setAttribute("role", "alert");
    callout.hidden = true;

    const icon = document.createElement("div");
    icon.className = "callout__icon";
    icon.appendChild(createIcon("alert"));

    const content = document.createElement("div");
    content.className = "callout__content";
    const message = document.createElement("p");
    message.className = "callout__message";
    message.textContent = "Not enough free space in the library.";
    content.appendChild(message);

    callout.append(icon, content);
    return callout;
  }

  function buildPlanWarnings(warnings: string[]): HTMLElement {
    const callout = document.createElement("div");
    callout.className = "callout callout--warning add-review__warnings";

    const icon = document.createElement("div");
    icon.className = "callout__icon";
    icon.appendChild(createIcon("info"));

    const content = document.createElement("div");
    content.className = "callout__content";
    const title = document.createElement("p");
    title.className = "callout__title";
    title.textContent = "Plan warnings";
    const list = document.createElement("ul");
    list.className = "callout__list";
    for (const warning of warnings) {
      const li = document.createElement("li");
      li.textContent = warning;
      list.appendChild(li);
    }
    content.append(title, list);
    callout.append(icon, content);
    return callout;
  }

  function buildSummarySection(): {
    element: HTMLElement;
    refs: SummaryRefs;
  } {
    const wrap = document.createElement("div");
    wrap.className = "add-review__overview";

    const strip = document.createElement("div");
    strip.className = "add-review__summary";

    const itemsFact = buildFact("Items");
    const filesFact = buildFact("Files");
    const spaceFact = buildFact("Space required");
    const conflictsFact = buildFact("Conflicts");

    strip.append(
      itemsFact.box,
      filesFact.box,
      spaceFact.box,
      conflictsFact.box,
    );

    const spaceLine = document.createElement("div");
    spaceLine.className = "add-review__space";
    const free = document.createElement("span");
    free.className = "add-review__space-free";
    const required = document.createElement("span");
    required.className = "add-review__space-required";
    spaceLine.append(free, required);

    const spaceWarning = buildSpaceWarning();
    wrap.append(strip, spaceLine, spaceWarning);

    return {
      element: wrap,
      refs: {
        items: itemsFact.value,
        files: filesFact.value,
        space: spaceFact.value,
        conflicts: conflictsFact.value,
        free,
        required,
        spaceWarning,
      },
    };
  }

  function buildItemMeta(item: AddPlanItem): HTMLElement {
    const meta = document.createElement("span");
    meta.className = "add-review__item-meta chip-row";

    const systemChip = document.createElement("span");
    systemChip.className = `chip ${
      item.system_id ? "chip--neutral" : "chip--warning"
    }`;
    systemChip.textContent = item.system_id
      ? formatSystemTag(item.system_id)
      : "Unknown system";

    const size = document.createElement("span");
    size.className = "add-review__size";
    size.textContent = formatBytes(item.size_bytes);

    meta.append(systemChip, size);

    const extraCount = item.source_files.length - 1;
    if (extraCount > 0) {
      const extra = document.createElement("span");
      extra.className = "add-review__extra-files";
      extra.textContent = `+${extraCount} files`;
      meta.appendChild(extra);
    }
    return meta;
  }

  function buildSystemField(item: AddPlanItem): HTMLElement {
    const field = document.createElement("div");
    field.className = "add-review__field add-review__system-field";

    const selectId = `add-roms-system-${++idCounter}`;
    const label = document.createElement("label");
    label.className = "add-review__label";
    label.htmlFor = selectId;
    label.textContent = "Target system";

    const wrap = document.createElement("div");
    wrap.className = "select-wrap";
    const select = document.createElement("select");
    select.className = "select";
    select.id = selectId;
    select.setAttribute("aria-label", "Target system");
    select.dataset.itemId = item.id;
    select.dataset.systemSelect = "";
    select.disabled = isBusy();

    const currentSystem = item.system_id ?? "";
    if (currentSystem === "") {
      const placeholder = makeOption("", "Choose a system…");
      placeholder.disabled = true;
      placeholder.selected = true;
      select.appendChild(placeholder);
    }
    for (const system of systemOptionsFor(item, currentPlan)) {
      const option = makeOption(system.value, system.label);
      option.selected = system.value === currentSystem;
      select.appendChild(option);
    }
    select.value = currentSystem;

    if (item.classification_reason) {
      select.title = item.classification_reason;
    }

    select.addEventListener("change", () => {
      void handleSystemChange(item.id, select.value);
    });

    wrap.appendChild(select);
    field.append(label, wrap);
    return field;
  }

  function buildMetadataPreview(
    item: AddPlanItem,
    metadata: AddMetadataPreview,
  ): HTMLElement {
    const container = document.createElement("div");
    container.className = "add-review__metadata";
    container.setAttribute("aria-label", `Metadata preview for ${item.title}`);

    const fields = metadata.fields ?? [];
    const media = metadata.media ?? [];
    const addedFields = fields.filter((field) => field.action === "add");
    const addedMedia = media.filter((entry) => entry.action === "add");

    const summaryLine = document.createElement("p");
    summaryLine.className = "add-review__metadata-summary";
    let summaryText =
      `Metadata: ${metadata.game_name} · ${addedFields.length} fields · ` +
      `${addedMedia.length} media`;
    if (metadata.doubtful) {
      summaryText += " · Doubtful match — review";
    }
    summaryLine.textContent = summaryText;
    container.appendChild(summaryLine);

    const details = document.createElement("details");
    details.className = "add-review__metadata-details";
    const toggle = document.createElement("summary");
    toggle.className = "add-review__metadata-toggle";
    toggle.textContent = "Preview metadata changes";
    details.appendChild(toggle);

    const body = document.createElement("div");
    body.className = "add-review__metadata-body";

    if (addedFields.length === 0 && addedMedia.length === 0) {
      const none = document.createElement("p");
      none.className = "add-review__metadata-empty";
      none.textContent = "No metadata changes proposed.";
      body.appendChild(none);
    }

    if (addedFields.length > 0) {
      const fieldsTitle = document.createElement("p");
      fieldsTitle.className = "add-review__metadata-heading";
      fieldsTitle.textContent = "Fields";
      const list = document.createElement("ul");
      list.className = "add-review__metadata-list";
      for (const field of addedFields) {
        const li = document.createElement("li");
        li.className = "add-review__metadata-item";
        li.textContent = `${field.field}: ${field.proposed ?? "(empty)"}`;
        list.appendChild(li);
      }
      body.append(fieldsTitle, list);
    }

    if (addedMedia.length > 0) {
      const mediaTitle = document.createElement("p");
      mediaTitle.className = "add-review__metadata-heading";
      mediaTitle.textContent = "Media downloads";
      const list = document.createElement("ul");
      list.className = "add-review__metadata-list";
      for (const entry of addedMedia) {
        const li = document.createElement("li");
        li.className = "add-review__metadata-item mono";
        const target = entry.target_relative_path.startsWith("./")
          ? entry.target_relative_path
          : `./${entry.target_relative_path}`;
        li.textContent = `${entry.field}: ${target}`;
        list.appendChild(li);
      }
      body.append(mediaTitle, list);
    }

    const metadataWarnings = metadata.warnings ?? [];
    if (metadataWarnings.length > 0) {
      const warningsTitle = document.createElement("p");
      warningsTitle.className = "add-review__metadata-heading";
      warningsTitle.textContent = "Warnings";
      const warnings = document.createElement("ul");
      warnings.className = "add-review__metadata-warnings";
      for (const warning of metadataWarnings) {
        const li = document.createElement("li");
        li.textContent = warning;
        warnings.appendChild(li);
      }
      body.append(warningsTitle, warnings);
    }

    details.appendChild(body);
    container.appendChild(details);
    return container;
  }

  function buildResolutionField(item: AddPlanItem): HTMLElement {
    const field = document.createElement("div");
    field.className = "add-review__field add-review__resolution-field";

    const selectId = `add-roms-resolution-${++idCounter}`;
    const label = document.createElement("label");
    label.className = "add-review__label";
    label.htmlFor = selectId;
    label.textContent = "Resolution";

    const wrap = document.createElement("div");
    wrap.className = "select-wrap";
    const select = document.createElement("select");
    select.className = "select";
    select.id = selectId;
    select.setAttribute("aria-label", `Resolution for ${item.title}`);
    select.dataset.itemId = item.id;
    select.dataset.resolutionSelect = "";
    select.disabled = isBusy();

    select.appendChild(makeOption("skip", "Skip"));
    select.appendChild(
      makeOption("rename", `Rename → ${renamedPrimaryFor(item)}`),
    );
    select.appendChild(makeOption("replace", "Replace"));

    const initialResolution = getResolution(item);
    select.value =
      initialResolution === "rename" || initialResolution === "replace"
        ? initialResolution
        : "skip";
    select.addEventListener("change", () => {
      const value = select.value;
      if (value === "skip" || value === "rename" || value === "replace") {
        resolutions.set(item.id, value);
      }
      syncRowResolutionDetails();
      updateSummaryAndActions();
    });
    wrap.appendChild(select);

    // Details toggled in place (never rebuild the row on select change so
    // keyboard focus stays on the select).
    const details = document.createElement("div");
    details.className = "add-review__resolution-details";

    const renamePreview = document.createElement("div");
    renamePreview.className = "add-review__rename-preview";
    const lines = item.destination_paths.length > 0
      ? item.destination_paths
      : [targetPathFor(item)];
    lines.forEach((current, index) => {
      const proposed =
        item.renamed_destination_paths[index] ??
        (index === 0 ? renamedPrimaryFor(item) : current);
      const line = document.createElement("p");
      line.className = "add-review__rename-line mono";
      line.textContent = `${current} → ${proposed}`;
      renamePreview.appendChild(line);
    });

    const overwriteTag = document.createElement("span");
    overwriteTag.className = "chip chip--danger add-review__conflict-tag";
    overwriteTag.textContent = "Overwrites existing file";

    details.append(renamePreview, overwriteTag);
    field.append(label, wrap, details);

    function syncRowResolutionDetails(): void {
      const resolution = getResolution(item);
      renamePreview.hidden = resolution !== "rename";
      overwriteTag.hidden = resolution !== "replace";
    }
    syncRowResolutionDetails();

    return field;
  }

  function buildItemRow(item: AddPlanItem): HTMLElement {
    const blocked = isBlocked(item);
    const row = document.createElement("article");
    row.className = "add-review__row";
    row.dataset.itemId = item.id;
    if (blocked) {
      row.classList.add("add-review__row--blocked");
    } else if (item.conflict !== null) {
      row.classList.add("add-review__row--conflict");
    } else {
      row.classList.add("add-review__row--ready");
    }

    const head = document.createElement("div");
    head.className = "add-review__row-head";

    const targetPath = blocked
      ? null
      : item.primary_destination_path ?? item.destination_paths[0] ?? null;

    if (!blocked && item.conflict === null) {
      // Ready item: checkbox with label containing title, system tag, size,
      // target path and multi-file count. Keep all non-interactive text inside
      // the label (system select, when present, sits outside the label).
      const label = document.createElement("label");
      label.className = "add-review__check";
      const checkbox = document.createElement("input");
      checkbox.type = "checkbox";
      checkbox.checked = getIncluded(item);
      checkbox.disabled = isBusy();
      checkbox.addEventListener("change", () => {
        included.set(item.id, checkbox.checked);
        updateSummaryAndActions();
      });

      const labelContent = document.createElement("span");
      labelContent.className = "add-review__check-content";
      const title = document.createElement("span");
      title.className = "add-review__title";
      title.textContent = item.title;
      labelContent.append(title, buildItemMeta(item));
      if (targetPath) {
        const dest = document.createElement("span");
        dest.className = "add-review__target mono";
        dest.textContent = targetPath;
        labelContent.appendChild(dest);
      }

      label.append(checkbox, labelContent);
      head.appendChild(label);
    } else {
      const info = document.createElement("div");
      info.className = "add-review__check-content";
      const title = document.createElement("span");
      title.className = "add-review__title";
      title.textContent = item.title;
      info.append(title, buildItemMeta(item));
      if (targetPath) {
        const dest = document.createElement("span");
        dest.className = "add-review__target mono";
        dest.textContent = targetPath;
        info.appendChild(dest);
      }
      head.appendChild(info);
    }

    const sourceLine = document.createElement("p");
    sourceLine.className = "add-review__source mono";
    sourceLine.textContent = item.primary_source_path;
    row.append(head, sourceLine);

    if (blocked) {
      const errorRow = document.createElement("div");
      errorRow.className = "add-review__error-row";
      const iconWrap = document.createElement("span");
      iconWrap.className = "add-review__error-icon";
      iconWrap.appendChild(createIcon("alert"));
      const errorText = document.createElement("p");
      errorText.className = "add-review__error";
      errorText.textContent = item.error ?? "This item cannot be added.";
      errorRow.append(iconWrap, errorText);
      row.appendChild(errorRow);

      if (item.classification_reason) {
        const reason = document.createElement("p");
        reason.className = "add-review__classification";
        reason.textContent = item.classification_reason;
        row.appendChild(reason);
      }
    } else if (item.conflict !== null) {
      const message = document.createElement("p");
      message.className = "add-review__conflict-message";
      message.textContent = item.conflict.message;
      row.appendChild(message);

      if (item.conflict.duplicate_of) {
        const duplicate = document.createElement("p");
        duplicate.className = "add-review__duplicate";
        duplicate.textContent = `Duplicate of ${item.conflict.duplicate_of}`;
        row.appendChild(duplicate);
      }

      row.appendChild(buildResolutionField(item));
    }

    if (needsSystemChoice(item)) {
      row.appendChild(buildSystemField(item));
    }

    if (item.metadata) {
      row.appendChild(buildMetadataPreview(item, item.metadata));
    }

    if (item.warnings.length > 0) {
      const warnings = document.createElement("ul");
      warnings.className = "add-review__item-warnings";
      for (const warning of item.warnings) {
        const li = document.createElement("li");
        li.textContent = warning;
        warnings.appendChild(li);
      }
      row.appendChild(warnings);
    }

    return row;
  }

  function buildSection(
    titleText: string,
    items: AddPlanItem[],
  ): HTMLElement {
    const section = document.createElement("section");
    section.className = "add-review__section";
    const headingId = `add-roms-section-${++idCounter}`;
    section.setAttribute("aria-labelledby", headingId);

    const heading = document.createElement("h3");
    heading.className = "add-review__section-title";
    heading.id = headingId;
    heading.textContent = titleText;

    const list = document.createElement("div");
    list.className = "add-review__rows";
    for (const item of items) {
      list.appendChild(buildItemRow(item));
    }

    section.append(heading, list);
    return section;
  }

  function renderPlanContent(): void {
    const summary = buildSummarySection();
    summaryRefs = summary.refs;

    const decisionItems = currentPlan.items.filter(needsDecision);
    const readyItems = currentPlan.items.filter((item) => !needsDecision(item));

    const children: HTMLElement[] = [summary.element];
    if (currentPlan.warnings.length > 0) {
      children.push(buildPlanWarnings(currentPlan.warnings));
    }
    if (decisionItems.length > 0) {
      children.push(buildSection("Needs a decision", decisionItems));
    }
    if (readyItems.length > 0) {
      children.push(buildSection("Ready to add", readyItems));
    }
    if (currentPlan.items.length === 0) {
      const empty = document.createElement("p");
      empty.className = "add-review__empty";
      empty.textContent = "No ROMs to add.";
      children.push(empty);
    }

    planContent.replaceChildren(...children);
    syncDisabledState();
    updateSummaryAndActions();
  }

  function findSystemSelect(itemId: string): HTMLSelectElement | null {
    for (const select of planContent.querySelectorAll<HTMLSelectElement>(
      "select[data-system-select]",
    )) {
      if (select.dataset.itemId === itemId) return select;
    }
    return null;
  }

  async function handleSystemChange(
    itemId: string,
    nextSystem: string,
  ): Promise<void> {
    if (isBusy() || closed || !nextSystem) return;
    const item = currentPlan.items.find((entry) => entry.id === itemId);
    if (!item) return;
    if (item.system_id === nextSystem && systemOverrides.has(itemId)) {
      // Re-selected the override already applied to the current plan.
      return;
    }

    const previousPlan = currentPlan;
    const nextOverrides = new Map(systemOverrides);
    nextOverrides.set(itemId, nextSystem);

    replanning = true;
    alertBox.hidden = true;
    planContent.setAttribute("aria-busy", "true");
    applyButton.setAttribute("aria-busy", "true");
    syncDisabledState();
    updateSummaryAndActions();
    deps.log(
      "debug",
      "ui",
      "Updating target system in Add ROMs review",
      `item=${item.title} system=${nextSystem} overrides=${nextOverrides.size}`,
    );

    try {
      const nextPlan = await deps.replan(Object.fromEntries(nextOverrides));
      if (closed) return;
      currentPlan = nextPlan;
      systemOverrides = nextOverrides;
      syncMapsForPlan(currentPlan);
      updateModalHeadings();
      renderPlanContent();
      deps.log(
        "debug",
        "ui",
        "Add ROMs review updated for target system",
        `plan_id=${nextPlan.id} items=${nextPlan.items.length}`,
      );
    } catch (error) {
      if (closed) return;
      const message = errorMessage(error);
      deps.log(
        "warn",
        "ui",
        "Could not update target system in Add ROMs review",
        message,
      );
      // Revert to the previous plan (also resets the select's displayed value).
      currentPlan = previousPlan;
      syncMapsForPlan(currentPlan);
      updateModalHeadings();
      renderPlanContent();
      showAlert("Could not update systems", message);
    } finally {
      if (!closed) {
        replanning = false;
        planContent.removeAttribute("aria-busy");
        applyButton.removeAttribute("aria-busy");
        syncDisabledState();
        updateSummaryAndActions();

        const target = findSystemSelect(itemId);
        if (target) {
          target.focus();
        } else if (!modal.dialog.contains(document.activeElement)) {
          cancelButton.focus();
        }
      }
    }
  }

  async function handleStart(): Promise<void> {
    if (isBusy() || closed) return;
    const { decisions, selectedBytes } = computeSelectionState();
    if (
      decisions.length === 0 ||
      selectedBytes > currentPlan.summary.free_bytes
    ) {
      return;
    }

    const planId = currentPlan.id;
    starting = true;
    alertBox.hidden = true;
    applyButton.setAttribute("aria-busy", "true");
    syncDisabledState();
    updateSummaryAndActions();
    deps.log(
      "info",
      "ui",
      "Confirming Add ROMs operation",
      `plan_id=${planId} items=${decisions.length} bytes=${selectedBytes}`,
    );

    let job: QueueJob;
    try {
      job = await deps.start(planId, decisions);
    } catch (error) {
      if (closed) return;
      const message = errorMessage(error);
      deps.log("error", "ui", "Add ROMs start failed", message);
      starting = false;
      applyButton.removeAttribute("aria-busy");
      syncDisabledState();
      updateSummaryAndActions();
      showAlert("Could not start adding ROMs", message);
      return;
    }

    if (closed) return;
    deps.log(
      "info",
      "ui",
      "Add ROMs operation queued",
      `plan_id=${planId} operation_id=${job.id} items=${decisions.length} bytes=${selectedBytes}`,
    );
    starting = false;
    applyButton.removeAttribute("aria-busy");
    modal.setCloseBlocked(false);
    modal.close();
    deps.onStarted(job);
  }

  updateModalHeadings();
  syncMapsForPlan(currentPlan);
  renderPlanContent();
}
