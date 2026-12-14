# Servo reader spike

A throwaway experiment for GAPS.md, "Servo reader experiment": does Servo (crates.io `servo` 0.9.0)
build as a plain cargo dependency, can it render the reader's mail pages offscreen, and what do
size, memory and time look like. Findings are in GAPS.md under that item and in the pull request.

This crate is its own workspace (`[workspace]` in Cargo.toml), so mdmail's build, lockfile and CI do
not see it. Nothing in `src/` of mdmail depends on it.

## Run it (Linux)

Needs clang, cmake, pkg-config, fontconfig and freetype headers, and a Mesa EGL driver
(`libegl1 libegl-mesa0`, Servo's software context opens EGL). mozjs comes as a prebuilt static
library that its build script downloads from GitHub; no `mach`.

```sh
python3 -I corpus/prepare.py ../.. /tmp/spike/corpus /tmp/spike/cache   # 31 message bodies
cargo build --release                                                  # about 9 min on 4 cores
export XDG_RUNTIME_DIR=${XDG_RUNTIME_DIR:-/tmp/xdg}; mkdir -p -m 700 "$XDG_RUNTIME_DIR"
target/release/servo-reader-spike /tmp/spike/corpus /tmp/spike/out          > light.tsv
target/release/servo-reader-spike /tmp/spike/corpus /tmp/spike/out --dark   > dark.tsv
target/release/servo-reader-spike /tmp/spike/corpus /tmp/spike/vp --viewport --repeat 10  # memory over 310 mails
```

Flags: `--width N` (800), `--max-height N` (6000), `--dark`, `--viewport` (capture the 800x600
view only, as a reader pane shows it), `--repeat N`, `--fresh` (a new WebView per message).
Environment: `SPIKE_RAW=1` loads the files as they are, without the reader page around them;
`SPIKE_PASS_LOCAL=1` lets requests to 127.0.0.1 through (to see what the page's CSP blocks by
itself); `SPIKE_LOG_REFUSED=1` lists the requests the embedder refused.

`cargo build --release --no-default-features --features lean` builds Servo without its devtools,
clipboard, JS JIT and multiprocess features; `--profile small` adds thin LTO and strips symbols.

## What is mirrored from mdmail

`src/page.rs` copies the reader's document (`page()` and `csp_with()` in `src/main.rs`,
`html_uncolored`, `dark_mail::css_on` and `resolve_color_scheme_media`) and includes
`src/email_dark.js` as is. Not mirrored: the sanitiser and the blocked-picture placeholders
(see the module comment). The reader shows that document in a sandboxed `srcdoc` frame inside its
shell page; the spike loads it as the top-level document.

## Results

`results/` holds the measurements of the run in the pull request (TSV, one line per message) and a
few renders.

## The Windows viewer

`src/bin/viewer.rs` (`servo-mail-viewer`) is a window for trying Servo by hand: it opens a folder of
`.eml` files and `.html` bodies, reads an `.eml` the way the reader does (HTML body, else text as
`<pre>`, `cid:` pictures as `data:` URIs), and shows each in the reader's page. Keys are in
`windows-readme.txt`. `.github/workflows/servo-spike.yml` builds it on Windows (features
`lean,jit,angle`: the prebuilt SpiderMonkey, ANGLE instead of WGL), runs the offscreen measurement there too, and uploads a zip.
That workflow runs only on this spike's branch and should be dropped before anything reaches main.
