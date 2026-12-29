# mockshot: the mockup gate (fix-plan WP0)

Renders a mockup, captures mdmail's demo in the same state, and checks the probes in
`docs/mockups/probes/<screen>.toml` on both pictures.

    python tools/mockshot/mockshot.py mail-3pane settings-shell
    python tools/mockshot/mockshot.py --all
    python tools/mockshot/mockshot.py --no-app mail-3pane     # check the probes on the mock only
    python tools/mockshot/mockshot.py --check-only mail-3pane # re-check the PNGs already written

Needs Python 3.11+, Pillow, websockets, Chrome, and a release build (`--exe`, default
`$CARGO_TARGET_DIR/release/mdmail.exe`). Output goes to `target/mockshot/` (`--out`):
`<screen>-mock.png`, `-app.png`, `-diff.png`, `-composite.png` (mock | app | diff, probe marks
on the app) and `report.md` (removed at the start of each run). Exit code 1 when any probe fails,
a probe fails on the mock, a screen has no probes, a step answers `error`/`usage`/`no ...`/`timeout`,
the screenshot fails, the window differs from the configured size or scale 1 (never rescaled), or mdmail came to the front.

The app runs with `MDMAIL_AUTOMATION=1 MDMAIL_DEMO=1` (`MDMAIL_DEMO=mockups`, the mockups' own senders, folders, tags and open message, for the screens whose mock is `mail-*`; a probe file can say `demo = "1"` or `"mockups"`) on profile `mockshot`, port 8893
(`--port`; when taken, the next free port: the tool connects only once Windows' TCP table shows its own child
listening, so it never drives or quits another app), on a fresh profile per screen, with APPDATA, LOCALAPPDATA, TEMP and the WebView2 folder under `--out/runtime`: never
the real profile. It starts with SW_SHOWNOACTIVATE and is a background window; a watcher logs
any moment it owns the foreground window, with the command then running ("came to the front"
in the report). Chrome and the app are tied to a job object, so a killed run leaves neither behind. Each screen gets a fresh process: `resize 1280 800`, `theme`, then `steps`.
Use `--private-desktop` to start and verify both headless Chrome and mdmail on unswitched private Windows desktops.

## Probe files

    mock = "mail-3pane"          # docs/mockups/<mock>.html
    theme = "dark"               # the mock's theme, the app's theme and the token set
    size = [1280, 800]           # optional logical window size, default 1280 × 800
    compact = "reader"          # optional data-compact attribute for responsive mockups
    steps = ["open 0"]           # automation commands; "sleep N" waits

    [[probe]]
    id = "A1.page-left"   pkg = "A1"
    kind = "color"        at = [700, 600]   token = "--page"   tol = 3

Colours are a `token` (resolved from the rendered mockup for that theme, `tokens.json`) or a
`hex`. Kinds:

- `color` / `not-color`: the pixel at `at`, ±`tol` per channel.
- `edge`: along `axis` from `from` to `to` on `line` (or across `band = [a, b]`), the first
  position with ink (more than `delta`, default 24, off `bg` or the first pixel), or with
  `token`/`hex` the first pixel of that colour (±`ctol`). Pass when within `expect` ±`tol`.
- `pitch`: median distance between ink-run starts along the axis (row pitch).
- `span`: length of the run of the colour at `at` (or `token`) along the axis (heights, widths);
  `scan = [a, b]` takes the longest run with `at` moved across a..b.
- `ink-height`: height of the ink in `rect` (text size by cap height).
- `ink-width`: width of the ink in `rect`.
- `absent` / `present`: count of pixels of a colour in `rect`, `max` / `min`. `absent` also takes
  `darker_than = "#hex"`, or `saturated = N` (chroma) with `min_run` (rows with a coloured run: tiles,
  not subpixel text fringes).

`on_mock = { rect = [...] }` overrides keys on the mock only (a mock with several states side by side).
Files whose steps cannot reach the state yet say `steps unverified` at the top.

A probe that fails on the mock is reported as a bad probe: fix the probe, not the app. The demo
text differs from the mock's, so geometry and colour decide, not content.

For a startup layout capture, seed the test profile's `shell.json` before launching
and set `MDMAIL_STARTUP_SHOT` to a PNG path inside `MDMAIL_SHOTS_DIR`. In background
automation mode this writes the first complete frame.
