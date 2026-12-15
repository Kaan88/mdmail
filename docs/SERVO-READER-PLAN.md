# Servo as an opt-in reader engine: plan

Status: being built for 0.16.0 on branch `claude/servo-reader-pn17ii` (see "Progress" at the
end). Follows the spike in `spikes/servo-reader` (pull request 72, GAPS.md "Servo reader
experiment").

## Changes made while building

Three things changed from the plan below once the work started. Where the rest of this document
disagrees, these win.

1. **Servo is an engine library, not a dependency of mdmail.** Servo 0.9's mozjs pins
   `icu_capi =2.1.2` (so `icu_* ~2.1`), and the toolkit pins `icu_properties =2.4.0`; cargo allows
   one `icu_collections` 2.x in a build, so the two cannot be resolved together. The engine is the
   crate `engines/servo` (`mdmail_servo`, a `cdylib` with its own workspace and lockfile, like
   the spike), with a small C interface (`engines/servo/src/abi.rs`, shared by both sides). mdmail
   with the feature `servo-reader` loads it at run time when the setting is on, and checks its
   interface version; without the library, or with a wrong one, the reader stays on the system
   engine. This also keeps mdmail.exe at its size (the library is the 100 MB), keeps Servo's
   updates from ever fighting mdmail's dependencies, and leaves room to move the engine into its
   own process later behind the same interface.
2. **The shell stays.** Servo loads the same shell page (`mailview::shell_html`) and each message
   still goes into its sandboxed `srcdoc` frame, so the shell's script does on Servo what it does
   elsewhere: measuring, revealing with the fade, search highlights, Copy code buttons, the link
   tip and risky links, keys, the wheel in a conversation, the body menu. The one thing Servo
   lacks is `window.ipc`: the engine defines it (a queue, `window.ipc.postMessage`) and drains it
   after each turn of Servo's event loop, so every message reaches the same `receive_page` as on
   WebView2. The table below that maps each piece to Rust is replaced by this.
3. **The page is a composition layer.** On Windows the toolkit's layer takes a composition swap
   chain on the host's own D3D11 device (`LayerTarget::device`, `SetContent`): each new Servo
   frame is read back and uploaded into it. So a Servo page is a layer like WebView2's
   (`win_layer.rs`): the window's pointer routing, popups over the page, holding and placing all
   work as they do, and the system engine's windowed fallback is untouched. On Linux a layer
   takes pixels (`LayerPixels`), which makes the later Linux step small.

## Goal and limits

Add Servo (crates.io `servo`, pinned) as a second engine for the reader's message pages and the
conversation cards, chosen by a setting. The system engines stay the default everywhere:
WebView2 on Windows, WKWebView on macOS, WebKitGTK on Linux. Windows comes first; macOS and Linux
are later steps. The Files preview (PDF, pictures, Office documents) stays on the system engine:
Servo has no PDF viewer.

Accepted costs: a bigger Windows build (about 100 MB more for the exe), a 20 to 25 minute
Windows CI build, and some breakage when the pinned Servo is updated.

## What the spike settled

- `servo = "=0.9.0"` builds as a plain dependency with features `aws-lc-rs`, `bundled`,
  `harfrust`, `js_jit` and `no-wgl` (ANGLE). `js_jit` must stay on: it is what makes mozjs come
  as a prebuilt library; without it SpiderMonkey builds from source and needs MozTools on
  Windows. On GitHub's Windows runner the build needs `AWS_LC_SYS_PREBUILT_NASM=1` and
  `BINDGEN_EXTRA_CLANG_ARGS=-D_ALLOW_COMPILER_AND_STL_VERSION_MISMATCH` (the runner's libclang is
  older than the VS 2026 STL wants), and a target folder named `target`.
- The reader's page (`page()` in `src/main.rs`) renders as is: 31 mails, light and dark, no
  crash or console error; the dark script ran in every recoloured mail. About 40 ms a mail on
  Linux, about 50 ms light and 60 ms dark on the Windows runner.
- Two things need handling, both done in the spike:
  1. `<td align=center>` does not centre a nested table. The rule
     `td[align="center" i],th[align="center" i]{text-align:-webkit-center}` in the page fixes it.
  2. Remote content past the CSP: see "Remote content" below.
- Memory is not a leak. Over 2480 different mails in one view, Servo's own memory report stays at
  126 MiB (JS 123, layout 2) and the live heap at 201 to 210 MiB. Resident memory rises from 432
  to 475 MiB, more slowly the longer it runs (4960 mails: 481 MiB), because the allocator keeps
  freed memory. A new view per mail and dark mode look the same
  (`spikes/servo-reader/results/memory-long.txt`).
- Size: the spike's Windows viewer exe is 112 MB (Servo, winit, mail-parser), plus ANGLE's
  `libEGL.dll` (52 KB) and `libGLESv2.dll` (6.9 MB). mdmail.exe is 53 MB today.

## How the reader's pieces map over

Today each engine shows the shell page (`mailview::shell_page`), and each message goes into a
sandboxed `srcdoc` frame. The shell script measures, reveals, forwards keys and the wheel, and
reports links and copy-code clicks through `window.ipc` (`WebEvent` in `src/ui/webview.rs`).
Servo has no `window.ipc`, but the embedder owns more of the view: it feeds Servo every input
event, approves every load and can run script in the page whatever its CSP. So the Servo path
drops the shell and the frame and does that work from Rust.

| Reader piece | System engines today | Servo path |
|---|---|---|
| Page document | `page()` in a `srcdoc` frame of the shell | The same `page()`, loaded as the top document from `http://mdmail.invalid/show/<seq>`, served from memory by `load_web_resource` (nothing written to disk) |
| Sandbox | Frame `sandbox`, scripts only by CSP hash | No frame. The CSP hash still admits only our dark and accessibility scripts; navigation is refused except to our own pages |
| Dark mode | `email_dark.js` by CSP hash | Unchanged, checked in the spike |
| Accessibility colours | `a11y` `mail_script` by CSP hash | Unchanged (same mechanism; not tried in the spike) |
| `cid:` pictures | Inlined as `data:` URIs (`inline_cid_images`) | Unchanged |
| Remote pictures off | `blocked_images` placeholders, CSP `img-src data:` | The same, plus `quiet_remote` and the embedder hook (below) |
| "Show images" | Re-show with the images CSP | The same, and the hook lets http(s) through for that show only |
| Height, `ready:`, `revealed:` | Shell script posts | `evaluate_javascript` after `LoadStatus::Complete`, again after the dark pass and when a new frame follows a layout change (debounced) |
| Links | Shell click handler, `link:`, `riskylink:` | `request_navigation` and the request for a new window are refused and their address goes to `link_action`; the link's text for `link_warning` is read with `evaluate_javascript` at the click point |
| Keys | Page script posts `key:`; accelerators from WebView2 | The key event is ours before Servo sees it: `accel_key` and `page_key` run on it, and only keys the page needs are forwarded |
| Wheel and scroll | Page posts `wheel:` | Ours: the reader scrolls and tells Servo its offset (`at(y)`); the page's inner scrolling areas get the wheel first through Servo's own input |
| Context menu (`body_menu`) | Shell posts the hit | Right-click is ours; `evaluate_javascript` with `elementFromPoint` gives the link, picture or selection |
| Copy | WebView2's own | Ctrl+C reads `getSelection().toString()` and the toolkit puts it on the clipboard (Servo's `clipboard` feature stays off) |
| Copy-code buttons | Shell script, `code:` | An injected script queues clicks in `window.__mdmail_out`; the embedder drains it after each input event |
| Conversation cards | One view per card (`create_card`) | One Servo `WebView` per card on the same `Servo` instance |
| Files preview | `create_file` | Stays on the system engine |
| Screen readers (seam S9) | WebView2's tree | Not reachable in Servo 0.9 that we know of: the reader uses the system engine while a screen reader runs, as the layers do today |
| Printing | System engine | Stays on the system engine |

