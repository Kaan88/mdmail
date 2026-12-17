//! The automation channel's frame recorder (`rec start DIR`, `rec stop`, `rec mark TEXT`), for
//! frame-by-frame flicker hunts (`tools/flicker/`): every frame the window draws is written as a
//! PNG of the whole bitmap as presented (`f00012.png`), with the frame's QueryPerformanceCounter
//! time, its damage and how many draw calls made it in `frames.csv`; the pointer and button
//! events, the automation commands and the marks go to `events.csv` on the same clock, so a
//! window-capture taken outside (WGC, which also sees the WebView2 children and DWM) lines up.
//!
//! The host draws a frame in one call per damage piece, all with the frame's `now`: the bitmap
//! after the last call is the frame. Each call's bitmap is handed to a writer thread, which keeps
//! only the last one of each `now`. Nothing is recorded unless the automation channel started it
//! (automation runs only: a test profile).
use std::io::Write;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Sender};
use std::time::Instant;

struct Shot {
    now: Instant,
    qpc: i64,
    damage: [f32; 4],
    w: u32,
    h: u32,
    px: Vec<u8>,
}

enum Job { Frame(Shot), Event(i64, String), Stop(Sender<usize>) }

thread_local! {
    static REC: std::cell::RefCell<Option<Sender<Job>>> = const { std::cell::RefCell::new(None) };
}

/// The performance counter now (the clock `frames.csv`, `events.csv` and WGC's frames share).
pub fn qpc() -> i64 {
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        extern "system" { fn QueryPerformanceCounter(c: *mut i64) -> i32; }
        let mut c = 0i64;
        // SAFETY: writes one i64 we own.
        unsafe { QueryPerformanceCounter(&mut c); }
        c
    }
    #[cfg(not(windows))]
    { 0 }
}

fn qpf() -> i64 {
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        extern "system" { fn QueryPerformanceFrequency(c: *mut i64) -> i32; }
        let mut c = 0i64;
        // SAFETY: writes one i64 we own.
        unsafe { QueryPerformanceFrequency(&mut c); }
        c
    }
    #[cfg(not(windows))]
    { 1 }
}

pub fn recording() -> bool { REC.with(|r| r.borrow().is_some()) }

thread_local! {
    /// When the message switch being traced began (its `click` stage).
    static SWITCH_T0: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
}

/// Whether `MDMAIL_SWITCH_TRACE` asks for the switch stages on stderr.
fn switch_trace() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MDMAIL_SWITCH_TRACE").is_some_and(|v| !v.is_empty() && v != "0"))
}

/// A stage of switching the reader to another message (`tools/flicker/switch_speed.py`): an event
/// `switch <what>` while recording, and with `MDMAIL_SWITCH_TRACE` a line on stderr with the ms
/// since the switch's `click`. `what` is only made when one of them listens.
pub fn stage(what: impl FnOnce() -> String) {
    let trace = switch_trace();
    if !trace && !recording() { return; }
    let what = what();
    if trace {
        let now = Instant::now();
        if what.starts_with("click") { SWITCH_T0.with(|t| t.set(Some(now))); }
        let ms = SWITCH_T0.with(|t| t.get()).map_or(0.0, |t0| now.duration_since(t0).as_secs_f64() * 1000.0);
        eprintln!("mdmail: switch {ms:7.1} ms {what}");
    }
    event(&format!("switch {what}"));
}

/// `rec start DIR` / `rec stop` / `rec mark TEXT` (automation only).
pub fn command(rest: &str) -> String {
    let (cmd, arg) = rest.trim().split_once(' ').unwrap_or((rest.trim(), ""));
    match cmd {
        "start" => {
            let dir = match crate::ui::shot::check(&format!("{}\\x.png", arg.trim().trim_end_matches(['\\', '/']))) {
                Ok(p) => p.parent().map(PathBuf::from).unwrap_or_default(),
                Err(e) => return format!("error {e}"),
            };
            if recording() { stop(); }
            if let Err(e) = std::fs::create_dir_all(&dir) { return format!("error {e}"); }
            let (tx, rx) = channel::<Job>();
            let out = dir.clone();
            std::thread::spawn(move || writer(out, rx));
            REC.with(|r| *r.borrow_mut() = Some(tx));
            format!("ok recording to {} qpf {}", dir.display(), qpf())
        }
        "stop" => format!("ok {} frames", stop()),
        "mark" => { event(arg); "ok".into() }
        _ => "usage: rec start DIR | rec stop | rec mark TEXT".into(),
    }
}

