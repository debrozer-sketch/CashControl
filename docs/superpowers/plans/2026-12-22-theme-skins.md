# План реализации: скины и расширяемые темы

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans. Steps use checkbox (`- [ ]`) syntax.

**Goal:** Добавить в `CashControl4` слой скинов (`modern`, `win95`), встроенную тему `win95`, расширенные токены оформления и единый рантайм применения темы в главном и standalone-окнах, сохранив обратную совместимость старых тем и JSON.

**Architecture:** Палитра (`base`, `is_light`, `tokens`) и скин (`skin`) независимы. Rust DTO получает необязательные `skin` и `features`; TypeScript-рантайм в `core/themes.ts` применяет тему по id или готовому payload, выставляет `data-theme`, `data-skin`, `data-theme-id` и inline-токены, а standalone-окна используют тот же рантайм вместо дублирующего кода. CSS получает семантические токены с fallback на текущий вид и блок `html[data-skin="win95"]`.

**Tech Stack:** TypeScript 5.9 + esbuild, CSS, Rust/Tauri 2, serde.

**Spec:** `docs/superpowers/specs/2026-12-22-theme-skins-design.md`

## Global Constraints

- Старые JSON-темы без `skin`/`features`/`tokens` обязаны читаться; старые id тем и `localStorage.cc_theme` сохраняются; внешний вид `light`, `dark`, `vice-light`, `vice-dark` и старых JSON из `data/themes` не меняется.
- Произвольный CSS/JS из файла темы не подключается. Используются только встроенные скины `modern` и `win95`; неизвестный `skin` даёт `modern`.
- `data-theme` всегда палитра (`base`), `data-skin` скин, `data-theme-id` id темы. В `data-theme` никогда не пишется id кастомной темы.
- Standalone-окна не перезаписывают `localStorage.cc_theme`; это делает только главное окно.
- Событие `cc-theme-changed` сохраняет поля `theme`, `base`, `tokens` и добавляет `skin`, `is_light`, `features`. Применение payload из события не эмитит событие повторно.
- Внешние Slint-приложения `cc-termui`/`cc-files` продолжают получать базовую палитру (`data-theme`), а не id темы.
- В рабочем дереве есть незакоммиченные правки пользователя (`tauri-ui/src-tauri/Cargo.toml`, `Cargo.lock`, `docs/backlog.md`, `launcher.rs`, `updater.rs`, `lib.rs` и другие). Коммитить только свои файлы/hunks; перед коммитом проверять `git diff --cached --stat`.
- Фронтенд собирается из `tauri-ui/frontend-ts`: `npm --prefix tauri-ui/frontend-ts run build` обновляет `tauri-ui/frontend/app.js`. Не редактировать `app.js` руками.

---

### Task 0: Rust DTO и дефолтные темы

**Files:**
- Modify: `tauri-ui/src-tauri/src/lib.rs`

**Interfaces:**
- Produces: `CustomThemeDto` с полями `skin: Option<String>`, `features: Option<ThemeFeaturesDto>`, `tokens` с `#[serde(default)]`; `ThemeFeaturesDto { animations: Option<bool> }`; `ensure_default_themes` создаёт `win95.json` только в пустой папке.

- [ ] **Step 1: Расширить DTO**

В `tauri-ui/src-tauri/src/lib.rs` заменить `CustomThemeDto` на:

```rust
#[derive(serde::Serialize, serde::Deserialize, Clone, Default)]
pub struct ThemeFeaturesDto {
    pub animations: Option<bool>,
}

#[derive(serde::Serialize, serde::Deserialize, Clone)]
pub struct CustomThemeDto {
    pub id: String,
    pub name: String,
    pub base: String,
    pub is_light: bool,
    #[serde(default)]
    pub skin: Option<String>,
    #[serde(default)]
    pub features: Option<ThemeFeaturesDto>,
    #[serde(default)]
    pub tokens: std::collections::HashMap<String, String>,
}
```

- [ ] **Step 2: Добавить `win95.json` в дефолтный набор**

В `ensure_default_themes` изменить тип массива `[(&str, &str); 4]` на `[(&str, &str); 5]` и добавить элемент (формат существующих записей, кириллица в UTF-8):

