//! The patched rasterizer's colour glyphs on Windows (patched/README.md), tested without Servo:
//! the font files it reads are shared and freed, a hostile font cannot make it allocate huge
//! canvases, and the text colour reaches it as it is.

#![cfg(windows)]

use std::path::PathBuf;
use std::sync::Arc;

use webrender_api::units::DevicePoint;
use webrender_api::{
    ColorU, FontInstanceFlags, FontInstanceKey, FontInstanceOptions, FontKey, FontRenderMode, IdNamespace,
    NativeFontHandle,
};
use wr_glyph_rasterizer::platform::windows::color::{self, ColorFont, MAX_CANVAS};
use wr_glyph_rasterizer::platform::windows::font::FontContext;
use wr_glyph_rasterizer::{BaseFontInstance, FontInstance, GlyphFormat, GlyphKey, SubpixelDirection};

const GRINNING_FACE: char = '\u{1F600}';

fn segoe_emoji() -> PathBuf {
    let windows = std::env::var_os("WINDIR").unwrap_or_else(|| "C:\\Windows".into());
    PathBuf::from(windows).join("Fonts").join("seguiemj.ttf")
}

fn instance(key: FontKey, size: f32, render_mode: FontRenderMode, flags: FontInstanceFlags, color: ColorU) -> FontInstance {
    let options = FontInstanceOptions { flags, render_mode, ..Default::default() };
    let base = BaseFontInstance::new(FontInstanceKey::new(key.0, 1), key, size, Some(options), None, Vec::new());
    FontInstance::new(Arc::new(base), color, render_mode, flags)
}

fn colour_instance(key: FontKey, size: f32) -> FontInstance {
    instance(key, size, FontRenderMode::Alpha, FontInstanceFlags::EMBEDDED_BITMAPS, ColorU::new(0, 0, 0, 255))
}

/// The glyph of `ch` in the font `key` of `ctx`.
fn glyph(ctx: &mut FontContext, key: FontKey, ch: char) -> GlyphKey {
    let index = ctx.get_glyph_index(key, ch).expect("glyph index");
    assert_ne!(index, 0, "the font has {ch:?}");
    GlyphKey::new(index, DevicePoint::zero(), SubpixelDirection::None)
}

/// Segoe UI Emoji's glyph id for the grinning face.
fn grinning_face_id(bytes: &Arc<Vec<u8>>) -> u32 {
    let mut ctx = FontContext::new();
    let key = FontKey::new(IdNamespace(900), 1);
    ctx.add_raw_font(&key, bytes.clone(), 0);
    ctx.get_glyph_index(key, GRINNING_FACE).expect("glyph index")
}

/// A big-endian u16 field of the table `tag` at `offset`.
fn table_field<'a>(font: &'a mut [u8], tag: &[u8; 4], offset: usize) -> &'a mut [u8] {
    let tables = u16::from_be_bytes([font[4], font[5]]) as usize;
    let record = (0..tables).map(|i| 12 + 16 * i).find(|&r| &font[r..r + 4] == tag).expect("table");
    let start = u32::from_be_bytes(font[record + 8..record + 12].try_into().unwrap()) as usize;
    &mut font[start + offset..start + offset + 2]
}

#[test]
fn a_font_file_is_held_once_across_font_contexts_and_freed_with_them() {
    let path = segoe_emoji();
    assert_eq!(color::font_files_held(), 0);
    // several WebRenders (font contexts), with clashing and distinct font keys
    let keys = [
        FontKey::new(IdNamespace(1), 1),
        FontKey::new(IdNamespace(1), 1),
        FontKey::new(IdNamespace(2), 7),
        FontKey::new(IdNamespace(3), 1),
    ];
    let mut contexts: Vec<FontContext> = Vec::new();
    for round in 0..3 {
        for &key in &keys {
            let mut ctx = FontContext::new();
            ctx.add_native_font(&key, NativeFontHandle { path: path.clone(), index: 0 });
            let g = glyph(&mut ctx, key, GRINNING_FACE);
            let drawn = ctx.rasterize_glyph(&colour_instance(key, 32.0), &g).ok().expect("drawn");
            assert_eq!(drawn.format, GlyphFormat::ColorBitmap, "drawn in colour");
            contexts.push(ctx);
            assert_eq!(color::font_files_held(), 1, "one copy of the file (round {round})");
        }
        // a deleted font in one context leaves the others' copy alone
        contexts[0].delete_font(&keys[0]);
        assert_eq!(color::font_files_held(), 1);
        let ctx = &mut contexts[1];
        let g = glyph(ctx, keys[1], GRINNING_FACE);
        assert_eq!(ctx.rasterize_glyph(&colour_instance(keys[1], 20.0), &g).ok().expect("drawn").format, GlyphFormat::ColorBitmap);
        // views come and go
        contexts.clear();
        assert_eq!(color::font_files_held(), 0, "freed with the last font context (round {round})");
    }
}

