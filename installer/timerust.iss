#ifndef AppVersion
  #define AppVersion "0.3.0"
#endif

[Setup]
AppId={{C3A7E294-8B15-4D6F-92E0-4A5B6C7D8E91}
AppName=TimeRust
AppVersion={#AppVersion}
AppPublisher=cutbypham
AppPublisherURL=https://github.com/cutbypham/timerust
AppSupportURL=https://github.com/cutbypham/timerust/releases
AppUpdatesURL=https://github.com/cutbypham/timerust/releases
DefaultDirName={localappdata}\Programs\TimeRust
PrivilegesRequired=lowest
DefaultGroupName=TimeRust
DisableProgramGroupPage=yes
LicenseFile=..\LICENSE
SetupIconFile=..\assets\timerust.ico
UninstallDisplayIcon={app}\timerust.exe
OutputDir=..\dist
OutputBaseFilename=TimeRust-Setup-v{#AppVersion}
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "startup"; Description: "Start TimeRust automatically when Windows starts"; GroupDescription: "Startup:"; Flags: checkedonce
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "..\target\release\timerust.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\extension\*"; DestDir: "{app}\extension"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{autoprograms}\TimeRust"; Filename: "{app}\timerust.exe"
Name: "{autodesktop}\TimeRust"; Filename: "{app}\timerust.exe"; Tasks: desktopicon

[Registry]
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "TimeRust"; ValueData: """{app}\timerust.exe"""; Flags: uninsdeletevalue; Tasks: startup

[Run]
Filename: "{app}\timerust.exe"; Description: "{cm:LaunchProgram,TimeRust}"; Flags: nowait postinstall skipifsilent
