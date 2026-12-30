// Главное окно CashControl: вкладки хостов, тулбар, карточки, настройки,
// обновления, каталог, команды, логи, мастер настройки.

import { canInvoke, invokeCmd, listenEvent } from "../ipc/client";
import type { CatalogEntry, FullSettings, UpdateOutcome, UserCommand } from "../ipc/types";
import { runtime, state, normalizeIp, bindIpCommaFix, extractCashMeta } from "../core/state";
import { setStatus, renderStatusLog, hasOpenModal, closeTopModal, bindRailActive, wireStatusInfrastructure, wireTitlebar, wireSmallControls, toggleStatusDrawer } from "../core/ui";
import { getCurrentThemeId, initThemeRuntime, updateAnimationsRowVisibility, wireThemeControls } from "../core/themes";
import { boostVncPoll, initVncBridge, getVncCanvas, getVncCtx, getBtnVncConnect, wireVncPanel, toggleVncConnect, mountStandaloneVnc } from "./vnc";
import { mountStandaloneKeyboard, wireKeyboardModal, openVirtualKeyboard } from "./kb";
import { mountStandaloneTerminal, wireTerminalModal, openSshTerminal } from "./term";

// Публичная сборка: скрыть внутренние инструменты
if (canInvoke()) {
  invokeCmd("is_public_build").then((v) => {
    runtime.publicBuild = Boolean(v);
    if (runtime.publicBuild) {
      for (const sel of ['.tile-btn[data-action="keyboard"]', '.tile-btn[data-action="logs"]']) {
        document.querySelector(sel)?.classList.add("hidden");
      }
    }
  }).catch(() => {});
} else {
  invokeCmd("is_public_build").catch(() => {});
}

const tabsList = document.getElementById("tabsList")!;
const emptyState = document.getElementById("emptyState")!;
const sessionSplit = document.getElementById("sessionSplit")!;
const infoCards = document.getElementById("infoCards")!;
const addCashModal = document.getElementById("addCashModal")!;
const modalIpInput = document.getElementById("modalIpInput") as HTMLInputElement;
const settingsModal = document.getElementById("settingsModal") as HTMLElement;
const btnVncConnect = getBtnVncConnect!;
const vncCanvasEl = getVncCanvas;
const vncCtx = getVncCtx;

bindIpCommaFix(modalIpInput);

const cfgAnimationsToggle = document.getElementById("cfgAnimationsToggle") as HTMLInputElement | null;
const animSaved = localStorage.getItem("cc_animations") !== "0";
document.body.classList.toggle("no-animations", !animSaved);
if (cfgAnimationsToggle) {
  cfgAnimationsToggle.checked = animSaved;
  cfgAnimationsToggle.onchange = () => {
    const on = cfgAnimationsToggle.checked;
    document.body.classList.toggle("no-animations", !on);
    localStorage.setItem("cc_animations", on ? "1" : "0");
  };
}

// ── Тулбар ────────────────────────────────────────────────────────

const topbarBox = document.getElementById("topbarBox");
const btnToggleToolbar = document.getElementById("btnToggleToolbar");
let userCollapsedToolbar = localStorage.getItem("cc_toolbar_collapsed") === "1";

function syncToolbarState(): void {
  const hasCash = Boolean(state.activeIp && state.tabs.length > 0);
  if (btnToggleToolbar) {
    btnToggleToolbar.classList.toggle("hidden", !hasCash);
  }
  if (topbarBox) {
    const shouldCollapse = !hasCash || userCollapsedToolbar;
    topbarBox.classList.toggle("collapsed", shouldCollapse);
  }
}

btnToggleToolbar?.addEventListener("click", () => {
  userCollapsedToolbar = !userCollapsedToolbar;
  localStorage.setItem("cc_toolbar_collapsed", userCollapsedToolbar ? "1" : "0");
  syncToolbarState();
});

// ── Рабочая область и карточки ────────────────────────────────────

function renderWorkspace(): void {
  syncToolbarState();
  const neon = document.querySelector(".neon-strip");
  if (!state.activeIp) {
    emptyState.classList.remove("hidden");
    sessionSplit.classList.add("hidden");
    neon?.classList.add("hidden");
    return;
  }
  neon?.classList.remove("hidden");
  emptyState.classList.add("hidden");
  sessionSplit.classList.remove("hidden");
  const isVnc = Boolean(state.vncConnected[state.activeIp]);
  if (btnVncConnect()) btnVncConnect()!.textContent = isVnc ? "Отключить" : "Подключить";

  const vncTile = document.querySelector('.tile-btn[data-action="vnc"]');
  if (vncTile) vncTile.classList.toggle("is-active", isVnc);

  const refTile = document.querySelector('.tile-btn[data-action="refresh"]');
  if (refTile) refTile.classList.toggle("is-busy", state.tabStatus[state.activeIp] === "connecting");

  const btnShot = document.getElementById("btnVncScreenshot") as HTMLButtonElement | null;
  const btnViewOnly = document.getElementById("btnVncViewOnly");
  if (btnShot) btnShot.disabled = !isVnc;
  if (btnViewOnly) btnViewOnly.classList.toggle("is-active", Boolean(state.vncViewOnly[state.activeIp]));

  if (isVnc) {
    vncCanvasEl()!.classList.remove("hidden");
    vncOverlayTextEl()!.classList.add("hidden");
  } else {
    vncCanvasEl()!.classList.add("hidden");
    vncOverlayTextEl()!.classList.remove("hidden");
    vncOverlayTextEl()!.textContent = `VNC ${state.activeIp} (${state.depth} бит)`;
  }
  renderCards(state.activeIp);
}

function vncOverlayTextEl(): HTMLElement | null {
  return document.getElementById("vncOverlayText");
}

function loadCollapsedCards(): Record<string, boolean> {
  try {
    return JSON.parse(localStorage.getItem("cc_collapsed_cards") || "{}");
  } catch {
    return {};
  }
}

function saveCollapsedCards(map: Record<string, boolean>): void {
  localStorage.setItem("cc_collapsed_cards", JSON.stringify(map));
}

function renderCards(ip: string): void {
  const sections = state.tabSections[ip] || [
    {
      title: "Касса",
      rows: [
        { k: "IP", v: ip, cls: "" },
        { k: "Статус", v: "Опрос по SSH...", cls: "muted" },
      ],
    },
  ];

  const collapsedMap = loadCollapsedCards();

  infoCards.innerHTML = sections
    .map(
      (sec) => {
        const isCollapsed = Boolean(collapsedMap[sec.title]);
        const isProb = (sec.title || "").toLowerCase().includes("проблем");
        const badge = isProb && sec.rows?.length
          ? `<span class="card-count-badge">${sec.rows.length}</span>`
          : "";
        return `
      <div class="info-card ${isCollapsed ? "collapsed" : ""}" data-card-title="${String(sec.title).replace(/"/g, "&quot;")}">
        <div class="info-card-head" title="Свернуть/развернуть раздел">
          <h3>${sec.title}${badge}</h3>
          <svg class="info-card-chevron" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><path d="m6 9 6 6 6-6"/></svg>
        </div>
        <div class="info-card-body">
          <div class="info-card-body-inner">
            ${sec.rows
              .map(
                (r) => `
              <div class="info-line" data-copy="${String(r.v ?? "").replace(/"/g, "&quot;")}">
                <span class="info-line-text ${r.cls || ""}"><b>${r.k}:</b> ${r.v}</span>
                <span style="display:flex;gap:4px;">
                  ${r.alias_key ? `<button class="fix-btn alias-btn" data-akey="${r.alias_key}" data-cur="${String(r.v).replace(/"/g, "&quot;")}" title="Переименовать устройство (алиас)">✎</button>` : ""}
                  ${r.fix ? `<button class="fix-btn" data-fix="${r.fix}" data-confirm="${r.fix_confirm ? "1" : ""}">${r.fix_label || "Исправить"}</button>` : ""}
                </span>
              </div>`
              )
              .join("")}
          </div>
        </div>
      </div>`;
      }
    )
    .join("");

  infoCards.querySelectorAll(".info-line").forEach((line) => {
    (line as HTMLElement).title = "Нажмите, чтобы скопировать значение";
    (line as HTMLElement).onclick = async (e) => {
      if ((e.target as HTMLElement).closest(".fix-btn")) return;
      const val = (line as HTMLElement).dataset.copy;
      if (!val) return;
      try {
        await navigator.clipboard.writeText(val);
        line.classList.add("copied");
        setTimeout(() => line.classList.remove("copied"), 550);
        setStatus(`Скопировано: ${val}`);
      } catch (err) {
        setStatus(`Ошибка копирования: ${err}`);
      }
    };
  });

  infoCards.querySelectorAll<HTMLElement>(".info-card-head").forEach((head) => {
    (head as HTMLElement).onclick = () => {
      if (window.getSelection?.()?.toString()) return;
      const card = head.closest(".info-card") as HTMLElement | null;
      if (!card) return;
      const title = (card as HTMLElement).dataset.cardTitle || "";
      const collapsed = card.classList.toggle("collapsed");
      const map = loadCollapsedCards();
      if (collapsed) map[title] = true;
      else delete map[title];
      saveCollapsedCards(map);
    };
  });

  infoCards.querySelectorAll(".alias-btn").forEach((btn) => {
    (btn as HTMLElement).onclick = async () => {
      const key = (btn as HTMLElement).dataset.akey || (btn as HTMLElement).dataset.aliasKey;
      const cur = (btn as HTMLElement).dataset.cur || (btn as HTMLElement).dataset.aliasVal;
      if (!canInvoke() || !key) return;
      const name = prompt(
        `Название для «${cur}»\n(пусто — сбросить на автоматическое, Отмена — без изменений):`,
        cur
      );
      if (name === null) return;
      try {
        if (name.trim() === "") {
          await invokeCmd("alias_delete", { key });
          setStatus(`${key}: алиас сброшен`);
        } else {
          await invokeCmd("alias_set", { key, name: name.trim() });
          setStatus(`${key}: алиас «${name.trim()}» сохранён`);
        }
        await refreshCashInfo(ip);
      } catch (e) {
        setStatus(`Ошибка: ${e}`);
      }
    };
  });

  infoCards.querySelectorAll(".fix-btn").forEach((btn) => {
    if ((btn as HTMLElement).classList.contains("alias-btn")) return;
    (btn as HTMLElement).onclick = async (event) => {
      event.stopPropagation();
      const action = (btn as HTMLElement).dataset.fix;
      if (!canInvoke() || !action) return;
      if ((btn as HTMLElement).dataset.confirm === "1" && !confirm(`Выполнить «${btn.textContent}» на ${ip}?`)) {
        return;
      }
      setStatus(`${ip}: выполняется ${btn.textContent}...`);
      try {
        const res = await invokeCmd("exec_cash_action", { ip, action });
        setStatus(res);
        await refreshCashInfo(ip);
      } catch (e) {
        setStatus(`Ошибка: ${e}`);
      }
    };
  });
}

