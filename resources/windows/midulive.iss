; Instalador de Midulive para Windows (Inno Setup 6).
;
;   iscc /DAppVersion=X.Y.Z resources\windows\midulive.iss
;
; Lo usa scripts\package-windows.ps1. Instala para el usuario actual (sin
; pedir permisos de administrador) en %LOCALAPPDATA%\Programs\Midulive:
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
AppId={{732C108F-6814-4379-9097-032B6F1669BD}
AppName=Midulive
AppVersion={#AppVersion}
AppVerName=Midulive {#AppVersion}
AppPublisher=Midulive
AppPublisherURL=https://github.com/midudev/midulive
AppSupportURL=https://github.com/midudev/midulive/issues
AppUpdatesURL=https://github.com/midudev/midulive/releases
AppCopyright=Copyright (C) 2026 Miguel Angel Duran (midudev)
VersionInfoVersion={#NumericVersion}
VersionInfoProductVersion={#NumericVersion}
VersionInfoDescription=Midulive Setup
DefaultDirName={localappdata}\Programs\Midulive
DefaultGroupName=Midulive
DisableProgramGroupPage=yes
DisableDirPage=auto
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
; Windows 10 2004 o posterior: lo que pide Windows.Graphics.Capture sin borde amarillo y sin cursor.
MinVersion=10.0.19041
; La GPL no pide aceptarla: se instala como LICENSE.txt, sin página que obligue a leerla.
; El idioma del instalador es el de Windows, sin preguntarlo.
ShowLanguageDialog=auto
SetupIconFile=midulive.ico
UninstallDisplayIcon={app}\midulive.exe
UninstallDisplayName=Midulive
OutputDir={#Root}\dist
OutputBaseFilename=Midulive-{#AppVersion}-windows-x64-setup
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
; Si la app está abierta, el instalador la cierra.
CloseApplications=yes
RestartApplications=no

[Languages]
Name: "es"; MessagesFile: "compiler:Languages\Spanish.isl"
Name: "en"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#Root}\target\release\midulive.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Root}\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion
Source: "{#Root}\NOTICE.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Root}\TRADEMARKS.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Root}\THIRD_PARTY_LICENSES.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Midulive"; Filename: "{app}\midulive.exe"
Name: "{autodesktop}\Midulive"; Filename: "{app}\midulive.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\midulive.exe"; Description: "{cm:LaunchProgram,Midulive}"; Flags: nowait postinstall skipifsilent

; Lo que la app deja en %LOCALAPPDATA% y se puede regenerar: registro, datos de
; las páginas web (WebView2) y descargas de actualizaciones.
[UninstallDelete]
Type: filesandordirs; Name: "{localappdata}\Midulive\Logs"
Type: filesandordirs; Name: "{localappdata}\Midulive\WebView2"
Type: filesandordirs; Name: "{localappdata}\Midulive\Update"
Type: dirifempty; Name: "{localappdata}\Midulive"

[CustomMessages]
es.DeleteSettings=¿Borrar también tu configuración (escenas, destinos y claves guardadas)?%n%nSi vas a reinstalar Midulive, elige «No» para conservarla.
en.DeleteSettings=Also delete your settings (scenes, destinations and saved keys)?%n%nIf you plan to reinstall Midulive, choose "No" to keep them.

[Code]
// La configuración (%APPDATA%\Midulive) se conserva salvo que se pida
// borrarla; al desinstalar en silencio (actualizaciones, scripts) no se pregunta.
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if (CurUninstallStep = usPostUninstall) and (not UninstallSilent) then
    if MsgBox(CustomMessage('DeleteSettings'), mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES then
      DelTree(ExpandConstant('{userappdata}\Midulive'), True, True, True);
end;
