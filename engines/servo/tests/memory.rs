//! Memory profiler and correctness test for `mdmail_servo`:
//! - Verifies frame identity with distinct colours across mixed view sizes, resize, hide/show,
//!   and pooled context reuse (no cross-view pixel leakage or cross-view resize).
//! - Verifies `abi.rs` frame-buffer lifetime across `set_visible(false)` until next `frame()`.
//! - Verifies idle views stop producing `EV_FRAME` events.
//! - Verifies rapid load replacements emit `EV_LOADED` for the final serial exactly once.
//! - Verifies hard `MAX_CONTEXTS = 8` cap (9th simultaneous `view_new` returns `0` until a view
//!   drops) and flat steady-state private memory across repeated 7-view and 8-view open/drop
//!   cycles (contexts are never destroyed while the engine runs).
//! - Profiles Working Set, committed Private Bytes (`PrivateUsage`), and thread count across
//!   30 sequential loads and full teardown.
//! Separate test binary (one Servo per process).

use std::cell::RefCell;
use std::collections::HashSet;
use std::ffi::c_void;
use std::time::{Duration, Instant};

use mdmail_servo::abi;

#[derive(Debug, Clone)]
struct Ev {
    view: u64,
    kind: u32,
    value: i64,
}

thread_local! {
    static EVENTS: RefCell<Vec<Ev>> = const { RefCell::new(Vec::new()) };
}

unsafe extern "C" fn wake(_: *mut c_void) {}
unsafe extern "C" fn event(_: *mut c_void, view: u64, kind: u32, value: i64, _text: *const u8, _len: usize) {
    EVENTS.with(|e| e.borrow_mut().push(Ev { view, kind, value }));
}

#[derive(Debug, Clone, Copy, Default)]
struct MemSample {
    ws_mib: f64,
    private_mib: f64,
    peak_ws_mib: f64,
    threads: u32,
}

#[cfg(windows)]
fn sample_mem() -> MemSample {
    #[repr(C)]
    #[derive(Default)]
    struct CountersEx {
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
        private_usage: usize,
    }
    #[repr(C)]
    struct ProcessEntry32W {
        dw_size: u32,
        cnt_usage: u32,
        th32_process_id: u32,
        th32_default_heap_id: usize,
        th32_module_id: u32,
        cnt_threads: u32,
        th32_parent_process_id: u32,
        pc_pri_class_base: i32,
        dw_flags: u32,
        sz_exe_file: [u16; 260],
    }
    const TH32CS_SNAPPROCESS: u32 = 0x0000_0002;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn GetCurrentProcessId() -> u32;
        fn K32GetProcessMemoryInfo(process: *mut c_void, counters: *mut CountersEx, cb: u32) -> i32;
        fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> *mut c_void;
        fn Process32FirstW(snap: *mut c_void, entry: *mut ProcessEntry32W) -> i32;
        fn Process32NextW(snap: *mut c_void, entry: *mut ProcessEntry32W) -> i32;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }
    let mut c = CountersEx { cb: std::mem::size_of::<CountersEx>() as u32, ..Default::default() };
    let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) };
    let mut threads = 0u32;
    let me = unsafe { GetCurrentProcessId() };
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if !snap.is_null() && snap != (-1isize as *mut c_void) {
        let mut pe: ProcessEntry32W = unsafe { std::mem::zeroed() };
        pe.dw_size = std::mem::size_of::<ProcessEntry32W>() as u32;
        if unsafe { Process32FirstW(snap, &mut pe) } != 0 {
            loop {
                if pe.th32_process_id == me {
                    threads = pe.cnt_threads;
                    break;
                }
                if unsafe { Process32NextW(snap, &mut pe) } == 0 {
                    break;
                }
            }
        }
        unsafe { CloseHandle(snap) };
    }
    let mib = 1024.0 * 1024.0;
    if ok != 0 {
        MemSample {
            ws_mib: c.working_set_size as f64 / mib,
            private_mib: c.private_usage as f64 / mib,
            peak_ws_mib: c.peak_working_set_size as f64 / mib,
            threads,
        }
    } else {
        MemSample::default()
    }
}

