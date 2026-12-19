; Inno Setup script for Screen to Search (Windows x64, per-user, no admin required)
; Build in CI or locally via: ISCC.exe /DAppVersion=0.9.1 /DSourceDir=publish packaging\windows\ScreenToSearch.iss

#ifndef AppVersion
  #define AppVersion "1.0.0"
#endif
#ifndef SourceDir
  #define SourceDir "..\..\publish"
#endif
#ifndef OutputDir
  #define OutputDir "..\..\dist"
#endif

[Setup]
AppId={{8F4C7B21-6C9A-4E15-9A84-2E9D44F1C3A1}
AppName=Screen to Search
AppVersion={#AppVersion}
AppPublisher=SulkBash
AppPublisherURL=https://github.com/SulkBash/ScreenToSearch
AppSupportURL=https://github.com/SulkBash/ScreenToSearch/issues
AppUpdatesURL=https://github.com/SulkBash/ScreenToSearch/releases
DefaultDirName={localappdata}\Programs\ScreenToSearch
DefaultGroupName=Screen to Search
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
DisableProgramGroupPage=yes
LicenseFile=..\..\LICENSE
SetupIconFile=..\..\assets\ScreenToSearch.ico
UninstallDisplayIcon={app}\ScreenToSearch.exe
OutputDir={#OutputDir}
OutputBaseFilename=ScreenToSearch-Setup-win-x64
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes
RestartApplications=no
AppMutex=Local\CircleToSearchForWindows.Singleton.5f238b73

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "autostart"; Description: "Launch Screen to Search when signing in to Windows"; GroupDescription: "Startup:"; Flags: unchecked

[Files]
Source: "{#SourceDir}\ScreenToSearch.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\onnxruntime.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\onnxruntime_providers_shared.dll"; DestDir: "{app}"; Flags: ignoreversion skipifsourcedoesntexist
Source: "{#SourceDir}\models\v6\*"; DestDir: "{app}\models\v6"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "{#SourceDir}\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\APACHE-2.0-LICENSE.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\THIRD_PARTY_LICENSES.txt"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{userprograms}\Screen to Search"; Filename: "{app}\ScreenToSearch.exe"

[Registry]
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "CircleToSearchForWindows"; ValueData: """{app}\ScreenToSearch.exe"""; Flags: uninsdeletevalue; Tasks: autostart

[Run]
Filename: "{app}\ScreenToSearch.exe"; Description: "Launch Screen to Search"; Flags: nowait postinstall skipifsilent
Filename: "{app}\ScreenToSearch.exe"; Flags: nowait runhidden; Check: WizardSilent
