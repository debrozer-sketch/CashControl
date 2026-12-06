// Standalone-окно БД (cc-dbui): вкладки серверов, SQL-консоль, таблицы, Safe Mode, sessionId.

import { canInvoke, invokeCmd, listenEvent } from "../ipc/client";
import { runtime } from "../core/state";
import { setStatus } from "../core/ui";

interface TableInfo {
  schema: string;
  name: string;
}

interface DbQueryResult {
  columns: string[];
  rows: (string | null)[][];
  elapsed_ms: number;
}

interface DbTab {
  id: string;
  db: string;
  schema: string;
  table: string;
  title: string;
  isSql: boolean;
  page: number;
  limitMode: string;
  sortCol: number;
  sortAsc: boolean;
  rowFilter: string;
  whereSql: string;
  colWidths: Record<number, number>;
  lastResult: DbQueryResult | null;
  selectedRowPks: Set<string>;
  stagedUpdates: Record<string, StagedUpdate>;
  stagedDeletes: Set<string>;
  tableMeta?: DbTableMeta | null;
  fkMap?: Record<string, DbFk>;
}

interface DbTableMeta {
  row_estimate: string;
  total_size: string;
  comment?: string;
}

interface DbFk {
  column_name: string;
  ref_schema: string;
  ref_table: string;
  ref_column: string;
}

interface StagedUpdate {
  pkCol: string;
  pkVal: string;
  colName: string;
  colIdx: number;
  oldVal: string | null;
  newVal: string | null;
  rowRef: (string | null)[];
}

interface ServerCtx {
  id: string;
  ip: string;
  port: number;
  login: string;
  password: string;
  databases: string[];
  currentDb: string;
  tables: TableInfo[];
  tablesByDb: Record<string, TableInfo[]>;
  tabs: DbTab[];
  activeTabId: string | null;
}

interface EditCtx {
  tab?: DbTab;
  db: string;
  schema: string;
  table: string;
  colName: string;
  pkCol: string;
  pkVal: string;
  rowRef: (string | null)[];
  colIdx: number;
}

