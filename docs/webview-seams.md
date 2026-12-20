# Web view seams: acceptance checks

These are the places where mdmail's message web view does not behave like the toolkit's own
content. They are the checks for the composition work (Windows: WebView2 composition controller
in a DirectComposition tree; macOS: the WKWebView as a layer; Linux: WPE off-screen rendering or a
Wayland subsurface). Run them on each OS in the demo build (`MDMAIL_PROFILE=<test profile>`
`MDMAIL_AUTOMATION=1` `MDMAIL_DEMO=mockups-html`; on Windows `C:\Users\<user>\Desktop\mdmail-preview\mdmail-demo.cmd`).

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

## Windows: the pages as composition layers (branch `feat/reader-layers`)

The reader's page, the conversation cards' pages and the Files preview are WebView2 composition
controllers in the toolkit's layers (`src/ui/webview/win_layer.rs`, `src/ui/window/layers.rs`;
toolkit `feature = "layers"`, pull requests 348 and 350). Each page is put in the frame after the
content and before toasts, the tooltip, dialogs and menus (`Cx::place_layer`, its ground the
page's own background as the shell posts it with `ready:`), so those draw over the live page. The
window hands the page the pointer (`SendMouseInput`) where nothing of its own lies over it. The
windowed view (wry), its parking, stills and priming stay for the fallback: `MDMAIL_WEBVIEW=windowed`,
a screen reader running at start or later (S9), or a layer or controller that fails
(`win_layer::give_up`). macOS and Linux are unchanged.

`tools/flicker/layers_check.py EXE OUT` runs the demo in the background, drives it over the
automation channel and CDP, and reads the window as the system composes it (Windows Graphics
Capture). Run 2026-12-10, Windows 11 26300, one 3440x1440 monitor at 100 %, RTX 4070 Ti SUPER,
dark theme in debug and release builds, light theme once in release (every check but S3's edge
check, which reads light icons on the dark toolbar, passed). Pictures: `review/img/reader-layers/`.

| # | Windows, layers | How it was checked |
|---|---|---|
| S1 | pass | A list row's menu, the page's own menu (a right-click sent into the page), the palette and a toast over the digest: the probe says the page stays `Shown`, no still, no cover capture for the whole run; the composed pictures show each over the live page (`s1-*.png`). The account menu over a PDF preview too. Open/close flashes were not measured frame by frame with `flicker.py`'s analyzer. |
| S2 | pass | With the row menu open, moves sent beside the menu reach the page (a listener in the message frame counts them) and the page runs 70+ animation frames in half a second. |
| S3 | partly | The page painted magenta, the window resized in 49 steps of 9 x 5 px: in no composed frame does the page draw past its slot's edge. In about half the frames the page's edge is one step ahead of the window's own pixels (the toolbar), although the host committed the whole frame with 48 of the 49 steps (`s3-*.png`): a toolkit question (below). While a page grows, its own ground (its background colour) shows at the new edge until WebView2 has drawn the new size. Divider drag, maximise and snap were not run. |
| S4 | pass (dark) | The first HTML message after start, seven messages in a row (HTML and plain): no composed frame with a light block in the slot. The controller's background is set before it exists (controller options). PDF preview pictured (`s4-files-pdf.png`). |
| S5 | pass | A conversation card's page scrolled: every page slot stays inside the reader's view (probe) and the picture shows it cut at the view's edge. No slot meets a rounded corner in the current layout, so no corner mask is drawn. |
| S6 | partly | A click in the page is the page's (probe). The keyboard (F6, Escape, Ctrl shortcuts through `AcceleratorKeyPressed`, Tab, Ctrl+C) needs a window in front and was not run: the background test window never takes the keyboard. Code: the same accelerator handler as the windowed view, `MoveFocus(PROGRAMMATIC)` on a press, the controller's keyboard window registered with `register_focus_child`: the one window that appears with that controller's make (waited for with the messages pumped; measured: there at once), never claimed later, so a page never takes another page's window. Touch and pen are not forwarded with `SendPointerInput` (the host's events carry none; `App::raw` would need a pointer-info builder): what Windows turns into mouse input reaches the page as the mouse does. |
| S7 | pass | A wheel notch over the page scrolls it (a listener counts the wheel event; `scrollY` 0 -> 83). The wheel is sent as `WHEEL_DELTA` a notch, as a windowed page got it; a conversation page passes it on as before (`wheel:dy`), at the page's speed, not the list's. |
| S8 | not run | One monitor at 100 %. On a scale change the page's rasterization scale follows the window's (`SetRasterizationScale`, bounds in raw pixels). |
| S9 | fallback | WebView2's `AutomationProvider` cannot be put into the window's AccessKit tree (no API for a foreign UIA fragment). While a screen reader runs (`SPI_GETSCREENREADER`, read at start, when the window gains the keyboard and every 2 s while the pages are layers, since the toolkit passes no `WM_SETTINGCHANGE` on) the pages are windowed, as before; `MDMAIL_WEBVIEW=layers` keeps the layers whatever runs. The windowed path was run with `MDMAIL_WEBVIEW=windowed`: pages park and show stills as before. |
| S10 | pass | Debug build: cold (first HTML message after start, the WebView2 made then) 395-501 ms to revealed over four runs, warm 220-274 ms; the windowed view in the same build (`MDMAIL_WEBVIEW=windowed`, one run) 744 ms cold, 255 ms warm. Release build: cold 224-254 ms, warm 24-33 ms (two runs, light and dark). |

Also checked: `layers give-up` (the fallback in the middle of a session, as after a failed layer or a screen reader starting): with the layers' WebView2 environment alive, a conversation's card page, the reader's page and a new Files preview all come back as windowed views and show their mail (wry's second environment on the same folder and options is accepted; pictures `fallback-*.png`). And `layers rebuild` (the automation's way to the host's lost-device path,
`Event::LayersRebuilt`): the page attaches to the new target and shows again in its slot.

Release 0.11 review (branch `fix/release-0.11-review`):

- The pointer among the pages is `layer_input::Route` (unit-tested on every system). A press the
  window takes (no page under it, or a popup open) keeps the pointer the window's until its
  buttons are up, so a list or conversation scrollbar thumb, the list/reader divider, the
  assistant's edge or a selection of the window's text dragged over a page goes on and the page
  sees no move, wheel or leave. A press the window loses (`PressLost`) ends in the page with a
  button-up far outside it (`layer_input::AWAY`): a link held while switching windows is not
  followed. The rest of a double click whose first press closed a popup is dropped (no lone
  double click selects a word in the page). While a popup or a dialog is open the wheel is the window's (a move beside an open
  menu still reaches the page, as the window's own content still follows it there: S2), even
  with a press held in a page; that press, released while the popup is open, ends outside the
  page as a lost one does (no click under the popup).
- A popup, a menu, the palette or a dialog that opens while a page has the keyboard takes the
  keyboard back to the window, and gives it back when they are gone if the same page still shows
  and the window's focus is where it was (`window/page_keys.rs`). Windows only; never in the
  background automation window, so it was not run end to end (the keyboard needs a window in front).
- A fallback (`layers give-up`) replays the open message's conversation mode and scroll to its
  new page, and an open Files preview (a PDF's bytes taken back from the old page, or a document)
  starts again in the windowed page made in its place.
- Checked in the background demo with `layers` (pointer injected over the automation channel,
  the page read over CDP): a drag from the list over the message (no move reaches the page; after
  the release the page gets the pointer again); the wheel beside an open row menu (none reaches
  the page); a press on a link, then `press-lost` (the button-up arrives, the link is not
  followed; a whole click still follows it); a conversation whose open message is a tall HTML page,
  scrolled, then `give-up` (the windowed page follows the conversation's scroll again; without the
  replay it stays at the top); a PDF open in Files, then `give-up` (the preview starts again,
  windowed, with no error).

Toolkit questions found here: no `layer_capabilities` (the fallback goes by `create_layer` and the
controller failing); no `layer_at` (the window keeps the last frame's popups, toasts and tooltip
to decide which points are a page's); `place_layer` takes no corner radius; no way to attach a
foreign UIA provider to the AccessKit tree; no cursor but the toolkit's set (a page's own CSS
cursor shows as the arrow); and S3's one-step lead of the layer over the window's pixels during a
stepped resize.
