// Контроллер @xterm/xterm: единый для standalone-окна и модалки главного окна.

import { canInvoke, invokeCmd, listenEvent } from "../ipc/client";

declare const Terminal: any; // UMD-глобаль из vendor/xterm.js
declare const FitAddon: any; // UMD-глобаль из vendor/addon-fit.js

export interface XtermController {
  term: any;
  fitAddon: any;
  connect: () => Promise<void>;
  dispose: () => void;
  resize: (notify: boolean) => void;
}

export function createXtermTerminal(container: HTMLElement, ip: string): XtermController {
  if (typeof Terminal === "undefined") {
    throw new Error("vendor/xterm.js не загружен");
  }
  const term = new Terminal({
    cursorBlink: true,
    fontFamily: "'Cascadia Mono', 'Consolas', monospace",
    fontSize: 14,
    scrollback: 5000,
    convertEol: false,
  });
  const fitAddon = new FitAddon();
  term.loadAddon(fitAddon);
  term.open(container);

  let ro: ResizeObserver | null = null;
  let pollTimer: ReturnType<typeof setTimeout> | null = null;
  let pollDelay = 16;
  let closedByUs = false;
  let themeUnlisten: (() => void) | null = null;
  let themeObserver: MutationObserver | null = null;
  let windowResizeHandler: (() => void) | null = null;

  const cssVar = (name: string, fallback: string): string => {
    const v = getComputedStyle(document.documentElement).getPropertyValue(name).trim();
    return v || fallback;
  };

  function applyTheme(): void {
    const bg = cssVar("--bg-primary", "#0d1017");
    const fg = cssVar("--text-primary", "#e6edf3");
    const sel = cssVar("--accent-glow", "rgba(0, 120, 212, 0.30)");
    term.options.theme = {
      background: bg,
      foreground: fg,
      cursor: fg,
      cursorAccent: bg,
      selectionBackground: sel,
    };
  }

  function doResize(notify: boolean): void {
    try {
      fitAddon.fit();
    } catch {
      return;
    }
    if (notify && canInvoke() && ip) {
      invokeCmd("term_resize", { ip, cols: term.cols, rows: term.rows }).catch(() => {});
    }
  }

  term.attachCustomKeyEventHandler((ev: KeyboardEvent) => {
    if (ev.type !== "keydown") return true;
    const key = (ev.key || "").toLowerCase();
    if (ev.ctrlKey && !ev.shiftKey && !ev.altKey && key === "c") {
      if (term.hasSelection()) {
        navigator.clipboard?.writeText(term.getSelection());
        term.clearSelection();
        return false;
      }
      return true; // \x03 уйдёт в PTY штатно
    }
    if (ev.ctrlKey && !ev.shiftKey && !ev.altKey && key === "v") {
      navigator.clipboard?.readText().then((txt) => {
        if (txt && canInvoke()) invokeCmd("term_write", { ip, data: txt }).catch(() => {});
      }).catch(() => {});
      return false; // не допускаем двойной вставки браузером
    }
    return true;
  });

  container.addEventListener("contextmenu", async (e) => {
    e.preventDefault();
    if (term.hasSelection()) {
      await navigator.clipboard?.writeText(term.getSelection());
      term.clearSelection();
    } else {
      try {
        const clip = await navigator.clipboard?.readText();
        if (clip && canInvoke()) invokeCmd("term_write", { ip, data: clip }).catch(() => {});
      } catch {
        // буфер обмена недоступен
      }
    }
  });

  term.onData((data: string) => {
    if (canInvoke()) invokeCmd("term_write", { ip, data }).catch(() => {});
  });

  async function pollOnce(): Promise<void> {
    if (!canInvoke()) return;
    try {
      const res = await invokeCmd("term_poll", { ip });
      if (Array.isArray(res.chunks) && res.chunks.length > 0) {
        pollDelay = 16;
        term.write(res.chunks.join(""));
      } else {
        pollDelay = 50;
      }
      if (res.closed && !closedByUs) {
        term.write(`\r\n\x1b[90m[сессия завершена${res.reason ? ": " + res.reason : ""}]\x1b[0m\r\n`);
        stopPoll();
      }
    } catch {
      pollDelay = 50;
    }
    if (pollTimer !== null) {
      pollTimer = setTimeout(pollOnce, pollDelay);
    }
  }

  function startPoll(): void {
    stopPoll();
    pollTimer = setTimeout(pollOnce, pollDelay);
  }

  function stopPoll(): void {
    if (pollTimer !== null) {
      clearTimeout(pollTimer);
      pollTimer = null;
    }
  }

  function watchResize(): void {
    ro = new ResizeObserver(() => doResize(true));
    ro.observe(container);
    windowResizeHandler = () => doResize(true);
    window.addEventListener("resize", windowResizeHandler);
  }

  function watchTheme(): void {
    applyTheme();
    try {
      listenEvent("cc-theme-changed", () => applyTheme());
      // unlisten недоступен в старом глобальном API — полагаемся на dispose окна
    } catch {
      // события недоступны
    }
    themeObserver = new MutationObserver(applyTheme);
    themeObserver.observe(document.documentElement, { attributes: true, attributeFilter: ["data-theme"] });
  }

  async function connect(): Promise<void> {
    doResize(false);
    if (canInvoke()) {
      await invokeCmd("term_open", { ip, cols: term.cols || 100, rows: term.rows || 28 });
    }
    watchResize();
    watchTheme();
    startPoll();
    term.focus();
  }

  function dispose(): void {
    closedByUs = true;
    stopPoll();
    if (ro) { ro.disconnect(); ro = null; }
    if (windowResizeHandler) { window.removeEventListener("resize", windowResizeHandler); windowResizeHandler = null; }
    if (themeUnlisten) { try { themeUnlisten(); } catch { /* noop */ } themeUnlisten = null; }
    if (themeObserver) { themeObserver.disconnect(); themeObserver = null; }
    if (canInvoke() && ip) invokeCmd("term_close", { ip }).catch(() => {});
    try { term.dispose(); } catch { /* noop */ }
  }

  return { term, fitAddon, connect, dispose, resize: doResize };
}

