// Окно редактора (view === "editor"): CodeMirror 6 + панель в стиле CashControl.
// Запускается как CashControl.exe --editor <path> --title <t> --theme <t> из cc-files.

import { EditorView, keymap, lineNumbers, highlightActiveLine, highlightActiveLineGutter, drawSelection, highlightSpecialChars } from "@codemirror/view";
import { EditorState, Compartment, type Extension } from "@codemirror/state";
import { defaultKeymap, history, historyKeymap, indentWithTab } from "@codemirror/commands";
import { search, searchKeymap, highlightSelectionMatches, openSearchPanel } from "@codemirror/search";
import { bracketMatching, indentOnInput, StreamLanguage } from "@codemirror/language";
import { json } from "@codemirror/lang-json";
import { xml } from "@codemirror/lang-xml";
import { shell } from "@codemirror/legacy-modes/mode/shell";
import { properties } from "@codemirror/legacy-modes/mode/properties";
import { toml } from "@codemirror/legacy-modes/mode/toml";
import { invokeCmd, listenEvent } from "../ipc/client";
import type { EditorReadDto } from "../ipc/types";

const ENCODING_OPTIONS: { id: string; label: string }[] = [
  { id: "utf-8", label: "UTF-8" },
  { id: "utf-8-bom", label: "UTF-8 BOM" },
  { id: "windows-1251", label: "Win-1251" },
  { id: "cp866", label: "CP866" },
  { id: "koi8-r", label: "KOI8-R" },
];

function extOf(p: string): string {
  const i = p.lastIndexOf(".");
  return i < 0 ? "" : p.slice(i + 1).toLowerCase();
}

function languageFor(p: string): Extension {
  const e = extOf(p);
  if (e === "json") return json();
  if (e === "xml" || e === "svg") return xml();
  if (e === "sh" || e === "bash") return StreamLanguage.define(shell);
  if (e === "toml") return StreamLanguage.define(toml);
  if (["properties", "conf", "cfg", "ini", "cnf", "env"].includes(e)) {
    return StreamLanguage.define(properties);
  }
  return [];
}

function cssVar(name: string, fallback: string): string {
  const v = getComputedStyle(document.documentElement).getPropertyValue(name).trim();
  return v || fallback;
}

// Тема CodeMirror из CSS-переменных CashControl; compartment — горячая
// смена при переключении темы (в т.ч. кастомной).
const themeComp = new Compartment();

function cmTheme(): Extension {
  return EditorView.theme({
    "&": {
      color: cssVar("--text-primary", "#1a1a2e"),
      backgroundColor: cssVar("--bg-surface", "#ffffff"),
      height: "100%",
      fontSize: "13.5px",
    },
    ".cm-content": { caretColor: cssVar("--accent", "#0078d4"), fontFamily: "'Cascadia Mono', 'Consolas', monospace" },
    ".cm-scroller": { fontFamily: "'Cascadia Mono', 'Consolas', monospace", lineHeight: "1.5" },
    ".cm-gutters": {
      backgroundColor: cssVar("--bg-secondary", "#f3f4f8"),
      color: cssVar("--text-secondary", "#555a6e"),
      border: "none",
    },
    ".cm-activeLine": { backgroundColor: cssVar("--bg-nested", "#eef0f6") },
    ".cm-activeLineGutter": { backgroundColor: cssVar("--bg-nested", "#eef0f6") },
    "&.cm-focused": { outline: "none" },
    ".cm-selectionBackground, &.cm-focused .cm-selectionBackground": {
      backgroundColor: cssVar("--accent-glow", "rgba(0, 120, 212, 0.20)") + " !important",
    },
    ".cm-cursor": { borderLeftColor: cssVar("--accent", "#0078d4") },
    ".cm-matchingBracket": { outline: "1px solid " + cssVar("--accent-secondary", "#00998f") },
    ".cm-panels": {
      backgroundColor: cssVar("--bg-surface", "#ffffff"),
      color: cssVar("--text-primary", "#1a1a2e"),
      border: "1px solid " + cssVar("--border-primary", "#d5d9e2"),
    },
    ".cm-panel input, .cm-panel button": {
      background: cssVar("--bg-nested", "#eef0f6"),
      color: cssVar("--text-primary", "#1a1a2e"),
      border: "1px solid " + cssVar("--border-primary", "#d5d9e2"),
    },
    ".cm-searchMatch": { backgroundColor: cssVar("--accent-glow", "rgba(0,120,212,0.20)") },
    ".cm-searchMatch-selected": { backgroundColor: cssVar("--warning", "#9a520b") + "55" },
    ".cm-tooltip": {
      backgroundColor: cssVar("--bg-surface", "#ffffff"),
      border: "1px solid " + cssVar("--border-primary", "#d5d9e2"),
    },
  });
}

