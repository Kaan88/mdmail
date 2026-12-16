//! Step 6 (docs/SERVO-READER-PLAN.md): measure 20 conversation cards on the shared Servo
//! instance, respecting the hard `MAX_CONTEXTS = 8` concurrent view cap by sliding an 8-view
//! window across all 20 cards. Separate test binary (one Servo per process).

use std::cell::RefCell;
use std::collections::HashSet;
use std::ffi::c_void;
use std::time::{Duration, Instant};

use mdmail_servo::abi;

const CARDS: usize = 20;
const MAX_LIVE: usize = 8;

#[derive(Debug, Clone)]
struct Ev {
    view: u64,
    kind: u32,
}

thread_local! {
    static EVENTS: RefCell<Vec<Ev>> = const { RefCell::new(Vec::new()) };
}

unsafe extern "C" fn wake(_: *mut c_void) {}
unsafe extern "C" fn event(_: *mut c_void, view: u64, kind: u32, _value: i64, _text: *const u8, _len: usize) {
    EVENTS.with(|e| e.borrow_mut().push(Ev { view, kind }));
}

#[cfg(windows)]
fn rss_mib() -> Option<f64> {
    #[repr(C)]
    #[derive(Default)]
    struct Counters {
        cb: u32,
        page_fault_count: u32,
        peak_working_set_size: usize,
        working_set_size: usize,
        quota_peak_paged_pool_usage: usize,
        quota_paged_pool_usage: usize,
        quota_peak_non_paged_pool_usage: usize,
        quota_non_paged_pool_usage: usize,
        pagefile_usage: usize,
        peak_pagefile_usage: usize,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn K32GetProcessMemoryInfo(process: *mut c_void, counters: *mut Counters, cb: u32) -> i32;
    }
    let mut c = Counters { cb: std::mem::size_of::<Counters>() as u32, ..Default::default() };
    let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) };
    (ok != 0).then_some(c.working_set_size as f64 / (1024.0 * 1024.0))
}

#[cfg(target_os = "linux")]
fn rss_mib() -> Option<f64> {
    let s = std::fs::read_to_string("/proc/self/statm").ok()?;
    let pages: usize = s.split_whitespace().nth(1)?.parse().ok()?;
    Some((pages * 4096) as f64 / (1024.0 * 1024.0))
}

#[cfg(not(any(windows, target_os = "linux")))]
fn rss_mib() -> Option<f64> {
    None
}