export async function mountStandaloneDb(initialIp: string, theme: string): Promise<void> {
  let currentIp = initialIp;
  const activeTheme = theme || localStorage.getItem("cc_theme") || "light";
  document.documentElement.setAttribute("data-theme", activeTheme);
  if (canInvoke()) {
    try {
      const custom = await invokeCmd("list_custom_themes");
      const ct = (custom || []).find((t) => t.id === activeTheme);
      if (ct) {
        const base = ct.base || (ct.is_light ? "light" : "dark");
        document.documentElement.setAttribute("data-theme", base);
        const rootStyle = document.documentElement.style;
        for (const [k, v] of Object.entries(ct.tokens || {})) {
          if (k.startsWith("--") && typeof v === "string") rootStyle.setProperty(k, v);
        }
      }
    } catch {
      // кастомные темы недоступны
    }
  }
  listenEvent("cc-theme-changed", (payload) => {
    const next = (payload as { theme?: string } | undefined)?.theme;
    if (next) document.documentElement.setAttribute("data-theme", next);
  });

  document.body.innerHTML = `
    <div class="db-shell">
      <header class="db-topbar">
        <div class="db-title-group">
          <h2>PostgreSQL</h2>
          <span class="db-host-sub" id="dbHostSub">postgres · ${currentIp}</span>
          <button class="ui-btn${initialIp ? "" : " primary"}" id="dbToggleConnBtn" title="Показать/скрыть подключение">Подключение</button>
          <button class="ui-btn" id="dbRefreshBtn" title="Обновить список таблиц">↻ Обновить</button>
        </div>
        <div class="db-controls db-header-actions">
          <button class="ui-btn" id="dbOmniBtn" title="Быстрый поиск таблиц и запросов (Ctrl+K)">Поиск · Ctrl+K</button>
          <span class="db-header-sep"></span>
          <button class="ui-btn" id="dbToggleSqlBtn" title="SQL-консоль (Ctrl+L)">{&nbsp;}&nbsp;Сниппеты</button>
        </div>
      </header>
      <div class="db-conn-bar${initialIp ? " hidden" : ""}" id="connBar">
        <select id="dbSavedSelect" title="Недавние хосты"><option value="">Недавние хосты</option></select>
        <input id="dbIpInput" type="text" placeholder="IP / хост" value="${currentIp}" />
        <input id="dbPortInput" type="number" value="5432" title="Порт" min="1" max="65535" />
        <input id="dbLoginInput" type="text" value="postgres" title="Логин" />
        <input id="dbPassInput" type="password" placeholder="из настроек / вручную" />
        <button type="button" class="ui-btn primary" id="dbConnectBtn">Подключиться</button>
        <button type="button" class="ui-btn" id="dbCancelConnBtn" title="Скрыть панель подключения (Esc)">×</button>
      </div>
      <div class="db-srv-bar">
        <div class="db-srv-tabs" id="dbSrvTabs"></div>
        <button class="db-srv-add" id="dbAddServerBtn" title="Подключить сервер">+</button>
      </div>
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
  // __CC_DB_PART2__

  const dbSelect = document.getElementById("dbSelect") as HTMLSelectElement;
  const dbTablesList = document.getElementById("dbTablesList")!;
  const dbTablesCount = document.getElementById("dbTablesCount")!;
  const dbTableFilter = document.getElementById("dbTableFilter") as HTMLInputElement;
  const dbTableInfo = document.getElementById("dbTableInfo")!;
  const dbEmptyCenter = document.getElementById("dbEmptyCenter")!;
  const dbGridCard = document.getElementById("dbGridCard")!;
  const dbRowFilter = document.getElementById("dbRowFilter") as HTMLInputElement;
  const dbGridTitle = document.getElementById("dbGridTitle")!;
  const dbPageInfo = document.getElementById("dbPageInfo")!;
  const dbThead = document.getElementById("dbThead")!;
  const dbTbody = document.getElementById("dbTbody")!;
  const dbSqlPanel = document.getElementById("dbSqlPanel")!;
  const dbSqlInput = document.getElementById("dbSqlInput") as HTMLTextAreaElement;
  const dbToggleSqlBtn = document.getElementById("dbToggleSqlBtn") as HTMLButtonElement;
  const dbStatus = document.getElementById("dbStatus")!;
  const dbSavedSelect = document.getElementById("dbSavedSelect") as HTMLSelectElement & { _hosts?: { ip: string; port: number; login: string }[] };
  const dbIpInput = document.getElementById("dbIpInput") as HTMLInputElement;
  const dbPortInput = document.getElementById("dbPortInput") as HTMLInputElement;
  const dbLoginInput = document.getElementById("dbLoginInput") as HTMLInputElement;
  const dbPassInput = document.getElementById("dbPassInput") as HTMLInputElement;
  const dbConnectBtn = document.getElementById("dbConnectBtn") as HTMLButtonElement;
  const dbCancelConnBtn = document.getElementById("dbCancelConnBtn") as HTMLButtonElement;
  const connBar = document.getElementById("connBar")!;
  const dbToggleConnBtn = document.getElementById("dbToggleConnBtn") as HTMLButtonElement;
  const dbAddServerBtn = document.getElementById("dbAddServerBtn") as HTMLButtonElement;
  const srvTabsWrap = document.getElementById("dbSrvTabs")!;

  function setConnBarVisible(visible: boolean): void {
    connBar!.classList.toggle("hidden", !visible);
    dbToggleConnBtn!.classList.toggle("primary", visible);
  }

  const serverTabs: ServerCtx[] = [];
  let activeSrvId: string | null = null;

  function createServerCtx(ip: string, port = 5432, login = "postgres", password = ""): ServerCtx {
    return {
      id: `srv_${Date.now()}_${Math.random().toString(36).slice(2, 6)}`,
      ip,
      port,
      login,
      password,
      databases: [],
      currentDb: "",
      tables: [],
      tablesByDb: {},
      tabs: [],
      activeTabId: null,
    };
  }

  const dbTabsBar = document.getElementById("dbTabsBar")!;
  const dbWhereInput = document.getElementById("dbWhereInput") as HTMLInputElement;
  const dbCellMenu = document.getElementById("dbCellMenu")!;
  let ctxCell: { tab: DbTab; cols: string[]; row: (string | null)[]; colIdx: number; colName: string; val: string | null; pkCol: string; pkVal: string | null } | null = null;
  let allTables: TableInfo[] = [];
  const tablesByDb: Record<string, TableInfo[]> = {};
  let dbTabs: DbTab[] = [];
  let activeTabId: string | null = null;
  const dbLimitSelect = document.getElementById("dbLimitSelect") as HTMLSelectElement;
  const dbPrevPage = document.getElementById("dbPrevPage") as HTMLButtonElement;
  const dbNextPage = document.getElementById("dbNextPage") as HTMLButtonElement;
  const dbDeleteRowsBtn = document.getElementById("dbDeleteRowsBtn") as HTMLButtonElement;

  const dbCellModal = document.getElementById("dbCellModal")!;
  const dbCellTitle = document.getElementById("dbCellTitle")!;
  const dbCellText = document.getElementById("dbCellText") as HTMLTextAreaElement;
  const dbCellNull = document.getElementById("dbCellNull") as HTMLInputElement;
  const dbCellSave = document.getElementById("dbCellSave") as HTMLButtonElement;
  let editCtx: EditCtx | null = null;

  function activeTab(): DbTab | null {
    return dbTabs.find((t) => t.id === activeTabId) || null;
  }

  function activeServerCtx(): ServerCtx | null {
    return serverTabs.find((s) => s.id === activeSrvId) || null;
  }

  function saveCurrentServerCtx(): void {
    const srv = activeServerCtx();
    if (!srv) return;
    srv.databases = Array.from(dbSelect.options).map((o) => o.value);
    srv.currentDb = dbSelect.value;
    srv.tables = allTables.slice();
    srv.tablesByDb = Object.assign({}, tablesByDb);
    srv.tabs = dbTabs;
    srv.activeTabId = activeTabId;
  }

  function renderServerTabs(): void {
    srvTabsWrap!.innerHTML = "";
    if (!serverTabs.length) {
      const pill = document.createElement("div");
      pill.className = "db-srv-pill active";
      pill.innerHTML = `<span>Новое подключение</span>`;
      srvTabsWrap!.appendChild(pill);
      return;
    }
    for (const srv of serverTabs) {
      const pill = document.createElement("div");
      pill.className = "db-srv-pill" + (srv.id === activeSrvId ? " active" : "");
      pill.innerHTML = `<span>${escapeHtml(srv.ip || "Новое подключение")}</span><span class="db-srv-close">×</span>`;
      pill.onclick = () => switchServerTab(srv.id);
      (pill.querySelector(".db-srv-close") as HTMLElement).onclick = (e) => {
        e.stopPropagation();
        closeServerTab(srv.id);
      };
      srvTabsWrap!.appendChild(pill);
    }
  }

  function restoreServerCtx(srv: ServerCtx): void {
    currentIp = srv.ip;
    document.title = `PostgreSQL — ${srv.ip}`;
    document.getElementById("dbHostSub")!.textContent = `postgres · ${srv.ip}`;
    dbIpInput.value = srv.ip;
    dbPortInput.value = String(srv.port || 5432);
    dbLoginInput.value = srv.login || "postgres";
    dbSelect.innerHTML = (srv.databases || []).map((d) => `<option value="${escapeHtml(d)}">${escapeHtml(d)}</option>`).join("");
    if (srv.currentDb && Array.from(dbSelect.options).some((o) => o.value === srv.currentDb)) dbSelect.value = srv.currentDb;
    allTables = (srv.tables || []).slice();
    Object.keys(tablesByDb).forEach((k) => delete tablesByDb[k]);
    Object.assign(tablesByDb, srv.tablesByDb || {});
    dbTabs = srv.tabs || [];
    activeTabId = srv.activeTabId || null;
    renderServerTabs();
    renderTables();
    const tab = activeTab();
    if (tab) {
      switchDbTab(tab.id);
    } else {
      dbGridCard.classList.add("hidden");
      dbEmptyCenter.classList.remove("hidden");
    }
  }

  async function switchServerTab(id: string): Promise<void> {
    if (id === activeSrvId) return;
    saveCurrentServerCtx();
    const next = serverTabs.find((s) => s.id === id);
    if (!next) return;
    try {
      if (canInvoke()) {
        await invokeCmd("db_set_connection", {
          sessionId: next.id,
          ip: next.ip,
          port: next.port || 5432,
          login: next.login || "postgres",
          password: next.password || "",
          persist: false,
        });
      }
    } catch (e) {
      dbStatus.textContent = `Ошибка переключения: ${e}`;
      return;
    }
    activeSrvId = id;
    restoreServerCtx(next);
  }

  function closeServerTab(id: string): void {
    const idx = serverTabs.findIndex((s) => s.id === id);
    if (idx < 0) return;
    if (canInvoke()) invokeCmd("db_close_session", { sessionId: id }).catch(() => {});
    if (id === activeSrvId) saveCurrentServerCtx();
    serverTabs.splice(idx, 1);
    if (activeSrvId !== id) { renderServerTabs(); return; }
    const next = serverTabs[idx] || serverTabs[idx - 1] || null;
    activeSrvId = next ? next.id : null;
    if (next) { restoreServerCtx(next); return; }
    currentIp = "";
    document.title = "CashControl DB — Новое подключение";
    document.getElementById("dbHostSub")!.textContent = "postgres · не подключено";
    dbSelect.innerHTML = "";
    allTables = [];
    Object.keys(tablesByDb).forEach((k) => delete tablesByDb[k]);
    dbTabs = [];
    activeTabId = null;
    dbIpInput.value = "";
    setConnBarVisible(true);
    renderServerTabs();
    renderTables();
    dbGridCard.classList.add("hidden");
    dbEmptyCenter.classList.remove("hidden");
  }

  function renderDbTabs(): void {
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
      (el.querySelector(".db-tab-close") as HTMLElement).onclick = (e) => {
        e.stopPropagation();
        closeDbTab(tab.id);
      };
      dbTabsBar.appendChild(el);
    }
  }

  function switchDbTab(id: string): void {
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

  function closeDbTab(id: string): void {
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

  function openTableTab(schema: string, table: string): void {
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

  function formatXmlString(xml: string): string {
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
  // __CC_DB_PART3__

  document.getElementById("dbCellFmtBtn")!.onclick = () => {
    if (dbCellNull.checked) return;
    const raw = dbCellText.value.trim();
    if (!raw) return;
    if (raw.startsWith("{") || raw.startsWith("[")) {
      try {
        dbCellText.value = JSON.stringify(JSON.parse(raw), null, 2);
        dbStatus.textContent = "JSON отформатирован";
      } catch (e) {
        dbStatus.textContent = `Некорректный JSON: ${(e as Error).message}`;
      }
    } else if (raw.startsWith("<")) {
      dbCellText.value = formatXmlString(raw);
      dbStatus.textContent = "XML отформатирован";
    } else {
      dbStatus.textContent = "Текст не похож на JSON или XML";
    }
  };

  const dbCellTreeWrap = document.getElementById("dbCellTreeWrap")!;
  const dbCellTree = document.getElementById("dbCellTree")!;
  const dbCellTreeSearch = document.getElementById("dbCellTreeSearch") as HTMLInputElement;
  const dbCellTreeBtn = document.getElementById("dbCellTreeBtn") as HTMLButtonElement;
  let cellTreeMode = false;

  function renderJsonTreeNode(key: string, val: unknown, filter: string): HTMLElement | null {
    const isObj = val !== null && typeof val === "object";
    if (!isObj) {
      const text = `${key}: ${JSON.stringify(val)}`;
      if (filter && !text.toLowerCase().includes(filter)) return null;
      const div = document.createElement("div");
      div.className = "db-tree-leaf";
      div.innerHTML = `<span class="db-tree-key">${escapeHtml(key)}:</span> <span class="db-tree-val">${escapeHtml(String(val))}</span>`;
      return div;
    }
    const entries: [string, unknown][] = Array.isArray(val) ? (val as unknown[]).map((v, i) => [`[${i}]`, v]) : Object.entries(val as Record<string, unknown>);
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

  function renderXmlTreeNode(node: Node, filter: string): HTMLElement | null {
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
    const el = node as Element;
    const attrs = Array.from(el.attributes || []).map((a) => `${a.name}="${a.value}"`).join(" ");
    const label = attrs ? `<${el.tagName} ${attrs}>` : `<${el.tagName}>`;
    const children = Array.from(el.childNodes || []).map((c) => renderXmlTreeNode(c, filter)).filter(Boolean) as HTMLElement[];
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

  function renderCellTree(): void {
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
        dbCellTree.textContent = `Ошибка JSON: ${(e as Error).message}`;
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

  function setCellTreeMode(on: boolean): void {
    cellTreeMode = on;
    dbCellTreeBtn.textContent = on ? "Редактор текста" : "Дерево JSON/XML";
    dbCellText.classList.toggle("hidden", on);
    dbCellTreeWrap.classList.toggle("hidden", !on);
    if (on) renderCellTree();
  }

  dbCellTreeBtn.onclick = () => setCellTreeMode(!cellTreeMode);
  dbCellTreeSearch.oninput = () => renderCellTree();

  const dbAddRowBtn = document.getElementById("dbAddRowBtn") as HTMLButtonElement;
  const dbCloneRowBtn = document.getElementById("dbCloneRowBtn") as HTMLButtonElement;
  const dbRowModal = document.getElementById("dbRowModal")!;
  const dbRowModalTitle = document.getElementById("dbRowModalTitle")!;
  const dbRowFields = document.getElementById("dbRowFields")!;
  const dbRowModalErr = document.getElementById("dbRowModalErr")!;

  function openRowInsertModal(sourceRow: (string | null)[] | null = null): void {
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
      const inp = rowEl.querySelector(".db-ins-val") as HTMLInputElement;
      const modeSel = rowEl.querySelector(".db-ins-mode") as HTMLSelectElement;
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

  document.getElementById("dbRowCancelBtn")!.onclick = () => dbRowModal.classList.add("hidden");

  document.getElementById("dbRowSaveBtn")!.onclick = async () => {
    const tab = activeTab();
    if (!tab || tab.isSql || !canInvoke()) return;
    const cols: string[] = [];
    const vals: (string | null)[] = [];
    dbRowFields.querySelectorAll(".prog-row").forEach((rowEl) => {
      const inp = rowEl.querySelector(".db-ins-val") as HTMLInputElement;
      const mode = (rowEl.querySelector(".db-ins-mode") as HTMLSelectElement).value;
      if (mode === "def") return;
      cols.push(inp.dataset.col || "");
      vals.push(mode === "null" ? null : inp.value);
    });
    dbRowModalErr.textContent = "";
    try {
      await invokeCmd("db_insert_row", {
        sessionId: activeSrvId || "",
        ip: currentIp,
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
    if (!tab || tab.selectedRowPks.size === 0 || !canInvoke() || !tab.lastResult) return;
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
      const deleted = await invokeCmd("db_delete_rows", {
        sessionId: activeSrvId || "",
        ip: currentIp,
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

  document.getElementById("dbCellCancel")!.onclick = () => {
    dbCellModal.classList.add("hidden");
    editCtx = null;
  };
  dbCellNull.onchange = () => {
    dbCellText.disabled = dbCellNull.checked;
  };
  dbCellSave.onclick = async () => {
    if (!editCtx || !canInvoke()) return;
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
      await invokeCmd("db_update_cell", {
        sessionId: activeSrvId || "",
        ip: currentIp,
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
  function loadPinnedTables(): Set<string> {
    try {
      const arr = JSON.parse(localStorage.getItem(PINNED_KEY) || "[]");
      return new Set(Array.isArray(arr) ? arr : []);
    } catch {
      return new Set();
    }
  }
  function savePinnedTables(set: Set<string>): void {
    localStorage.setItem(PINNED_KEY, JSON.stringify(Array.from(set)));
  }
  let pinnedTables = loadPinnedTables();

  function renderTables(): void {
    const q = dbTableFilter.value.trim().toLowerCase();
    const cur = activeTab();
    const db = dbSelect.value;
    dbTablesList.innerHTML = "";

    const matched = allTables.filter((tbl) => {
      const full = `${tbl.schema}.${tbl.name}`;
      return !q || full.toLowerCase().includes(q);
    });

    const pinned: TableInfo[] = [];
    const regular: TableInfo[] = [];
    for (const tbl of matched) {
      const key = `${db}:${tbl.schema}.${tbl.name}`;
      if (pinnedTables.has(key)) pinned.push(tbl);
      else regular.push(tbl);
    }

    const appendItem = (tbl: TableInfo, isPinned: boolean) => {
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
      (btn.querySelector(".db-pin-btn") as HTMLElement).onclick = (e) => {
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
  // __CC_DB_PART4__

  function renderGrid(): void {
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
    const sortCol = tab.sortCol;
    const sortAsc = tab.sortAsc;
    const selectedRowPks = tab.selectedRowPks;
    const activeTable = tab.isSql ? null : `${tab.schema}.${tab.table}`;
    dbEmptyCenter.classList.add("hidden");
    dbGridCard.classList.remove("hidden");
    updateStagedButtons();

    const dbTableEl = document.getElementById("dbTable") as HTMLTableElement;
    const dbColgroup = document.getElementById("dbColgroup")!;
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
        if ((e.target as HTMLElement).classList.contains("col-resizer")) return;
        if (tab.sortCol === ci) {
          if (tab.sortAsc) tab.sortAsc = false;
          else tab.sortCol = -1;
        } else {
          tab.sortCol = ci;
          tab.sortAsc = true;
        }
        renderGrid();
      };
      const resizer = th.querySelector(".col-resizer") as HTMLElement;
      resizer.addEventListener("mousedown", (e) => {
        e.stopPropagation();
        e.preventDefault();
        const allThs = Array.from(trHead.children) as HTMLElement[];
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
        const onMove = (ev: MouseEvent) => {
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
            const [schema, table] = (activeTable as string).split(".");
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

  function escapeHtml(s: unknown): string {
    return String(s)
      .replace(/&/g, "&amp;")
      .replace(/</g, "&lt;")
      .replace(/>/g, "&gt;")
      .replace(/"/g, "&quot;");
  }
  // __CC_DB_PART5__

  async function execSql(sql: string, tab: DbTab): Promise<void> {
    if (!tab || !tab.db || !canInvoke()) return;
    dbStatus.textContent = "Выполнение запроса...";
    try {
      const res = await invokeCmd("db_query", { sessionId: activeSrvId || "", ip: currentIp, database: tab.db, sql });
      tab.lastResult = res;
      if (activeTabId === tab.id) {
        renderGrid();
      }
      dbStatus.textContent = `Готово (${tab.title}): ${res.rows.length} строк за ${res.elapsed_ms} мс`;
    } catch (e) {
      dbStatus.textContent = `Ошибка: ${e}`;
    }
  }

  function loadTablePage(tab: DbTab): void {
    if (!tab || tab.isSql) return;
    const { schema, name } = { schema: tab.schema, name: tab.table };
    const whereClause = tab.whereSql && tab.whereSql.trim() ? ` WHERE ${tab.whereSql.trim()}` : "";
    const paged = tab.limitMode === "100" || tab.limitMode === "200" || tab.limitMode === "500";
    dbPrevPage.disabled = !paged || tab.page === 0;
    dbNextPage.disabled = !paged;
    let sql: string;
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

  async function loadTables(): Promise<void> {
    const db = dbSelect.value;
    if (!db || !canInvoke()) return;
    dbStatus.textContent = `Загрузка таблиц ${db}...`;
    try {
      allTables = await invokeCmd("db_list_tables", { sessionId: activeSrvId || "", ip: currentIp, database: db });
      tablesByDb[db] = allTables;
      renderTables();
      dbStatus.textContent = `База ${db}: таблиц ${allTables.length}`;
    } catch (e) {
      dbStatus.textContent = `Ошибка таблиц: ${e}`;
    }
  }

  async function initDb(): Promise<void> {
    if (!canInvoke()) return;
    try {
      const dbs = await invokeCmd("db_list_databases", { sessionId: activeSrvId || "", ip: currentIp });
      dbSelect.innerHTML = dbs.map((d) => `<option value="${d}">${d}</option>`).join("");
      if (dbs.includes("catalog")) dbSelect.value = "catalog";
      await loadTables();
      saveCurrentServerCtx();
    } catch (e) {
      dbStatus.textContent = `Ошибка подключения: ${e}`;
    }
  }

  async function loadSavedHosts(): Promise<void> {
    if (!canInvoke()) return;
    try {
      const hosts = await invokeCmd("db_list_saved_hosts");
      dbSavedSelect.innerHTML = `<option value="">Недавние хосты</option>` + (hosts || []).map((h, i) => {
        const label = `${h.ip}:${h.db_port || h.port || 5432} (${h.db_login || h.login || "postgres"})`;
        return `<option value="${i}">${label}</option>`;
      }).join("");
      dbSavedSelect._hosts = (hosts || []).map((h) => ({
        ip: h.ip,
        port: h.db_port || h.port || 5432,
        login: h.db_login || h.login || "postgres",
      }));
    } catch {
      // список хостов недоступен
    }
  }

  async function connectToHost(nextIp: string | null): Promise<void> {
    const ipValue = (nextIp || dbIpInput.value || "").trim();
    if (!ipValue) { dbStatus.textContent = "Укажите IP / хост"; return; }
    const port = Number(dbPortInput.value) || 5432;
    const login = dbLoginInput.value.trim() || "postgres";
    const existing = serverTabs.find((s) => s.ip === ipValue);
    const srv = existing || createServerCtx(ipValue, port, login, dbPassInput.value);
    if (existing) {
      existing.port = port;
      existing.login = login;
      existing.password = dbPassInput.value;
    } else {
      serverTabs.push(srv);
    }
    try {
      if (canInvoke()) {
        await invokeCmd("db_set_connection", {
          sessionId: srv.id,
          ip: ipValue,
          port,
          login,
          password: dbPassInput.value,
        });
      }
      if (existing) {
        await switchServerTab(existing.id);
        setConnBarVisible(false);
        return;
      }
      saveCurrentServerCtx();
      activeSrvId = srv.id;
      currentIp = ipValue;
      document.title = `PostgreSQL — ${currentIp}`;
      document.getElementById("dbHostSub")!.textContent = `postgres · ${currentIp}`;
      dbIpInput.value = ipValue;
      dbSelect.innerHTML = "";
      allTables = [];
      Object.keys(tablesByDb).forEach((k) => delete tablesByDb[k]);
      dbTabs = [];
      activeTabId = null;
      renderServerTabs();
      setConnBarVisible(false);
      await initDb();
      await loadSavedHosts();
      setStatus(`Подключено к ${currentIp}`);
    } catch (e) {
      dbStatus.textContent = `Ошибка подключения: ${e}`;
    }
  }

  dbConnectBtn.onclick = () => connectToHost(dbIpInput.value);
  dbCancelConnBtn.onclick = () => setConnBarVisible(false);
  dbToggleConnBtn.onclick = () => setConnBarVisible(connBar.classList.contains("hidden"));
  dbAddServerBtn.onclick = () => {
    const willOpen = connBar.classList.contains("hidden");
    setConnBarVisible(willOpen);
    if (willOpen) {
      dbIpInput.value = "";
      dbIpInput.focus();
    }
  };
  dbIpInput.onkeydown = (e) => { if (e.key === "Enter") connectToHost(dbIpInput.value); };
  dbSavedSelect.onchange = () => {
    const h = (dbSavedSelect._hosts || [])[Number(dbSavedSelect.value)];
    if (!h) return;
    dbIpInput.value = h.ip || "";
    dbPortInput.value = String(h.port || 5432);
    dbLoginInput.value = h.login || "postgres";
    connectToHost(h.ip);
  };

  dbSelect.onchange = () => loadTables();
  dbLimitSelect.onchange = () => {
    const tab = activeTab();
    if (!tab) return;
    tab.limitMode = dbLimitSelect.value;
    tab.page = 0;
    loadTablePage(tab);
  };
  dbTableFilter.oninput = () => renderTables();
  dbRowFilter.oninput = () => {
    const tab = activeTab();
    if (!tab) return;
    tab.rowFilter = dbRowFilter.value;
    renderGrid();
  };
  document.getElementById("dbRefreshBtn")!.onclick = () => loadTables();
  dbToggleSqlBtn.onclick = () => {
    dbSqlPanel.classList.toggle("hidden");
    dbToggleSqlBtn.classList.toggle("active");
  };
  (document.getElementById("dbRunSqlBtn") as HTMLButtonElement).onclick = () =>
    runSqlFromConsole();
  dbSqlInput.addEventListener("keydown", (e) => {
    if (e.ctrlKey && e.key === "Enter") {
      e.preventDefault();
      runSqlFromConsole();
    }
  });
  dbPrevPage.onclick = () => {
    const tab = activeTab();
    if (!tab || tab.isSql || tab.page === 0) return;
    tab.page -= 1;
    loadTablePage(tab);
  };
  dbNextPage.onclick = () => {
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
  document.getElementById("dbWhereApplyBtn")!.onclick = applyWhere;
  document.getElementById("dbWhereClearBtn")!.onclick = () => {
    dbWhereInput.value = "";
    applyWhere();
  };
  dbWhereInput.addEventListener("keydown", (e) => {
    if (e.key === "Enter") applyWhere();
  });

  document.getElementById("dbCtxFilterVal")!.onclick = () => {
    if (!ctxCell || ctxCell.tab.isSql) return;
    const expr = ctxCell.val === null
      ? `"${ctxCell.colName}" IS NULL`
      : `"${ctxCell.colName}" = '${String(ctxCell.val).replace(/'/g, "''")}'`;
    dbWhereInput.value = expr;
    ctxCell.tab.whereSql = expr;
    ctxCell.tab.page = 0;
    loadTablePage(ctxCell.tab);
  };
  document.getElementById("dbCtxCopyVal")!.onclick = () => {
    if (!ctxCell) return;
    navigator.clipboard?.writeText(ctxCell.val === null ? "NULL" : String(ctxCell.val));
    dbStatus.textContent = "Значение скопировано";
  };
  document.getElementById("dbCtxCopyJson")!.onclick = () => {
    if (!ctxCell) return;
    const obj: Record<string, unknown> = {};
    ctxCell.cols.forEach((c, i) => { obj[c] = ctxCell!.row[i]; });
    navigator.clipboard?.writeText(JSON.stringify(obj, null, 2));
    dbStatus.textContent = "Строка скопирована как JSON";
  };
  document.getElementById("dbCtxCopyInsert")!.onclick = () => {
    if (!ctxCell) return;
    const tName = ctxCell.tab.schema ? `"${ctxCell.tab.schema}"."${ctxCell.tab.table}"` : "table_name";
    const colList = ctxCell.cols.map((c) => `"${c}"`).join(", ");
    const valList = ctxCell.row.map((v) => v === null ? "NULL" : `'${String(v).replace(/'/g, "''")}'`).join(", ");
    navigator.clipboard?.writeText(`INSERT INTO ${tName} (${colList}) VALUES (${valList});`);
    dbStatus.textContent = "SQL INSERT скопирован";
  };
  document.getElementById("dbCtxSetNull")!.onclick = async () => {
    if (!ctxCell || ctxCell.tab.isSql || ctxCell.pkVal === null || !canInvoke()) return;
    if (safeMode) {
      stageCellUpdate(ctxCell.tab, {
        pkCol: ctxCell.pkCol, pkVal: ctxCell.pkVal, colName: ctxCell.colName,
        colIdx: ctxCell.colIdx, rowRef: ctxCell.row,
        db: ctxCell.tab.db, schema: ctxCell.tab.schema, table: ctxCell.tab.table,
      }, null);
      dbStatus.textContent = `В очереди (Safe Mode): NULL для "${ctxCell.colName}"`;
      return;
    }
    try {
      await invokeCmd("db_update_cell", {
        sessionId: activeSrvId || "",
        ip: currentIp,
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
  document.getElementById("dbCtxDeleteRow")!.onclick = async () => {
    if (!ctxCell || ctxCell.tab.isSql || ctxCell.pkVal === null || !canInvoke()) return;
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
      await invokeCmd("db_delete_rows", {
        sessionId: activeSrvId || "",
        ip: currentIp,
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
  // __CC_DB_PART6__

  const dbSqlHistory = document.getElementById("dbSqlHistory") as HTMLSelectElement;
  const SQL_HIST_KEY = "cc_db_sql_history";

  function loadSqlHistory(): string[] {
    try {
      const arr = JSON.parse(localStorage.getItem(SQL_HIST_KEY) || "[]");
      return Array.isArray(arr) ? arr : [];
    } catch {
      return [];
    }
  }

  function renderSqlHistory(): void {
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

  function pushSqlHistory(sql: string): void {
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

  document.getElementById("dbExportCsvBtn")!.onclick = () => {
    const tab = activeTab();
    if (!tab || !tab.lastResult) return;
    const { columns, rows } = tab.lastResult;
    const esc = (v: string | null): string => {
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

  async function loadTableMeta(tab: DbTab): Promise<void> {
    if (!tab || tab.isSql || tab.tableMeta || !canInvoke()) return;
    try {
      tab.tableMeta = await invokeCmd("db_table_meta", {
        sessionId: activeSrvId || "",
        ip: currentIp,
        database: tab.db,
        schema: tab.schema,
        table: tab.table,
      });
      if (activeTabId === tab.id) renderGrid();
    } catch {
      // метаданные недоступны
    }
  }

  function runSqlFromConsole(): void {
    runSqlWithParams(dbSqlInput.value);
  }

  const SNIPPETS_KEY = "cc_db_sql_snippets";
  const DEFAULT_SNIPPETS: { name: string; sql: string }[] = runtime.publicBuild ? [] : [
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

  const dbSqlSnippets = document.getElementById("dbSqlSnippets") as HTMLSelectElement;
  const dbParamsModal = document.getElementById("dbParamsModal")!;
  const dbParamsTitle = document.getElementById("dbParamsTitle")!;
  const dbParamsFields = document.getElementById("dbParamsFields")!;
  let lastPickedSnippetIdx = -1;
  let pendingParamRun: (() => void) | null = null;

  function loadSnippets(): { name: string; sql: string }[] {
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

  function saveSnippets(list: { name: string; sql: string }[]): void {
    localStorage.setItem(SNIPPETS_KEY, JSON.stringify(list));
  }

  function renderSnippets(): void {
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

  function extractSqlParams(sql: string): string[] {
    const vars: string[] = [];
    const seen = new Set<string>();
    const re = /\{\{\s*([a-zA-Z0-9_а-яА-ЯёЁ-]+)\s*\}\}/g;
    let m: RegExpExecArray | null;
    while ((m = re.exec(sql)) !== null) {
      if (!seen.has(m[1])) {
        seen.add(m[1]);
        vars.push(m[1]);
      }
    }
    return vars;
  }

  function runSqlWithParams(sql: string, titleText = "SQL запрос"): void {
    const vars = extractSqlParams(sql);
    const executeFinal = (finalSql: string) => {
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
        const name = (inp as HTMLInputElement).dataset.vname;
        const safeVal = String((inp as HTMLInputElement).value || "").replace(/'/g, "''");
        filled = filled.replace(new RegExp(`\\{\\{\\s*${name}\\s*\\}\\}`, "g"), safeVal);
      });
      dbParamsModal.classList.add("hidden");
      pendingParamRun = null;
      executeFinal(filled);
    };

    dbParamsModal.classList.remove("hidden");
    const firstInp = dbParamsFields.querySelector("input") as HTMLInputElement | null;
    firstInp?.focus();
    dbParamsFields.querySelectorAll("input").forEach((inp) => {
      (inp as HTMLInputElement).onkeydown = (e) => {
        if (e.key === "Enter" && pendingParamRun) {
          e.preventDefault();
          pendingParamRun();
        }
      };
    });
  }

  document.getElementById("dbParamsRunBtn")!.onclick = () => pendingParamRun?.();
  document.getElementById("dbParamsCancelBtn")!.onclick = () => {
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

  document.getElementById("dbSaveSnippetBtn")!.onclick = () => {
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

  document.getElementById("dbDelSnippetBtn")!.onclick = () => {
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

  const dbOmniModal = document.getElementById("dbOmniModal")!;
  const dbOmniInput = document.getElementById("dbOmniInput") as HTMLInputElement;
  const dbOmniList = document.getElementById("dbOmniList")!;
  let omniItems: { title: string; tag: string; run: () => void }[] = [];
  let omniIdx = 0;

  function buildOmniItems(q: string): { title: string; tag: string; run: () => void }[] {
    const query = q.trim().toLowerCase();
    const out: { title: string; tag: string; run: () => void }[] = [];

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

  function renderOmniList(): void {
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

  function openOmnibar(): void {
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
    if (e.key === "Escape" && !connBar.classList.contains("hidden") && serverTabs.length > 0) {
      setConnBarVisible(false);
    }
  });

  async function loadTableForeignKeys(tab: DbTab): Promise<void> {
    if (!tab || tab.isSql || tab.fkMap || !canInvoke()) return;
    try {
      const list = await invokeCmd("db_foreign_keys", {
        sessionId: activeSrvId || "",
        ip: currentIp,
        database: tab.db,
        schema: tab.schema,
        table: tab.table,
      });
      const map: Record<string, DbFk> = {};
      for (const fk of list || []) {
        map[fk.column_name] = fk;
      }
      tab.fkMap = map;
      if (activeTabId === tab.id && Object.keys(map).length > 0) {
        renderGrid();
      }
    } catch {
      // внешние ключи недоступны
    }
  }

  function jumpToForeignKey(tab: DbTab, fk: DbFk, val: string | null): void {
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

  const dbSafeModeChk = document.getElementById("dbSafeModeChk") as HTMLInputElement;
  const dbCommitBtn = document.getElementById("dbCommitBtn") as HTMLButtonElement;
  const dbDiscardBtn = document.getElementById("dbDiscardBtn") as HTMLButtonElement;

  let safeMode = localStorage.getItem("cc_db_safe_mode") !== "0";
  dbSafeModeChk.checked = safeMode;
  dbSafeModeChk.onchange = () => {
    safeMode = dbSafeModeChk.checked;
    localStorage.setItem("cc_db_safe_mode", safeMode ? "1" : "0");
    dbStatus.textContent = safeMode
      ? "Safe Mode включён: правки накапливаются до нажатия «Применить»"
      : "Safe Mode выключен: правки применяются сразу";
  };

  function updateStagedButtons(): void {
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

  function stageCellUpdate(tab: DbTab, ctx: EditCtx, newVal: string | null): void {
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
    if (!tab || tab.isSql || !canInvoke()) return;
    const updates = Object.values(tab.stagedUpdates || {});
    const deletes = Array.from(tab.stagedDeletes || []);
    if (updates.length === 0 && deletes.length === 0) return;

    const preview: string[] = [];
    for (const u of updates) {
      const valSql = u.newVal === null ? "NULL" : `'${String(u.newVal).replace(/'/g, "''")}'`;
      preview.push(`UPDATE "${tab.schema}"."${tab.table}" SET "${u.colName}" = ${valSql} WHERE "${u.pkCol}" = '${u.pkVal}';`);
    }
    if (deletes.length > 0) {
      const pkCol = tab.lastResult!.columns.includes("id") ? "id" : tab.lastResult!.columns[0];
      preview.push(`DELETE FROM "${tab.schema}"."${tab.table}" WHERE "${pkCol}" IN (${deletes.map((d) => `'${d}'`).join(", ")});`);
    }

    if (!confirm(`Применить изменения в БД ${tab.db}?\n\n${preview.slice(0, 12).join("\n")}${preview.length > 12 ? `\n... и ещё ${preview.length - 12}` : ""}`)) {
      return;
    }

    try {
      for (const u of updates) {
        await invokeCmd("db_update_cell", {
          sessionId: activeSrvId || "",
          ip: currentIp,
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
        const pkCol = tab.lastResult!.columns.includes("id") ? "id" : tab.lastResult!.columns[0];
        await invokeCmd("db_delete_rows", {
          sessionId: activeSrvId || "",
          ip: currentIp,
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

  renderServerTabs();
  loadSavedHosts();
  if (initialIp && initialIp.trim()) {
    const srv = createServerCtx(initialIp.trim(), Number(dbPortInput.value) || 5432, dbLoginInput.value.trim() || "postgres", "");
    serverTabs.push(srv);
    activeSrvId = srv.id;
    renderServerTabs();
    if (canInvoke()) {
      invokeCmd("db_set_connection", {
        sessionId: srv.id,
        ip: srv.ip,
        port: srv.port,
        login: srv.login,
        password: "",
        persist: false,
      }).catch(() => {});
    }
    initDb();
  } else {
    dbStatus.textContent = "Укажите сервер и нажмите «Подключиться»";
    dbIpInput.focus();
  }
}
