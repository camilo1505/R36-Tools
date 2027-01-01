// Confirmation dialog for moving library ROMs (single or bulk) to Trash.

import { errorMessage } from "./api";
import { formatBytes, formatSystemTag } from "./format";
import { createModal } from "./modal";
import type { QueueJob, TrashPlan } from "./types";

export interface TrashDialogDeps {
  startTrashOperation(planId: string): Promise<QueueJob>;
}

function el<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  className?: string,
  text?: string,
): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text !== undefined) node.textContent = text;
  return node;
}

/**
 * Opens the Move to Trash confirmation dialog. Resolves with the queued job on
 * success, or `null` if the user cancelled. Errors keep the dialog open and
 * show an inline alert so the user can retry or cancel.
 */
export function openTrashPlanDialog(
  plan: TrashPlan,
  deps: TrashDialogDeps,
): Promise<QueueJob | null> {
  return new Promise((resolve) => {
    let settled = false;
    const finish = (job: QueueJob | null) => {
      if (settled) return;
      settled = true;
      resolve(job);
    };
    const count = plan.summary.total_items;
    const modal = createModal({
      title: `Move ${count} item${count === 1 ? "" : "s"} to Trash?`,
      subtitle: `${plan.root} · ${formatBytes(plan.summary.total_bytes)}`,
      className: "modal--wide trash-dialog",
      onClose: () => finish(null),
    });

    const errorBox = el("div", "callout callout--danger trash-dialog__error");
    errorBox.hidden = true;
    errorBox.innerHTML = `
      <div class="callout__icon"><svg class="icon" aria-hidden="true"><use href="#icon-alert"></use></svg></div>
      <div class="callout__content">
        <p class="callout__title">Could not start moving to Trash</p>
        <p class="callout__message"></p>
      </div>
    `;
    modal.body.appendChild(errorBox);

    const facts = el("p", "history-dialog__facts",
      `${plan.summary.ready_items} ready · ${plan.summary.total_files} files (${plan.summary.media_files} media) · ${formatBytes(plan.summary.total_bytes)}`);
    modal.body.appendChild(facts);

    const list = el("div", "history-dialog__changes");
    for (const item of plan.items) {
      const row = el("div", `history-dialog__change${item.blocked ? " history-dialog__change--blocked" : ""}`);
      const mediaCount = item.files.filter((file) => file.kind === "media").length;
      const romCount = item.files.filter((file) => file.kind === "rom").length;
      row.appendChild(el("p", "history-dialog__change-head",
        `${item.title} · ${formatSystemTag(item.system_id)} · ${formatBytes(item.size_bytes)} · ${romCount} ROM file${romCount === 1 ? "" : "s"}${mediaCount > 0 ? ` + ${mediaCount} media` : ""}`));
      if (item.blocked) {
        row.appendChild(el("p", "history-dialog__blocked", item.error ?? "This item will be skipped."));
      }
      const paths = el("ul", "history-dialog__paths mono");
      for (const file of item.files) paths.appendChild(el("li", undefined, `${file.path} (${file.kind})`));
      row.appendChild(paths);
      for (const warning of item.warnings) {
        row.appendChild(el("p", "history-dialog__blocked", warning));
      }
      list.appendChild(row);
    }
    modal.body.appendChild(list);

    const note = el("p", "history-dialog__note",
      "Items move to .r36tools/trash inside this library and can be restored from History → Trash. The gamelist entry and referenced media move with each ROM; media also used by another ROM stays in place with a warning.");
    modal.body.appendChild(note);

    const blockedCount = plan.summary.blocked_items;
    if (blockedCount > 0) {
      modal.body.appendChild(el("p", "history-dialog__blocked",
        `${blockedCount} item${blockedCount === 1 ? "" : "s"} cannot be moved and will be skipped.`));
    }

    const cancel = el("button", "btn btn--secondary", "Cancel");
    cancel.type = "button";
    cancel.setAttribute("data-autofocus", "");
    cancel.addEventListener("click", () => modal.close());
    const confirm = el("button", "btn btn--primary", "Move to Trash");
    confirm.type = "button";
    confirm.disabled = plan.summary.ready_items === 0;
    confirm.addEventListener("click", () => {
      errorBox.hidden = true;
      confirm.disabled = true;
      cancel.disabled = true;
      modal.setCloseBlocked(true);
      void (async () => {
        try {
          const job = await deps.startTrashOperation(plan.id);
          finish(job);
          modal.close();
        } catch (error) {
          modal.setCloseBlocked(false);
          confirm.disabled = plan.summary.ready_items === 0;
          cancel.disabled = false;
          const message = errorMessage(error);
          errorBox.querySelector(".callout__message")!.textContent = message;
          errorBox.hidden = false;
        }
      })();
    });
    modal.footer.append(cancel, confirm);
  });
}
