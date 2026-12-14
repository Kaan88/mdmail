//! Memory profiler test for `mdmail_servo`: measures Working Set, committed Private Bytes
//! (`PROCESS_MEMORY_COUNTERS_EX::PrivateUsage` on Windows), and thread count across view
//! creation, loading, 7-view conversation (1 main + 6 cards), card drop, 30 sequential loads,
//! and full teardown. Separate test binary (one Servo per process).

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

fn spin_for(api: &abi::Api, dur: Duration) {
    let end = Instant::now() + dur;
    while Instant::now() < end {
        unsafe { (api.spin)() };
        EVENTS.with(|e| e.borrow_mut().clear());
        std::thread::sleep(Duration::from_millis(5));
    }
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

    // Create 1st view (before load: measures RenderingContext creation cost alone)
    let main_v = unsafe { (api.view_new)(900, 700, 1.0) };
    assert_ne!(main_v, 0);
    let m_v1_new = log_step("2_view1_new_before_load", m_start);

    // Load and paint 1st view
    let h0 = card_html(0);
    let s0 = unsafe { (api.load)(main_v, h0.as_ptr(), h0.len()) };
    wait_views(api, &[(main_v, s0)], Duration::from_secs(30));
    let m_v1_live = log_step("3_view1_loaded_painted", m_v1_new);

    // Create 6 card views (matching mdmail POOL_MAX=6) BEFORE loading
    let mut cards = Vec::new();
    for _ in 0..6 {
        let v = unsafe { (api.view_new)(800, 400, 1.0) };
        assert_ne!(v, 0);
        cards.push(v);
    }
    let m_c6_new = log_step("4_plus6_cards_new_before_load", m_v1_live);

    // Load and paint all 6 card views
    let mut wait_list = Vec::new();
    for (idx, &v) in cards.iter().enumerate() {
        let h = card_html(idx + 1);
        let s = unsafe { (api.load)(v, h.as_ptr(), h.len()) };
        wait_list.push((v, s));
    }
    wait_views(api, &wait_list, Duration::from_secs(60));
    let m_c6_live = log_step("5_7views_all_loaded_painted", m_c6_new);

    // Hide the 6 card views (like leaving conversation without dropping)
    for &v in &cards {
        unsafe { (api.set_visible)(v, false) };
    }
    spin_for(api, Duration::from_millis(300));
    let m_c6_hidden = log_step("6_6cards_hidden", m_c6_live);

    // Drop the 6 card views and spin so Servo tears down pipelines/painters
    for v in cards.drain(..) {
        unsafe { (api.view_drop)(v) };
    }
    spin_for(api, Duration::from_millis(800));
    let m_c6_dropped = log_step("7_6cards_dropped_spin800ms", m_c6_hidden);

    // Load 30 distinct HTML messages sequentially in main_v
    for i in 0..30 {
        let h = card_html(100 + i);
        let s = unsafe { (api.load)(main_v, h.as_ptr(), h.len()) };
        wait_views(api, &[(main_v, s)], Duration::from_secs(30));
    }
    spin_for(api, Duration::from_millis(400));
    let m_after_30 = log_step("8_after_30_loads_in_main", m_c6_dropped);

    // Drop main view and spin
    unsafe { (api.view_drop)(main_v) };
    spin_for(api, Duration::from_millis(1000));
    let m_all_dropped = log_step("9_all_views_dropped_spin1s", m_after_30);

    // Reopen a fresh view after full teardown to verify shared context reuse across Painter drop
    let v_again = unsafe { (api.view_new)(800, 500, 1.0) };
    assert_ne!(v_again, 0);
    let h_again = card_html(999);
    let s_again = unsafe { (api.load)(v_again, h_again.as_ptr(), h_again.len()) };
    wait_views(api, &[(v_again, s_again)], Duration::from_secs(30));
    let m_reopened = log_step("10_reopened_1view_after_drop", m_all_dropped);
    unsafe { (api.view_drop)(v_again) };
    spin_for(api, Duration::from_millis(800));
    let _m_final = log_step("11_reopened_dropped_spin800ms", m_reopened);
}
