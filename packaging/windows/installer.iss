; Inno Setup script for 163music2Apple (Windows Installer)
; Supports choosing BOTH the program installation path AND the data/cache path.

#ifndef AppVersion
  #define AppVersion "1.0.1"
#endif

[Setup]
AppId={{8D6E7B42-3C1F-4B9E-A52C-163F2A91B001}
AppName=163music2Apple
AppVersion={#AppVersion}
AppPublisher=ShengTian0
AppPublisherURL=https://github.com/ShengTian0/163music2Apple
AppSupportURL=https://github.com/ShengTian0/163music2Apple/issues
DefaultDirName={autopf}\163music2Apple
DisableDirPage=no
DefaultGroupName=163music2Apple
DisableProgramGroupPage=yes
OutputDir=..\..\dist
OutputBaseFilename=163music2Apple-{#AppVersion}-Setup-x64
SetupIconFile=..\..\assets\icon.ico
UninstallDisplayIcon={app}\163music2Apple.exe
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesInstallIn64BitMode=x64compatible
LicenseFile=..\..\LICENSE

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "Create a &desktop shortcut"; GroupDescription: "Additional icons:"; Flags: unchecked

[Files]
Source: "..\..\dist\163music2Apple.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\assets\icon.ico"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\163music2Apple"; Filename: "{app}\163music2Apple.exe"; IconFilename: "{app}\icon.ico"
Name: "{group}\Uninstall 163music2Apple"; Filename: "{uninstallexe}"
Name: "{autodesktop}\163music2Apple"; Filename: "{app}\163music2Apple.exe"; IconFilename: "{app}\icon.ico"; Tasks: desktopicon

[Registry]
; Save the chosen data/cache directory for config.py (_read_windows_data_dir)
Root: HKCU; Subkey: "Software\163music2Apple"; ValueType: string; ValueName: "DataDir"; ValueData: "{code:GetDataDir}"; Flags: uninsdeletevalue

[Run]
Filename: "{app}\163music2Apple.exe"; Description: "Launch 163music2Apple"; Flags: nowait postinstall skipifsilent

[Code]
var
  DataDirPage: TInputDirWizardPage;

procedure InitializeWizard;
var
  ExistingDir: String;
begin
  DataDirPage := CreateInputDirPage(
    wpSelectDir,
    'Select Data & Cache Folder',
    'Where should 163music2Apple store .env credentials, sync state, and caches?',
    'To keep your config and cache separate from the program directory (for example on D:\), select a folder below and click Next.',
    False,
    ''
  );
  DataDirPage.Add('Data & Cache folder:');
  if RegQueryStringValue(HKEY_CURRENT_USER, 'Software\163music2Apple', 'DataDir', ExistingDir) and (ExistingDir <> '') then
    DataDirPage.Values[0] := ExistingDir
  else
    DataDirPage.Values[0] := ExpandConstant('{userappdata}\163music2Apple');
end;

function GetDataDir(Param: String): String;
begin
  Result := DataDirPage.Values[0];
end;

function NextButtonClick(CurPageID: Integer): Boolean;
begin
  Result := True;
  if CurPageID = DataDirPage.ID then
  begin
    if Trim(DataDirPage.Values[0]) = '' then
    begin
      MsgBox('Please choose a valid data & cache folder.', mbError, MB_OK);
      Result := False;
    end;
  end;
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  TargetDir: String;
begin
  if CurStep = ssPostInstall then
  begin
    TargetDir := GetDataDir('');
    if not DirExists(TargetDir) then
      ForceDirectories(TargetDir);
  end;
end;
