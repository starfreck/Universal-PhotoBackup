#ifndef AppVersion
  #define AppVersion "0.5.0"
#endif

[Setup]
AppId={{7B6E3C2A-8C44-4F90-9A1B-1E5D84C72F90}
AppName=Universal PhotoBackup
AppVersion={#AppVersion}
AppPublisher=Universal PhotoBackup
AppPublisherURL=https://github.com/starfreck/Universal-PhotoBackup
DefaultDirName={autopf}\Universal PhotoBackup
DefaultGroupName=Universal PhotoBackup
DisableProgramGroupPage=yes
OutputDir=..\..\dist\installer
OutputBaseFilename=UniversalPhotoBackup-Setup-x64
SetupIconFile=Assets\app.ico
UninstallDisplayIcon={app}\UniversalPhotoBackup.exe
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "..\..\dist\windows\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{group}\Universal PhotoBackup"; Filename: "{app}\UniversalPhotoBackup.exe"; IconFilename: "{app}\Assets\app.ico"
Name: "{autodesktop}\Universal PhotoBackup"; Filename: "{app}\UniversalPhotoBackup.exe"; IconFilename: "{app}\Assets\app.ico"; Tasks: desktopicon

[Run]
Filename: "{app}\UniversalPhotoBackup.exe"; Description: "{cm:LaunchProgram,Universal PhotoBackup}"; Flags: nowait postinstall skipifsilent
