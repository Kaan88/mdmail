//! Memory profiler and correctness test for `mdmail_servo`:
//! - Verifies frame identity with distinct colours across mixed view sizes, resize, hide/show,
//!   and pooled context reuse (no cross-view pixel leakage or cross-view resize).
//! - Verifies `abi.rs` frame-buffer lifetime across `set_visible(false)` until next `frame()`.
//! - Verifies idle views stop producing `EV_FRAME` events.
//! - Verifies repeated open/load/paint/drop cycles at the live-view cap (4 views = 1 main + 3
//!   cards) keep committed private memory bounded without growing across cycles (context pool).
//! - Profiles Working Set, committed Private Bytes (`PrivateUsage`), and thread count across
//!   the full lifecycle (including 7-view conversation and 30 sequential loads).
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

    // --- Phase A: Frame identity (distinct colours, mixed sizes, hide/show, resize, ABI lifetime, idle quiet) ---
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
    // Buffer from before set_visible(false) is still intact until next `frame(vb)` or `view_drop(vb)`.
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
    unsafe { (api.view_drop)(vd) };
    let _ = spin_for(api, Duration::from_millis(500));

    // --- Phase B: Repeated open/drop cycles at live-view cap (4 views = 1 main + 3 cards) ---
    // Proves the context pool prevents leaked ANGLE devices from accumulating across cycles.
    let mut cycle_drops = Vec::new();
    let mut prev = m_start;
    for cycle in 1..=8usize {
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
        let _ = spin_for(api, Duration::from_millis(700));
        let m_drop = log_step(&format!("cycle{cycle}_4views_dropped"), m_live);
        cycle_drops.push(m_drop);
        prev = m_drop;
    }

    let first_drop = cycle_drops[0].private_mib;
    let steady_start = cycle_drops[4].private_mib;
    let last_drop = cycle_drops[7].private_mib;
    let total_growth = last_drop - first_drop;
    let steady_growth = last_drop - steady_start;
    eprintln!(
        "pool_cycles_summary              | cycle1_drop={first_drop:.1}M -> cycle5_drop={steady_start:.1}M -> cycle8_drop={last_drop:.1}M | total={total_growth:+.1}M | steady(5->8)={steady_growth:+.1}M"
    );
    // Bound after 36 total views created/dropped (Phase A + 8 cycles x 4 views); without context
    // pooling, 36 leaked WARP devices would commit >1.5 GiB private memory.
    assert!(
        last_drop < 340.0,
        "post-drop private memory ({last_drop:.1} MiB) exceeded bound (340 MiB)"
    );
    assert!(
        total_growth < 120.0,
        "post-drop private memory grew too much across 8 pooled cycles ({first_drop:.1} -> {last_drop:.1} MiB, +{total_growth:.1} MiB)"
    );
    assert!(
        steady_growth < 25.0,
        "steady-state post-drop private memory kept growing across cycles 5..8 ({steady_start:.1} -> {last_drop:.1} MiB, +{steady_growth:.1} MiB)"
    );

    // --- Phase C: 1 main + 6 cards + 30 sequential loads lifecycle profile ---
    let main_v = unsafe { (api.view_new)(900, 700, 1.0) };
    assert_ne!(main_v, 0);
    let m_v1_new = log_step("2_view1_new_before_load", prev);

    let h0 = card_html(0);
    let s0 = unsafe { (api.load)(main_v, h0.as_ptr(), h0.len()) };
    wait_views(api, &[(main_v, s0)], Duration::from_secs(30));
    let m_v1_live = log_step("3_view1_loaded_painted", m_v1_new);

    let mut cards = Vec::new();
    for _ in 0..6 {
        let v = unsafe { (api.view_new)(800, 400, 1.0) };
        assert_ne!(v, 0);
        cards.push(v);
    }
    let m_c6_new = log_step("4_plus6_cards_new_before_load", m_v1_live);

    let mut wait_list = Vec::new();
    for (idx, &v) in cards.iter().enumerate() {
        let h = card_html(idx + 1);
        let s = unsafe { (api.load)(v, h.as_ptr(), h.len()) };
        wait_list.push((v, s));
    }
    wait_views(api, &wait_list, Duration::from_secs(60));
    let m_c6_live = log_step("5_7views_all_loaded_painted", m_c6_new);

    for &v in &cards {
        unsafe { (api.set_visible)(v, false) };
        let mut f = abi::Frame::EMPTY;
        let _ = unsafe { (api.frame)(v, &mut f) };
    }
    let _ = spin_for(api, Duration::from_millis(300));
    let m_c6_hidden = log_step("6_6cards_hidden", m_c6_live);

    for v in cards.drain(..) {
        unsafe { (api.view_drop)(v) };
    }
    let _ = spin_for(api, Duration::from_millis(800));
    let m_c6_dropped = log_step("7_6cards_dropped_spin800ms", m_c6_hidden);

    for i in 0..30 {
        let h = card_html(100 + i);
        let s = unsafe { (api.load)(main_v, h.as_ptr(), h.len()) };
        wait_views(api, &[(main_v, s)], Duration::from_secs(30));
    }
    let _ = spin_for(api, Duration::from_millis(400));
    let m_after_30 = log_step("8_after_30_loads_in_main", m_c6_dropped);
    assert!(
        m_after_30.private_mib <= m_c6_dropped.private_mib + 30.0,
        "30 sequential loads grew private memory unexpectedly ({:.1} -> {:.1} MiB)",
        m_c6_dropped.private_mib,
        m_after_30.private_mib,
    );

    unsafe { (api.view_drop)(main_v) };
    let _ = spin_for(api, Duration::from_millis(1000));
    let _m_all_dropped = log_step("9_all_views_dropped_spin1s", m_after_30);
}
