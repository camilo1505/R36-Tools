// Accessible modal helper — backdrop, focus trap, Esc/backdrop close,
// focus restore. Modals mount directly under <body> so they never sit
// inside page landmarks.

export interface ModalOptions {
  title: string;
  subtitle?: string;
  className?: string;
  onClose?: () => void;
  closeOnBackdrop?: boolean;
  closeOnEscape?: boolean;
}

export interface Modal {
  /** Backdrop element, appended to document.body. */
  root: HTMLElement;
  /** The dialog container (role="dialog"). */
  dialog: HTMLElement;
  /** Content area to append form/body nodes to. */
  body: HTMLElement;
  /** Footer area for action buttons. */
  footer: HTMLElement;
  close(): void;
  setTitle(text: string): void;
  /**
   * While `blocked` is true, user-initiated close paths (Esc, backdrop, the
   * header close button) are ignored. `close()` itself always works so code
   * can finish a busy operation and then dismiss the dialog programmatically.
   */
  setCloseBlocked(blocked: boolean): void;
}

const FOCUSABLE_SELECTOR = [
  "a[href]",
  "button:not([disabled])",
  "input:not([disabled])",
  "select:not([disabled])",
  "textarea:not([disabled])",
  '[tabindex]:not([tabindex="-1"])',
].join(", ");

/** Stack of currently open modal roots; only the top one reacts to keys. */
const openModals: HTMLElement[] = [];

let modalCounter = 0;

function isFocusable(el: HTMLElement): boolean {
  if (el.hasAttribute("disabled")) return false;
  if (el.closest("[inert]")) return false;
  // Collapsed <details> content (except the summary toggle itself) and
  // hidden subtrees are not focusable.
  if (el.tagName !== "SUMMARY") {
    const details = el.closest("details:not([open])");
    if (details && details.contains(el)) return false;
  }
  return !!(el.offsetWidth || el.offsetHeight || el.getClientRects().length);
}

function focusableWithin(container: HTMLElement): HTMLElement[] {
  return Array.from(
    container.querySelectorAll<HTMLElement>(FOCUSABLE_SELECTOR),
  ).filter(isFocusable);
}

