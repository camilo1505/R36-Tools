// Metadata review dialog — shows a pending LaunchBox plan per ROM and
// applies only the entries the user selects. Built on the accessible modal
// helper (focus trap, Esc/backdrop close, focus restore). Download URLs and
// archive contents are never logged from this module.

import { errorMessage } from "./api";
import { createModal } from "./modal";
import type {
  FieldPreview,
  LogLevel,
  MatchConfidence,
  MediaPreview,
  MetadataApplyResult,
  MetadataPlan,
  MetadataPlanEntry,
} from "./types";

export interface MetadataDialogDeps {
  applyPlan(
    planId: string,
    selectedRomIds: string[],
  ): Promise<MetadataApplyResult>;
  log(
    level: LogLevel,
    category: string,
    message: string,
    details?: string,
  ): void;
  onApplied(result: MetadataApplyResult): void;
}

const METADATA_FIELD_LABELS: Record<string, string> = {
  name: "Name",
  desc: "Description",
  developer: "Developer",
  publisher: "Publisher",
  genre: "Genre",
  players: "Players",
  releasedate: "Released",
  rating: "Rating",
  image: "Image",
  thumbnail: "Thumbnail",
  marquee: "Marquee",
  video: "Video",
  fanart: "Fanart",
  titleshot: "Titleshot",
  screenshot: "Screenshot",
};

/** Friendly label for a gamelist metadata field key. */
export function metadataFieldLabel(field: string): string {
  return METADATA_FIELD_LABELS[field] ?? field;
}

// Labels mirror MatchConfidence::confidence_label() in the Rust core.
const CONFIDENCE_LABELS: Record<MatchConfidence, string> = {
  high: "High confidence",
  medium: "Medium confidence",
  low: "Low confidence",
  unmatched: "No match",
};

const CONFIDENCE_CHIP_TONES: Record<MatchConfidence, string> = {
  high: "chip--success",
  medium: "chip--warning",
  low: "chip--warning",
  unmatched: "chip--neutral",
};

const CONFIDENCE_CHIP_ICONS: Record<MatchConfidence, string> = {
  high: "#icon-check",
  medium: "#icon-alert",
  low: "#icon-alert",
  unmatched: "#icon-info",
};

function iconMarkup(href: string): string {
  return `<svg class="icon icon--small" aria-hidden="true"><use href="${href}"></use></svg>`;
}

function isSelectable(entry: MetadataPlanEntry): boolean {
  return entry.error === null && entry.confidence !== "unmatched";
}

/* ------------------------------------------------------------------ */
/* Dialog                                                              */
/* ------------------------------------------------------------------ */

