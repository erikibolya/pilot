; Instalátor Pilotu (Rust).
;
; Sestavení:
;   ISCC.exe /DVersion=0.1.0 installer\pilot.iss
; nebo:
;   powershell -ExecutionPolicy Bypass -File scripts\build-installer.ps1
;
; Výsledek: dist\Pilot-Setup-<verze>.exe

#ifndef Version
  #define Version "0.0.0"
#endif

#define AppName "Pilot"
#define AppPublisher "Erik Ibolya"
#define AppURL "https://github.com/erikibolya/pilot"

[Setup]
AppId={{9E4C7A41-2B7D-4E63-9F18-2C6D5A8B1E77}
AppName={#AppName}
AppVersion={#Version}
AppVerName={#AppName} {#Version}
AppPublisher={#AppPublisher}
AppPublisherURL={#AppURL}
AppSupportURL={#AppURL}/issues
AppUpdatesURL={#AppURL}/releases
VersionInfoVersion={#Version}
DefaultDirName={localappdata}\Pilot
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
LicenseFile=..\LICENSE
OutputDir=..\dist
OutputBaseFilename=Pilot-Setup-{#Version}
SetupIconFile=pilot.ico
UninstallDisplayIcon={app}\bin\pilot.exe
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
DisableWelcomePage=no
ShowLanguageDialog=no
ChangesEnvironment=yes
CloseApplications=yes
RestartApplications=no

[Languages]
Name: "czech"; MessagesFile: "compiler:Languages\Czech.isl"

[Tasks]
Name: "desktopicon"; Description: "Vytvořit zástupce na ploše"; GroupDescription: "Doplňky:"

[Files]
Source: "..\dist\pilot.exe"; DestDir: "{app}\bin"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\docs\RUST_PLAN.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "pilot.ico"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\{#AppName}"; Filename: "{app}\bin\pilot.exe"; Parameters: "app"; IconFilename: "{app}\pilot.ico"; WorkingDir: "{app}"
Name: "{group}\Odinstalovat {#AppName}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\bin\pilot.exe"; Parameters: "app"; IconFilename: "{app}\pilot.ico"; WorkingDir: "{app}"; Tasks: desktopicon

[Run]
Filename: "{app}\bin\pilot.exe"; Parameters: "app"; Description: "Spustit {#AppName}"; Flags: nowait postinstall skipifsilent

[Code]
const
  EnvironmentKey = 'Environment';

function NormalizePathPart(const Value: String): String;
begin
  Result := Lowercase(Trim(Value));
  while (Length(Result) > 3) and (Result[Length(Result)] = '\') do
    Delete(Result, Length(Result), 1);
end;

procedure AddAppToUserPath;
var
  OldPath, NewPath, BinDir: String;
  Parts: TStringList;
  I: Integer;
  Found: Boolean;
begin
  BinDir := ExpandConstant('{app}\bin');
  if not RegQueryStringValue(HKCU, EnvironmentKey, 'Path', OldPath) then
    OldPath := '';
  Parts := TStringList.Create;
  try
    Parts.StrictDelimiter := True;
    Parts.Delimiter := ';';
    Parts.DelimitedText := OldPath;
    Found := False;
    for I := 0 to Parts.Count - 1 do
    begin
      if NormalizePathPart(Parts[I]) = NormalizePathPart(BinDir) then
        Found := True;
    end;
    if not Found then
    begin
      if (Trim(OldPath) <> '') and (OldPath[Length(OldPath)] <> ';') then
        NewPath := OldPath + ';' + BinDir
      else
        NewPath := OldPath + BinDir;
      RegWriteExpandStringValue(HKCU, EnvironmentKey, 'Path', NewPath);
    end;
  finally
    Parts.Free;
  end;
end;

procedure RemoveAppFromUserPath;
var
  OldPath, NewPath, BinDir: String;
  Parts: TStringList;
  I: Integer;
  First: Boolean;
begin
  BinDir := ExpandConstant('{app}\bin');
  if not RegQueryStringValue(HKCU, EnvironmentKey, 'Path', OldPath) then
    Exit;
  Parts := TStringList.Create;
  try
    Parts.StrictDelimiter := True;
    Parts.Delimiter := ';';
    Parts.DelimitedText := OldPath;
    NewPath := '';
    First := True;
    for I := 0 to Parts.Count - 1 do
    begin
      if (Trim(Parts[I]) <> '') and (NormalizePathPart(Parts[I]) <> NormalizePathPart(BinDir)) then
      begin
        if First then
        begin
          NewPath := Parts[I];
          First := False;
        end
        else
          NewPath := NewPath + ';' + Parts[I];
      end;
    end;
    if NewPath <> OldPath then
      RegWriteExpandStringValue(HKCU, EnvironmentKey, 'Path', NewPath);
  finally
    Parts.Free;
  end;
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssPostInstall then
    AddAppToUserPath;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usUninstall then
    RemoveAppFromUserPath;
end;
