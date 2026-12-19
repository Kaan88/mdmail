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

/// The glyph id of `ch` in a font.
fn glyph_id(bytes: &Arc<Vec<u8>>, ch: char) -> u32 {
    let mut ctx = FontContext::new();
    let key = FontKey::new(IdNamespace(900), 1);
    ctx.add_raw_font(&key, bytes.clone(), 0);
    ctx.get_glyph_index(key, ch).expect("glyph index")
}

/// Segoe UI Emoji's glyph id for the grinning face.
fn grinning_face_id(bytes: &Arc<Vec<u8>>) -> u32 {
    glyph_id(bytes, GRINNING_FACE)
}

fn be16(b: &[u8], at: usize) -> usize {
    u16::from_be_bytes([b[at], b[at + 1]]) as usize
}

fn be32(b: &[u8], at: usize) -> usize {
    u32::from_be_bytes(b[at..at + 4].try_into().unwrap()) as usize
}

/// Where the table `tag` starts in a font, if it has one.
fn table(font: &[u8], tag: &[u8; 4]) -> Option<usize> {
    (0..be16(font, 4)).map(|i| 12 + 16 * i).find(|&r| &font[r..r + 4] == tag).map(|r| be32(font, r + 8))
}

/// A big-endian u16 field of the table `tag` at `offset`.
fn table_field<'a>(font: &'a mut [u8], tag: &[u8; 4], offset: usize) -> &'a mut [u8] {
    let start = table(font, tag).expect("table");
    &mut font[start + offset..start + offset + 2]
}

/// The font with one more table (records sorted by tag, as readers binary-search them).
fn with_table(font: &[u8], tag: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut tables: Vec<([u8; 4], &[u8])> = (0..be16(font, 4))
        .map(|i| 12 + 16 * i)
        .map(|r| (font[r..r + 4].try_into().unwrap(), &font[be32(font, r + 8)..][..be32(font, r + 12)]))
        .collect();
    tables.push((*tag, data));
    tables.sort_by_key(|t| t.0);
    let mut out = font[..4].to_vec();
    out.extend((tables.len() as u16).to_be_bytes());
    out.extend([0u8; 6]);
    let mut offset = 12 + 16 * tables.len();
    for (tag, data) in &tables {
        out.extend(tag);
        out.extend([0u8; 4]);
        out.extend((offset as u32).to_be_bytes());
        out.extend((data.len() as u32).to_be_bytes());
        offset += data.len().next_multiple_of(4);
    }
    for (_, data) in &tables {
        out.extend(*data);
        out.resize(out.len().next_multiple_of(4), 0);
    }
    out
}

fn crc32(data: &[u8]) -> u32 {
    let mut c = 0xffff_ffffu32;
    for &b in data {
        c ^= b as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 };
        }
    }
    !c
}

/// A well-formed PNG whose header claims `width` x `height` RGBA pixels (65535 x 65535: 17 GB to
/// decode into), with one tiny data chunk.
fn png_claiming(width: u32, height: u32) -> Vec<u8> {
    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend((data.len() as u32).to_be_bytes());
        let start = out.len();
        out.extend(kind);
        out.extend(data);
        let crc = crc32(&out[start..]);
        out.extend(crc.to_be_bytes());
    }
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = Vec::new();
    ihdr.extend(width.to_be_bytes());
    ihdr.extend(height.to_be_bytes());
    ihdr.extend([8, 6, 0, 0, 0]);
    chunk(&mut png, b"IHDR", &ihdr);
    chunk(&mut png, b"IDAT", &[0x78, 0x01, 0x01, 0x00, 0x00, 0xff, 0xff, 0x00, 0x00, 0x00, 0x01]);
    chunk(&mut png, b"IEND", &[]);
    png
}