export async function refreshCashInfo(ip: string): Promise<void> {
  if (!ip || !canInvoke()) return;
  state.tabStatus[ip] = "connecting";
  renderTabs();
  updateKeyboardToolbarState(ip);
  setStatus(`${ip}: опрос кассы по SSH...`);
  try {
    const resp = await invokeCmd("collect_cash_info", { ip });
    state.tabStatus[ip] = resp.online ? "online" : "offline";
    state.tabSections[ip] = resp.sections || [];
    setStatus(resp.status_text || `${ip}: готово`);
    if (ip === state.activeIp) renderCards(ip);
    updateKeyboardToolbarState(ip);
  } catch (e) {
    state.tabStatus[ip] = "offline";
    setStatus(`${ip}: ошибка сбора (${e})`);
  }
  renderTabs();
}

function updateKeyboardToolbarState(ip: string): void {
  const kbBtn = document.querySelector('.tile-btn[data-action="keyboard"]') as HTMLButtonElement | null;
  if (!kbBtn) return;
  const meta = extractCashMeta({ sections: state.tabSections[ip] || [] });
  const isPos = meta.cashType === "pos";
  kbBtn.disabled = !isPos;
  kbBtn.style.opacity = isPos ? "" : "0.45";
  kbBtn.title = isPos
    ? "Виртуальная клавиатура POS (F7)"
    : `Виртуальная клавиатура только для POS-касс${meta.cashType ? ` (тип: ${meta.cashType})` : " — тип кассы не определён"}`;
}
// __CC_MAIN_PART2__

// ── Вкладки ───────────────────────────────────────────────────────

async function persistSessions(): Promise<void> {
  if (!canInvoke()) return;
  try {
    await invokeCmd("save_sessions", { ips: state.tabs });
  } catch (e) {
    setStatus(`Ошибка сохранения сессий: ${e}`);
  }
}

function renderTabs(): void {
  tabsList.innerHTML = "";
  for (const ip of state.tabs) {
    const pill = document.createElement("div");
    pill.className = "tab-pill" + (ip === state.activeIp ? " active" : "");
    pill.onclick = () => selectTab(ip);
    pill.ondblclick = (e) => {
      e.stopPropagation();
      openRenameModal(ip);
    };
    pill.addEventListener("auxclick", (e) => {
      if (e.button === 1) {
        e.preventDefault();
        e.stopPropagation();
        removeTab(ip);
      }
    });
    pill.addEventListener("mousedown", (e) => {
      if (e.button === 1) e.preventDefault();
    });
    pill.addEventListener("contextmenu", (e) => {
      e.preventDefault();
      e.stopPropagation();
      openTabContextMenu(ip, e.clientX, e.clientY);
    });
    pill.draggable = true;
    pill.ondragstart = (e) => {
      e.dataTransfer!.effectAllowed = "move";
      e.dataTransfer!.setData("text/plain", ip);
      pill.classList.add("dragging");
    };
    pill.ondragend = () => {
      pill.classList.remove("dragging");
      for (const el of tabsList.querySelectorAll(".drag-over")) {
        el.classList.remove("drag-over");
      }
    };
    pill.ondragover = (e) => {
      e.preventDefault();
      e.dataTransfer!.dropEffect = "move";
      pill.classList.add("drag-over");
    };
    pill.ondragleave = () => pill.classList.remove("drag-over");
    pill.ondrop = (e) => {
      e.preventDefault();
      pill.classList.remove("drag-over");
      const fromIp = e.dataTransfer!.getData("text/plain");
      if (!fromIp || fromIp === ip) return;
      const fromIdx = state.tabs.indexOf(fromIp);
      const toIdx = state.tabs.indexOf(ip);
      if (fromIdx < 0 || toIdx < 0) return;
      state.tabs.splice(fromIdx, 1);
      state.tabs.splice(toIdx, 0, fromIp);
      persistSessions();
      renderTabs();
    };

    const dot = document.createElement("span");
    const st = state.tabStatus[ip] || "connecting";
    dot.className = "tab-dot";
    dot.style.background =
      st === "online"
        ? "var(--success)"
        : st === "offline"
        ? "var(--error)"
        : "var(--warning)";
    pill.appendChild(dot);

    const label = document.createElement("span");
    label.textContent = ip;
    pill.appendChild(label);

    const secs = state.tabSections[ip] || [];
    const meta = extractCashMeta({ sections: secs });
    const osRow = secs
      .flatMap((s) => s.rows || [])
      .find((r) => (r.k || "").toLowerCase() === "ос");
    const tipParts = [ip];
    if (meta.cashType) tipParts.push(meta.cashType);
    if (osRow?.v) tipParts.push(osRow.v);
    pill.title = tipParts.join(" · ");

    if (state.vncConnected[ip]) {
      const vncBadge = document.createElement("span");
      vncBadge.className = "tab-vnc-badge";
      vncBadge.textContent = "VNC";
      vncBadge.title = "Активна VNC-сессия";
      pill.appendChild(vncBadge);
    }

    const probSec = secs.find((s) => (s.title || "").toLowerCase().includes("проблем"));
    const errCount = (probSec?.rows || []).filter((r) => r.cls === "error").length;
    if (errCount > 0) {
      const probBadge = document.createElement("span");
      probBadge.className = "tab-prob-badge";
      probBadge.textContent = String(errCount);
      probBadge.title = probSec!.rows
        .filter((r) => r.cls === "error")
        .map((r) => (r.k ? `${r.k}: ${r.v}` : r.v))
        .join("\n");
      pill.appendChild(probBadge);
    }

    const close = document.createElement("span");
    close.className = "tab-close";
    close.textContent = "\u00D7";
    close.onclick = (e) => {
      e.stopPropagation();
      removeTab(ip);
    };
    pill.appendChild(close);
    tabsList.appendChild(pill);
  }
  renderWorkspace();
}

tabsList.addEventListener(
  "wheel",
  (e) => {
    if (e.deltaY !== 0) {
      e.preventDefault();
      tabsList.scrollLeft += e.deltaY;
    }
  },
  { passive: false }
);

document.addEventListener("keydown", (e) => {
  const tag = (e.target as HTMLElement | null)?.tagName?.toLowerCase() || "";
  const inInput = tag === "input" || tag === "textarea";

  if (e.ctrlKey && e.key === "Tab" && state.tabs.length > 1) {
    e.preventDefault();
    const cur = state.tabs.indexOf(state.activeIp || "");
    const step = e.shiftKey ? -1 : 1;
    const next = (cur + step + state.tabs.length) % state.tabs.length;
    selectTab(state.tabs[next]);
    return;
  }

  if (e.ctrlKey && !e.altKey && !inInput && e.key >= "1" && e.key <= "9") {
    const idx = Number(e.key) - 1;
    if (idx < state.tabs.length) {
      e.preventDefault();
      selectTab(state.tabs[idx]);
    }
  }
});

export function selectTab(ip: string): void {
  state.activeIp = ip;
  renderTabs();
  updateKeyboardToolbarState(ip);
  if (!state.tabSections[ip]) {
    refreshCashInfo(ip);
  }
  if (canInvoke() && state.vncConnected[ip]) {
    vncCtx()!.clearRect(0, 0, vncCanvasEl()!.width, vncCanvasEl()!.height);
    invokeCmd("vnc_request_full_frame", { ip }).catch(() => {});
    boostVncPoll();
  }
}

export function addTab(raw: string): void {
  const ip = raw.trim().replace(/,/g, ".");
  if (!ip) return;
  const isNew = !state.tabs.includes(ip);
  if (isNew) {
    state.tabs.push(ip);
    persistSessions();
  }
  selectTab(ip);
  if (isNew) {
    refreshCashInfo(ip);
  }
}

function removeTab(ip: string): void {
  if (canInvoke() && state.vncConnected[ip]) {
    invokeCmd("vnc_disconnect", { ip });
  }
  state.tabs = state.tabs.filter((x) => x !== ip);
  delete state.tabSections[ip];
  delete state.tabStatus[ip];
  delete state.vncConnected[ip];
  delete state.vncViewOnly[ip];
  if (state.activeIp === ip) {
    state.activeIp = state.tabs[0] ?? null;
  }
  persistSessions();
  renderTabs();
}

// ── Контекстное меню вкладки ──────────────────────────────────────