```json
{
  "id": "win95",
  "name": "Windows 95",
  "base": "win95",
  "is_light": true,
  "skin": "win95",
  "features": { "animations": false },
  "tokens": {}
}
```

Существующие файлы в непустой папке не перезаписываются: функция по-прежнему выходит при `!is_empty`.

- [ ] **Step 3: Добавить тесты в конец `lib.rs`**

```rust
#[cfg(test)]
mod theme_tests {
    use super::*;

    fn temp_themes_dir(tag: &str) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!(
            "cc4_theme_test_{tag}_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("themes")).unwrap();
        root
    }

    #[test]
    fn regress_old_theme_json_without_new_fields_parses() {
        let raw = r#"{
          "id": "legacy",
          "name": "Legacy",
          "base": "dark",
          "is_light": false,
          "tokens": { "--accent": "#ff0000" }
        }"#;
        let t: CustomThemeDto = serde_json::from_str(raw).unwrap();
        assert_eq!(t.id, "legacy");
        assert!(t.skin.is_none());
        assert!(t.features.is_none());
        assert_eq!(t.tokens.get("--accent").map(String::as_str), Some("#ff0000"));
    }

    #[test]
    fn regress_v2_theme_json_parses() {
        let raw = r#"{
          "id": "win95-custom",
          "name": "Win95 Custom",
          "base": "win95",
          "is_light": true,
          "skin": "win95",
          "features": { "animations": false },
          "tokens": { "--accent": "#000080" }
        }"#;
        let t: CustomThemeDto = serde_json::from_str(raw).unwrap();
        assert_eq!(t.skin.as_deref(), Some("win95"));
        assert_eq!(t.features.and_then(|f| f.animations), Some(false));
    }

    #[test]
    fn regress_empty_dir_gets_win95_and_existing_dir_is_untouched() {
        let root = temp_themes_dir("defaults");
        let themes = load_custom_themes_from(&root);
        assert!(themes.iter().any(|t| t.id == "win95"));
        assert!(root.join("themes").join("win95.json").is_file());

        let custom = root.join("themes").join("legacy.json");
        std::fs::write(
            &custom,
            r#"{"id":"legacy","name":"Legacy","base":"dark","is_light":false,"tokens":{}}"#,
        )
        .unwrap();
        let before = std::fs::read_to_string(&custom).unwrap();
        let themes2 = load_custom_themes_from(&root);
        assert!(themes2.iter().any(|t| t.id == "legacy"));
        assert_eq!(std::fs::read_to_string(&custom).unwrap(), before);
        assert!(!root.join("themes").join("light.json").exists());
        let _ = std::fs::remove_dir_all(&root);
    }
}
```

- [ ] **Step 4: Проверить сборку и тесты**

Run (GNU PATH как в `AGENTS.md`):

```powershell
cargo +stable-x86_64-pc-windows-gnu check --offline --manifest-path tauri-ui\src-tauri\Cargo.toml
cargo +stable-x86_64-pc-windows-gnu test --offline --manifest-path tauri-ui\src-tauri\Cargo.toml --lib theme_tests
```

Если тестовый бинарник Tauri падает с `0xc0000139` до запуска тестов, использовать RUSTFLAGS manifest-resource workaround из `task-2-report.md`; не менять исходники ради обхода линкера. Если `lib.rs` содержит чужие незакоммиченные правки, коммитить только свои hunks через временный индекс.

- [ ] **Step 5: Commit**

```bash
git add tauri-ui/src-tauri/src/lib.rs
git commit -m "feat(themes): DTO v2 и дефолтная тема win95"
```

---

### Task 1: Рантайм тем и типы

**Files:**
- Modify: `tauri-ui/frontend-ts/src/ipc/types.ts`
- Replace: `tauri-ui/frontend-ts/src/core/themes.ts`

**Interfaces:**
- Produces: `ThemeSkin`, `ThemeFeatures`, `ThemePayload`, `ThemeDef` (поля `skin`, `features`),
  `applyTheme(id, options?)`, `applyThemePayload(payload, options?)`,
  `initThemeRuntime(initialId?)`, `getCurrentThemeId()`, `window.__CC_APPLY_THEME__`.

- [ ] **Step 1: Обновить `ThemeDef` в `ipc/types.ts`**

