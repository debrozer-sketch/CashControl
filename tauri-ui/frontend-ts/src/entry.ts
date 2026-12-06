// Точка входа CashControl: читает window.__CC_INIT__ и запускает нужный режим.
// Порядок важен: main-модуль исполняет верхнеуровневую привязку DOM (index.html),
// затем — диспетчеризация standalone-режимов (замена body), иначе — bootstrap главного окна.

import { mountStandaloneTerminal } from "./apps/term";
import { mountStandaloneDb } from "./apps/db";
import { mountStandaloneKeyboard } from "./apps/kb";
import { mountStandaloneVnc } from "./apps/vnc";
import { mountEditor } from "./apps/editor";
import { bootstrap } from "./apps/main";

document.addEventListener("contextmenu", (e) => e.preventDefault());

interface CcInit {
  view?: string;
  ip?: string;
  theme?: string;
  modelHint?: string | null;
  depth?: number;
  filePath?: string;
  title?: string;
}

const init = (window as unknown as { __CC_INIT__?: CcInit }).__CC_INIT__;

if (init?.view === "terminal" && init.ip) {
  mountStandaloneTerminal(init.ip);
} else if (init?.view === "db") {
  mountStandaloneDb(init.ip || "", init.theme || "");
} else if (init?.view === "keyboard" && init.ip) {
  mountStandaloneKeyboard(init.ip, init.theme || "", init.modelHint || null);
} else if (init?.view === "vnc" && init.ip) {
  mountStandaloneVnc(init.ip, init.theme || "", init.depth || 8);
} else if (init?.view === "editor" && init.filePath) {
  mountEditor(init.filePath, init.title || init.filePath, init.theme || "light");
} else {
  bootstrap();
}