## Remote content

Servo 0.9's speculative parser (`script/dom/servoparser/prefetch.rs`) starts after the first
`</script>`. It fetches `<img src>`, `<link href>` and `<script src>` with a copy of the
document's policy container taken when the parser was created, before the CSP from a `<meta>` or a
response header is in it. So those requests are never checked against the CSP. A page with any
script before the mail content is affected: ours in dark mode, or a mail's own `<script>` (the CSP
stops it from running, but its end tag still starts the prefetcher). Serving the CSP as a response
header does not help (tried).

The Servo path blocks remote content in two layers:

1. **Markup:** `quiet_remote` (in the spike's `page.rs`, to move next to `blocked_images` in
   `src/mailview.rs`). With remote content off, an `<img>` whose `src` is not a `data:` URI keeps
   it as `data-blocked-src` and gets the placeholder, and every `<link href>` and `<script src>`
   is moved aside. It finds tags the way the HTML tokenizer does, and it works by allowlist (only
   `data:` pictures stay), so an entity-encoded address goes aside too.
2. **Embedder:** `load_web_resource` refuses every http(s) request while the show's remote content
   is off. The hook sees even requests that the CSP already blocked, so it is a complete second
   layer.

The CSP stays as a third check for everything else, such as CSS backgrounds and fonts, which go
through the normal loader and are checked.