```ts
export interface ThemeDef {
  id: string;
  name?: string;
  label?: string;
  base?: string;
  is_light?: boolean;
  skin?: string;
  features?: { animations?: boolean };
  tokens?: Record<string, string>;
}
```

- [ ] **Step 2: Переписать `core/themes.ts`**

```ts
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
```

- [ ] **Step 3: Проверить typecheck**

Run: `npm --prefix tauri-ui/frontend-ts run typecheck`
Expected: ошибок нет (ошибки по несвязанным незакоммиченным файлам зафиксировать отдельно).

- [ ] **Step 4: Commit только после Task 2-3**

Коммит рантайма объединяется с CSS и standalone-интеграцией в один коммит темы, чтобы `app.js` не оказался в промежуточном нерабочем состоянии. Промежуточно можно не коммитить.

---

### Task 2: Токены CSS и скин `win95`

**Files:**
- Modify: `tauri-ui/frontend/styles.css`

**Interfaces:**
- Produces: семантические CSS-токены в `:root`; палитра `html[data-theme="win95"]`; блок `html[data-skin="win95"]`.

- [ ] **Step 1: Добавить токены в `:root`**

Сохранить существующие переменные и добавить рядом:

```css
--font-ui: "Segoe UI", system-ui, -apple-system, sans-serif;
--font-mono: Consolas, "Cascadia Mono", monospace;
--font-size-ui: 13px;
--radius-button: var(--radius-control);
--radius-input: var(--radius-control);
--radius-window: var(--radius-panel);
--border-width: 1px;
--control-bg: var(--bg-surface);
--control-bg-hover: var(--bg-hover);
--control-bg-active: var(--bg-nested);
--control-fg: var(--text-primary);
--control-border: var(--border-primary);
--control-shadow: none;
--control-shadow-active: none;
--input-bg: var(--bg-nested);
--input-fg: var(--text-primary);
--input-border: var(--border-primary);
--input-shadow: none;
--focus-outline: 2px solid var(--accent);
--titlebar-bg: var(--bg-topbar);
--titlebar-fg: var(--text-primary);
--titlebar-border: var(--border-primary);
--panel-shadow: var(--shadow-card);
--tab-bg: var(--bg-nested);
--tab-active-bg: var(--bg-surface);
--table-header-bg: var(--bg-nested);
--scrollbar-track: transparent;
--scrollbar-thumb: var(--border-primary);
--scrollbar-size: 10px;
```

- [ ] **Step 2: Токенизировать ключевые компоненты**

Для перечисленных селекторов заменить прямые значения на новые токены с fallback на прежнее значение (чтобы старые темы выглядели одинаково): `.ui-btn` и его состояния (`:hover`, `:active`, `.primary`, `.danger`, `.is-active`), `.rail-btn`, `.tb-btn`/`.tb-btn::before`, `.db-icon-btn`, `.depth-btn`, `.cat-btn-*`, `input`/`select`/`textarea` в `.modal-box`, `.db-search`, `.db-grid-bar input`, `.db-bottom-bar input`, `.db-where-bar input`, `.db-select-strip select`, `.db-sql-panel textarea`, `.modal-box`, `.modal-settings`, `.modal-help`, `.modal-kb`, `.modal-wizard`, `.info-card`, `.settings-card`, `.custom-titlebar`, `.titlebar-title`, `.tb-btn`, `.tabs`, `.tab`, `.db-grid-card`, `.db-table th`, `.db-table td`, `.kb-key`, `*::-webkit-scrollbar`, `*::-webkit-scrollbar-thumb`, `*::-webkit-scrollbar-track`. Для `font-family` заменить объявления `"Segoe UI"...` на `var(--font-ui, "Segoe UI", system-ui, -apple-system, sans-serif)` и моно-шрифты на `var(--font-mono, Consolas, "Cascadia Mono", monospace)`. Вне ключевых компонентов остаточные хардкоды допускаются.

- [ ] **Step 3: Добавить палитру `win95`**

