// Темы: встроенные палитры, кастомные темы из themes/, быстрое переключение.

import { emitEvent, canInvoke, invokeCmd } from "../ipc/client";

export interface ThemeDef {
  id: string;
  label: string;
  base: string;
  is_light: boolean;
  tokens: Record<string, string>;
}

export const BUILTIN_THEMES: ThemeDef[] = [
  { id: "light", label: "Светлая", base: "light", is_light: true, tokens: {} },
  { id: "dark", label: "Тёмная", base: "dark", is_light: false, tokens: {} },
  { id: "vice-light", label: "Vice City Sunset", base: "vice-light", is_light: true, tokens: {} },
  { id: "vice-dark", label: "Vice City Midnight", base: "vice-dark", is_light: false, tokens: {} },
];

let allThemes: ThemeDef[] = [...BUILTIN_THEMES];
let appliedTokenKeys: string[] = [];

export function getAllThemes(): ThemeDef[] {
  return allThemes;
}

export function getThemeSelect(): HTMLSelectElement | null {
  return document.getElementById("themeSelect") as HTMLSelectElement | null;
}

export function rebuildThemeSelect(): void {
  const themeSelect = getThemeSelect();
  if (!themeSelect) return;
  const prev = localStorage.getItem("cc_theme") || themeSelect.value || "light";
  themeSelect.innerHTML = "";
  for (const t of allThemes) {
    const opt = document.createElement("option");
    opt.value = t.id;
    opt.textContent = t.label;
    themeSelect.appendChild(opt);
  }
  themeSelect.value = allThemes.some((t) => t.id === prev) ? prev : "light";
}

function updateQuickThemeIcon(theme: string): void {
  const isDark = theme === "dark" || theme === "vice-dark";
  document.getElementById("themeIconSun")?.classList.toggle("hidden", isDark);
  document.getElementById("themeIconMoon")?.classList.toggle("hidden", !isDark);
}

export function updateAnimationsRowVisibility(): void {
  const row = document.getElementById("cfgAnimationsRow");
  if (!row) return;
  const theme = document.documentElement.getAttribute("data-theme") || "light";
  row.hidden = !theme.startsWith("vice");
}

export function applyTheme(themeId: string): void {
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
  const themeSelect = getThemeSelect();
  if (themeSelect) themeSelect.value = found.id;
  updateQuickThemeIcon(found.is_light ? "light" : "dark");
  updateAnimationsRowVisibility();
  emitEvent("cc-theme-changed", {
    theme: found.id,
    base,
    tokens: found.tokens || {},
  });
}

export async function loadAllThemes(): Promise<void> {
  const map = new Map(BUILTIN_THEMES.map((t) => [t.id, { ...t }]));
  if (canInvoke()) {
    try {
      const custom = await invokeCmd("list_custom_themes");
      if (Array.isArray(custom)) {
        for (const ct of custom) {
          const prev = map.get(ct.id);
          map.set(ct.id, {
            id: ct.id,
            label: ct.name || ct.label || ct.id,
            base: ct.base || prev?.base || (ct.is_light ? "light" : "dark"),
            is_light: Boolean(ct.is_light),
            tokens: { ...(prev?.tokens || {}), ...(ct.tokens || {}) },
          });
        }
      }
    } catch {
      // кастомные темы недоступны — остаются встроенные
    }
  }
  allThemes = Array.from(map.values());
  rebuildThemeSelect();
}

export function wireThemeControls(): void {
  const themeSelect = getThemeSelect();
  const btnQuickTheme = document.getElementById("btnQuickTheme");
  const themeQuickMenu = document.getElementById("themeQuickMenu");

  themeSelect!.onchange = () => applyTheme(themeSelect!.value);

  btnQuickTheme!.onclick = () => {
    const cur = localStorage.getItem("cc_theme") || "light";
    const next =
      cur === "vice-light" ? "vice-dark"
      : cur === "vice-dark" ? "vice-light"
      : cur === "light" ? "dark"
      : cur === "dark" ? "light"
      : allThemes.find((t) => t.id === cur)?.is_light ? "dark" : "light";
    applyTheme(next);
  };

  btnQuickTheme!.oncontextmenu = (e) => {
    e.preventDefault();
    e.stopPropagation();
    const cur = document.documentElement.getAttribute("data-theme") || "light";
    themeQuickMenu!.innerHTML = "";
    for (const t of allThemes) {
      const item = document.createElement("button");
      item.className = "ctx-item ctx-item-row";
      item.innerHTML = `<span>${t.label}</span><span>${t.id === cur ? "●" : ""}</span>`;
      item.onclick = (ev) => {
        ev.stopPropagation();
        themeQuickMenu!.classList.add("hidden");
        applyTheme(t.id);
      };
      themeQuickMenu!.appendChild(item);
    }
    const rect = btnQuickTheme!.getBoundingClientRect();
    themeQuickMenu!.style.left = `${rect.right + 6}px`;
    themeQuickMenu!.style.top = `${Math.max(8, rect.bottom - 128)}px`;
    themeQuickMenu!.classList.remove("hidden");
  };

  document.addEventListener("click", () => themeQuickMenu?.classList.add("hidden"));
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape") themeQuickMenu?.classList.add("hidden");
  });
}
