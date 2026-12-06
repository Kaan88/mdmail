# macOS and Linux port

macOS (Apple Silicon) and Linux (x86_64) use the toolkit's updater for writable app bundles and AppImages. Debian packages and other copies offer a download link. The macOS DMG is for manual installation. Its ad-hoc-signed app may require **Privacy & Security → Open Anyway** on first launch.

## Later lanes

- Add HTML mail and PDF previews when the toolkit can host native children on macOS and Linux. The text reader is available today.
- Add the macOS bundle declarations for `mailto:`, `webcal:`, `webcals:`, and `.ics` files together with the Launch Services event handlers that route them into the mail and calendar queue.
- Add macOS login items, Dock badge and native attachment quarantine.
- Add CFNetwork proxy/PAC support and cross-platform SRV/TXT DNS discovery.
- Test Keychain access after ad-hoc bundle replacement, notification actions, Finder drops, and AppImage updates on interactive desktops.
