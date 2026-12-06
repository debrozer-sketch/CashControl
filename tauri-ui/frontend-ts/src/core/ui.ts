// UI-инфраструктура: статус-строка и журнал, модалки, тайтлбар, тосты.

import { invoke, canInvoke, invokeCmd, listenEvent } from "../ipc/client";
import { state } from "./state";

const statusMessage = document.getElementById("statusMessage");
const statusProgress = document.getElementById("statusProgress");
const statusProgressFill = document.getElementById("statusProgressFill");
const statusPct = document.getElementById("statusPct");
const statusLog = document.getElementById("statusLog");
const statusLogWrap = document.getElementById("statusLogWrap");
const statusCountBadge = document.getElementById("statusCountBadge");
const statusArrow = document.getElementById("statusArrow");

export function detectStatusLevel(msg: unknown): string {
  const low = String(msg || "").toLowerCase();
  if (low.includes("ошибка") || low.includes("не удалось") || low.includes("error") || low.includes("отклон")) {
    return "is-error";
  }
  if (low.includes("предупрежд") || low.includes("отключ") || low.includes("warn") || low.includes("ожидает")) {
    return "is-warn";
  }
  return "";
}

export function renderStatusLog(): void {
  if (!statusLog || !statusCountBadge) return;
  statusLog.innerHTML = "";
  const frag = document.createDocumentFragment();
  for (const entry of state.logs) {
    const div = document.createElement("div");
    div.className = "status-log-line" + (entry.lvl ? ` ${entry.lvl}` : "");
    div.textContent = entry.line;
    frag.appendChild(div);
  }
  statusLog.appendChild(frag);
  if (state.logs.length > 0) {
    statusCountBadge.textContent = String(state.logs.length);
    statusCountBadge.classList.remove("hidden");
  } else {
    statusCountBadge.classList.add("hidden");
  }
}

export function setStatus(msg: string): void {
  if (canInvoke() && msg) {
    const low = String(msg).toLowerCase();
    const lvl = low.includes("ошиб") || low.includes("error") ? "ERROR"
      : low.includes("предуп") || low.includes("warn") ? "WARNING" : "INFO";
    invokeCmd("app_log_write", { kind: "app", level: lvl, msg: String(msg) }).catch(() => {});
  }
  if (!statusMessage) return;
  const lvl = detectStatusLevel(msg);
  statusMessage.textContent = msg;
  statusMessage.className = "status-text" + (lvl ? ` ${lvl}` : "");
  const ts = new Date().toLocaleTimeString();
  state.logs.unshift({ line: `[${ts}] ${msg}`, lvl });
  if (state.logs.length > 50) state.logs.pop();
  renderStatusLog();
}

export function toggleStatusDrawer(): void {
  if (!statusLogWrap || !statusArrow) return;
  const hidden = statusLogWrap.classList.toggle("hidden");
  statusArrow.textContent = hidden ? "▲" : "▼";
}

export function hasOpenModal(): boolean {
  return Boolean(document.querySelector(".modal-backdrop:not(.hidden)"));
}

export function closeTopModal(): boolean {
  const openModals = Array.from(document.querySelectorAll(".modal-backdrop:not(.hidden)"));
  if (openModals.length > 0) {
    openModals[openModals.length - 1].classList.add("hidden");
    return true;
  }
  return false;
}

export function bindRailActive(btnId: string, modalId: string): void {
  const btn = document.getElementById(btnId);
  const modal = document.getElementById(modalId);
  if (!btn || !modal) return;
  const sync = () => btn.classList.toggle("is-active", !modal.classList.contains("hidden"));
  new MutationObserver(sync).observe(modal, { attributes: true, attributeFilter: ["class"] });
  sync();
}

export function wireStatusInfrastructure(): void {
  listenEvent("logs-progress", (payload) => {
    const p = payload as { stage?: string; active?: boolean; percent?: number } | undefined;
    if (!p || !statusMessage || !statusProgress || !statusProgressFill || !statusPct) return;
    if (p.stage) {
      statusMessage.textContent = p.stage;
    }
    if (p.active) {
      const pct = Math.max(0, Math.min(100, Number(p.percent) || 0));
      statusProgress.classList.remove("hidden");
      statusPct.classList.remove("hidden");
      statusProgressFill.style.width = `${pct}%`;
      statusPct.textContent = `${pct}%`;
    } else {
      statusProgress.classList.add("hidden");
      statusPct.classList.add("hidden");
      statusProgressFill.style.width = "0%";
    }
  });

  document.getElementById("statusToggle")!.onclick = () => toggleStatusDrawer();
  document.getElementById("btnStatusClear")!.onclick = (e) => {
    e.stopPropagation();
    state.logs = [];
    renderStatusLog();
  };
  document.getElementById("btnStatusCopy")!.onclick = async (e) => {
    e.stopPropagation();
    const text = state.logs.map((x) => x.line).join("\n");
    if (!text) return;
    try {
      await navigator.clipboard.writeText(text);
      setStatus("Журнал сессии скопирован в буфер обмена");
    } catch (err) {
      setStatus(`Ошибка копирования: ${err}`);
    }
  };
}

export function wireTitlebar(): void {
  document.getElementById("titlebarDrag")?.addEventListener("mousedown", (e) => {
    if (e.button === 0 && canInvoke()) invokeCmd("win_start_drag").catch(() => {});
  });
  document.getElementById("titlebarDrag")?.addEventListener("dblclick", () => {
    if (canInvoke()) invokeCmd("win_toggle_maximize").catch(() => {});
  });
  document.getElementById("tbMin")?.addEventListener("click", () => invokeCmd("win_minimize").catch(() => {}));
  document.getElementById("tbMax")?.addEventListener("click", () => invokeCmd("win_toggle_maximize").catch(() => {}));
  document.getElementById("tbClose")?.addEventListener("click", () => invokeCmd("win_close").catch(() => {}));

  (async () => {
    const el = document.getElementById("titlebarText");
    if (!el) return;
    try {
      const v = await (window as unknown as { __TAURI__?: { app?: { getVersion?: () => Promise<string> } } }).__TAURI__?.app?.getVersion?.();
      if (v) el.textContent = `CashControl ${v}`;
    } catch {
      // версия недоступна
    }
  })();
}

export function wireSmallControls(): void {
  document.querySelectorAll(".toggle-pw-btn").forEach((btn) => {
    (btn as HTMLElement).onclick = () => {
      const el = document.getElementById((btn as HTMLElement).dataset.target || "");
      if (!el) return;
      const masked = el.classList.toggle("pw-masked");
      (btn as HTMLElement).textContent = masked ? "Показать" : "Скрыть";
    };
  });

  document.querySelectorAll(".prog-clear").forEach((btn) => {
    (btn as HTMLElement).onclick = () => {
      const el = document.getElementById((btn as HTMLElement).dataset.target || "");
      if (el) (el as HTMLInputElement).value = "";
    };
  });
}

export function invokeOrNothing(): typeof invoke {
  return invoke;
}
