# Windows installer (Inno Setup)

`mdmail.iss` builds `mdmail-Setup-<version>.exe`, the installer Hub and mdmail's own updater
use. The MSI (`wix/`) is on hold: CI and the release build it only when the repository variable
`BUILD_MSI` is `true`.

## Build it

Needs [Inno Setup](https://jrsoftware.org/isinfo.php) 6 or 7 and a release build:

```powershell
cargo build --release
pwsh tools/build-inno.ps1 -Version 0.1.0          # dist\mdmail-Setup-0.1.0.exe
```

`-Version` is the release version without the `v` (`1.2.0`, `1.2.0-beta.1`). `-Exe` names another
`mdmail.exe`; a stand-in file is enough to check that the script compiles. Straight with ISCC:
`ISCC.exe /DAppVersion=0.1.0 packaging\inno\mdmail.iss`. CI compiles it on every push; the release
workflow builds it from the tag and signs it when the Authenticode secrets are set.

## What it does

- Per user: no administrator rights, installs to `%LOCALAPPDATA%\Programs\mdmail`, x64 only.
- Start menu shortcut, optional desktop shortcut, an entry in Windows' list of installed apps
  (uninstall key `{ACE04D99-4564-4E70-9A43-FE47A6A0E3B5}_is1`, never change the AppId).
- Registers the toast app id `mdmail.Mail` under HKCU (what the MSI did) so notifications carry
  mdmail's name and icon. The icon (`IconUri`) is `notification-icon.png`, installed next to the
  exe from `packaging/icons/mdmail-64.png`, never the exe: Windows' notification host
  (ShellExperienceHost) reads the whole icon file into memory twice for every notification and
  keeps it, so the 52 MiB exe cost about 104 MiB per notification. Every install writes `IconUri`
  again, so an update replaces an exe value left by an older version. `src/packaging_tests.rs`
  keeps the icon a PNG of at most 16 KiB.
- Writes `install-kind` (`inno`) next to `mdmail.exe`, so the updater knows this installer owns
  the files.
- Installing over an older version upgrades in place, keeping the folder. mdmail may sit in the
  tray with no window and needs up to 15 s to write an open draft when it quits, so the installer
  asks it to close and polls for up to 30 s; it never ends the process. Still running after that,
  setup stops with a message asking you to close mdmail first (a silent setup exits non-zero,
  a silent uninstall fails the same way), and nothing is installed or removed. Only the exe in the
  install folder is asked: another copy, such as a development build, is left alone. If PowerShell
  cannot be started at all, the same question is answered by the app's own mutex
  (`Local\mdmail.Instance`, `src/platform/win.rs`): no mutex, no running mdmail, setup goes on.
- The path handed to PowerShell can contain a quote character (a profile folder named `O'Brien`
  or a curly-quote variant): every character PowerShell reads as a single quote is doubled, so the
  path cannot end the string early and become commands.
- Two setups cannot run at once (`SetupMutex`, `Global\mdmailSetup`).
- Uninstalling removes the registry entries mdmail wrote for itself: the `Run` value `mdmail`
  (start at login), the `mailto:` registration (`Software\Classes\mdmail.Url.mailto`,
  `Software\Clients\Mail\mdmail`, `Software\RegisteredApplications` value `mdmail`) and the
  toast app id. The `[Registry]` entries that only clean up have `ValueType: none` and
  `dontcreatekey`, so setup creates nothing there; only the uninstaller acts on them.
- A silent install (`/VERYSILENT /SUPPRESSMSGBOXES /NORESTART`) shows nothing, starts nothing and
  exits 0. Interactive installs offer "Start mdmail" at the end.
- A license page appears only when the repository has a `LICENSE` (or `LICENSE.txt`) file at its
  root; there is none today, so there is no page. Choosing a license is the owner's decision.

## What it does not do

No file associations, no `mailto:` registration, no start at login: mdmail does those itself when
the user asks (`src/desktop.rs`, `src/mailto.rs`). Nothing system-wide. Uninstalling leaves the
user's mail data and settings (`%APPDATA%`, `%LOCALAPPDATA%\mdmail` data) alone.

## Updates

`mdmail-Setup-<version>.exe` is an asset of each release and of the signed update manifest
(`windows-x86_64-inno`, `src/release_manifest.rs`). An install with the `inno` marker downloads the
setup, checks its SHA-256 against the signed manifest, and when the user says so runs a hidden
PowerShell helper (`INNO_SCRIPT` in `src/updater.rs`): it waits for mdmail to exit, runs the setup
silently with `/CLOSEAPPLICATIONS`, and starts mdmail again. It never ends mdmail itself: after
120 s the app is still there, the helper exits 1 and nothing is installed, so a draft being saved
is not lost (same for the on-hold MSI helper).

Hub (`Kaan88/mdhub`) reads `hub.txt` from the latest release: see
`tools/write-hub-txt.ps1`, `tools/verify-hub-txt.ps1` and Hub's `docs/COMPLIANCE.md`. Release notes
come from `CHANGELOG.md` (`tools/changelog-notes.ps1`).