const tabContextMenu = document.getElementById("tabContextMenu")!;
const ctxCloseTab = document.getElementById("ctxCloseTab") as HTMLButtonElement;
const ctxRenameTab = document.getElementById("ctxRenameTab") as HTMLButtonElement;
const ctxRefreshTab = document.getElementById("ctxRefreshTab") as HTMLButtonElement;
const ctxCopyIp = document.getElementById("ctxCopyIp") as HTMLButtonElement;
let ctxTargetIp: string | null = null;
let renameTargetIp: string | null = null;

function openTabContextMenu(ip: string, x: number, y: number): void {
  ctxTargetIp = ip;
  ctxCloseTab.textContent = `Закрыть вкладку  ${ip}`;
  tabContextMenu.style.left = `${x}px`;
  tabContextMenu.style.top = `${y}px`;
  tabContextMenu.classList.remove("hidden");
}

function closeTabContextMenu(): void {
  tabContextMenu.classList.add("hidden");
  ctxTargetIp = null;
}

document.addEventListener("click", () => closeTabContextMenu());
document.addEventListener("keydown", (e) => {
  if (e.key === "Escape") closeTabContextMenu();
});

ctxCloseTab.onclick = () => {
  if (ctxTargetIp) removeTab(ctxTargetIp);
  closeTabContextMenu();
};
ctxRefreshTab.onclick = () => {
  if (ctxTargetIp) refreshCashInfo(ctxTargetIp);
  closeTabContextMenu();
};
ctxCopyIp.onclick = async () => {
  if (ctxTargetIp) {
    try {
      await navigator.clipboard.writeText(ctxTargetIp);
      setStatus(`IP ${ctxTargetIp} скопирован`);
    } catch (e) {
      setStatus(`Не удалось скопировать IP: ${e}`);
    }
  }
  closeTabContextMenu();
};
ctxRenameTab.onclick = () => {
  if (ctxTargetIp) openRenameModal(ctxTargetIp);
  closeTabContextMenu();
};

function openRenameModal(oldIp: string): void {
  renameTargetIp = oldIp;
  modalIpInput.value = oldIp;
  addCashModal.querySelector("h3")!.textContent = "Изменить IP кассы";
  document.getElementById("modalAddOk")!.textContent = "Сохранить";
  addCashModal.classList.remove("hidden");
  modalIpInput.focus();
  modalIpInput.select();
}

function renameTab(oldIp: string, rawNew: string): void {
  const newIp = rawNew.trim().replace(/,/g, ".");
  if (!newIp || newIp === oldIp) return;
  const idx = state.tabs.indexOf(oldIp);
  if (idx < 0) return;
  if (state.tabs.includes(newIp)) {
    selectTab(newIp);
    return;
  }
  if (canInvoke() && state.vncConnected[oldIp]) {
    invokeCmd("vnc_disconnect", { ip: oldIp });
  }
  state.tabs[idx] = newIp;
  delete state.tabSections[oldIp];
  delete state.tabStatus[oldIp];
  delete state.vncConnected[oldIp];
  delete state.vncViewOnly[oldIp];
  if (state.activeIp === oldIp) state.activeIp = newIp;
  persistSessions();
  renderTabs();
  refreshCashInfo(newIp);
}

document.getElementById("addTabBtn")!.onclick = () => {
  renameTargetIp = null;
  modalIpInput.value = "";
  addCashModal.querySelector("h3")!.textContent = "Добавить кассу";
  document.getElementById("modalAddOk")!.textContent = "Добавить";
  addCashModal.classList.remove("hidden");
  modalIpInput.focus();
};
document.getElementById("modalAddCancel")!.onclick = () => {
  renameTargetIp = null;
  addCashModal.classList.add("hidden");
};
function submitCashModal(): void {
  if (renameTargetIp) {
    const old = renameTargetIp;
    renameTargetIp = null;
    renameTab(old, modalIpInput.value);
  } else {
    addTab(modalIpInput.value);
  }
  addCashModal.classList.add("hidden");
}
document.getElementById("modalAddOk")!.onclick = submitCashModal;
modalIpInput.addEventListener("keydown", (e) => {
  if (e.key === "Enter") {
    submitCashModal();
  } else if (e.key === "Escape") {
    renameTargetIp = null;
    addCashModal.classList.add("hidden");
  }
});

// ── Настройки ─────────────────────────────────────────────────────

const cfgSshLogin = document.getElementById("cfgSshLogin") as HTMLInputElement;
const cfgSshPort = document.getElementById("cfgSshPort") as HTMLInputElement;
const cfgSshPasswords = document.getElementById("cfgSshPasswords") as HTMLTextAreaElement;
const cfgDbLogin = document.getElementById("cfgDbLogin") as HTMLInputElement;
const cfgDbPort = document.getElementById("cfgDbPort") as HTMLInputElement;
const cfgDbPasswords = document.getElementById("cfgDbPasswords") as HTMLTextAreaElement;
const cfgTimeout = document.getElementById("cfgTimeout") as HTMLInputElement;
const cfgConnectTimeout = document.getElementById("cfgConnectTimeout") as HTMLInputElement;
const cfgSshClientPath = document.getElementById("cfgSshClientPath") as HTMLInputElement;
const cfgVncClientPath = document.getElementById("cfgVncClientPath") as HTMLInputElement;
const cfgWinscpPath = document.getElementById("cfgWinscpPath") as HTMLInputElement;
const cfgDbClientPath = document.getElementById("cfgDbClientPath") as HTMLInputElement;
const cfgDbArgs = document.getElementById("cfgDbArgs") as HTMLInputElement;
const cfgFmStartDir = document.getElementById("cfgFmStartDir") as HTMLInputElement;
const cfgVncMode = document.getElementById("cfgVncMode") as HTMLSelectElement;
const cfgVncDepth = document.getElementById("cfgVncDepth") as HTMLInputElement;
const cfgVncSshTunnel = document.getElementById("cfgVncSshTunnel") as HTMLInputElement | null;
const cfgDataDirLabel = document.getElementById("cfgDataDirLabel");
const softSearchStatus = document.getElementById("softSearchStatus")!;
const logsActionStatus = document.getElementById("logsActionStatus")!;

document.getElementById("btnClearSshPw")?.addEventListener("click", () => {
  if (confirm("Очистить список SSH-паролей? Нажмите «Сохранить», чтобы применить.")) {
    cfgSshPasswords.value = "";
  }
});
document.getElementById("btnClearDbPw")?.addEventListener("click", () => {
  if (confirm("Очистить список паролей БД? Нажмите «Сохранить», чтобы применить.")) {
    cfgDbPasswords.value = "";
  }
});

function switchSettingsTab(tabKey: string): void {
  document.querySelectorAll(".settings-nav-btn").forEach((b) => {
    b.classList.toggle("active", (b as HTMLElement).dataset.stab === tabKey);
  });
  document.querySelectorAll(".settings-page").forEach((p) => {
    p.classList.toggle("hidden", (p as HTMLElement).dataset.spage !== tabKey);
  });
}

document.querySelectorAll(".settings-nav-btn").forEach((btn) => {
  (btn as HTMLElement).onclick = () => switchSettingsTab((btn as HTMLElement).dataset.stab || "");
});

async function loadSettingsForm(): Promise<void> {
  if (!canInvoke()) return;
  try {
    const cfg = await invokeCmd("get_full_settings");
    cfgSshLogin.value = cfg.ssh_login || "tc";
    cfgSshPort.value = String(cfg.ssh_port || 22);
    cfgSshPasswords.value = (cfg.ssh_passwords || []).join("\n");
    cfgDbLogin.value = cfg.db_login || "postgres";
    cfgDbPort.value = String(cfg.db_port || 5432);
    cfgDbPasswords.value = (cfg.db_passwords || []).join("\n");
    cfgTimeout.value = String(cfg.timeout || 15);
    cfgConnectTimeout.value = String(cfg.connect_timeout || 5);

    const pr = cfg.programs || {};
    cfgSshClientPath.value = pr.ssh_client_path || "";
    cfgVncClientPath.value = pr.vnc_client_path || "";
    cfgWinscpPath.value = pr.winscp_path || "";
    cfgDbClientPath.value = pr.db_client_path || "";
    cfgDbArgs.value = pr.db_args_template || "-h {host} -p {db_port} -U {db_login}";
    cfgFmStartDir.value = pr.file_manager_start_dir || "/";
    cfgVncMode.value = pr.vnc_start_mode || "window";
    cfgVncDepth.value = String(pr.vnc_default_depth || 8);
    if (cfgVncSshTunnel) cfgVncSshTunnel.checked = !!pr.vnc_ssh_tunnel;
    if (cfgDataDirLabel) cfgDataDirLabel.textContent = cfg.data_dir || "data";
  } catch (e) {
    setStatus(`Чтение настроек: ${e}`);
  }
}

