// Экранная клавиатура кассы (keyboard_layouts): standalone-окно и модалка главного окна.

import { canInvoke, invokeCmd, listenEvent } from "../ipc/client";
import { state, extractCashMeta } from "../core/state";
import { setStatus } from "../core/ui";

interface KbButton {
  name?: string;
  text?: string;
  action?: string;
}

interface KbState {
  ip: string | null;
  stem: string;
  rows: number;
  cols: number;
  buttons: KbButton[];
  editMode: boolean;
  selectedIndex: number;
}

// ── Standalone окно клавиатуры ────────────────────────────────────

export function mountStandaloneKeyboard(ip: string, theme: string, modelHint: string | null): void {
  const activeTheme = theme || localStorage.getItem("cc_theme") || "light";
  document.documentElement.setAttribute("data-theme", activeTheme);
  try {
    (window as unknown as { __TAURI__?: { event?: { listen?: (e: string, h: (ev: { payload?: unknown }) => void) => void } } })
      .__TAURI__?.event?.listen?.("cc-theme-changed", (ev) => {
        const next = (ev?.payload as { theme?: string } | undefined)?.theme;
        if (next) document.documentElement.setAttribute("data-theme", next);
      });
  } catch {
    // события недоступны
  }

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

  const modelSelect = document.getElementById("kbStandaloneModel") as HTMLSelectElement;
  const grid = document.getElementById("kbStandaloneGrid")!;
  const editBar = document.getElementById("kbStandaloneEditBar")!;
  const editName = document.getElementById("kbStandaloneEditName")!;
  const editText = document.getElementById("kbStandaloneEditText") as HTMLInputElement;
  const editAction = document.getElementById("kbStandaloneEditAction") as HTMLInputElement;
  const statusEl = document.getElementById("kbStandaloneStatus")!;
  const toggleEdit = document.getElementById("kbStandaloneEdit") as HTMLButtonElement;

  const st: KbState = { ip, stem: "csi_hengyu_s84e", rows: 7, cols: 12, buttons: [], editMode: false, selectedIndex: -1 };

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
      lbl.textContent = btn.text || (hasAction ? (btn.action || "") : "—");
      el.appendChild(lbl);

      if (hasAction && btn.text && btn.text !== btn.action) {
        const act = document.createElement("span");
        act.className = "kb-key-act";
        act.textContent = btn.action || "";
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
        if (!canInvoke()) return;
        statusEl.textContent = `${ip}: отправка ${btn.action || ""}...`;
        try {
          statusEl.textContent = await invokeCmd("kb_send_key", { ip, action: btn.action || "" });
        } catch (e) {
          statusEl.textContent = String(e);
        }
      };
      grid.appendChild(el);
    });
  };

  const applyDto = (dto: { stem: string; rows: number; cols: number; buttons?: KbButton[] }) => {
    st.stem = dto.stem;
    st.rows = dto.rows;
    st.cols = dto.cols;
    st.buttons = dto.buttons || [];
    st.selectedIndex = -1;
    renderGrid();
  };

  (async () => {
    if (!canInvoke()) return;
    try {
      const dto = await invokeCmd("kb_get_layouts", { modelHint: modelHint || null });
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
    if (!canInvoke()) return;
    try {
      const dto = await invokeCmd("kb_load_layout", { stem: modelSelect.value });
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

  document.getElementById("kbStandaloneApply")!.onclick = () => {
    if (st.selectedIndex < 0 || !st.buttons[st.selectedIndex]) return;
    st.buttons[st.selectedIndex].text = editText.value;
    st.buttons[st.selectedIndex].action = editAction.value.trim();
    renderGrid();
    statusEl.textContent = "Кнопка обновлена (не забудьте сохранить раскладку)";
  };

  document.getElementById("kbStandaloneSave")!.onclick = async () => {
    if (!canInvoke()) return;
    try {
      await invokeCmd("kb_save_layout", { stem: st.stem, buttons: st.buttons });
      statusEl.textContent = `Раскладка ${st.stem} сохранена`;
    } catch (e) {
      statusEl.textContent = `Ошибка сохранения: ${e}`;
    }
  };
}

// ── Модалка клавиатуры в главном окне ─────────────────────────────

const keyboardModal = document.getElementById("keyboardModal");
const kbModelSelect = document.getElementById("kbModelSelect") as HTMLSelectElement;
const kbGrid = document.getElementById("kbGrid")!;
const kbEditBar = document.getElementById("kbEditBar")!;
const kbEditName = document.getElementById("kbEditName")!;
const kbEditText = document.getElementById("kbEditText") as HTMLInputElement;
const kbEditAction = document.getElementById("kbEditAction") as HTMLInputElement;
const kbStatus = document.getElementById("kbStatus")!;
const kbToggleEdit = document.getElementById("kbToggleEdit") as HTMLButtonElement;

const kbState: KbState = {
  ip: null,
  stem: "csi_hengyu_s84e",
  rows: 7,
  cols: 12,
  buttons: [],
  editMode: false,
  selectedIndex: -1,
};

function renderKbGrid(): void {
  kbGrid!.innerHTML = "";
  kbGrid!.style.gridTemplateColumns = `repeat(${kbState.cols}, minmax(54px, 1fr))`;
  kbState.buttons.forEach((btn, idx) => {
    const el = document.createElement("button");
    el.type = "button";
    const hasAction = Boolean((btn.action || "").trim());
    el.className = "kb-key" + (!btn.text && !hasAction ? " empty" : "") + (kbState.selectedIndex === idx ? " selected" : "");
    el.title = hasAction ? `Действие: ${btn.action}` : "Не назначена";

    const lbl = document.createElement("span");
    lbl.className = "kb-key-lbl";
    lbl.textContent = btn.text || (hasAction ? (btn.action || "") : "—");
    el.appendChild(lbl);

    if (hasAction && btn.text && btn.text !== btn.action) {
      const act = document.createElement("span");
      act.className = "kb-key-act";
      act.textContent = btn.action || "";
      el.appendChild(act);
    }

    el.onclick = async () => {
      if (kbState.editMode) {
        kbState.selectedIndex = idx;
        kbEditName!.textContent = btn.name || `btn_${idx}`;
        kbEditText!.value = btn.text || "";
        kbEditAction!.value = btn.action || "";
        renderKbGrid();
        return;
      }
      if (!hasAction) {
        kbStatus!.textContent = "Кнопка не назначена (включите режим редактирования)";
        return;
      }
      if (!canInvoke() || !kbState.ip) return;
      kbStatus!.textContent = `${kbState.ip}: отправка ${btn.action || ""}...`;
      try {
        const msg = await invokeCmd("kb_send_key", { ip: kbState.ip, action: btn.action || "" });
        kbStatus!.textContent = msg;
      } catch (e) {
        kbStatus!.textContent = String(e);
      }
    };
    kbGrid!.appendChild(el);
  });
}

export async function openVirtualKeyboard(ip: string): Promise<void> {
  if (!canInvoke()) return;
  kbState.ip = ip;
  kbState.editMode = false;
  kbState.selectedIndex = -1;
  kbEditBar!.classList.add("hidden");
  kbToggleEdit!.textContent = "Редактировать кнопки";
  document.getElementById("kbTitle")!.textContent = `Клавиатура POS — ${ip}`;

  const meta = extractCashMeta({ sections: state.tabSections[ip] || [] });
  try {
    const dto = await invokeCmd("kb_get_layouts", { modelHint: meta.kbModel || null });
    kbModelSelect!.innerHTML = "";
    (dto.models || []).forEach((m) => {
      const opt = document.createElement("option");
      opt.value = m.stem;
      opt.textContent = `${m.display_name} (${m.rows}×${m.cols})`;
      kbModelSelect!.appendChild(opt);
    });
    kbModelSelect!.value = dto.stem;
    kbState.stem = dto.stem;
    kbState.rows = dto.rows;
    kbState.cols = dto.cols;
    kbState.buttons = dto.buttons || [];
    renderKbGrid();
    kbStatus!.textContent = meta.kbModel
      ? `Модель кассы: ${meta.kbModel} → ${dto.display_name}`
      : `Раскладка: ${dto.display_name}`;
    keyboardModal!.classList.remove("hidden");
  } catch (e) {
    setStatus(`Клавиатура: ${e}`);
  }
}

export function wireKeyboardModal(): void {
  kbModelSelect!.onchange = async () => {
    if (!canInvoke()) return;
    try {
      const dto = await invokeCmd("kb_load_layout", { stem: kbModelSelect!.value });
      kbState.stem = dto.stem;
      kbState.rows = dto.rows;
      kbState.cols = dto.cols;
      kbState.buttons = dto.buttons || [];
      kbState.selectedIndex = -1;
      renderKbGrid();
      kbStatus!.textContent = `Раскладка: ${dto.display_name}`;
    } catch (e) {
      kbStatus!.textContent = String(e);
    }
  };

  kbToggleEdit!.onclick = () => {
    kbState.editMode = !kbState.editMode;
    kbToggleEdit!.textContent = kbState.editMode ? "Режим оператора" : "Редактировать кнопки";
    kbEditBar!.classList.toggle("hidden", !kbState.editMode);
    if (!kbState.editMode) kbState.selectedIndex = -1;
    renderKbGrid();
  };

  document.getElementById("kbEditApplyBtn")!.onclick = () => {
    if (kbState.selectedIndex < 0 || !kbState.buttons[kbState.selectedIndex]) return;
    kbState.buttons[kbState.selectedIndex].text = kbEditText!.value;
    kbState.buttons[kbState.selectedIndex].action = kbEditAction!.value.trim();
    renderKbGrid();
    kbStatus!.textContent = "Кнопка обновлена (не забудьте сохранить раскладку)";
  };

  document.getElementById("kbSaveLayoutBtn")!.onclick = async () => {
    if (!canInvoke()) return;
    try {
      await invokeCmd("kb_save_layout", { stem: kbState.stem, buttons: kbState.buttons });
      kbStatus!.textContent = `Раскладка ${kbState.stem} сохранена`;
    } catch (e) {
      kbStatus!.textContent = `Ошибка сохранения: ${e}`;
    }
  };

  document.getElementById("kbCloseBtn")!.onclick = () => keyboardModal!.classList.add("hidden");
}

// legacy-экспорт для единообразия
export { listenEvent };