#[cfg(not(windows))]
fn sample_mem() -> MemSample {
    let ws_mib = std::fs::read_to_string("/proc/self/statm")
        .ok()
        .and_then(|s| s.split_whitespace().nth(1)?.parse::<usize>().ok())
        .map(|pages| (pages * 4096) as f64 / (1024.0 * 1024.0))
        .unwrap_or(0.0);
    MemSample { ws_mib, private_mib: ws_mib, peak_ws_mib: ws_mib, threads: 0 }
}

fn log_step(label: &str, base: MemSample) -> MemSample {
    let m = sample_mem();
    eprintln!(
        "{label:<32} | WS={:6.1}M (d{:+6.1}M) | Priv={:6.1}M (d{:+6.1}M) | PeakWS={:6.1}M | Thr={:3}",
        m.ws_mib,
        m.ws_mib - base.ws_mib,
        m.private_mib,
        m.private_mib - base.private_mib,
        m.peak_ws_mib,
        m.threads,
    );
    m
}

fn spin_for(api: &abi::Api, dur: Duration) -> Vec<Ev> {
    let mut collected = Vec::new();
    let end = Instant::now() + dur;
    while Instant::now() < end {
        unsafe { (api.spin)() };
        EVENTS.with(|e| collected.append(&mut *e.borrow_mut()));
        std::thread::sleep(Duration::from_millis(5));
    }
    collected
}

