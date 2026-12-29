# macOS and Linux

What differs from Windows, and what nobody has checked on a real desktop yet. Packages and updates are described in
[RELEASING.md](RELEASING.md).

## Both

- Updates run through the toolkit's updater for a writable app bundle or AppImage. A `.deb` and other copies offer a download link.
- One instance per profile, by a lock held as long as the program runs. SRV and TXT records come from the system's DNS.
- The composer stays in the main window; a window of its own is Windows only.
- Device sync keeps its passphrase in the Keychain or the Secret Service ([SYNC.md](SYNC.md)).
- Without Servo, a menu or dialog over a message page parks the page and shows a still picture
  ([webview-seams.md](webview-seams.md)).

## macOS (Apple silicon)

- **First start:** the app is signed ad hoc, not notarised, so it may need **Privacy & Security > Open Anyway**.
- **Links:** Launch Services opens `mailto:`, `webcal:`, `webcals:` and `.ics`. Settings can make mdmail the default.
- **Start at login** writes a LaunchAgent for the user.
- **Notifications** carry actions and the profile. Failures are logged without message content in
  `~/Library/Application Support/mdmail/notifications.log`. The Dock shows the unread count.
- **Pages** use WKWebView with a store that is never written to disk. Remote pictures follow the system proxy and PAC settings.
- **Saved attachments** get the quarantine mark (`platform::mark_from_internet`).

## Linux (x86-64)

- **Pages** use WebKitGTK 4.1 with a private store, on X11 or XWayland. Without WebKitGTK or an X11 display, for example with
  `GDK_BACKEND=wayland`, mdmail shows messages as text.
- **AppImage:** it starts without WebKitGTK. For full messages install the system's GTK 3 and WebKitGTK 4.1: `libgtk-3-0` (or
  `libgtk-3-0t64`) and `libwebkit2gtk-4.1-0` on Debian and Ubuntu, `webkit2gtk4.1` on Fedora. The `.deb` asks for its own
  dependencies.
- **PDFs** show inline when the installed WebKitGTK can, else mdmail offers the download.
- `mailto:` registration exists but was never tried [G-007].

## Not checked on a real desktop

CI runs smoke tests only.

- **Linux:** focus and shortcuts in a page, links and remote content, overlays, fractional scaling, on X11 and XWayland.
- **macOS:** focus and shortcuts in a page, PDF scrolling, links, overlays, and that a saved attachment really gets the quarantine
  question.
- **Both:** becoming the default app, start at login, notification buttons, reminders, Dock badge, proxies, dropping files from the
  file manager, Keychain access after an update, and an AppImage update from start to end.