`spikes/servo-reader/results/csp-check.sh` shows the gap and the fix with a local server and the
hook switched off for it. Without `quiet_remote`, 3 to 5 requests reach the server; with it, none,
in light mode, in dark mode and inside a sandboxed frame. The upstream bug can be reported with
`spikes/servo-reader/results/repro/csp-prefetch-after-script.html`. That would be a public post, so
it waits for your word. If an update fixes the prefetcher, `quiet_remote` can stay anyway as a
cheap first layer.

## Steps

Sizes are rough working hours for one person, including the checks.

1. **Build switch (S, 3 h).** A cargo feature `servo-reader` with a Windows-only optional
   dependency `servo = { version = "=0.9.0", default-features = false, features = ["aws-lc-rs",
   "bundled", "harfrust", "js_jit", "no-wgl"] }`. The feature also brings `servo-base` and
   `rustls` at the same pins. At start, install the aws-lc-rs crypto provider (Servo expects the
   embedder to do it). A build script, or the release step, copies `libEGL.dll` and
   `libGLESv2.dll` next to the exe. Default builds do not get the feature, so local and CI builds
   on other systems are unchanged.
2. **Engine core (L, 10 to 14 h).** `src/ui/webview/servo.rs` with one `Servo` per process and a
   `ServoWeb` that has the methods the window calls on `MailWeb` (`create`, `create_card`, `show`,
   `reshow`, `show_under`, `reveal`, `blank`, `set_background`, `place`, `put`, `focus`, `script`,
   `capture`, `forget` and the rest), so `window.rs` and `files_preview.rs` keep calling one type.
   Servo's event-loop waker posts to the UI thread (`post::hop`) to call `spin_event_loop`.
   Preferences: no disk cache (`network_http_disk_cache` empty), no proxy unless mdmail uses one,
   `js_disable_jit` on, since only our two small scripts run, which narrows what a hostile mail can
   reach. Rendering, first version: an offscreen GL context through ANGLE, read back on each new
   frame into a bitmap that the reader draws in the page's slot, as stills are drawn today
   (`prime_show`). The page's viewport is the visible part of the slot, so a read-back stays the
   size of what is on screen.
3. **Page delivery and navigation (M, 4 to 6 h).** Serve each show from memory at
   `http://mdmail.invalid/show/<seq>` with the CSP as both header and `<meta>`. Refuse every other
   main-frame navigation and pass its address to `link_action`. Refuse new-window requests the same
   way. Add the centring rule to `page()` on this path.
4. **Remote content (S, 3 h).** Move `quiet_remote` into `src/mailview.rs` with its tests. Run it
   on the Servo path when remote content is off, and add the hook's per-show flag. Port
   `csp-check.sh` to a test that runs the Servo build against a local server in CI.
5. **Events (M, 8 to 10 h).** Height, ready and revealed, links and risky links, keys, wheel and
   scroll chaining, context menu hits, copy, and copy-code, as in the table. Each one maps onto an
   existing `WebEvent`, so the window's handling stays as it is.
6. **Cards (S to M, 4 h).** One `WebView` per card on the shared `Servo`. Measure the cost of a
   view with 20 cards open; the spike measured only one view at a time.
7. **Setting and fallback (S, 3 h).** Settings, Reader: "Message engine: System (default) / Servo
   (experimental)". `MDMAIL_WEBVIEW=servo` for testing. Fall back to the system engine for the rest
   of the run when Servo cannot start (no GL through ANGLE), and for the view when a page crashes
   (`notify_crashed`). The system engine is also used while a screen reader runs.
8. **Checks (M, 6 h).** The seams in `docs/webview-seams.md` (S1 to S10) on Windows with the
   Servo setting. A corpus render job in CI: the spike's harness over the corpus, light and dark,
   compared with stored renders by pixel difference, so a Servo update shows what moved. A memory
   soak (`--unique --repeat 80 --report 310`) that fails if Servo's own count grows.