```css
html[data-theme="win95"] {
  --bg-primary: #ffffff;
  --app-bg: #008080;
  --bg-rail: #c0c0c0;
  --bg-topbar: #c0c0c0;
  --bg-topbar-solid: #c0c0c0;
  --bg-secondary: #c0c0c0;
  --bg-surface: #c0c0c0;
  --bg-nested: #ffffff;
  --bg-hover: #d4d0c8;
  --text-primary: #000000;
  --text-secondary: #303030;
  --border-primary: #808080;
  --accent: #000080;
  --accent-secondary: #008080;
  --accent-coral: #800000;
  --accent-glow: rgba(0, 0, 128, 0.25);
  --info: #000080;
  --warning: #808000;
  --success: #008000;
  --error: #800000;
  --shadow-card: none;
  --radius-panel: 0px;
  --radius-control: 0px;
  --radius-sm: 0px;
}
```

- [ ] **Step 4: Добавить скин `win95`**

Блок `html[data-skin="win95"]` без изменения сетки/размеров:

```css
html[data-skin="win95"] {
  --font-ui: "MS Sans Serif", Tahoma, "Segoe UI", sans-serif;
  --font-mono: Fixedsys, "Courier New", monospace;
  --font-size-ui: 12px;
  --radius-panel: 0px;
  --radius-control: 0px;
  --radius-sm: 0px;
  --radius-button: 0px;
  --radius-input: 0px;
  --radius-window: 0px;
  --control-bg: #c0c0c0;
  --control-bg-hover: #d4d0c8;
  --control-bg-active: #a0a0a0;
  --control-fg: #000000;
  --control-border: #000000;
  --control-shadow: inset -1px -1px 0 #0a0a0a, inset 1px 1px 0 #ffffff, inset -2px -2px 0 #808080, inset 2px 2px 0 #d4d0c8;
  --control-shadow-active: inset 1px 1px 0 #0a0a0a, inset -1px -1px 0 #ffffff, inset 2px 2px 0 #808080, inset -2px -2px 0 #d4d0c8;
  --input-bg: #ffffff;
  --input-fg: #000000;
  --input-border: #808080;
  --input-shadow: inset 1px 1px 0 #0a0a0a, inset -1px -1px 0 #ffffff, inset 2px 2px 0 #808080, inset -2px -2px 0 #d4d0c8;
  --focus-outline: 1px dotted #000000;
  --titlebar-bg: linear-gradient(90deg, #000080, #1084d0);
  --titlebar-fg: #ffffff;
  --titlebar-border: #000000;
  --panel-shadow: inset 1px 1px 0 #ffffff, inset -1px -1px 0 #0a0a0a, inset 2px 2px 0 #d4d0c8, inset -2px -2px 0 #808080;
  --tab-bg: #c0c0c0;
  --tab-active-bg: #d4d0c8;
  --table-header-bg: #c0c0c0;
  --scrollbar-track: #ffffff;
  --scrollbar-thumb: #c0c0c0;
  --scrollbar-size: 16px;
}

html[data-skin="win95"] .ui-btn,
html[data-skin="win95"] .rail-btn,
html[data-skin="win95"] .tb-btn,
html[data-skin="win95"] .db-icon-btn,
html[data-skin="win95"] .kb-key {
  border-radius: 0;
  border: 1px solid #000000;
  background: var(--control-bg);
  color: var(--control-fg);
  box-shadow: var(--control-shadow);
  transition: none;
}
html[data-skin="win95"] .ui-btn:active,
html[data-skin="win95"] .rail-btn:active,
html[data-skin="win95"] .kb-key:active {
  box-shadow: var(--control-shadow-active);
  transform: none;
}
html[data-skin="win95"] .ui-btn:focus-visible,
html[data-skin="win95"] input:focus-visible,
html[data-skin="win95"] select:focus-visible,
html[data-skin="win95"] textarea:focus-visible {
  outline: var(--focus-outline);
  outline-offset: 1px;
}
html[data-skin="win95"] input,
html[data-skin="win95"] select,
html[data-skin="win95"] textarea {
  border-radius: 0;
  background: var(--input-bg);
  color: var(--input-fg);
  border: 1px solid var(--input-border);
  box-shadow: var(--input-shadow);
}
html[data-skin="win95"] .modal-box,
html[data-skin="win95"] .modal-settings,
html[data-skin="win95"] .modal-help,
html[data-skin="win95"] .modal-kb,
html[data-skin="win95"] .modal-wizard,
html[data-skin="win95"] .info-card,
html[data-skin="win95"] .settings-card,
html[data-skin="win95"] .db-grid-card {
  border-radius: 0;
  background: var(--bg-surface);
  border: 1px solid #000000;
  box-shadow: var(--panel-shadow);
  transition: none;
}
html[data-skin="win95"] .custom-titlebar,
html[data-skin="win95"] .db-topbar {
  background: var(--titlebar-bg);
  color: var(--titlebar-fg);
  border-radius: 0;
  border-bottom: 1px solid var(--titlebar-border);
}
html[data-skin="win95"] .titlebar-title,
html[data-skin="win95"] .db-topbar h2 {
  color: var(--titlebar-fg);
  font-weight: 700;
}
html[data-skin="win95"] .tb-btn:hover { color: var(--titlebar-fg); }
html[data-skin="win95"] .tb-btn:hover::before { background: rgba(255, 255, 255, 0.25); border-radius: 0; }
html[data-skin="win95"] .db-table th {
  background: var(--table-header-bg);
  border-radius: 0;
  border: 1px solid #808080;
}
html[data-skin="win95"] *::-webkit-scrollbar { width: var(--scrollbar-size); height: var(--scrollbar-size); }
html[data-skin="win95"] *::-webkit-scrollbar-track { background: var(--scrollbar-track); border: 1px solid #808080; }
html[data-skin="win95"] *::-webkit-scrollbar-thumb { background: var(--scrollbar-thumb); border: 1px solid #000000; box-shadow: inset 1px 1px 0 #ffffff, inset -1px -1px 0 #808080; }
```

