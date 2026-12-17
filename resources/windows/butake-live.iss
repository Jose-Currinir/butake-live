; Instalador de Butake Live para Windows (Inno Setup 6).
;
;   iscc /DAppVersion=X.Y.Z resources\windows\butake-live.iss
;
; Lo usa scripts\package-windows.ps1. Instala para el usuario actual (sin
; pedir permisos de administrador) en %LOCALAPPDATA%\Programs\Butake Live:
; así la propia app puede actualizarse ejecutando el instalador nuevo en
; silencio. La configuración (%APPDATA%) se conserva al desinstalar.

#ifndef AppVersion
  #error "Falta /DAppVersion=X.Y.Z"
#endif
; La versión de los recursos sólo admite números (sin «-beta.1»).
#ifndef NumericVersion
  #define NumericVersion AppVersion
#endif
#define Root "..\.."

[Setup]
; Identificador fijo: con él Windows sabe que una versión nueva sustituye a la anterior.
AppId={{6F0C6E0B-3E2A-4C1B-9B8E-B07A4E11F3D7}
AppName=Butake Live
AppVersion={#AppVersion}
AppVerName=Butake Live {#AppVersion}
AppPublisher=Butake Live
AppPublisherURL=https://github.com/Jose-Currinir/butake-live
AppSupportURL=https://github.com/Jose-Currinir/butake-live/issues
AppUpdatesURL=https://github.com/Jose-Currinir/butake-live/releases
AppCopyright=GPL-3.0. Based on Midulive by midudev (https://github.com/midudev/midulive)
VersionInfoVersion={#NumericVersion}
VersionInfoProductVersion={#NumericVersion}
VersionInfoDescription=Butake Live Setup
DefaultDirName={localappdata}\Programs\Butake Live
DefaultGroupName=Butake Live
DisableProgramGroupPage=yes
DisableDirPage=auto
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
; Windows 10 1903 o posterior: lo que pide Windows.Graphics.Capture sin borde amarillo y sin cursor.
MinVersion=10.0.18362
; La GPL no pide aceptarla: se instala como LICENSE.txt, sin página que obligue a leerla.
; El idioma del instalador es el de Windows, sin preguntarlo.
ShowLanguageDialog=auto
SetupIconFile=butake-live.ico
UninstallDisplayIcon={app}\butake-live.exe
UninstallDisplayName=Butake Live
OutputDir={#Root}\dist
OutputBaseFilename=ButakeLive-{#AppVersion}-windows-x64-setup
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
; Si la app está abierta, el instalador la cierra (y la reabre si la cerró él).
CloseApplications=yes
RestartApplications=no

[Languages]
Name: "es"; MessagesFile: "compiler:Languages\Spanish.isl"
Name: "en"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#Root}\target\release\butake-live.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Root}\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion
Source: "{#Root}\NOTICE.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Root}\TRADEMARKS.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Root}\THIRD_PARTY_LICENSES.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Butake Live"; Filename: "{app}\butake-live.exe"
Name: "{autodesktop}\Butake Live"; Filename: "{app}\butake-live.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\butake-live.exe"; Description: "{cm:LaunchProgram,Butake Live}"; Flags: nowait postinstall skipifsilent

; Lo que la app deja en %LOCALAPPDATA% y se puede regenerar: registro, datos de
; las páginas web (WebView2) y descargas de actualizaciones.
[UninstallDelete]
Type: filesandordirs; Name: "{localappdata}\ButakeLive\Logs"
Type: filesandordirs; Name: "{localappdata}\ButakeLive\WebView2"
Type: filesandordirs; Name: "{localappdata}\ButakeLive\Update"
Type: dirifempty; Name: "{localappdata}\ButakeLive"

[CustomMessages]
es.DeleteSettings=¿Borrar también tu configuración (escenas, destinos y claves guardadas)?%n%nSi vas a reinstalar Butake Live, elige «No» para conservarla.
en.DeleteSettings=Also delete your settings (scenes, destinations and saved keys)?%n%nIf you plan to reinstall Butake Live, choose "No" to keep them.

[Code]
// La configuración (%APPDATA%\ButakeLive) se conserva salvo que se pida
// borrarla; al desinstalar en silencio (actualizaciones, scripts) no se pregunta.
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if (CurUninstallStep = usPostUninstall) and (not UninstallSilent) then
    if MsgBox(CustomMessage('DeleteSettings'), mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES then
      DelTree(ExpandConstant('{userappdata}\ButakeLive'), True, True, True);
end;