export function mountStandaloneTerminal(ip: string): void {
  document.body.innerHTML = `
    <div style="display:flex;flex-direction:column;height:100vh;background:#0d1017;">
      <div class="xterm-host" id="soloTermBox" tabindex="0" style="flex:1;min-height:0;padding:8px;"></div>
    </div>
  `;
  const box = document.getElementById("soloTermBox")!;

  let ctrl: XtermController | null = null;
  window.addEventListener("beforeunload", () => {
    if (ctrl) ctrl.dispose();
  });

  try {
    ctrl = createXtermTerminal(box, ip);
  } catch (err) {
    box.textContent = `Ошибка инициализации терминала: ${(err as Error).message || err}\n`;
    return;
  }
  ctrl.term.write(`\x1b[90mПодключение к ${ip}...\x1b[0m\r\n`);
  ctrl.connect()
    .then(() => {
      ctrl!.term.write("\x1b[2K\x1b[H");
      ctrl!.resize(false);
    })
    .catch((err) => ctrl!.term.write(`\r\n\x1b[31mОшибка: ${err}\x1b[0m\r\n`));
}

// ── Терминал в модалке главного окна ──────────────────────────────

const termModal = document.getElementById("termModal");
const termTitle = document.getElementById("termTitle");
const termScreen = document.getElementById("termScreen");
const termCloseBtn = document.getElementById("termCloseBtn");
let activeTermIp: string | null = null;
let termCtrl: XtermController | null = null;

export async function openSshTerminal(ip: string): Promise<void> {
  if (!canInvoke() || !ip) return;
  if (termCtrl) {
    termCtrl.dispose();
    termCtrl = null;
  }
  activeTermIp = ip;
  termTitle!.textContent = `SSH Терминал — ${ip}`;
  termScreen!.textContent = "";
  termModal!.classList.remove("hidden");
  try {
    termCtrl = createXtermTerminal(termScreen!, ip);
    termCtrl.term.write(`\x1b[90mПодключение к ${ip}...\x1b[0m\r\n`);
    await termCtrl.connect();
    termCtrl.term.write("\x1b[2K\x1b[H");
    termCtrl.resize(false);
  } catch (e) {
    termScreen!.textContent = `Ошибка: ${e}`;
    if (termCtrl) { termCtrl.dispose(); termCtrl = null; }
  }
}

export async function closeSshTerminal(): Promise<void> {
  if (termCtrl) {
    termCtrl.dispose();
    termCtrl = null;
  }
  activeTermIp = null;
  termModal!.classList.add("hidden");
}

export function wireTerminalModal(): void {
  termCloseBtn!.onclick = () => closeSshTerminal();
}

export function getActiveTermIp(): string | null {
  return activeTermIp;
}