export function createModal(options: ModalOptions): Modal {
  modalCounter += 1;
  const titleId = `modal-title-${modalCounter}`;
  const subtitleId = `modal-subtitle-${modalCounter}`;
  const closeOnBackdrop = options.closeOnBackdrop ?? true;
  const closeOnEscape = options.closeOnEscape ?? true;
  const previouslyFocused = document.activeElement as HTMLElement | null;

  const root = document.createElement("div");
  root.className = "modal-backdrop";

  const dialog = document.createElement("div");
  dialog.className = ["modal", options.className].filter(Boolean).join(" ");
  dialog.setAttribute("role", "dialog");
  dialog.setAttribute("aria-modal", "true");
  dialog.setAttribute("aria-labelledby", titleId);
  dialog.setAttribute("tabindex", "-1");

  const header = document.createElement("header");
  header.className = "modal__header";

  const titles = document.createElement("div");
  titles.className = "modal__titles";
  const title = document.createElement("h2");
  title.className = "modal__title";
  title.id = titleId;
  title.textContent = options.title;
  titles.appendChild(title);
  if (options.subtitle) {
    const subtitle = document.createElement("p");
    subtitle.className = "modal__subtitle";
    subtitle.id = subtitleId;
    subtitle.textContent = options.subtitle;
    titles.appendChild(subtitle);
    dialog.setAttribute("aria-describedby", subtitleId);
  }
  header.appendChild(titles);

  const closeButton = document.createElement("button");
  closeButton.type = "button";
  closeButton.className = "icon-btn modal__close";
  closeButton.setAttribute("aria-label", "Close dialog");
  closeButton.innerHTML = `
    <svg class="icon" aria-hidden="true"><use href="#icon-close"></use></svg>
  `;
  header.appendChild(closeButton);

  const body = document.createElement("div");
  body.className = "modal__body";

  const footer = document.createElement("footer");
  footer.className = "modal__footer";

  dialog.append(header, body, footer);
  root.appendChild(dialog);

  let closed = false;
  let closeBlocked = false;
  openModals.push(root);

  function handleKeydown(event: KeyboardEvent) {
    if (closed) return;
    // Only the top-most modal responds.
    if (openModals[openModals.length - 1] !== root) return;
    if (event.key === "Escape" && closeOnEscape) {
      if (closeBlocked) {
        event.preventDefault();
        event.stopPropagation();
        return;
      }
      event.preventDefault();
      event.stopPropagation();
      close();
      return;
    }
    if (event.key !== "Tab") return;
    const focusables = focusableWithin(dialog);
    if (focusables.length === 0) {
      event.preventDefault();
      dialog.focus();
      return;
    }
    const first = focusables[0];
    const last = focusables[focusables.length - 1];
    const active = document.activeElement as HTMLElement | null;
    if (!active || !dialog.contains(active)) {
      event.preventDefault();
      first.focus();
    } else if (event.shiftKey && active === first) {
      event.preventDefault();
      last.focus();
    } else if (!event.shiftKey && active === last) {
      event.preventDefault();
      first.focus();
    }
  }

  function handleBackdropPointerDown(event: MouseEvent) {
    if (closed) return;
    if (openModals[openModals.length - 1] !== root) return;
    if (closeBlocked) return;
    if (closeOnBackdrop && event.target === root) {
      close();
    }
  }

  function close() {
    if (closed) return;
    closed = true;
    document.removeEventListener("keydown", handleKeydown, true);
    root.removeEventListener("mousedown", handleBackdropPointerDown);
    const index = openModals.indexOf(root);
    if (index >= 0) openModals.splice(index, 1);
    root.remove();
    if (
      previouslyFocused &&
      previouslyFocused.isConnected &&
      typeof previouslyFocused.focus === "function"
    ) {
      previouslyFocused.focus();
    }
    if (options.onClose) options.onClose();
  }

  closeButton.addEventListener("click", () => {
    if (closeBlocked) return;
    close();
  });
  document.addEventListener("keydown", handleKeydown, true);
  root.addEventListener("mousedown", handleBackdropPointerDown);
  document.body.appendChild(root);

  // Defer the initial focus by a microtask so callers can append content
  // (and mark a [data-autofocus] target) synchronously after creation.
  void Promise.resolve().then(() => {
    if (closed) return;
    const target =
      dialog.querySelector<HTMLElement>("[data-autofocus]") ??
      focusableWithin(body)[0] ??
      focusableWithin(dialog)[0] ??
      dialog;
    target.focus();
  });

  return {
    root,
    dialog,
    body,
    footer,
    close,
    setTitle(text: string) {
      title.textContent = text;
    },
    setCloseBlocked(blocked: boolean) {
      closeBlocked = blocked;
      closeButton.disabled = blocked;
    },
  };
}

export interface ConfirmDialogOptions {
  title: string;
  message: string;
  detail?: string;
  confirmLabel: string;
  cancelLabel?: string;
  tone?: "primary" | "danger";
}

/**
 * Compact confirmation dialog. Resolves `true` when the user clicks the
 * confirm button, `false` when cancelled or dismissed. Dangerous actions
 * focus `Cancel` by default; safe ones focus the confirm button.
 */
export function confirmDialog(options: ConfirmDialogOptions): Promise<boolean> {
  return new Promise((resolve) => {
    const danger = options.tone === "danger";
    let confirmed = false;

    const modal = createModal({
      title: options.title,
      className: "modal--confirm",
      onClose: () => resolve(confirmed),
    });

    const message = document.createElement("p");
    message.className = "confirm-message";
    message.textContent = options.message;
    modal.body.appendChild(message);

    if (options.detail) {
      const detail = document.createElement("p");
      detail.className = "confirm-detail mono";
      detail.textContent = options.detail;
      modal.body.appendChild(detail);
    }

    const cancelButton = document.createElement("button");
    cancelButton.type = "button";
    cancelButton.className = "btn btn--secondary";
    cancelButton.textContent = options.cancelLabel ?? "Cancel";
    cancelButton.addEventListener("click", () => modal.close());

    const confirmButton = document.createElement("button");
    confirmButton.type = "button";
    confirmButton.className = danger ? "btn btn--danger" : "btn btn--primary";
    confirmButton.textContent = options.confirmLabel;
    confirmButton.addEventListener("click", () => {
      confirmed = true;
      modal.close();
    });

    if (danger) {
      cancelButton.setAttribute("data-autofocus", "");
    } else {
      confirmButton.setAttribute("data-autofocus", "");
    }

    modal.footer.append(cancelButton, confirmButton);
    // Content was added after createModal scheduled its deferred focus step,
    // which queries [data-autofocus] at that point, so the correct button
    // receives focus. Re-assert it here for callers that focus synchronously.
    const autofocus = modal.dialog.querySelector<HTMLElement>("[data-autofocus]");
    if (autofocus) autofocus.focus();
  });
}
