; CashControl - Inno Setup Script
; Compile with: Inno Setup Compiler (https://jrsoftware.org/isdl.php)

#define FileHandle FileOpen("version.txt")
#define MyAppVersion FileRead(FileHandle)
#expr FileClose(FileHandle)

#define AppName "CashControl"
#define AppVersion MyAppVersion
#define AppPublisher "CashControl Team"
#define AppExeName "CashControl.exe"

; Профиль сборки. По умолчанию — внутренняя сборка (все коллекторы, команды,
; soft/, дефолт tc). Публичный релиз: iscc /DVariant=public CashControl.iss —
; пустые commands/ и cash_types/, только шаблон коллектора и README.
#ifndef Variant
  #define Variant "department"
#endif
#ifndef SourceDir
  #define SourceDir "dist\CashControl"
#endif
#ifndef NameSuffix
  #if Variant == "public"
    #define NameSuffix "-public"
  #else
    #define NameSuffix ""
  #endif
#endif

[Setup]
AppId={{A1B2C3D4-E5F6-7890-ABCD-EF1234567890}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher={#AppPublisher}
AppVerName={#AppName} {#AppVersion}

; Per-user install — no admin rights, data/ stays writable.
DefaultDirName={localappdata}\Programs\{#AppName}
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
; Always show the directory selection page (don't reuse last installed path)
DisableDirPage=no
PrivilegesRequired=lowest

; Output — dist\installer\CashControl[-public]-setup-<version>.exe
OutputDir=dist\installer
OutputBaseFilename=CashControl{#NameSuffix}-setup-{#AppVersion}
Compression=lzma2/ultra64
SolidCompression=yes
LZMAUseSeparateProcess=yes

; Appearance
WizardStyle=modern
SetupIconFile={#SourceDir}\bin\icon.ico
UninstallDisplayIcon={app}\{#AppExeName}

; Windows version check
MinVersion=10.0

; Don't allow running setup if app is already running
CloseApplications=yes
CloseApplicationsFilter=*.exe
RestartApplications=no

[Languages]
Name: "russian"; MessagesFile: "compiler:Languages\Russian.isl"
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "Создать ярлык на рабочем столе"; GroupDescription: "Дополнительно:"
Name: "startmenuicon"; Description: "Создать ярлык в меню Пуск"; GroupDescription: "Дополнительно:"

[Files]
; All files from dist\CashControl\. User data is never part of the payload:
;   - root data/ and logs/ are excluded explicitly below (v4 has no python
;     runtime dirs named data/logs, so a top-level purge + Excludes is safe);
;     the app recreates data/ on first launch - settings, keystore and
;     sessions stay untouched across updates;
; NOTE: do NOT run the portable exe from dist\CashControl before compiling -
; it creates data\ with wizard_completed=true inside the payload.
; Общая часть (exe, бинарники, иконки, темы). Служебные папки и
; пользовательские данные не входят — они разделяются по профилю ниже.
Source: "{#SourceDir}\*"; Excludes: "*.pyc,collectors\*,commands\*,cash_types\*,soft\*,data\*,logs\*,docs\*,collectors,commands,cash_types,soft,data,logs,docs"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

#if Variant == "public"
; Публичная сборка: только пустые папки с шаблонами/README для наполнения пользователем
Source: "{#SourceDir}\collectors\_template.toml.example"; DestDir: "{app}\collectors"; Flags: ignoreversion
Source: "{#SourceDir}\commands\README.md"; DestDir: "{app}\commands"; Flags: ignoreversion
Source: "{#SourceDir}\cash_types\README.txt"; DestDir: "{app}\cash_types"; Flags: ignoreversion
#else
; Общая (внутренняя) сборка: всё под нас
Source: "{#SourceDir}\collectors\*"; DestDir: "{app}\collectors"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "{#SourceDir}\commands\*"; Excludes: "*.pyc"; DestDir: "{app}\commands"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "{#SourceDir}\cash_types\*"; DestDir: "{app}\cash_types"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "{#SourceDir}\soft\*"; Excludes: "SshHostKeys,Sessions,Proxies,reinstall,cc-updater*"; DestDir: "{app}\soft"; Flags: ignoreversion recursesubdirs createallsubdirs
#endif

[Icons]
; Start menu shortcut
Name: "{group}\{#AppName}"; Filename: "{app}\{#AppExeName}"; IconFilename: "{app}\{#AppExeName}"; Tasks: startmenuicon
; Desktop shortcut
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExeName}"; IconFilename: "{app}\{#AppExeName}"; Tasks: desktopicon
; Uninstall in Start menu
Name: "{group}\Удалить {#AppName}"; Filename: "{uninstallexe}"; Tasks: startmenuicon

[Run]
; Сброс кэша иконок оболочки. Проводник кэширует иконку по пути, поэтому
; после переустановки поверх старой копии он какое-то время показывает
; прежнюю: приложение запускается, а иконка старая. ie4uinit -show
; заставляет оболочку перечитать иконку. Шаг не обязателен, шрифтом
; отмечен как скрытый, и на системе без этой утилиты он просто не выполнится.
Filename: "{sys}\ie4uinit.exe"; Parameters: "-show"; Flags: runhidden skipifdoesntexist

; Offer to launch after install
Filename: "{app}\{#AppExeName}"; Description: "Запустить {#AppName}"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
Type: filesandordirs; Name: "{app}\logs"
Type: filesandordirs; Name: "{app}\data"
Type: filesandordirs; Name: "{app}\soft"
Type: filesandordirs; Name: "{localappdata}\ru.cashcontrol.desktop"
Type: dirifempty; Name: "{app}"

[Code]
// AppUserModelID для ярлыков. Панель задач связывает закреплённый ярлык с
// окном процесса по этому идентификатору. Без него она смотрит на exe,
// которым владеет окно, — а это pythonw загрузчика, и закреплённая
// программа получает питоновскую иконку вместо штатной.
//
// Значение обязано совпадать с __app_user_model_id__ в
// src/cashcontrol/__init__.py: там процесс выставляет его себе, здесь
// ярлык объявляет свой. Расхождение рвёт связь тихо — программа работает,
// иконка чужая.
const
  AppUserModelID = 'CashControlTeam.CashControl';

procedure SetLnkAumid(ALnk: String);
var
  Shell: Variant;
  Folder: Variant;
  Item: Variant;
begin
    try
    Shell := CreateOleObject('Shell.Application');
    Folder := Shell.Namespace(ExtractFilePath(ALnk));
    Item := Folder.ParseName(ExtractFileName(ALnk));
    // Свойство появилось в Windows 7. На более старых системах запись не
    // поддерживается и процедура ничего не делает — хуже, чем раньше, не будет.
    Item.ExtendedProperty('System.AppUserModel.ID') := AppUserModelID;
  except
    // Идентификатор улучшает иконку, а не является условием установки:
    // при любой ошибке установка продолжается как прежде.
  end;
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if (CurStep = ssPostInstall) or (CurStep = ssDone) then
  begin
    if WizardIsTaskSelected('startmenuicon') then
      SetLnkAumid(ExpandConstant('{group}\{#AppName}.lnk'));
    if WizardIsTaskSelected('desktopicon') then
      SetLnkAumid(ExpandConstant('{autodesktop}\{#AppName}.lnk'));
  end;
end;

// Check if app is running before uninstall
function InitializeUninstall(): Boolean;
var
  ResultCode: Integer;
begin
  Result := True;
  if CheckForMutexes('{#AppName}') then begin
    MsgBox('{#AppName} сейчас запущен. Закройте программу и повторите.', mbError, MB_OK);
    Result := False;
  end;
end;