export function openMetadataReviewDialog(
  plan: MetadataPlan,
  deps: MetadataDialogDeps,
): void {
  const modal = createModal({
    title:
      plan.entries.length > 1
        ? `Review metadata (${plan.entries.length} ROMs)`
        : "Review metadata",
    subtitle: `${plan.system_name} · ${plan.root}`,
    className: "modal--wide",
  });

  // Apply-failure alert. Sits at the top of the body and stays visible on
  // error; all checkboxes and inputs are preserved.
  const alertBox = document.createElement("div");
  alertBox.className = "callout callout--danger metadata-review__alert";
  alertBox.setAttribute("role", "alert");
  alertBox.hidden = true;
  alertBox.innerHTML = `
    <div class="callout__icon">${iconMarkup("#icon-alert")}</div>
    <div class="callout__content">
      <p class="callout__title">Could not apply metadata</p>
      <p class="callout__message" data-apply-alert-message></p>
    </div>
  `;
  const alertMessage = alertBox.querySelector<HTMLElement>(
    "[data-apply-alert-message]",
  )!;

  const entryControls: Array<{
    entry: MetadataPlanEntry;
    checkbox: HTMLInputElement;
  }> = [];

  const list = document.createElement("div");
  list.className = "metadata-review";

  let busy = false;

  function updateSelectionState(): void {
    if (busy) return;
    const selected = selectedRomIds();
    applyButton.disabled = selected.length === 0;
    selectedCount.textContent =
      selected.length === 1 ? "1 ROM selected" : `${selected.length} ROMs selected`;
  }

  for (const entry of plan.entries) {
    const card = buildEntryCard(entry, updateSelectionState);
    entryControls.push({ entry, checkbox: card.checkbox });
    list.appendChild(card.element);
  }

  modal.body.append(
    alertBox,
    buildSummaryStrip(plan),
    ...(plan.warnings.length > 0 ? [buildPlanWarnings(plan.warnings)] : []),
    list,
  );

  const selectedCount = document.createElement("span");
  selectedCount.className = "metadata-review__selected";
  selectedCount.setAttribute("aria-live", "polite");

  const cancelButton = document.createElement("button");
  cancelButton.type = "button";
  cancelButton.className = "btn btn--secondary";
  cancelButton.textContent = "Cancel";
  // A review dialog is non-destructive until Apply; focus stays on Cancel so
  // an accidental Enter never triggers a write.
  cancelButton.setAttribute("data-autofocus", "");
  cancelButton.addEventListener("click", () => {
    if (busy) return;
    modal.close();
  });

  const applyButton = document.createElement("button");
  applyButton.type = "button";
  applyButton.className = "btn btn--primary";
  applyButton.textContent = "Apply metadata";
  applyButton.addEventListener("click", () => void handleApply());

  modal.footer.append(selectedCount, cancelButton, applyButton);

  function selectedRomIds(): string[] {
    return entryControls
      .filter(({ entry, checkbox }) => isSelectable(entry) && checkbox.checked)
      .map(({ entry }) => entry.rom_id);
  }

  function setControlsDisabled(disabled: boolean): void {
    for (const { entry, checkbox } of entryControls) {
      checkbox.disabled = disabled || !isSelectable(entry);
    }
    cancelButton.disabled = disabled;
    applyButton.disabled = disabled;
  }

  async function handleApply(): Promise<void> {
    if (busy) return;
    const selectedIds = selectedRomIds();
    if (selectedIds.length === 0) return;

    busy = true;
    alertBox.hidden = true;
    setControlsDisabled(true);
    applyButton.textContent = "Applying…";
    applyButton.setAttribute("aria-busy", "true");
    // Busy state blocks Esc, backdrop and close-button dismissal; the modal
    // only goes away programmatically after success.
    modal.setCloseBlocked(true);
    deps.log(
      "info",
      "ui",
      "Applying metadata plan",
      `plan_id=${plan.id} roms=${selectedIds.length}`,
    );

    try {
      const result = await deps.applyPlan(plan.id, selectedIds);
      deps.log(
        "info",
        "ui",
        "Metadata applied",
        `roms=${result.applied_rom_ids.length} fields_added=${result.fields_added}` +
          ` fields_preserved=${result.fields_preserved}` +
          ` media_downloaded=${result.media_downloaded.length}` +
          ` media_skipped=${result.media_skipped.length}` +
          ` warnings=${result.warnings.length}`,
      );
      busy = false;
      modal.setCloseBlocked(false);
      modal.close();
      deps.onApplied(result);
    } catch (error) {
      const message = errorMessage(error);
      deps.log("error", "ui", "Metadata apply failed", message);
      busy = false;
      modal.setCloseBlocked(false);
      applyButton.textContent = "Apply metadata";
      applyButton.removeAttribute("aria-busy");
      setControlsDisabled(false);
      updateSelectionState();
      alertMessage.textContent = message;
      alertBox.hidden = false;
    }
  }

  updateSelectionState();
}

/* ------------------------------------------------------------------ */
/* Summary and warnings                                                */
/* ------------------------------------------------------------------ */