9. **Release (S, 3 h).** In `.github/workflows/release.yml`'s Windows job: `--features
   servo-reader`, the two environment variables, the target folder name, and the two ANGLE DLLs in
   the Inno installer and the portable zip (`tools/build-inno.ps1`). Read Hub's COMPLIANCE.md
   first, because the installer and the zip change. Expected size: the exe from 53 MB to about
   150 MB, and the zip from 21 MB to about 60 MB (estimates from the spike's exe). The build
   downloads mozjs's prebuilt library from GitHub; set `MOZJS_ARCHIVE` to a cached copy so a
   release does not depend on that download.
10. **Composition (L, later, 10 h or more).** Replace the read-back with a shared D3D texture
    from ANGLE into the page's composition layer (`win_layer.rs`), like WebView2's. Only worth it
    if step 8 shows the read-back costs frames on large or high-DPI windows.
11. **macOS and Linux (later).** Servo supports both. On Linux, Servo could replace WebKitGTK as
    the engine the AppImage carries, which is its own decision.

Total for Windows (steps 1 to 9): about 45 to 55 hours.

## Updating the pinned Servo

Pin with `=` and keep the spike crate as the test bench. For each update:

1. Bump the pin in mdmail and in `spikes/servo-reader`, then run `cargo update -p servo`.
2. Fix the embedding API. Servo's API still changes between 0.x releases (delegate methods,
   rendering contexts, preferences), so expect compile errors in `servo.rs` and the harness.
3. Run the corpus renders and compare them with the stored ones; look at every changed picture.
4. Run `csp-check.sh`. If the rows without `quiet_remote` show nothing fetched, upstream fixed the
   prefetcher; keep `quiet_remote` anyway.
5. Run the memory soak.
6. Build on the Windows runner: check that mozjs still comes prebuilt for the `js_jit` set, and
   whether the bindgen STL workaround is still needed.

Budget about a day per update. Update when a release fixes something we need or a security
problem, not on every release.

## Risks

- **Security.** The reader shows hostile content. Servo runs in one process here (multiprocess
  is off), so a memory-safety bug in SpiderMonkey, the image decoders or the font code reached by a
  mail would run in mdmail's process. Our mitigations: no mail script runs (CSP hash), JIT off
  at runtime, no network while remote content is off. WebView2 runs pages in a separate,
  sandboxed process. This is the main reason Servo stays opt-in.
- **Accessibility.** No screen-reader access to the page on the Servo path, so the system engine
  is used while a screen reader runs.
- **Rendering differences.** Servo still differs from Blink and WebKit on some mail layouts; the
  spike found the `align=center` case. The corpus job will catch regressions, not every difference.
- **Read-back cost.** Not measured on large or high-DPI windows; step 10 is the answer if it
  matters.
- **Build.** The Windows build depends on the prebuilt mozjs download and two workarounds for the
  runner's toolchain.

## Progress

Kept current on the branch, so a new session can pick up from it.

- Done: `mailview::quiet_remote` (step 4's markup layer) and `page_allows_remote`, with tests;
  the feature `servo-reader`.
- Done: the engine library `engines/servo` (`mdmail_servo`): one Servo per process, views on
  their own software contexts, pages served from memory at `http://mdmail.invalid/<view>/<load>`,
  `window.ipc` as the page's first script (Servo runs user scripts too late for the shell),
  carried to the app as a marked `console.debug` line, navigation refused and reported, remote
  content refused unless the view allows it, frames read back as BGRA, input passed through. The
  C table is in `engines/servo/src/abi.rs` (version 1). Tested offscreen on Linux:
  `cd engines/servo && XDG_RUNTIME_DIR=/tmp/xdg cargo test --release` (about 8 minutes cold).
  Learned: Servo drops a `load` on a WebView that has not shown a page yet, so a view's WebView is
  made at its first `load`; `window.open` is refused by not answering `request_create_new` (it
  carries no URL), so the shell must route link clicks itself (`card=true`, as on WebKitGTK).
