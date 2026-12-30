// Темы: палитра (data-theme), скин (data-skin), кастомные темы из themes/.
import { emitEvent, canInvoke, invokeCmd, listenEvent } from "../ipc/client";

export type ThemeSkin = "modern" | "win95";

export interface ThemeFeatures {
  animations?: boolean;
}

export interface ThemeDef {
  id: string;
  label: string;
  base: string;
  is_light: boolean;
  skin: ThemeSkin;
  features: ThemeFeatures;
  tokens: Record<string, string>;
}

export interface ThemePayload {
  theme: string;
  base?: string;
  skin?: string;
  is_light?: boolean;
  features?: ThemeFeatures;
  tokens?: Record<string, string>;
}

interface ApplyOptions {
  persist?: boolean;
  emit?: boolean;
}

function normalizeSkin(v: string | undefined): ThemeSkin {
  return v === "win95" ? "win95" : "modern";
}

function defaultFeatures(base: string): ThemeFeatures {
  return { animations: base.startsWith("vice") };
}

export const BUILTIN_THEMES: ThemeDef[] = [
  { id: "light", label: "Светлая", base: "light", is_light: true, skin: "modern", features: defaultFeatures("light"), tokens: {} },
  { id: "dark", label: "Тёмная", base: "dark", is_light: false, skin: "modern", features: defaultFeatures("dark"), tokens: {} },
  { id: "vice-light", label: "Vice City Sunset", base: "vice-light", is_light: true, skin: "modern", features: defaultFeatures("vice-light"), tokens: {} },
  { id: "vice-dark", label: "Vice City Midnight", base: "vice-dark", is_light: false, skin: "modern", features: defaultFeatures("vice-dark"), tokens: {} },
  { id: "win95", label: "Windows 95", base: "win95", is_light: true, skin: "win95", features: { animations: false }, tokens: {} },
];

let allThemes: ThemeDef[] = BUILTIN_THEMES.map((t) => ({ ...t }));
let appliedTokenKeys: string[] = [];
let currentTheme: ThemeDef | null = null;
let runtimeWired = false;

export function getAllThemes(): ThemeDef[] {
  return allThemes;
}

export function getCurrentThemeId(): string {
  return currentTheme?.id || localStorage.getItem("cc_theme") || "light";
}

function getThemeSelect(): HTMLSelectElement | null {
  return document.getElementById("themeSelect") as HTMLSelectElement | null;
}

export function rebuildThemeSelect(): void {
  const themeSelect = getThemeSelect();
  if (!themeSelect) return;
  const prev = getCurrentThemeId();
  themeSelect.innerHTML = "";
  for (const t of allThemes) {
    const opt = document.createElement("option");
    opt.value = t.id;
    opt.textContent = t.label;
    themeSelect.appendChild(opt);
  }
  themeSelect.value = allThemes.some((t) => t.id === prev) ? prev : "light";
}

function updateQuickThemeIcon(isLight: boolean): void {
  document.getElementById("themeIconSun")?.classList.toggle("hidden", !isLight);
  document.getElementById("themeIconMoon")?.classList.toggle("hidden", isLight);
}

export function updateAnimationsRowVisibility(): void {
  const row = document.getElementById("cfgAnimationsRow");
  if (!row) return;
  const base = currentTheme?.base || document.documentElement.getAttribute("data-theme") || "light";
  const feature = currentTheme?.features?.animations;
  row.hidden = !(feature ?? base.startsWith("vice"));
}

function applyDef(def: ThemeDef, opts: ApplyOptions): void {
  const rootStyle = document.documentElement.style;
  for (const k of appliedTokenKeys) rootStyle.removeProperty(k);
  appliedTokenKeys = [];

  document.documentElement.setAttribute("data-theme", def.base);
  document.documentElement.setAttribute("data-skin", def.skin);
  document.documentElement.setAttribute("data-theme-id", def.id);

  const tokens: Record<string, string> = {};
  for (const [k, v] of Object.entries(def.tokens || {})) {
    if (k.startsWith("--") && typeof v === "string") {
      rootStyle.setProperty(k, v);
      appliedTokenKeys.push(k);
      tokens[k] = v;
    }
  }

  currentTheme = def;
  if (opts.persist) localStorage.setItem("cc_theme", def.id);
  const themeSelect = getThemeSelect();
  if (themeSelect) themeSelect.value = def.id;
  updateQuickThemeIcon(def.is_light);
  updateAnimationsRowVisibility();
  if (opts.emit) {
    emitEvent("cc-theme-changed", {
      theme: def.id,
      base: def.base,
      skin: def.skin,
      is_light: def.is_light,
      features: def.features,
      tokens,
    } satisfies ThemePayload);
  }
}

