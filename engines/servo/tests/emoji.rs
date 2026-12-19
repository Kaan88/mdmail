//! Emoji in a mail body are drawn in colour from the system emoji font, as the system webview
//! draws them (on Windows: Segoe UI Emoji through patched/wr_glyph_rasterizer-0.70.1).
//!
//! Separate test binary (one Servo per process). Set MDMAIL_SERVO_EMOJI_PNG to a file path to
//! keep the rendered frame as a PNG for a look.

use std::cell::RefCell;
use std::ffi::c_void;
use std::time::{Duration, Instant};

use mdmail_servo::abi;

thread_local! {
    static EVENTS: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
}

unsafe extern "C" fn wake(_: *mut c_void) {}
unsafe extern "C" fn event(_: *mut c_void, _view: u64, kind: u32, _value: i64, _text: *const u8, _len: usize) {
    EVENTS.with(|e| e.borrow_mut().push(kind));
}

fn spin(api: &abi::Api, limit: Duration, until: impl Fn(&[u32]) -> bool) -> bool {
    let start = Instant::now();
    loop {
        unsafe { (api.spin)() };
        if EVENTS.with(|e| until(&e.borrow())) {
            return true;
        }
        if start.elapsed() > limit {
            return false;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Pixels of a BGRA frame inside a rectangle that sit in a 3 x 3 block of coloured pixels
/// (channels more than 60 apart). Subpixel antialiasing tints the edges of one-colour text, but
/// only a pixel or two wide; a colour emoji has whole areas of colour.
fn colour_areas(px: &[u8], stride: u32, (x0, y0, x1, y1): (u32, u32, u32, u32)) -> usize {
    let coloured = |x: u32, y: u32| {
        let p = &px[(y * stride + x * 4) as usize..][..3];
        p.iter().max().unwrap() - p.iter().min().unwrap() > 60
    };
    let mut n = 0;
    for y in y0.max(1)..y1 - 1 {
        for x in x0.max(1)..x1 - 1 {
            if (y - 1..=y + 1).all(|y| (x - 1..=x + 1).all(|x| coloured(x, y))) {
                n += 1;
            }
        }
    }
    n
}

#[test]
fn emoji_are_drawn_in_colour() {
    if std::env::var_os("XDG_RUNTIME_DIR").is_none() {
        // Servo's software context needs it on Linux; CI sets it
        unsafe { std::env::set_var("XDG_RUNTIME_DIR", std::env::temp_dir()) };
    }
    assert_eq!(mdmail_servo::mdmail_servo_abi(), abi::ABI_VERSION);
    let api = unsafe { &*mdmail_servo::mdmail_servo_api() };
    let host = abi::Host { ctx: std::ptr::null_mut(), wake, event };
    assert!(unsafe { (api.start)(&host) }, "servo starts");
    let (w, h) = (560u32, 200u32);
    let view = unsafe { (api.view_new)(w, h, 1.0) };
    assert_ne!(view, 0);

    // row 1 (y 0..100): plain, skin tone, ZWJ family, flag, heart with VS16; row 2: plain text
    let page = "<!doctype html><html><head><meta charset=utf-8><style>\
html,body{margin:0;background:#fff;color:#000;font:48px/100px sans-serif}div{height:100px;padding-left:8px;white-space:nowrap}\
</style></head><body><div>\u{1F600} \u{1F44D}\u{1F3FD} \u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}\u{200D}\u{1F466} \u{1F1F9}\u{1F1F7} \u{2764}\u{FE0F}</div>\
<div>Mail text Abc</div></body></html>";
    unsafe { (api.load)(view, page.as_ptr(), page.len()) };
    assert!(
        spin(api, Duration::from_secs(60), |e| e.contains(&abi::EV_LOADED) && e.contains(&abi::EV_FRAME)),
        "the page loads and paints"
    );
    // let any later frame (fonts loaded on first use) land
    settle(api, 500);

    let mut frame = abi::Frame::EMPTY;
    assert!(unsafe { (api.frame)(view, &mut frame) });
    assert_eq!((frame.width, frame.height), (w, h));
    let px = unsafe { std::slice::from_raw_parts(frame.pixels, (frame.stride * frame.height) as usize) }.to_vec();
    if let Some(path) = std::env::var_os("MDMAIL_SERVO_EMOJI_PNG") {
        std::fs::write(&path, png_from_bgra(&px, frame.width, frame.height, frame.stride)).unwrap();
    }

    let emoji = colour_areas(&px, frame.stride, (0, 0, w, 100));
    let text = colour_areas(&px, frame.stride, (0, 100, w, 200));
    let row = (0..100u32).flat_map(|y| (0..w).map(move |x| (x, y)));
    let at = |(x, y): (u32, u32)| &px[(y * frame.stride + x * 4) as usize..][..4];
    let dark = row.clone().filter(|&p| at(p)[1] < 200).count();
    // BGRA: yellow faces, skin tone and the red heart are warm (red well above blue); a swapped
    // channel order would draw them blue
    let warm = row.clone().filter(|&p| at(p)[2] as i32 > at(p)[0] as i32 + 60).count();
    let cool = row.filter(|&p| at(p)[0] as i32 > at(p)[2] as i32 + 60).count();
    eprintln!(
        "emoji row: {emoji} pixels in colour areas, {dark} drawn pixels, {warm} warm, {cool} cool; text row: {text} pixels in colour areas"
    );
    assert!(dark > 2000, "the emoji row is drawn at all ({dark} drawn pixels)");
    // the colour emoji font is part of Windows; Linux and macOS depend on the installed fonts
    #[cfg(windows)]
    {
        assert!(emoji > 1000, "Segoe UI Emoji is drawn in colour ({emoji} pixels in colour areas)");
        assert!(text < 100, "plain text stays one colour ({text} pixels in colour areas)");
        assert!(warm > 1000 && cool < warm / 4, "the emoji are warm colours ({warm} warm, {cool} cool pixels)");
    }

    // Each load makes a new WebView, with its own WebRender, and the reader opens and drops views
    // as cards scroll: Segoe UI Emoji is read once for all of them, and freed with the last.
    #[cfg(windows)]
    {
        use wr_glyph_rasterizer::platform::windows::color::font_files_held;
        assert_eq!(font_files_held(), 1, "Segoe UI Emoji is held once");
        for round in 0..6 {
            EVENTS.with(|e| e.borrow_mut().clear());
            let other = unsafe { (api.view_new)(w, h, 1.0) };
            assert_ne!(other, 0);
            unsafe { (api.load)(view, page.as_ptr(), page.len()) };
            unsafe { (api.load)(other, page.as_ptr(), page.len()) };
            assert!(
                spin(api, Duration::from_secs(60), |e| e.iter().filter(|&&k| k == abi::EV_LOADED).count() >= 2
                    && e.contains(&abi::EV_FRAME)),
                "both pages load (round {round})"
            );
            settle(api, 300);
            let held = font_files_held();
            unsafe { (api.view_drop)(other) };
            eprintln!("round {round}: {held} font files held with two views");
            assert_eq!(held, 1, "still one copy (round {round})");
        }
        unsafe { (api.view_drop)(view) };
        let start = Instant::now();
        while font_files_held() != 0 && start.elapsed() < Duration::from_secs(10) {
            settle(api, 50);
        }
        eprintln!("after the last view: {} font files held", font_files_held());
        assert_eq!(font_files_held(), 0, "freed with the last view");
    }
    #[cfg(not(windows))]
    unsafe { (api.view_drop)(view) };
    unsafe { (api.stop)() };
}

/// Spins Servo for `ms` milliseconds.
fn settle(api: &abi::Api, ms: u64) {
    let until = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < until {
        unsafe { (api.spin)() };
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// A BGRA frame as an RGB PNG with stored (uncompressed) deflate blocks.
fn png_from_bgra(px: &[u8], width: u32, height: u32, stride: u32) -> Vec<u8> {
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
    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend((data.len() as u32).to_be_bytes());
        let start = out.len();
        out.extend(kind);
        out.extend(data);
        let crc = crc32(&out[start..]);
        out.extend(crc.to_be_bytes());
    }
    let mut raw = Vec::with_capacity(((width * 3 + 1) * height) as usize);
    for y in 0..height {
        raw.push(0);
        for x in 0..width {
            let p = &px[(y * stride + x * 4) as usize..][..4];
            raw.extend([p[2], p[1], p[0]]);
        }
    }
    let mut z = vec![0x78, 0x01];
    let blocks: Vec<&[u8]> = raw.chunks(65535).collect();
    for (i, b) in blocks.iter().enumerate() {
        z.push((i + 1 == blocks.len()) as u8);
        z.extend((b.len() as u16).to_le_bytes());
        z.extend((!(b.len() as u16)).to_le_bytes());
        z.extend(*b);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &x in &raw {
        a = (a + x as u32) % 65521;
        b = (b + a) % 65521;
    }
    z.extend(((b << 16) | a).to_be_bytes());
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = Vec::new();
    ihdr.extend(width.to_be_bytes());
    ihdr.extend(height.to_be_bytes());
    ihdr.extend([8, 2, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &z);
    chunk(&mut out, b"IEND", &[]);
    out
}
