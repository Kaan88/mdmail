# Releasing mdmail

A release needs the owner's approval. Installed copies follow stable releases; a pre-release only has its own GitHub page.

## Steps

`X.Y.Z` is the new version.

1. Check that `main` is green on Windows, Linux and macOS, Servo included. The Release workflow does not run every check that CI
   runs on `main`.
2. In `CHANGELOG.md` add `## X.Y.Z — <date>`, or rename "Unreleased" to it. The first line of text becomes the short note in `hub.txt`. The
   whole entry must fit in 64 KiB. Check it:

   ```powershell
   pwsh -NoProfile -File tools/changelog-notes.ps1 -Version X.Y.Z
   ```

3. Push that commit to `main`, then tag it:

   ```powershell
   git tag -a vX.Y.Z -m "mdmail X.Y.Z"
   git push origin refs/tags/vX.Y.Z
   ```

4. **The tag publishes by itself** once Windows, Linux and macOS have all passed. If a job fails by chance or gets no runner, run
   the failed job again on the same tag. That also publishes when it passes.
5. Check the result (below).

The version comes from the tag. `version` in `Cargo.toml` is not used for releases.

## What the workflow makes

`.github/workflows/release.yml` checks the changelog, builds and tests on the three systems, then makes a draft with every file,
reads `hub.txt` and both update manifests back, and publishes. It is marked "latest" only when it is the highest stable version.

| System | Files | Used for |
|---|---|---|
| Windows | `mdmail-Setup-<v>.exe`, `mdmail-<v>-windows-x86_64.zip` | setup: install and update; ZIP: portable |
| Linux | `mdmail-<v>-linux-x86_64.AppImage`, a `.deb` | AppImage: install and update; `.deb`: by hand |
| macOS | `mdmail-<v>-macos-aarch64.zip`, `.dmg` | ZIP: update; DMG: install |
| All | `hub.txt`, `mdmail-update.txt`, `mdmail-update-macos.txt`, `release-notes-<v>.md`, `SHA256SUMS` | update information, notes, checksums |

- **`hub.txt` must stay, with this name and format.** Every Windows mdmail since 0.5.0 reads it to find updates. It is named after
  Hub, a retired launcher.
- `mdmail-update.txt` (Linux) and `mdmail-update-macos.txt` come from `packaging/write-desktop-manifests.sh`, which refuses a package
  over 128 MiB, the toolkit's limit.
- Nothing is signed by a certificate authority. The Windows updater compares size and SHA-256 with `hub.txt`; the macOS app is
  signed ad hoc.
- The MSI is built only when the repository variable `BUILD_MSI` is `true`.

## The Servo library

It is built once for each change, not for each release. `servo-engine-build.yml` builds and tests it without a cache on every push to
`main` that changes `engines/servo`, and keeps it for 90 days under the hash of that folder. A release takes the library with its own
hash, only from that workflow on `main` (`tools/find-servo-engine.sh`). Without one it builds the library itself, about 50 minutes
longer on Windows and macOS. To force a new build, run the workflow by hand on `main`.

## After publishing

- The run succeeded, and GitHub's latest release is the new one with all files of the table.
- Every file matches `SHA256SUMS`, and the version, size and checksum in `hub.txt` and both manifests match the files.
- `https://github.com/Kaan88/mdmail/releases/latest/download/hub.txt` names the new version.
- On an installed copy, **Settings > About & updates > Check now** offers the update.