Дополнить точечно по скриншоту: квадратные кнопки титлбара (`.tb-btn::before { border-radius: 0 }`), плоские вкладки, заголовки `.info-card h3`/`.settings-card h4` без градиентов, отключение `transition` у контролов.

- [ ] **Step 5: Проверить сборку**

Run: `npm --prefix tauri-ui/frontend-ts run build`
Expected: `tsc --noEmit` и esbuild завершаются без ошибок.

---

### Task 3: Единый рантайм в standalone-окнах и передача id темы

**Files:**
- Modify: `tauri-ui/frontend-ts/src/apps/main.ts`
- Modify: `tauri-ui/frontend-ts/src/apps/db.ts`
- Modify: `tauri-ui/frontend-ts/src/apps/kb.ts`
- Modify: `tauri-ui/frontend-ts/src/apps/vnc.ts`
- Modify: `tauri-ui/frontend-ts/src/apps/editor.ts`
- Modify: `tauri-ui/src-tauri/src/lib.rs`

- [ ] **Step 1: Главное окно**

В `main.ts` заменить импорт темы на:

```ts
import { getCurrentThemeId, initThemeRuntime, updateAnimationsRowVisibility, wireThemeControls } from "../core/themes";
```

В `bootstrap()` заменить `await loadAllThemes(); applyTheme(...); updateAnimationsRowVisibility();` на `await initThemeRuntime();` (строку `updateAnimationsRowVisibility()` оставить, если она нужна после построения UI).

В обработчике `.tile-btn` (около строки 893) заменить:

```ts
const theme = document.documentElement.getAttribute("data-theme") || "light";
```

на:

```ts
const themeId = getCurrentThemeId();
const themeBase = document.documentElement.getAttribute("data-theme") || "light";
```

и передавать: `launch_vnc`, `open_keyboard_window`, `open_db_window` — `theme: themeId`; `launch_terminal`, `launch_file_manager` — `theme: themeBase`.

- [ ] **Step 2: Standalone-окна**

- `db.ts`: в начале `mountStandaloneDb` заменить блок чтения `activeTheme`/`list_custom_themes` и `listenEvent("cc-theme-changed", ...)` на `await initThemeRuntime(theme || undefined);`. Удалить ставший ненужным импорт темы не требуется, `invokeCmd`/`listenEvent` используются дальше.
- `kb.ts`: в начале `mountStandaloneKeyboard` заменить установку `data-theme` и `window.__TAURI__.event.listen` на `void initThemeRuntime(theme || undefined);`.
- `vnc.ts`: в начале `mountStandaloneVnc` заменить установку `data-theme` и listener на `void initThemeRuntime(theme || undefined);`.
- `editor.ts`: в `mountEditor` заменить `document.documentElement.setAttribute("data-theme", theme || "light")` на `void initThemeRuntime(theme || undefined);`. Удалить `listenEvent("cc-theme-changed", ...)` внутри `mountEditor`, оставить `MutationObserver` для CodeMirror и расширить его: `attributeFilter: ["data-theme", "data-skin", "style"]`.
- В `entry.ts` вызовы не менять, кроме при необходимости передачи `init.theme` в `mountStandaloneTerminal` (не требуется для обратной совместимости).