async function saveSettingsForm(closeAfter: boolean): Promise<void> {
  if (!canInvoke()) {
    if (closeAfter) settingsModal.classList.add("hidden");
    return;
  }
  const splitLines = (txt: string): string[] =>
    txt.split(/\r?\n/).map((s) => s.trim()).filter(Boolean);
  try {
    await invokeCmd("save_full_settings", {
      settings: {
        ssh_login: cfgSshLogin.value || "tc",
        ssh_port: Number(cfgSshPort.value) || 22,
        ssh_passwords: splitLines(cfgSshPasswords.value),
        db_login: cfgDbLogin.value || "postgres",
        db_port: Number(cfgDbPort.value) || 5432,
        db_passwords: splitLines(cfgDbPasswords.value),
        timeout: Number(cfgTimeout.value) || 15,
        connect_timeout: Number(cfgConnectTimeout.value) || 5,
        programs: {
          ssh_client_path: cfgSshClientPath.value.trim(),
          vnc_client_path: cfgVncClientPath.value.trim(),
          winscp_path: cfgWinscpPath.value.trim(),
          db_client_path: cfgDbClientPath.value.trim(),
          db_args_template: cfgDbArgs.value.trim(),
          file_manager_start_dir: cfgFmStartDir.value.trim() || "/",
          vnc_start_mode: cfgVncMode.value || "window",
          vnc_default_depth: Number(cfgVncDepth.value) || 8,
          vnc_ssh_tunnel: !!(cfgVncSshTunnel && cfgVncSshTunnel.checked),
        },
      } as FullSettings,
    });
    setStatus("Настройки сохранены");
    if (closeAfter) {
      settingsModal.classList.add("hidden");
      if (state.activeIp) await refreshCashInfo(state.activeIp);
    }
  } catch (e) {
    setStatus(`Ошибка сохранения настроек: ${e}`);
  }
}

document.getElementById("btnSettings")!.onclick = async () => {
  await loadSettingsForm();
  switchSettingsTab("conn");
  settingsModal.classList.remove("hidden");
};
(document.getElementById("modalSettingsCancel") as HTMLElement).onclick = () => settingsModal.classList.add("hidden");
(document.getElementById("modalSettingsX") as HTMLElement).onclick = () => settingsModal.classList.add("hidden");
(document.getElementById("modalSettingsApply") as HTMLElement).onclick = () => saveSettingsForm(false);
(document.getElementById("modalSettingsClose") as HTMLElement).onclick = () => saveSettingsForm(true);

document.querySelectorAll(".prog-browse").forEach((btn) => {
  (btn as HTMLElement).onclick = async () => {
    if (!canInvoke()) return;
    try {
      const picked = await invokeCmd("browse_executable_file");
      if (picked) {
        const inp = document.getElementById((btn as HTMLElement).dataset.target || "") as HTMLInputElement | null;
        if (inp) inp.value = picked;
      }
    } catch (e) {
      softSearchStatus.textContent = `Ошибка выбора файла: ${e}`;
    }
  };
});

document.getElementById("btnAutoFindSoft")!.onclick = async () => {
  if (!canInvoke()) return;
  try {
    const res = await invokeCmd("auto_find_soft");
    if (res.ssh_client_path && !cfgSshClientPath.value.trim()) cfgSshClientPath.value = res.ssh_client_path;
    if (res.vnc_client_path && !cfgVncClientPath.value.trim()) cfgVncClientPath.value = res.vnc_client_path;
    if (res.winscp_path && !cfgWinscpPath.value.trim()) cfgWinscpPath.value = res.winscp_path;
    if (res.db_client_path && !cfgDbClientPath.value.trim()) cfgDbClientPath.value = res.db_client_path;
    softSearchStatus.textContent = res.found_count > 0
      ? `Найдено программ в soft/: ${res.found_count}`
      : `В папке ${res.soft_dir} подходящие exe не найдены.`;
  } catch (e) {
    softSearchStatus.textContent = `Ошибка автопоиска: ${e}`;
  }
};

document.getElementById("btnOpenSoftDir")!.onclick = async () => {
  if (canInvoke()) await invokeCmd("open_soft_folder").catch((e) => setStatus(String(e)));
};
document.getElementById("btnOpenLogsDir")!.onclick = async () => {
  if (canInvoke()) {
    const msg = await invokeCmd("open_logs_folder").catch((e) => String(e));
    logsActionStatus.textContent = msg;
  }
};
document.getElementById("btnClearLogsDir")!.onclick = async () => {
  if (!canInvoke() || !confirm("Удалить все файлы из папок логов?")) return;
  try {
    const cnt = await invokeCmd("clear_logs_dir");
    logsActionStatus.textContent = `Удалено файлов: ${cnt}`;
  } catch (e) {
    logsActionStatus.textContent = `Ошибка очистки: ${e}`;
  }
};

document.getElementById("btnOpenDataDir")?.addEventListener("click", () => {
  if (canInvoke()) invokeCmd("open_data_folder").catch((e) => setStatus(String(e)));
});

document.getElementById("btnOpenThemesDir")?.addEventListener("click", () => {
  if (canInvoke()) invokeCmd("open_themes_folder").catch((e) => setStatus(String(e)));
});
// __CC_MAIN_PART3__

// ── Мост VNC → главный экран ──────────────────────────────────────

initVncBridge({
  renderTabs,
  renderWorkspace,
});

// ── Темы ──────────────────────────────────────────────────────────

wireThemeControls();

// ── Плитки инструментов ───────────────────────────────────────────

document.querySelectorAll(".tile-btn").forEach((btn) => {
  (btn as HTMLElement).onclick = async () => {
    const action = (btn as HTMLElement).dataset.action || "";
    const ip = state.activeIp;
    if (!ip) {
      setStatus("Выберите активную кассу");
      return;
    }
    if ((btn as HTMLButtonElement).disabled) {
      setStatus("Клавиатура доступна только для POS-касс");
      return;
    }
    const themeId = getCurrentThemeId();
    const themeBase = document.documentElement.getAttribute("data-theme") || "light";
    if (action === "refresh") {
      await refreshCashInfo(ip);
      return;
    }
    if (action === "vnc") {
      if (canInvoke()) {
        setStatus(`${ip}: запуск VNC...`);
        invokeCmd("launch_vnc", { ip, theme: themeId })
          .then((msg) => setStatus(msg))
          .catch((e) => setStatus(`VNC: ${e}`));
      }
      return;
    }
    if (action === "ssh") {
      if (canInvoke()) {
        invokeCmd("launch_terminal", { ip, theme: themeBase })
          .then((msg) => setStatus(msg))
          .catch((e) => setStatus(`Терминал: ${e}`));
      }
      return;
    }
    if (action === "files") {
      if (canInvoke()) {
        invokeCmd("launch_file_manager", { ip, theme: themeBase })
          .then((msg) => setStatus(msg))
          .catch((e) => setStatus(`Файлы: ${e}`));
      }
      return;
    }
    if (action === "keyboard") {
      const meta = extractCashMeta({ sections: state.tabSections[ip] || [] });
      if (canInvoke()) {
        invokeCmd("open_keyboard_window", { ip, theme: themeId, modelHint: meta.kbModel || null })
          .catch((e) => setStatus(`Клавиатура: ${e}`));
      }
      return;
    }
    if (action === "logs") {
      if (!canInvoke()) return;
      btn.classList.add("is-busy");
      setStatus(`${ip}: сбор и скачивание логов...`);
      try {
        const res = await invokeCmd("collect_cash_logs", { ip });
        setStatus(res);
      } catch (e) {
        setStatus(`Логи: ${e}`);
      } finally {
        btn.classList.remove("is-busy");
      }
      return;
    }
    if (action === "db") {
      if (canInvoke()) invokeCmd("open_db_window", { ip, theme: themeId }).catch((e) => setStatus(`БД: ${e}`));
      return;
    }
    if (action === "commands") {
      event?.stopPropagation?.();
      openCommandsDropdown(btn as HTMLElement, ip);
      return;
    }
    if (action === "restart" || action === "reboot") {
      if (action === "reboot" && !confirm(`Перезагрузить кассу ${ip}?`)) {
        return;
      }
      if (!canInvoke()) return;
      setStatus(`${ip}: отправка ${action}...`);
      try {
        const res = await invokeCmd("exec_cash_action", { ip, action });
        setStatus(res);
      } catch (e) {
        setStatus(`${ip}: ${e}`);
      }
      return;
    }
    setStatus(`Инструмент "${action}" — следующий этап интеграции`);
  };
});

// ── VNC-панель: встроенная ────────────────────────────────────────

wireVncPanel();

// ── Статус, тайтлбар, мелкие контролы ─────────────────────────────

document.getElementById("btnCmdEditor")!.onclick = () => openCommandEditor();
document.getElementById("btnHistory")!.onclick = () => openLogsViewer();

wireStatusInfrastructure();

document.getElementById("btnViewAppLogs")?.addEventListener("click", () => {
  settingsModal.classList.add("hidden");
  openLogsViewer();
});

bindRailActive("btnSettings", "settingsModal");
bindRailActive("btnCmdEditor", "cmdEditorModal");
bindRailActive("btnHistory", "logsViewerModal");

wireTitlebar();
wireSmallControls();
wireKeyboardModal();
wireTerminalModal();

// ── Обновления и каталог дополнений ───────────────────────────────

const cfgUpdateRoot = document.getElementById("cfgUpdateRoot") as HTMLInputElement;
const cfgUpdateInterval = document.getElementById("cfgUpdateInterval") as HTMLInputElement;
const updateNoticeBtn = document.getElementById("updateNoticeBtn") as HTMLElement;
const updateDetailsModal = document.getElementById("updateDetailsModal") as HTMLElement;
let lastUpdateOutcome: UpdateOutcome | null = null;
let updateTimerId: ReturnType<typeof setInterval> | null = null;

function normalizeUpdateRoot(root: string): string {
  let r = (root || "").trim();
  if (/^\\(?!\\)/.test(r)) r = "\\" + r;
  return r;
}

function buildSubSource(root: string, sub: string): string {
  const r = normalizeUpdateRoot(root);
  if (!r) return "";
  if (r.endsWith(".json")) return r;
  const clean = r.startsWith("http://") || r.startsWith("https://")
    ? r.replace(/\/+$/, "")
    : r.replace(/[\\/]+$/, "");
  if (sub === "upd" && /(^|[\\/])upd$/i.test(clean)) return clean;
  if (sub === "catalog" && /(^|[\\/])catalog$/i.test(clean)) return clean;
  if (r.startsWith("http://") || r.startsWith("https://")) {
    return `${clean}/${sub}`;
  }
  return `${clean}\\${sub}`;
}

