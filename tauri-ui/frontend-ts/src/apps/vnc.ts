// VNC: кадровый буфер, адаптивный опрос, ввод мыши/клавиатуры, скриншот.
// Две формы: встроенная панель главного окна и standalone-окно.

import { canInvoke, invokeCmd } from "../ipc/client";
import { state } from "../core/state";
import { setStatus } from "../core/ui";

// ── Общий кадровый буфер ──────────────────────────────────────────

export function applyVncFrameBuffer(canvas: HTMLCanvasElement, ctx: CanvasRenderingContext2D, buf: ArrayBuffer): boolean {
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

const KEYSYM_MAP: Record<string, number> = {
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

export function keyToKeysym(e: KeyboardEvent): number {
  if (KEYSYM_MAP[e.key]) return KEYSYM_MAP[e.key];
  if (e.key.length === 1) return e.key.charCodeAt(0);
  return 0;
}

// ── Мост к главному окну (без циклических импортов) ───────────────

interface VncBridge {
  renderTabs: () => void;
  renderWorkspace: () => void;
}

let bridge: VncBridge | null = null;

export function initVncBridge(b: VncBridge): void {
  bridge = b;
}

// ── Встроенная VNC-панель главного окна ───────────────────────────

const vncOverlayText = document.getElementById("vncOverlayText");
const vncScreen = document.getElementById("vncScreen");
const vncCanvas = document.getElementById("vncCanvas") as HTMLCanvasElement;
const vncCtx = vncCanvas!.getContext("2d")!;
const btnVncConnect = document.getElementById("btnVncConnect") as HTMLButtonElement;

let vncPollBusy = false;
let vncIdleStreak = 0;
let vncLastPollTs = 0;
let vncStateTick = 0;

export function boostVncPoll(): void {
  vncIdleStreak = 0;
}

async function vncRafLoop(ts: number): Promise<void> {
  requestAnimationFrame(vncRafLoop);
  const ip = state.activeIp;
  if (!canInvoke() || !ip || !state.vncConnected[ip] || vncPollBusy) return;
  const minDelay = vncIdleStreak < 4 ? 16 : vncIdleStreak < 12 ? 40 : 80;
  if (ts - vncLastPollTs < minDelay) return;

  vncPollBusy = true;
  vncLastPollTs = ts;
  try {
    if (++vncStateTick % 15 === 0) {
      const st = await invokeCmd("vnc_poll_state", { ip });
      if (st?.closed) {
        state.vncConnected[ip] = false;
        bridge?.renderTabs();
        setStatus(st.error ? `${ip}: VNC ошибка (${st.error})` : `${ip}: VNC отключён`);
        return;
      }
    }
    const buf = await invokeCmd("vnc_poll_frame", { ip });
    if (applyVncFrameBuffer(vncCanvas!, vncCtx!, buf)) {
      vncIdleStreak = 0;
    } else {
      vncIdleStreak++;
      if (buf && buf.byteLength >= 7 && new DataView(buf).getUint8(0) === 1) {
        invokeCmd("vnc_request_full_frame", { ip }).catch(() => {});
      }
    }
  } catch {
    // кадр пропущен
  } finally {
    vncPollBusy = false;
  }
}

function canvasToFbCoords(e: MouseEvent | WheelEvent): { x: number; y: number } {
  const rect = vncCanvas!.getBoundingClientRect();
  if (!rect.width || !rect.height || !vncCanvas!.width || !vncCanvas!.height) {
    return { x: 0, y: 0 };
  }
  const scale = Math.min(rect.width / vncCanvas!.width, rect.height / vncCanvas!.height);
  const drawnW = vncCanvas!.width * scale;
  const drawnH = vncCanvas!.height * scale;
  const offX = (rect.width - drawnW) / 2;
  const offY = (rect.height - drawnH) / 2;
  const rx = (e.clientX - rect.left - offX) / scale;
  const ry = (e.clientY - rect.top - offY) / scale;
  return {
    x: Math.max(0, Math.min(vncCanvas!.width - 1, Math.round(rx))),
    y: Math.max(0, Math.min(vncCanvas!.height - 1, Math.round(ry))),
  };
}

let pointerMask = 0;
function emitPointer(e: MouseEvent): void {
  if (!canInvoke() || !state.activeIp || !state.vncConnected[state.activeIp]) return;
  if (state.vncViewOnly[state.activeIp]) return;
  const { x, y } = canvasToFbCoords(e);
  invokeCmd("vnc_pointer", { ip: state.activeIp, x, y, mask: pointerMask });
}

export async function toggleVncConnect(): Promise<void> {
  const ip = state.activeIp;
  if (!ip || !canInvoke()) return;
  if (state.vncConnected[ip]) {
    await invokeCmd("vnc_disconnect", { ip });
    state.vncConnected[ip] = false;
    bridge?.renderTabs();
    return;
  }
  setStatus(`${ip}: подключение VNC (${state.depth} бит)...`);
  try {
    await invokeCmd("vnc_connect", { ip, depth: state.depth });
    state.vncConnected[ip] = true;
    bridge?.renderTabs();
    setStatus(`${ip}: VNC подключён`);
  } catch (e) {
    setStatus(`${ip}: ошибка VNC (${e})`);
  }
}

function toggleViewOnly(): void {
  const ip = state.activeIp;
  if (!ip) return;
  state.vncViewOnly[ip] = !state.vncViewOnly[ip];
  bridge?.renderWorkspace();
  setStatus(state.vncViewOnly[ip] ? `${ip}: VNC в режиме «Только просмотр»` : `${ip}: управление VNC включено`);
}

function saveScreenshot(): void {
  const ip = state.activeIp;
  if (!ip || !state.vncConnected[ip]) return;
  vncCanvas!.toBlob(async (blob) => {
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
}

export function wireVncPanel(): void {
  requestAnimationFrame(vncRafLoop);

  vncCanvas!.addEventListener("mousedown", (e) => {
    vncCanvas!.focus();
    boostVncPoll();
    if (e.button === 0) pointerMask |= 1;
    else if (e.button === 1) pointerMask |= 2;
    else if (e.button === 2) pointerMask |= 4;
    emitPointer(e);
  });
  vncCanvas!.addEventListener("mouseup", (e) => {
    if (e.button === 0) pointerMask &= ~1;
    else if (e.button === 1) pointerMask &= ~2;
    else if (e.button === 2) pointerMask &= ~4;
    emitPointer(e);
  });
  let lastMoveTs = 0;
  vncCanvas!.addEventListener("mousemove", (e) => {
    const now = performance.now();
    if (now - lastMoveTs < 16) return;
    lastMoveTs = now;
    boostVncPoll();
    emitPointer(e);
  });

  vncCanvas!.addEventListener("wheel", (e) => {
    if (!canInvoke() || !state.activeIp || !state.vncConnected[state.activeIp]) return;
    if (state.vncViewOnly[state.activeIp]) return;
    e.preventDefault();
    boostVncPoll();
    const { x, y } = canvasToFbCoords(e);
    const wheelBit = e.deltaY < 0 ? 8 : 16;
    invokeCmd("vnc_pointer", { ip: state.activeIp, x, y, mask: pointerMask | wheelBit });
    invokeCmd("vnc_pointer", { ip: state.activeIp, x, y, mask: pointerMask });
  }, { passive: false });

  vncCanvas!.addEventListener("keydown", (e) => {
    if (!canInvoke() || !state.activeIp || !state.vncConnected[state.activeIp]) return;
    if (state.vncViewOnly[state.activeIp]) return;
    boostVncPoll();
    const ks = keyToKeysym(e);
    if (ks) {
      e.preventDefault();
      invokeCmd("vnc_key", { ip: state.activeIp, keysym: ks, down: true });
    }
  });
  vncCanvas!.addEventListener("keyup", (e) => {
    if (!canInvoke() || !state.activeIp || !state.vncConnected[state.activeIp]) return;
    if (state.vncViewOnly[state.activeIp]) return;
    const ks = keyToKeysym(e);
    if (ks) {
      e.preventDefault();
      invokeCmd("vnc_key", { ip: state.activeIp, keysym: ks, down: false });
    }
  });

  document.querySelectorAll(".depth-btn").forEach((btn) => {
    (btn as HTMLElement).onclick = () => {
      document.querySelectorAll(".depth-btn").forEach((b) => b.classList.remove("active"));
      btn.classList.add("active");
      state.depth = Number((btn as HTMLElement).dataset.depth);
      if (canInvoke() && state.activeIp && state.vncConnected[state.activeIp]) {
        invokeCmd("vnc_set_depth", { ip: state.activeIp, depth: state.depth });
      } else {
        bridge?.renderWorkspace();
      }
    };
  });

  btnVncConnect!.onclick = () => toggleVncConnect();

  document.getElementById("btnVncFullscreen")!.onclick = () => {
    if (!document.fullscreenElement) {
      vncScreen?.requestFullscreen?.();
    } else {
      document.exitFullscreen?.();
    }
  };

  document.getElementById("btnVncViewOnly")!.onclick = () => toggleViewOnly();
  document.getElementById("btnVncScreenshot")!.onclick = () => saveScreenshot();
}

export function getVncCanvas(): HTMLCanvasElement | null {
  return vncCanvas;
}

export function getVncCtx(): CanvasRenderingContext2D | null {
  return vncCtx;
}

export function getBtnVncConnect(): HTMLButtonElement | null {
  return btnVncConnect;
}

// ── Standalone VNC-окно ───────────────────────────────────────────

export function mountStandaloneVnc(ip: string, theme: string, defaultDepth: number): void {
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

  const canvas = document.getElementById("vncSoloCanvas") as HTMLCanvasElement;
  const ctx = canvas.getContext("2d")!;
  const statusEl = document.getElementById("vncSoloStatus")!;
  const stage = document.getElementById("vncSoloStage")!;

  async function doConnect(): Promise<void> {
    if (!canInvoke()) return;
    statusEl.textContent = "Запуск x11vnc и подключение...";
    try {
      await invokeCmd("vnc_connect", { ip, depth });
      connected = true;
      statusEl.textContent = `Подключено (${depth} бит)`;
      canvas.focus();
    } catch (e) {
      connected = false;
      statusEl.textContent = `Ошибка: ${e}`;
    }
  }

  function toFb(e: MouseEvent | WheelEvent): { x: number; y: number } {
    const rect = canvas.getBoundingClientRect();
    if (!rect.width || !rect.height || !canvas.width || !canvas.height) return { x: 0, y: 0 };
    const rx = ((e.clientX - rect.left) / rect.width) * canvas.width;
    const ry = ((e.clientY - rect.top) / rect.height) * canvas.height;
    return {
      x: Math.max(0, Math.min(canvas.width - 1, Math.round(rx))),
      y: Math.max(0, Math.min(canvas.height - 1, Math.round(ry))),
    };
  }

  function sendPtr(e: MouseEvent): void {
    if (!canInvoke() || !connected) return;
    const { x, y } = toFb(e);
    invokeCmd("vnc_pointer", { ip, x, y, mask: pointerMaskLocal });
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
    if (!canInvoke() || !connected) return;
    e.preventDefault();
    soloBoost();
    const { x, y } = toFb(e);
    const wheelBit = e.deltaY < 0 ? 8 : 16;
    invokeCmd("vnc_pointer", { ip, x, y, mask: pointerMaskLocal | wheelBit });
    invokeCmd("vnc_pointer", { ip, x, y, mask: pointerMaskLocal });
  }, { passive: false });
  canvas.addEventListener("contextmenu", (e) => e.preventDefault());
  canvas.addEventListener("keydown", (e) => {
    if (!canInvoke() || !connected) return;
    soloBoost();
    const ks = keyToKeysym(e);
    if (ks) {
      e.preventDefault();
      invokeCmd("vnc_key", { ip, keysym: ks, down: true });
    }
  });
  canvas.addEventListener("keyup", (e) => {
    if (!canInvoke() || !connected) return;
    const ks = keyToKeysym(e);
    if (ks) {
      e.preventDefault();
      invokeCmd("vnc_key", { ip, keysym: ks, down: false });
    }
  });

  document.querySelectorAll("[data-vdepth]").forEach((btn) => {
    (btn as HTMLElement).onclick = () => {
      document.querySelectorAll("[data-vdepth]").forEach((b) => b.classList.remove("active"));
      btn.classList.add("active");
      depth = Number((btn as HTMLElement).dataset.vdepth);
      if (canInvoke() && connected) {
        invokeCmd("vnc_set_depth", { ip, depth });
        statusEl.textContent = `Подключено (${depth} бит)`;
      }
    };
  });

  document.getElementById("vncSoloReconnect")!.onclick = () => doConnect();
  document.getElementById("vncSoloFullscreen")!.onclick = () => {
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
  async function soloRafLoop(ts: number): Promise<void> {
    requestAnimationFrame(soloRafLoop);
    if (!canInvoke() || !connected || busy) return;
    const minDelay = soloIdleStreak < 4 ? 16 : soloIdleStreak < 12 ? 40 : 80;
    if (ts - soloLastPollTs < minDelay) return;
    busy = true;
    soloLastPollTs = ts;
    try {
      if (++soloStateTick % 15 === 0) {
        const st = await invokeCmd("vnc_poll_state", { ip });
        if (st?.error) statusEl.textContent = `Ошибка: ${st.error}`;
        if (st?.closed) {
          connected = false;
          statusEl.textContent = "Соединение закрыто";
          return;
        }
      }
      const buf = await invokeCmd("vnc_poll_frame", { ip });
      if (applyVncFrameBuffer(canvas, ctx, buf)) {
        soloIdleStreak = 0;
      } else {
        soloIdleStreak++;
        if (buf && buf.byteLength >= 7 && new DataView(buf).getUint8(0) === 1) {
          invokeCmd("vnc_request_full_frame", { ip }).catch(() => {});
        }
      }
    } catch {
      // кадр пропущен
    } finally {
      busy = false;
    }
  }
  requestAnimationFrame(soloRafLoop);

  doConnect();
}