- [ ] **Step 3: Rust-команды для уже открытых окон**

В `lib.rs` в трёх местах (`open_keyboard_window`, `launch_vnc`, `open_db_window`) заменить eval:

```rust
"document.documentElement.setAttribute('data-theme', {});"
```

на вызов глобальной функции рантайма:

```rust
"if (typeof window.__CC_APPLY_THEME__ === 'function') {{ window.__CC_APPLY_THEME__({}); }}"
```

Аргумент `serde_json::to_string(&t)` оставить тем же. Новые окна получают id темы в `window.__CC_INIT__` (уже передаётся `theme`), `initThemeRuntime` применит её после загрузки.

- [ ] **Step 4: Проверить typecheck и сборку**

Run: `npm --prefix tauri-ui/frontend-ts run build`
Expected: без ошибок; `tauri-ui/frontend/app.js` обновлён.

- [ ] **Step 5: Commit**

Коммит после Tasks 1-3 (только свои файлы; `app.js` входит; чужие правки не трогать):

```bash
git add tauri-ui/frontend-ts/src/core/themes.ts tauri-ui/frontend-ts/src/ipc/types.ts tauri-ui/frontend-ts/src/apps/main.ts tauri-ui/frontend-ts/src/apps/db.ts tauri-ui/frontend-ts/src/apps/kb.ts tauri-ui/frontend-ts/src/apps/vnc.ts tauri-ui/frontend-ts/src/apps/editor.ts tauri-ui/frontend/styles.css tauri-ui/frontend/app.js tauri-ui/src-tauri/src/lib.rs
git commit -m "feat(themes): скины modern/win95, токены и единый рантайм тем"
```

---

### Task 4: Проверка и приёмка

**Files:**
- Modify: `docs/backlog.md` (только если файл чистый; иначе не трогать)

- [ ] **Step 1: Автоматические проверки**

```powershell
npm --prefix tauri-ui/frontend-ts run typecheck
npm --prefix tauri-ui/frontend-ts run build
cargo +stable-x86_64-pc-windows-gnu check --offline --manifest-path tauri-ui\src-tauri\Cargo.toml
cargo +stable-x86_64-pc-windows-gnu test --offline --manifest-path tauri-ui\src-tauri\Cargo.toml --lib theme_tests
```

Для Tauri-тестов при необходимости использовать RUSTFLAGS manifest-resource workaround из отчёта Task 2.

- [ ] **Step 2: Ручная проверка в приложении**

Запустить приложение (`dist`/Desktop копия собирается отдельно, если нужна поставка) и проверить:

1. `light`, `dark`, `vice-light`, `vice-dark` и четыре старых JSON в `data/themes` выглядят как до изменений.
2. Кастомная тема без `skin` применяется как `modern` в главном окне и в VNC/клавиатуре/БД/редакторе; после перезапуска выбор сохраняется.
3. Кастомная тема с `skin: "win95"` и базой `dark`/`light` даёт квадратные формы и выбранную палитру.
4. Встроенная `Windows 95`: кнопки (обычная/наведение/нажатие/фокус), поля ввода, select, модалки, карточки, титлбар, вкладки, таблица БД, скроллбары, шрифты, отсутствие анимаций.
5. Смена темы в главном окне на лету обновляет уже открытые окна VNC, клавиатуры, БД и редактора.
6. Неизвестный `skin` в JSON не ломает загрузку и даёт `modern`.

- [ ] **Step 3: Запись в backlog**

Если `git status --short docs/backlog.md` пуст, добавить краткую запись о скинах и теме `win95` в формате файла; иначе не трогать и отметить в отчёте.

- [ ] **Step 4: Финальный коммит**

```bash
git add docs/backlog.md
git commit -m "docs: запись о скинах и расширяемых темах"
```

Если backlog грязный, коммит не создавать.
