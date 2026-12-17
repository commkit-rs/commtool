[Setup]
AppId=commkit-rs.commtool
AppName=Commtool
AppVersion={#AppVersion}
AppPublisher=commkit-rs
AppPublisherURL=https://github.com/commkit-rs/commtool
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
PrivilegesRequired=admin
DefaultDirName={commonpf64}\Commtool
SetupIconFile={#AppAssets}\commkit.ico
WizardSmallImageFile={#AppAssets}\wizard-small.png
WizardImageFile={#AppAssets}\wizard.png
UninstallDisplayIcon={app}\commtool.exe
DisableProgramGroupPage=yes
WizardStyle=modern
Compression=lzma2
SolidCompression=yes
OutputDir=..\..\target\dist
OutputBaseFilename=Commtool-Windows-x64-Setup

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked

[Files]
Source: "..\..\target\x86_64-pc-windows-msvc\release\commtool.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\target\MicrosoftEdgeWebview2Setup.exe"; DestDir: "{tmp}"; Flags: deleteafterinstall; Check: NeedsWebView

[Icons]
Name: "{autoprograms}\Commtool"; Filename: "{app}\commtool.exe"
Name: "{autodesktop}\Commtool"; Filename: "{app}\commtool.exe"; Tasks: desktopicon

[Run]
Filename: "{tmp}\MicrosoftEdgeWebview2Setup.exe"; Parameters: "/silent /install"; StatusMsg: "Installing Microsoft Edge WebView2..."; Check: NeedsWebView
Filename: "{app}\commtool.exe"; Description: "Launch Commtool"; Flags: nowait postinstall skipifsilent

[Code]
function HasWebView(Root: Integer): Boolean;
var
  Version: String;
begin
  Result := RegQueryStringValue(Root,
    'Software\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}',
    'pv', Version) and (Version <> '') and (Version <> '0.0.0.0');
end;

function NeedsWebView: Boolean;
begin
  Result := not HasWebView(HKLM32);
end;
