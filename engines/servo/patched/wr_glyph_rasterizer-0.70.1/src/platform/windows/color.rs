/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

//! mdmail patch (engines/servo/patched/README.md): colour glyphs on Windows.
//!
//! DirectWrite's glyph run analysis, which `font.rs` rasterizes with, only gives coverage, so a
//! COLR emoji (Segoe UI Emoji) came out in the text colour. For a font instance that servo-fonts
//! marks `EMBEDDED_BITMAPS` (a font with COLR, CBDT or sbix tables), a glyph that has a colour
//! definition is drawn here instead with vello_cpu, which paints COLRv0 and COLRv1 (gradients,
//! transforms, blend modes) and bitmap glyphs, into a premultiplied BGRA bitmap.
//!
//! Every failure returns `None`, and `font.rs` then draws the glyph as before.

use api::{ColorU, FontKey};
use skrifa::instance::{LocationRef, Size};
use skrifa::{FontRef, GlyphId, MetadataProvider};
use std::collections::HashMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Mutex};
use vello_cpu::peniko::{Blob, FontData};

lazy_static! {
    /// The font file of each colour font key, read once and shared by the rasterizer threads
    /// (`None`: it could not be read or parsed).
    static ref FONT_DATA: Mutex<HashMap<FontKey, Option<FontData>>> = Mutex::new(HashMap::new());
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

/// The font data of `key`, read from `file` the first time.
pub fn font_data(key: FontKey, file: &dwrote::FontFile, index: u32) -> Option<FontData> {
    let mut fonts = FONT_DATA.lock().ok()?;
    fonts
        .entry(key)
        .or_insert_with(|| {
            let bytes = file.font_file_bytes().ok()?;
            FontRef::from_index(&bytes, index).ok()?;
            Some(FontData::new(Blob::new(Arc::new(bytes)), index))
        })
        .clone()
}

/// Drops the font data of a deleted font key.
pub fn forget(key: &FontKey) {
    if let Ok(mut fonts) = FONT_DATA.lock() {
        fonts.remove(key);
    }
}

/// Draws `glyph` at `size` pixels per em if the font defines it in colour. `color` is the text
/// colour, used by layers that ask for the foreground colour. `padding` transparent pixels are
/// added around it.
pub fn rasterize(font: &FontData, glyph: u32, size: f32, color: ColorU, padding: i32) -> Option<ColorGlyph> {
    catch_unwind(AssertUnwindSafe(|| draw(font, glyph, size, color, padding))).ok().flatten()
}

fn draw(font: &FontData, glyph: u32, size: f32, color: ColorU, padding: i32) -> Option<ColorGlyph> {
    if !(size >= 1.0 && size <= 2048.0) {
        return None;
    }
    let font_ref = FontRef::from_index(font.data.as_ref(), font.index).ok()?;
    let gid = GlyphId::new(glyph);
    let has_color = font_ref.color_glyphs().get(gid).is_some()
        || font_ref.bitmap_strikes().glyph_for_size(Size::new(size), gid).is_some();
    if !has_color {
        return None;
    }

    // a generous canvas around the pen, trimmed to the drawn pixels below
    let metrics = font_ref.metrics(Size::new(size), LocationRef::default());
    let advance = font_ref
        .glyph_metrics(Size::new(size), LocationRef::default())
        .advance_width(gid)
        .unwrap_or(size)
        .max(size);
    let margin = (size * 0.5).ceil();
    let ascent = metrics.ascent.max(size).ceil();
    let descent = (-metrics.descent).max(size * 0.3).ceil();
    let (pen_x, pen_y) = (margin, ascent + margin);
    let width = (advance + 2.0 * margin).ceil();
    let height = (ascent + descent + 2.0 * margin).ceil();
    if width > 8192.0 || height > 8192.0 {
        return None;
    }
    let (width, height) = (width as u16, height as u16);

    let mut ctx = vello_cpu::RenderContext::new_with(
        width,
        height,
        vello_cpu::RenderSettings {
            level: vello_cpu::Level::try_detect().unwrap_or(vello_cpu::Level::baseline()),
            num_threads: 0,
        },
    );
    let mut resources = vello_cpu::Resources::new();
    ctx.set_paint(vello_cpu::color::AlphaColor::<vello_cpu::color::Srgb>::from_rgba8(color.r, color.g, color.b, color.a));
    ctx.glyph_run(&mut resources, font)
        .font_size(size)
        .hint(false)
        .fill_glyphs(std::iter::once(vello_cpu::Glyph { id: glyph, x: pen_x, y: pen_y }));
    ctx.flush();
    let mut pixmap = vello_cpu::Pixmap::new(width, height);
    ctx.render(&mut pixmap, &mut resources);

    // trim to the drawn pixels
    let rgba = pixmap.data_as_u8_slice();
    let (w, h) = (width as usize, height as usize);
    let alpha = |x: usize, y: usize| rgba[(y * w + x) * 4 + 3];
    let rows: Vec<usize> = (0..h).filter(|&y| (0..w).any(|x| alpha(x, y) != 0)).collect();
    let (&y0, &y1) = (rows.first()?, rows.last()?);
    let x0 = (0..w).find(|&x| (y0..=y1).any(|y| alpha(x, y) != 0))?;
    let x1 = (0..w).rev().find(|&x| (y0..=y1).any(|y| alpha(x, y) != 0))?;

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
