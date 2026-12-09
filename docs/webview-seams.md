# Web view seams: acceptance checks

These are the places where mdmail's message web view does not behave like the toolkit's own
content. They are the checks for the composition work (Windows: WebView2 composition controller
in a DirectComposition tree; macOS: the WKWebView as a layer; Linux: WPE off-screen rendering or a
Wayland subsurface). Run them on each OS in the demo build (`MDMAIL_PROFILE=<test profile>`
`MDMAIL_AUTOMATION=1` `MDMAIL_DEMO=mockups-html`; on Windows `C:\Users\kaank\Desktop\mdmail-preview\mdmail-demo.cmd`).

How it works today (`src/ui/webview.rs`): the view is a child window placed every frame. When a
popup covers it, the view is *parked* (moved off screen) and a captured still (`capture_child`,
plus `prime` on Windows) stands in for it until the popup closes.

| # | Seam | Repro | Pass when |
|---|------|-------|-----------|
| S1 | Overlay order | Open an HTML message (demo row 2, the digest). Right-click a list row next to it so the context menu overlaps the reader; open the folder `⋯` menu; hover a toolbar button whose tooltip falls over the reader; Ctrl+K palette; a toast. | Each overlay draws above the live page, with no parking, no still and no flash of an old menu or a blank page (v32-flicker) when it opens or closes. |
| S2 | Live page under a popup | With a menu open over the reader, the page keeps running (an animated GIF moves, a hover highlight still tracks). | No frozen still; the whole view is never hidden because a popup covers a few pixels of it. |
| S3 | Resize lag | Drag the window's edge and the reader/list divider quickly; maximise and restore; snap to half screen. | The page's edges move in the same frame as the toolkit's; no gap, overdraw or stale strip along any edge. |
| S4 | White flash | Dark theme. Open several HTML messages in a row, then a plain one, then a file preview (Files › a PDF or picture). Also the first message after starting the app. | No white or light frame at any point, including the first creation of the view. |
| S5 | Clipping and corners | Scroll a conversation (thread view) so a message's web view goes partly under the sticky header and off the bottom; check the reader card's rounded corners. | The page is clipped to the toolkit's clip rect and corner radius; nothing draws over the header or outside the card. |
| S6 | Focus and keys | Click into the page, then press j/k, Delete, Ctrl+K, F6, Escape, Alt+Left; Tab out and back in; select text and Ctrl+C. | Every app shortcut works without the page's key-forwarding script; F6/Tab move focus in and out cleanly; the caret and selection behave as in a native view. |
| S7 | Wheel and scroll chaining | In a conversation, wheel over a message (the page passes the wheel to the reader today, `wheel:dy`); inner scrolling areas (a wide table, a code block). | Wheel scrolls the conversation smoothly at the same speed as elsewhere; inner areas scroll first, then chain. |
| S8 | DPI | Move the window between a 100% and a 150% (or 200%) monitor; change scaling while open. | Page text stays crisp and the view's bounds match the slot exactly after the move. |
| S9 | Accessibility basics | Narrator / VoiceOver / Orca reaches the message text from the reader. | The page's text is reachable in the window's tree (not a separate top-level island). |
| S10 | Startup cost | Time from first click on an HTML message to its text showing, cold and warm. | Cold no worse than today; warm under one frame of extra delay. |

Report each check per OS as pass/fail, with a screenshot or frame capture for S1, S3 and S4.
