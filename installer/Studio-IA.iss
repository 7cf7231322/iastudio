#define AppName "Studio IA"
#ifndef AppVersion
  #define AppVersion "0.1.8"
#endif

[Setup]
AppId={{A35449B4-8E9A-48B2-91E8-1E4F6F320A12}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher=Studio IA
DefaultDirName={autopf}\Studio IA
DefaultGroupName=Studio IA
OutputDir=..\dist
OutputBaseFilename=Studio-IA-Setup
ArchitecturesInstallIn64BitMode=x64
ArchitecturesAllowed=x64
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
UninstallDisplayIcon={app}\studio-ia.exe
SetupIconFile=..\assets\Studio-IA.ico

[Tasks]
Name: "desktopicon"; Description: "Créer une icône sur le Bureau"; GroupDescription: "Options supplémentaires :"

[Files]
Source: "..\target\x86_64-pc-windows-msvc\release\studio-ia.exe"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\Studio IA"; Filename: "{app}\studio-ia.exe"
Name: "{autodesktop}\Studio IA"; Filename: "{app}\studio-ia.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\studio-ia.exe"; Description: "Lancer Studio IA"; Flags: postinstall nowait skipifsilent
