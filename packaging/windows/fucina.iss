; Installer per l'utente attuale, senza permessi di amministratore.
; Uso: iscc /DVersion=0.1.0 packaging\windows\fucina.iss
#ifndef Version
  #error Manca /DVersion
#endif

[Setup]
AppId={{6B0B6E0B-52C5-4B0E-9C53-3B1F1D0C7A41}
AppName=Fucina
AppVersion={#Version}
AppPublisher=xTheDoctah
DefaultDirName={autopf}\Fucina
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
SetupIconFile=fucina.ico
UninstallDisplayIcon={app}\fucina.exe
OutputDir=..\..\dist
OutputBaseFilename=fucina-{#Version}-windows-x64-setup
Compression=lzma2
SolidCompression=yes
WizardStyle=modern

[Languages]
Name: "it"; MessagesFile: "compiler:Languages\Italian.isl"
Name: "en"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked

[Files]
Source: "..\..\target\release\fucina.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\crates\app\assets\JetBrainsMono-OFL.txt"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Fucina"; Filename: "{app}\fucina.exe"
Name: "{autodesktop}\Fucina"; Filename: "{app}\fucina.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\fucina.exe"; Description: "{cm:LaunchProgram,Fucina}"; Flags: nowait postinstall skipifsilent