function buildSummaryStrip(plan: MetadataPlan): HTMLElement {
  const strip = document.createElement("div");
  strip.className = "metadata-summary";
  const s = plan.summary;
  const items: Array<[string, string]> = [
    [`${s.matched} matches`, "chip--success"],
    [`${s.doubtful} doubtful`, s.doubtful > 0 ? "chip--warning" : "chip--neutral"],
    [`${s.fields_to_add} fields to add`, "chip--neutral"],
    [`${s.media_to_download} media to download`, "chip--neutral"],
    [`${s.fields_preserved} existing fields kept`, "chip--neutral"],
  ];
  if (s.unmatched > 0) {
    items.push([`${s.unmatched} without a match`, "chip--neutral"]);
  }
  if (s.errors > 0) {
    items.push([`${s.errors} errors`, "chip--danger"]);
  }
  for (const [label, tone] of items) {
    const chip = document.createElement("span");
    chip.className = `chip ${tone}`;
    chip.textContent = label;
    strip.appendChild(chip);
  }
  const gamelist = document.createElement("p");
  gamelist.className = "metadata-summary__target";
  gamelist.textContent =
    plan.gamelist_exists
      ? `Updating ${plan.gamelist_path}`
      : `Creating ${plan.gamelist_path}`;
  strip.appendChild(gamelist);
  return strip;
}

function buildPlanWarnings(warnings: string[]): HTMLElement {
  const callout = document.createElement("div");
  callout.className = "callout callout--warning";
  callout.innerHTML = `
    <div class="callout__icon">${iconMarkup("#icon-alert")}</div>
    <div class="callout__content">
      <p class="callout__title">Plan warnings</p>
      <ul class="callout__list" data-plan-warning-list></ul>
    </div>
  `;
  const list = callout.querySelector<HTMLUListElement>(
    "[data-plan-warning-list]",
  )!;
  for (const warning of warnings) {
    const li = document.createElement("li");
    li.textContent = warning;
    list.appendChild(li);
  }
  return callout;
}

/* ------------------------------------------------------------------ */
/* Entry cards                                                         */
/* ------------------------------------------------------------------ */