function scheduleUpdateTimer(): void {
  if (updateTimerId) {
    clearInterval(updateTimerId);
    updateTimerId = null;
  }
  const mins = Number(localStorage.getItem("cc_update_interval") ?? "60");
  if (mins >= 0) {
    setTimeout(() => runUpdateCheck(false), 4000);
  }
  if (mins > 0) {
    updateTimerId = setInterval(() => runUpdateCheck(false), mins * 60 * 1000);
  }
}

if (!localStorage.getItem("cc_update_root")) {
  const legacy = localStorage.getItem("cc_update_source") || localStorage.getItem("cc_catalog_source") || "";
  if (legacy) {
    cfgUpdateRoot.value = legacy.replace(/[\\/](?:upd|catalog)[\\/]*$/i, "");
    localStorage.setItem("cc_update_root", cfgUpdateRoot.value);
  }
}
cfgUpdateRoot.value = localStorage.getItem("cc_update_root") || "";
cfgUpdateInterval.value = localStorage.getItem("cc_update_interval") ?? "60";

let resolvedUpdateRoot = "";

async function probeUpdateRoot(show: boolean): Promise<boolean> {
  const root = normalizeUpdateRoot(cfgUpdateRoot.value);
  cfgUpdateRoot.value = root;
  localStorage.setItem("cc_update_root", root);
  if (!root) { resolvedUpdateRoot = ""; return false; }
  if (!canInvoke()) { resolvedUpdateRoot = root; return true; }
  try {
    const res = await invokeCmd("probe_update_root", { root });
    resolvedUpdateRoot = res.ok ? (res.resolved || root) : root;
    if (show) setStatus(res.message || "");
    return Boolean(res.ok);
  } catch (e) {
    if (show) setStatus(`Проверка пути: ${e}`);
    return false;
  }
}

cfgUpdateRoot.onchange = () => { probeUpdateRoot(true); };
cfgUpdateInterval.onchange = () => {
  localStorage.setItem("cc_update_interval", cfgUpdateInterval.value);
  scheduleUpdateTimer();
  probeUpdateRoot(false);
};

async function runUpdateCheck(manual = false): Promise<void> {
  if (!resolvedUpdateRoot) await probeUpdateRoot(false);
  const src = buildSubSource(resolvedUpdateRoot || cfgUpdateRoot.value || localStorage.getItem("cc_update_root") || "", "upd");
  if (!src || !canInvoke()) {
    if (manual) setStatus("Укажите адрес обновлений в Настройках");
    return;
  }
  try {
    const res = await invokeCmd("check_and_apply_updates", { sourceUrl: src });
    if (res.applied && res.applied.length > 0) {
      lastUpdateOutcome = res;
      if (res.show_notice || manual) {
        updateNoticeBtn.textContent = `Обновление ${res.version} · Подробнее`;
        updateNoticeBtn.classList.remove("hidden");
      }
      setStatus(`Обновлено модулей: ${res.applied.length} (v${res.version})`);
    } else if (manual) {
      setStatus(`Установлена актуальная версия (${res.version})`);
    }
  } catch (e) {
    if (manual) setStatus(`Ошибка проверки обновлений: ${e}`);
  }
}

updateNoticeBtn.onclick = (e) => {
  e.stopPropagation();
  if (!lastUpdateOutcome) return;
  document.getElementById("updModalTitle")!.textContent = `Обновление ${lastUpdateOutcome.version}`;
  document.getElementById("updModulesList")!.innerHTML = lastUpdateOutcome.applied
    .map((m) => `<span class="upd-mod-tag">${m.target} (${m.status === "core_restart" ? "нужен перезапуск" : m.status === "pending" ? "после закрытия окна" : "обновлён"})</span>`)
    .join("");
  document.getElementById("updChangelogText")!.textContent = lastUpdateOutcome.changelog || "Без описания изменений.";
  updateDetailsModal.classList.remove("hidden");
  updateNoticeBtn.classList.add("hidden");
};
document.getElementById("updModalClose")!.onclick = () => updateDetailsModal.classList.add("hidden");
document.getElementById("btnCheckUpdatesNow")!.onclick = async () => {
  localStorage.setItem("cc_update_root", cfgUpdateRoot.value.trim());
  if (canInvoke()) { await probeUpdateRoot(false); }
  runUpdateCheck(true);
};

scheduleUpdateTimer();

// ── Каталог дополнений ────────────────────────────────────────────

const catalogModal = document.getElementById("catalogModal") as HTMLElement;
const catList = document.getElementById("catList")!;
const catPreviewBox = document.getElementById("catPreviewBox")!;
const catSearchInput = document.getElementById("catSearchInput") as HTMLInputElement;
let catItems: CatalogEntry[] = [];
let catFilterKind = "all";

async function loadCatalog(): Promise<void> {
  if (!resolvedUpdateRoot) await probeUpdateRoot(false);
  const src = buildSubSource(resolvedUpdateRoot || cfgUpdateRoot.value || localStorage.getItem("cc_update_root") || "", "upd");
  if (!src || !canInvoke()) {
    catList.innerHTML = `<div class="settings-hint">Укажите адрес обновлений и каталога в Настройках.</div>`;
    return;
  }
  catList.innerHTML = `<div class="settings-hint">Загрузка каталога...</div>`;
  try {
    catItems = await invokeCmd("catalog_list", { catalogUrl: src });
    renderCatalog();
  } catch (e) {
    catList.innerHTML = `<div class="settings-hint">Ошибка загрузки каталога: ${e}</div>`;
  }
}

function renderCatalog(): void {
  const q = catSearchInput.value.trim().toLowerCase();
  const base = buildSubSource(resolvedUpdateRoot || cfgUpdateRoot.value || localStorage.getItem("cc_update_root") || "", "upd");
  catList.innerHTML = "";
  for (const entry of catItems) {
    const it = entry.item;
    if (catFilterKind !== "all" && it.kind !== catFilterKind) continue;
    const hay = `${it.name} ${it.description} ${(it.tags || []).join(" ")}`.toLowerCase();
    if (q && !hay.includes(q)) continue;

    const card = document.createElement("div");
    card.className = "cat-card";
    card.innerHTML = `
      <div class="cat-info">
        <div class="cat-title">${it.name}</div>
        <div class="cat-meta">${it.kind} · v${it.version} · ${it.author}</div>
        <div class="cat-desc">${it.description || ""}</div>
      </div>
      <div class="cat-actions">
        <button type="button" class="ui-btn cat-btn-code">Код</button>
        ${entry.installed
          ? `${entry.update_available ? `<button type="button" class="ui-btn primary cat-btn-inst">Обновить</button>` : ""}
             <button type="button" class="ui-btn cat-btn-del">Удалить</button>`
          : `<button type="button" class="ui-btn primary cat-btn-inst">Установить</button>`}
      </div>
    `;
    card.querySelector<HTMLElement>(".cat-btn-code")!.onclick = async () => {
      try {
        catPreviewBox.textContent = await invokeCmd("catalog_preview", { catalogBase: base, url: it.url });
        catPreviewBox.classList.remove("hidden");
      } catch (e) {
        setStatus(`Ошибка просмотра: ${e}`);
      }
    };
    card.querySelector<HTMLElement>(".cat-btn-inst")?.addEventListener("click", async () => {
      try {
        setStatus(await invokeCmd("catalog_install", { item: it, catalogBase: base }));
        await loadCatalog();
      } catch (e) {
        setStatus(`Ошибка установки: ${e}`);
      }
    });
    card.querySelector<HTMLElement>(".cat-btn-del")?.addEventListener("click", async () => {
      try {
        setStatus(await invokeCmd("catalog_remove", { installPath: it.install_path || "" }));
        await loadCatalog();
      } catch (e) {
        setStatus(`Ошибка удаления: ${e}`);
      }
    });
    catList.appendChild(card);
  }
}

document.getElementById("btnOpenCatalog")!.onclick = async () => {
  localStorage.setItem("cc_update_root", cfgUpdateRoot.value.trim());
  if (canInvoke()) { await probeUpdateRoot(false); }
  catPreviewBox.classList.add("hidden");
  catalogModal.classList.remove("hidden");
  loadCatalog();
};
document.getElementById("catCloseBtn")!.onclick = () => catalogModal.classList.add("hidden");
document.getElementById("catRefreshBtn")!.onclick = () => loadCatalog();
catSearchInput.oninput = () => renderCatalog();
document.querySelectorAll("#catTabs .lv-tab").forEach((b) => {
  (b as HTMLElement).onclick = () => {
    document.querySelectorAll("#catTabs .lv-tab").forEach((x) => x.classList.remove("active"));
    b.classList.add("active");
    catFilterKind = (b as HTMLElement).dataset.ckind || "all";
    renderCatalog();
  };
});

function showUpdateToast(payload: unknown): void {
  const modal = document.getElementById("updateToastModal");
  if (!modal) return;
  const data = (payload || {}) as { version?: string; count?: number; changelog?: string };
  document.getElementById("updToastTitle")!.textContent = `Обновление v${data.version || ""} установлено`;
  document.getElementById("updToastSub")!.textContent = `Обновлено файлов: ${Number(data.count) || 0}. Изменения подхвачены без перезапуска.`;
  document.getElementById("updToastLog")!.textContent = data.changelog || "Без описания изменений.";
  modal.classList.remove("hidden");
}

document.getElementById("updToastClose")!.onclick = () => {
  document.getElementById("updateToastModal")!.classList.add("hidden");
};
listenEvent("cc-update-notice", (payload) => showUpdateToast(payload));
// __CC_MAIN_PART4__

