# Build portable CashControl v4 distribution (по образу build_dist.py v3).
# Layout: CashControl/{CashControl.exe, version.txt, icon.ico, runtime/, data/, logs/, soft/}
# runtime/ — маркер dist-раскладки (native/app/src/paths.rs: app_root по version.txt+runtime).
param(
    [switch]$NoBuild,
    [string]$Out = "dist"
)
$ErrorActionPreference = "Stop"
$Root = Split-Path -Parent $PSScriptRoot
$Native = Join-Path $Root "native"
$Exe = Join-Path $Native "target\release\cc-app.exe"

if (-not $NoBuild) {
    Push-Location $Native
    $env:PATH = "$env:USERPROFILE\.rustup\toolchains\stable-x86_64-pc-windows-gnu\lib\rustlib\x86_64-pc-windows-gnu\bin;$env:USERPROFILE\.rustup\toolchains\stable-x86_64-pc-windows-gnu\lib\rustlib\x86_64-pc-windows-gnu\bin\self-contained;$env:PATH"
    $env:CARGO_INCREMENTAL = "0"
    cargo +stable-x86_64-pc-windows-gnu build --offline --release -p cc-app
    if ($LASTEXITCODE -ne 0) { Pop-Location; throw "cargo build failed" }
    Pop-Location
}
if (-not (Test-Path $Exe)) { throw "cc-app.exe not found: $Exe" }

$Version = (Get-Content (Join-Path $Root "pyproject.toml") |
    Select-String '^version = "(.+)"').Matches[0].Groups[1].Value
$Dst = Join-Path $Root "$Out\CashControl"

if (Test-Path $Dst) { Remove-Item -Recurse -Force $Dst }
New-Item -ItemType Directory -Path $Dst | Out-Null

# Ядро: exe + маркеры версии/раскладки
Copy-Item $Exe (Join-Path $Dst "CashControl.exe")
& (Join-Path $PSScriptRoot "set_exe_icon.ps1") -Exe (Join-Path $Dst "CashControl.exe")
Copy-Item (Join-Path $Root "version.txt") $Dst -Force
Copy-Item (Join-Path $Root "icon.ico") $Dst
foreach ($d in @("runtime", "data", "logs")) {
    New-Item -ItemType Directory -Path (Join-Path $Dst $d) | Out-Null
}

# soft/ — внешние клиенты, паритет _soft_ignore v3: без пользовательских
# данных KiTTY (ключи/сессии/прокси/seed) и приватных ключей (*.ppk)
$SoftDst = Join-Path $Dst "soft"
New-Item -ItemType Directory -Path $SoftDst | Out-Null
$SoftSkip = @("SshHostKeys", "Sessions", "Proxies", "kitty.ini", "PUTTY.RND", "reinstall")
Get-ChildItem (Join-Path $Root "soft") | Where-Object {
    $_.Name -notin $SoftSkip -and $_.Name -notmatch '\.ppk$'
} | ForEach-Object { Copy-Item $_.FullName $SoftDst -Recurse }

# data/ — справочник USB-ID (сканеры/весы/дисплей) и раскладки экранной
# клавиатуры; настройки, keystore, known_hosts и сессии юзер заводит сам
$Usb = Join-Path $Root "data\usb_id_mapping.json"
if (Test-Path $Usb) { Copy-Item $Usb (Join-Path $Dst "data") }
$Layouts = Join-Path $Dst "data\keyboard_layouts"
New-Item -ItemType Directory -Path $Layouts | Out-Null
Get-ChildItem (Join-Path $Root "data\keyboard_layouts") -Filter "*.json" -ErrorAction SilentlyContinue |
    ForEach-Object { Copy-Item $_.FullName $Layouts }

# Zip — bsdtar (-a по расширению): сохраняет пустые каталоги
$Zip = Join-Path $Root "$Out\CashControl-$Version.zip"
if (Test-Path $Zip) { Remove-Item $Zip }
tar.exe -a -c -f $Zip -C (Join-Path $Root $Out) CashControl

$size = "{0:N1} МБ" -f ((Get-Item $Zip).Length / 1MB)
Write-Host ""
Write-Host "=== OK: $Dst"
Write-Host "=== Zip: $Zip ($size)"