function buildEntryCard(
  entry: MetadataPlanEntry,
  onToggle: () => void,
): { element: HTMLElement; checkbox: HTMLInputElement } {
  const card = document.createElement("article");
  card.className = "metadata-entry";
  if (entry.doubtful) card.classList.add("metadata-entry--doubtful");
  if (entry.error) card.classList.add("metadata-entry--error");

  // Header row: checkbox label + confidence chip.
  const head = document.createElement("div");
  head.className = "metadata-entry__head";

  const label = document.createElement("label");
  label.className = "metadata-entry__check";

  const checkbox = document.createElement("input");
  checkbox.type = "checkbox";
  checkbox.checked = entry.selected_by_default;
  checkbox.disabled = !isSelectable(entry);
  checkbox.addEventListener("change", onToggle);
  if (!isSelectable(entry)) {
    label.classList.add("metadata-entry__check--disabled");
  }

  const checkText = document.createElement("span");
  checkText.textContent = `Apply metadata for ${entry.title}`;
  label.append(checkbox, checkText);
  head.appendChild(label);

  const chip = document.createElement("span");
  chip.className = `chip ${CONFIDENCE_CHIP_TONES[entry.confidence]}`;
  chip.innerHTML = `${iconMarkup(CONFIDENCE_CHIP_ICONS[entry.confidence])}<span></span>`;
  chip.lastElementChild!.textContent = CONFIDENCE_LABELS[entry.confidence];
  const chipRow = document.createElement("div");
  chipRow.className = "chip-row";
  chipRow.appendChild(chip);
  head.appendChild(chipRow);
  card.appendChild(head);

  // Doubtful entries are unchecked by default; warn visibly.
  if (entry.doubtful) {
    const note = document.createElement("p");
    note.className = "metadata-entry__note";
    note.innerHTML = iconMarkup("#icon-alert");
    const noteText = document.createElement("span");
    noteText.textContent = "Doubtful match — review before applying.";
    note.appendChild(noteText);
    card.appendChild(note);
  }

  // Candidate identity.
  const candidate = document.createElement("p");
  candidate.className = "metadata-entry__candidate";
  if (entry.candidate_title) {
    const titleSpan = document.createElement("span");
    titleSpan.textContent = `Match: ${entry.candidate_title}`;
    candidate.appendChild(titleSpan);
    if (entry.candidate_id) {
      const idCode = document.createElement("code");
      idCode.className = "mono";
      idCode.textContent = entry.candidate_id;
      candidate.appendChild(idCode);
    }
  } else {
    candidate.classList.add("metadata-entry__candidate--none");
    const noneSpan = document.createElement("span");
    noneSpan.textContent = "No match found";
    candidate.appendChild(noneSpan);
  }
  card.appendChild(candidate);

  // Per-entry error callout (query failure, unsupported system, incomplete).
  if (entry.error) {
    const error = document.createElement("p");
    error.className = "metadata-entry__error";
    error.textContent = entry.error;
    card.appendChild(error);
  }

  // Warnings list.
  if (entry.warnings.length > 0) {
    const warnings = document.createElement("ul");
    warnings.className = "metadata-entry__warnings";
    for (const warning of entry.warnings) {
      const li = document.createElement("li");
      li.textContent = warning;
      warnings.appendChild(li);
    }
    card.appendChild(warnings);
  }

  // Field diffs and media list — only when a candidate exists.
  if (entry.candidate_id && (entry.fields.length > 0 || entry.media.length > 0)) {
    const diffList = document.createElement("ul");
    diffList.className = "metadata-diff";
    for (const preview of entry.fields) {
      diffList.appendChild(buildFieldRow(preview));
    }
    for (const preview of entry.media) {
      diffList.appendChild(buildMediaRow(preview));
    }
    card.appendChild(diffList);
  }

  return { element: card, checkbox };
}

function buildFieldRow(preview: FieldPreview): HTMLElement {
  const li = document.createElement("li");
  li.className = "metadata-diff__row";

  const field = document.createElement("span");
  field.className = "metadata-diff__field";
  field.textContent = metadataFieldLabel(preview.field);
  li.appendChild(field);

  const value = document.createElement("span");
  value.className = "metadata-diff__value mono";
  if (preview.action === "keep_existing") {
    value.classList.add("metadata-diff__value--kept");
    value.textContent = `Keep existing: ${preview.current ?? ""}`;
  } else if (preview.action === "add") {
    value.textContent = `Add: ${preview.proposed ?? ""}`;
  } else {
    value.classList.add("metadata-diff__value--kept");
    value.textContent = `Skip: ${preview.current ?? preview.proposed ?? ""}`;
  }
  li.appendChild(value);
  return li;
}

function buildMediaRow(preview: MediaPreview): HTMLElement {
  const li = document.createElement("li");
  li.className = "metadata-diff__row";

  const field = document.createElement("span");
  field.className = "metadata-diff__field";
  field.textContent = metadataFieldLabel(preview.field);
  li.appendChild(field);

  const value = document.createElement("span");
  value.className = "metadata-diff__value";
  const pathSpan = document.createElement("span");
  pathSpan.className = "mono";
  if (preview.action === "skip_existing") {
    pathSpan.classList.add("metadata-diff__value--kept");
    pathSpan.textContent = `Skip existing media: ${preview.target_relative_path}`;
  } else {
    pathSpan.textContent = `Download: ./${preview.target_relative_path}`;
  }
  value.appendChild(pathSpan);
  const source = document.createElement("span");
  source.className = "metadata-diff__source";
  source.textContent = `Source: ${preview.source_type}`;
  value.appendChild(source);
  li.appendChild(value);
  return li;
}
