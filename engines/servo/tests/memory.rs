//! Memory profiler and correctness test for `mdmail_servo`:
//! - Verifies frame identity with distinct colours across mixed view sizes, resize, hide/show,
//!   and pooled context reuse (no cross-view pixel leakage or cross-view resize).
//! - Verifies `abi.rs` frame-buffer lifetime across `set_visible(false)` until next `frame()`.
//! - Verifies idle views stop producing `EV_FRAME` events.
//! - Verifies rapid load replacements emit `EV_LOADED` for the final serial exactly once.
//! - Verifies hard `MAX_CONTEXTS = 8` cap (9th simultaneous `view_new` returns `0` until a view
//!   drops) and flat steady-state memory across repeated 7-view and 8-view open/drop
//!   cycles (contexts are never destroyed while the engine runs).
//! - Profiles working set, private memory (Windows commit, Linux private resident),
//!   and thread count across 30 sequential loads and full teardown.
//! Separate test binary (one Servo per process).

use std::cell::RefCell;
use std::collections::HashSet;
use std::ffi::c_void;
use std::io::Write;
use std::time::{Duration, Instant};

use mdmail_servo::abi;

const WINDOWS_HEAP_GROWTH_LIMIT_MIB: f64 = 8.0;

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
    allocated_heap_mib: Option<f64>,
}

#[cfg(windows)]
fn allocated_heap_mib() -> Option<f64> {
    use windows::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
    use windows::core::s;

    #[repr(C)]
    #[derive(Default)]
    struct HeapSummary {
        cb: u32,
        allocated: usize,
        committed: usize,
        reserved: usize,
        max_reserve: usize,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetProcessHeap() -> *mut c_void;
    }
    type Summarize = unsafe extern "system" fn(*mut c_void, u32, *mut HeapSummary) -> i32;
    static SUMMARIZE: std::sync::OnceLock<Option<Summarize>> = std::sync::OnceLock::new();
    // Resolve the function at runtime so the profiler still runs on older Windows builds.
    let summarize = (*SUMMARIZE.get_or_init(|| unsafe {
        let kernel32 = GetModuleHandleA(s!("kernel32.dll")).ok()?;
        let proc = GetProcAddress(kernel32, s!("HeapSummary"))?;
        Some(std::mem::transmute::<_, Summarize>(proc))
    }))?;
    let mut summary = HeapSummary { cb: size_of::<HeapSummary>() as u32, ..Default::default() };
    // SAFETY: the default heap stays valid for the process and the output has the documented layout.
    let ok = unsafe { summarize(GetProcessHeap(), 0, &mut summary) };
    (ok != 0).then_some(summary.allocated as f64 / (1024.0 * 1024.0))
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
    assert_ne!(ok, 0, "GetProcessMemoryInfo failed");
    MemSample {
        ws_mib: c.working_set_size as f64 / mib,
        private_mib: c.private_usage as f64 / mib,
        peak_ws_mib: c.peak_working_set_size as f64 / mib,
        threads,
        allocated_heap_mib: allocated_heap_mib(),
    }
}

