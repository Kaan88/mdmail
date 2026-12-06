//! Load the optional AppImage engine in the application process.
use std::io;

pub(super) fn start() -> Option<io::Result<()>> {
    let exe = std::env::current_exe().ok()?;
    let engine = exe.parent()?.parent()?.join("lib/mdmail-web-engine.so");
    // SAFETY: use the fixed path relative to the running AppImage executable.
    // The module and its entry point are built and shipped together with it.
    let library = unsafe {
        libloading::os::unix::Library::open(Some(engine), libc::RTLD_NOW | libc::RTLD_LOCAL)
    }
    .ok()?;
    let run = unsafe {
        *library
            .get::<extern "C" fn() -> i32>(b"mdmail_web_engine_main\0")
            .ok()?
    };
    // Engine worker threads may run until the process exits.
    std::mem::forget(library);
    Some(match run() {
        0 => Ok(()),
        _ => Err(io::Error::other(
            "The AppImage web engine exited with an error.",
        )),
    })
}
