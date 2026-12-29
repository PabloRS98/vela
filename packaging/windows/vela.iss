#ifndef MyAppVersion
  #define MyAppVersion "0.1.0"
#endif

[Setup]
AppId={{8E9D5C4A-6B2F-4F7A-9B3E-2D8F1C4A7E90}
AppName=Vela Browser
AppVersion={#MyAppVersion}
AppPublisher=Vela Browser Contributors
AppPublisherURL=https://github.com/PabloRS98/vela
DefaultDirName={localappdata}\Vela
DefaultGroupName=Vela Browser
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes
OutputDir=..\..\target\installer
OutputBaseFilename=Vela-Setup-x64

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; GroupDescription: "Additional icons:"; Flags: unchecked

[Files]
Source: "..\..\target\release-dist\vela.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\target\release-dist\vela-updater.exe"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\Vela Browser"; Filename: "{app}\vela.exe"
Name: "{autodesktop}\Vela Browser"; Filename: "{app}\vela.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\vela.exe"; Description: "Launch Vela Browser"; Flags: nowait postinstall skipifsilent

[Code]
function HasWebView2Runtime(): Boolean;
var
  Version: String;
begin
  Result :=
    RegQueryStringValue(HKEY_LOCAL_MACHINE, 'SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}', 'pv', Version) or
    RegQueryStringValue(HKEY_LOCAL_MACHINE, 'SOFTWARE\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}', 'pv', Version) or
    RegQueryStringValue(HKEY_CURRENT_USER, 'SOFTWARE\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}', 'pv', Version);
end;

function InitializeSetup(): Boolean;
begin
  Result := True;
  if not HasWebView2Runtime() then
  begin
    MsgBox(
      'Microsoft Edge WebView2 Runtime was not detected on this machine.' + #13#10 +
      'Vela requires WebView2 Runtime (pre-installed on Windows 11). You can download it from Microsoft after setup if needed.',
      mbInformation,
      MB_OK
    );
  end;
end;
