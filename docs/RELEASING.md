# Releasing mdmail 0.5.0

Hub and the in-app updater use the same public GitHub release and per-user Windows
installer. The in-app updater follows stable releases. Pre-releases stay on their
own GitHub release pages.

1. Add a `## 0.5.0` entry to `CHANGELOG.md` with the release highlights. The complete
   entry must fit within 64 KiB of UTF-8. Hub uses the first text line as its short
   note. Check the entry before committing it to the release commit.

   ```powershell
   pwsh -NoProfile -File tools/changelog-notes.ps1 -Version 0.5.0
   ```

2. From that commit on `main`, create and push the stable tag. The Release workflow
   takes the executable version from the tag, uploads the draft's assets, checks the
   uploaded `hub.txt`, and publishes the release.

   ```powershell
   git tag -a v0.5.0 -m "mdmail 0.5.0"
   git push origin refs/tags/v0.5.0
   ```

## What the Release workflow produces

The `Release` workflow (`.github/workflows/release.yml`) first checks the tag has a
`CHANGELOG.md` entry, then builds and tests on Windows x64, Ubuntu 22.04 x64 and an
Apple Silicon runner. The `publish` job collects every artifact, writes the notes,
`hub.txt`, the desktop update manifests and `SHA256SUMS`, creates a draft release with
all of `dist/*`, checks `hub.txt` and both manifests by downloading them again, and
only then publishes. A stable release is marked latest only when it is the highest
stable tag.

The Servo engine library (`engines/servo`) is built once per change, not on every
release. `Servo engine build` (`.github/workflows/servo-engine-build.yml`) builds and
tests it from scratch, without any Actions cache, on each push to `main` that changes
`engines/servo`, and keeps it for 90 days as `servo-engine-v1-<system>-<tree hash>`.
Each release job takes the engine whose name carries its own checkout's
`git rev-parse HEAD:engines/servo`, and only from a push or manual run of that workflow
on `main` (`tools/find-servo-engine.sh`). When there is none (the engine changed and its
build has not finished, or it expired), the release job builds and tests the engine
itself, which adds about 50 minutes on Windows and macOS. mdmail's own tests with
`servo-reader` run in every release against the engine it ships. To build a fresh engine
for an unchanged `engines/servo` (a new Rust or runner image), run the workflow by hand
on `main`, or change `SERVO_ENGINE_ARTIFACT` in both workflows.

| Platform | Assets | Used for |
| --- | --- | --- |
| Windows | `mdmail-Setup-<v>.exe`, `mdmail-<v>-windows-x86_64.zip` (the MSI only with `vars.BUILD_MSI`) | Hub, the in-app updater, manual install |
| Linux | `mdmail-<v>-linux-x86_64.AppImage`, the `.deb` from cargo-deb | AppImage self-update and manual install; the `.deb` is manual install |
| macOS | `mdmail-<v>-macos-aarch64.zip` (ditto ZIP with one ad-hoc-signed `mdmail.app`), `mdmail-<v>-macos-aarch64.dmg` | ZIP for self-update; DMG for manual install |
| All | `hub.txt`, `mdmail-update.txt`, `mdmail-update-macos.txt`, `release-notes-<v>.md`, `SHA256SUMS` | Hub, the toolkit updater, notes, checksums |

The update manifests come from `packaging/write-desktop-manifests.sh`. Each is a
small `key: value` file with `manifest: 1`, `version`, and `<platform>.asset`,
`.url`, `.sha256` and `.size` for the release download:

- `mdmail-update.txt` (the Linux manifest, found by the toolkit under the base name)
  describes the AppImage as `linux-x86_64`.
- `mdmail-update-macos.txt` describes the app ZIP as `macos-aarch64`.

The script refuses a package over 128 MiB, the toolkit's limit. Windows keeps
`hub.txt` and the Inno installer as before. The macOS app is ad-hoc signed only (no
Developer ID, no notarisation), so the first launch on a Mac needs **System
Settings → Privacy & Security → Open Anyway**.

The `hub.txt` and SHA-256 rules for Hub apply to the Windows files only. Everything
in `dist/` is uploaded, so macOS and Linux files appear next to them.

CI builds on pushes and pull requests keep the macOS DMG, the macOS app ZIP and the Linux
AppImage as workflow artifacts for 14 days (`.github/workflows/ci.yml`). They are test
builds and never a release.

## Verify after publishing

- Confirm the Release run succeeded and GitHub's latest release contains
  `hub.txt`, `mdmail-Setup-0.5.0.exe`, the portable ZIP, `SHA256SUMS`, and
  `release-notes-0.5.0.md`, plus the AppImage, `.deb`, macOS ZIP and DMG, and
  `mdmail-update.txt` and `mdmail-update-macos.txt`. Check that the latest `hub.txt`
  downloads publicly.
- Confirm Hub shows version `0.5.0` and its notes. Hub can cache release
  information for up to six hours. For an upgrade from `0.2.1`, use the tray
  icon's **Quit** once before starting Setup from Hub. Check that mdmail retains
  its data and that Hub and the installed executable both show `0.5.0`.
- On the next newer stable release, use **Settings → About → Check now** in the
  default profile of an Inno install and verify the in-app update separately.
  The updater uses GitHub HTTPS and compares the installer size and SHA-256 with
  `hub.txt` before staging and again before setup.

The D-007 Hub stand-down rule is pending. Hub and the in-app updater can both
offer updates. The Windows setup mutex guards concurrent installer launches.
[Hub compliance contract](https://github.com/Kaan88/mdhub/blob/main/docs/COMPLIANCE.md)