#[test]
fn twenty_cards_open_on_one_servo() {
    if std::env::var_os("XDG_RUNTIME_DIR").is_none() {
        unsafe { std::env::set_var("XDG_RUNTIME_DIR", std::env::temp_dir()) };
    }
    let api = unsafe { &*mdmail_servo::mdmail_servo_api() };
    assert_eq!(api.version, abi::ABI_VERSION);
    let host = abi::Host { ctx: std::ptr::null_mut(), wake, event };
    let rss0 = rss_mib();
    assert!(unsafe { (api.start)(&host) }, "servo starts");
    let rss_after_start = rss_mib();

    let t0 = Instant::now();
    let mut total_frame_bytes = 0usize;
    let mut peak_live_rss = rss_after_start;
    let mut checked_cap = false;

    for batch_start in (0..CARDS).step_by(MAX_LIVE) {
        let batch_end = (batch_start + MAX_LIVE).min(CARDS);
        let batch_len = batch_end - batch_start;
        let mut views = Vec::with_capacity(batch_len);
        for i in batch_start..batch_end {
            let v = unsafe { (api.view_new)(800, 300, 1.0) };
            assert_ne!(v, 0, "card {i} created");
            let r = 40 + (i * 9) % 200;
            let g = 80 + (i * 13) % 150;
            let html = format!(
                "<!doctype html><html><head><meta charset=utf-8><style>html,body{{margin:0;background:rgb({r},{g},180);font-family:sans-serif}}</style></head>\
<body><h3>Card {i}</h3><p>Conversation message {i} rendered on the shared Servo instance.</p><table><tr><td>A</td><td>{i}</td></tr></table></body></html>"
            );
            let serial = unsafe { (api.load)(v, html.as_ptr(), html.len()) };
            assert_eq!(serial, 1);
            views.push((i, v));
        }

        if !checked_cap && batch_len == MAX_LIVE {
            // Hard context cap (SMEM-12): a 9th simultaneous view must be refused until one drops.
            assert_eq!(unsafe { (api.view_new)(800, 300, 1.0) }, 0, "exceeding MAX_CONTEXTS returns 0");
            checked_cap = true;
        }

        let mut loaded = HashSet::new();
        let mut framed = HashSet::new();
        let deadline = Instant::now() + Duration::from_secs(90);
        while (loaded.len() < batch_len || framed.len() < batch_len) && Instant::now() < deadline {
            unsafe { (api.spin)() };
            let batch = EVENTS.with(|e| std::mem::take(&mut *e.borrow_mut()));
            for ev in batch {
                if ev.kind == abi::EV_LOADED {
                    loaded.insert(ev.view);
                } else if ev.kind == abi::EV_FRAME && loaded.contains(&ev.view) {
                    framed.insert(ev.view);
                }
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(loaded.len(), batch_len, "batch cards loaded (got {})", loaded.len());
        assert_eq!(framed.len(), batch_len, "batch cards painted after load (got {})", framed.len());

        // Wait briefly if any card's first post-load frame was still the blank white paint
        let color_deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let mut all_match = true;
            for &(i, v) in &views {
                let mut frame = abi::Frame::EMPTY;
                assert!(unsafe { (api.frame)(v, &mut frame) }, "card {v} has a frame");
                let px = unsafe { std::slice::from_raw_parts(frame.pixels, (frame.stride * frame.height) as usize) };
                let at = &px[(280 * frame.stride + 700 * 4) as usize..][..4];
                let r = (40 + (i * 9) % 200) as u8;
                let g = (80 + (i * 13) % 150) as u8;
                if at != [180, g, r, 255] {
                    all_match = false;
                    break;
                }
            }
            if all_match || Instant::now() >= color_deadline {
                break;
            }
            unsafe { (api.spin)() };
            std::thread::sleep(Duration::from_millis(5));
        }

        for &(i, v) in &views {
            let mut frame = abi::Frame::EMPTY;
            assert!(unsafe { (api.frame)(v, &mut frame) }, "card {v} has a frame");
            assert_eq!((frame.width, frame.height), (800, 300));
            // S01 regression: each card must read back its own GL context (distinct background colour),
            // not another card's pixels from the same spin.
            let px = unsafe { std::slice::from_raw_parts(frame.pixels, (frame.stride * frame.height) as usize) };
            let at = &px[(280 * frame.stride + 700 * 4) as usize..][..4];
            let r = (40 + (i * 9) % 200) as u8;
            let g = (80 + (i * 13) % 150) as u8;
            assert_eq!(at, [180, g, r, 255], "card {i} (view {v}) read back wrong BGRA pixel {at:?}, expected [180, {g}, {r}, 255]");
            total_frame_bytes += (frame.stride * frame.height) as usize;
        }
        if let Some(cur) = rss_mib() {
            peak_live_rss = Some(peak_live_rss.map_or(cur, |p| p.max(cur)));
        }

        for &(_, v) in &views {
            unsafe { (api.view_drop)(v) };
        }
        unsafe { (api.spin)() };
    }
    let elapsed = t0.elapsed();
    let rss_after_drop = rss_mib();

    eprintln!(
        "20 cards (batches of {MAX_LIVE}): elapsed={}ms ({:.1}ms/card), frame_bufs={:.1} MiB, rss_mib: start={:?} -> servo={:?} -> peak_live={:?} -> dropped={:?}",
        elapsed.as_millis(),
        elapsed.as_secs_f64() * 1000.0 / CARDS as f64,
        total_frame_bytes as f64 / (1024.0 * 1024.0),
        rss0.map(|v| (v * 10.0).round() / 10.0),
        rss_after_start.map(|v| (v * 10.0).round() / 10.0),
        peak_live_rss.map(|v| (v * 10.0).round() / 10.0),
        rss_after_drop.map(|v| (v * 10.0).round() / 10.0),
    );
}