- Done: the loader in mdmail, `src/ui/webview/servo.rs` (feature `servo-reader`): finds
  `mdmail_servo` next to the exe or at `MDMAIL_SERVO_LIBRARY`, checks the interface version,
  starts Servo on the UI thread, wakes by `post::hop` and hands each view its events; `View` wraps
  one page; `page()` moves remote sources aside when the page's policy blocks them. The reader's
  own shell (`gtk_shell_html`, with its token) runs in Servo: it starts, shows a message in its
  sandboxed frame, measures it, reveals it and draws the text (`the_shell_runs_in_servo`, run with
  `MDMAIL_SERVO_LIBRARY=$PWD/engines/servo/target/release/libmdmail_servo.so`). The engine logs
  its loads, navigations and console lines with `MDMAIL_SERVO_LOG=1`.
  CI: `.github/workflows/servo-engine.yml` (Windows: engine build, its tests, mdmail with the
  feature and the engine's test of the shell; Linux: the engine's tests).
  Note: `cargo test --release` in engines/servo does not relink the `.so`/`.dll`; run
  `cargo build --release` after a change before mdmail's test uses the library.
- Done: Windows, `Engine::Servo` (`src/ui/webview/win_servo.rs`), with `MDMAIL_WEBVIEW=servo`
  (the setting is step 7): the reader's and the cards' pages are made at once as Servo pages
  (no WebView2 startup; the Files view stays WebView2's); each frame Servo says is ready is
  copied into a composition swap chain on the host's D3D11 device, the content of the page's
  layer; put, park, hide, hold and a rebuild of the host's layers as a WebView2 layer has them;
  the shell's posts with its token go to `receive_page` (links included); each show takes its
  message's remote switch (`servo::page`); the window's pointer and wheel go through
  `servo::mouse` (a notch down scrolls down: tested in Servo); the cursor Servo asks for shows.
  The reader probe's `web.layers.servo` says the engine's state. Windows is type-checked here
  with `cargo check --target x86_64-pc-windows-msvc` (clang-cl for ring, with stub C headers);
  not yet run on Windows.
- Done (step 5, without the body menu): keys. The window passes its keys and typed text to the
  shown Servo page that has the keyboard (`Shell::servo_keys`, `MailWeb::servo_key`): the window's
  own shortcuts come back as from a WebView2 page (`accel_of` mirrors `accel_key`, tested over all
  keys), Ctrl+C copies the page's selection (`SELECTION_JS`, the message's frame included), the
  rest are pressed in the page (`dom_key`). A press outside the page takes its keyboard back; a
  popup over the pages takes it as for WebView2 (`page_keys.rs`). Tested in Servo: a drag selects
  the message's text, a click clears it, Ctrl+A in the page selects it.
- Done (step 7): the setting, Settings > Reading > Message engine, "System (default)" or "Servo
  (experimental)" (`desktop.messageEngine`, an index, this device only; Windows builds with the
  feature), read once a run; `MDMAIL_WEBVIEW=servo` or `system` says before it. A page that
  crashes stops Servo for the rest of the run (`servo::stopped`): the window lets go of every
  Servo page and makes them again with WebView2 (`Shell::servo_check`), with a warning in the
  status line. A screen reader turns the layers off and with them Servo (`layers_check` takes
  the Servo pages too, as layers). Changed from the plan: a crash moves every page, not only the
  crashed view's, because one Servo runs them all.
- Done (step 3): a navigation the engine refused goes to the window through the same hook as a
  WebView2 page's (`navigation`: an outside link of the open message opens as a link; a card's,
  or one while the page is locked, does nothing), and each show gets the centring rule first
  (`servo::page`, with no weight, so the message's own rules win). New windows: the engine never
  answers Servo's request, which carries no address, and the shell routes link clicks itself, so
  nothing is lost. The CSP stays the shell's `<meta>` (no header): with `quiet_remote` and the
  engine's refusal of every outside request it is the third check, as on WebKitGTK.
- Done: the body menu. Servo sends the page its `contextmenu`, so the body menu's script posts
  its `ctx:` hit as from WebView2 and the window's own menu opens (tested in Servo: a right-click
  on selected text reports it). Shift+F10 and the Menu key come back to the window as a WebView2
  page's accelerator does, and the window asks the page (`__bb.menuKey()`).
