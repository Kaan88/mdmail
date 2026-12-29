; Inno Setup script for mdmail (Windows x64). Per user: no elevation, nothing outside
; %LOCALAPPDATA% and HKCU. House style of the Hub apps (Hub's packaging/windows/hub.iss), and the
; contract in Hub's docs/COMPLIANCE.md: stable AppId, silent install exits 0 with no window, the
; installer waits for a running mdmail to close and never ends it, DisplayVersion is the version.
;
; Build (what CI and the release do; see packaging/inno/README.md):
;   ISCC.exe /DAppVersion=1.2.0 [/DExeSource=C:\path\mdmail.exe] [/O<output dir>] mdmail.iss
; AppVersion is the release version without the leading v: 1.2.0 or 1.2.0-beta.1.
;
; Does NOT register file associations, mailto: or start at login: the app does that itself, when
; the user asks (src/desktop.rs, src/mailto.rs, src/protocol_links.rs). The only registry value it writes besides the
; uninstall key is the toast app id the MSI also wrote (src/platform/win.rs APP_ID), so
; notifications carry mdmail's name and icon. It does remove those app-written entries on
; uninstall (see [Registry]).
;
; The notification icon is a small PNG next to the exe (NotifyIcon), never the exe itself. Windows'
; notification host (ShellExperienceHost) reads the whole IconUri file into memory twice for every
; notification and does not free it: with the 52 MiB exe registered it grew by about 104 MiB per
; notification (16 GiB in three days on Windows 11 build 26300). The exe does not even show as the
; icon. So the file must stay a small PNG (src/packaging_tests.rs caps it at 16 KiB).
;
; It never ends a mdmail process: the app can need up to 15 s to write the open draft when it
; quits, and a force-kill would lose it. Instead setup asks mdmail to quit and waits, and gives
; up with a message when mdmail is still running (see Stopmdmail below). The ask is a quit
; signal: every mdmail creates the named event Local\mdmail.Quit.<pid> (src/platform/win.rs
; quit_event_name) and quits the way its tray's Quit item does (saving an open draft) when the
; event is set. That works for a mdmail hidden in the tray, where closing the window does not
; quit. A mdmail older than that has no event: it gets the window-close request instead.
;
; The app was called Barbican before v25: same AppId, so this installs over a Barbican install
; (in its old folder, Programs\Barbican, which Inno keeps for an existing install). A running
; barbican.exe is asked to quit the same way (event Local\Barbican.Quit.<pid>), barbican.exe and
; its shortcuts are deleted ([InstallDelete]) and the registry entries Barbican wrote are removed
; after the install (CurStepChanged).

#ifndef AppVersion
  #define AppVersion "0.0.0-dev"
#endif
#define Dash Pos("-", AppVersion)
#if Dash > 0
  #define NumVer Copy(AppVersion, 1, Dash - 1)
#else
  #define NumVer AppVersion
#endif
#ifndef ExeSource
  #define ExeSource "..\..\target\release\mdmail.exe"
#endif
; The Servo message engine (docs/SERVO-READER-PLAN.md): a folder holding mdmail_servo.dll and the
; two ANGLE DLLs, installed next to the exe. Without it (a local build) the installer has none, and
; mdmail's pages are the system's (WebView2) whatever the setting says.
#ifndef ServoSource
  #define ServoSource ""
#endif
#define AppName "mdmail"
#define AppExe "mdmail.exe"
#define ToastId "mdmail.Mail"
; the notification icon (see the header): installed next to the exe from the 64 px brand icon
#define NotifyIcon "notification-icon.png"
#define NotifyIconSource "..\icons\mdmail-64.png"
#if FileSize(SourcePath + NotifyIconSource) < 0
  #pragma error "The notification icon " + SourcePath + NotifyIconSource + " is missing"
#elif FileSize(SourcePath + NotifyIconSource) > 16384
  #pragma error "The notification icon " + SourcePath + NotifyIconSource + " must stay a PNG of at most 16 KiB: Windows keeps two copies per notification"
#endif
; the exe before the rename (see the header)
#define OldExe "barbican.exe"
; The license page and the installed copy: the repository's LICENSE (AGPL-3.0-only).
#define LicenseSource ""
#if FileExists(SourcePath + "..\..\LICENSE")
  #define LicenseSource "..\..\LICENSE"
#elif FileExists(SourcePath + "..\..\LICENSE.txt")
  #define LicenseSource "..\..\LICENSE.txt"
#endif

[Setup]
; The uninstall key is {ACE04D99-4564-4E70-9A43-FE47A6A0E3B5}_is1 (Hub's catalog names it). Never change the AppId.
AppId={{ACE04D99-4564-4E70-9A43-FE47A6A0E3B5}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher=Kaan88
AppPublisherURL=https://github.com/Kaan88/mdmail
; Two setups at once (Hub, a double-clicked download and mdmail's updater) would write the same
; files: the second one waits for the first. The Global\ name also covers two users' sessions.
SetupMutex=mdmailSetup,Global\mdmailSetup
VersionInfoVersion={#NumVer}.0
VersionInfoProductName={#AppName}
VersionInfoDescription=mdmail setup
DefaultDirName={localappdata}\Programs\{#AppName}
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.17763
SetupIconFile=..\icons\mdmail.ico
UninstallDisplayIcon={app}\{#AppExe}
UninstallDisplayName={#AppName}
; mdmail can sit in the tray with no visible window, which Restart Manager cannot always close:
; [Code] stops it too (Hub never ends a process, so the installer must).
CloseApplications=yes
CloseApplicationsFilter={#AppExe},{#OldExe}
RestartApplications=no
OutputDir=..\..\dist
OutputBaseFilename=mdmail-Setup-{#AppVersion}
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
#if LicenseSource != ""
LicenseFile={#LicenseSource}
#endif

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; GroupDescription: "Shortcuts:"; Flags: unchecked

[Files]
Source: "{#ExeSource}"; DestDir: "{app}"; Flags: ignoreversion
; the updater reads this to know which installer owns the files (src/updater.rs detect_kind)
Source: "install-kind"; DestDir: "{app}"; Flags: ignoreversion
; the toast app id's icon (IconUri in [Registry]); the uninstaller deletes it with the program
Source: "{#NotifyIconSource}"; DestDir: "{app}"; DestName: "{#NotifyIcon}"; Flags: ignoreversion
#if ServoSource != ""
Source: "{#ServoSource}\mdmail_servo.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#ServoSource}\libEGL.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#ServoSource}\libGLESv2.dll"; DestDir: "{app}"; Flags: ignoreversion
#endif
#if LicenseSource != ""
Source: "{#LicenseSource}"; DestDir: "{app}"; Flags: ignoreversion
#endif

[InstallDelete]
Type: files; Name: "{app}\{#OldExe}"
Type: files; Name: "{autoprograms}\Barbican.lnk"
Type: files; Name: "{autodesktop}\Barbican.lnk"

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#AppExe}"; Comment: "Mail, calendar and contacts"; AppUserModelID: "{#ToastId}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExe}"; AppUserModelID: "{#ToastId}"; Tasks: desktopicon

[Registry]
Root: HKCU; Subkey: "Software\Classes\AppUserModelId\{#ToastId}"; ValueType: string; ValueName: "DisplayName"; ValueData: "{#AppName}"; Flags: uninsdeletekey
; IconUri is written on every install, so an update over a version that registered the exe as the
; icon replaces that value with the PNG. The uninsdeletekey above removes it with the key.
Root: HKCU; Subkey: "Software\Classes\AppUserModelId\{#ToastId}"; ValueType: string; ValueName: "IconUri"; ValueData: "{app}\{#NotifyIcon}"
; The entries mdmail itself writes when the user turns them on, deleted with the program so none
; of them can point at an exe that is no longer there. Nothing is created here (ValueType none,
; dontcreatekey): only the uninstaller acts on these lines.
;   start at login: HKCU ...\CurrentVersion\Run value "mdmail"
;     (src/platform/win.rs RUN_KEY, src/platform/mod.rs autostart_plan)
;   mailto: registration: Software\Classes\mdmail.Url.mailto (src/mailto.rs PROG_ID),
;     Software\Clients\Mail\mdmail and the Software\RegisteredApplications value "mdmail"
;     (src/mailto.rs windows_plan / windows_unplan)
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: none; ValueName: "mdmail"; Flags: uninsdeletevalue dontcreatekey
Root: HKCU; Subkey: "Software\Classes\mdmail.Url.mailto"; ValueType: none; Flags: uninsdeletekey dontcreatekey
Root: HKCU; Subkey: "Software\Clients\Mail\mdmail"; ValueType: none; Flags: uninsdeletekey dontcreatekey
Root: HKCU; Subkey: "Software\RegisteredApplications"; ValueType: none; ValueName: "mdmail"; Flags: uninsdeletevalue dontcreatekey
Root: HKCU; Subkey: "Software\Classes\mdmail.Url.webcal"; ValueType: none; Flags: uninsdeletekey dontcreatekey
Root: HKCU; Subkey: "Software\Classes\mdmail.File.Calendar"; ValueType: none; Flags: uninsdeletekey dontcreatekey
Root: HKCU; Subkey: "Software\mdmail\Calendar"; ValueType: none; Flags: uninsdeletekeyifempty dontcreatekey
Root: HKCU; Subkey: "Software\mdmail\Calendar\Capabilities"; ValueType: none; Flags: uninsdeletekey dontcreatekey
Root: HKCU; Subkey: "Software\RegisteredApplications"; ValueType: none; ValueName: "mdmail Calendar"; Flags: uninsdeletevalue dontcreatekey

[Run]
; Skipped by a silent setup (Hub, or mdmail's own updater, which starts the new exe itself).
Filename: "{app}\{#AppExe}"; Description: "Start mdmail"; Flags: nowait postinstall skipifsilent

[Code]
// PowerShell treats the typographic single quotes U+2018, U+2019, U+201A and U+201B as quote
// characters too, so a path containing one (a profile folder named O'Brien, with a curly quote)
// would end the '...' literal early and the rest of it would run as commands. This doubles every
// character PowerShell reads as a single quote; the ASCII ' is doubled by the caller. #$XXXX
// literals, not the characters themselves: this script stays plain ASCII (no BOM needed), and the
// literal is a full UTF-16 character in the Unicode compiler. Not Chr: it takes a Byte in Pascal
// Script, so Chr($2018) would be cut to $18.
procedure PsQuotePath(var S: String);
begin
  StringChangeEx(S, #$2018, #$2018#$2018, True);
  StringChangeEx(S, #$2019, #$2019#$2019, True);
  StringChangeEx(S, #$201A, #$201A#$201A, True);
  StringChangeEx(S, #$201B, #$201B#$201B, True);
end;

// Ask this install's mdmail to quit and wait until the process is gone. First the quit signal:
// the named event Local\mdmail.Quit.<pid> is opened and set (the app then quits like the tray's
// Quit item, src/desktop.rs). The PID is an integer from Get-Process, so splicing it into the name
// cannot inject anything. An older mdmail has no such event (OpenExisting throws); it is asked
// to close its window instead, which quits it unless closeToTray only hides the window.
// mdmail writes the open draft when it quits (up to 15 s, src/desktop.rs quit_saving_draft).
// It is never force-killed: a kill would lose the draft. After 30 s of polling this returns a
// message and the caller stops the install (or the uninstall) instead of going on.
// Only the exe in {app} is asked: another copy, such as a development build, is left alone.
// PowerShell: the full path, not PATH, so a stray powershell.exe earlier on PATH cannot run.
// Returns '' when the way is clear, or the message to show and stop for.
function Stopmdmail(): String;
var
  Exe, OldExe, Script, Ps: String;
  Code: Integer;
begin
  Result := '';
  Exe := ExpandConstant('{app}\{#AppExe}');
  OldExe := ExpandConstant('{app}\{#OldExe}');
  if (not FileExists(Exe)) and (not FileExists(OldExe)) then Exit;
  StringChangeEx(Exe, '''', '''''', True);
  PsQuotePath(Exe);
  StringChangeEx(OldExe, '''', '''''', True);
  PsQuotePath(OldExe);
  // 60 x 500 ms = 30 s. 0: gone; 3: still running; anything else: could not tell.
  // $q maps each exe to its quit event prefix: mdmail.exe Local\mdmail.Quit.<pid>, and the
  // barbican.exe of an install from before the rename Local\Barbican.Quit.<pid>.
  Script :=
    '$ErrorActionPreference = ''SilentlyContinue''; ' +
    '$q = @{ (''' + Exe + ''') = ''Local\mdmail.Quit.''; (''' + OldExe + ''') = ''Local\Barbican.Quit.'' }; ' +
    'function Find-App { Get-Process -Name mdmail, barbican | Where-Object { $q.ContainsKey([string]$_.Path) } }; ' +
    'if (-not (Find-App)) { exit 0 }; ' +
    'Find-App | ForEach-Object { ' +
      '$pr = $_; try { [void][System.Threading.EventWaitHandle]::OpenExisting($q[[string]$pr.Path] + $pr.Id).Set() } ' +
      'catch { [void]$pr.CloseMainWindow() } }; ' +
    'for ($i = 0; $i -lt 60; $i++) { ' +
      'Start-Sleep -Milliseconds 500; ' +
      'if (-not (Find-App)) { exit 0 } }; ' +
    'exit 3';
  Ps := ExpandConstant('{sys}\WindowsPowerShell\v1.0\powershell.exe');
  if not Exec(Ps, '-NoProfile -NonInteractive -ExecutionPolicy Bypass -WindowStyle Hidden -Command "' + Script + '"',
    '', SW_HIDE, ewWaitUntilTerminated, Code) then begin
    // PowerShell would not start, so nothing was asked and nothing was waited for. The app holds
    // its own mutex for as long as it runs (src/platform/win.rs first_instance), which answers the
    // one question left: is mdmail running? No mutex, nothing holds {app} open: go on.
    Log('Could not start ' + Ps + '; checking the app mutex instead.');
    if CheckForMutexes('Local\mdmail.Instance,Local\Barbican.Instance') then
      Result := 'Setup could not ask mdmail to close, and mdmail is running, so this program is' + #13#10 +
        'in use. Close mdmail (right-click its tray icon and choose Quit), then start again.';
    Exit;
  end;
  if Code = 0 then Exit;
  Log('mdmail is still running after 30 s (exit code ' + IntToStr(Code) + '); not ending it.');
  Result := 'mdmail is still running, so setup stopped instead of ending it and losing an open' + #13#10 +
    'mail draft. Close mdmail (right-click its tray icon and choose Quit), then start again.';
end;

// After an install over Barbican (the name before the rename): remove the registry entries it
// wrote, which point at the barbican.exe [InstallDelete] removed: start at login, the mailto:
// registration and the toast app id. The user turns the first two on again in mdmail's settings.
procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssPostInstall then begin
    RegDeleteValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', 'Barbican');
    RegDeleteKeyIncludingSubkeys(HKCU, 'Software\Classes\Barbican.Url.mailto');
    RegDeleteKeyIncludingSubkeys(HKCU, 'Software\Clients\Mail\Barbican');
    RegDeleteValue(HKCU, 'Software\RegisteredApplications', 'Barbican');
    RegDeleteKeyIncludingSubkeys(HKCU, 'Software\Classes\AppUserModelId\Barbican.Mail');
  end;
end;

// A non-empty string stops setup before it touches any file; a silent setup exits non-zero with no
// window. Either way mdmail keeps running, with the draft it saved.
function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  Result := Stopmdmail();
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Msg: String;
begin
  if CurUninstallStep = usUninstall then begin
    Msg := Stopmdmail();
    if Msg <> '' then begin
      // Abort in usUninstall stops Uninstall, as Abort in Setup's PrepareToInstall stops Setup.
      if not UninstallSilent then MsgBox(Msg, mbError, MB_OK);
      Abort;
    end;
  end;
end;
