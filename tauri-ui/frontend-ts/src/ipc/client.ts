// Типизированная обёртка над window.__TAURI__.core.invoke.
// invokeCmd проверяет имена команд и типы аргументов на этапе компиляции.

import type {
  AppInfo,
  AutoFindSoftResult,
  CatalogEntry,
  CatalogItem,
  CashInfoResp,
  DbForeignKey,
  DbQueryResult,
  DbTableInfo,
  DbTableMeta,
  FullSettings,
  KbLayoutsDto,
  ProbeUpdateRootResult,
  SavedHost,
  TermPollResult,
  UpdateOutcome,
  UserCommand,
  VncPollState,
} from "./types";

type TauriInvoke = (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
type TauriListen = (event: string, handler: (ev: { payload?: unknown }) => void) => Promise<() => void>;
type TauriEmit = (event: string, payload?: unknown) => Promise<void>;

interface TauriGlobal {
  core?: { invoke?: TauriInvoke };
  event?: { listen?: TauriListen; emit?: TauriEmit };
  app?: { getVersion?: () => Promise<string> };
}

export const tauri = (window as unknown as { __TAURI__?: TauriGlobal }).__TAURI__;
export const invoke: TauriInvoke | undefined = tauri?.core?.invoke;

// eslint-disable-next-line @typescript-eslint/no-unused-vars
interface Cmd<A, R> {
  _args?: A;
  _ret?: R;
}

type ArgsOf<C> = C extends Cmd<infer A, unknown> ? (A extends void ? undefined : A) : undefined;
type RetOf<C> = C extends Cmd<unknown, infer R> ? R : void;

// Реестр команд: ключ = имя команды в Rust (invoke_handler в lib.rs / dbui_main.rs).
interface Commands {
  is_public_build: Cmd<void, boolean>;
  app_log_write: Cmd<{ kind: string; level: string; msg: string }, void>;
  get_app_info: Cmd<void, AppInfo>;
  save_sessions: Cmd<{ ips: string[] }, void>;
  load_sessions: Cmd<void, string[]>;
  get_full_settings: Cmd<void, FullSettings & { settings_warning?: string; wizard_completed?: boolean }>;
  save_full_settings: Cmd<{ settings: FullSettings }, void>;
  mark_wizard_completed: Cmd<void, void>;
  collect_cash_info: Cmd<{ ip: string }, CashInfoResp>;
  collect_cash_logs: Cmd<{ ip: string }, string>;
  exec_cash_action: Cmd<{ ip: string; action: string }, string>;
  alias_set: Cmd<{ key: string; name: string }, void>;
  alias_delete: Cmd<{ key: string }, void>;
  launch_terminal: Cmd<{ ip: string; theme: string }, string>;
  launch_file_manager: Cmd<{ ip: string; theme: string }, string>;
  launch_vnc: Cmd<{ ip: string; theme: string }, string>;
  open_db_window: Cmd<{ ip: string; theme: string }, void>;
  open_keyboard_window: Cmd<{ ip: string; theme: string; modelHint: string | null }, void>;
  vnc_connect: Cmd<{ ip: string; depth: number }, void>;
  vnc_disconnect: Cmd<{ ip: string }, void>;
  vnc_set_depth: Cmd<{ ip: string; depth: number }, void>;
  vnc_poll_state: Cmd<{ ip: string }, VncPollState>;
  vnc_poll_frame: Cmd<{ ip: string }, ArrayBuffer>;
  vnc_request_full_frame: Cmd<{ ip: string }, void>;
  vnc_pointer: Cmd<{ ip: string; x: number; y: number; mask: number }, void>;
  vnc_key: Cmd<{ ip: string; keysym: number; down: boolean }, void>;
  term_open: Cmd<{ ip: string; cols: number; rows: number }, void>;
  term_poll: Cmd<{ ip: string }, TermPollResult>;
  term_write: Cmd<{ ip: string; data: string }, void>;
  term_resize: Cmd<{ ip: string; cols: number; rows: number }, void>;
  term_close: Cmd<{ ip: string }, void>;
  db_set_connection: Cmd<{ sessionId: string; ip: string; port: number; login: string; password: string; persist?: boolean }, void>;
  db_close_session: Cmd<{ sessionId: string }, void>;
  db_query: Cmd<{ sessionId: string; ip: string; database: string; sql: string }, DbQueryResult>;
  db_list_databases: Cmd<{ sessionId: string; ip: string }, string[]>;
  db_list_tables: Cmd<{ sessionId: string; ip: string; database: string }, import("./types").DbTableInfo[]>;
  db_list_saved_hosts: Cmd<void, SavedHost[]>;
  db_insert_row: Cmd<{ sessionId: string; ip: string; database: string; schema: string; table: string; columns: string[]; values: (string | null)[] }, void>;
  db_delete_rows: Cmd<{ sessionId: string; ip: string; database: string; schema: string; table: string; pkColumn: string; pkValues: string[] }, number>;
  db_update_cell: Cmd<{ sessionId: string; ip: string; database: string; schema: string; table: string; column: string; newValue: string | null; pkColumn: string; pkValue: string }, void>;
  db_table_meta: Cmd<{ sessionId: string; ip: string; database: string; schema: string; table: string }, DbTableMeta>;
  db_foreign_keys: Cmd<{ sessionId: string; ip: string; database: string; schema: string; table: string }, DbForeignKey[]>;
  kb_get_layouts: Cmd<{ modelHint: string | null }, KbLayoutsDto>;
  kb_load_layout: Cmd<{ stem: string }, KbLayoutsDto>;
  kb_save_layout: Cmd<{ stem: string; buttons: unknown[] }, void>;
  kb_send_key: Cmd<{ ip: string; action: string }, string>;
  list_custom_themes: Cmd<void, import("./types").ThemeDef[]>;
  list_user_commands: Cmd<void, UserCommand[]>;
  run_user_command: Cmd<{ ip: string; cmdFile: string; userInput: string | null; cashType: string | null }, string>;
  open_commands_folder: Cmd<void, void>;
  cmd_list_files: Cmd<void, UserCommand[]>;
  cmd_save_file: Cmd<{ cmd: UserCommand }, string>;
  cmd_delete_file: Cmd<{ id: string }, void>;
  app_logs_list: Cmd<{ kind: string }, string[]>;
  app_logs_read: Cmd<{ fileName: string }, string>;
  open_app_logs_folder: Cmd<void, void>;
  open_logs_folder: Cmd<void, string>;
  clear_logs_dir: Cmd<void, number>;
  open_soft_folder: Cmd<void, void>;
  open_data_folder: Cmd<void, void>;
  open_themes_folder: Cmd<void, void>;
  browse_executable_file: Cmd<void, string | null>;
  auto_find_soft: Cmd<void, AutoFindSoftResult>;
  probe_update_root: Cmd<{ root: string }, ProbeUpdateRootResult>;
  check_and_apply_updates: Cmd<{ sourceUrl: string }, UpdateOutcome>;
  catalog_list: Cmd<{ catalogUrl: string }, CatalogEntry[]>;
  catalog_preview: Cmd<{ catalogBase: string; url: string }, string>;
  catalog_install: Cmd<{ item: CatalogItem; catalogBase: string }, string>;
  catalog_remove: Cmd<{ installPath: string }, string>;
  win_start_drag: Cmd<void, void>;
  win_minimize: Cmd<void, void>;
  win_toggle_maximize: Cmd<void, void>;
  win_close: Cmd<void, void>;
  editor_read_file: Cmd<{ path: string; encodingOverride: string | null }, import("./types").EditorReadDto>;
  editor_write_file: Cmd<{ path: string; text: string; encoding: string; bom: boolean; lineEnding: string }, void>;
  editor_force_close: Cmd<void, void>;
}

export type CommandName = keyof Commands;

export function invokeCmd<C extends CommandName>(
  cmd: C,
  ...rest: ArgsOf<Commands[C]> extends undefined ? [] : [ArgsOf<Commands[C]>]
): Promise<RetOf<Commands[C]>> {
  if (!invoke) {
    return Promise.reject(new Error("Tauri invoke недоступен"));
  }
  const args = rest[0] as Record<string, unknown> | undefined;
  return invoke(cmd as string, args) as Promise<RetOf<Commands[C]>>;
}

export const canInvoke = (): boolean => Boolean(invoke);

export function listenEvent(event: string, handler: (payload: unknown) => void): void {
  tauri?.event?.listen?.(event, (ev) => handler(ev?.payload));
}

export function emitEvent(event: string, payload?: unknown): void {
  try {
    tauri?.event?.emit?.(event, payload);
  } catch {
    // событие может быть не доставлено — не критично
  }
}

export async function getAppVersion(): Promise<string | null> {
  try {
    return (await tauri?.app?.getVersion?.()) ?? null;
  } catch {
    return null;
  }
}
