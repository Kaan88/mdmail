# macOS and Linux port

## Status

Done and merged to `main` (CI is green on Windows, macOS and Linux):

- Builds and packaging: macOS Apple Silicon `.app` (ad-hoc signed) as ZIP and DMG, Linux x86_64 AppImage and `.deb`, with toolkit update manifests in releases (see [RELEASING.md](RELEASING.md)). CI keeps test DMG, app ZIP and AppImage builds for 14 days.
- Platform basics: macOS Keychain and Linux Secret Service, per-OS paths, open and file dialogs, profile locks, single-instance hand-off, system DNS for SRV and TXT, proxy for reader images on macOS.
- macOS desktop: Launch Services for `mailto:`, `webcal:`, `webcals:` and `.ics`, default-handler setting, login LaunchAgent, notifications with actions, Dock badge.
- HTML mail, conversation cards and HTML and PDF previews: WKWebView on macOS, WebKitGTK 4.1 on Linux, with the Linux text-reader fallback when WebKitGTK is missing.
- Self-update on macOS (app bundle) and Linux (AppImage) through the toolkit updater, saving drafts before quit. Windows keeps Hub, `hub.txt` and Setup.
- Device sync ([SYNC.md](SYNC.md)) uses the OS secret store for its passphrase on all three systems.

Remaining: the checks on real desktops and native quarantine, listed at the end.

## Behaviour

macOS (Apple Silicon) and Linux (x86_64) use the toolkit's updater for writable app bundles and AppImages. Debian packages and other copies offer a download link. The macOS DMG is for manual installation. Its ad-hoc-signed app may require **Privacy & Security → Open Anyway** on first launch.

The macOS bundle accepts `mailto:`, `webcal:`, `webcals:`, and `.ics` through Launch Services. Settings can make the bundle the default for mail and calendar links. Start at login writes a per-user LaunchAgent with the existing start-hidden flag. macOS notifications use UserNotifications with the system notification sound and carry the profile and action into the existing mail and reminder queue. The Dock tile shows the same unread count as the tray.

macOS and Linux use process-lifetime locks for profile ownership and system DNS for SRV and TXT. The macOS reader's external image requests use CFNetwork proxy settings and PAC resolution, matching the Windows call site.

macOS embeds WKWebView in the reader, expanded conversation cards, and HTML and PDF file previews. WebKit uses nonpersistent website data stores. Preview bytes stay in memory and closing a Files preview drops its store and document. When a menu, modal or scrim covers a native child, the child parks offscreen and the host draws a snapshot or placeholder.

On macOS, only children intersecting a painted overlay are parked. A modal scrim covers the whole window. The title row reserves the space occupied by AppKit's window buttons, and the menu bar uses an 18-point template envelope with an unread dot. Notification authorization and submission failures are recorded in `~/Library/Application Support/mdmail/notifications.log` without message content. Check System Settings → Notifications → mdmail if the log shows authorization was denied.

Linux uses WebKitGTK 4.1 with a private, nonpersistent store for HTML mail, expanded conversation cards, and Files previews. The GTK host uses X11, including XWayland on a Wayland desktop. If the X11 display cannot connect, or an explicit backend choice such as `GDK_BACKEND=wayland` selects a different route, mdmail uses its native text reader. The Files viewer shows PDFs inline when the system WebKitGTK advertises support and offers Download otherwise.

The Linux AppImage can start in text mode without WebKitGTK. Its executable loads the optional web engine in-process, so the updater can still identify the running AppImage in either mode. For embedded previews, install the system GTK 3 and WebKitGTK 4.1 runtimes, including WebKit's subprocesses and sandbox helpers. Debian and Ubuntu provide `libgtk-3-0` (or `libgtk-3-0t64`) and `libwebkit2gtk-4.1-0`. Fedora provides `webkit2gtk4.1`. The Debian package declares its runtime dependencies. System packaging supplies WebKit updates for both formats. GTK selects X11 inside mdmail, so launched programs inherit the user's backend settings.

## Remaining: real-device checks and later work

Not yet done (CI smoke tests run, but these need an interactive desktop):

- Verify WebKitGTK focus and shortcuts, link and remote-content handling, overlay placement and fractional scaling on interactive X11 and XWayland desktops.
- Verify WKWebView keyboard focus, PDF rendering and scrolling, link routing, and overlay placement on a Mac desktop.
- Add native macOS attachment quarantine.
- Verify default-handler confirmation, login and start-hidden, notification buttons and reminders, Dock badges, proxy/PAC environments, Finder drops, Keychain access after bundle replacement, and AppImage updates on interactive desktops.
