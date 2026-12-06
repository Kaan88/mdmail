# macOS and Linux port

macOS (Apple Silicon) and Linux (x86_64) use the toolkit's updater for writable app bundles and AppImages. Debian packages and other copies offer a download link. The macOS DMG is for manual installation. Its ad-hoc-signed app may require **Privacy & Security → Open Anyway** on first launch.

## Later lanes

- Add HTML mail and PDF previews when the toolkit can host native children on macOS and Linux. The text reader is available today.
- Connect macOS Launch Services URL and file events to the existing mail and calendar queue. The bundle declares the schemes and `.ics` type.
- Add macOS login items, Dock badge and native attachment quarantine.
- Add CFNetwork proxy/PAC support and cross-platform SRV/TXT DNS discovery.
- Test Keychain access after ad-hoc bundle replacement, notification actions, Finder drops, and AppImage updates on interactive desktops.
