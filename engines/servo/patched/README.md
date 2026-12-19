# Patched Servo crates

Two crates from crates.io, copied here unchanged and then given a small mdmail patch. They are
used through `[patch.crates-io]` in `engines/servo/Cargo.toml`. They are not workspace members
(`exclude = ["patched"]`), so their dev-dependencies stay out of `Cargo.lock`.

| Crate | Upstream | Why |
|---|---|---|
| `wr_glyph_rasterizer-0.70.1` | crates.io `wr_glyph_rasterizer` 0.70.1 (WebRender, MPL-2.0) | colour emoji on Windows |
| `servo-fonts-0.9.0` | crates.io `servo-fonts` 0.9.0 (Servo `components/fonts`, MPL-2.0) | colour emoji on Windows |

## The change: colour emoji on Windows

Servo already picks Segoe UI Emoji for emoji on Windows, but WebRender draws every Windows glyph
from DirectWrite's glyph run analysis, which gives coverage only. A COLR emoji therefore came out
in the text colour, while WebView2 draws it in colour. Gecko draws COLR layers outside WebRender;
Servo has nothing for it, and Servo 0.9.0 / WebRender 0.70.1 are the newest releases.

- **servo-fonts** (`font.rs`, `Font::webrender_font_instance_flags`): on Windows, a font with a
  COLR table gets `FontInstanceFlags::EMBEDDED_BITMAPS`, as Servo already does for colour fonts
  on macOS (`platform/macos/font.rs`). The cached `has_color_bitmap_or_colr_table` rules out
  other fonts first. WebRender then treats the run as a bitmap font (no subpixel position,
  transform applied by the shader), the setup Gecko uses for colour fonts on Windows. A font with
  only embedded bitmaps (CBDT, sbix) is not marked and is drawn as before.
- **wr_glyph_rasterizer**:
  - `src/platform/windows/color.rs` (new, mdmail's own): draws a glyph that has a COLR (v0 or
    v1) definition with `vello_cpu`, into a premultiplied BGRA bitmap trimmed to its drawn
    pixels. The font's bytes: a system font file is read once per process, keyed by its path (a
    FontKey is unique only within one WebRender, and every Servo WebView has its own), and held
    weakly, so it is freed with the last font face that uses it; a web font uses the bytes
    WebRender already holds.

    What a hostile web font (a mail's `data:` font, which the mail CSP allows) can make it
    allocate is bounded:
    - The font size (at most 512 px) and the metrics that size the canvas are clamped, and a
      canvas above 1024 px a side is refused, so a canvas and its copy take at most 4 MB each.
    - Embedded bitmaps (CBDT, sbix) are never drawn here. vello_cpu would decode their PNGs into
      a buffer of the size each PNG header claims (up to 65535 x 65535, 17 GB), and a failed
      allocation aborts the process. Segoe UI Emoji has only COLR. vello_cpu draws COLR first,
      so a glyph that has both never has its bitmap decoded. A glyph with only a bitmap takes the
      DirectWrite path.
    - What remains is what vello_cpu itself does with a COLR glyph's outlines and paint graph on
      that canvas; it is not separately bounded.
  - `src/platform/windows/font.rs`: each `FontFace` holds its `color::ColorFont`.
    `rasterize_glyph` tries `color.rs` first for `EMBEDDED_BITMAPS` instances and returns
    `GlyphFormat::ColorBitmap`; on `None` (no COLR definition, unreadable font, a size or canvas
    over the limits, a panic in vello_cpu) it carries on with the DirectWrite path unchanged.
    `prepare_font` leaves a bitmap font's text colour as it is (for COLR layers drawn in the
    foreground colour) and turns off its subpixel positions, as on macOS; the DirectWrite path
    still blends with the grey it used before. The text alpha is applied once, by WebRender.
  - `src/lib.rs`: declares `platform::windows::color`.
  - `Cargo.toml`: Windows-only dependencies `vello_cpu` 0.2 and `skrifa` 0.44. Both are already in
    the engine (Servo's canvas draws with vello_cpu), so nothing new is downloaded or linked.

Fonts without a colour table, and all text on macOS and Linux, take exactly the code paths they
took before. Every patched hunk is marked `mdmail patch`.

What was trimmed from the upstream copies: `.cargo-ok` and `Cargo.lock` from both, and
`servo-fonts`' `tests/` folder (14 MB of test fonts) with its two `[[test]]` entries in
`Cargo.toml`.

## Re-applying at a Servo upgrade

1. Check whether upstream now draws colour glyphs on Windows (WebRender
   `wr_glyph_rasterizer/src/platform/windows/font.rs`, Servo `components/fonts`). If it does, drop
   the patch: delete this folder and the `[patch.crates-io]` lines.
2. Otherwise copy the new versions of both crates from `~/.cargo/registry/src/*/` into this
   folder (named `<crate>-<version>`), trim them as above, and commit that copy on its own so the
   next commit shows only the patch.
3. Re-apply the hunks marked `mdmail patch` (`git show` the commit that added them here, or
   `git diff <copy commit> -- engines/servo/patched`), copy `color.rs`, and set the `vello_cpu` and
   `skrifa` versions to the ones the new Servo already uses (`cargo tree -i vello_cpu`), so no
   second copy is built.
4. Update the paths in `[patch.crates-io]` and the `wr_glyph_rasterizer` and `webrender_api`
   dev-dependencies, run `cargo test --release --test emoji --test color_glyphs` on Windows
   (`emoji` fails if emoji are drawn in one colour or the font file is not shared and freed;
   `color_glyphs` tests `color.rs` directly), and the full Servo engine workflow.

Changing anything under `engines/servo` changes the tree hash the stored Servo engine is keyed by
(`tools/find-servo-engine.sh`), so the first push to main afterwards rebuilds the stored engine
for all three systems.
