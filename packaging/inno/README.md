# Windows installer (Inno Setup)

`mdmail.iss` builds `mdmail-Setup-<version>.exe`, which people download and mdmail's own updater runs. The MSI (`wix/`) is on hold: CI and the
release build it only when the repository variable `BUILD_MSI` is `true`.

## Build it

Needs [Inno Setup](https://jrsoftware.org/isinfo.php) 6 or 7 and a release build:

```powershell
cargo build --release
pwsh tools/build-inno.ps1 -Version 0.1.0          # dist\mdmail-Setup-0.1.0.exe
```

`-Version` has no `v`. `-Exe` names another `mdmail.exe`; any file will do to check that the script compiles. `-Servo <folder>` adds the Servo
library and its two ANGLE files. CI compiles the script on every push, and the release builds it from the tag. It is not signed with a
certificate.

## What it does

- Installs for the user only, without administrator rights, to `%LOCALAPPDATA%\Programs\mdmail`, x64. **Never change the AppId**
  (`{ACE04D99-4564-4E70-9A43-FE47A6A0E3B5}`).
- Adds a Start menu shortcut, an optional desktop shortcut and an entry in the list of installed apps.
- Registers the notification id `mdmail.Mail`. Its icon is `notification-icon.png`, **never the exe**: Windows reads the whole icon file into
  memory twice for each notification and keeps it. `src/packaging_tests.rs` keeps the picture at 16 KiB or less.
- Writes `install-kind` (`inno`) beside the program, so the updater knows who owns the files.
- **Upgrades in place.** mdmail may sit in the tray and needs up to 15 s to save a draft, so setup asks it to close, waits up to 30 s and never
  ends it. If mdmail still runs, setup stops and changes nothing. Only the copy in the install folder is asked. If PowerShell cannot start,
  the app's mutex (`Local\mdmail.Instance`) answers in its place.
- The install path reaches PowerShell with every kind of single quote doubled, so a folder like `O'Brien` cannot end the text early.
- Only one setup runs at a time (`Global\mdmailSetup`).
- `/VERYSILENT /SUPPRESSMSGBOXES /NORESTART` shows nothing, starts nothing and exits 0.
- **Uninstalling** also removes what mdmail registered for itself: start at login, the `mailto:`, `webcal:` and `.ics` registrations and the notification id. Mail data
  and settings stay.

mdmail registers links, calendar files and start at login itself, when the user asks (`src/desktop.rs`, `src/mailto.rs`,
`src/protocol_links.rs`).

## Updates

A copy with the `inno` marker reads `hub.txt` from the latest release, downloads the setup it names, and checks its size and SHA-256, once
after the download and again before it runs. When the user agrees, a hidden PowerShell helper (`INNO_SCRIPT` in `src/updater.rs`) waits for
mdmail to exit, runs the setup silently with `/CLOSEAPPLICATIONS`, and starts mdmail again. If mdmail is still there after 120 s, nothing is
installed, so a draft being saved is not lost.

`tools/write-hub-txt.ps1` writes `hub.txt` and `tools/verify-hub-txt.ps1` checks it. The notes come from `CHANGELOG.md`.
