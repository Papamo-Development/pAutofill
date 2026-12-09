; The pAutofill for Windows installer, for Inno Setup 6.
;   iscc /DVersion=0.1.0 /DBinary=..\..\..\target\release\pautofill.exe desktop\packaging\windows\pautofill.iss
; package.ps1 runs this with the right values. Installs for the current user only, so it
; needs no administrator rights, like the Mac app dragged into Applications.

#ifndef Version
  #error Pass /DVersion=x.y.z
#endif
#ifndef Binary
  #define Binary "..\..\..\target\release\pautofill.exe"
#endif

[Setup]
AppId={{6F1E0A57-4C8B-4D2E-9A3D-2B7F1C5E8D41}
AppName=pAutofill
AppVersion={#Version}
AppVerName=pAutofill {#Version}
AppPublisher=Papamo Software
AppPublisherURL=https://papamo.dev/autofill
AppSupportURL=https://github.com/Papamo-Development/pAutofill
DefaultDirName={localappdata}\Programs\pAutofill
DisableDirPage=yes
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.17763
OutputDir=..\..\..\target\release
OutputBaseFilename=pAutofill-{#Version}-windows-x64-setup
SetupIconFile=..\..\..\target\release\pautofill.ico
UninstallDisplayIcon={app}\pautofill.exe
UninstallDisplayName=pAutofill
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
; A running pAutofill holds its own file; the installer asks it to close first.
CloseApplications=yes
RestartApplications=no

[Tasks]
Name: "login"; Description: "Start pAutofill when I sign in, so the shortcut always works"

[Files]
Source: "{#Binary}"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{userprograms}\pAutofill"; Filename: "{app}\pautofill.exe"

[Registry]
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; \
  ValueName: "pAutofill"; ValueData: """{app}\pautofill.exe"" --background"; \
  Flags: uninsdeletevalue; Tasks: login

[Run]
Filename: "{app}\pautofill.exe"; Description: "Open pAutofill"; Flags: nowait postinstall skipifsilent
; An update runs this installer silently from pAutofill itself, which passes /launch= with
; how to open the new version: in the background, or with Settings when asked for.
Filename: "{app}\pautofill.exe"; Parameters: "{param:launch|--background}"; Flags: nowait; Check: WizardSilent

[UninstallRun]
Filename: "{sys}\taskkill.exe"; Parameters: "/im pautofill.exe /f"; Flags: runhidden; \
  RunOnceId: "StopPautofill"
