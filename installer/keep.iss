; Instalador do Keep (Inno Setup 6).
; Compile antes o app:
;   cargo build --release            (na pasta app)
;   ISCC.exe /DAppVersion=0.1.0 installer\keep.iss

#ifndef AppVersion
  #define AppVersion "0.1.0"
#endif

[Setup]
AppId={{7B0E2C9A-4E53-4C7B-9C51-2D6A1F8E4B37}
AppName=Keep
AppVersion={#AppVersion}
AppPublisher=lendasumida
VersionInfoVersion={#AppVersion}
DefaultDirName={autopf}\Keep
; Instala só para o usuário, sem pedir administrador.
PrivilegesRequired=lowest
DisableProgramGroupPage=yes
DisableDirPage=auto
SetupIconFile=..\app\assets\keep.ico
OutputDir=Output
OutputBaseFilename=Keep-Setup-{#AppVersion}
Compression=lzma2/max
SolidCompression=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
; Windows 10 1903: primeira versão com a captura de tela usada pelo app.
MinVersion=10.0.18362
UninstallDisplayIcon={app}\keep.exe
CloseApplications=yes
WizardStyle=modern

[Languages]
Name: "ptbr"; MessagesFile: "compiler:Languages\BrazilianPortuguese.isl"
Name: "en"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked

[Files]
Source: "..\app\target\release\keep.exe"; DestDir: "{app}"; Flags: ignoreversion

[InstallDelete]
; Versões anteriores instalavam as licenças em arquivos soltos; agora estão no app.
Type: files; Name: "{app}\LICENSE.txt"
Type: files; Name: "{app}\THIRD-PARTY-LICENSES.txt"

[Icons]
Name: "{autoprograms}\Keep"; Filename: "{app}\keep.exe"
Name: "{autodesktop}\Keep"; Filename: "{app}\keep.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\keep.exe"; Description: "{cm:LaunchProgram,Keep}"; Flags: nowait postinstall skipifsilent; Check: not IsUpdater

[Code]
function IsUpdater: Boolean;
begin
  Result := ExpandConstant('{param:KEEPUPDATE|0}') <> '0';
end;
