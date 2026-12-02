const invoke = window.__TAURI__?.core?.invoke;

// Отключаем стандартное контекстное меню браузера по ПКМ
document.addEventListener("contextmenu", (e) => e.preventDefault());

const state = {
  tabs: [],
  activeIp: null,
  depth: 8,
  logs: [],
  tabStatus: {}, // ip -> "online" | "offline" | "connecting"
  tabSections: {}, // ip -> UiSectionDto[]
  vncConnected: {}, // ip -> boolean
  vncViewOnly: {}, // ip -> boolean
};

const tabsList = document.getElementById("tabsList");
const emptyState = document.getElementById("emptyState");
const sessionSplit = document.getElementById("sessionSplit");
const infoCards = document.getElementById("infoCards");
const statusMessage = document.getElementById("statusMessage");
const statusProgress = document.getElementById("statusProgress");
const statusProgressFill = document.getElementById("statusProgressFill");
const statusPct = document.getElementById("statusPct");

if (window.__TAURI__?.event?.listen) {
  window.__TAURI__.event.listen("logs-progress", (ev) => {
    const p = ev?.payload;
    if (!p) return;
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
}
const statusLog = document.getElementById("statusLog");
const statusArrow = document.getElementById("statusArrow");
const vncOverlayText = document.getElementById("vncOverlayText");
const vncScreen = document.getElementById("vncScreen");
const vncCanvas = document.getElementById("vncCanvas");
const vncCtx = vncCanvas.getContext("2d");
const btnVncConnect = document.getElementById("btnVncConnect");

const addCashModal = document.getElementById("addCashModal");
const modalIpInput = document.getElementById("modalIpInput");

function normalizeIp(v) {
  return String(v || "").trim().replace(/,/g, ".");
}

function bindIpCommaFix(el) {
  if (!el) return;
  el.addEventListener("input", () => {
    if (!el.value.includes(",")) return;
    const s = el.selectionStart;
    const e = el.selectionEnd;
    el.value = el.value.replace(/,/g, ".");
    if (s !== null && e !== null) el.setSelectionRange(s, e);
  });
}
bindIpCommaFix(modalIpInput);

const settingsModal = document.getElementById("settingsModal");
const themeSelect = document.getElementById("themeSelect");
const cfgAnimationsToggle = document.getElementById("cfgAnimationsToggle");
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
const cfgSshLogin = document.getElementById("cfgSshLogin");
const cfgSshPort = document.getElementById("cfgSshPort");
const cfgSshPasswords = document.getElementById("cfgSshPasswords");

const statusLogWrap = document.getElementById("statusLogWrap");
const statusCountBadge = document.getElementById("statusCountBadge");

function detectStatusLevel(msg) {
  const low = String(msg || "").toLowerCase();
  if (low.includes("ошибка") || low.includes("не удалось") || low.includes("error") || low.includes("отклон")) {
    return "is-error";
  }
  if (low.includes("предупрежд") || low.includes("отключ") || low.includes("warn") || low.includes("ожидает")) {
    return "is-warn";
  }
  return "";
}

function renderStatusLog() {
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

function setStatus(msg) {
  if (invoke && msg) {
    const low = String(msg).toLowerCase();
    const lvl = low.includes("ошиб") || low.includes("error") ? "ERROR"
      : low.includes("предуп") || low.includes("warn") ? "WARNING" : "INFO";
    invoke("app_log_write", { kind: "app", level: lvl, msg: String(msg) }).catch(() => {});
  }
  const lvl = detectStatusLevel(msg);
  statusMessage.textContent = msg;
  statusMessage.className = "status-text" + (lvl ? ` ${lvl}` : "");
  const ts = new Date().toLocaleTimeString();
  state.logs.unshift({ line: `[${ts}] ${msg}`, lvl });
  if (state.logs.length > 50) state.logs.pop();
  renderStatusLog();
}

async function persistSessions() {
  if (!invoke) return;
  try {
    await invoke("save_sessions", { ips: state.tabs });
  } catch (e) {
    setStatus(`Ошибка сохранения сессий: ${e}`);
  }
}

function renderTabs() {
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
      e.dataTransfer.effectAllowed = "move";
      e.dataTransfer.setData("text/plain", ip);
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
      e.dataTransfer.dropEffect = "move";
      pill.classList.add("drag-over");
    };
    pill.ondragleave = () => pill.classList.remove("drag-over");
    pill.ondrop = (e) => {
      e.preventDefault();
      pill.classList.remove("drag-over");
      const fromIp = e.dataTransfer.getData("text/plain");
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

    // Подсказка при наведении с типом кассы и ОС
    const secs = state.tabSections[ip] || [];
    const meta = extractCashMeta({ sections: secs });
    const osRow = secs
      .flatMap((s) => s.rows || [])
      .find((r) => (r.k || "").toLowerCase() === "ос");
    const tipParts = [ip];
    if (meta.cashType) tipParts.push(meta.cashType);
    if (osRow?.v) tipParts.push(osRow.v);
    pill.title = tipParts.join(" · ");

    // Индикатор активного VNC
    if (state.vncConnected[ip]) {
      const vncBadge = document.createElement("span");
      vncBadge.className = "tab-vnc-badge";
      vncBadge.textContent = "VNC";
      vncBadge.title = "Активна VNC-сессия";
      pill.appendChild(vncBadge);
    }

    // Индикатор проблем (если в секции "Проблемы" есть строки)
    const probSec = secs.find((s) => (s.title || "").toLowerCase().includes("проблем"));
    const errCount = (probSec?.rows || []).filter((r) => r.cls === "error").length;
    if (errCount > 0) {
      const probBadge = document.createElement("span");
      probBadge.className = "tab-prob-badge";
      probBadge.textContent = String(errCount);
      probBadge.title = probSec.rows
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
  const tag = (e.target?.tagName || "").toLowerCase();
  const inInput = tag === "input" || tag === "textarea";

  // Ctrl+Tab / Ctrl+Shift+Tab — следующая / предыдущая вкладка
  if (e.ctrlKey && e.key === "Tab" && state.tabs.length > 1) {
    e.preventDefault();
    const cur = state.tabs.indexOf(state.activeIp);
    const step = e.shiftKey ? -1 : 1;
    const next = (cur + step + state.tabs.length) % state.tabs.length;
    selectTab(state.tabs[next]);
    return;
  }

  // Ctrl+1..9 — быстрый переход к вкладке по номеру
  if (e.ctrlKey && !e.altKey && !inInput && e.key >= "1" && e.key <= "9") {
    const idx = Number(e.key) - 1;
    if (idx < state.tabs.length) {
      e.preventDefault();
      selectTab(state.tabs[idx]);
    }
  }
});

const topbarBox = document.getElementById("topbarBox");
const btnToggleToolbar = document.getElementById("btnToggleToolbar");
let userCollapsedToolbar = localStorage.getItem("cc_toolbar_collapsed") === "1";

function syncToolbarState() {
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

function renderWorkspace() {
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
  btnVncConnect.textContent = isVnc ? "Отключить" : "Подключить";

  const vncTile = document.querySelector('.tile-btn[data-action="vnc"]');
  if (vncTile) vncTile.classList.toggle("is-active", isVnc);

  const refTile = document.querySelector('.tile-btn[data-action="refresh"]');
  if (refTile) refTile.classList.toggle("is-busy", state.tabStatus[state.activeIp] === "connecting");

  const btnShot = document.getElementById("btnVncScreenshot");
  const btnViewOnly = document.getElementById("btnVncViewOnly");
  if (btnShot) btnShot.disabled = !isVnc;
  if (btnViewOnly) btnViewOnly.classList.toggle("is-active", Boolean(state.vncViewOnly[state.activeIp]));

  if (isVnc) {
    vncCanvas.classList.remove("hidden");
    vncOverlayText.classList.add("hidden");
  } else {
    vncCanvas.classList.add("hidden");
    vncOverlayText.classList.remove("hidden");
    vncOverlayText.textContent = `VNC ${state.activeIp} (${state.depth} бит)`;
  }
  renderCards(state.activeIp);
}

function extractCashMeta(data) {
  let cashType = "";
  let kbModel = "";
  if (!data || !Array.isArray(data.sections)) return { cashType, kbModel };
  for (const sec of data.sections) {
    for (const row of sec.rows || []) {
      const k = (row.k || "").toLowerCase();
      if (k === "тип кассы") cashType = (row.v || "").toLowerCase();
      if (k.includes("клавиатур")) kbModel = row.v || "";
    }
  }
  return { cashType, kbModel };
}

function updateKeyboardToolbarState(ip) {
  const kbBtn = document.querySelector('.tile-btn[data-action="keyboard"]');
  if (!kbBtn) return;
  const meta = extractCashMeta({ sections: state.tabSections[ip] || [] });
  const isPos = meta.cashType === "pos";
  kbBtn.disabled = !isPos;
  kbBtn.style.opacity = isPos ? "" : "0.45";
  kbBtn.title = isPos
    ? "Виртуальная клавиатура POS (F7)"
    : `Виртуальная клавиатура только для POS-касс${meta.cashType ? ` (тип: ${meta.cashType})` : " — тип кассы не определён"}`;
}

function loadCollapsedCards() {
  try {
    return JSON.parse(localStorage.getItem("cc_collapsed_cards") || "{}");
  } catch {
    return {};
  }
}

function saveCollapsedCards(map) {
  localStorage.setItem("cc_collapsed_cards", JSON.stringify(map));
}

function renderCards(ip) {
  const sections = state.tabSections[ip] || [    {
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
    line.title = "Нажмите, чтобы скопировать значение";
    line.onclick = async (e) => {
      if (e.target.closest(".fix-btn")) return;
      const val = line.dataset.copy;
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

  infoCards.querySelectorAll(".info-card-head").forEach((head) => {
    head.onclick = () => {
      if (window.getSelection?.().toString()) return;
      const card = head.closest(".info-card");
      if (!card) return;
      const title = card.dataset.cardTitle;
      const collapsed = card.classList.toggle("collapsed");
      const map = loadCollapsedCards();
      if (collapsed) map[title] = true;
      else delete map[title];
      saveCollapsedCards(map);
    };
  });

  infoCards.querySelectorAll(".alias-btn").forEach((btn) => {
    btn.onclick = async () => {
      const key = btn.dataset.akey || btn.dataset.aliasKey;
      const cur = btn.dataset.cur || btn.dataset.aliasVal;
      if (!invoke || !key) return;
      const name = prompt(
        `Название для «${cur}»\n(пусто — сбросить на автоматическое, Отмена — без изменений):`,
        cur
      );
      if (name === null) return;
      try {
        if (name.trim() === "") {
          await invoke("alias_delete", { key });
          setStatus(`${key}: алиас сброшен`);
        } else {
          await invoke("alias_set", { key, name: name.trim() });
          setStatus(`${key}: алиас «${name.trim()}» сохранён`);
        }
        await refreshCashInfo(ip);
      } catch (e) {
        setStatus(`Ошибка: ${e}`);
      }
    };
  });

  infoCards.querySelectorAll(".fix-btn").forEach((btn) => {
    btn.onclick = async (event) => {
      event.stopPropagation();
      const action = btn.dataset.fix;
      if (!invoke || !action) return;
      if (btn.dataset.confirm === "1" && !confirm(`Выполнить «${btn.textContent}» на ${ip}?`)) {
        return;
      }
      setStatus(`${ip}: выполняется ${btn.textContent}...`);
      try {
        const res = await invoke("exec_cash_action", { ip, action });
        setStatus(res);
        await refreshCashInfo(ip);
      } catch (e) {
        setStatus(`Ошибка: ${e}`);
      }
    };
  });

}

async function refreshCashInfo(ip) {
  if (!ip || !invoke) return;
  state.tabStatus[ip] = "connecting";
  renderTabs();
  updateKeyboardToolbarState(ip);
  setStatus(`${ip}: опрос кассы по SSH...`);
  try {
    const resp = await invoke("collect_cash_info", { ip });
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

function selectTab(ip) {
  state.activeIp = ip;
  renderTabs();
  updateKeyboardToolbarState(ip);
  if (!state.tabSections[ip]) {
    refreshCashInfo(ip);
  }
  if (invoke && state.vncConnected[ip]) {
    vncCtx.clearRect(0, 0, vncCanvas.width, vncCanvas.height);
    invoke("vnc_request_full_frame", { ip }).catch(() => {});
    boostVncPoll();
  }
}

function addTab(raw) {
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

function removeTab(ip) {
  if (invoke && state.vncConnected[ip]) {
    invoke("vnc_disconnect", { ip });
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


// ── Контекстное меню вкладки (ПКМ) и переименование IP ──
const tabContextMenu = document.getElementById("tabContextMenu");
const ctxCloseTab = document.getElementById("ctxCloseTab");
const ctxRenameTab = document.getElementById("ctxRenameTab");
const ctxRefreshTab = document.getElementById("ctxRefreshTab");
const ctxCopyIp = document.getElementById("ctxCopyIp");
let ctxTargetIp = null;
let renameTargetIp = null;

function openTabContextMenu(ip, x, y) {
  ctxTargetIp = ip;
  ctxCloseTab.textContent = `Закрыть вкладку  ${ip}`;
  tabContextMenu.style.left = `${x}px`;
  tabContextMenu.style.top = `${y}px`;
  tabContextMenu.classList.remove("hidden");
}

function closeTabContextMenu() {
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

function openRenameModal(oldIp) {
  renameTargetIp = oldIp;
  modalIpInput.value = oldIp;
  addCashModal.querySelector("h3").textContent = "Изменить IP кассы";
  document.getElementById("modalAddOk").textContent = "Сохранить";
  addCashModal.classList.remove("hidden");
  modalIpInput.focus();
  modalIpInput.select();
}

function renameTab(oldIp, rawNew) {
  const newIp = rawNew.trim().replace(/,/g, ".");
  if (!newIp || newIp === oldIp) return;
  const idx = state.tabs.indexOf(oldIp);
  if (idx < 0) return;
  if (state.tabs.includes(newIp)) {
    selectTab(newIp);
    return;
  }
  if (invoke && state.vncConnected[oldIp]) {
    invoke("vnc_disconnect", { ip: oldIp });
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

// ── Модалка добавления / переименования кассы ────────────
document.getElementById("addTabBtn").onclick = () => {
  renameTargetIp = null;
  modalIpInput.value = "";
  addCashModal.querySelector("h3").textContent = "Добавить кассу";
  document.getElementById("modalAddOk").textContent = "Добавить";
  addCashModal.classList.remove("hidden");
  modalIpInput.focus();
};
document.getElementById("modalAddCancel").onclick = () => {
  renameTargetIp = null;
  addCashModal.classList.add("hidden");
};
function submitCashModal() {
  if (renameTargetIp) {
    const old = renameTargetIp;
    renameTargetIp = null;
    renameTab(old, modalIpInput.value);
  } else {
    addTab(modalIpInput.value);
  }
  addCashModal.classList.add("hidden");
}
document.getElementById("modalAddOk").onclick = submitCashModal;
modalIpInput.addEventListener("keydown", (e) => {
  if (e.key === "Enter") {
    submitCashModal();
  } else if (e.key === "Escape") {
    renameTargetIp = null;
    addCashModal.classList.add("hidden");
  }
});

// ── Модалка настроек (4 раздела как в v3) ────────────────
const cfgDbLogin = document.getElementById("cfgDbLogin");
const cfgDbPort = document.getElementById("cfgDbPort");
const cfgDbPasswords = document.getElementById("cfgDbPasswords");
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
const cfgTimeout = document.getElementById("cfgTimeout");
const cfgConnectTimeout = document.getElementById("cfgConnectTimeout");
const cfgSshClientPath = document.getElementById("cfgSshClientPath");
const cfgVncClientPath = document.getElementById("cfgVncClientPath");
const cfgWinscpPath = document.getElementById("cfgWinscpPath");
const cfgDbClientPath = document.getElementById("cfgDbClientPath");
const cfgDbArgs = document.getElementById("cfgDbArgs");
const cfgFmStartDir = document.getElementById("cfgFmStartDir");
const cfgVncMode = document.getElementById("cfgVncMode");
const cfgVncDepth = document.getElementById("cfgVncDepth");
const cfgDataDirLabel = document.getElementById("cfgDataDirLabel");
const softSearchStatus = document.getElementById("softSearchStatus");
const logsActionStatus = document.getElementById("logsActionStatus");

function switchSettingsTab(tabKey) {
  document.querySelectorAll(".settings-nav-btn").forEach((b) => {
    b.classList.toggle("active", b.dataset.stab === tabKey);
  });
  document.querySelectorAll(".settings-page").forEach((p) => {
    p.classList.toggle("hidden", p.dataset.spage !== tabKey);
  });
}

document.querySelectorAll(".settings-nav-btn").forEach((btn) => {
  btn.onclick = () => switchSettingsTab(btn.dataset.stab);
});

async function loadSettingsForm() {
  if (!invoke) return;
  try {
    const cfg = await invoke("get_full_settings");
    cfgSshLogin.value = cfg.ssh_login || "tc";
    cfgSshPort.value = cfg.ssh_port || 22;
    cfgSshPasswords.value = (cfg.ssh_passwords || []).join("\n");
    cfgDbLogin.value = cfg.db_login || "postgres";
    cfgDbPort.value = cfg.db_port || 5432;
    cfgDbPasswords.value = (cfg.db_passwords || []).join("\n");
    cfgTimeout.value = cfg.timeout || 15;
    cfgConnectTimeout.value = cfg.connect_timeout || 5;

    const pr = cfg.programs || {};
    cfgSshClientPath.value = pr.ssh_client_path || "";
    cfgVncClientPath.value = pr.vnc_client_path || "";
    cfgWinscpPath.value = pr.winscp_path || "";
    cfgDbClientPath.value = pr.db_client_path || "";
    cfgDbArgs.value = pr.db_args_template || "-h {host} -p {db_port} -U {db_login}";
    cfgFmStartDir.value = pr.file_manager_start_dir || "/home/tc/storage/crystal-cash";
    cfgVncMode.value = pr.vnc_start_mode || "window";
    cfgVncDepth.value = String(pr.vnc_default_depth || 8);
    if (cfgDataDirLabel) cfgDataDirLabel.textContent = cfg.data_dir || "data";
  } catch (e) {
    setStatus(`Чтение настроек: ${e}`);
  }
}

async function saveSettingsForm(closeAfter) {
  if (!invoke) {
    if (closeAfter) settingsModal.classList.add("hidden");
    return;
  }
  const splitLines = (txt) =>
    txt.split(/\r?\n/).map((s) => s.trim()).filter(Boolean);
  try {
    await invoke("save_full_settings", {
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
          file_manager_start_dir: cfgFmStartDir.value.trim() || "/home/tc/storage/crystal-cash",
          vnc_start_mode: cfgVncMode.value || "window",
          vnc_default_depth: Number(cfgVncDepth.value) || 8,
        },
      },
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

document.getElementById("btnSettings").onclick = async () => {
  await loadSettingsForm();
  switchSettingsTab("conn");
  settingsModal.classList.remove("hidden");
};
document.getElementById("modalSettingsCancel").onclick = () => settingsModal.classList.add("hidden");
document.getElementById("modalSettingsX").onclick = () => settingsModal.classList.add("hidden");
document.getElementById("modalSettingsApply").onclick = () => saveSettingsForm(false);
document.getElementById("modalSettingsClose").onclick = () => saveSettingsForm(true);

document.querySelectorAll(".prog-browse").forEach((btn) => {
  btn.onclick = async () => {
    if (!invoke) return;
    try {
      const picked = await invoke("browse_executable_file");
      if (picked) {
        const inp = document.getElementById(btn.dataset.target);
        if (inp) inp.value = picked;
      }
    } catch (e) {
      softSearchStatus.textContent = `Ошибка выбора файла: ${e}`;
    }
  };
});

document.getElementById("btnAutoFindSoft").onclick = async () => {
  if (!invoke) return;
  try {
    const res = await invoke("auto_find_soft");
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

document.getElementById("btnOpenSoftDir").onclick = async () => {
  if (invoke) await invoke("open_soft_folder").catch((e) => setStatus(String(e)));
};
document.getElementById("btnOpenLogsDir").onclick = async () => {
  if (invoke) {
    const msg = await invoke("open_logs_folder").catch((e) => String(e));
    logsActionStatus.textContent = msg;
  }
};
document.getElementById("btnClearLogsDir").onclick = async () => {
  if (!invoke || !confirm("Удалить все файлы из папок логов?")) return;
  try {
    const cnt = await invoke("clear_logs_dir");
    logsActionStatus.textContent = `Удалено файлов: ${cnt}`;
  } catch (e) {
    logsActionStatus.textContent = `Ошибка очистки: ${e}`;
  }
};

const btnQuickTheme = document.getElementById("btnQuickTheme");
const themeQuickMenu = document.getElementById("themeQuickMenu");
const themeIconSun = document.getElementById("themeIconSun");
const themeIconMoon = document.getElementById("themeIconMoon");

const BUILTIN_THEMES = [
  { id: "light", label: "Светлая", base: "light", is_light: true, tokens: {} },
  { id: "dark", label: "Тёмная", base: "dark", is_light: false, tokens: {} },
  { id: "vice-light", label: "Vice City Sunset", base: "vice-light", is_light: true, tokens: {} },
  { id: "vice-dark", label: "Vice City Midnight", base: "vice-dark", is_light: false, tokens: {} },
];

let allThemes = [...BUILTIN_THEMES];
let appliedTokenKeys = [];

function rebuildThemeSelect() {
  if (!themeSelect) return;
  const prev = localStorage.getItem("cc_theme") || themeSelect.value || "vice-light";
  themeSelect.innerHTML = "";
  for (const t of allThemes) {
    const opt = document.createElement("option");
    opt.value = t.id;
    opt.textContent = t.label;
    themeSelect.appendChild(opt);
  }
  themeSelect.value = allThemes.some((t) => t.id === prev) ? prev : "vice-light";
}

function applyTheme(themeId) {
  const rootStyle = document.documentElement.style;
  for (const k of appliedTokenKeys) {
    rootStyle.removeProperty(k);
  }
  appliedTokenKeys = [];

  const found = allThemes.find((t) => t.id === themeId) || allThemes[0];
  const base = found.base || (found.is_light ? "light" : "dark");
  document.documentElement.setAttribute("data-theme", base);

  for (const [k, v] of Object.entries(found.tokens || {})) {
    if (k.startsWith("--") && typeof v === "string") {
      rootStyle.setProperty(k, v);
      appliedTokenKeys.push(k);
    }
  }

  localStorage.setItem("cc_theme", found.id);
  if (themeSelect) themeSelect.value = found.id;
  updateQuickThemeIcon(found.is_light ? "light" : "dark");
  updateAnimationsRowVisibility();
  try {
    window.__TAURI__?.event?.emit?.("cc-theme-changed", {
      theme: found.id,
      base,
      tokens: found.tokens || {},
    });
  } catch {}
}

async function loadAllThemes() {
  const map = new Map(BUILTIN_THEMES.map((t) => [t.id, { ...t }]));
  if (invoke) {
    try {
      const custom = await invoke("list_custom_themes");
      if (Array.isArray(custom)) {
        for (const ct of custom) {
          const prev = map.get(ct.id);
          map.set(ct.id, {
            id: ct.id,
            label: ct.name,
            base: ct.base || prev?.base || (ct.is_light ? "light" : "dark"),
            is_light: Boolean(ct.is_light),
            tokens: { ...(prev?.tokens || {}), ...(ct.tokens || {}) },
          });
        }
      }
    } catch {}
  }
  allThemes = Array.from(map.values());
  rebuildThemeSelect();
}

function updateQuickThemeIcon(theme) {
  const isDark = theme === "dark" || theme === "vice-dark";
  themeIconSun?.classList.toggle("hidden", isDark);
  themeIconMoon?.classList.toggle("hidden", !isDark);
}

function updateAnimationsRowVisibility() {
  const row = document.getElementById("cfgAnimationsRow");
  if (!row) return;
  const theme = document.documentElement.getAttribute("data-theme") || "light";
  row.hidden = !theme.startsWith("vice");
}

themeSelect.onchange = () => applyTheme(themeSelect.value);

btnQuickTheme.onclick = () => {
  const cur = localStorage.getItem("cc_theme") || "vice-light";
  const next =
    cur === "vice-light" ? "vice-dark"
    : cur === "vice-dark" ? "vice-light"
    : cur === "light" ? "dark"
    : cur === "dark" ? "light"
    : allThemes.find((t) => t.id === cur)?.is_light ? "dark" : "light";
  applyTheme(next);
};

btnQuickTheme.oncontextmenu = (e) => {
  e.preventDefault();
  e.stopPropagation();
  const cur = document.documentElement.getAttribute("data-theme") || "vice-light";
  themeQuickMenu.innerHTML = "";
  for (const t of allThemes) {
    const item = document.createElement("button");
    item.className = "ctx-item ctx-item-row";
    item.innerHTML = `<span>${t.label}</span><span>${t.id === cur ? "●" : ""}</span>`;
    item.onclick = (ev) => {
      ev.stopPropagation();
      themeQuickMenu.classList.add("hidden");
      applyTheme(t.id);
    };
    themeQuickMenu.appendChild(item);
  }
  const rect = btnQuickTheme.getBoundingClientRect();
  themeQuickMenu.style.left = `${rect.right + 6}px`;
  themeQuickMenu.style.top = `${Math.max(8, rect.bottom - 128)}px`;
  themeQuickMenu.classList.remove("hidden");
};

document.addEventListener("click", () => themeQuickMenu?.classList.add("hidden"));
document.addEventListener("keydown", (e) => {
  if (e.key === "Escape") themeQuickMenu?.classList.add("hidden");
});

// ── VNC: адаптивный поллинг буфера (патчи или полный кадр) ─
function applyVncFrameBuffer(canvas, ctx, buf) {
  if (!buf || buf.byteLength < 5) return false;
  const view = new DataView(buf);
  const mode = view.getUint8(0);
  const w = view.getUint16(1, true);
  const h = view.getUint16(3, true);
  if (!w || !h) return false;
  if (canvas.width !== w || canvas.height !== h) {
    canvas.width = w;
    canvas.height = h;
    if (mode === 1) {
      return false;
    }
  }
  if (mode === 0) {
    if (buf.byteLength !== 5 + w * h * 4) return false;
    ctx.putImageData(new ImageData(new Uint8ClampedArray(buf, 5), w, h), 0, 0);
    return true;
  }
  if (mode === 1 && buf.byteLength >= 7) {
    const count = view.getUint16(5, true);
    let off = 7;
    for (let i = 0; i < count; i++) {
      if (off + 8 > buf.byteLength) break;
      const px = view.getUint16(off, true);
      const py = view.getUint16(off + 2, true);
      const pw = view.getUint16(off + 4, true);
      const ph = view.getUint16(off + 6, true);
      off += 8;
      const len = pw * ph * 4;
      if (off + len > buf.byteLength) break;
      if (pw > 0 && ph > 0) {
        ctx.putImageData(new ImageData(new Uint8ClampedArray(buf, off, len), pw, ph), px, py);
      }
      off += len;
    }
    return true;
  }
  return false;
}

let vncPollBusy = false;
let vncIdleStreak = 0;
let vncLastPollTs = 0;
let vncStateTick = 0;

function boostVncPoll() {
  vncIdleStreak = 0;
}

async function vncRafLoop(ts) {
  requestAnimationFrame(vncRafLoop);
  const ip = state.activeIp;
  if (!invoke || !ip || !state.vncConnected[ip] || vncPollBusy) return;
  const minDelay = vncIdleStreak < 4 ? 16 : vncIdleStreak < 12 ? 40 : 80;
  if (ts - vncLastPollTs < minDelay) return;

  vncPollBusy = true;
  vncLastPollTs = ts;
  try {
    if (++vncStateTick % 15 === 0) {
      const st = await invoke("vnc_poll_state", { ip });
      if (st?.closed) {
        state.vncConnected[ip] = false;
        renderTabs();
        setStatus(st.error ? `${ip}: VNC ошибка (${st.error})` : `${ip}: VNC отключён`);
        return;
      }
    }
    const buf = await invoke("vnc_poll_frame", { ip });
    if (applyVncFrameBuffer(vncCanvas, vncCtx, buf)) {
      vncIdleStreak = 0;
    } else {
      vncIdleStreak++;
      if (buf && buf.byteLength >= 7 && new DataView(buf).getUint8(0) === 1) {
        invoke("vnc_request_full_frame", { ip }).catch(() => {});
      }
    }
  } catch (_e) {
    // игнорируем одиночный сбой тика поллинга
  } finally {
    vncPollBusy = false;
  }
}
requestAnimationFrame(vncRafLoop);

function canvasToFbCoords(e) {
  const rect = vncCanvas.getBoundingClientRect();
  if (!rect.width || !rect.height || !vncCanvas.width || !vncCanvas.height) {
    return { x: 0, y: 0 };
  }
  const scale = Math.min(rect.width / vncCanvas.width, rect.height / vncCanvas.height);
  const drawnW = vncCanvas.width * scale;
  const drawnH = vncCanvas.height * scale;
  const offX = (rect.width - drawnW) / 2;
  const offY = (rect.height - drawnH) / 2;
  const rx = (e.clientX - rect.left - offX) / scale;
  const ry = (e.clientY - rect.top - offY) / scale;
  return {
    x: Math.max(0, Math.min(vncCanvas.width - 1, Math.round(rx))),
    y: Math.max(0, Math.min(vncCanvas.height - 1, Math.round(ry))),
  };
}

let pointerMask = 0;
function emitPointer(e) {
  if (!invoke || !state.activeIp || !state.vncConnected[state.activeIp]) return;
  if (state.vncViewOnly[state.activeIp]) return;
  const { x, y } = canvasToFbCoords(e);
  invoke("vnc_pointer", { ip: state.activeIp, x, y, mask: pointerMask });
}

vncCanvas.addEventListener("mousedown", (e) => {
  vncCanvas.focus();
  boostVncPoll();
  if (e.button === 0) pointerMask |= 1;
  else if (e.button === 1) pointerMask |= 2;
  else if (e.button === 2) pointerMask |= 4;
  emitPointer(e);
});
vncCanvas.addEventListener("mouseup", (e) => {
  if (e.button === 0) pointerMask &= ~1;
  else if (e.button === 1) pointerMask &= ~2;
  else if (e.button === 2) pointerMask &= ~4;
  emitPointer(e);
});
let lastMoveTs = 0;
vncCanvas.addEventListener("mousemove", (e) => {
  const now = performance.now();
  if (now - lastMoveTs < 16) return;
  lastMoveTs = now;
  boostVncPoll();
  emitPointer(e);
});

vncCanvas.addEventListener("wheel", (e) => {
  if (!invoke || !state.activeIp || !state.vncConnected[state.activeIp]) return;
  if (state.vncViewOnly[state.activeIp]) return;
  e.preventDefault();
  boostVncPoll();
  const { x, y } = canvasToFbCoords(e);
  const wheelBit = e.deltaY < 0 ? 8 : 16;
  invoke("vnc_pointer", { ip: state.activeIp, x, y, mask: pointerMask | wheelBit });
  invoke("vnc_pointer", { ip: state.activeIp, x, y, mask: pointerMask });
}, { passive: false });

const KEYSYM_MAP = {
  Backspace: 0xff08,
  Tab: 0xff09,
  Enter: 0xff0d,
  Escape: 0xff1b,
  Delete: 0xffff,
  Home: 0xff50,
  Left: 0xff51,
  ArrowLeft: 0xff51,
  ArrowUp: 0xff52,
  ArrowRight: 0xff53,
  ArrowDown: 0xff54,
  End: 0xff57,
  Shift: 0xffe1,
  Control: 0xffe3,
  Alt: 0xffe9,
};

function keyToKeysym(e) {
  if (KEYSYM_MAP[e.key]) return KEYSYM_MAP[e.key];
  if (e.key.length === 1) return e.key.charCodeAt(0);
  return 0;
}

vncCanvas.addEventListener("keydown", (e) => {
  if (!invoke || !state.activeIp || !state.vncConnected[state.activeIp]) return;
  if (state.vncViewOnly[state.activeIp]) return;
  boostVncPoll();
  const ks = keyToKeysym(e);
  if (ks) {
    e.preventDefault();
    invoke("vnc_key", { ip: state.activeIp, keysym: ks, down: true });
  }
});
vncCanvas.addEventListener("keyup", (e) => {
  if (!invoke || !state.activeIp || !state.vncConnected[state.activeIp]) return;
  if (state.vncViewOnly[state.activeIp]) return;
  const ks = keyToKeysym(e);
  if (ks) {
    e.preventDefault();
    invoke("vnc_key", { ip: state.activeIp, keysym: ks, down: false });
  }
});

document.querySelectorAll(".depth-btn").forEach((btn) => {
  btn.onclick = () => {
    document.querySelectorAll(".depth-btn").forEach((b) => b.classList.remove("active"));
    btn.classList.add("active");
    state.depth = Number(btn.dataset.depth);
    if (invoke && state.activeIp && state.vncConnected[state.activeIp]) {
      invoke("vnc_set_depth", { ip: state.activeIp, depth: state.depth });
    } else {
      renderWorkspace();
    }
  };
});

btnVncConnect.onclick = async () => {
  const ip = state.activeIp;
  if (!ip || !invoke) return;
  if (state.vncConnected[ip]) {
    await invoke("vnc_disconnect", { ip });
    state.vncConnected[ip] = false;
    renderTabs();
    return;
  }
  setStatus(`${ip}: подключение VNC (${state.depth} бит)...`);
  try {
    await invoke("vnc_connect", { ip, depth: state.depth });
    state.vncConnected[ip] = true;
    renderTabs();
    setStatus(`${ip}: VNC подключён`);
  } catch (e) {
    setStatus(`${ip}: ошибка VNC (${e})`);
  }
};

document.getElementById("btnVncFullscreen").onclick = () => {
  if (!document.fullscreenElement) {
    vncScreen.requestFullscreen?.();
  } else {
    document.exitFullscreen?.();
  }
};

document.getElementById("btnVncViewOnly").onclick = () => {
  const ip = state.activeIp;
  if (!ip) return;
  state.vncViewOnly[ip] = !state.vncViewOnly[ip];
  renderWorkspace();
  setStatus(state.vncViewOnly[ip] ? `${ip}: VNC в режиме «Только просмотр»` : `${ip}: управление VNC включено`);
};

document.getElementById("btnVncScreenshot").onclick = async () => {
  const ip = state.activeIp;
  if (!ip || !state.vncConnected[ip]) return;
  vncCanvas.toBlob(async (blob) => {
    if (!blob) return;
    try {
      await navigator.clipboard.write([new ClipboardItem({ "image/png": blob })]);
      setStatus(`${ip}: скриншот VNC скопирован в буфер обмена`);
    } catch {
      const a = document.createElement("a");
      a.href = URL.createObjectURL(blob);
      a.download = `vnc_${ip}_${Date.now()}.png`;
      a.click();
      URL.revokeObjectURL(a.href);
      setStatus(`${ip}: скриншот VNC сохранён как PNG`);
    }
  }, "image/png");
};

// ── Тулбар и левый сайдбар ───────────────────────────────
document.querySelectorAll(".tile-btn").forEach((btn) => {
  btn.onclick = async () => {
    const action = btn.dataset.action;
    const ip = state.activeIp;
    if (!ip) {
      setStatus("Выберите активную кассу");
      return;
    }
    if (btn.disabled) {
      setStatus("Клавиатура доступна только для POS-касс");
      return;
    }
    if (action === "refresh") {
      await refreshCashInfo(ip);
      return;
    }
    if (action === "vnc") {
      const theme = document.documentElement.getAttribute("data-theme") || "light";
      if (invoke) {
        setStatus(`${ip}: запуск VNC...`);
        invoke("launch_vnc", { ip, theme })
          .then((msg) => setStatus(msg))
          .catch((e) => setStatus(`VNC: ${e}`));
      }
      return;
    }
    if (action === "ssh") {
      const theme = document.documentElement.getAttribute("data-theme") || "vice-light";
      if (invoke) {
        invoke("launch_terminal", { ip, theme })
          .then((msg) => setStatus(msg))
          .catch((e) => setStatus(`Терминал: ${e}`));
      }
      return;
    }
    if (action === "files") {
      const theme = document.documentElement.getAttribute("data-theme") || "vice-light";
      if (invoke) {
        invoke("launch_file_manager", { ip, theme })
          .then((msg) => setStatus(msg))
          .catch((e) => setStatus(`Файлы: ${e}`));
      }
      return;
    }
    if (action === "keyboard") {
      const theme = document.documentElement.getAttribute("data-theme") || "light";
      const meta = extractCashMeta({ sections: state.tabSections[ip] || [] });
      if (invoke) {
        invoke("open_keyboard_window", { ip, theme, modelHint: meta.kbModel || null })
          .catch((e) => setStatus(`Клавиатура: ${e}`));
      }
      return;
    }
    if (action === "logs") {
      if (!invoke) return;
      btn.classList.add("is-busy");
      setStatus(`${ip}: сбор и скачивание логов...`);
      try {
        const res = await invoke("collect_cash_logs", { ip });
        setStatus(res);
      } catch (e) {
        setStatus(`Логи: ${e}`);
      } finally {
        btn.classList.remove("is-busy");
      }
      return;
    }
    if (action === "db") {
      const theme = document.documentElement.getAttribute("data-theme") || "light";
      if (invoke) invoke("open_db_window", { ip, theme }).catch((e) => setStatus(`БД: ${e}`));
      return;
    }
    if (action === "commands") {
      event?.stopPropagation?.();
      openCommandsDropdown(btn, ip);
      return;
    }
    if (action === "restart" || action === "reboot") {
      if (action === "reboot" && !confirm(`Перезагрузить кассу ${ip}?`)) {
        return;
      }
      if (!invoke) return;
      setStatus(`${ip}: отправка ${action}...`);
      try {
        const res = await invoke("exec_cash_action", { ip, action });
        setStatus(res);
      } catch (e) {
        setStatus(`${ip}: ${e}`);
      }
      return;
    }
    setStatus(`Инструмент "${action}" — следующий этап интеграции`);
  };
});

document.getElementById("btnCmdEditor").onclick = () => openCommandEditor();
document.getElementById("btnHistory").onclick = () => openLogsViewer();
document.getElementById("statusToggle").onclick = () => toggleStatusDrawer();

function toggleStatusDrawer() {
  const hidden = statusLogWrap.classList.toggle("hidden");
  statusArrow.textContent = hidden ? "▲" : "▼";
}

document.getElementById("btnStatusClear").onclick = (e) => {
  e.stopPropagation();
  state.logs = [];
  renderStatusLog();
};

document.getElementById("btnStatusCopy").onclick = async (e) => {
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

document.getElementById("btnOpenDataDir")?.addEventListener("click", () => {
  if (invoke) invoke("open_data_folder").catch((e) => setStatus(String(e)));
});

document.getElementById("btnOpenThemesDir")?.addEventListener("click", () => {
  if (invoke) invoke("open_themes_folder").catch((e) => setStatus(String(e)));
});

function bindRailActive(btnId, modalId) {
  const btn = document.getElementById(btnId);
  const modal = document.getElementById(modalId);
  if (!btn || !modal) return;
  const sync = () => btn.classList.toggle("is-active", !modal.classList.contains("hidden"));
  new MutationObserver(sync).observe(modal, { attributes: true, attributeFilter: ["class"] });
  sync();
}

document.getElementById("titlebarDrag")?.addEventListener("mousedown", (e) => {
  if (e.button === 0 && invoke) invoke("win_start_drag").catch(() => {});
});
document.getElementById("titlebarDrag")?.addEventListener("dblclick", () => {
  if (invoke) invoke("win_toggle_maximize").catch(() => {});
});
document.getElementById("tbMin")?.addEventListener("click", () => invoke?.("win_minimize"));
document.getElementById("tbMax")?.addEventListener("click", () => invoke?.("win_toggle_maximize"));
document.getElementById("tbClose")?.addEventListener("click", () => invoke?.("win_close"));

(async () => {
  const el = document.getElementById("titlebarText");
  if (!el) return;
  try {
    const v = await window.__TAURI__?.app?.getVersion?.();
    if (v) el.textContent = `CashControl ${v}`;
  } catch {}
})();

bindRailActive("btnSettings", "settingsModal");
bindRailActive("btnCmdEditor", "cmdEditorModal");
bindRailActive("btnHistory", "logsViewerModal");

document.querySelectorAll(".toggle-pw-btn").forEach((btn) => {
  btn.onclick = () => {
    const el = document.getElementById(btn.dataset.target);
    if (!el) return;
    const masked = el.classList.toggle("pw-masked");
    btn.textContent = masked ? "Показать" : "Скрыть";
  };
});

document.querySelectorAll(".prog-clear").forEach((btn) => {
  btn.onclick = () => {
    const el = document.getElementById(btn.dataset.target);
    if (el) el.value = "";
  };
});

async function bootstrap() {
  await loadAllThemes();
  applyTheme(localStorage.getItem("cc_theme") || "vice-light");
  updateAnimationsRowVisibility();

  if (invoke) {
    try {
      const cfg = await invoke("get_full_settings");
      if (cfg.settings_warning) {
        setStatus(`Предупреждение: ${cfg.settings_warning}`);
      }
      if (!cfg.wizard_completed && (!cfg.ssh_passwords || cfg.ssh_passwords.length === 0)) {
        setStatus("Первый запуск: мастер настройки (можно пропустить)");
        openSetupWizard(cfg);
      }
      const saved = await invoke("load_sessions");
      if (Array.isArray(saved) && saved.length > 0) {
        state.tabs = saved;
        state.activeIp = saved[0];
      }
    } catch (e) {
      setStatus(`Инициализация: ${e}`);
    }
    try {
      const info = await invoke("get_app_info");
      if (info && info.version) document.title = `CashControl ${info.version}`;
    } catch (_e) {}
  }
  renderTabs();
  if (state.activeIp) {
    refreshCashInfo(state.activeIp);
  }
}


function mountStandaloneTerminal(ip) {
  document.body.innerHTML = `
    <div style="display:flex;flex-direction:column;height:100vh;background:#0d1017;">
      <div id="soloTermBox" tabindex="0" style="flex:1;padding:12px 14px;background:#0d1017;color:#e6edf3;font-family:Consolas,'Cascadia Mono',monospace;font-size:13px;line-height:1.4;overflow:auto;white-space:pre-wrap;word-break:break-all;outline:none;user-select:text;cursor:text;"><span id="soloTermText" style="user-select:text;cursor:text;"></span><span style="display:inline-block;width:8px;height:15px;vertical-align:text-bottom;background:#e6edf3;animation:solo-blink 1s steps(1,end) infinite;user-select:none;"></span></div>
    </div>
    <style>@keyframes solo-blink { 0%,49%{opacity:1} 50%,100%{opacity:0.15} }</style>
  `;
  const box = document.getElementById("soloTermBox");
  const txt = document.getElementById("soloTermText");
  let timer = null;

  const append = (s) => {
    txt.textContent += s;
    if (txt.textContent.length > 80000) txt.textContent = txt.textContent.slice(-60000);
    box.scrollTop = box.scrollHeight;
  };

  box.addEventListener("keydown", (e) => {
    if (!invoke) return;
    if (e.ctrlKey && e.key.toLowerCase() === "v") return;
    if (e.ctrlKey && e.key.toLowerCase() === "c") {
      const sel = window.getSelection()?.toString();
      if (sel) {
        navigator.clipboard?.writeText(sel);
        return;
      }
      e.preventDefault();
      invoke("term_write", { ip, data: "\x03" });
      return;
    }
    if (e.ctrlKey && e.key.toLowerCase() === "d") {
      e.preventDefault();
      invoke("term_write", { ip, data: "\x04" });
      return;
    }
    const map = {
      Enter: "\r", Backspace: "\x7f", Tab: "\t", Escape: "\x1b",
      ArrowUp: "\x1b[A", ArrowDown: "\x1b[B", ArrowRight: "\x1b[C", ArrowLeft: "\x1b[D",
    };
    if (map[e.key]) {
      e.preventDefault();
      invoke("term_write", { ip, data: map[e.key] });
    } else if (e.key.length === 1 && !e.ctrlKey && !e.altKey) {
      e.preventDefault();
      invoke("term_write", { ip, data: e.key });
    }
  });

  box.addEventListener("contextmenu", async (e) => {
    e.preventDefault();
    const sel = window.getSelection()?.toString();
    if (sel) {
      await navigator.clipboard?.writeText(sel);
      window.getSelection()?.removeAllRanges();
    } else if (invoke) {
      try {
        const clip = await navigator.clipboard?.readText();
        if (clip) invoke("term_write", { ip, data: clip });
      } catch (_e) {}
    }
  });

  box.addEventListener("paste", (e) => {
    const pasted = e.clipboardData?.getData("text");
    if (pasted && invoke) {
      e.preventDefault();
      invoke("term_write", { ip, data: pasted });
    }
  });

  window.addEventListener("beforeunload", () => {
    if (timer) clearInterval(timer);
    if (invoke) invoke("term_close", { ip });
  });

  append(`Подключение к ${ip}...\n`);
  box.focus();
  invoke("term_open", { ip, cols: 100, rows: 30 })
    .then(() => {
      txt.textContent = "";
      timer = setInterval(async () => {
        try {
          const res = await invoke("term_poll", { ip });
          if (Array.isArray(res.chunks) && res.chunks.length > 0) {
            append(stripAnsi(res.chunks.join("")));
          }
          if (res.closed) {
            clearInterval(timer);
            timer = null;
            append(`\n[сессия завершена${res.reason ? ": " + res.reason : ""}]\n`);
          }
        } catch (_e) {}
      }, 25);
    })
    .catch((err) => append(`Ошибка: ${err}\n`));
}


function mountStandaloneDb(ip, theme) {
  const activeTheme = theme || localStorage.getItem("cc_theme") || "light";
  document.documentElement.setAttribute("data-theme", activeTheme);
  window.__TAURI__?.event?.listen?.("cc-theme-changed", (ev) => {
    const next = ev?.payload?.theme;
    if (next) document.documentElement.setAttribute("data-theme", next);
  });

  document.body.innerHTML = `
    <div class="db-shell">
      <header class="db-topbar">
        <div class="db-title-group">
          <h2>PostgreSQL</h2>
          <span class="db-host-sub" id="dbHostSub">postgres · ${ip}</span>
        </div>
        <div class="db-controls">
          <button class="db-icon-btn" id="dbRefreshBtn" title="Обновить список таблиц">
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8"><path d="M21 12a9 9 0 0 0-15.5-6.3L3 8"/><path d="M3 3v5h5"/><path d="M3 12a9 9 0 0 0 15.5 6.3L21 16"/><path d="M16 16h5v5"/></svg>
          </button>
          <button class="db-icon-btn" id="dbToggleSqlBtn" title="SQL-консоль (Ctrl+L)">{ }</button>
          <button class="ui-btn" id="dbOmniBtn" title="Быстрый поиск таблиц и запросов (Ctrl+K)" style="padding:4px 10px;font-size:12px;">Поиск · Ctrl+K</button>
        </div>
      </header>
      <div class="neon-strip"></div>
      <div class="db-body">
        <aside class="db-sidebar">
          <div class="db-select-strip">
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7"><ellipse cx="12" cy="5" rx="7" ry="2.5"/><path d="M5 5v6c0 1.4 3.1 2.5 7 2.5s7-1.1 7-2.5V5"/><path d="M5 11v6c0 1.4 3.1 2.5 7 2.5s7-1.1 7-2.5v-6"/></svg>
            <select id="dbSelect"></select>
          </div>
          <div class="db-search-wrap">
            <input class="db-search" id="dbTableFilter" type="text" placeholder="Поиск таблиц..." />
            <svg class="db-search-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8"><circle cx="11" cy="11" r="7"/><path d="m20 20-3.5-3.5"/></svg>
          </div>
          <div class="db-section-cap" id="dbTablesCount">Таблицы · 0</div>
          <div class="db-tables-list" id="dbTablesList"></div>
          <div class="db-section-cap">О таблице</div>
          <div class="db-table-info" id="dbTableInfo">выберите таблицу</div>
        </aside>
        <section class="db-main">
          <div class="db-tabs-bar hidden" id="dbTabsBar"></div>
          <div class="db-empty-center" id="dbEmptyCenter">Выберите таблицу слева</div>
          <div class="db-grid-card hidden" id="dbGridCard">
            <div class="db-grid-bar">
              <span id="dbGridTitle" style="font-weight:600;">—</span>
              <div style="display:flex;align-items:center;gap:6px;">
                <button class="ui-btn" id="dbAddRowBtn" title="Добавить строку">+</button>
                <button class="ui-btn" id="dbCloneRowBtn" title="Клонировать выделенную строку" disabled>❐</button>
                <button class="ui-btn danger" id="dbDeleteRowsBtn" disabled>Удалить строки</button>
                <label class="db-safe-toggle" title="Накапливать правки перед отправкой в БД">
                  <input type="checkbox" id="dbSafeModeChk" /> Safe Mode
                </label>
                <button class="ui-btn primary hidden" id="dbCommitBtn">Применить (0)</button>
                <button class="ui-btn hidden" id="dbDiscardBtn">Отменить</button>
                <input id="dbRowFilter" type="text" placeholder="Фильтр строк..." />
                <select id="dbLimitSelect" title="Строк на странице" style="padding:4px 6px;border-radius:6px;border:1px solid var(--border-primary);background:var(--bg-primary);color:var(--text-primary);font-size:12px;">
                  <option value="100">100</option>
                  <option value="200" selected>200</option>
                  <option value="500">500</option>
                  <option value="all">ВСЕ</option>
                  <option value="last50">ПОСЛЕДНИЕ 50</option>
                </select>
                <button class="ui-btn" id="dbPrevPage">&lt;</button>
                <span id="dbPageInfo">Стр. 1</span>
                <button class="ui-btn" id="dbNextPage">&gt;</button>
                <button class="ui-btn" id="dbExportCsvBtn" title="Экспорт текущей выборки в CSV">CSV</button>
              </div>
            </div>
            <div class="db-where-bar">
              <span class="db-where-lbl">WHERE</span>
              <input id="dbWhereInput" type="text" placeholder="например: property_key LIKE '%server%' или id > 100" />
              <button class="ui-btn" id="dbWhereApplyBtn">Применить</button>
              <button class="ui-btn" id="dbWhereClearBtn">Сброс</button>
            </div>
            <div class="db-table-wrap">
              <table class="db-table" id="dbTable">
                <colgroup id="dbColgroup"></colgroup>
                <thead id="dbThead"></thead>
                <tbody id="dbTbody"></tbody>
              </table>
            </div>
          </div>
          <div class="db-sql-panel hidden" id="dbSqlPanel">
            <textarea id="dbSqlInput" placeholder="SELECT * FROM public.sales_management_properties LIMIT 50;"></textarea>
            <div class="db-sql-actions">
              <div style="display:flex;align-items:center;gap:6px;flex:1;min-width:0;flex-wrap:wrap;">
                <span style="white-space:nowrap;">Ctrl + Enter</span>
                <select id="dbSqlHistory" style="max-width:240px;padding:4px 8px;border-radius:6px;border:1px solid var(--border-primary);background:var(--bg-primary);color:var(--text-primary);font-size:12px;">
                  <option value="">История SQL...</option>
                </select>
                <select id="dbSqlSnippets" style="max-width:240px;padding:4px 8px;border-radius:6px;border:1px solid var(--border-primary);background:var(--bg-primary);color:var(--text-primary);font-size:12px;">
                  <option value="">Сниппеты...</option>
                </select>
                <button type="button" class="ui-btn" id="dbSaveSnippetBtn" title="Сохранить текущий SQL как сниппет">+ Сниппет</button>
                <button type="button" class="ui-btn" id="dbDelSnippetBtn" title="Удалить выбранный сниппет">🗑</button>
              </div>
              <button class="ui-btn primary" id="dbRunSqlBtn">Выполнить</button>
            </div>
          </div>
        </section>
      </div>
      <footer class="db-status" id="dbStatus">Подключение к PostgreSQL...</footer>
    </div>
    <div class="modal-backdrop hidden" id="dbCellModal">
      <div class="modal-box modal-wide">
        <div class="modal-head">
          <h3 id="dbCellTitle">Редактирование ячейки</h3>
        </div>
        <textarea id="dbCellText" rows="7"></textarea>
        <div id="dbCellTreeWrap" class="hidden" style="display:flex;flex-direction:column;gap:6px;">
          <input id="dbCellTreeSearch" type="text" placeholder="Поиск по ключам/значениям в дереве..." />
          <div id="dbCellTree" class="db-json-tree"></div>
        </div>
        <div style="display:flex;align-items:center;justify-content:space-between;gap:8px;">
          <label style="display:flex;align-items:center;gap:6px;font-size:12px;">
            <input type="checkbox" id="dbCellNull" style="width:auto;" /> Значение NULL
          </label>
          <div style="display:flex;gap:6px;">
            <button type="button" class="ui-btn" id="dbCellTreeBtn">Дерево JSON/XML</button>
            <button type="button" class="ui-btn" id="dbCellFmtBtn">Форматировать JSON / XML</button>
          </div>
        </div>
        <div class="modal-actions">
          <button class="ui-btn" id="dbCellCancel">Отмена</button>
          <button class="ui-btn primary" id="dbCellSave">Сохранить</button>
        </div>
      </div>
    </div>
    <div class="modal-backdrop hidden" id="dbRowModal">
      <div class="modal-box modal-wide" style="max-height:85vh;display:flex;flex-direction:column;">
        <div class="modal-head">
          <h3 id="dbRowModalTitle">Новая строка</h3>
        </div>
        <div id="dbRowFields" style="overflow-y:auto;display:flex;flex-direction:column;gap:8px;padding-right:4px;"></div>
        <div class="settings-hint" id="dbRowModalErr" style="color:var(--error);margin-top:6px;"></div>
        <div class="modal-actions">
          <button type="button" class="ui-btn" id="dbRowCancelBtn">Отмена</button>
          <button type="button" class="ui-btn primary" id="dbRowSaveBtn">Вставить</button>
        </div>
      </div>
    </div>
        <div class="modal-backdrop hidden" id="dbParamsModal">
      <div class="modal-box" style="width:min(440px, 92vw);">
        <div class="modal-head">
          <h3 id="dbParamsTitle">Параметры запроса</h3>
        </div>
        <div id="dbParamsFields" style="display:flex;flex-direction:column;gap:8px;margin-bottom:12px;"></div>
        <div class="modal-actions">
          <button type="button" class="ui-btn" id="dbParamsCancelBtn">Отмена</button>
          <button type="button" class="ui-btn primary" id="dbParamsRunBtn">Выполнить</button>
        </div>
      </div>
    </div>
    <div class="modal-backdrop hidden" id="dbOmniModal">
      <div class="modal-box db-omni-box">
        <input class="db-omni-input" id="dbOmniInput" type="text" placeholder="Имя таблицы, открытая вкладка или SQL из истории..." />
        <div class="db-omni-list" id="dbOmniList"></div>
      </div>
    </div>
    <div class="ctx-menu hidden" id="dbCellMenu">
      <button class="ctx-item" id="dbCtxFilterVal">Фильтровать по значению</button>
      <button class="ctx-item" id="dbCtxCopyVal">Копировать значение</button>
      <button class="ctx-item" id="dbCtxCopyJson">Копировать строку (JSON)</button>
      <button class="ctx-item" id="dbCtxCopyInsert">Копировать как SQL INSERT</button>
      <div class="ctx-sep"></div>
      <button class="ctx-item" id="dbCtxSetNull">Установить NULL</button>
      <button class="ctx-item" id="dbCtxDeleteRow">Удалить строку</button>
    </div>
  `;

  const dbSelect = document.getElementById("dbSelect");
  const dbTablesList = document.getElementById("dbTablesList");
  const dbTablesCount = document.getElementById("dbTablesCount");
  const dbTableFilter = document.getElementById("dbTableFilter");
  const dbTableInfo = document.getElementById("dbTableInfo");
  const dbEmptyCenter = document.getElementById("dbEmptyCenter");
  const dbGridCard = document.getElementById("dbGridCard");
  const dbRowFilter = document.getElementById("dbRowFilter");
  const dbGridTitle = document.getElementById("dbGridTitle");
  const dbPageInfo = document.getElementById("dbPageInfo");
  const dbThead = document.getElementById("dbThead");
  const dbTbody = document.getElementById("dbTbody");
  const dbSqlPanel = document.getElementById("dbSqlPanel");
  const dbSqlInput = document.getElementById("dbSqlInput");
  const dbToggleSqlBtn = document.getElementById("dbToggleSqlBtn");
  const dbStatus = document.getElementById("dbStatus");

  const dbTabsBar = document.getElementById("dbTabsBar");
  const dbWhereInput = document.getElementById("dbWhereInput");
  const dbCellMenu = document.getElementById("dbCellMenu");
  let ctxCell = null;
  let allTables = [];
  const tablesByDb = {};
  let dbTabs = []; // { id, db, schema, table, title, isSql, page, limitMode, sortCol, sortAsc, rowFilter, whereSql, colWidths, lastResult, selectedRowPks }
  let activeTabId = null;
  const dbLimitSelect = document.getElementById('dbLimitSelect');
  const dbPrevPage = document.getElementById('dbPrevPage');
  const dbNextPage = document.getElementById('dbNextPage');
  const dbDeleteRowsBtn = document.getElementById("dbDeleteRowsBtn");

  const dbCellModal = document.getElementById("dbCellModal");
  const dbCellTitle = document.getElementById("dbCellTitle");
  const dbCellText = document.getElementById("dbCellText");
  const dbCellNull = document.getElementById("dbCellNull");
  const dbCellSave = document.getElementById("dbCellSave");
  let editCtx = null;

  function activeTab() {
    return dbTabs.find((t) => t.id === activeTabId) || null;
  }

  function renderDbTabs() {
    if (!dbTabsBar) return;
    if (dbTabs.length === 0) {
      dbTabsBar.classList.add("hidden");
      dbTabsBar.innerHTML = "";
      return;
    }
    dbTabsBar.classList.remove("hidden");
    dbTabsBar.innerHTML = "";
    for (const tab of dbTabs) {
      const el = document.createElement("div");
      el.className = "db-tab-pill" + (tab.id === activeTabId ? " active" : "");
      el.innerHTML = `<span class="db-tab-db">${escapeHtml(tab.db)}</span><span>${escapeHtml(tab.title)}</span><span class="db-tab-close" title="Закрыть">×</span>`;
      el.onclick = () => switchDbTab(tab.id);
      el.onauxclick = (e) => {
        if (e.button === 1) {
          e.preventDefault();
          closeDbTab(tab.id);
        }
      };
      el.querySelector(".db-tab-close").onclick = (e) => {
        e.stopPropagation();
        closeDbTab(tab.id);
      };
      dbTabsBar.appendChild(el);
    }
  }

  function switchDbTab(id) {
    const tab = dbTabs.find((t) => t.id === id);
    if (!tab) return;
    activeTabId = id;
    dbRowFilter.value = tab.rowFilter || "";
    dbWhereInput.value = tab.whereSql || "";
    dbLimitSelect.value = tab.limitMode || "200";
    renderDbTabs();
    renderTables();
    if (tab.lastResult) {
      renderGrid();
    } else if (!tab.isSql) {
      loadTablePage(tab);
    }
  }

  function closeDbTab(id) {
    const idx = dbTabs.findIndex((t) => t.id === id);
    if (idx < 0) return;
    dbTabs.splice(idx, 1);
    if (activeTabId === id) {
      const next = dbTabs[idx] || dbTabs[idx - 1] || null;
      activeTabId = next ? next.id : null;
    }
    renderDbTabs();
    renderTables();
    const cur = activeTab();
    if (!cur) {
      dbGridCard.classList.add("hidden");
      dbEmptyCenter.classList.remove("hidden");
      dbTableInfo.textContent = "выберите таблицу";
    } else {
      switchDbTab(cur.id);
    }
  }

  function openTableTab(schema, table) {
    const db = dbSelect.value;
    const id = `${db}:${schema}.${table}`;
    let tab = dbTabs.find((t) => t.id === id);
    if (!tab) {
      tab = {
        id,
        db,
        schema,
        table,
        title: schema === "public" ? table : `${schema}.${table}`,
        isSql: false,
        page: 0,
        limitMode: "200",
        sortCol: -1,
        sortAsc: true,
        rowFilter: "",
        whereSql: "",
        colWidths: {},
        lastResult: null,
        selectedRowPks: new Set(),
        stagedUpdates: {},
        stagedDeletes: new Set(),
      };
      dbTabs.push(tab);
    }
    activeTabId = tab.id;
    dbRowFilter.value = tab.rowFilter;
    dbWhereInput.value = tab.whereSql || "";
    dbLimitSelect.value = tab.limitMode;
    renderDbTabs();
    renderTables();
    loadTableMeta(tab);
    loadTableForeignKeys(tab);
    if (tab.lastResult) {
      renderGrid();
    } else {
      loadTablePage(tab);
    }
  }

  function formatXmlString(xml) {
    let formatted = "";
    const reg = /(>)(<)(\/*)/g;
    const lines = xml.replace(reg, "$1\n$2$3").split("\n");
    let pad = 0;
    for (const raw of lines) {
      const line = raw.trim();
      if (!line) continue;
      if (line.match(/^<\/\w/)) pad = Math.max(0, pad - 1);
      formatted += "  ".repeat(pad) + line + "\n";
      if (line.match(/^<\w[^>]*[^\/]>.*$/) && !line.includes("</")) pad += 1;
    }
    return formatted.trim();
  }

  document.getElementById("dbCellFmtBtn").onclick = () => {
    if (dbCellNull.checked) return;
    const raw = dbCellText.value.trim();
    if (!raw) return;
    if (raw.startsWith("{") || raw.startsWith("[")) {
      try {
        dbCellText.value = JSON.stringify(JSON.parse(raw), null, 2);
        dbStatus.textContent = "JSON отформатирован";
      } catch (e) {
        dbStatus.textContent = `Некорректный JSON: ${e.message}`;
      }
    } else if (raw.startsWith("<")) {
      dbCellText.value = formatXmlString(raw);
      dbStatus.textContent = "XML отформатирован";
    } else {
      dbStatus.textContent = "Текст не похож на JSON или XML";
    }
  };

  const dbCellTreeWrap = document.getElementById("dbCellTreeWrap");
  const dbCellTree = document.getElementById("dbCellTree");
  const dbCellTreeSearch = document.getElementById("dbCellTreeSearch");
  const dbCellTreeBtn = document.getElementById("dbCellTreeBtn");
  let cellTreeMode = false;

  function renderJsonTreeNode(key, val, filter) {
    const isObj = val !== null && typeof val === "object";
    if (!isObj) {
      const text = `${key}: ${JSON.stringify(val)}`;
      if (filter && !text.toLowerCase().includes(filter)) return null;
      const div = document.createElement("div");
      div.className = "db-tree-leaf";
      div.innerHTML = `<span class="db-tree-key">${escapeHtml(key)}:</span> <span class="db-tree-val">${escapeHtml(String(val))}</span>`;
      return div;
    }
    const entries = Array.isArray(val) ? val.map((v, i) => [`[${i}]`, v]) : Object.entries(val);
    const det = document.createElement("details");
    det.open = true;
    const sum = document.createElement("summary");
    sum.textContent = Array.isArray(val) ? `${key} [${entries.length}]` : `${key} {${entries.length}}`;
    det.appendChild(sum);
    let childCount = 0;
    for (const [ck, cv] of entries) {
      const child = renderJsonTreeNode(ck, cv, filter);
      if (child) {
        det.appendChild(child);
        childCount++;
      }
    }
    if (filter && childCount === 0 && !String(key).toLowerCase().includes(filter)) return null;
    return det;
  }

  function renderXmlTreeNode(node, filter) {
    if (node.nodeType === 3) {
      const txt = (node.nodeValue || "").trim();
      if (!txt) return null;
      if (filter && !txt.toLowerCase().includes(filter)) return null;
      const div = document.createElement("div");
      div.className = "db-tree-leaf";
      div.textContent = txt;
      return div;
    }
    if (node.nodeType !== 1) return null;
    const attrs = Array.from(node.attributes || []).map((a) => `${a.name}="${a.value}"`).join(" ");
    const label = attrs ? `<${node.tagName} ${attrs}>` : `<${node.tagName}>`;
    const children = Array.from(node.childNodes || []).map((c) => renderXmlTreeNode(c, filter)).filter(Boolean);
    if (children.length === 0) {
      if (filter && !label.toLowerCase().includes(filter)) return null;
      const div = document.createElement("div");
      div.className = "db-tree-leaf";
      div.innerHTML = `<span class="db-tree-key">${escapeHtml(label)}</span>`;
      return div;
    }
    const det = document.createElement("details");
    det.open = true;
    const sum = document.createElement("summary");
    sum.textContent = label;
    det.appendChild(sum);
    children.forEach((c) => det.appendChild(c));
    return det;
  }

  function renderCellTree() {
    const raw = dbCellText.value.trim();
    const filter = dbCellTreeSearch.value.trim().toLowerCase();
    dbCellTree.innerHTML = "";
    if (!raw) {
      dbCellTree.textContent = "Пустое значение";
      return;
    }
    if (raw.startsWith("{") || raw.startsWith("[")) {
      try {
        const parsed = JSON.parse(raw);
        const root = renderJsonTreeNode("root", parsed, filter);
        if (root) dbCellTree.appendChild(root);
        else dbCellTree.textContent = "Совпадений не найдено";
        return;
      } catch (e) {
        dbCellTree.textContent = `Ошибка JSON: ${e.message}`;
        return;
      }
    }
    if (raw.startsWith("<")) {
      const doc = new DOMParser().parseFromString(raw, "text/xml");
      const err = doc.querySelector("parsererror");
      if (err) {
        dbCellTree.textContent = "Ошибка разбора XML";
        return;
      }
      const root = renderXmlTreeNode(doc.documentElement, filter);
      if (root) dbCellTree.appendChild(root);
      else dbCellTree.textContent = "Совпадений не найдено";
      return;
    }
    dbCellTree.textContent = "Значение не является JSON или XML";
  }

  function setCellTreeMode(on) {
    cellTreeMode = on;
    dbCellTreeBtn.textContent = on ? "Редактор текста" : "Дерево JSON/XML";
    dbCellText.classList.toggle("hidden", on);
    dbCellTreeWrap.classList.toggle("hidden", !on);
    if (on) renderCellTree();
  }

  dbCellTreeBtn.onclick = () => setCellTreeMode(!cellTreeMode);
  dbCellTreeSearch.oninput = () => renderCellTree();

  const dbAddRowBtn = document.getElementById("dbAddRowBtn");
  const dbCloneRowBtn = document.getElementById("dbCloneRowBtn");
  const dbRowModal = document.getElementById("dbRowModal");
  const dbRowModalTitle = document.getElementById("dbRowModalTitle");
  const dbRowFields = document.getElementById("dbRowFields");
  const dbRowModalErr = document.getElementById("dbRowModalErr");

  function openRowInsertModal(sourceRow = null) {
    const tab = activeTab();
    if (!tab || tab.isSql || !tab.lastResult) return;
    const cols = tab.lastResult.columns;
    dbRowModalTitle.textContent = sourceRow
      ? `Клонировать строку — ${tab.title}`
      : `Новая строка — ${tab.title}`;
    dbRowModalErr.textContent = "";
    dbRowFields.innerHTML = "";

    cols.forEach((colName, idx) => {
      const isId = colName === "id";
      const val = sourceRow ? sourceRow[idx] : null;
      const defaultChecked = isId || (!sourceRow && val === null);

      const rowEl = document.createElement("div");
      rowEl.className = "prog-row";
      rowEl.innerHTML = `
        <label style="width:150px;overflow:hidden;text-overflow:ellipsis;" title="${escapeHtml(colName)}">${escapeHtml(colName)}</label>
        <input type="text" class="db-ins-val" data-col="${escapeHtml(colName)}" value="${val !== null && !isId ? escapeHtml(val) : ""}" ${defaultChecked ? "disabled" : ""} />
        <select class="db-ins-mode" style="width:105px;padding:5px;border-radius:6px;border:1px solid var(--border-primary);background:var(--bg-primary);color:var(--text-primary);font-size:12px;">
          <option value="val" ${!defaultChecked && val !== null ? "selected" : ""}>Значение</option>
          <option value="null" ${!isId && sourceRow && val === null ? "selected" : ""}>NULL</option>
          <option value="def" ${defaultChecked ? "selected" : ""}>DEFAULT</option>
        </select>
      `;
      const inp = rowEl.querySelector(".db-ins-val");
      const modeSel = rowEl.querySelector(".db-ins-mode");
      if (modeSel.value !== "val") inp.disabled = true;
      modeSel.onchange = () => {
        inp.disabled = modeSel.value !== "val";
      };
      dbRowFields.appendChild(rowEl);
    });

    dbRowModal.classList.remove("hidden");
  }

  dbAddRowBtn.onclick = () => openRowInsertModal(null);

  dbCloneRowBtn.onclick = () => {
    const tab = activeTab();
    if (!tab || tab.isSql || !tab.lastResult || tab.selectedRowPks.size === 0) return;
    const firstPk = Array.from(tab.selectedRowPks)[0];
    const cols = tab.lastResult.columns;
    const pkIdx = cols.indexOf("id") >= 0 ? cols.indexOf("id") : 0;
    const found = tab.lastResult.rows.find((r) => r[pkIdx] !== null && String(r[pkIdx]) === firstPk);
    if (found) openRowInsertModal(found);
  };

  document.getElementById("dbRowCancelBtn").onclick = () => dbRowModal.classList.add("hidden");

  document.getElementById("dbRowSaveBtn").onclick = async () => {
    const tab = activeTab();
    if (!tab || tab.isSql || !invoke) return;
    const cols = [];
    const vals = [];
    dbRowFields.querySelectorAll(".prog-row").forEach((rowEl) => {
      const inp = rowEl.querySelector(".db-ins-val");
      const mode = rowEl.querySelector(".db-ins-mode").value;
      if (mode === "def") return;
      cols.push(inp.dataset.col);
      vals.push(mode === "null" ? null : inp.value);
    });
    dbRowModalErr.textContent = "";
    try {
      await invoke("db_insert_row", {
        ip,
        database: tab.db,
        schema: tab.schema,
        table: tab.table,
        columns: cols,
        values: vals,
      });
      dbRowModal.classList.add("hidden");
      dbStatus.textContent = "Строка добавлена";
      loadTablePage(tab);
    } catch (e) {
      dbRowModalErr.textContent = String(e);
    }
  };

  dbDeleteRowsBtn.onclick = async () => {
    const tab = activeTab();
    if (!tab || tab.selectedRowPks.size === 0 || !invoke || !tab.lastResult) return;
    const pksToDelete = Array.from(tab.selectedRowPks);
    if (safeMode) {
      if (!tab.stagedDeletes) tab.stagedDeletes = new Set();
      for (const pk of pksToDelete) {
        if (tab.stagedDeletes.has(pk)) tab.stagedDeletes.delete(pk);
        else tab.stagedDeletes.add(pk);
      }
      tab.selectedRowPks.clear();
      updateStagedButtons();
      renderGrid();
      dbStatus.textContent = `В очереди (Safe Mode): удаление ${tab.stagedDeletes.size} строк`;
      return;
    }
    const count = tab.selectedRowPks.size;
    if (!confirm(`Удалить выбранные строки (${count} шт.)?`)) return;
    const cols = tab.lastResult.columns;
    const pkIdx = cols.indexOf("id") >= 0 ? cols.indexOf("id") : 0;
    const pkCol = cols[pkIdx];
    try {
      const deleted = await invoke("db_delete_rows", {
        ip,
        database: tab.db,
        schema: tab.schema,
        table: tab.table,
        pkColumn: pkCol,
        pkValues: Array.from(tab.selectedRowPks),
      });
      tab.selectedRowPks.clear();
      dbStatus.textContent = `Удалено строк: ${deleted}`;
      loadTablePage(tab);
    } catch (e) {
      dbStatus.textContent = `Ошибка удаления: ${e}`;
    }
  };

  document.getElementById("dbCellCancel").onclick = () => {
    dbCellModal.classList.add("hidden");
    editCtx = null;
  };
  dbCellNull.onchange = () => {
    dbCellText.disabled = dbCellNull.checked;
  };
  dbCellSave.onclick = async () => {
    if (!editCtx || !invoke) return;
    const { schema, table, colName, pkCol, pkVal, rowRef, colIdx } = editCtx;
    const newVal = dbCellNull.checked ? null : dbCellText.value;
    if (safeMode && editCtx.tab && !editCtx.tab.isSql) {
      stageCellUpdate(editCtx.tab, editCtx, newVal);
      dbCellModal.classList.add("hidden");
      editCtx = null;
      dbStatus.textContent = `В очереди (Safe Mode): "${colName}"`;
      return;
    }
    try {
      await invoke("db_update_cell", {
        ip,
        database: editCtx.db,
        schema: editCtx.schema,
        table: editCtx.table,
        column: editCtx.colName,
        newValue: newVal,
        pkColumn: editCtx.pkCol,
        pkValue: editCtx.pkVal,
      });
      rowRef[colIdx] = newVal;
      dbCellModal.classList.add("hidden");
      editCtx = null;
      renderGrid();
      dbStatus.textContent = `Ячейка "${colName}" сохранена`;
    } catch (e) {
      dbStatus.textContent = `Ошибка сохранения: ${e}`;
    }
  };

  const tblIcon = `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7"><rect x="3" y="4" width="18" height="16" rx="2"/><path d="M3 10h18"/><path d="M9 10v10"/></svg>`;

  const PINNED_KEY = "cc_db_pinned_tables";
  function loadPinnedTables() {
    try {
      const arr = JSON.parse(localStorage.getItem(PINNED_KEY) || "[]");
      return new Set(Array.isArray(arr) ? arr : []);
    } catch {
      return new Set();
    }
  }
  function savePinnedTables(set) {
    localStorage.setItem(PINNED_KEY, JSON.stringify(Array.from(set)));
  }
  let pinnedTables = loadPinnedTables();

  function renderTables() {
    const q = dbTableFilter.value.trim().toLowerCase();
    const cur = activeTab();
    const db = dbSelect.value;
    dbTablesList.innerHTML = "";

    const matched = allTables.filter((tbl) => {
      const full = `${tbl.schema}.${tbl.name}`;
      return !q || full.toLowerCase().includes(q);
    });

    const pinned = [];
    const regular = [];
    for (const tbl of matched) {
      const key = `${db}:${tbl.schema}.${tbl.name}`;
      if (pinnedTables.has(key)) pinned.push(tbl);
      else regular.push(tbl);
    }

    const appendItem = (tbl, isPinned) => {
      const full = `${tbl.schema}.${tbl.name}`;
      const key = `${db}:${full}`;
      const shortName = tbl.schema === "public" ? tbl.name : full;
      const isAct = cur && !cur.isSql && cur.db === db && `${cur.schema}.${cur.table}` === full;

      const btn = document.createElement("div");
      btn.className = "db-table-item" + (isAct ? " active" : "");
      btn.title = full;
      btn.innerHTML = `
        <div class="db-table-item-main">${tblIcon}<span>${escapeHtml(shortName)}</span></div>
        <button type="button" class="db-pin-btn ${isPinned ? "pinned" : ""}" title="${isPinned ? "Открепить" : "Закрепить вверху"}">${isPinned ? "★" : "☆"}</button>
      `;
      btn.onclick = () => openTableTab(tbl.schema, tbl.name);
      btn.querySelector(".db-pin-btn").onclick = (e) => {
        e.stopPropagation();
        if (pinnedTables.has(key)) pinnedTables.delete(key);
        else pinnedTables.add(key);
        savePinnedTables(pinnedTables);
        renderTables();
      };
      dbTablesList.appendChild(btn);
    };

    pinned.forEach((t) => appendItem(t, true));
    if (pinned.length > 0 && regular.length > 0) {
      const sep = document.createElement("div");
      sep.className = "db-pin-sep";
      dbTablesList.appendChild(sep);
    }
    regular.forEach((t) => appendItem(t, false));
    dbTablesCount.textContent = `Таблицы · ${matched.length}${pinned.length ? ` (★ ${pinned.length})` : ""}`;
  }

  function renderGrid() {
    const tab = activeTab();
    if (!tab || !tab.lastResult) return;
    const res = tab.lastResult;
    dbGridTitle.textContent = `${tab.db} · ${tab.schema ? `${tab.schema}.${tab.table}` : tab.title}`;
    dbPageInfo.textContent = `Стр. ${tab.page + 1}`;
    const m = tab.tableMeta;
    const metaHtml = m
      ? `<br/>Строк (оценка): ${escapeHtml(m.row_estimate)}<br/>Размер: ${escapeHtml(m.total_size)}${m.comment ? `<br/><span style="color:var(--text-secondary);">${escapeHtml(m.comment)}</span>` : ""}`
      : "";
    dbTableInfo.innerHTML = `<b>${escapeHtml(tab.title)}</b><br/>База: ${escapeHtml(tab.db)}<br/>Колонок: ${res.columns.length}<br/>Строк на стр.: ${res.rows.length}${metaHtml}`;
    const lastResult = tab.lastResult;
    const colWidths = tab.colWidths;
    let sortCol = tab.sortCol;
    let sortAsc = tab.sortAsc;
    const selectedRowPks = tab.selectedRowPks;
    const activeTable = tab.isSql ? null : `${tab.schema}.${tab.table}`;
    dbEmptyCenter.classList.add("hidden");
    dbGridCard.classList.remove("hidden");
    updateStagedButtons();

    const dbTableEl = document.getElementById("dbTable");
    const dbColgroup = document.getElementById("dbColgroup");
    const cols = lastResult.columns;
    if (Object.keys(colWidths).length === 0 && cols.length > 9) {
      cols.forEach((_c, idx) => {
        colWidths[idx] = 160;
      });
    }
    const hasCustomWidths = Object.keys(colWidths).length > 0;

    const applyTotalTableWidth = () => {
      const total = cols.reduce((acc, _c, idx) => acc + (colWidths[idx] || 120), 0);
      dbTableEl.style.width = `${total}px`;
    };

    dbColgroup.innerHTML = "";
    const colEls = cols.map((_c, ci) => {
      const col = document.createElement("col");
      if (hasCustomWidths && colWidths[ci]) {
        col.style.width = `${colWidths[ci]}px`;
      }
      dbColgroup.appendChild(col);
      return col;
    });

    if (hasCustomWidths) {
      applyTotalTableWidth();
    } else {
      dbTableEl.style.width = "100%";
    }

    dbThead.innerHTML = "";
    const trHead = document.createElement("tr");
    cols.forEach((c, ci) => {
      const th = document.createElement("th");
      const ind = sortCol === ci ? `<span class="db-sort-ind">${sortAsc ? "▲" : "▼"}</span>` : "";
      th.innerHTML = `<span>${escapeHtml(c)}</span>${ind}<div class="col-resizer"></div>`;
      th.onclick = (e) => {
        if (e.target.classList.contains("col-resizer")) return;
        if (tab.sortCol === ci) {
          if (tab.sortAsc) tab.sortAsc = false;
          else tab.sortCol = -1;
        } else {
          tab.sortCol = ci;
          tab.sortAsc = true;
        }
        renderGrid();
      };
      const resizer = th.querySelector(".col-resizer");
      resizer.addEventListener("mousedown", (e) => {
        e.stopPropagation();
        e.preventDefault();
        const allThs = Array.from(trHead.children);
        if (Object.keys(colWidths).length === 0) {
          allThs.forEach((el, idx) => {
            const cw = Math.round(el.getBoundingClientRect().width);
            colWidths[idx] = cw;
            colEls[idx].style.width = `${cw}px`;
          });
          applyTotalTableWidth();
        }
        const startX = e.clientX;
        const startW = colWidths[ci] || Math.round(th.getBoundingClientRect().width);
        const onMove = (ev) => {
          const w = Math.max(28, Math.round(startW + (ev.clientX - startX)));
          colWidths[ci] = w;
          colEls[ci].style.width = `${w}px`;
          applyTotalTableWidth();
        };
        const onUp = () => {
          document.removeEventListener("mousemove", onMove);
          document.removeEventListener("mouseup", onUp);
        };
        document.addEventListener("mousemove", onMove);
        document.addEventListener("mouseup", onUp);
      });
      trHead.appendChild(th);
    });
    dbThead.appendChild(trHead);

    const q = dbRowFilter.value.trim().toLowerCase();
    let rows = q
      ? lastResult.rows.filter((r) =>
          r.some((v) => v !== null && v.toLowerCase().includes(q))
        )
      : [...lastResult.rows];

    if (sortCol >= 0) {
      rows.sort((a, b) => {
        const va = a[sortCol];
        const vb = b[sortCol];
        if (va === null && vb === null) return 0;
        if (va === null) return 1;
        if (vb === null) return -1;
        const na = Number(va);
        const nb = Number(vb);
        if (!Number.isNaN(na) && !Number.isNaN(nb) && va.trim() !== "" && vb.trim() !== "") {
          return sortAsc ? na - nb : nb - na;
        }
        return sortAsc ? va.localeCompare(vb) : vb.localeCompare(va);
      });
    }

    const pkIdx = cols.indexOf("id") >= 0 ? cols.indexOf("id") : 0;
    dbDeleteRowsBtn.disabled = !(activeTable && selectedRowPks.size > 0);
    if (dbAddRowBtn) dbAddRowBtn.disabled = Boolean(tab.isSql);
    if (dbCloneRowBtn) dbCloneRowBtn.disabled = !(activeTable && tab.selectedRowPks.size === 1);
    dbTbody.innerHTML = "";
    for (const r of rows) {
      const tr = document.createElement("tr");
      const pkVal = cols.length > 0 && r[pkIdx] !== null ? String(r[pkIdx]) : null;
      if (pkVal !== null && selectedRowPks.has(pkVal)) {
        tr.classList.add("selected");
      }
      if (pkVal !== null && tab.stagedDeletes?.has(pkVal)) {
        tr.classList.add("db-row-deleted");
      }
      tr.onclick = (e) => {
        if (!activeTable || pkVal === null) return;
        if (!e.ctrlKey && !e.metaKey) {
          selectedRowPks.clear();
          dbTbody.querySelectorAll("tr.selected").forEach((el) => el.classList.remove("selected"));
        }
        if (selectedRowPks.has(pkVal)) {
          selectedRowPks.delete(pkVal);
          tr.classList.remove("selected");
        } else {
          selectedRowPks.add(pkVal);
          tr.classList.add("selected");
        }
        dbDeleteRowsBtn.disabled = selectedRowPks.size === 0;
      };
      r.forEach((v, ci) => {
        const td = document.createElement("td");
        const stKey = pkVal !== null ? `${pkVal}::${cols[ci]}` : "";
        const stUpd = stKey && tab.stagedUpdates?.[stKey];
        if (stUpd) {
          td.classList.add("db-cell-dirty");
          td.title = `Было: ${stUpd.oldVal === null ? "NULL" : stUpd.oldVal}`;
        }
        if (v === null) {
          td.innerHTML = `<span class="db-null">NULL</span>`;
        } else if (!tab.fkMap?.[cols[ci]] && (v === "true" || v === "false")) {
          td.innerHTML = `<span class="${v === "true" ? "db-bool-true" : "db-bool-false"}">${v}</span>`;
          td.title = v;
        } else {
          td.textContent = v;
          if (!stUpd) td.title = v;
          const fk = tab.fkMap?.[cols[ci]];
          if (fk && !stUpd) {
            const fkBtn = document.createElement("button");
            fkBtn.type = "button";
            fkBtn.className = "db-fk-btn";
            fkBtn.textContent = "↗";
            fkBtn.title = `Перейти к ${fk.ref_table}.${fk.ref_column} = ${v}`;
            fkBtn.onclick = (e) => {
              e.stopPropagation();
              jumpToForeignKey(tab, fk, v);
            };
            td.appendChild(fkBtn);
          }
        }
        td.ondblclick = () => {
          const colName = cols[ci];
          dbCellTitle.textContent = `Ячейка: ${colName}`;
          dbCellNull.checked = v === null;
          dbCellText.disabled = v === null;
          dbCellText.value = v === null ? "" : v;
          setCellTreeMode(false);
          dbCellTreeSearch.value = "";
          const canSave = Boolean(activeTable && cols.length > 0 && r[0] !== null);
          if (canSave) {
            const [schema, table] = activeTable.split(".");
            const pkIdx = cols.indexOf("id") >= 0 ? cols.indexOf("id") : 0;
            editCtx = {
              tab,
              db: tab.db,
              schema,
              table,
              colName,
              pkCol: cols[pkIdx],
              pkVal: String(r[pkIdx]),
              rowRef: r,
              colIdx: ci,
            };
            dbCellSave.classList.remove("hidden");
          } else {
            editCtx = null;
            dbCellSave.classList.add("hidden");
          }
          dbCellModal.classList.remove("hidden");
          if (!dbCellText.disabled) dbCellText.focus();
        };
        td.oncontextmenu = (e) => {
          e.preventDefault();
          e.stopPropagation();
          ctxCell = { tab, cols, row: r, colIdx: ci, colName: cols[ci], val: v, pkCol: cols[pkIdx], pkVal };
          dbCellMenu.style.left = `${Math.min(e.clientX, window.innerWidth - 230)}px`;
          dbCellMenu.style.top = `${Math.min(e.clientY, window.innerHeight - 220)}px`;
          dbCellMenu.classList.remove("hidden");
        };
        tr.appendChild(td);
      });
      dbTbody.appendChild(tr);
    }
  }

  function escapeHtml(s) {
    return String(s)
      .replace(/&/g, "&amp;")
      .replace(/</g, "&lt;")
      .replace(/>/g, "&gt;")
      .replace(/"/g, "&quot;");
  }

  async function execSql(sql, tab) {
    if (!tab || !tab.db || !invoke) return;
    dbStatus.textContent = "Выполнение запроса...";
    try {
      const res = await invoke("db_query", { ip, database: tab.db, sql });
      tab.lastResult = res;
      if (activeTabId === tab.id) {
        renderGrid();
      }
      dbStatus.textContent = `Готово (${tab.title}): ${res.rows.length} строк за ${res.elapsed_ms} мс`;
    } catch (e) {
      dbStatus.textContent = `Ошибка: ${e}`;
    }
  }

  function loadTablePage(tab) {
    if (!tab || tab.isSql) return;
    const { schema, name } = { schema: tab.schema, name: tab.table };
    const whereClause = tab.whereSql && tab.whereSql.trim() ? ` WHERE ${tab.whereSql.trim()}` : "";
    const paged = tab.limitMode === "100" || tab.limitMode === "200" || tab.limitMode === "500";
    dbPrevPage.disabled = !paged || tab.page === 0;
    dbNextPage.disabled = !paged;
    let sql;
    if (tab.limitMode === "all") {
      sql = `SELECT * FROM "${schema}"."${name}"${whereClause};`;
    } else if (tab.limitMode === "last50") {
      sql = `SELECT * FROM "${schema}"."${name}"${whereClause} ORDER BY 1 DESC LIMIT 50;`;
    } else {
      const sz = Number(tab.limitMode) || 200;
      sql = `SELECT * FROM "${schema}"."${name}"${whereClause} LIMIT ${sz} OFFSET ${tab.page * sz};`;
    }
    execSql(sql, tab);
  }

  async function loadTables() {
    const db = dbSelect.value;
    if (!db || !invoke) return;
    dbStatus.textContent = `Загрузка таблиц ${db}...`;
    try {
      allTables = await invoke("db_list_tables", { ip, database: db });
      tablesByDb[db] = allTables;
      renderTables();
      dbStatus.textContent = `База ${db}: таблиц ${allTables.length}`;
    } catch (e) {
      dbStatus.textContent = `Ошибка таблиц: ${e}`;
    }
  }

  async function initDb() {
    if (!invoke) return;
    try {
      const dbs = await invoke("db_list_databases", { ip });
      dbSelect.innerHTML = dbs.map((d) => `<option value="${d}">${d}</option>`).join("");
      if (dbs.includes("catalog")) dbSelect.value = "catalog";
      await loadTables();
    } catch (e) {
      dbStatus.textContent = `Ошибка подключения: ${e}`;
    }
  }

  dbSelect.onchange = loadTables;
  dbLimitSelect.onchange = () => {
    const tab = activeTab();
    if (!tab) return;
    tab.limitMode = dbLimitSelect.value;
    tab.page = 0;
    loadTablePage(tab);
  };
  dbTableFilter.oninput = renderTables;
  dbRowFilter.oninput = () => {
    const tab = activeTab();
    if (!tab) return;
    tab.rowFilter = dbRowFilter.value;
    renderGrid();
  };
  document.getElementById("dbRefreshBtn").onclick = loadTables;
  dbToggleSqlBtn.onclick = () => {
    dbSqlPanel.classList.toggle("hidden");
    dbToggleSqlBtn.classList.toggle("active");
  };
  document.getElementById("dbRunSqlBtn").onclick = () =>
    runSqlFromConsole();
  dbSqlInput.addEventListener("keydown", (e) => {
    if (e.ctrlKey && e.key === "Enter") {
      e.preventDefault();
      runSqlFromConsole();
    }
  });
  document.getElementById("dbPrevPage").onclick = () => {
    const tab = activeTab();
    if (!tab || tab.isSql || tab.page === 0) return;
    tab.page -= 1;
    loadTablePage(tab);
  };
  document.getElementById("dbNextPage").onclick = () => {
    const tab = activeTab();
    if (!tab || tab.isSql) return;
    tab.page += 1;
    loadTablePage(tab);
  };

  document.addEventListener("click", () => dbCellMenu.classList.add("hidden"));

  const applyWhere = () => {
    const tab = activeTab();
    if (!tab || tab.isSql) return;
    tab.whereSql = dbWhereInput.value.trim();
    tab.page = 0;
    loadTablePage(tab);
  };
  document.getElementById("dbWhereApplyBtn").onclick = applyWhere;
  document.getElementById("dbWhereClearBtn").onclick = () => {
    dbWhereInput.value = "";
    applyWhere();
  };
  dbWhereInput.addEventListener("keydown", (e) => {
    if (e.key === "Enter") applyWhere();
  });

  document.getElementById("dbCtxFilterVal").onclick = () => {
    if (!ctxCell || ctxCell.tab.isSql) return;
    const expr = ctxCell.val === null
      ? `"${ctxCell.colName}" IS NULL`
      : `"${ctxCell.colName}" = '${String(ctxCell.val).replace(/'/g, "''")}'`;
    dbWhereInput.value = expr;
    ctxCell.tab.whereSql = expr;
    ctxCell.tab.page = 0;
    loadTablePage(ctxCell.tab);
  };
  document.getElementById("dbCtxCopyVal").onclick = () => {
    if (!ctxCell) return;
    navigator.clipboard?.writeText(ctxCell.val === null ? "NULL" : String(ctxCell.val));
    dbStatus.textContent = "Значение скопировано";
  };
  document.getElementById("dbCtxCopyJson").onclick = () => {
    if (!ctxCell) return;
    const obj = {};
    ctxCell.cols.forEach((c, i) => { obj[c] = ctxCell.row[i]; });
    navigator.clipboard?.writeText(JSON.stringify(obj, null, 2));
    dbStatus.textContent = "Строка скопирована как JSON";
  };
  document.getElementById("dbCtxCopyInsert").onclick = () => {
    if (!ctxCell) return;
    const tName = ctxCell.tab.schema ? `"${ctxCell.tab.schema}"."${ctxCell.tab.table}"` : "table_name";
    const colList = ctxCell.cols.map((c) => `"${c}"`).join(", ");
    const valList = ctxCell.row.map((v) => v === null ? "NULL" : `'${String(v).replace(/'/g, "''")}'`).join(", ");
    navigator.clipboard?.writeText(`INSERT INTO ${tName} (${colList}) VALUES (${valList});`);
    dbStatus.textContent = "SQL INSERT скопирован";
  };
  document.getElementById("dbCtxSetNull").onclick = async () => {
    if (!ctxCell || ctxCell.tab.isSql || ctxCell.pkVal === null || !invoke) return;
    if (safeMode) {
      stageCellUpdate(ctxCell.tab, {
        pkCol: ctxCell.pkCol, pkVal: ctxCell.pkVal, colName: ctxCell.colName,
        colIdx: ctxCell.colIdx, rowRef: ctxCell.row,
      }, null);
      dbStatus.textContent = `В очереди (Safe Mode): NULL для "${ctxCell.colName}"`;
      return;
    }
    try {
      await invoke("db_update_cell", {
        ip,
        database: ctxCell.tab.db,
        schema: ctxCell.tab.schema,
        table: ctxCell.tab.table,
        column: ctxCell.colName,
        newValue: null,
        pkColumn: ctxCell.pkCol,
        pkValue: ctxCell.pkVal,
      });
      ctxCell.row[ctxCell.colIdx] = null;
      renderGrid();
      dbStatus.textContent = `Установлен NULL для "${ctxCell.colName}"`;
    } catch (e) {
      dbStatus.textContent = `Ошибка: ${e}`;
    }
  };
  document.getElementById("dbCtxDeleteRow").onclick = async () => {
    if (!ctxCell || ctxCell.tab.isSql || ctxCell.pkVal === null || !invoke) return;
    const tab = ctxCell.tab;
    if (safeMode) {
      if (!tab.stagedDeletes) tab.stagedDeletes = new Set();
      if (tab.stagedDeletes.has(ctxCell.pkVal)) tab.stagedDeletes.delete(ctxCell.pkVal);
      else tab.stagedDeletes.add(ctxCell.pkVal);
      updateStagedButtons();
      renderGrid();
      dbStatus.textContent = `В очереди (Safe Mode): удаление ${tab.stagedDeletes.size} строк`;
      return;
    }
    if (!confirm(`Удалить строку (${ctxCell.pkCol} = ${ctxCell.pkVal})?`)) return;
    try {
      await invoke("db_delete_rows", {
        ip,
        database: ctxCell.tab.db,
        schema: ctxCell.tab.schema,
        table: ctxCell.tab.table,
        pkColumn: ctxCell.pkCol,
        pkValues: [ctxCell.pkVal],
      });
      loadTablePage(ctxCell.tab);
    } catch (e) {
      dbStatus.textContent = `Ошибка удаления: ${e}`;
    }
  };

  const dbSqlHistory = document.getElementById("dbSqlHistory");
  const SQL_HIST_KEY = "cc_db_sql_history";

  function loadSqlHistory() {
    try {
      const arr = JSON.parse(localStorage.getItem(SQL_HIST_KEY) || "[]");
      return Array.isArray(arr) ? arr : [];
    } catch {
      return [];
    }
  }

  function renderSqlHistory() {
    if (!dbSqlHistory) return;
    const list = loadSqlHistory();
    dbSqlHistory.innerHTML = `<option value="">История SQL (${list.length})...</option>`;
    list.forEach((q, i) => {
      const opt = document.createElement("option");
      opt.value = String(i);
      const shortQ = q.replace(/\s+/g, " ").trim();
      opt.textContent = shortQ.length > 60 ? shortQ.slice(0, 57) + "..." : shortQ;
      opt.title = q;
      dbSqlHistory.appendChild(opt);
    });
  }

  function pushSqlHistory(sql) {
    const clean = String(sql || "").trim();
    if (!clean) return;
    const list = loadSqlHistory().filter((x) => x !== clean);
    list.unshift(clean);
    localStorage.setItem(SQL_HIST_KEY, JSON.stringify(list.slice(0, 30)));
    renderSqlHistory();
  }

  dbSqlHistory?.addEventListener("change", () => {
    const list = loadSqlHistory();
    const idx = Number(dbSqlHistory.value);
    if (!Number.isNaN(idx) && list[idx]) {
      dbSqlInput.value = list[idx];
      dbSqlInput.focus();
    }
    dbSqlHistory.value = "";
  });

  renderSqlHistory();

  document.getElementById("dbExportCsvBtn").onclick = () => {
    const tab = activeTab();
    if (!tab || !tab.lastResult) return;
    const { columns, rows } = tab.lastResult;
    const esc = (v) => {
      if (v === null || v === undefined) return "";
      const s = String(v);
      return /[",\r\n;]/.test(s) ? `"${s.replace(/"/g, '""')}"` : s;
    };
    const lines = [columns.map(esc).join(",")];
    for (const r of rows) {
      lines.push(r.map(esc).join(","));
    }
    const blob = new Blob(["\uFEFF" + lines.join("\r\n")], { type: "text/csv;charset=utf-8;" });
    const url = URL.createObjectURL(blob);
    const a = document.createElement("a");
    a.href = url;
    a.download = `${tab.db}_${tab.table || "sql_result"}.csv`;
    a.click();
    setTimeout(() => URL.revokeObjectURL(url), 1000);
    dbStatus.textContent = `Экспортировано строк: ${rows.length}`;
  };

  async function loadTableMeta(tab) {
    if (!tab || tab.isSql || tab.tableMeta || !invoke) return;
    try {
      tab.tableMeta = await invoke("db_table_meta", {
        ip,
        database: tab.db,
        schema: tab.schema,
        table: tab.table,
      });
      if (activeTabId === tab.id) renderGrid();
    } catch (_e) {}
  }

  function runSqlFromConsole() {
    runSqlWithParams(dbSqlInput.value);
  }

  const SNIPPETS_KEY = "cc_db_sql_snippets";
  const DEFAULT_SNIPPETS = [
    {
      name: "Свойство в catalog (по ключу)",
      sql: "SELECT property_key, property_value, description FROM public.sales_management_properties WHERE property_key ILIKE '%{{key}}%';",
    },
    {
      name: "Чек в cash (по номеру)",
      sql: "SELECT * FROM public.ch_purchase WHERE number = {{number}} ORDER BY id DESC LIMIT 20;",
    },
    {
      name: "Кассир в user (по табельному)",
      sql: "SELECT * FROM public.us_user WHERE tab_num = '{{tab_num}}';",
    },
  ];

  const dbSqlSnippets = document.getElementById("dbSqlSnippets");
  const dbParamsModal = document.getElementById("dbParamsModal");
  const dbParamsTitle = document.getElementById("dbParamsTitle");
  const dbParamsFields = document.getElementById("dbParamsFields");
  let lastPickedSnippetIdx = -1;
  let pendingParamRun = null;

  function loadSnippets() {
    try {
      const raw = localStorage.getItem(SNIPPETS_KEY);
      if (raw === null) {
        localStorage.setItem(SNIPPETS_KEY, JSON.stringify(DEFAULT_SNIPPETS));
        return [...DEFAULT_SNIPPETS];
      }
      const arr = JSON.parse(raw);
      return Array.isArray(arr) ? arr : [];
    } catch {
      return [...DEFAULT_SNIPPETS];
    }
  }

  function saveSnippets(list) {
    localStorage.setItem(SNIPPETS_KEY, JSON.stringify(list));
  }

  function renderSnippets() {
    if (!dbSqlSnippets) return;
    const list = loadSnippets();
    dbSqlSnippets.innerHTML = `<option value="">Сниппеты (${list.length})...</option>`;
    list.forEach((sn, idx) => {
      const opt = document.createElement("option");
      opt.value = String(idx);
      opt.textContent = sn.name;
      opt.title = sn.sql;
      dbSqlSnippets.appendChild(opt);
    });
  }

  function extractSqlParams(sql) {
    const vars = [];
    const seen = new Set();
    const re = /\{\{\s*([a-zA-Z0-9_а-яА-ЯёЁ-]+)\s*\}\}/g;
    let m;
    while ((m = re.exec(sql)) !== null) {
      if (!seen.has(m[1])) {
        seen.add(m[1]);
        vars.push(m[1]);
      }
    }
    return vars;
  }

  function runSqlWithParams(sql, titleText = "SQL запрос") {
    const vars = extractSqlParams(sql);
    const executeFinal = (finalSql) => {
      pushSqlHistory(finalSql);
      const db = dbSelect.value;
      const tabId = `sql:${db}`;
      let tab = dbTabs.find((t) => t.id === tabId);
      if (!tab) {
        tab = {
          id: tabId, db, schema: "", table: "", title: titleText,
          isSql: true, page: 0, limitMode: "200", sortCol: -1, sortAsc: true,
          rowFilter: "", whereSql: "", colWidths: {}, lastResult: null, selectedRowPks: new Set(),
          stagedUpdates: {}, stagedDeletes: new Set(),
        };
        dbTabs.push(tab);
      } else {
        tab.title = titleText;
      }
      activeTabId = tab.id;
      renderDbTabs();
      execSql(finalSql, tab);
    };

    if (vars.length === 0) {
      executeFinal(sql);
      return;
    }

    dbParamsTitle.textContent = titleText;
    dbParamsFields.innerHTML = "";
    vars.forEach((vName) => {
      const lbl = document.createElement("label");
      lbl.className = "field-label";
      lbl.innerHTML = `${escapeHtml(vName)}: <input type="text" data-vname="${escapeHtml(vName)}" placeholder="Введите ${escapeHtml(vName)}..." />`;
      dbParamsFields.appendChild(lbl);
    });

    pendingParamRun = () => {
      let filled = sql;
      dbParamsFields.querySelectorAll("input[data-vname]").forEach((inp) => {
        const name = inp.dataset.vname;
        const safeVal = String(inp.value || "").replace(/'/g, "''");
        filled = filled.replace(new RegExp(`\\{\\{\\s*${name}\\s*\\}\\}`, "g"), safeVal);
      });
      dbParamsModal.classList.add("hidden");
      pendingParamRun = null;
      executeFinal(filled);
    };

    dbParamsModal.classList.remove("hidden");
    const firstInp = dbParamsFields.querySelector("input");
    firstInp?.focus();
    dbParamsFields.querySelectorAll("input").forEach((inp) => {
      inp.onkeydown = (e) => {
        if (e.key === "Enter" && pendingParamRun) {
          e.preventDefault();
          pendingParamRun();
        }
      };
    });
  }

  document.getElementById("dbParamsRunBtn").onclick = () => pendingParamRun?.();
  document.getElementById("dbParamsCancelBtn").onclick = () => {
    dbParamsModal.classList.add("hidden");
    pendingParamRun = null;
  };

  dbSqlSnippets?.addEventListener("change", () => {
    const idx = Number(dbSqlSnippets.value);
    const list = loadSnippets();
    if (!Number.isNaN(idx) && list[idx]) {
      lastPickedSnippetIdx = idx;
      dbSqlInput.value = list[idx].sql;
      dbSqlInput.focus();
    }
  });

  document.getElementById("dbSaveSnippetBtn").onclick = () => {
    const sql = dbSqlInput.value.trim();
    if (!sql) return;
    const name = prompt("Название сниппета:", "");
    if (!name || !name.trim()) return;
    const list = loadSnippets().filter((s) => s.name !== name.trim());
    list.unshift({ name: name.trim(), sql });
    saveSnippets(list);
    renderSnippets();
    lastPickedSnippetIdx = 0;
    dbStatus.textContent = `Сниппет «${name.trim()}» сохранён`;
  };

  document.getElementById("dbDelSnippetBtn").onclick = () => {
    const list = loadSnippets();
    if (lastPickedSnippetIdx < 0 || !list[lastPickedSnippetIdx]) {
      dbStatus.textContent = "Сначала выберите сниппет из списка";
      return;
    }
    const removed = list.splice(lastPickedSnippetIdx, 1)[0];
    saveSnippets(list);
    lastPickedSnippetIdx = -1;
    renderSnippets();
    dbStatus.textContent = `Сниппет «${removed.name}» удалён`;
  };

  renderSnippets();

  const dbOmniModal = document.getElementById("dbOmniModal");
  const dbOmniInput = document.getElementById("dbOmniInput");
  const dbOmniList = document.getElementById("dbOmniList");
  let omniItems = [];
  let omniIdx = 0;

  function buildOmniItems(q) {
    const query = q.trim().toLowerCase();
    const out = [];

    for (const t of dbTabs) {
      const text = `${t.db}.${t.title}`;
      if (!query || text.toLowerCase().includes(query)) {
        out.push({
          title: t.title,
          tag: `Вкладка · ${t.db}`,
          run: () => switchDbTab(t.id),
        });
      }
    }

    const dbsOrder = [dbSelect.value, ...Object.keys(tablesByDb).filter((d) => d !== dbSelect.value)];
    for (const db of dbsOrder) {
      const list = tablesByDb[db] || [];
      for (const tbl of list) {
        const full = `${tbl.schema}.${tbl.name}`;
        const label = tbl.schema === "public" ? tbl.name : full;
        if (query && !full.toLowerCase().includes(query) && !db.toLowerCase().includes(query)) continue;
        const isPin = pinnedTables.has(`${db}:${full}`);
        out.push({
          title: isPin ? `★ ${label}` : label,
          tag: db,
          pin: isPin,
          run: async () => {
            if (db !== dbSelect.value) {
              dbSelect.value = db;
              await loadTables();
            }
            openTableTab(tbl.schema, tbl.name);
          },
        });
      }
    }

    for (const sn of loadSnippets()) {
      if (query && !sn.name.toLowerCase().includes(query) && !sn.sql.toLowerCase().includes(query)) continue;
      out.push({
        title: sn.name,
        tag: "Сниппет",
        run: () => {
          dbSqlPanel.classList.remove("hidden");
          dbToggleSqlBtn.classList.add("active");
          dbSqlInput.value = sn.sql;
          runSqlWithParams(sn.sql, sn.name);
        },
      });
    }

    for (const sql of loadSqlHistory()) {
      if (query && !sql.toLowerCase().includes(query)) continue;
      const shortSql = sql.replace(/\s+/g, " ").trim();
      out.push({
        title: shortSql.length > 58 ? shortSql.slice(0, 55) + "..." : shortSql,
        tag: "SQL",
        run: () => {
          dbSqlPanel.classList.remove("hidden");
          dbToggleSqlBtn.classList.add("active");
          dbSqlInput.value = sql;
          dbSqlInput.focus();
        },
      });
    }

    return out.slice(0, 40);
  }

  function renderOmniList() {
    omniItems = buildOmniItems(dbOmniInput.value);
    if (omniIdx >= omniItems.length) omniIdx = 0;
    dbOmniList.innerHTML = "";
    if (omniItems.length === 0) {
      dbOmniList.innerHTML = `<div style="padding:12px;color:var(--text-secondary);font-size:12px;">Ничего не найдено</div>`;
      return;
    }
    omniItems.forEach((it, idx) => {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "db-omni-item" + (idx === omniIdx ? " active" : "");
      btn.innerHTML = `<span>${escapeHtml(it.title)}</span><span class="db-omni-tag">${escapeHtml(it.tag)}</span>`;
      btn.onclick = () => {
        dbOmniModal.classList.add("hidden");
        it.run();
      };
      dbOmniList.appendChild(btn);
    });
    dbOmniList.querySelector(".db-omni-item.active")?.scrollIntoView({ block: "nearest" });
  }

  function openOmnibar() {
    dbOmniInput.value = "";
    omniIdx = 0;
    renderOmniList();
    dbOmniModal.classList.remove("hidden");
    dbOmniInput.focus();
  }

  document.getElementById("dbOmniBtn")?.addEventListener("click", openOmnibar);
  dbOmniModal.addEventListener("click", (e) => {
    if (e.target === dbOmniModal) dbOmniModal.classList.add("hidden");
  });
  dbOmniInput.addEventListener("input", () => {
    omniIdx = 0;
    renderOmniList();
  });
  dbOmniInput.addEventListener("keydown", (e) => {
    if (e.key === "ArrowDown") {
      e.preventDefault();
      if (omniItems.length) {
        omniIdx = (omniIdx + 1) % omniItems.length;
        renderOmniList();
      }
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      if (omniItems.length) {
        omniIdx = (omniIdx - 1 + omniItems.length) % omniItems.length;
        renderOmniList();
      }
    } else if (e.key === "Enter") {
      e.preventDefault();
      if (omniItems[omniIdx]) {
        dbOmniModal.classList.add("hidden");
        omniItems[omniIdx].run();
      }
    } else if (e.key === "Escape") {
      dbOmniModal.classList.add("hidden");
    }
  });

  document.addEventListener("keydown", (e) => {
    if ((e.ctrlKey || e.metaKey) && e.code === "KeyK") {
      e.preventDefault();
      openOmnibar();
    }
  });

  async function loadTableForeignKeys(tab) {
    if (!tab || tab.isSql || tab.fkMap || !invoke) return;
    try {
      const list = await invoke("db_foreign_keys", {
        ip,
        database: tab.db,
        schema: tab.schema,
        table: tab.table,
      });
      const map = {};
      for (const fk of list || []) {
        map[fk.column_name] = fk;
      }
      tab.fkMap = map;
      if (activeTabId === tab.id && Object.keys(map).length > 0) {
        renderGrid();
      }
    } catch (_e) {}
  }

  function jumpToForeignKey(tab, fk, val) {
    if (!fk || val === null || val === undefined) return;
    const targetDb = tab.db;
    if (dbSelect.value !== targetDb) {
      dbSelect.value = targetDb;
      loadTables();
    }
    const id = `${targetDb}:${fk.ref_schema}.${fk.ref_table}`;
    let targetTab = dbTabs.find((t) => t.id === id);
    const expr = `"${fk.ref_column}" = '${String(val).replace(/'/g, "''")}'`;
    if (!targetTab) {
      targetTab = {
        id,
        db: targetDb,
        schema: fk.ref_schema,
        table: fk.ref_table,
        title: fk.ref_schema === "public" ? fk.ref_table : `${fk.ref_schema}.${fk.ref_table}`,
        isSql: false,
        page: 0,
        limitMode: "200",
        sortCol: -1,
        sortAsc: true,
        rowFilter: "",
        whereSql: expr,
        colWidths: {},
        lastResult: null,
        selectedRowPks: new Set(),
        stagedUpdates: {},
        stagedDeletes: new Set(),
      };
      dbTabs.push(targetTab);
      loadTableMeta(targetTab);
      loadTableForeignKeys(targetTab);
    } else {
      targetTab.whereSql = expr;
      targetTab.page = 0;
    }
    activeTabId = targetTab.id;
    dbWhereInput.value = expr;
    dbRowFilter.value = targetTab.rowFilter || "";
    dbLimitSelect.value = targetTab.limitMode || "200";
    renderDbTabs();
    renderTables();
    loadTablePage(targetTab);
  }

  const dbSafeModeChk = document.getElementById("dbSafeModeChk");
  const dbCommitBtn = document.getElementById("dbCommitBtn");
  const dbDiscardBtn = document.getElementById("dbDiscardBtn");

  let safeMode = localStorage.getItem("cc_db_safe_mode") !== "0";
  dbSafeModeChk.checked = safeMode;
  dbSafeModeChk.onchange = () => {
    safeMode = dbSafeModeChk.checked;
    localStorage.setItem("cc_db_safe_mode", safeMode ? "1" : "0");
    dbStatus.textContent = safeMode
      ? "Safe Mode включён: правки накапливаются до нажатия «Применить»"
      : "Safe Mode выключен: правки применяются сразу";
  };

  function updateStagedButtons() {
    const tab = activeTab();
    if (!tab || tab.isSql) {
      dbCommitBtn.classList.add("hidden");
      dbDiscardBtn.classList.add("hidden");
      return;
    }
    const updCnt = Object.keys(tab.stagedUpdates || {}).length;
    const delCnt = (tab.stagedDeletes || new Set()).size;
    const total = updCnt + delCnt;
    dbCommitBtn.classList.toggle("hidden", total === 0);
    dbDiscardBtn.classList.toggle("hidden", total === 0);
    dbCommitBtn.textContent = `Применить (${total})`;
  }

  function stageCellUpdate(tab, ctx, newVal) {
    if (!tab.stagedUpdates) tab.stagedUpdates = {};
    const key = `${ctx.pkVal}::${ctx.colName}`;
    const prev = tab.stagedUpdates[key];
    const origVal = prev ? prev.oldVal : ctx.rowRef[ctx.colIdx];
    ctx.rowRef[ctx.colIdx] = newVal;
    if (newVal === origVal) {
      delete tab.stagedUpdates[key];
    } else {
      tab.stagedUpdates[key] = {
        pkCol: ctx.pkCol,
        pkVal: ctx.pkVal,
        colName: ctx.colName,
        colIdx: ctx.colIdx,
        oldVal: origVal,
        newVal,
        rowRef: ctx.rowRef,
      };
    }
    updateStagedButtons();
    renderGrid();
  }

  dbDiscardBtn.onclick = () => {
    const tab = activeTab();
    if (!tab) return;
    for (const u of Object.values(tab.stagedUpdates || {})) {
      u.rowRef[u.colIdx] = u.oldVal;
    }
    tab.stagedUpdates = {};
    tab.stagedDeletes = new Set();
    updateStagedButtons();
    renderGrid();
    dbStatus.textContent = "Накопленные правки отменены";
  };

  dbCommitBtn.onclick = async () => {
    const tab = activeTab();
    if (!tab || tab.isSql || !invoke) return;
    const updates = Object.values(tab.stagedUpdates || {});
    const deletes = Array.from(tab.stagedDeletes || []);
    if (updates.length === 0 && deletes.length === 0) return;

    const preview = [];
    for (const u of updates) {
      const valSql = u.newVal === null ? "NULL" : `'${String(u.newVal).replace(/'/g, "''")}'`;
      preview.push(`UPDATE "${tab.schema}"."${tab.table}" SET "${u.colName}" = ${valSql} WHERE "${u.pkCol}" = '${u.pkVal}';`);
    }
    if (deletes.length > 0) {
      const pkCol = tab.lastResult.columns.includes("id") ? "id" : tab.lastResult.columns[0];
      preview.push(`DELETE FROM "${tab.schema}"."${tab.table}" WHERE "${pkCol}" IN (${deletes.map((d) => `'${d}'`).join(", ")});`);
    }

    if (!confirm(`Применить изменения в БД ${tab.db}?\n\n${preview.slice(0, 12).join("\n")}${preview.length > 12 ? `\n... и ещё ${preview.length - 12}` : ""}`)) {
      return;
    }

    try {
      for (const u of updates) {
        await invoke("db_update_cell", {
          ip,
          database: tab.db,
          schema: tab.schema,
          table: tab.table,
          column: u.colName,
          newValue: u.newVal,
          pkColumn: u.pkCol,
          pkValue: u.pkVal,
        });
      }
      if (deletes.length > 0) {
        const pkCol = tab.lastResult.columns.includes("id") ? "id" : tab.lastResult.columns[0];
        await invoke("db_delete_rows", {
          ip,
          database: tab.db,
          schema: tab.schema,
          table: tab.table,
          pkColumn: pkCol,
          pkValues: deletes,
        });
      }
      tab.stagedUpdates = {};
      tab.stagedDeletes = new Set();
      updateStagedButtons();
      dbStatus.textContent = `Применено: ${updates.length} обновлений, ${deletes.length} удалений`;
      loadTablePage(tab);
    } catch (e) {
      dbStatus.textContent = `Ошибка применения: ${e}`;
    }
  };

  initDb();
}

function mountStandaloneKeyboard(ip, theme, modelHint) {
  const activeTheme = theme || localStorage.getItem("cc_theme") || "light";
  document.documentElement.setAttribute("data-theme", activeTheme);
  window.__TAURI__?.event?.listen?.("cc-theme-changed", (ev) => {
    const next = ev?.payload?.theme;
    if (next) document.documentElement.setAttribute("data-theme", next);
  });

  document.body.innerHTML = `
    <div class="kb-shell">
      <div class="modal-head settings-head">
        <div class="kb-head-left">
          <h3 id="kbStandaloneTitle">Клавиатура POS — ${ip}</h3>
          <select id="kbStandaloneModel"></select>
          <button type="button" class="ui-btn" id="kbStandaloneEdit">Редактировать кнопки</button>
        </div>
      </div>
      <div class="kb-body">
        <div class="kb-grid" id="kbStandaloneGrid"></div>
        <div class="kb-edit-bar hidden" id="kbStandaloneEditBar">
          <span>Кнопка <b id="kbStandaloneEditName">btn_0</b>:</span>
          <input id="kbStandaloneEditText" type="text" placeholder="Подпись на кнопке" />
          <input id="kbStandaloneEditAction" type="text" placeholder="Действие (F1, Ctrl+Alt+Delete, Enter...)" />
          <button type="button" class="ui-btn primary" id="kbStandaloneApply">Применить</button>
          <button type="button" class="ui-btn" id="kbStandaloneSave">Сохранить раскладку</button>
        </div>
      </div>
      <div class="kb-footer" id="kbStandaloneStatus">Клик по кнопке отправляет нажатие на кассу (xdotool).</div>
    </div>
  `;

  const modelSelect = document.getElementById("kbStandaloneModel");
  const grid = document.getElementById("kbStandaloneGrid");
  const editBar = document.getElementById("kbStandaloneEditBar");
  const editName = document.getElementById("kbStandaloneEditName");
  const editText = document.getElementById("kbStandaloneEditText");
  const editAction = document.getElementById("kbStandaloneEditAction");
  const statusEl = document.getElementById("kbStandaloneStatus");
  const toggleEdit = document.getElementById("kbStandaloneEdit");

  const st = { stem: "csi_hengyu_s84e", rows: 7, cols: 12, buttons: [], editMode: false, selectedIndex: -1 };

  const renderGrid = () => {
    grid.innerHTML = "";
    grid.style.gridTemplateColumns = `repeat(${st.cols}, minmax(54px, 1fr))`;
    st.buttons.forEach((btn, idx) => {
      const el = document.createElement("button");
      el.type = "button";
      const hasAction = Boolean((btn.action || "").trim());
      el.className = "kb-key" + (!btn.text && !hasAction ? " empty" : "") + (st.selectedIndex === idx ? " selected" : "");
      el.title = hasAction ? `Действие: ${btn.action}` : "Не назначена";

      const lbl = document.createElement("span");
      lbl.className = "kb-key-lbl";
      lbl.textContent = btn.text || (hasAction ? btn.action : "—");
      el.appendChild(lbl);

      if (hasAction && btn.text && btn.text !== btn.action) {
        const act = document.createElement("span");
        act.className = "kb-key-act";
        act.textContent = btn.action;
        el.appendChild(act);
      }

      el.onclick = async () => {
        if (st.editMode) {
          st.selectedIndex = idx;
          editName.textContent = btn.name || `btn_${idx}`;
          editText.value = btn.text || "";
          editAction.value = btn.action || "";
          renderGrid();
          return;
        }
        if (!hasAction) {
          statusEl.textContent = "Кнопка не назначена (включите режим редактирования)";
          return;
        }
        if (!invoke) return;
        statusEl.textContent = `${ip}: отправка ${btn.action}...`;
        try {
          statusEl.textContent = await invoke("kb_send_key", { ip, action: btn.action });
        } catch (e) {
          statusEl.textContent = String(e);
        }
      };
      grid.appendChild(el);
    });
  };

  const applyDto = (dto) => {
    st.stem = dto.stem;
    st.rows = dto.rows;
    st.cols = dto.cols;
    st.buttons = dto.buttons || [];
    st.selectedIndex = -1;
    renderGrid();
  };

  (async () => {
    if (!invoke) return;
    try {
      const dto = await invoke("kb_get_layouts", { modelHint: modelHint || null });
      modelSelect.innerHTML = "";
      (dto.models || []).forEach((m) => {
        const opt = document.createElement("option");
        opt.value = m.stem;
        opt.textContent = `${m.display_name} (${m.rows}×${m.cols})`;
        modelSelect.appendChild(opt);
      });
      modelSelect.value = dto.stem;
      applyDto(dto);
      statusEl.textContent = modelHint
        ? `Модель кассы: ${modelHint} → ${dto.display_name}`
        : `Раскладка: ${dto.display_name}`;
    } catch (e) {
      statusEl.textContent = `Ошибка загрузки: ${e}`;
    }
  })();

  modelSelect.onchange = async () => {
    if (!invoke) return;
    try {
      const dto = await invoke("kb_load_layout", { stem: modelSelect.value });
      applyDto(dto);
      statusEl.textContent = `Раскладка: ${dto.display_name}`;
    } catch (e) {
      statusEl.textContent = String(e);
    }
  };

  toggleEdit.onclick = () => {
    st.editMode = !st.editMode;
    toggleEdit.textContent = st.editMode ? "Режим оператора" : "Редактировать кнопки";
    editBar.classList.toggle("hidden", !st.editMode);
    if (!st.editMode) st.selectedIndex = -1;
    renderGrid();
  };

  document.getElementById("kbStandaloneApply").onclick = () => {
    if (st.selectedIndex < 0 || !st.buttons[st.selectedIndex]) return;
    st.buttons[st.selectedIndex].text = editText.value;
    st.buttons[st.selectedIndex].action = editAction.value.trim();
    renderGrid();
    statusEl.textContent = "Кнопка обновлена (не забудьте сохранить раскладку)";
  };

  document.getElementById("kbStandaloneSave").onclick = async () => {
    if (!invoke) return;
    try {
      await invoke("kb_save_layout", { stem: st.stem, buttons: st.buttons });
      statusEl.textContent = `Раскладка ${st.stem} сохранена`;
    } catch (e) {
      statusEl.textContent = `Ошибка сохранения: ${e}`;
    }
  };
}

function mountStandaloneVnc(ip, theme, defaultDepth) {
  const activeTheme = theme || localStorage.getItem("cc_theme") || "light";
  document.documentElement.setAttribute("data-theme", activeTheme);
  window.__TAURI__?.event?.listen?.("cc-theme-changed", (ev) => {
    const next = ev?.payload?.theme;
    if (next) document.documentElement.setAttribute("data-theme", next);
  });
  let depth = Number(defaultDepth) || 8;
  let connected = false;
  let pointerMaskLocal = 0;

  document.body.innerHTML = `
    <div class="vnc-shell">
      <header class="vnc-shell-bar">
        <div class="vnc-shell-controls">
          <strong style="margin-right:8px;">VNC — ${ip}</strong>
          <button type="button" class="depth-btn ${depth === 8 ? "active" : ""}" data-vdepth="8">8 бит</button>
          <button type="button" class="depth-btn ${depth === 16 ? "active" : ""}" data-vdepth="16">16 бит</button>
          <button type="button" class="depth-btn ${depth === 32 ? "active" : ""}" data-vdepth="32">32 бит</button>
          <button type="button" class="ui-btn" id="vncSoloReconnect">Переподключить</button>
          <button type="button" class="ui-btn" id="vncSoloFullscreen">Полный экран</button>
        </div>
        <span class="vnc-shell-status" id="vncSoloStatus">Подключение...</span>
      </header>
      <div class="vnc-shell-stage" id="vncSoloStage">
        <canvas id="vncSoloCanvas" tabindex="0"></canvas>
      </div>
    </div>
  `;

  const canvas = document.getElementById("vncSoloCanvas");
  const ctx = canvas.getContext("2d");
  const statusEl = document.getElementById("vncSoloStatus");
  const stage = document.getElementById("vncSoloStage");

  async function doConnect() {
    if (!invoke) return;
    statusEl.textContent = "Запуск x11vnc и подключение...";
    try {
      await invoke("vnc_connect", { ip, depth });
      connected = true;
      statusEl.textContent = `Подключено (${depth} бит)`;
      canvas.focus();
    } catch (e) {
      connected = false;
      statusEl.textContent = `Ошибка: ${e}`;
    }
  }

  function toFb(e) {
    const rect = canvas.getBoundingClientRect();
    if (!rect.width || !rect.height || !canvas.width || !canvas.height) return { x: 0, y: 0 };
    const rx = ((e.clientX - rect.left) / rect.width) * canvas.width;
    const ry = ((e.clientY - rect.top) / rect.height) * canvas.height;
    return {
      x: Math.max(0, Math.min(canvas.width - 1, Math.round(rx))),
      y: Math.max(0, Math.min(canvas.height - 1, Math.round(ry))),
    };
  }

  function sendPtr(e) {
    if (!invoke || !connected) return;
    const { x, y } = toFb(e);
    invoke("vnc_pointer", { ip, x, y, mask: pointerMaskLocal });
  }

  canvas.addEventListener("mousedown", (e) => {
    canvas.focus();
    soloBoost();
    if (e.button === 0) pointerMaskLocal |= 1;
    else if (e.button === 1) pointerMaskLocal |= 2;
    else if (e.button === 2) pointerMaskLocal |= 4;
    sendPtr(e);
  });
  canvas.addEventListener("mouseup", (e) => {
    if (e.button === 0) pointerMaskLocal &= ~1;
    else if (e.button === 1) pointerMaskLocal &= ~2;
    else if (e.button === 2) pointerMaskLocal &= ~4;
    sendPtr(e);
  });
  let soloLastMoveTs = 0;
  canvas.addEventListener("mousemove", (e) => {
    const now = performance.now();
    if (now - soloLastMoveTs < 16) return;
    soloLastMoveTs = now;
    soloBoost();
    sendPtr(e);
  });
  canvas.addEventListener("wheel", (e) => {
    if (!invoke || !connected) return;
    e.preventDefault();
    soloBoost();
    const { x, y } = toFb(e);
    const wheelBit = e.deltaY < 0 ? 8 : 16;
    invoke("vnc_pointer", { ip, x, y, mask: pointerMaskLocal | wheelBit });
    invoke("vnc_pointer", { ip, x, y, mask: pointerMaskLocal });
  }, { passive: false });
  canvas.addEventListener("contextmenu", (e) => e.preventDefault());
  canvas.addEventListener("keydown", (e) => {
    if (!invoke || !connected) return;
    soloBoost();
    const ks = keyToKeysym(e);
    if (ks) {
      e.preventDefault();
      invoke("vnc_key", { ip, keysym: ks, down: true });
    }
  });
  canvas.addEventListener("keyup", (e) => {
    if (!invoke || !connected) return;
    const ks = keyToKeysym(e);
    if (ks) {
      e.preventDefault();
      invoke("vnc_key", { ip, keysym: ks, down: false });
    }
  });

  document.querySelectorAll("[data-vdepth]").forEach((btn) => {
    btn.onclick = () => {
      document.querySelectorAll("[data-vdepth]").forEach((b) => b.classList.remove("active"));
      btn.classList.add("active");
      depth = Number(btn.dataset.vdepth);
      if (invoke && connected) {
        invoke("vnc_set_depth", { ip, depth });
        statusEl.textContent = `Подключено (${depth} бит)`;
      }
    };
  });

  document.getElementById("vncSoloReconnect").onclick = () => doConnect();
  document.getElementById("vncSoloFullscreen").onclick = () => {
    if (!document.fullscreenElement) stage.requestFullscreen?.();
    else document.exitFullscreen?.();
  };

  let busy = false;
  let soloIdleStreak = 0;
  let soloLastPollTs = 0;
  let soloStateTick = 0;
  const soloBoost = () => {
    soloIdleStreak = 0;
  };
  async function soloRafLoop(ts) {
    requestAnimationFrame(soloRafLoop);
    if (!invoke || !connected || busy) return;
    const minDelay = soloIdleStreak < 4 ? 16 : soloIdleStreak < 12 ? 40 : 80;
    if (ts - soloLastPollTs < minDelay) return;
    busy = true;
    soloLastPollTs = ts;
    try {
      if (++soloStateTick % 15 === 0) {
        const st = await invoke("vnc_poll_state", { ip });
        if (st?.error) statusEl.textContent = `Ошибка: ${st.error}`;
        if (st?.closed) {
          connected = false;
          statusEl.textContent = "Соединение закрыто";
          return;
        }
      }
      const buf = await invoke("vnc_poll_frame", { ip });
      if (applyVncFrameBuffer(canvas, ctx, buf)) {
        soloIdleStreak = 0;
      } else {
        soloIdleStreak++;
        if (buf && buf.byteLength >= 7 && new DataView(buf).getUint8(0) === 1) {
          invoke("vnc_request_full_frame", { ip }).catch(() => {});
        }
      }
    } catch (_e) {
    } finally {
      busy = false;
    }
  }
  requestAnimationFrame(soloRafLoop);

  doConnect();
}

if (window.__CC_INIT__?.view === "terminal" && window.__CC_INIT__?.ip) {
  mountStandaloneTerminal(window.__CC_INIT__.ip);
} else if (window.__CC_INIT__?.view === "db" && window.__CC_INIT__?.ip) {
  mountStandaloneDb(window.__CC_INIT__.ip, window.__CC_INIT__.theme);
} else if (window.__CC_INIT__?.view === "keyboard" && window.__CC_INIT__?.ip) {
  mountStandaloneKeyboard(window.__CC_INIT__.ip, window.__CC_INIT__.theme, window.__CC_INIT__.modelHint);
} else if (window.__CC_INIT__?.view === "vnc" && window.__CC_INIT__?.ip) {
  mountStandaloneVnc(window.__CC_INIT__.ip, window.__CC_INIT__.theme, window.__CC_INIT__.depth);
} else {
  bootstrap();
}


// ── Встроенный SSH-терминал (cc-ssh PTY) ─────────────────
const termModal = document.getElementById("termModal");
const termTitle = document.getElementById("termTitle");
const termScreen = document.getElementById("termScreen");
const termCloseBtn = document.getElementById("termCloseBtn");
let activeTermIp = null;
let termPollTimer = null;

function stripAnsi(text) {
  return text
    .replace(/\x1b\[[0-9;?]*[ -/]*[@-~]/g, "")
    .replace(/\x1b\][^\x07]*\x07/g, "")
    .replace(/\r/g, "");
}

async function openSshTerminal(ip) {
  if (!invoke || !ip) return;
  activeTermIp = ip;
  termTitle.textContent = `SSH Терминал — ${ip}`;
  termScreen.textContent = `Подключение к ${ip}...\n`;
  termModal.classList.remove("hidden");
  termScreen.focus();
  try {
    await invoke("term_open", { ip, cols: 100, rows: 28 });
    termScreen.textContent = "";
    if (termPollTimer) clearInterval(termPollTimer);
    termPollTimer = setInterval(async () => {
      if (!activeTermIp) return;
      try {
        const res = await invoke("term_poll", { ip: activeTermIp });
        if (Array.isArray(res.chunks) && res.chunks.length > 0) {
          termScreen.textContent += stripAnsi(res.chunks.join(""));
          if (termScreen.textContent.length > 60000) {
            termScreen.textContent = termScreen.textContent.slice(-50000);
          }
          termScreen.scrollTop = termScreen.scrollHeight;
        }
        if (res.closed) {
          clearInterval(termPollTimer);
          termPollTimer = null;
          termScreen.textContent += `\n[сессия завершена${res.reason ? ": " + res.reason : ""}]\n`;
        }
      } catch (_e) {}
    }, 30);
  } catch (e) {
    termScreen.textContent += `Ошибка: ${e}\n`;
  }
}

async function closeSshTerminal() {
  if (termPollTimer) {
    clearInterval(termPollTimer);
    termPollTimer = null;
  }
  const ip = activeTermIp;
  activeTermIp = null;
  termModal.classList.add("hidden");
  if (invoke && ip) {
    await invoke("term_close", { ip });
  }
}

termCloseBtn.onclick = closeSshTerminal;

termScreen.addEventListener("keydown", (e) => {
  if (!invoke || !activeTermIp) return;
  if (e.ctrlKey && e.key.toLowerCase() === "v") return; // разрешаем вставку
  if (e.ctrlKey && e.key.toLowerCase() === "c") {
    const sel = window.getSelection()?.toString();
    if (sel) return; // если есть выделение — копируем
    e.preventDefault();
    invoke("term_write", { ip: activeTermIp, data: "\x03" });
    return;
  }
  if (e.ctrlKey && e.key.toLowerCase() === "d") {
    e.preventDefault();
    invoke("term_write", { ip: activeTermIp, data: "\x04" });
    return;
  }
  const map = {
    Enter: "\r",
    Backspace: "\x7f",
    Tab: "\t",
    Escape: "\x1b",
    ArrowUp: "\x1b[A",
    ArrowDown: "\x1b[B",
    ArrowRight: "\x1b[C",
    ArrowLeft: "\x1b[D",
  };
  if (map[e.key]) {
    e.preventDefault();
    invoke("term_write", { ip: activeTermIp, data: map[e.key] });
  } else if (e.key.length === 1 && !e.ctrlKey && !e.altKey) {
    e.preventDefault();
    invoke("term_write", { ip: activeTermIp, data: e.key });
  }
});

termScreen.addEventListener("paste", (e) => {
  if (!invoke || !activeTermIp) return;
  const txt = e.clipboardData?.getData("text");
  if (txt) {
    e.preventDefault();
    invoke("term_write", { ip: activeTermIp, data: txt });
  }
});

// ── Меню пользовательских команд и Справка ───────────────
const commandsMenu = document.getElementById("commandsMenu");
const cmdResultModal = document.getElementById("cmdResultModal");
const cmdResultTitle = document.getElementById("cmdResultTitle");
const cmdResultText = document.getElementById("cmdResultText");
document.getElementById("cmdResultClose").onclick = () => cmdResultModal.classList.add("hidden");

document.getElementById("cmdResultCopy").onclick = async () => {
  const txt = cmdResultText.textContent || "";
  if (!txt) return;
  try {
    await navigator.clipboard.writeText(txt);
    setStatus("Вывод команды скопирован в буфер обмена");
  } catch (e) {
    setStatus(`Ошибка копирования: ${e}`);
  }
};

async function openCommandsDropdown(btn, ip) {
  if (!invoke) return;
  commandsMenu.innerHTML = "";
  const list = await invoke("list_user_commands");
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

  const runCommand = async (cmd) => {
    commandsMenu.classList.add("hidden");
    let userInput = null;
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
      let out = await invoke("run_user_command", {
        ip,
        cmdFile: cmd.id,
        userInput,
        cashType: meta.cashType || null,
      });
      if (typeof out === "string" && out.startsWith("NEED_CONFIRM:")) {
        const nl = out.indexOf("\n");
        const receiptId = out.slice("NEED_CONFIRM:".length, nl > 0 ? nl : undefined).trim();
        const infoText = nl > 0 ? out.slice(nl + 1) : out;
        if (!confirm(`${infoText}\n\nУдалить зависший чек ID ${receiptId} навсегда?`)) {
          out = `${infoText}\n\nУдаление отменено.`;
        } else {
          out = await invoke("run_user_command", {
            ip,
            cmdFile: cmd.id,
            userInput: `CONFIRM_DELETE:${receiptId}`,
            cashType: meta.cashType || null,
          });
        }
      }
      const sec = ((performance.now() - t0) / 1000).toFixed(2);
      cmdResultTitle.textContent = `${cmd.description} — ${ip}`;
      document.getElementById("cmdResultTime").textContent = `выполнено за ${sec} сек`;
      cmdResultText.textContent = out || "(выполнено без вывода)";
      cmdResultModal.classList.remove("hidden");
      setStatus(`${ip}: команда выполнена (${sec} сек)`);
    } catch (err) {
      const sec = ((performance.now() - t0) / 1000).toFixed(2);
      cmdResultTitle.textContent = `Ошибка: ${cmd.description}`;
      document.getElementById("cmdResultTime").textContent = `${sec} сек`;
      cmdResultText.textContent = String(err);
      cmdResultModal.classList.remove("hidden");
      setStatus(`${ip}: ошибка команды`);
    }
  };

  const renderList = (q) => {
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
          item.disabled = true;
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
    invoke("open_commands_folder").catch((err) => setStatus(`Ошибка: ${err}`));
  };
  commandsMenu.appendChild(openDirBtn);

  const rect = btn.getBoundingClientRect();
  commandsMenu.style.left = `${rect.left}px`;
  commandsMenu.style.top = `${rect.bottom + 6}px`;
  commandsMenu.classList.remove("hidden");
  searchInp.focus();
}

document.addEventListener("click", () => commandsMenu.classList.add("hidden"));


// ── Горячие клавиши главного окна (по коду клавиши, независимо от раскладки) ──
const hotkeyHintStrip = document.getElementById("hotkeyHintStrip");
let ctrlHintTimer = null;

function hideHotkeyHint() {
  if (ctrlHintTimer) {
    clearTimeout(ctrlHintTimer);
    ctrlHintTimer = null;
  }
  hotkeyHintStrip?.classList.add("hidden");
}

function hasOpenModal() {
  return Boolean(document.querySelector(".modal-backdrop:not(.hidden)"));
}

function closeTopModal() {
  const openModals = Array.from(document.querySelectorAll(".modal-backdrop:not(.hidden)"));
  if (openModals.length > 0) {
    openModals[openModals.length - 1].classList.add("hidden");
    return true;
  }
  return false;
}

function triggerToolbarAction(action) {
  const btn = document.querySelector(`.tile-btn[data-action="${action}"]`);
  if (btn) btn.click();
}

function cycleCashTab(delta) {
  if (!state.tabs || state.tabs.length < 2) return;
  const idx = state.tabs.indexOf(state.activeIp);
  const next = (idx + delta + state.tabs.length) % state.tabs.length;
  selectTab(state.tabs[next]);
}

document.addEventListener("keydown", (e) => {
  // Только для главного окна (не для автономного окна БД)
  if (window.__CC_INIT__?.view === "db" || window.__CC_INIT__?.view === "keyboard" || window.__CC_INIT__?.view === "vnc") return;

  if (e.key === "Control" && !e.repeat && !hasOpenModal() && document.activeElement !== vncCanvas) {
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
    if (document.activeElement !== vncCanvas) {
      closeTopModal();
    }
    return;
  }

  // Блокируем стандартную перезагрузку WebView по F5 / Ctrl+R
  if (e.code === "F5" || ((e.ctrlKey || e.metaKey) && e.code === "KeyR")) {
    e.preventDefault();
  }

  const inInput = e.target && e.target.matches && e.target.matches("input, textarea, select");
  if (inInput || hasOpenModal() || document.activeElement === vncCanvas) {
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


// ── Стартовая карточка (пустой экран без вкладок) ────────
document.getElementById("emptyAddCashBtn")?.addEventListener("click", () => {
  document.getElementById("addTabBtn")?.click();
});


// ── Виртуальная клавиатура POS ───────────────────────────
const keyboardModal = document.getElementById("keyboardModal");
const kbModelSelect = document.getElementById("kbModelSelect");
const kbGrid = document.getElementById("kbGrid");
const kbEditBar = document.getElementById("kbEditBar");
const kbEditName = document.getElementById("kbEditName");
const kbEditText = document.getElementById("kbEditText");
const kbEditAction = document.getElementById("kbEditAction");
const kbStatus = document.getElementById("kbStatus");
const kbToggleEdit = document.getElementById("kbToggleEdit");

let kbState = {
  ip: null,
  stem: "csi_hengyu_s84e",
  rows: 7,
  cols: 12,
  buttons: [],
  editMode: false,
  selectedIndex: -1,
};

function renderKbGrid() {
  kbGrid.innerHTML = "";
  kbGrid.style.gridTemplateColumns = `repeat(${kbState.cols}, minmax(54px, 1fr))`;
  kbState.buttons.forEach((btn, idx) => {
    const el = document.createElement("button");
    el.type = "button";
    const hasAction = Boolean((btn.action || "").trim());
    el.className = "kb-key" + (!btn.text && !hasAction ? " empty" : "") + (kbState.selectedIndex === idx ? " selected" : "");
    el.title = hasAction ? `Действие: ${btn.action}` : "Не назначена";

    const lbl = document.createElement("span");
    lbl.className = "kb-key-lbl";
    lbl.textContent = btn.text || (hasAction ? btn.action : "—");
    el.appendChild(lbl);

    if (hasAction && btn.text && btn.text !== btn.action) {
      const act = document.createElement("span");
      act.className = "kb-key-act";
      act.textContent = btn.action;
      el.appendChild(act);
    }

    el.onclick = async () => {
      if (kbState.editMode) {
        kbState.selectedIndex = idx;
        kbEditName.textContent = btn.name || `btn_${idx}`;
        kbEditText.value = btn.text || "";
        kbEditAction.value = btn.action || "";
        renderKbGrid();
        return;
      }
      if (!hasAction) {
        kbStatus.textContent = "Кнопка не назначена (включите режим редактирования)";
        return;
      }
      if (!invoke || !kbState.ip) return;
      kbStatus.textContent = `${kbState.ip}: отправка ${btn.action}...`;
      try {
        const msg = await invoke("kb_send_key", { ip: kbState.ip, action: btn.action });
        kbStatus.textContent = msg;
      } catch (e) {
        kbStatus.textContent = String(e);
      }
    };
    kbGrid.appendChild(el);
  });
}

async function openVirtualKeyboard(ip) {
  if (!invoke) return;
  kbState.ip = ip;
  kbState.editMode = false;
  kbState.selectedIndex = -1;
  kbEditBar.classList.add("hidden");
  kbToggleEdit.textContent = "Редактировать кнопки";
  document.getElementById("kbTitle").textContent = `Клавиатура POS — ${ip}`;

  const meta = extractCashMeta({ sections: state.tabSections[ip] || [] });
  try {
    const dto = await invoke("kb_get_layouts", { modelHint: meta.kbModel || null });
    kbModelSelect.innerHTML = "";
    (dto.models || []).forEach((m) => {
      const opt = document.createElement("option");
      opt.value = m.stem;
      opt.textContent = `${m.display_name} (${m.rows}×${m.cols})`;
      kbModelSelect.appendChild(opt);
    });
    kbModelSelect.value = dto.stem;
    kbState.stem = dto.stem;
    kbState.rows = dto.rows;
    kbState.cols = dto.cols;
    kbState.buttons = dto.buttons || [];
    renderKbGrid();
    kbStatus.textContent = meta.kbModel
      ? `Модель кассы: ${meta.kbModel} → ${dto.display_name}`
      : `Раскладка: ${dto.display_name}`;
    keyboardModal.classList.remove("hidden");
  } catch (e) {
    setStatus(`Клавиатура: ${e}`);
  }
}

kbModelSelect.onchange = async () => {
  if (!invoke) return;
  try {
    const dto = await invoke("kb_load_layout", { stem: kbModelSelect.value });
    kbState.stem = dto.stem;
    kbState.rows = dto.rows;
    kbState.cols = dto.cols;
    kbState.buttons = dto.buttons || [];
    kbState.selectedIndex = -1;
    renderKbGrid();
    kbStatus.textContent = `Раскладка: ${dto.display_name}`;
  } catch (e) {
    kbStatus.textContent = String(e);
  }
};

kbToggleEdit.onclick = () => {
  kbState.editMode = !kbState.editMode;
  kbToggleEdit.textContent = kbState.editMode ? "Режим оператора" : "Редактировать кнопки";
  kbEditBar.classList.toggle("hidden", !kbState.editMode);
  if (!kbState.editMode) kbState.selectedIndex = -1;
  renderKbGrid();
};

document.getElementById("kbEditApplyBtn").onclick = () => {
  if (kbState.selectedIndex < 0 || !kbState.buttons[kbState.selectedIndex]) return;
  kbState.buttons[kbState.selectedIndex].text = kbEditText.value;
  kbState.buttons[kbState.selectedIndex].action = kbEditAction.value.trim();
  renderKbGrid();
  kbStatus.textContent = "Кнопка обновлена (не забудьте сохранить раскладку)";
};

document.getElementById("kbSaveLayoutBtn").onclick = async () => {
  if (!invoke) return;
  try {
    await invoke("kb_save_layout", { stem: kbState.stem, buttons: kbState.buttons });
    kbStatus.textContent = `Раскладка ${kbState.stem} сохранена`;
  } catch (e) {
    kbStatus.textContent = `Ошибка сохранения: ${e}`;
  }
};

document.getElementById("kbCloseBtn").onclick = () => keyboardModal.classList.add("hidden");

// ── Конструктор команд ───────────────────────────────────
const cmdEditorModal = document.getElementById("cmdEditorModal");
const cmdEdList = document.getElementById("cmdEdList");
const cmdEdId = document.getElementById("cmdEdId");
const cmdEdName = document.getElementById("cmdEdName");
const cmdEdDesc = document.getElementById("cmdEdDesc");
const cmdEdConfirm = document.getElementById("cmdEdConfirm");
const cmdEdSteps = document.getElementById("cmdEdSteps");
const cmdEdHint = document.getElementById("cmdEdHint");
const cmdEdSaveBtn = document.getElementById("cmdEdSaveBtn");
const cmdEdDelBtn = document.getElementById("cmdEdDelBtn");

let cmdEdItems = [];
let cmdEdActiveId = null;

function fillCmdEditorForm(item) {
  cmdEdActiveId = item ? item.id : null;
  cmdEdId.value = item ? item.id : "new_command.toml";
  cmdEdName.value = item ? item.name : "";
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

function renderCmdEditorList() {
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

async function openCommandEditor(selectId = null) {
  if (!invoke) return;
  try {
    cmdEdItems = await invoke("cmd_list_files");
    const target = (selectId && cmdEdItems.find((x) => x.id === selectId)) || cmdEdItems[0] || null;
    fillCmdEditorForm(target);
    renderCmdEditorList();
    cmdEditorModal.classList.remove("hidden");
  } catch (e) {
    setStatus(`Конструктор команд: ${e}`);
  }
}

document.getElementById("cmdEdNewBtn").onclick = () => {
  fillCmdEditorForm(null);
  renderCmdEditorList();
  cmdEdId.focus();
};

cmdEdDelBtn.onclick = async () => {
  if (!invoke || !cmdEdActiveId) return;
  if (!confirm(`Удалить команду "${cmdEdActiveId}"?`)) return;
  try {
    await invoke("cmd_delete_file", { id: cmdEdActiveId });
    setStatus(`Команда ${cmdEdActiveId} удалена`);
    await openCommandEditor();
  } catch (e) {
    cmdEdHint.textContent = String(e);
  }
};

cmdEdSaveBtn.onclick = async () => {
  if (!invoke) return;
  const steps = cmdEdSteps.value.split(/\r?\n/).map((s) => s.trim()).filter(Boolean);
  try {
    const savedName = await invoke("cmd_save_file", {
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

document.getElementById("cmdEdOpenDirBtn").onclick = () => {
  if (invoke) invoke("open_commands_folder").catch((e) => setStatus(String(e)));
};
document.getElementById("cmdEdCloseBtn").onclick = () => cmdEditorModal.classList.add("hidden");
document.getElementById("cmdEdCancelBtn").onclick = () => cmdEditorModal.classList.add("hidden");


// ── Просмотр логов программы ─────────────────────────────
const logsViewerModal = document.getElementById("logsViewerModal");
const lvFileSelect = document.getElementById("lvFileSelect");
const lvLevelSelect = document.getElementById("lvLevelSelect");
const lvSearchInput = document.getElementById("lvSearchInput");
const lvContent = document.getElementById("lvContent");

let lvKind = "app";
let lvRawText = "";

function renderLogsContent() {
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

async function loadSelectedLogFile() {
  const file = lvFileSelect.value;
  if (!invoke || !file) {
    lvRawText = "";
    renderLogsContent();
    return;
  }
  try {
    lvRawText = await invoke("app_logs_read", { fileName: file });
    renderLogsContent();
  } catch (e) {
    lvRawText = `Ошибка чтения: ${e}`;
    renderLogsContent();
  }
}

async function refreshLogsFileList() {
  if (!invoke) return;
  try {
    const files = await invoke("app_logs_list", { kind: lvKind });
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

async function openLogsViewer() {
  logsViewerModal.classList.remove("hidden");
  await refreshLogsFileList();
}

document.querySelectorAll(".lv-tab").forEach((btn) => {
  btn.onclick = async () => {
    document.querySelectorAll(".lv-tab").forEach((b) => b.classList.remove("active"));
    btn.classList.add("active");
    lvKind = btn.dataset.lkind;
    await refreshLogsFileList();
  };
});

lvFileSelect.onchange = () => loadSelectedLogFile();
lvLevelSelect.onchange = () => renderLogsContent();
lvSearchInput.oninput = () => renderLogsContent();
document.getElementById("lvRefreshBtn").onclick = () => loadSelectedLogFile();

document.getElementById("lvCopyBtn").onclick = async () => {
  const lines = Array.from(lvContent.querySelectorAll(".lv-line")).map((el) => el.textContent);
  if (lines.length === 0) return;
  try {
    await navigator.clipboard.writeText(lines.join("\n"));
    setStatus(`Скопировано строк лога: ${lines.length}`);
  } catch (e) {
    setStatus(`Ошибка копирования лога: ${e}`);
  }
};
document.getElementById("lvOpenDirBtn").onclick = () => {
  if (invoke) invoke("open_app_logs_folder").catch((e) => setStatus(String(e)));
};
document.getElementById("logsViewCloseBtn").onclick = () => logsViewerModal.classList.add("hidden");
document.getElementById("btnViewAppLogs")?.addEventListener("click", () => {
  settingsModal.classList.add("hidden");
  openLogsViewer();
});


// ── Мастер первого запуска (единое окно, как в v3) ────────
const setupWizardModal = document.getElementById("setupWizardModal");
const wizSshLogin = document.getElementById("wizSshLogin");
const wizSshPort = document.getElementById("wizSshPort");
const wizSshPasswords = document.getElementById("wizSshPasswords");
const wizDbLogin = document.getElementById("wizDbLogin");
const wizDbPort = document.getElementById("wizDbPort");
const wizDbPasswords = document.getElementById("wizDbPasswords");
const wizSshPath = document.getElementById("wizSshPath");
const wizVncPath = document.getElementById("wizVncPath");
const wizWinscpPath = document.getElementById("wizWinscpPath");
const wizDbPath = document.getElementById("wizDbPath");
const wizSoftStatus = document.getElementById("wizSoftStatus");
const wizTestIp = document.getElementById("wizTestIp");
const wizTestResult = document.getElementById("wizTestResult");

bindIpCommaFix(wizTestIp);
let wizCachedCfg = null;

async function openSetupWizard(prefetchedCfg = null) {
  let cfg = prefetchedCfg;
  if (!cfg && invoke) {
    try {
      cfg = await invoke("get_full_settings");
    } catch (_e) {}
  }
  wizCachedCfg = cfg || {};
  const pr = wizCachedCfg.programs || {};
  wizSshLogin.value = wizCachedCfg.ssh_login || "tc";
  wizSshPort.value = wizCachedCfg.ssh_port || 22;
  wizSshPasswords.value = (wizCachedCfg.ssh_passwords || []).join("\n");
  wizDbLogin.value = wizCachedCfg.db_login || "postgres";
  wizDbPort.value = wizCachedCfg.db_port || 5432;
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

async function skipOrCloseWizard() {
  setupWizardModal.classList.add("hidden");
  if (invoke) {
    await invoke("mark_wizard_completed").catch(() => {});
  }
  setStatus("Мастер пропущен — параметры можно изменить в Настройках");
}

async function finishWizard() {
  const splitLines = (txt) => txt.split(/\r?\n/).map((s) => s.trim()).filter(Boolean);
  if (invoke) {
    const prevPr = (wizCachedCfg && wizCachedCfg.programs) || {};
    try {
      await invoke("save_full_settings", {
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
            file_manager_start_dir: prevPr.file_manager_start_dir || "/home/tc/storage/crystal-cash",
            vnc_start_mode: prevPr.vnc_start_mode || "window",
            vnc_default_depth: prevPr.vnc_default_depth || 8,
          },
        },
      });
      await invoke("mark_wizard_completed");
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

document.getElementById("wizCloseX").onclick = skipOrCloseWizard;
document.getElementById("wizSkipBtn").onclick = skipOrCloseWizard;
document.getElementById("wizNextBtn").onclick = finishWizard;

document.querySelectorAll(".wiz-browse").forEach((btn) => {
  btn.onclick = async () => {
    if (!invoke) return;
    const picked = await invoke("browse_executable_file").catch(() => null);
    if (picked) {
      const inp = document.getElementById(btn.dataset.target);
      if (inp) inp.value = picked;
    }
  };
});

document.getElementById("wizAutoFindBtn").onclick = async () => {
  if (!invoke) return;
  try {
    const res = await invoke("auto_find_soft");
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

document.getElementById("wizTestBtn").onclick = async () => {
  const ip = normalizeIp(wizTestIp.value);
  if (!ip || !invoke) return;
  const splitLines = (txt) => txt.split(/\r?\n/).map((s) => s.trim()).filter(Boolean);
  wizTestResult.textContent = `Подключение к ${ip}...`;
  try {
    const prevPr = (wizCachedCfg && wizCachedCfg.programs) || {};
    await invoke("save_full_settings", {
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
          file_manager_start_dir: prevPr.file_manager_start_dir || "/home/tc/storage/crystal-cash",
          vnc_start_mode: prevPr.vnc_start_mode || "window",
          vnc_default_depth: prevPr.vnc_default_depth || 8,
        },
      },
    });
    const info = await invoke("collect_cash_info", { ip });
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