#[cfg(target_os = "linux")]
fn sample_mem() -> MemSample {
    fn field(report: &str, key: &str) -> u64 {
        report.lines().find_map(|line| line.strip_prefix(key)?.split_whitespace().next()?.parse().ok())
            .unwrap_or_else(|| panic!("missing /proc field {key}"))
    }
    let maps = std::fs::read_to_string("/proc/self/smaps_rollup").expect("read smaps_rollup");
    let status = std::fs::read_to_string("/proc/self/status").expect("read status");
    // /proc reports KiB. statm's resident page count also includes shared mappings.
    MemSample {
        ws_mib: field(&maps, "Rss:") as f64 / 1024.0,
        private_mib: (field(&maps, "Private_Clean:") + field(&maps, "Private_Dirty:")) as f64 / 1024.0,
        peak_ws_mib: field(&status, "VmHWM:") as f64 / 1024.0,
        threads: field(&status, "Threads:") as u32,
        allocated_heap_mib: None,
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
fn sample_mem() -> MemSample {
    let ws_mib = std::fs::read_to_string("/proc/self/statm")
        .ok()
        .and_then(|s| s.split_whitespace().nth(1)?.parse::<usize>().ok())
        .map(|pages| (pages * 4096) as f64 / (1024.0 * 1024.0))
        .unwrap_or(0.0);
    MemSample { ws_mib, private_mib: ws_mib, peak_ws_mib: ws_mib, threads: 0, allocated_heap_mib: None }
}

fn settled_sample(label: &str, base: MemSample) -> MemSample {
    // Decommit free heap pages before measuring the whole process, as with malloc_trim.
    #[cfg(windows)]
    let before = {
        #[repr(C)]
        struct HeapOptimizeResourcesInformation {
            version: u32,
            flags: u32,
        }
        const HEAP_OPTIMIZE_RESOURCES: u32 = 3;
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn HeapSetInformation(heap: *mut c_void, class: u32, info: *const c_void, size: usize) -> i32;
        }

        let before = sample_mem();
        let info = HeapOptimizeResourcesInformation { version: 1, flags: 0 };
        // SAFETY: a null handle selects all process heaps and the buffer has the documented layout.
        let ok = unsafe {
            HeapSetInformation(std::ptr::null_mut(), HEAP_OPTIMIZE_RESOURCES, (&raw const info).cast(), size_of_val(&info))
        };
        assert_ne!(ok, 0, "HeapOptimizeResources failed: {}", std::io::Error::last_os_error());
        before
    };
    // Free pages in glibc arenas still count as private RSS. Record both sides
    // of the trim in this test process only. Live allocations cannot be trimmed.
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    let before = {
        unsafe extern "C" { fn malloc_trim(pad: usize) -> i32; }
        let before = sample_mem();
        // SAFETY: glibc's process-wide trim takes no pointers and is thread-safe.
        unsafe { malloc_trim(0) };
        before
    };
    let after = log_step(label, base);
    #[cfg(any(windows, all(target_os = "linux", target_env = "gnu")))]
    {
        // Keep the allocator evidence visible even when CI captures successful tests.
        let _ = writeln!(std::io::stderr(),
            "{label}: private {:.1} -> {:.1} MiB after trim ({:.1} reclaimed), RSS {:.1}, peak {:.1}, threads {}",
            before.private_mib, after.private_mib, before.private_mib - after.private_mib,
            after.ws_mib, after.peak_ws_mib, after.threads);
    }
    after
}

fn log_step(label: &str, base: MemSample) -> MemSample {
    let m = sample_mem();
    let heap = m.allocated_heap_mib.map(|size| format!(" | HeapLive={size:6.1}M")).unwrap_or_default();
    eprintln!(
        "{label:<32} | WS={:6.1}M (d{:+6.1}M) | Priv={:6.1}M (d{:+6.1}M) | PeakWS={:6.1}M | Thr={:3}{heap}",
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

// Compare two separated windows after the initial context and allocator warm-up.
fn check_growth(views: usize, drops: &[MemSample]) {
    fn median(mut samples: Vec<f64>) -> f64 {
        samples.sort_by(f64::total_cmp);
        samples[samples.len() / 2]
    }
    let early = &drops[6..13];
    let late_start = drops.len() - 7;
    let late = &drops[late_start..];
    let early_private = median(early.iter().map(|m| m.private_mib).collect());
    let late_private = median(late.iter().map(|m| m.private_mib).collect());
    let private_growth = late_private - early_private;
    let _ = writeln!(std::io::stderr(),
        "{views} views private: median(7..13)={early_private:.1} -> median({}..{})={late_private:.1} ({private_growth:+.1} MiB)",
        late_start + 1, drops.len());
    if views == 8 {
        let private = drops[23].private_mib;
        assert!(private < 620.0, "8-view post-drop private memory {private:.1} MiB exceeded 620 MiB");
    }

    // The default heap accounts for Stylo. The private-growth check also covers
    // other heaps, WARP allocations and direct virtual memory commits.
    let early_heap = early.iter().map(|m| m.allocated_heap_mib).collect::<Option<Vec<_>>>();
    let late_heap = late.iter().map(|m| m.allocated_heap_mib).collect::<Option<Vec<_>>>();
    if let (Some(early_heap), Some(late_heap)) = (early_heap, late_heap) {
        let early_heap = median(early_heap);
        let late_heap = median(late_heap);
        let growth = late_heap - early_heap;
        let _ = writeln!(std::io::stderr(),
            "{views} views allocated heap: {early_heap:.1} -> {late_heap:.1} ({growth:+.1} MiB)");
        assert!(growth < WINDOWS_HEAP_GROWTH_LIMIT_MIB,
            "{views}-view post-drop allocated heap growth {growth:+.1} MiB exceeded {WINDOWS_HEAP_GROWTH_LIMIT_MIB} MiB");
    }
    assert!(private_growth < 25.0, "{views}-view post-drop private growth {private_growth:+.1} MiB exceeded 25 MiB");
}

fn open_batch(api: &abi::Api, views: usize, cycle: usize) -> Vec<(u64, u64)> {
    let mut batch = Vec::with_capacity(views);
    for slot in 0..views {
        let (w, h) = if slot == 0 { (900, 700) } else { (800, 400) };
        let v = unsafe { (api.view_new)(w, h, 1.0) };
        assert_ne!(v, 0, "view {slot} of {views} in cycle {cycle}");
        let html = card_html(views * 1000 + cycle * 10 + slot);
        let serial = unsafe { (api.load)(v, html.as_ptr(), html.len()) };
        batch.push((v, serial));
    }
    if views == 8 {
        assert_eq!(unsafe { (api.view_new)(800, 400, 1.0) }, 0, "ninth view refused");
    }
    wait_views(api, &batch, Duration::from_secs(60));
    batch
}

fn drop_batch(api: &abi::Api, batch: Vec<(u64, u64)>) {
    for (view, _) in batch {
        unsafe { (api.view_drop)(view) };
    }
    let _ = spin_for(api, Duration::from_secs(2));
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

    // Warm the full Windows pool before taking the teardown baseline. Both samples
    // then include the same eight idle graphics devices.
    let warmed_contexts = if cfg!(windows) {
        drop_batch(api, open_batch(api, 8, 0));
        assert_eq!(mdmail_servo::engine::idle_pool_size(), Some(8), "warm-up must return the full pool");
        8
    } else {
        0
    };
    let before_multi_view = settled_sample("before_multi_view", m_start);

    // Exercise the normal card pool, overflow and the hard cap in the same process.
    let seven_view_cycles = std::env::var("MDMAIL_SERVO_MEMORY_7_VIEW_CYCLES")
        .map(|value| value.parse::<usize>().expect("parse 7-view cycle count"))
        .unwrap_or(24);
    assert!(seven_view_cycles >= 24, "the 7-view profile requires at least 24 cycles");
    let mut prev = before_multi_view;
    for views in [4, 7, 8] {
        let cycles = match views {
            4 => 5,
            7 => seven_view_cycles,
            _ => 24,
        };
        let mut drops = Vec::with_capacity(cycles);
        for cycle in 1..=cycles {
            let batch = open_batch(api, views, cycle);
            let live = log_step(&format!("cycle{cycle}_{views}views_live"), prev);
            drop_batch(api, batch);
            assert_eq!(mdmail_servo::engine::idle_pool_size(), Some(views.max(warmed_contexts)),
                "cycle {cycle}: every context must be exclusively pooled at 1x1");
            prev = settled_sample(&format!("cycle{cycle}_{views}views_dropped"), live);
            drops.push(prev);
        }
        if views >= 7 {
            check_growth(views, &drops);
        }
    }

    // --- Phase E: 30 sequential loads in 1 pooled view + full teardown ---
    let main_v = unsafe { (api.view_new)(900, 700, 1.0) };
    assert_ne!(main_v, 0, "pooled context available immediately after 8-view drop");
    let html = card_html(499);
    let serial = unsafe { (api.load)(main_v, html.as_ptr(), html.len()) };
    wait_views(api, &[(main_v, serial)], Duration::from_secs(30));
    let _ = spin_for(api, Duration::from_millis(400));
    let m_main_start = settled_sample("main_loaded_before_30", prev);
    for i in 0..30 {
        let h = card_html(500 + i);
        let s = unsafe { (api.load)(main_v, h.as_ptr(), h.len()) };
        wait_views(api, &[(main_v, s)], Duration::from_secs(30));
    }
    let _ = spin_for(api, Duration::from_millis(400));
    let m_after_30 = settled_sample("after_30_loads_in_main", m_main_start);
    let heap_growth = m_main_start.allocated_heap_mib.zip(m_after_30.allocated_heap_mib)
        .map(|(before, after)| after - before);
    if let Some(growth) = heap_growth {
        assert!(growth < WINDOWS_HEAP_GROWTH_LIMIT_MIB,
            "30 sequential loads grew allocated heap by {growth:+.1} MiB");
    } else {
        assert!(
            m_after_30.private_mib <= m_main_start.private_mib + 40.0,
            "30 sequential loads grew private memory unexpectedly ({:.1} -> {:.1} MiB)",
            m_main_start.private_mib,
            m_after_30.private_mib,
        );
    }
    unsafe { (api.view_drop)(main_v) };
    let _ = spin_for(api, Duration::from_millis(800));
    let m_final = settled_sample("final_all_views_dropped", before_multi_view);
    // Compare settled private commit across the entire multi-view and reload workload.
    if cfg!(windows) {
        assert!(
            m_final.private_mib <= before_multi_view.private_mib + 40.0,
            "post-drop private memory grew unexpectedly ({:.1} -> {:.1} MiB)",
            before_multi_view.private_mib,
            m_final.private_mib,
        );
    }
    assert_eq!(mdmail_servo::engine::idle_pool_size(), Some(8));
}
