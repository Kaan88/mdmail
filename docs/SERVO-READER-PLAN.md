# Servo as a message engine

mdmail can draw messages with Servo in place of the system's web view. It is opt-in: Settings > Reading > Message
engine, on Windows, macOS and Linux since 0.16. The system engines stay the default, and the Files preview always uses
them, because Servo has no PDF viewer.

The file keeps its old name because the engine library names it, and a change inside `engines/servo` makes every
release build that library again ([RELEASING.md](RELEASING.md)). Open faults are in [GAPS.md](../GAPS.md) and
[REVIEW-FINDINGS.md](REVIEW-FINDINGS.md).

## How it is built

- **A library, not a dependency.** `engines/servo` (`mdmail_servo`) has its own workspace and lockfile, because
  Servo's and the toolkit's pinned `icu` crates cannot be resolved together. mdmail with the feature `servo-reader` loads
  it at run time. This also keeps the 100 MB out of `mdmail.exe`.
- **A small C interface**, `engines/servo/src/abi.rs`, shared by both sides. mdmail refuses a library whose `ABI_VERSION`
  differs, and then uses the system engine.
- **The same page.** Servo loads the shell page of the other engines, and each message sits in its sandboxed `srcdoc`
  frame. The library supplies the one thing Servo lacks, `window.ipc`.
- **Pages come from memory** at `http://mdmail.invalid/<view>/<load>`. Navigation and new windows are refused, and a link
  goes to mdmail's own link checks.
- **Frames** are drawn off screen and handed to the window as a layer: `win_servo.rs`, `mac_servo.rs`, `linux_servo.rs`.
  `src/ui/webview/servo.rs` loads the library and passes events.
- **One Servo serves every page**, conversation cards included. When a page crashes, all pages move to the system engine for
  the rest of the run, with a warning.
- **Screen readers** cannot read a Servo page, so the system engine is used while one runs.

mdmail looks for the library next to the program, in `../lib` (AppImage) or `../Frameworks` (macOS app).
`MDMAIL_SERVO_LIBRARY` names another place, `MDMAIL_WEBVIEW=servo` or `system` overrides the setting, and
`MDMAIL_SERVO_LOG=1` logs loads, navigation and console lines.

## Build and test

```sh
cd engines/servo
cargo build --release --locked        # the library; `cargo test` alone does not link it again
cargo test --release --locked         # off-screen tests, also 20 conversation cards at once
cd ../..
MDMAIL_SERVO_LIBRARY=<path to the library> cargo test --locked --features servo-reader
```

On Linux set `XDG_RUNTIME_DIR` to a private folder first. `.github/workflows/servo-engine.yml` holds the packages, variables
and paths each system needs. Notable for Windows: long paths on, a target folder named `target`,
`AWS_LC_SYS_PREBUILT_NASM=1`, and `BINDGEN_EXTRA_CLANG_ARGS` for the runner's older libclang. Keep Servo's feature
`js_jit`, or SpiderMonkey is built from source.

## Remote content

Servo 0.9 fetches pictures, style sheets and scripts early, before the page's content policy applies. This happens after the
first `</script>` in a page, so a policy alone does not stop a tracking picture. Two layers do:

1. **Markup:** `quiet_remote` in `src/mailview.rs` moves every remote `src` and `href` aside while remote content is off.
   It works by allowlist: only `data:` pictures stay.
2. **Library:** every http(s) request is refused unless that view allows remote content.

The content policy is a third check, for style sheet backgrounds and fonts. `spikes/servo-reader/results/csp-check.sh` shows the
gap: 3 to 5 requests get out without the first layer, none with it. Keep both layers even if Servo fixes this.

## Updating Servo

Pinned to `servo = "=0.9.0"`, with two patched crates for colour emoji on Windows
([patched/README.md](../engines/servo/patched/README.md)). Update for a security problem or a fix mdmail needs, not for every
release. Allow a day.

1. Raise the pin in `engines/servo` and `spikes/servo-reader`; port or drop the two patches.
2. Fix the embedding interface, which still changes between releases. Raise `ABI_VERSION` if the C table changes.
3. Render the spike's mail collection in light and dark and look at every picture that changed.
4. Run `csp-check.sh`, the memory tests and the engine's tests on all three systems.
5. Check on Windows that SpiderMonkey still arrives prebuilt.

## Risks

- **Security.** Mail is hostile input, and Servo runs inside mdmail's own process, while WebView2 has a separate, sandboxed one.
  Against that: no script from mail runs, the script compiler is off, and nothing is fetched while remote content is off. This is
  the main reason Servo stays opt-in.
- **Layout** still differs from other engines in some mail. mdmail adds one rule, for centred nested tables.
- **Build:** it depends on SpiderMonkey's prebuilt download.