fn wait_views(api: &abi::Api, views: &[(u64, u64)], timeout: Duration) {
    let mut loaded: HashSet<u64> = HashSet::new();
    let mut framed: HashSet<u64> = HashSet::new();
    let deadline = Instant::now() + timeout;
    while (loaded.len() < views.len() || framed.len() < views.len()) && Instant::now() < deadline {
        unsafe { (api.spin)() };
        let batch = EVENTS.with(|e| std::mem::take(&mut *e.borrow_mut()));
        for ev in batch {
            if let Some(&(_, want_serial)) = views.iter().find(|&&(v, _)| v == ev.view) {
                if ev.kind == abi::EV_LOADED && ev.value as u64 == want_serial {
                    loaded.insert(ev.view);
                } else if ev.kind == abi::EV_FRAME && loaded.contains(&ev.view) {
                    framed.insert(ev.view);
                }
            }
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(loaded.len(), views.len(), "all views loaded");
    assert_eq!(framed.len(), views.len(), "all views framed");
    for &(v, _) in views {
        let mut f = abi::Frame::EMPTY;
        assert!(unsafe { (api.frame)(v, &mut f) }, "view {v} has frame");
    }
}

fn wait_frame(api: &abi::Api, view: u64, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        unsafe { (api.spin)() };
        let batch = EVENTS.with(|e| std::mem::take(&mut *e.borrow_mut()));
        if batch.iter().any(|ev| ev.view == view && ev.kind == abi::EV_FRAME) {
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("view {view} did not emit EV_FRAME in time");
}

fn solid_html(hex: &str) -> String {
    format!("<!doctype html><html><head><meta charset=utf-8><style>html,body{{margin:0;width:100%;height:100%;background:{hex}}}</style></head><body></body></html>")
}

/// Spins until view `v`'s frame has dimensions `(want_w, want_h)` and center pixel matching `rgb`.
fn wait_solid_frame(api: &abi::Api, v: u64, want_w: u32, want_h: u32, rgb: [u8; 3], timeout: Duration, label: &str) -> abi::Frame {
    let deadline = Instant::now() + timeout;
    let mut last = None;
    let near = |got: u8, want: u8| got.abs_diff(want) <= 4;
    while Instant::now() < deadline {
        unsafe { (api.spin)() };
        EVENTS.with(|e| e.borrow_mut().clear());
        let mut f = abi::Frame::EMPTY;
        if unsafe { (api.frame)(v, &mut f) } && f.width == want_w && f.height == want_h && !f.pixels.is_null() && f.stride >= f.width * 4 {
            let cx = (f.width / 2) as usize;
            let cy = (f.height / 2) as usize;
            let offset = cy * f.stride as usize + cx * 4;
            let px = unsafe { std::slice::from_raw_parts(f.pixels.add(offset), 4) };
            let [b, g, r, a] = [px[0], px[1], px[2], px[3]];
            last = Some(((f.width, f.height), [b, g, r, a]));
            if near(r, rgb[0]) && near(g, rgb[1]) && near(b, rgb[2]) && a >= 250 {
                return f;
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("{label}: timed out waiting for ({want_w}x{want_h}) RGB {rgb:?}; last={last:?}");
}

/// Reads view `v`'s frame immediately (without spinning) and asserts dimensions and center pixel.
fn assert_solid_frame(api: &abi::Api, v: u64, want_w: u32, want_h: u32, rgb: [u8; 3], label: &str) -> abi::Frame {
    let mut f = abi::Frame::EMPTY;
    assert!(unsafe { (api.frame)(v, &mut f) }, "{label}: frame available");
    assert_eq!((f.width, f.height), (want_w, want_h), "{label}: frame size matches view");
    assert!(!f.pixels.is_null() && f.stride >= f.width * 4, "{label}: valid pixel pointer and stride");
    let cx = (f.width / 2) as usize;
    let cy = (f.height / 2) as usize;
    let offset = cy * f.stride as usize + cx * 4;
    let px = unsafe { std::slice::from_raw_parts(f.pixels.add(offset), 4) };
    // BGRA premultiplied
    let [b, g, r, a] = [px[0], px[1], px[2], px[3]];
    let near = |got: u8, want: u8| got.abs_diff(want) <= 4;
    assert!(
        near(r, rgb[0]) && near(g, rgb[1]) && near(b, rgb[2]) && a >= 250,
        "{label}: expected RGB {rgb:?}, got BGRA [{b}, {g}, {r}, {a}]"
    );
    f
}

fn card_html(i: usize) -> String {
    let paras: String = (0..8)
        .map(|p| format!("<p>Message #{i} paragraph {p}: The quick brown fox jumps over the lazy dog.</p>"))
        .collect();
    format!(
        "<!doctype html><html><head><meta charset=utf-8><style>body{{margin:0;padding:8px;font-family:Segoe UI,sans-serif;background:#202020;color:#eee}}</style></head>\
         <body><h3>Card {i}</h3>{paras}<table><tr><th>Item</th><th>Val</th></tr><tr><td>Metric {i}</td><td>{}</td></tr></table></body></html>",
        1000 + i * 37
    )
}

#[test]
fn profile_private_memory_lifecycle() {
    if std::env::var_os("XDG_RUNTIME_DIR").is_none() {
        unsafe { std::env::set_var("XDG_RUNTIME_DIR", std::env::temp_dir()) };
    }
    let api = unsafe { &*mdmail_servo::mdmail_servo_api() };
    assert_eq!(api.version, abi::ABI_VERSION);
    let host = abi::Host { ctx: std::ptr::null_mut(), wake, event };

    let m0 = log_step("0_initial", MemSample::default());
    assert!(unsafe { (api.start)(&host) }, "servo starts");
    let m_start = log_step("1_servo_started", m0);

    // --- Phase A: Frame identity (distinct colours, mixed sizes, hide/show, resize, ABI lifetime, idle quiet, rapid loads) ---
    let va = unsafe { (api.view_new)(640, 320, 1.0) };
    let vb = unsafe { (api.view_new)(480, 240, 1.0) };
    let vc = unsafe { (api.view_new)(360, 420, 1.0) };
    assert!(va != 0 && vb != 0 && vc != 0);

    let ha = solid_html("#cc2222");
    let hb = solid_html("#22aa33");
    let hc = solid_html("#2244cc");
    let sa = unsafe { (api.load)(va, ha.as_ptr(), ha.len()) };
    let sb = unsafe { (api.load)(vb, hb.as_ptr(), hb.len()) };
    let sc = unsafe { (api.load)(vc, hc.as_ptr(), hc.len()) };
    wait_views(api, &[(va, sa), (vb, sb), (vc, sc)], Duration::from_secs(30));

    wait_solid_frame(api, va, 640, 320, [0xcc, 0x22, 0x22], Duration::from_secs(10), "view A initial");
    wait_solid_frame(api, vb, 480, 240, [0x22, 0xaa, 0x33], Duration::from_secs(10), "view B initial");
    wait_solid_frame(api, vc, 360, 420, [0x22, 0x44, 0xcc], Duration::from_secs(10), "view C initial");

    // Idle views must stop producing frames once settled (SMEM-1).
    let _ = spin_for(api, Duration::from_millis(200));
    let idle_evs = spin_for(api, Duration::from_millis(400));
    let idle_frames = idle_evs.iter().filter(|e| e.kind == abi::EV_FRAME).count();
    assert_eq!(idle_frames, 0, "idle views must stop producing EV_FRAME events");

    // Hide B and verify its published frame stays valid until the next `frame` call (SMEM-8).
    let prev_b = assert_solid_frame(api, vb, 480, 240, [0x22, 0xaa, 0x33], "view B before hide");
    unsafe { (api.set_visible)(vb, false) };
    let b_mid = (prev_b.height / 2) as usize * prev_b.stride as usize + (prev_b.width / 2) as usize * 4;
    let b_px = unsafe { std::slice::from_raw_parts(prev_b.pixels.add(b_mid), 4) };
    assert!(b_px[1].abs_diff(0xaa) <= 4 && b_px[3] >= 250, "SMEM-8: frame buffer stays valid across set_visible(false)");
    let mut f_hidden = abi::Frame::EMPTY;
    assert!(!unsafe { (api.frame)(vb, &mut f_hidden) }, "hidden view releases buffer and returns false on frame()");

    // Resize A independently; verify C keeps its own size & colour (SMEM-3) and A updates.
    unsafe { (api.resize)(va, 500, 300, 1.0) };
    wait_solid_frame(api, va, 500, 300, [0xcc, 0x22, 0x22], Duration::from_secs(10), "view A resized");
    assert_solid_frame(api, vc, 360, 420, [0x22, 0x44, 0xcc], "view C unaffected by A resize");

    // Show B again; verify it paints its own colour and original dimensions (SMEM-2/3).
    unsafe { (api.set_visible)(vb, true) };
    wait_frame(api, vb, Duration::from_secs(10));
    wait_solid_frame(api, vb, 480, 240, [0x22, 0xaa, 0x33], Duration::from_secs(10), "view B after show");

    // Drop A, B, C (contexts return to pool) and verify a fresh view reusing a pooled context
    // never exposes previous pixels before painting its own load (SMEM-2).
    for v in [va, vb, vc] {
        unsafe { (api.view_drop)(v) };
    }
    let _ = spin_for(api, Duration::from_millis(400));

    let vd = unsafe { (api.view_new)(400, 260, 1.0) };
    assert_ne!(vd, 0);
    let mut f_pre = abi::Frame::EMPTY;
    assert!(!unsafe { (api.frame)(vd, &mut f_pre) }, "reused context has no frame before load");
    let hd = solid_html("#ddcc22");
    let sd = unsafe { (api.load)(vd, hd.as_ptr(), hd.len()) };
    assert!(!unsafe { (api.frame)(vd, &mut f_pre) }, "reused context has no frame before paint");
    wait_views(api, &[(vd, sd)], Duration::from_secs(30));
    wait_solid_frame(api, vd, 400, 260, [0xdd, 0xcc, 0x22], Duration::from_secs(10), "view D on reused pooled context");

    // Rapid replacement reloads (SMEM-14): fire 3 rapid loads without waiting in between and
    // verify the final serial emits EV_LOADED exactly once and paints the final colour.
    EVENTS.with(|e| e.borrow_mut().clear());
    let hr1 = solid_html("#aa33aa");
    let hr2 = solid_html("#33aaaa");
    let hr3 = solid_html("#44bb66");
    let s1 = unsafe { (api.load)(vd, hr1.as_ptr(), hr1.len()) };
    unsafe { (api.spin)() };
    let s2 = unsafe { (api.load)(vd, hr2.as_ptr(), hr2.len()) };
    let s3 = unsafe { (api.load)(vd, hr3.as_ptr(), hr3.len()) };
    assert!(s1 < s2 && s2 < s3);
    let mut final_loaded = 0usize;
    let deadline = Instant::now() + Duration::from_secs(30);
    while final_loaded == 0 && Instant::now() < deadline {
        unsafe { (api.spin)() };
        for ev in EVENTS.with(|e| std::mem::take(&mut *e.borrow_mut())) {
            if ev.view == vd && ev.kind == abi::EV_LOADED && ev.value as u64 == s3 {
                final_loaded += 1;
            }
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let extra = spin_for(api, Duration::from_millis(250));
    final_loaded += extra.iter().filter(|e| e.view == vd && e.kind == abi::EV_LOADED && e.value as u64 == s3).count();
    assert_eq!(final_loaded, 1, "SMEM-14: final rapid-replacement serial must emit EV_LOADED exactly once");
    wait_solid_frame(api, vd, 400, 260, [0x44, 0xbb, 0x66], Duration::from_secs(10), "view D after rapid replacement");

    unsafe { (api.view_drop)(vd) };
    let _ = spin_for(api, Duration::from_millis(500));

    // --- Phase B: Repeated 4-view open/drop cycles (1 main + 3 cards = SERVO_POOL_MAX) ---
    let mut prev = m_start;
    let mut c4_drops = Vec::new();
    for cycle in 1..=5usize {
        let mut vs = Vec::new();
        let mut wl = Vec::new();
        for slot in 0..4usize {
            let (w, h) = if slot == 0 { (900, 700) } else { (800, 400) };
            let v = unsafe { (api.view_new)(w, h, 1.0) };
            assert_ne!(v, 0);
            let html = card_html(cycle * 10 + slot);
            let ser = unsafe { (api.load)(v, html.as_ptr(), html.len()) };
            vs.push(v);
            wl.push((v, ser));
        }
        wait_views(api, &wl, Duration::from_secs(45));
        let m_live = log_step(&format!("cycle{cycle}_4views_live"), prev);
        for v in vs {
            unsafe { (api.view_drop)(v) };
        }
        let _ = spin_for(api, Duration::from_millis(600));
        let m_drop = log_step(&format!("cycle{cycle}_4views_dropped"), m_live);
        c4_drops.push(m_drop);
        prev = m_drop;
    }

    // --- Phase C: Repeated 7-view open/drop cycles (SMEM-12: overflow contexts pooled, never destroyed) ---
    let mut c7_drops = Vec::new();
    for cycle in 1..=5usize {
        let mut vs = Vec::new();
        let mut wl = Vec::new();
        for slot in 0..7usize {
            let (w, h) = if slot == 0 { (900, 700) } else { (800, 400) };
            let v = unsafe { (api.view_new)(w, h, 1.0) };
            assert_ne!(v, 0);
            let html = card_html(100 + cycle * 10 + slot);
            let ser = unsafe { (api.load)(v, html.as_ptr(), html.len()) };
            vs.push(v);
            wl.push((v, ser));
        }
        wait_views(api, &wl, Duration::from_secs(60));
        let m_live = log_step(&format!("cycle{cycle}_7views_live"), prev);
        for v in vs {
            unsafe { (api.view_drop)(v) };
        }
        let _ = spin_for(api, Duration::from_millis(700));
        let m_drop = log_step(&format!("cycle{cycle}_7views_dropped"), m_live);
        c7_drops.push(m_drop);
        prev = m_drop;
    }
    let c7_steady = c7_drops[4].private_mib - c7_drops[2].private_mib;
    eprintln!(
        "7view_cycles_summary             | c1={:.1}M -> c3={:.1}M -> c5={:.1}M | steady(3->5)={c7_steady:+.1}M",
        c7_drops[0].private_mib, c7_drops[2].private_mib, c7_drops[4].private_mib,
    );
    assert!(
        c7_steady < 25.0,
        "SMEM-12: 7-view cycles kept growing after warmup ({:.1} -> {:.1} MiB, {c7_steady:+.1} MiB)",
        c7_drops[2].private_mib, c7_drops[4].private_mib,
    );

    // --- Phase D: Hard MAX_CONTEXTS = 8 cap + repeated 8-view open/drop cycles ---
    let mut c8_drops = [0.0; 8];
    for cycle in 1..=c8_drops.len() {
        let mut vs = Vec::new();
        let mut wl = Vec::new();
        for slot in 0..8usize {
            let (w, h) = if slot == 0 { (900, 700) } else { (800, 400) };
            let v = unsafe { (api.view_new)(w, h, 1.0) };
            assert_ne!(v, 0, "view {slot} within MAX_CONTEXTS=8 succeeds");
            let html = card_html(200 + cycle * 10 + slot);
            let ser = unsafe { (api.load)(v, html.as_ptr(), html.len()) };
            vs.push(v);
            wl.push((v, ser));
        }
        if cycle == 1 {
            // 9th concurrent view must be refused while all 8 contexts are in use.
            assert_eq!(unsafe { (api.view_new)(800, 400, 1.0) }, 0, "SMEM-12: 9th live view refused at MAX_CONTEXTS=8");
        }
        wait_views(api, &wl, Duration::from_secs(60));
        let m_live = log_step(&format!("cycle{cycle}_8views_live"), prev);
        for v in vs {
            unsafe { (api.view_drop)(v) };
        }
        // At the cap, deferred frees can still be in flight at 700 ms. Give every
        // cycle the same settling time before sampling private bytes.
        let _ = spin_for(api, Duration::from_secs(2));
        let m_drop = log_step(&format!("cycle{cycle}_8views_dropped"), m_live);
        c8_drops[cycle - 1] = m_drop.private_mib;
        prev = m_drop;
    }
    // Discard two warm-up cycles. Compare disjoint windows so a single noisy
    // post-drop sample cannot dominate either endpoint of the growth check.
    let median = |mut samples: [f64; 3]| {
        samples.sort_by(f64::total_cmp);
        samples[1]
    };
    let [_, _, a, b, c, d, e, f] = c8_drops;
    let (early, late) = (median([a, b, c]), median([d, e, f]));
    let c8_steady = late - early;
    let c8_last = f;
    eprintln!(
        "8view_cycles_summary             | median(3..5)={early:.1}M -> median(6..8)={late:.1}M | steady={c8_steady:+.1}M",
    );
    assert!(
        c8_last < 620.0,
        "SMEM-12: post-drop private memory after 8-view cycles ({c8_last:.1} MiB) exceeded bound (620 MiB)"
    );
    assert!(
        c8_steady < 25.0,
        "SMEM-12: 8-view cycles kept growing after warmup ({:.1} -> {:.1} MiB, {c8_steady:+.1} MiB)",
        early, late,
    );

    // --- Phase E: 30 sequential loads in 1 pooled view + full teardown ---
    let main_v = unsafe { (api.view_new)(900, 700, 1.0) };
    assert_ne!(main_v, 0, "pooled context available immediately after 8-view drop");
    let m_main_start = log_step("main_reopened_before_30", prev);
    for i in 0..30 {
        let h = card_html(500 + i);
        let s = unsafe { (api.load)(main_v, h.as_ptr(), h.len()) };
        wait_views(api, &[(main_v, s)], Duration::from_secs(30));
    }
    let _ = spin_for(api, Duration::from_millis(400));
    let m_after_30 = log_step("after_30_loads_in_main", m_main_start);
    assert!(
        m_after_30.private_mib <= m_main_start.private_mib + 40.0,
        "30 sequential loads grew private memory unexpectedly ({:.1} -> {:.1} MiB)",
        m_main_start.private_mib,
        m_after_30.private_mib,
    );
    unsafe { (api.view_drop)(main_v) };
    let _ = spin_for(api, Duration::from_millis(800));
    let _m_final = log_step("final_all_views_dropped", m_after_30);
    let _ = c4_drops;
}
