/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

//! mdmail patch (engines/servo/patched/README.md): colour glyphs on Windows.
//!
//! DirectWrite's glyph run analysis, which `font.rs` rasterizes with, only gives coverage, so a
//! COLR emoji (Segoe UI Emoji) came out in the text colour. For a font instance that servo-fonts
//! marks `EMBEDDED_BITMAPS` (on Windows, a font with a COLR table), a glyph that has a COLR
//! definition is drawn here instead with vello_cpu, which paints COLRv0 and COLRv1 (gradients,
//! transforms, blend modes), into a premultiplied BGRA bitmap.
//!
//! Embedded bitmaps (CBDT, sbix) are not drawn here: vello_cpu decodes their PNGs into a buffer of
//! the size the PNG header claims (up to 65535 x 65535) before reading any pixels, and a failed
//! allocation aborts the process, which a web font must not be able to do. Segoe UI Emoji has
//! only COLR; such glyphs take the DirectWrite path. COLR comes first in vello_cpu, so a glyph
//! with both is drawn from COLR and its bitmap never decoded.
//!
//! Every failure returns `None`, and `font.rs` then draws the glyph as before.

use api::ColorU;
use skrifa::instance::{LocationRef, Size};
use skrifa::{FontRef, GlyphId, MetadataProvider};
use std::collections::HashMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use vello_cpu::peniko::{Blob, FontData, WeakBlob};

lazy_static! {
    /// The bytes of each system font file read for colour glyphs, by path, for every font
    /// context of every WebRender in the process. A FontKey is only unique within one WebRender,
    /// and each Servo WebView has its own, so the path is the key. The map holds the bytes
    /// weakly: the `ColorFont`s of the font faces that use a file hold them, and they are freed
    /// when the last of those faces is dropped.
    static ref FONT_FILES: Mutex<HashMap<PathBuf, WeakBlob<u8>>> = Mutex::new(HashMap::new());
}

/// Largest font size, in device pixels, drawn here; a larger one takes the DirectWrite path.
/// WebRender rasterizes at most at `FONT_SIZE_LIMIT` (320) and scales above that.
pub const MAX_SIZE: f32 = 512.0;
/// Largest canvas side, in pixels (4 MB of RGBA at most).
pub const MAX_CANVAS: u16 = 1024;

/// Where a font face's colour glyphs come from, and their font data once a glyph has asked for
/// it. Each `FontFace` in `font.rs` holds one.
pub struct ColorFont {
    source: Source,
    index: u32,
    /// `None`: not loaded yet; `Some(None)`: the font could not be read or parsed.
    data: Option<Option<FontData>>,
}

enum Source {
    /// A system font file, shared through `FONT_FILES`.
    Native(PathBuf),
    /// A web font: the bytes WebRender already holds for it (no copy).
    Raw(Arc<Vec<u8>>),
    /// Nothing to draw colour glyphs from (the Arial stand-in for a font that failed to load).
    Nothing,
}

impl ColorFont {
    pub fn native(path: &Path, index: u32) -> Self {
        ColorFont { source: Source::Native(path.to_path_buf()), index, data: None }
    }

    pub fn raw(bytes: Arc<Vec<u8>>, index: u32) -> Self {
        ColorFont { source: Source::Raw(bytes), index, data: None }
    }

    pub fn nothing() -> Self {
        ColorFont { source: Source::Nothing, index: 0, data: None }
    }

    /// The font data, read the first time a glyph asks for it.
    pub fn data(&mut self) -> Option<&FontData> {
        if self.data.is_none() {
            let blob = match &self.source {
                Source::Native(path) => native_file(path),
                Source::Raw(bytes) => Some(Blob::new(bytes.clone())),
                Source::Nothing => None,
            };
            let index = self.index;
            let parsed = blob.filter(|b| FontRef::from_index(b.data(), index).is_ok());
            self.data = Some(parsed.map(|b| FontData::new(b, index)));
        }
        self.data.as_ref().and_then(Option::as_ref)
    }
}

/// The bytes of a system font file: shared if any font face still holds them, read otherwise.
fn native_file(path: &Path) -> Option<Blob<u8>> {
    if let Some(blob) = FONT_FILES.lock().ok()?.get(path).and_then(WeakBlob::upgrade) {
        return Some(blob);
    }
    // read without the lock, so other rasterizer threads are not held up by the disk
    let blob = Blob::new(Arc::new(std::fs::read(path).ok()?));
    let mut files = FONT_FILES.lock().ok()?;
    if let Some(other) = files.get(path).and_then(WeakBlob::upgrade) {
        // another thread read it meanwhile: share that copy and drop this one
        return Some(other);
    }
    files.retain(|_, weak| weak.upgrade().is_some());
    files.insert(path.to_path_buf(), blob.downgrade());
    Some(blob)
}

/// How many system font files are held for colour glyphs: one per file however many font
/// contexts and WebRenders use it, none once all their font faces are dropped.
pub fn font_files_held() -> usize {
    FONT_FILES.lock().map(|files| files.values().filter(|weak| weak.upgrade().is_some()).count()).unwrap_or(0)
}

/// A colour glyph: `left`/`top` place its top-left pixel relative to the pen position (x to the
/// right, y up), `bgra` is premultiplied.
pub struct ColorGlyph {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
    pub bgra: Vec<u8>,
}

/// Draws `glyph` at `size` pixels per em if the font defines it in COLR. `color` is the text
/// colour, used by layers that ask for the foreground colour; its alpha is not used here, as
/// WebRender applies it to the drawn glyph. `padding` transparent pixels are added around it.
pub fn rasterize(font: &FontData, glyph: u32, size: f32, color: ColorU, padding: i32) -> Option<ColorGlyph> {
    catch_unwind(AssertUnwindSafe(|| draw(font, glyph, size, color, padding))).ok().flatten()
}

