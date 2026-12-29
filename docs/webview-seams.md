# Web view seams

The places where a message page can behave differently from the rest of the window. Use these checks after any change to the
page's hosting. The numbers are cited in the code.

## How pages are shown

- **Windows, WebView2:** composition layers in the toolkit's window (`src/ui/webview/win_layer.rs`,
  `src/ui/window/layers.rs`). Menus, dialogs and tooltips draw over the live page, and the window passes the pointer on where
  nothing of its own lies above.
- **Windows fallback:** a child window, used with `MDMAIL_WEBVIEW=windowed`, while a screen reader runs (S9), or when a layer
  fails. It is moved off screen while a popup covers it, and a still picture takes its place.
- **macOS and Linux, system engine:** a child view, parked and replaced by a still in the same way.
- **Servo, all systems:** a layer ([SERVO-READER-PLAN.md](SERVO-READER-PLAN.md)).

## Checks

Run them in the demo: `MDMAIL_PROFILE=<test profile>`, `MDMAIL_AUTOMATION=1`, `MDMAIL_DEMO=mockups-html`. On Windows
`tools/flicker/layers_check.py EXE OUT` drives most of them in the background.

| # | Seam | Passes when | Windows layers, 2026-12-10 |
|---|---|---|---|
| S1 | A menu, tooltip, palette or toast over the page | it draws above the live page, without a flash | pass |
| S2 | The page under a popup | it keeps running and is not frozen | pass |
| S3 | Resizing the window or a divider | the page's edge moves in the same frame | partly: the page can be one step ahead; divider, maximise and snap not run |
| S4 | White flash in the dark theme | no light frame, also for the first message after a start | pass |
| S5 | Scrolling a conversation | the page is cut at the reader's edge and draws over nothing | pass |
| S6 | Focus and keys | every shortcut works from inside the page; Tab and F6 move in and out | partly: the keyboard needs a window in front, so it was not run |
| S7 | Wheel | inner areas scroll first, then the conversation, at the usual speed | pass |
| S8 | Another display scale | text stays sharp and the page fits its place | not run, one monitor |
| S9 | Screen reader | the message text is reachable from the window | falls back to the windowed page |
| S10 | Time to show a message | no slower than the windowed page | pass: 224–254 ms cold, 24–33 ms warm (release build) |

Report each as pass or fail for each system, with a capture for S1, S3 and S4.

## Rules the layers follow

- **A press belongs to one side until it ends** (`layer_input::Route`). One that starts in the window stays there, so dragging a
  scrollbar over a page does not reach it. One the window loses ends far outside the page, so no link is followed.
- While a popup or dialog is open, the wheel is the window's.
- A popup that opens over a page with the keyboard takes it, and gives it back if the same page still shows
  (`window/page_keys.rs`).
- `layers give-up` and `layers rebuild` in the automation channel test the fallback and a lost graphics device. Both must
  restore the open message, its scroll position and an open preview.

## Limits in the toolkit

No rounded corners on a layer; no way to put a foreign accessibility tree into the window's, which causes S9; the page's own
mouse pointer shows as an arrow; and the one-step lead in S3.
