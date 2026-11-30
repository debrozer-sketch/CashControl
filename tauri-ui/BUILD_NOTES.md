# tauri-ui: прототип UI на Tauri v2

Статический фронтенд (`frontend/`) + бэкенд (`src-tauri/`). npm не нужен.

## Сборка (windows-gnu)

Тулчейн: `stable-x86_64-pc-windows-gnu` (как у остального проекта).

1. `windres` для windows-gnu отсутствует в системе. В корне репо лежит
   `tools/shim/windres.exe` (GNU Binutils 2.45, статический). Добавьте
   каталог shim в PATH ПЕРЕД сборкой:

   ```powershell
   $env:PATH = "D:\Project\CashControl4\tools\shim;$env:PATH"
   $env:RUSTUP_TOOLCHAIN = "stable-x86_64-pc-windows-gnu"
   ```

   Важно: не добавляйте в PATH весь mingw-дистрибутив — его `gcc`
   перехватит линковку у rustup и сломает её. Только shim.

2. `[lib] crate-type = ["lib"]` в `src-tauri/Cargo.toml` — обязательно.
   Шаблонные `["staticlib", "cdylib", "rlib"]` на gnu-линкере падают с
   `ld: error: export ordinal too large` (лимит 65535); cdylib/staticlib
   нужны только мобильным таргетам, здесь они не используются.

3. `src-tauri/icons/icon.ico` + `icon.png` — новая иконка проекта
   (7 размеров, сгенерирована из icon.png v3 через scripts/make_icon.py).

## Запуск

```powershell
cd tauri-ui/src-tauri
cargo run            # или cargo tauri dev при установленном tauri-cli
```

## Команды бэкенда

load_sessions / save_sessions (sessions.json в data/),
load_theme_tokens (data/themes/theme.json → docs/themes/vice-mode.json),
check_tcp_port (async TCP-check), get_app_info.