export function mountEditor(filePath: string, title: string, theme: string): void {
  document.documentElement.setAttribute("data-theme", theme || "light");
  document.title = `${title} — Редактор`;

  document.body.innerHTML = `
    <div class="editor-shell">
      <header class="custom-titlebar">
        <div class="titlebar-drag" id="edDrag">
          <img class="titlebar-icon" src="icon.png" alt="" />
          <span class="titlebar-title" id="edTitle"></span>
          <span class="editor-dirty" id="edDirty" title="Есть несохранённые изменения">*</span>
        </div>
        <div class="titlebar-controls">
          <button type="button" class="tb-btn" id="edMin" title="Свернуть">
            <svg viewBox="0 0 12 12"><line x1="2" y1="6" x2="10" y2="6" stroke="currentColor" stroke-width="1.3"/></svg>
          </button>
          <button type="button" class="tb-btn" id="edMax" title="Развернуть">
            <svg viewBox="0 0 12 12"><rect x="2.2" y="2.2" width="7.6" height="7.6" rx="1" fill="none" stroke="currentColor" stroke-width="1.2"/></svg>
          </button>
          <button type="button" class="tb-btn tb-close" id="edClose" title="Закрыть">
            <svg viewBox="0 0 12 12"><path d="M2.5 2.5L9.5 9.5M9.5 2.5L2.5 9.5" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/></svg>
          </button>
        </div>
      </header>
      <div class="editor-toolbar">
        <span class="editor-path" id="edPath" title=""></span>
        <span class="editor-spacer"></span>
        <select id="edEncoding" title="Кодировка"></select>
        <select id="edLineEnding" title="Окончания строк">
          <option value="lf">LF</option>
          <option value="crlf">CRLF</option>
        </select>
        <button type="button" class="ui-btn" id="edSearch">Поиск (Ctrl+F)</button>
        <button type="button" class="ui-btn" id="edFormat">Форматировать JSON</button>
        <button type="button" class="ui-btn primary" id="edSave">Сохранить (Ctrl+S)</button>
      </div>
      <div class="editor-body" id="edBody"></div>
      <div class="editor-status" id="edStatus">Загрузка…</div>
    </div>
  `;

  const dirtyEl = document.getElementById("edDirty")!;
  const pathEl = document.getElementById("edPath") as HTMLElement;
  const encSel = document.getElementById("edEncoding") as HTMLSelectElement;
  const leSel = document.getElementById("edLineEnding") as HTMLSelectElement;
  const statusEl = document.getElementById("edStatus")!;
  const fmtBtn = document.getElementById("edFormat") as HTMLButtonElement;

  pathEl.textContent = title;
  pathEl.title = filePath;

  const isJson = extOf(filePath) === "json";
  fmtBtn.style.display = isJson ? "" : "none";

  for (const opt of ENCODING_OPTIONS) {
    const o = document.createElement("option");
    o.value = opt.id;
    o.textContent = opt.label;
    encSel.appendChild(o);
  }

  let dirty = false;
  let view: EditorView | null = null;
  let curEncoding = "utf-8";
  let curBom = false;
  let curLineEnding = "lf";
  let closing = false;

  const setDirty = (v: boolean): void => {
    dirty = v;
    dirtyEl.style.visibility = v ? "visible" : "hidden";
  };

  const setStatus = (msg: string): void => {
    statusEl.textContent = msg;
  };

  const applyCmTheme = (): void => {
    view?.dispatch({ effects: themeComp.reconfigure(cmTheme()) });
  };
  new MutationObserver(applyCmTheme).observe(document.documentElement, {
    attributes: true,
    attributeFilter: ["data-theme"],
  });
  listenEvent("cc-theme-changed", (payload) => {
    const next = (payload as { theme?: string } | undefined)?.theme;
    if (next) document.documentElement.setAttribute("data-theme", next);
  });

  const doSave = async (): Promise<void> => {
    if (!view) return;
    const text = view.state.doc.toString();
    try {
      await invokeCmd("editor_write_file", {
        path: filePath,
        text,
        encoding: curEncoding,
        bom: curBom,
        lineEnding: curLineEnding,
      });
      setDirty(false);
      setStatus(`Сохранено: ${new Date().toLocaleTimeString()} · ${encLabel(curEncoding)}${curBom ? " +BOM" : ""} · ${curLineEnding.toUpperCase()}`);
    } catch (e) {
      setStatus(`Ошибка сохранения: ${String(e)}`);
    }
  };

  const guardClose = (): void => {
    if (closing) return;
    if (dirty && !window.confirm("Есть несохранённые изменения. Закрыть без сохранения?")) {
      return;
    }
    closing = true;
    invokeCmd("editor_force_close").catch(() => {});
  };

  const loadDoc = async (encodingOverride: string | null): Promise<void> => {
    let dto: EditorReadDto;
    try {
      dto = await invokeCmd("editor_read_file", { path: filePath, encodingOverride });
    } catch (e) {
      setStatus(`Ошибка чтения: ${String(e)}`);
      return;
    }
    curEncoding = dto.encoding;
    curBom = dto.bom;
    curLineEnding = dto.line_ending === "crlf" ? "crlf" : "lf";
    encSel.value = dto.encoding;
    if (!ENCODING_OPTIONS.some((o) => o.id === dto.encoding)) {
      encSel.value = "utf-8";
    }
    leSel.value = curLineEnding;
    if (!view) {
      view = new EditorView({
        parent: document.getElementById("edBody")!,
        state: EditorState.create({
          doc: dto.text,
          extensions: [
            lineNumbers(),
            highlightActiveLineGutter(),
            highlightSpecialChars(),
            history(),
            drawSelection(),
            bracketMatching(),
            indentOnInput(),
            highlightActiveLine(),
            highlightSelectionMatches(),
            search({ top: true }),
            keymap.of([
              { key: "Mod-s", preventDefault: true, run: () => { void doSave(); return true; } },
              ...searchKeymap,
              indentWithTab,
              ...defaultKeymap,
              ...historyKeymap,
            ]),
            languageFor(filePath),
            themeComp.of(cmTheme()),
            EditorView.lineWrapping,
            EditorView.updateListener.of((u) => {
              if (u.docChanged) setDirty(true);
            }),
          ],
        }),
      });
    } else {
      view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: dto.text } });
    }
    setDirty(false);
    const lines = dto.text ? dto.text.split("\n").length : 0;
    setStatus(
      `Загружено: ${dto.size} байт · ${encLabel(dto.encoding)}${dto.bom ? " +BOM" : ""} · ` +
        `${curLineEnding.toUpperCase()} · ${lines} строк`,
    );
  };

  const encLabel = (id: string): string =>
    ENCODING_OPTIONS.find((o) => o.id === id)?.label || id;

  encSel.addEventListener("change", () => {
    const target = encSel.value;
    if (dirty && !window.confirm("Сменить кодировку? Несохранённые изменения будут потеряны.")) {
      encSel.value = curEncoding;
      return;
    }
    void loadDoc(target);
  });

  leSel.addEventListener("change", () => {
    curLineEnding = leSel.value;
    setDirty(true);
  });

  document.getElementById("edSearch")!.addEventListener("click", () => {
    if (view) openSearchPanel(view);
  });

  fmtBtn.addEventListener("click", () => {
    if (!view) return;
    const text = view.state.doc.toString();
    try {
      const obj = JSON.parse(text);
      const pretty = JSON.stringify(obj, null, 4) + "\n";
      view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: pretty } });
      setStatus("JSON отформатирован (4 пробела)");
    } catch (e) {
      setStatus(`Некорректный JSON: ${String(e)}`);
    }
  });

  document.getElementById("edSave")!.addEventListener("click", () => void doSave());
  document.getElementById("edClose")!.addEventListener("click", guardClose);
  document.getElementById("edMin")!.addEventListener("click", () => void invokeCmd("win_minimize").catch(() => {}));
  document.getElementById("edMax")!.addEventListener("click", () => void invokeCmd("win_toggle_maximize").catch(() => {}));
  // Перетаскивание и двойной клик по заголовку — как в главном окне.
  document.getElementById("edDrag")!.addEventListener("mousedown", (e) => {
    if (e.button === 0) invokeCmd("win_start_drag").catch(() => {});
  });
  document.getElementById("edDrag")!.addEventListener("dblclick", () => {
    invokeCmd("win_toggle_maximize").catch(() => {});
  });
  window.addEventListener("keydown", (ev) => {
    if (ev.ctrlKey && !ev.shiftKey && !ev.altKey && (ev.key === "s" || ev.key === "ы")) {
      ev.preventDefault();
      void doSave();
    }
  });
  listenEvent("cc-editor-close-request", () => guardClose());

  void loadDoc(null);
}