export function applyTheme(themeId: string, options: ApplyOptions = {}): void {
  const found = allThemes.find((t) => t.id === themeId) || allThemes.find((t) => t.id === "light") || allThemes[0];
  if (!found) return;
  applyDef(found, { persist: options.persist ?? true, emit: options.emit ?? true });
}

export function applyThemePayload(payload: ThemePayload, options: ApplyOptions = {}): void {
  if (!payload || typeof payload.theme !== "string") return;
  const known = allThemes.find((t) => t.id === payload.theme);
  const base = payload.base || known?.base || (payload.is_light === false ? "dark" : "light");
  const skin = normalizeSkin(payload.skin ?? known?.skin);
  const features = payload.features ?? known?.features ?? defaultFeatures(base);
  const def: ThemeDef = {
    id: payload.theme,
    label: known?.label || payload.theme,
    base,
    is_light: payload.is_light ?? known?.is_light ?? !base.includes("dark"),
    skin,
    features,
    tokens: payload.tokens ?? known?.tokens ?? {},
  };
  applyDef(def, { persist: options.persist ?? false, emit: options.emit ?? false });
}

export async function loadAllThemes(): Promise<void> {
  const map = new Map(BUILTIN_THEMES.map((t) => [t.id, { ...t, features: { ...t.features }, tokens: { ...t.tokens } }]));
  if (canInvoke()) {
    try {
      const custom = await invokeCmd("list_custom_themes");
      if (Array.isArray(custom)) {
        for (const ct of custom) {
          const prev = map.get(ct.id);
          const base = ct.base || prev?.base || (ct.is_light ? "light" : "dark");
          const skin = normalizeSkin(ct.skin ?? prev?.skin);
          const features = ct.features ?? prev?.features ?? defaultFeatures(base);
          map.set(ct.id, {
            id: ct.id,
            label: ct.name || ct.label || ct.id,
            base,
            is_light: Boolean(ct.is_light),
            skin,
            features,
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

export async function initThemeRuntime(initialThemeId?: string): Promise<void> {
  await loadAllThemes();
  const initial = initialThemeId || localStorage.getItem("cc_theme") || "light";
  applyTheme(initial, { persist: false, emit: false });
  if (!runtimeWired) {
    runtimeWired = true;
    listenEvent("cc-theme-changed", (payload) => {
      if (payload && typeof payload === "object") {
        applyThemePayload(payload as ThemePayload, { persist: false, emit: false });
      }
    });
  }
  (window as unknown as { __CC_APPLY_THEME__?: (id: string) => void }).__CC_APPLY_THEME__ = (id: string) => {
    if (typeof id === "string" && id) applyTheme(id, { persist: false, emit: false });
  };
}

export function wireThemeControls(): void {
  const themeSelect = getThemeSelect();
  const btnQuickTheme = document.getElementById("btnQuickTheme");
  const themeQuickMenu = document.getElementById("themeQuickMenu");
  if (!themeSelect || !btnQuickTheme || !themeQuickMenu) return;

  themeSelect.onchange = () => applyTheme(themeSelect.value);

  btnQuickTheme.onclick = () => {
    const cur = getCurrentThemeId();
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
    const cur = getCurrentThemeId();
    themeQuickMenu.innerHTML = "";
    for (const t of allThemes) {
      const item = document.createElement("button");
      item.className = "ctx-item ctx-item-row";
      const label = document.createElement("span");
      label.textContent = t.label;
      const mark = document.createElement("span");
      mark.textContent = t.id === cur ? "●" : "";
      item.append(label, mark);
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

  document.addEventListener("click", () => themeQuickMenu.classList.add("hidden"));
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape") themeQuickMenu.classList.add("hidden");
  });
}