// ── Команды кассы ─────────────────────────────────────────────────

const commandsMenu = document.getElementById("commandsMenu")!;
const cmdResultModal = document.getElementById("cmdResultModal")!;
const cmdResultTitle = document.getElementById("cmdResultTitle")!;
const cmdResultText = document.getElementById("cmdResultText")!;
document.getElementById("cmdResultClose")!.onclick = () => cmdResultModal.classList.add("hidden");

document.getElementById("cmdResultCopy")!.onclick = async () => {
  const txt = cmdResultText.textContent || "";
  if (!txt) return;
  try {
    await navigator.clipboard.writeText(txt);
    setStatus("Вывод команды скопирован в буфер обмена");
  } catch (e) {
    setStatus(`Ошибка копирования: ${e}`);
  }
};

async function openCommandsDropdown(btn: HTMLElement, ip: string): Promise<void> {
  if (!canInvoke()) return;
  commandsMenu.innerHTML = "";
  const list = await invokeCmd("list_user_commands");
  if (!Array.isArray(list) || list.length === 0) {
    setStatus("Нет доступных TOML/JSON команд в commands/");
    return;
  }
  const meta = extractCashMeta({ sections: state.tabSections[ip] || [] });

  const searchWrap = document.createElement("div");
  searchWrap.className = "cmd-search-wrap";
  const searchInp = document.createElement("input");
  searchInp.className = "cmd-search-input";
  searchInp.type = "text";
  searchInp.placeholder = "Поиск команды...";
  searchInp.onclick = (e) => e.stopPropagation();
  searchWrap.appendChild(searchInp);
  commandsMenu.appendChild(searchWrap);

  const itemsBox = document.createElement("div");
  commandsMenu.appendChild(itemsBox);

  const runCommand = async (cmd: UserCommand) => {
    commandsMenu.classList.add("hidden");
    let userInput: string | null = null;
    if (cmd.prompt_label) {
      const entered = prompt(cmd.prompt_label, "");
      if (entered === null) return;
      userInput = entered;
    }
    if (cmd.requires_confirmation && !confirm(`Выполнить «${cmd.description}» на ${ip}?`)) {
      return;
    }
    setStatus(`${ip}: выполнение ${cmd.description}...`);
    const t0 = performance.now();
    try {
      let out = await invokeCmd("run_user_command", {
        ip,
        cmdFile: cmd.id,
        userInput,
        cashType: meta.cashType || null,
      });
      if (typeof out === "string" && out.startsWith("NEED_CONFIRM:")) {
        const nl = out.indexOf("\n");
        const receiptId = out.slice("NEED_CONFIRM:".length, nl > 0 ? nl : undefined).trim();
        const infoText = nl > 0 ? out.slice(nl + 1) : out;
        if (!confirm(`${infoText}\n\nУдалить запись ID ${receiptId} навсегда?`)) {
          out = `${infoText}\n\nУдаление отменено.`;
        } else {
          out = await invokeCmd("run_user_command", {
            ip,
            cmdFile: cmd.id,
            userInput: `CONFIRM_DELETE:${receiptId}`,
            cashType: meta.cashType || null,
          });
        }
      }
      const sec = ((performance.now() - t0) / 1000).toFixed(2);
      cmdResultTitle.textContent = `${cmd.description} — ${ip}`;
      document.getElementById("cmdResultTime")!.textContent = `выполнено за ${sec} сек`;
      cmdResultText.textContent = out || "(выполнено без вывода)";
      cmdResultModal.classList.remove("hidden");
      setStatus(`${ip}: команда выполнена (${sec} сек)`);
    } catch (err) {
      const sec = ((performance.now() - t0) / 1000).toFixed(2);
      cmdResultTitle.textContent = `Ошибка: ${cmd.description}`;
      document.getElementById("cmdResultTime")!.textContent = `${sec} сек`;
      cmdResultText.textContent = String(err);
      cmdResultModal.classList.remove("hidden");
      setStatus(`${ip}: ошибка команды`);
    }
  };

  const renderList = (q: string) => {
    itemsBox.innerHTML = "";
    const low = q.trim().toLowerCase();
    for (const cmd of list) {
      if (low && !cmd.description.toLowerCase().includes(low)) continue;
      const item = document.createElement("button");
      item.className = "ctx-item ctx-item-row";
      const titleSpan = document.createElement("span");
      titleSpan.textContent = cmd.description;
      item.appendChild(titleSpan);
      if (cmd.requires_confirmation) {
        const warn = document.createElement("span");
        warn.className = "cmd-confirm-mark";
        warn.textContent = "⚠";
        warn.title = "Требует подтверждения";
        item.appendChild(warn);
      }
      if (Array.isArray(cmd.cash_types) && cmd.cash_types.length > 0 && meta.cashType && meta.cashType !== "unknown") {
        if (!cmd.cash_types.includes(meta.cashType)) {
          (item as HTMLButtonElement).disabled = true;
          item.style.opacity = "0.45";
          item.title = `Только для: ${cmd.cash_types.join(", ")}`;
        }
      }
      item.onclick = async (e) => {
        e.stopPropagation();
        runCommand(cmd);
      };
      itemsBox.appendChild(item);
    }
  };

  renderList("");
  searchInp.oninput = () => renderList(searchInp.value);

  const sep = document.createElement("div");
  sep.className = "ctx-sep";
  commandsMenu.appendChild(sep);

  const openDirBtn = document.createElement("button");
  openDirBtn.className = "ctx-item";
  openDirBtn.textContent = "Открыть папку commands/";
  openDirBtn.onclick = (e) => {
    e.stopPropagation();
    commandsMenu.classList.add("hidden");
    invokeCmd("open_commands_folder").catch((err) => setStatus(`Ошибка: ${err}`));
  };
  commandsMenu.appendChild(openDirBtn);

  const rect = btn.getBoundingClientRect();
  commandsMenu.style.left = `${rect.left}px`;
  commandsMenu.style.top = `${rect.bottom + 6}px`;
  commandsMenu.classList.remove("hidden");
  searchInp.focus();
}

document.addEventListener("click", () => commandsMenu.classList.add("hidden"));

// ── Горячие клавиши ───────────────────────────────────────────────

const hotkeyHintStrip = document.getElementById("hotkeyHintStrip");
let ctrlHintTimer: ReturnType<typeof setTimeout> | null = null;

function hideHotkeyHint(): void {
  if (ctrlHintTimer) {
    clearTimeout(ctrlHintTimer);
    ctrlHintTimer = null;
  }
  hotkeyHintStrip?.classList.add("hidden");
}

function triggerToolbarAction(action: string): void {
  const btn = document.querySelector(`.tile-btn[data-action="${action}"]`);
  if (btn) (btn as HTMLElement).click();
}

function cycleCashTab(delta: number): void {
  if (!state.tabs || state.tabs.length < 2) return;
  const idx = state.tabs.indexOf(state.activeIp || "");
  const next = (idx + delta + state.tabs.length) % state.tabs.length;
  selectTab(state.tabs[next]);
}

document.addEventListener("keydown", (e) => {
  const view = (window as unknown as { __CC_INIT__?: { view?: string } }).__CC_INIT__?.view;
  if (view === "db" || view === "keyboard" || view === "vnc") return;

  if (e.key === "Control" && !e.repeat && !hasOpenModal() && document.activeElement !== getVncCanvas()) {
    if (!ctrlHintTimer) {
      ctrlHintTimer = setTimeout(() => {
        if (!hasOpenModal()) hotkeyHintStrip?.classList.remove("hidden");
      }, 220);
    }
  } else if (e.key !== "Control") {
    hideHotkeyHint();
  }

  if (e.key === "Escape") {
    closeTabContextMenu();
    commandsMenu?.classList.add("hidden");
    if (document.activeElement !== getVncCanvas()) {
      closeTopModal();
    }
    return;
  }

  if (e.code === "F5" || ((e.ctrlKey || e.metaKey) && e.code === "KeyR")) {
    e.preventDefault();
  }

  const inInput = e.target && (e.target as HTMLElement).matches && (e.target as HTMLElement).matches("input, textarea, select");
  if (inInput || hasOpenModal() || document.activeElement === getVncCanvas()) {
    return;
  }

  if (e.code === "F5") {
    triggerToolbarAction("refresh");
    return;
  }
  if (e.code === "F6") {
    e.preventDefault();
    triggerToolbarAction("db");
    return;
  }
  if (e.code === "F7") {
    e.preventDefault();
    triggerToolbarAction("keyboard");
    return;
  }
  if (e.code === "F8") {
    e.preventDefault();
    triggerToolbarAction("commands");
    return;
  }

  if (e.ctrlKey && !e.altKey) {
    if (e.code === "Tab") {
      e.preventDefault();
      cycleCashTab(e.shiftKey ? -1 : 1);
      return;
    }
    if (e.code === "KeyT") {
      e.preventDefault();
      document.getElementById("addTabBtn")?.click();
      return;
    }
    if (e.code === "KeyS") {
      e.preventDefault();
      triggerToolbarAction("ssh");
      return;
    }
    if (e.code === "KeyW") {
      e.preventDefault();
      triggerToolbarAction("files");
      return;
    }
    if (e.code === "KeyD") {
      e.preventDefault();
      triggerToolbarAction("db");
      return;
    }
    if (e.code === "KeyV" && !e.shiftKey) {
      e.preventDefault();
      triggerToolbarAction("vnc");
      return;
    }
    if (e.code === "KeyL") {
      e.preventDefault();
      triggerToolbarAction("logs");
      return;
    }
    if (e.code === "KeyR") {
      e.preventDefault();
      triggerToolbarAction(e.shiftKey ? "reboot" : "restart");
      return;
    }
  }
});

