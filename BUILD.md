# CashControl 4 — сборка и релиз

## Что нужно

- Rust stable с тулчейном `x86_64-pc-windows-gnu`
- [w64devkit](https://github.com/skeeto/w64devkit) — линкер и self-contained CRT (ожидается в `tools\w64devkit\w64devkit\bin`)
- Inno Setup 6 — только для установщика

Сборка идёт офлайн (`--offline`): зависимости должны лежать в кэше cargo.

## Переменные окружения (PowerShell)

```powershell
$env:PATH = "$env:USERPROFILE\.rustup\toolchains\stable-x86_64-pc-windows-gnu\lib\rustlib\x86_64-pc-windows-gnu\bin\self-contained;D:\<корень>\tools\w64devkit\w64devkit\bin;$env:PATH"
$env:RUSTUP_TOOLCHAIN = "stable-x86_64-pc-windows-gnu"
$env:CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER = "$env:USERPROFILE\.rustup\toolchains\stable-x86_64-pc-windows-gnu\lib\rustlib\x86_64-pc-windows-gnu\bin\self-contained\x86_64-w64-mingw32-gcc.exe"
```

## Сборка

### Встроенные приложения (native/)

```powershell
cd native
cargo build --release --offline -p cc-termui -p cc-files
```

Результат: `native\target\release\cc-termui.exe`, `cc-files.exe`.

### Оболочка (tauri-ui/)

```powershell
cd tauri-ui\src-tauri
cargo build --release --offline
```

Результат: `tauri-ui\src-tauri\target\release\cashcontrol-tauri.exe`.

Особенности:

- Фронтенд (`tauri-ui\frontend\*`) вшивается в exe. После правок `app.js` /
  `styles.css` / `help_data.js` cargo может не заметить изменения — троньте
  `src\lib.rs` (LastWriteTime) и пересоберите.
- Иконки: `build.rs` содержит `cargo:rerun-if-changed=icons`, смена
  `icons\icon.ico` перезапускает кодген ресурсов.
- Заголовок окна ОС ставится в `lib.rs` (`set_title`), Tauri не синхронизирует
  `document.title`.

### Портативная сборка (dist\CashControl)

Состав: `CashControl.exe` + `cc-termui.exe` + `cc-files.exe` +
`WebView2Loader.dll` (обязателен) + `icon.ico` + `version.txt` +
`docs\screenshots\` + `soft\` + `commands\` + `collectors\` + пустые `data\`.

`data\` создаётся при первом запуске; там лежат настройки, keystore, known_hosts,
алиасы и журнал. Папку `data\` тестовых запусков в payload не класть.

### Установщик

```powershell
& "C:\Program Files (x86)\Inno Setup 6\ISCC.exe" CashControl.iss
```

Результат: `dist\installer\CashControl-setup-<версия>.exe`.
Ставится в `%LOCALAPPDATA%\Programs\CashControl` без прав администратора.

## Версия

Версия живёт в `tauri-ui\src-tauri\Cargo.toml`, `tauri-ui\src-tauri\tauri.conf.json`
и `version.txt` (формат `4.0.0_alpha_N`). Заголовок окна и справка берут её из пакета.

## Примечания

- `scripts\build_dist.ps1` устарел (рассчитан на промежуточную схему с cc-app) —
  portable сейчас собирается вручную по списку выше.
- Тесты нативных модулей: `cargo test --offline -p cc-ssh -p cc-files` (из `native\`).