- Done (step 9): Hub's COMPLIANCE.md checked (the installer stays the Hub asset; hub.txt and the
  exe's version resource are unchanged; the owner releases). `tools/build-inno.ps1 -Servo <folder>`
  and `mdmail.iss` (`ServoSource`) install `mdmail_servo.dll`, `libEGL.dll` and `libGLESv2.dll`
  next to the exe; without `-Servo` nothing changes. `.github/workflows/release.yml`'s Windows job
  now enables `core.longpaths`, builds and tests `engines/servo` with `CARGO_TARGET_DIR=D:\target`,
  `AWS_LC_SYS_PREBUILT_NASM=1` and `BINDGEN_EXTRA_CLANG_ARGS`, collects the three DLLs into
  `$RUNNER_TEMP\mdmail-servo`, tests and builds mdmail with `--features servo-reader` and
  `MDMAIL_SERVO_LIBRARY`, passes `-Servo` to `build-inno.ps1`, and copies the DLLs into the
  portable zip. `tools/test-release-tools.ps1` now also compiles `mdmail.iss` with `-Servo`
  (stand-in DLLs) and verifies missing DLLs fail; verified in both PowerShell 7 and Windows
  PowerShell 5.1. `.github/workflows/servo-engine.yml` also copies `mdmail.exe` into its artifact
  and runs on `main` as well.
- Done (step 6): `engines/servo/tests/cards.rs` opens 20 HTML conversation cards at once on the
  shared Servo instance, waits for all 20 to load and paint, reads all 20 frames and drops them.
  Measured on Windows 11 x64 release: 600 ms total (30.0 ms/card), 18.3 MiB frame buffers,
  working set 10.2 -> 15.5 (Servo started) -> 213.2 (20 cards live) -> 135.1 MiB (dropped).
- Done: removed `.github/workflows/servo-spike.yml`; merged `origin/main`; added
  `tools/servo-desktop-check.py` (and `layers servo-crash` automation command) to verify Servo
  and a WebView2 baseline on a real Windows desktop (`mockups-html` demo); PR #73 merged.
- Done (step 11, Linux): `src/ui/webview/linux_servo.rs` puts Servo's premultiplied BGRA frames
  into the toolkit's pixel layer (`mdshared_ui::host::LayerPixels`, enabled via `mdshared-ui/layers`
  under `servo-reader` and `Config::layers(servo::wanted())` in `src/ui/mod.rs`); `linux.rs`
  supports `Engine::WebKit` (default) and `Engine::Servo` (opt-in, with fallback to WebKitGTK or
  text reader when `libmdmail_servo.so` is missing, wrong ABI, fails, or crashes); `servo::library_path`
  also checks `../lib/libmdmail_servo.so` for the AppImage layout; Settings > Reading > Message
  engine shown on Linux builds with `servo-reader`; `packaging/linux/make-appimage.sh` accepts an
  optional 3rd arg `<servo-lib>` to build with `servo-reader` and ship `usr/lib/libmdmail_servo.so`
  (default 2-arg call unchanged); `Cargo.toml` adds `[package.metadata.deb.variants.servo]`;
  `.github/workflows/servo-engine.yml` builds and tests mdmail with `--features servo-reader` on
  Ubuntu against `libmdmail_servo.so`; `.github/workflows/release.yml` ships `libmdmail_servo.so`
  in Linux `.deb` and AppImage.
- Done (step 11, macOS): `src/ui/webview/mac_servo.rs` + `MdmailServoView` in
  `src/ui/webview/macos.m` presents Servo's premultiplied BGRA frames as a `CGImage` on a
  Core Animation sublayer inside `mdshared-ui`'s AppKit layer (`LayerTarget::visual`, enabled
  via `Config::layers(servo::wanted())`); mouse and scroll events bubble up the responder chain
  to winit (`Shell::page_pointer`) while winit keeps keyboard focus (`Shell::servo_keys`);
  `macos.rs` supports `Engine::WebKit` (default) and `Engine::Servo` (opt-in, with fallback to
  WKWebView when `libmdmail_servo.dylib` is missing, wrong ABI, fails, or crashes);
  `servo::library_path` checks `../Frameworks/libmdmail_servo.dylib` inside `.app` bundles;
  Settings > Reading > Message engine shown on macOS builds with `servo-reader`;
  `packaging/macos/make-bundle.sh` accepts an optional 4th arg `<servo-lib>` to bundle
  `Contents/Frameworks/libmdmail_servo.dylib` (arm64-verified) and sign inside-out before
  sealing the `.app` (default 3-arg call unchanged); `.github/workflows/servo-engine.yml` and
  `.github/workflows/release.yml` build, test, bundle and verify `libmdmail_servo.dylib` on
  macOS.
- Next: verify Linux and macOS Servo CI runs and desktop smoke checks on real Linux/macOS
  machines; step 8 corpus render diff / memory soak CI job if desired.