document.addEventListener("keyup", (e) => {
  if (e.key === "Control") hideHotkeyHint();
});
window.addEventListener("blur", hideHotkeyHint);

document.getElementById("emptyAddCashBtn")?.addEventListener("click", () => {
  document.getElementById("addTabBtn")?.click();
});
// __CC_MAIN_PART5__

// ── Конструктор команд ────────────────────────────────────────────

const cmdEditorModal = document.getElementById("cmdEditorModal") as HTMLElement;
const cmdEdList = document.getElementById("cmdEdList")!;
const cmdEdId = document.getElementById("cmdEdId") as HTMLInputElement;
const cmdEdName = document.getElementById("cmdEdName") as HTMLInputElement;
const cmdEdDesc = document.getElementById("cmdEdDesc") as HTMLInputElement;
const cmdEdConfirm = document.getElementById("cmdEdConfirm") as HTMLInputElement;
const cmdEdSteps = document.getElementById("cmdEdSteps") as HTMLTextAreaElement;
const cmdEdHint = document.getElementById("cmdEdHint")!;
const cmdEdSaveBtn = document.getElementById("cmdEdSaveBtn") as HTMLButtonElement;
const cmdEdDelBtn = document.getElementById("cmdEdDelBtn") as HTMLButtonElement;

let cmdEdItems: UserCommand[] = [];
let cmdEdActiveId: string | null = null;

function fillCmdEditorForm(item: UserCommand | null): void {
  cmdEdActiveId = item ? item.id : null;
  cmdEdId.value = item ? item.id : "new_command.toml";
  cmdEdName.value = item ? item.name || "" : "";
  cmdEdDesc.value = item ? item.description : "";
  cmdEdConfirm.checked = Boolean(item && item.requires_confirmation);
  cmdEdSteps.value = item ? (item.steps || []).join("\n") : "";
  const ro = Boolean(item && item.builtin);
  cmdEdId.disabled = ro;
  cmdEdName.disabled = ro;
  cmdEdDesc.disabled = ro;
  cmdEdConfirm.disabled = ro;
  cmdEdSteps.disabled = ro;
  cmdEdSaveBtn.disabled = ro;
  cmdEdDelBtn.disabled = ro || !item;
  cmdEdHint.textContent = ro
    ? "Встроенная команда (_builtin_*) — только чтение."
    : "Сохраняется в формате .toml в папке commands/.";
}

function renderCmdEditorList(): void {
  cmdEdList.innerHTML = "";
  cmdEdItems.forEach((item) => {
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = "help-tree-item" + (item.id === cmdEdActiveId ? " active" : "");
    btn.textContent = item.name || item.id;
    btn.title = item.id;
    btn.onclick = () => {
      fillCmdEditorForm(item);
      renderCmdEditorList();
    };
    cmdEdList.appendChild(btn);
  });
}

export async function openCommandEditor(selectId: string | null = null): Promise<void> {
  if (!canInvoke()) return;
  try {
    cmdEdItems = await invokeCmd("cmd_list_files");
    const target = (selectId && cmdEdItems.find((x) => x.id === selectId)) || cmdEdItems[0] || null;
    fillCmdEditorForm(target);
    renderCmdEditorList();
    cmdEditorModal.classList.remove("hidden");
  } catch (e) {
    setStatus(`Конструктор команд: ${e}`);
  }
}

document.getElementById("cmdEdNewBtn")!.onclick = () => {
  fillCmdEditorForm(null);
  renderCmdEditorList();
  cmdEdId.focus();
};

cmdEdDelBtn.onclick = async () => {
  if (!canInvoke() || !cmdEdActiveId) return;
  if (!confirm(`Удалить команду "${cmdEdActiveId}"?`)) return;
  try {
    await invokeCmd("cmd_delete_file", { id: cmdEdActiveId });
    setStatus(`Команда ${cmdEdActiveId} удалена`);
    await openCommandEditor();
  } catch (e) {
    cmdEdHint.textContent = String(e);
  }
};

cmdEdSaveBtn.onclick = async () => {
  if (!canInvoke()) return;
  const steps = cmdEdSteps.value.split(/\r?\n/).map((s) => s.trim()).filter(Boolean);
  try {
    const savedName = await invokeCmd("cmd_save_file", {
      cmd: {
        id: cmdEdId.value.trim(),
        name: cmdEdName.value.trim(),
        description: cmdEdDesc.value.trim(),
        requires_confirmation: cmdEdConfirm.checked,
        steps,
      },
    });
    setStatus(`Команда ${savedName} сохранена`);
    await openCommandEditor(savedName);
  } catch (e) {
    cmdEdHint.textContent = String(e);
  }
};

document.getElementById("cmdEdOpenDirBtn")!.onclick = () => {
  if (canInvoke()) invokeCmd("open_commands_folder").catch((e) => setStatus(String(e)));
};
document.getElementById("cmdEdCloseBtn")!.onclick = () => cmdEditorModal.classList.add("hidden");
document.getElementById("cmdEdCancelBtn")!.onclick = () => cmdEditorModal.classList.add("hidden");

// ── Просмотр логов ────────────────────────────────────────────────

const logsViewerModal = document.getElementById("logsViewerModal") as HTMLElement;
const lvFileSelect = document.getElementById("lvFileSelect") as HTMLSelectElement;
const lvLevelSelect = document.getElementById("lvLevelSelect") as HTMLSelectElement;
const lvSearchInput = document.getElementById("lvSearchInput") as HTMLInputElement;
const lvContent = document.getElementById("lvContent")!;

let lvKind = "app";
let lvRawText = "";

function renderLogsContent(): void {
  const lvl = lvLevelSelect.value;
  const q = lvSearchInput.value.trim().toLowerCase();
  const lines = lvRawText ? lvRawText.split(/\r?\n/) : [];
  lvContent.innerHTML = "";
  const frag = document.createDocumentFragment();
  let shown = 0;

  for (const line of lines) {
    if (!line) continue;
    if (lvl !== "ALL" && !line.includes(`| ${lvl} |`)) continue;
    if (q && !line.toLowerCase().includes(q)) continue;
    const div = document.createElement("div");
    div.className = "lv-line";
    if (line.includes("| ERROR |")) div.classList.add("err");
    else if (line.includes("| WARNING |")) div.classList.add("warn");
    div.textContent = line;
    frag.appendChild(div);
    shown += 1;
  }

  if (shown === 0) {
    const empty = document.createElement("div");
    empty.className = "lv-line";
    empty.style.color = "var(--text-secondary)";
    empty.textContent = "Записей не найдено.";
    frag.appendChild(empty);
  }
  lvContent.appendChild(frag);
  lvContent.scrollTop = lvContent.scrollHeight;
}

async function loadSelectedLogFile(): Promise<void> {
  const file = lvFileSelect.value;
  if (!canInvoke() || !file) {
    lvRawText = "";
    renderLogsContent();
    return;
  }
  try {
    lvRawText = await invokeCmd("app_logs_read", { fileName: file });
    renderLogsContent();
  } catch (e) {
    lvRawText = `Ошибка чтения: ${e}`;
    renderLogsContent();
  }
}

async function refreshLogsFileList(): Promise<void> {
  if (!canInvoke()) return;
  try {
    const files = await invokeCmd("app_logs_list", { kind: lvKind });
    lvFileSelect.innerHTML = "";
    if (!files || files.length === 0) {
      const opt = document.createElement("option");
      opt.value = "";
      opt.textContent = "Нет файлов логов";
      lvFileSelect.appendChild(opt);
      lvRawText = "";
      renderLogsContent();
      return;
    }
    files.forEach((f) => {
      const opt = document.createElement("option");
      opt.value = f;
      opt.textContent = f;
      lvFileSelect.appendChild(opt);
    });
    await loadSelectedLogFile();
  } catch (e) {
    lvRawText = `Ошибка списка логов: ${e}`;
    renderLogsContent();
  }
}

export async function openLogsViewer(): Promise<void> {
  logsViewerModal.classList.remove("hidden");
  await refreshLogsFileList();
}

document.querySelectorAll(".lv-tab").forEach((btn) => {
  (btn as HTMLElement).onclick = async () => {
    document.querySelectorAll(".lv-tab").forEach((b) => b.classList.remove("active"));
    btn.classList.add("active");
    lvKind = (btn as HTMLElement).dataset.lkind || "app";
    await refreshLogsFileList();
  };
});

lvFileSelect.onchange = () => loadSelectedLogFile();
lvLevelSelect.onchange = () => renderLogsContent();
lvSearchInput.oninput = () => renderLogsContent();
document.getElementById("lvRefreshBtn")!.onclick = () => loadSelectedLogFile();

document.getElementById("lvCopyBtn")!.onclick = async () => {
  const lines = Array.from(lvContent.querySelectorAll(".lv-line")).map((el) => el.textContent);
  if (lines.length === 0) return;
  try {
    await navigator.clipboard.writeText(lines.join("\n"));
    setStatus(`Скопировано строк лога: ${lines.length}`);
  } catch (e) {
    setStatus(`Ошибка копирования лога: ${e}`);
  }
};
document.getElementById("lvOpenDirBtn")!.onclick = () => {
  if (canInvoke()) invokeCmd("open_app_logs_folder").catch((e) => setStatus(String(e)));
};
document.getElementById("logsViewCloseBtn")!.onclick = () => logsViewerModal.classList.add("hidden");
// __CC_MAIN_PART6__

// ── Мастер настройки ──────────────────────────────────────────────

