; CashControl - Inno Setup Script

#define FileHandle FileOpen("version.txt")
#define MyAppVersion FileRead(FileHandle)
#expr FileClose(FileHandle)

#define AppName "CashControl"
#define AppVersion MyAppVersion
#define AppPublisher "CashControl Team"
#define AppExeName "CashControl.exe"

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

DefaultDirName={localappdata}\Programs\{#AppName}
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
DisableDirPage=no
PrivilegesRequired=lowest

OutputDir=dist\installer
OutputBaseFilename=CashControl{#NameSuffix}-setup-{#AppVersion}
Compression=lzma2/ultra64
SolidCompression=yes
LZMAUseSeparateProcess=yes

WizardStyle=modern
SetupIconFile={#SourceDir}\bin\icon.ico
UninstallDisplayIcon={app}\{#AppExeName}

MinVersion=10.0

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
Source: "{#SourceDir}\*"; Excludes: "*.pyc,collectors\*,commands\*,cash_types\*,soft\*,data\*,logs\*,collectors,commands,cash_types,soft,data,logs"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

#if Variant == "public"
Source: "{#SourceDir}\collectors\_template.toml.example"; DestDir: "{app}\collectors"; Flags: ignoreversion
Source: "{#SourceDir}\commands\README.md"; DestDir: "{app}\commands"; Flags: ignoreversion
Source: "{#SourceDir}\cash_types\README.txt"; DestDir: "{app}\cash_types"; Flags: ignoreversion
#else
Source: "{#SourceDir}\collectors\*"; DestDir: "{app}\collectors"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "{#SourceDir}\commands\*"; Excludes: "*.pyc"; DestDir: "{app}\commands"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "{#SourceDir}\cash_types\*"; DestDir: "{app}\cash_types"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "{#SourceDir}\soft\*"; Excludes: "SshHostKeys,Sessions,Proxies,reinstall,cc-updater*"; DestDir: "{app}\soft"; Flags: ignoreversion recursesubdirs createallsubdirs
#endif

[Icons]
Name: "{group}\{#AppName}"; Filename: "{app}\{#AppExeName}"; IconFilename: "{app}\{#AppExeName}"; Tasks: startmenuicon
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExeName}"; IconFilename: "{app}\{#AppExeName}"; Tasks: desktopicon
Name: "{group}\Удалить {#AppName}"; Filename: "{uninstallexe}"; Tasks: startmenuicon

[Run]
Filename: "{sys}\ie4uinit.exe"; Parameters: "-show"; Flags: runhidden skipifdoesntexist

Filename: "{app}\{#AppExeName}"; Description: "Запустить {#AppName}"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
Type: filesandordirs; Name: "{app}\logs"
Type: filesandordirs; Name: "{app}\data"
Type: filesandordirs; Name: "{localappdata}\ru.cashcontrol.desktop"
Type: dirifempty; Name: "{app}"

[Code]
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
    Item.ExtendedProperty('System.AppUserModel.ID') := AppUserModelID;
  except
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