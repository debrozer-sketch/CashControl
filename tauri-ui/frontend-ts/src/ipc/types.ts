// Типизированный IPC-слой CashControl.
// Имена команд и форматы аргументов сверены с tauri-ui/src-tauri/src/lib.rs и dbui_main.rs.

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

export interface CashInfoResp {
  online: boolean;
  status_text?: string;
  sections: CashSection[];
}

export interface ProgramsCfg {
  ssh_client_path?: string;
  vnc_client_path?: string;
  winscp_path?: string;
  db_client_path?: string;
  db_args_template?: string;
  file_manager_start_dir?: string;
  vnc_start_mode?: string;
  vnc_default_depth?: number;
  vnc_ssh_tunnel?: boolean;
}

export interface FullSettings {
  ssh_login?: string;
  ssh_port?: number;
  ssh_passwords?: string[];
  db_login?: string;
  db_port?: number;
  db_passwords?: string[];
  timeout?: number;
  connect_timeout?: number;
  programs?: ProgramsCfg;
  data_dir?: string;
  settings_warning?: string;
  wizard_completed?: boolean;
}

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

export interface AppInfo {
  version?: string;
}

export interface DbTableInfo {
  schema: string;
  name: string;
}

export interface DbTableMeta {
  row_estimate: string;
  total_size: string;
  comment?: string;
}

export interface DbQueryResult {
  columns: string[];
  rows: string[][];
  elapsed_ms: number;
}

export interface DbForeignKey {
  column_name: string;
  ref_schema: string;
  ref_table: string;
  ref_column: string;
}

export interface SavedHost {
  ip: string;
  port?: number;
  db_port?: number;
  login?: string;
  db_login?: string;
}

export interface UpdateModuleOutcome {
  target: string;
  status: string;
}

export interface UpdateOutcome {
  version: string;
  applied: UpdateModuleOutcome[];
  changelog?: string;
  show_notice?: boolean;
}

export interface CatalogItem {
  kind: string;
  name: string;
  description?: string;
  version: string;
  author?: string;
  tags?: string[];
  url: string;
  install_path?: string;
}

export interface CatalogEntry {
  item: CatalogItem;
  installed: boolean;
  update_available?: boolean;
}

export interface UserCommand {
  id: string;
  name?: string;
  description: string;
  requires_confirmation?: boolean;
  prompt_label?: string;
  cash_types?: string[];
  steps?: string[];
  builtin?: boolean;
}

export interface KbButton {
  name?: string;
  text?: string;
  action?: string;
}

export interface KbModelInfo {
  stem: string;
  display_name: string;
  rows: number;
  cols: number;
}

export interface KbLayoutsDto {
  stem: string;
  display_name: string;
  rows: number;
  cols: number;
  buttons: KbButton[];
  models?: KbModelInfo[];
}

export interface TermPollResult {
  chunks: string[];
  closed: boolean;
  reason?: string | null;
}

export interface VncPollState {
  closed?: boolean;
  error?: string | null;
}

export interface AutoFindSoftResult {
  found_count: number;
  soft_dir: string;
  ssh_client_path?: string | null;
  vnc_client_path?: string | null;
  winscp_path?: string | null;
  db_client_path?: string | null;
}

export interface ProbeUpdateRootResult {
  ok: boolean;
  resolved?: string;
  message?: string;
}

export interface EditorReadDto {
  text: string;
  encoding: string;
  bom: boolean;
  line_ending: string;
  size: number;
  path: string;
}