const setupWizardModal = document.getElementById("setupWizardModal") as HTMLElement;
const wizSshLogin = document.getElementById("wizSshLogin") as HTMLInputElement;
const wizSshPort = document.getElementById("wizSshPort") as HTMLInputElement;
const wizSshPasswords = document.getElementById("wizSshPasswords") as HTMLTextAreaElement;
const wizDbLogin = document.getElementById("wizDbLogin") as HTMLInputElement;
const wizDbPort = document.getElementById("wizDbPort") as HTMLInputElement;
const wizDbPasswords = document.getElementById("wizDbPasswords") as HTMLTextAreaElement;
const wizSshPath = document.getElementById("wizSshPath") as HTMLInputElement;
const wizVncPath = document.getElementById("wizVncPath") as HTMLInputElement;
const wizWinscpPath = document.getElementById("wizWinscpPath") as HTMLInputElement;
const wizDbPath = document.getElementById("wizDbPath") as HTMLInputElement;
const wizSoftStatus = document.getElementById("wizSoftStatus")!;
const wizTestIp = document.getElementById("wizTestIp") as HTMLInputElement;
const wizTestResult = document.getElementById("wizTestResult")!;

bindIpCommaFix(wizTestIp);
let wizCachedCfg: FullSettings | null = null;

export async function openSetupWizard(prefetchedCfg: FullSettings | null = null): Promise<void> {
  let cfg = prefetchedCfg;
  if (!cfg && canInvoke()) {
    try {
      cfg = await invokeCmd("get_full_settings");
    } catch {
      cfg = null;
    }
  }
  wizCachedCfg = cfg || {};
  const pr = wizCachedCfg.programs || {};
  wizSshLogin.value = wizCachedCfg.ssh_login || "tc";
  wizSshPort.value = String(wizCachedCfg.ssh_port || 22);
  wizSshPasswords.value = (wizCachedCfg.ssh_passwords || []).join("\n");
  wizDbLogin.value = wizCachedCfg.db_login || "postgres";
  wizDbPort.value = String(wizCachedCfg.db_port || 5432);
  wizDbPasswords.value = (wizCachedCfg.db_passwords || []).join("\n");
  wizSshPath.value = pr.ssh_client_path || "";
  wizVncPath.value = pr.vnc_client_path || "";
  wizWinscpPath.value = pr.winscp_path || "";
  wizDbPath.value = pr.db_client_path || "";
  wizSoftStatus.textContent = "";
  wizTestIp.value = "";
  wizTestResult.textContent = "Если указать IP, при нажатии «Настроить» касса сразу откроется во вкладке.";
  setupWizardModal.classList.remove("hidden");
}

async function skipOrCloseWizard(): Promise<void> {
  setupWizardModal.classList.add("hidden");
  if (canInvoke()) {
    await invokeCmd("mark_wizard_completed").catch(() => {});
  }
  setStatus("Мастер пропущен — параметры можно изменить в Настройках");
}

async function finishWizard(): Promise<void> {
  const splitLines = (txt: string): string[] => txt.split(/\r?\n/).map((s) => s.trim()).filter(Boolean);
  if (canInvoke()) {
    const prevPr = (wizCachedCfg && wizCachedCfg.programs) || {};
    try {
      await invokeCmd("save_full_settings", {
        settings: {
          ssh_login: wizSshLogin.value || "tc",
          ssh_port: Number(wizSshPort.value) || 22,
          ssh_passwords: splitLines(wizSshPasswords.value),
          db_login: wizDbLogin.value || "postgres",
          db_port: Number(wizDbPort.value) || 5432,
          db_passwords: splitLines(wizDbPasswords.value),
          timeout: wizCachedCfg?.timeout || 15,
          connect_timeout: wizCachedCfg?.connect_timeout || 5,
          programs: {
            ssh_client_path: wizSshPath.value.trim(),
            vnc_client_path: wizVncPath.value.trim(),
            winscp_path: wizWinscpPath.value.trim(),
            db_client_path: wizDbPath.value.trim(),
            db_args_template: prevPr.db_args_template || "-h {host} -p {db_port} -U {db_login}",
            file_manager_start_dir: prevPr.file_manager_start_dir || "/",
            vnc_start_mode: prevPr.vnc_start_mode || "window",
            vnc_default_depth: prevPr.vnc_default_depth || 8,
            vnc_ssh_tunnel: !!(prevPr.vnc_ssh_tunnel),
          },
        } as FullSettings,
      });
      await invokeCmd("mark_wizard_completed");
      setStatus("Настройки мастера сохранены");
    } catch (e) {
      setStatus(`Ошибка сохранения мастера: ${e}`);
    }
  }
  setupWizardModal.classList.add("hidden");
  const ip = normalizeIp(wizTestIp.value);
  if (ip) {
    addTab(ip);
  }
}

document.getElementById("wizCloseX")!.onclick = skipOrCloseWizard;
document.getElementById("wizSkipBtn")!.onclick = skipOrCloseWizard;
document.getElementById("wizNextBtn")!.onclick = finishWizard;

document.querySelectorAll(".wiz-browse").forEach((btn) => {
  (btn as HTMLElement).onclick = async () => {
    if (!canInvoke()) return;
    const picked = await invokeCmd("browse_executable_file").catch(() => null);
    if (picked) {
      const inp = document.getElementById((btn as HTMLElement).dataset.target || "") as HTMLInputElement | null;
      if (inp) inp.value = picked;
    }
  };
});

document.getElementById("wizAutoFindBtn")!.onclick = async () => {
  if (!canInvoke()) return;
  try {
    const res = await invokeCmd("auto_find_soft");
    if (res.ssh_client_path && !wizSshPath.value.trim()) wizSshPath.value = res.ssh_client_path;
    if (res.vnc_client_path && !wizVncPath.value.trim()) wizVncPath.value = res.vnc_client_path;
    if (res.winscp_path && !wizWinscpPath.value.trim()) wizWinscpPath.value = res.winscp_path;
    if (res.db_client_path && !wizDbPath.value.trim()) wizDbPath.value = res.db_client_path;
    wizSoftStatus.textContent = res.found_count > 0
      ? `Найдено программ в soft/: ${res.found_count}`
      : `В папке ${res.soft_dir} подходящие exe не найдены.`;
  } catch (e) {
    wizSoftStatus.textContent = String(e);
  }
};

document.getElementById("wizTestBtn")!.onclick = async () => {
  const ip = normalizeIp(wizTestIp.value);
  if (!ip || !canInvoke()) return;
  const splitLines = (txt: string): string[] => txt.split(/\r?\n/).map((s) => s.trim()).filter(Boolean);
  wizTestResult.textContent = `Подключение к ${ip}...`;
  try {
    const prevPr = (wizCachedCfg && wizCachedCfg.programs) || {};
    await invokeCmd("save_full_settings", {
      settings: {
        ssh_login: wizSshLogin.value || "tc",
        ssh_port: Number(wizSshPort.value) || 22,
        ssh_passwords: splitLines(wizSshPasswords.value),
        db_login: wizDbLogin.value || "postgres",
        db_port: Number(wizDbPort.value) || 5432,
        db_passwords: splitLines(wizDbPasswords.value),
        timeout: wizCachedCfg?.timeout || 15,
        connect_timeout: wizCachedCfg?.connect_timeout || 5,
        programs: {
          ssh_client_path: wizSshPath.value.trim(),
          vnc_client_path: wizVncPath.value.trim(),
          winscp_path: wizWinscpPath.value.trim(),
          db_client_path: wizDbPath.value.trim(),
          db_args_template: prevPr.db_args_template || "-h {host} -p {db_port} -U {db_login}",
          file_manager_start_dir: prevPr.file_manager_start_dir || "/",
          vnc_start_mode: prevPr.vnc_start_mode || "window",
          vnc_default_depth: prevPr.vnc_default_depth || 8,
          vnc_ssh_tunnel: !!(prevPr.vnc_ssh_tunnel),
        },
      } as FullSettings,
    });
    const info = await invokeCmd("collect_cash_info", { ip });
    wizTestResult.textContent = info.online
      ? `Успешно: ${ip} онлайн (${info.status_text || "данные получены"})`
      : `Нет подключения: ${info.status_text || "ошибка"}`;
  } catch (e) {
    wizTestResult.textContent = `Ошибка: ${e}`;
  }
};

document.getElementById("btnRunWizard")?.addEventListener("click", () => {
  settingsModal.classList.add("hidden");
  openSetupWizard();
});

// legacy-экспорты (использовались внутри монолита)
export { openVirtualKeyboard, openSshTerminal, mountStandaloneTerminal, mountStandaloneKeyboard, mountStandaloneVnc };
export { renderTabs, renderWorkspace };

export async function bootstrap(): Promise<void> {
  await initThemeRuntime();
  updateAnimationsRowVisibility();

  if (canInvoke()) {
    try {
      const cfg = await invokeCmd("get_full_settings");
      if (cfg.settings_warning) {
        setStatus(`Предупреждение: ${cfg.settings_warning}`);
      }
      if (!cfg.wizard_completed && (!cfg.ssh_passwords || cfg.ssh_passwords.length === 0)) {
        setStatus("Первый запуск: мастер настройки (можно пропустить)");
        openSetupWizard(cfg);
      }
      const saved = await invokeCmd("load_sessions");
      if (Array.isArray(saved) && saved.length > 0) {
        state.tabs = saved;
        state.activeIp = saved[0];
      }
    } catch (e) {
      setStatus(`Инициализация: ${e}`);
    }
    try {
      const info = await invokeCmd("get_app_info");
      if (info && info.version) document.title = `CashControl ${info.version}`;
    } catch {
      // версия недоступна
    }
  }
  renderTabs();
  if (state.activeIp) {
    refreshCashInfo(state.activeIp);
  }
}