/// The canvas a colour glyph is drawn on: `width` x `height` pixels, the pen at (`pen_x`,
/// `pen_y`) from the top left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Canvas {
    pub width: u16,
    pub height: u16,
    pub pen_x: f32,
    pub pen_y: f32,
}

/// A generous canvas around the pen for a glyph at `size` pixels per em, from the font's ascent
/// and descent (negative below the baseline) and the glyph's advance, all in pixels. These come
/// from the font, which may be a hostile web font (a tiny unitsPerEm with huge metrics), so each
/// is clamped to a modest multiple of `size`, and a size or canvas over the limits gives `None`
/// (the glyph then takes the DirectWrite path).
pub fn canvas(size: f32, ascent: f32, descent: f32, advance: Option<f32>) -> Option<Canvas> {
    if !(size >= 1.0 && size <= MAX_SIZE) {
        return None;
    }
    let or = |v: f32, fallback: f32| if v.is_finite() { v } else { fallback };
    let advance = or(advance.unwrap_or(size), size).clamp(size, 3.0 * size);
    let ascent = or(ascent, size).clamp(size, 2.0 * size).ceil();
    let descent = or(-descent, 0.0).clamp(size * 0.3, size).ceil();
    let margin = (size * 0.5).ceil();
    let width = (advance + 2.0 * margin).ceil();
    let height = ascent + descent + 2.0 * margin;
    if !(width <= MAX_CANVAS as f32 && height <= MAX_CANVAS as f32) {
        return None;
    }
    Some(Canvas { width: width as u16, height: height as u16, pen_x: margin, pen_y: ascent + margin })
}

fn draw(font: &FontData, glyph: u32, size: f32, color: ColorU, padding: i32) -> Option<ColorGlyph> {
    if !(size >= 1.0 && size <= MAX_SIZE) {
        return None;
    }
    let font_ref = FontRef::from_index(font.data.as_ref(), font.index).ok()?;
    let gid = GlyphId::new(glyph);
    // COLR only: an embedded bitmap is never handed to vello_cpu (see the top of this file)
    if font_ref.color_glyphs().get(gid).is_none() {
        return None;
    }

    // a generous canvas around the pen, trimmed to the drawn pixels below
    let metrics = font_ref.metrics(Size::new(size), LocationRef::default());
    let advance = font_ref.glyph_metrics(Size::new(size), LocationRef::default()).advance_width(gid);
    let Canvas { width, height, pen_x, pen_y } = canvas(size, metrics.ascent, metrics.descent, advance)?;

    let mut ctx = vello_cpu::RenderContext::new_with(
        width,
        height,
        vello_cpu::RenderSettings {
            level: vello_cpu::Level::try_detect().unwrap_or(vello_cpu::Level::baseline()),
            num_threads: 0,
        },
    );
    let mut resources = vello_cpu::Resources::new();
    ctx.set_paint(paint_color(color));
    ctx.glyph_run(&mut resources, font)
        .font_size(size)
        .hint(false)
        .fill_glyphs(std::iter::once(vello_cpu::Glyph { id: glyph, x: pen_x, y: pen_y }));
    ctx.flush();
    let mut pixmap = vello_cpu::Pixmap::new(width, height);
    ctx.render(&mut pixmap, &mut resources);

    // trim to the drawn pixels
    let rgba = pixmap.data_as_u8_slice();
    let w = width as usize;
    let (x0, y0, x1, y1) = drawn_bounds(rgba, w)?;

    let pad = padding.max(0) as usize;
    let (out_w, out_h) = (x1 - x0 + 1 + 2 * pad, y1 - y0 + 1 + 2 * pad);
    let mut bgra = vec![0u8; out_w * out_h * 4];
    for y in y0..=y1 {
        for x in x0..=x1 {
            let s = (y * w + x) * 4;
            let d = ((y - y0 + pad) * out_w + (x - x0 + pad)) * 4;
            bgra[d..d + 4].copy_from_slice(&[rgba[s + 2], rgba[s + 1], rgba[s], rgba[s + 3]]);
        }
    }
    Some(ColorGlyph {
        left: x0 as i32 - pen_x as i32 - pad as i32,
        top: pen_y as i32 - y0 as i32 + pad as i32,
        width: out_w as i32,
        height: out_h as i32,
        bgra,
    })
}

/// The colour COLR layers drawn in the text colour (palette index 0xFFFF) take: the text colour,
/// opaque, as WebRender applies its alpha to the whole glyph.
pub fn paint_color(color: ColorU) -> vello_cpu::color::AlphaColor<vello_cpu::color::Srgb> {
    vello_cpu::color::AlphaColor::from_rgba8(color.r, color.g, color.b, 255)
}

/// The inclusive bounds (x0, y0, x1, y1) of the pixels with any alpha in an RGBA image `width`
/// pixels wide, found in one pass; `None` if nothing is drawn.
fn drawn_bounds(rgba: &[u8], width: usize) -> Option<(usize, usize, usize, usize)> {
    let mut bounds: Option<(usize, usize, usize, usize)> = None;
    for (i, px) in rgba.chunks_exact(4).enumerate() {
        if px[3] != 0 {
            let (x, y) = (i % width, i / width);
            bounds = Some(match bounds {
                None => (x, y, x, y),
                Some((x0, y0, x1, y1)) => (x0.min(x), y0.min(y), x1.max(x), y1.max(y)),
            });
        }
    }
    bounds
}