/// An sbix table with one strike that gives each of `glyphs` the PNG `png`.
fn sbix(num_glyphs: usize, glyphs: &[u32], png: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend(1u16.to_be_bytes()); // version
    out.extend(1u16.to_be_bytes()); // flags
    out.extend(1u32.to_be_bytes()); // one strike
    out.extend(12u32.to_be_bytes()); // at 12
    let mut strike = Vec::new();
    strike.extend(20u16.to_be_bytes()); // ppem
    strike.extend(72u16.to_be_bytes()); // ppi
    let mut record = Vec::new();
    record.extend([0u8; 4]); // origin
    record.extend(b"png ");
    record.extend(png);
    let mut at = 4 + 4 * (num_glyphs + 1);
    let mut data: Vec<u8> = Vec::new();
    for gid in 0..=num_glyphs {
        strike.extend((at as u32).to_be_bytes());
        if gid < num_glyphs && glyphs.contains(&(gid as u32)) {
            data.extend(&record);
            at += record.len();
        }
    }
    strike.extend(data);
    out.extend(strike);
    out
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
fn embedded_bitmaps_are_left_to_direct_write() {
    let original = std::fs::read(segoe_emoji()).expect("Segoe UI Emoji");
    // Segoe UI Emoji draws in COLR only, so no emoji is lost by leaving bitmaps out
    assert!(table(&original, b"COLR").is_some());
    for tag in [b"CBDT", b"CBLC", b"sbix", b"EBDT"] {
        assert!(table(&original, tag).is_none(), "{}", String::from_utf8_lossy(tag));
    }
    let original = Arc::new(original);
    let face = grinning_face_id(&original);
    let one = glyph_id(&original, '1');
    let mut plain = ColorFont::raw(original.clone(), 0);
    assert!(color::rasterize(plain.data().unwrap(), one, 20.0, ColorU::new(0, 0, 0, 255), 0).is_none(), "'1' has no COLR");

    // a hostile web font: sbix PNGs for '1' and the face that claim 65535 x 65535 pixels. Were
    // either decoded, the 17 GB buffer would abort this test.
    let maxp = table(&original, b"maxp").expect("maxp");
    let num_glyphs = be16(&original, maxp + 4);
    let hostile = with_table(&original, b"sbix", &sbix(num_glyphs, &[one, face], &png_claiming(65535, 65535)));
    let mut font = ColorFont::raw(Arc::new(hostile), 0);
    let data = font.data().expect("parses");
    for size in [16.0f32, 20.0, 48.0] {
        let black = ColorU::new(0, 0, 0, 255);
        assert!(color::rasterize(data, one, size, black, 0).is_none(), "{size} px: '1' takes the DirectWrite path");
        // COLR comes first: the face is drawn from it, and its bitmap is never decoded
        let g = color::rasterize(data, face, size, black, 0).expect("the face is drawn from COLR");
        assert!(g.width <= size as i32 * 2 && g.height <= size as i32 * 2, "{size} px: {}x{}", g.width, g.height);
    }
}

#[test]
fn a_text_colour_layer_takes_the_colour_but_not_its_alpha() {
    // the paint COLR layers in the text colour use: opaque
    for color in [ColorU::new(200, 30, 40, 128), ColorU::new(1, 2, 3, 0), ColorU::new(9, 8, 7, 255)] {
        let paint = color::paint_color(color).to_rgba8();
        assert_eq!((paint.r, paint.g, paint.b, paint.a), (color.r, color.g, color.b, 255));
    }

    // Segoe UI Emoji has no layer in the text colour (palette index 0xFFFF), so make one: its
    // COLR as version 0 (only the v0 layer list) and every layer of the face in the text colour
    let mut bytes = std::fs::read(segoe_emoji()).expect("Segoe UI Emoji");
    let id = grinning_face_id(&Arc::new(bytes.clone()));
    let colr = table(&bytes, b"COLR").expect("COLR");
    bytes[colr..colr + 2].copy_from_slice(&0u16.to_be_bytes());
    let (bases, base_records, layer_records) = (be16(&bytes, colr + 2), be32(&bytes, colr + 4), be32(&bytes, colr + 8));
    let base = (0..bases).map(|i| colr + base_records + 6 * i).find(|&r| be16(&bytes, r) == id as usize).expect("v0 base glyph");
    let (first, layers) = (be16(&bytes, base + 2), be16(&bytes, base + 4));
    for layer in first..first + layers {
        let at = colr + layer_records + 4 * layer + 2;
        bytes[at..at + 2].copy_from_slice(&0xffffu16.to_be_bytes());
    }
    let mut font = ColorFont::raw(Arc::new(bytes), 0);
    let data = font.data().expect("parses");
    let draw = |c: ColorU| color::rasterize(data, id, 32.0, c, 0).expect("drawn");
    let red = draw(ColorU::new(200, 30, 40, 255));
    let faint_red = draw(ColorU::new(200, 30, 40, 128));
    let blue = draw(ColorU::new(40, 30, 200, 255));
    // the layers take the text colour, opaque (BGRA)
    let near = |p: &[u8], q: [u8; 4]| p.iter().zip(q).all(|(&a, b)| a.abs_diff(b) <= 2);
    let solid = red.bgra.chunks_exact(4).filter(|p| near(p, [40, 30, 200, 255])).count();
    assert!(solid > 200, "{solid} pixels in the text colour");
    assert_ne!(red.bgra, blue.bgra, "a different text colour draws differently");
    // the text alpha is left to WebRender: the same pixels as an opaque text colour
    assert_eq!((faint_red.width, faint_red.height), (red.width, red.height));
    assert!(faint_red.bgra == red.bgra, "the text alpha is not applied here");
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
