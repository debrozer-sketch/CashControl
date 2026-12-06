// Общее состояние приложения и чистые утилиты без DOM-зависимостей.

export interface CashRow {
  k: string;
  v: string;
  cls?: string;
  fix?: string;
  fix_label?: string;
  fix_confirm?: boolean;
  alias_key?: string;
}

export interface CashSection {
  title: string;
  rows: CashRow[];
}

export const runtime = {
  publicBuild: false,
};

export const state = {
  tabs: [] as string[],
  activeIp: null as string | null,
  depth: 8,
  logs: [] as { line: string; lvl: string }[],
  tabStatus: {} as Record<string, string>,
  tabSections: {} as Record<string, CashSection[]>,
  vncConnected: {} as Record<string, boolean>,
  vncViewOnly: {} as Record<string, boolean>,
};

export function normalizeIp(v: unknown): string {
  return String(v || "").trim().replace(/,/g, ".");
}

export function bindIpCommaFix(el: HTMLInputElement | null): void {
  if (!el) return;
  el.addEventListener("input", () => {
    if (!el.value.includes(",")) return;
    const s = el.selectionStart;
    const e = el.selectionEnd;
    el.value = el.value.replace(/,/g, ".");
    if (s !== null && e !== null) el.setSelectionRange(s, e);
  });
}

export function extractCashMeta(data: { sections?: CashSection[] } | null): { cashType: string; kbModel: string } {
  let cashType = "";
  let kbModel = "";
  if (!data || !Array.isArray(data.sections)) return { cashType, kbModel };
  for (const sec of data.sections) {
    for (const row of sec.rows || []) {
      const k = (row.k || "").toLowerCase();
      if (k === "тип кассы") cashType = (row.v || "").toLowerCase();
      if (k.includes("клавиатур")) kbModel = row.v || "";
    }
  }
  return { cashType, kbModel };
}
