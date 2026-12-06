# macOS and Linux port

macOS (Apple Silicon) and Linux (x86_64) use the toolkit's updater for writable app bundles and AppImages. Debian packages and other copies offer a download link. The macOS DMG is for manual installation. Its ad-hoc-signed app may require **Privacy & Security → Open Anyway** on first launch.

The macOS bundle accepts `mailto:`, `webcal:`, `webcals:`, and `.ics` through Launch Services. Settings can make the bundle the default for mail and calendar links. Start at login writes a per-user LaunchAgent with the existing start-hidden flag. macOS notifications use UserNotifications with the system notification sound and carry the profile and action into the existing mail and reminder queue. The Dock tile shows the same unread count as the tray.

macOS and Linux use process-lifetime locks for profile ownership and system DNS for SRV and TXT. The macOS reader's external image requests use CFNetwork proxy settings and PAC resolution, matching the Windows call site.

macOS embeds WKWebView in the reader, expanded conversation cards, and HTML and PDF file previews. WebKit uses nonpersistent website data stores. Preview bytes stay in memory and closing a Files preview drops its store and document. When a menu, modal or scrim covers a native child, the child parks offscreen and the host draws a snapshot or placeholder.

## Later lanes and desktop verification

- Add native children for HTML mail and PDF previews on Linux when the toolkit's X11 backend is available. Linux currently uses text rendering.
- Verify WKWebView keyboard focus, PDF rendering and scrolling, link routing, and overlay placement on a Mac desktop.
- Add native macOS attachment quarantine.
- Verify default-handler confirmation, login and start-hidden, notification buttons and reminders, Dock badges, proxy/PAC environments, Finder drops, Keychain access after bundle replacement, and AppImage updates on interactive desktops.
