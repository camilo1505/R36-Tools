// Bottom-right snackbar notifications for transient success/info feedback.

export type ToastTone = "success" | "info" | "error";

export interface ToastAction {
  label: string;
  onClick: () => void;
}

interface ToastOptions {
  tone?: ToastTone;
  details?: string;
  durationMs?: number;
  action?: ToastAction;
}

let toastRegion: HTMLElement | null = null;

function ensureToastRegion(): HTMLElement {
  if (toastRegion && toastRegion.isConnected) return toastRegion;
  const region = document.createElement("div");
  region.className = "toast-region";
  region.setAttribute("aria-live", "polite");
  region.setAttribute("aria-atomic", "false");
  document.body.appendChild(region);
  toastRegion = region;
  return region;
}

export function showToast(message: string, options: ToastOptions = {}): void {
  const region = ensureToastRegion();
  while (region.children.length >= 3) {
    region.firstElementChild?.remove();
  }
  const tone = options.tone ?? "success";
  const toast = document.createElement("div");
  toast.className = `toast toast--${tone}`;
  toast.setAttribute("role", tone === "error" ? "alert" : "status");

  const icon = document.createElement("span");
  icon.className = "toast__icon";
  icon.innerHTML = `<svg class="icon icon--small" aria-hidden="true"><use href="#icon-${tone === "success" ? "check" : tone === "error" ? "alert" : "info"}"></use></svg>`;

  const content = document.createElement("div");
  content.className = "toast__content";
  const text = document.createElement("p");
  text.className = "toast__message";
  text.textContent = message;
  content.appendChild(text);
  if (options.details) {
    const details = document.createElement("p");
    details.className = "toast__details mono";
    details.textContent = options.details;
    content.appendChild(details);
  }

  let removeToast = () => {};
  if (options.action) {
    const actionButton = document.createElement("button");
    actionButton.type = "button";
    actionButton.className = "btn btn--ghost toast__action";
    actionButton.textContent = options.action.label;
    actionButton.addEventListener("click", () => {
      options.action?.onClick();
      removeToast();
    });
    content.appendChild(actionButton);
  }

  const close = document.createElement("button");
  close.type = "button";
  close.className = "icon-btn toast__close";
  close.setAttribute("aria-label", "Dismiss notification");
  close.title = "Dismiss notification";
  close.innerHTML = `<svg class="icon icon--small" aria-hidden="true"><use href="#icon-close"></use></svg>`;
  close.addEventListener("click", () => removeToast());

  toast.append(icon, content, close);
  region.appendChild(toast);

  let timer = 0;
  const duration = options.durationMs ?? 6000;
  removeToast = () => {
    window.clearTimeout(timer);
    toast.remove();
    if (region.children.length === 0) {
      region.remove();
      toastRegion = null;
    }
  };
  const startTimer = () => {
    window.clearTimeout(timer);
    timer = window.setTimeout(removeToast, duration);
  };
  toast.addEventListener("mouseenter", () => window.clearTimeout(timer));
  toast.addEventListener("mouseleave", startTimer);
  toast.addEventListener("focusin", () => window.clearTimeout(timer));
  toast.addEventListener("focusout", startTimer);
  startTimer();
}
