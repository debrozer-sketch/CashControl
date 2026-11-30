const invoke = window.__TAURI__?.core?.invoke;

document.addEventListener("contextmenu", (e) => e.preventDefault());

const params = new URLSearchParams(window.location.search);
const ip = params.get("ip") || "";
const termBox = document.getElementById("termBox");
const termText = document.getElementById("termText");

let pollTimer = null;

function stripAnsi(text) {
  return text
    .replace(/\x1b\[[0-9;?]*[ -/]*[@-~]/g, "")
    .replace(/\x1b\][^\x07]*\x07/g, "")
    .replace(/\r/g, "");
}

function appendText(chunk) {
  termText.textContent += chunk;
  if (termText.textContent.length > 80000) {
    termText.textContent = termText.textContent.slice(-60000);
  }
  termBox.scrollTop = termBox.scrollHeight;
}

async function start() {
  if (!invoke || !ip) {
    appendText("IP не задан\n");
    return;
  }
  appendText(`Подключение к ${ip}...\n`);
  termBox.focus();
  try {
    await invoke("term_open", { ip, cols: 100, rows: 30 });
    termText.textContent = "";
    pollTimer = setInterval(async () => {
      try {
        const res = await invoke("term_poll", { ip });
        if (Array.isArray(res.chunks) && res.chunks.length > 0) {
          appendText(stripAnsi(res.chunks.join("")));
        }
        if (res.closed) {
          clearInterval(pollTimer);
          pollTimer = null;
          appendText(`\n[сессия завершена${res.reason ? ": " + res.reason : ""}]\n`);
        }
      } catch (_e) {}
    }, 25);
  } catch (e) {
    appendText(`Ошибка: ${e}\n`);
  }
}

termBox.addEventListener("keydown", (e) => {
  if (!invoke || !ip) return;
  if (e.ctrlKey && e.key.toLowerCase() === "v") return;
  if (e.ctrlKey && e.key.toLowerCase() === "c") {
    const sel = window.getSelection()?.toString();
    if (sel) return;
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
    invoke("term_write", { ip, data: map[e.key] });
  } else if (e.key.length === 1 && !e.ctrlKey && !e.altKey) {
    e.preventDefault();
    invoke("term_write", { ip, data: e.key });
  }
});

termBox.addEventListener("paste", (e) => {
  if (!invoke || !ip) return;
  const txt = e.clipboardData?.getData("text");
  if (txt) {
    e.preventDefault();
    invoke("term_write", { ip, data: txt });
  }
});

window.addEventListener("beforeunload", () => {
  if (pollTimer) clearInterval(pollTimer);
  if (invoke && ip) invoke("term_close", { ip });
});

start();