fn stop() -> usize {
    let Some(tx) = REC.with(|r| r.borrow_mut().take()) else { return 0 };
    let (dtx, drx) = channel();
    if tx.send(Job::Stop(dtx)).is_err() { return 0; }
    drx.recv_timeout(std::time::Duration::from_secs(120)).unwrap_or(0)
}

/// Something that happened (an input event, a command), on the frames' clock.
pub fn event(what: &str) {
    REC.with(|r| { if let Some(tx) = r.borrow().as_ref() { let _ = tx.send(Job::Event(qpc(), what.replace(['\r', '\n'], " "))); } });
}

/// The end of one draw call: the bitmap as it stands (the frame, after the frame's last call).
pub fn frame(now: Instant, damage: [f32; 4], w: u32, h: u32, px: &[u8]) {
    REC.with(|r| {
        if let Some(tx) = r.borrow().as_ref() {
            let _ = tx.send(Job::Frame(Shot { now, qpc: qpc(), damage, w, h, px: px.to_vec() }));
        }
    });
}

fn writer(dir: PathBuf, rx: std::sync::mpsc::Receiver<Job>) {
    let mut frames = std::io::BufWriter::new(std::fs::File::create(dir.join("frames.csv")).expect("frames.csv"));
    let mut events = std::io::BufWriter::new(std::fs::File::create(dir.join("events.csv")).expect("events.csv"));
    let _ = writeln!(frames, "idx,qpc,calls,dx,dy,dw,dh,w,h");
    let _ = writeln!(events, "qpc,what");
    // (shot, draw calls, the union of their damage)
    let mut pending: Option<(Shot, u32, [f32; 4])> = None;
    let mut n = 0usize;
    // the PNGs are written by a small pool: the recorder must keep up with 60+ frames a second
    let (ptx, prx) = channel::<(PathBuf, u32, u32, Vec<u8>)>();
    let prx = std::sync::Arc::new(std::sync::Mutex::new(prx));
    let pool: Vec<_> = (0..4).map(|_| {
        let prx = prx.clone();
        std::thread::spawn(move || loop {
            let job = prx.lock().unwrap().recv();
            let Ok((path, w, h, px)) = job else { break };
            let _ = write_fast_png(&path, w, h, &px);
        })
    }).collect();
    let flush = |p: (Shot, u32, [f32; 4]), n: &mut usize, frames: &mut std::io::BufWriter<std::fs::File>| {
        let (s, calls, d) = p;
        let _ = writeln!(frames, "{},{},{},{},{},{},{},{},{}", n, s.qpc, calls, d[0], d[1], d[2], d[3], s.w, s.h);
        let _ = ptx.send((dir.join(format!("f{:05}.png", n)), s.w, s.h, s.px));
        *n += 1;
    };
    for job in rx {
        match job {
            Job::Frame(s) => {
                match pending.take() {
                    Some((mut p, calls, d)) if p.now == s.now => {
                        let u = union(d, s.damage);
                        p.qpc = s.qpc; p.px = s.px; p.w = s.w; p.h = s.h;
                        pending = Some((p, calls + 1, u));
                    }
                    other => {
                        if let Some(p) = other { flush(p, &mut n, &mut frames); }
                        let d = s.damage;
                        pending = Some((s, 1, d));
                    }
                }
            }
            Job::Event(q, what) => { let _ = writeln!(events, "{q},{}", what.replace(',', ";")); }
            Job::Stop(done) => {
                if let Some(p) = pending.take() { flush(p, &mut n, &mut frames); }
                let _ = frames.flush();
                let _ = events.flush();
                drop(ptx);
                for t in pool { let _ = t.join(); }
                let _ = done.send(n);
                return;
            }
        }
    }
}

fn union(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    let (x0, y0) = (a[0].min(b[0]), a[1].min(b[1]));
    let (x1, y1) = ((a[0] + a[2]).max(b[0] + b[2]), (a[1] + a[3]).max(b[1] + b[3]));
    [x0, y0, x1 - x0, y1 - y0]
}

/// Premultiplied BGRA as an RGBA PNG with its alpha.
fn write_fast_png(path: &std::path::Path, w: u32, h: u32, bgra: &[u8]) -> Result<(), String> {
    let mut rgba = Vec::with_capacity(bgra.len());
    for px in bgra.chunks_exact(4) { rgba.extend_from_slice(&[px[2], px[1], px[0], px[3]]); }
    let file = std::fs::File::create(path).map_err(|e| e.to_string())?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.set_compression(png::Compression::Fast);
    let mut writer = enc.write_header().map_err(|e| e.to_string())?;
    writer.write_image_data(&rgba).map_err(|e| e.to_string())
}