#[test]
fn canvas_stays_small_for_hostile_metrics() {
    // Segoe UI Emoji at 16 px: a normal canvas
    let normal = color::canvas(16.0, 17.1, -4.3, Some(20.3)).expect("normal canvas");
    assert!(normal.width >= 20 && normal.height >= 21, "{normal:?}");
    // the largest size WebRender rasterizes at still fits
    assert!(color::canvas(320.0, 342.0, -86.0, Some(406.0)).is_some());

    let huge = [8000.0, 1.0e7, f32::MAX, f32::INFINITY, f32::NAN];
    for size in [1.0, 16.0, 48.0, 100.0, 320.0, 512.0] {
        for &h in &huge {
            for (ascent, descent, advance) in
                [(h, -h, Some(h)), (h, 0.0, None), (0.0, -h, Some(0.0)), (-h, h, Some(-h)), (h, -h, Some(f32::NAN))]
            {
                if let Some(c) = color::canvas(size, ascent, descent, advance) {
                    assert!(c.width <= MAX_CANVAS && c.height <= MAX_CANVAS, "{size} {ascent} {descent} {advance:?}: {c:?}");
                    // at most 3 em wide (advance) plus margins, 3 em tall plus margins
                    assert!(c.width as f32 <= 4.0 * size + 3.0 && c.height as f32 <= 4.0 * size + 4.0, "{size}: {c:?}");
                    assert!(c.pen_y < c.height as f32 && c.pen_x < c.width as f32);
                }
            }
        }
    }
    for size in [0.0, 0.5, 513.0, 8000.0, f32::NAN, f32::INFINITY, -16.0] {
        assert_eq!(color::canvas(size, 10.0, -3.0, Some(10.0)), None, "size {size}");
    }
}

#[test]
fn a_hostile_colour_font_is_drawn_small() {
    // Segoe UI Emoji (unitsPerEm 2048) with a smaller unitsPerEm and the largest ascender and
    // descender, as a mail's data: font could be (canvases up to 8192 x 8192 before the clamp).
    // At 16 the outlines and advances are 128 times too big; at 1024 the face is twice its size
    // and still on the clamped canvas, so it is drawn.
    let original = std::fs::read(segoe_emoji()).expect("Segoe UI Emoji");
    let id = grinning_face_id(&Arc::new(original.clone()));
    for (units_per_em, must_draw) in [(16u16, false), (1024, true)] {
        let mut bytes = original.clone();
        table_field(&mut bytes, b"head", 18).copy_from_slice(&units_per_em.to_be_bytes());
        table_field(&mut bytes, b"hhea", 4).copy_from_slice(&i16::MAX.to_be_bytes());
        table_field(&mut bytes, b"hhea", 6).copy_from_slice(&i16::MIN.to_be_bytes());
        table_field(&mut bytes, b"OS/2", 68).copy_from_slice(&i16::MAX.to_be_bytes());
        table_field(&mut bytes, b"OS/2", 70).copy_from_slice(&i16::MIN.to_be_bytes());
        let mut font = ColorFont::raw(Arc::new(bytes), 0);
        let data = font.data().expect("still parses");
        for size in [16.0f32, 48.0] {
            let limit = color::canvas(size, f32::MAX, -f32::MAX, Some(f32::MAX)).expect("canvas");
            let drawn = color::rasterize(data, id, size, ColorU::new(0, 0, 0, 255), 1);
            assert!(drawn.is_some() || !must_draw, "unitsPerEm {units_per_em}, {size} px: drawn");
            // only what the clamped canvas holds (nothing, when the outline misses it)
            if let Some(g) = drawn {
                assert!(
                    g.width <= limit.width as i32 + 2 && g.height <= limit.height as i32 + 2,
                    "unitsPerEm {units_per_em}, {size} px: {}x{} on a {}x{} canvas",
                    g.width,
                    g.height,
                    limit.width,
                    limit.height
                );
                assert_eq!(g.bgra.len(), (g.width * g.height * 4) as usize);
            }
        }
    }
}

#[test]
fn a_colour_glyph_is_opaque_bgra_whatever_the_text_alpha() {
    let bytes = Arc::new(std::fs::read(segoe_emoji()).expect("Segoe UI Emoji"));
    let id = grinning_face_id(&bytes);
    let mut font = ColorFont::raw(bytes, 0);
    let data = font.data().expect("parses");
    let g = color::rasterize(data, id, 32.0, ColorU::new(0, 0, 0, 128), 0).expect("drawn in colour");
    let pixels: Vec<&[u8]> = g.bgra.chunks_exact(4).collect();
    // WebRender applies the text alpha; the glyph itself is opaque inside
    assert_eq!(pixels.iter().map(|p| p[3]).max(), Some(255));
    // the face is yellow: in BGRA, red (byte 2) well above blue (byte 0)
    let warm = pixels.iter().filter(|p| p[3] == 255 && p[2] as i32 > p[0] as i32 + 60).count();
    let cool = pixels.iter().filter(|p| p[3] == 255 && p[0] as i32 > p[2] as i32 + 60).count();
    assert!(warm > 200 && cool < warm / 10, "warm {warm}, cool {cool}");
}

#[test]
fn prepare_font_keeps_a_colour_fonts_text_colour() {
    let key = FontKey::new(IdNamespace(5), 1);
    let red = ColorU::new(200, 30, 40, 255);
    let flags = FontInstanceFlags::EMBEDDED_BITMAPS | FontInstanceFlags::SUBPIXEL_POSITION;
    for mode in [FontRenderMode::Alpha, FontRenderMode::Subpixel] {
        let mut font = instance(key, 16.0, mode, flags, red);
        FontContext::prepare_font(&mut font);
        assert_eq!(font.color, red, "{mode:?}: the colour reaches COLR foreground layers");
        assert_eq!(font.render_mode, mode, "still a bitmap font, antialiased");
        assert!(!font.flags.contains(FontInstanceFlags::SUBPIXEL_POSITION), "{mode:?}: no subpixel positions");
    }
    // other fonts as before: coverage in Alpha mode is blended with a grey
    let mut plain = instance(key, 16.0, FontRenderMode::Alpha, FontInstanceFlags::SUBPIXEL_POSITION, red);
    FontContext::prepare_font(&mut plain);
    assert!(plain.color.r == plain.color.g && plain.color.g == plain.color.b, "{:?}", plain.color);
    assert!(plain.flags.contains(FontInstanceFlags::SUBPIXEL_POSITION));
}
