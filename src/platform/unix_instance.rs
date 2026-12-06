//! Process-lifetime locks. The primary lock elects one window per profile; shared
//! leases also count automation processes that are allowed to start beside it.
use std::fs::{File, OpenOptions, TryLockError};
use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex};

struct Locks {
    global: Arc<File>,
    profile: File,
    primary: Option<File>,
    first: bool,
}

static LOCKS: Mutex<Option<Locks>> = Mutex::new(None);

fn lock_file(path: &Path) -> io::Result<File> {
    std::fs::create_dir_all(path.parent().expect("lock path has a folder"))?;
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
}

fn exclusive(file: &File) -> io::Result<bool> {
    match file.try_lock() {
        Ok(()) => Ok(true),
        Err(TryLockError::WouldBlock) => Ok(false),
        Err(TryLockError::Error(e)) => Err(e),
    }
}

pub(crate) fn acquire() -> io::Result<()> {
    let mut state = LOCKS.lock().unwrap();
    if state.is_some() {
        return Ok(());
    }
    let global = lock_file(&super::app_config_dir().join("desktop-use.lock"))?;
    let first = exclusive(&global)?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(300);
    loop {
        match global.try_lock_shared() {
            Ok(()) => break,
            Err(TryLockError::WouldBlock) if std::time::Instant::now() < deadline => {
                // A simultaneous launch may be recording whether it was first.
                std::thread::sleep(std::time::Duration::from_millis(15));
            }
            Err(TryLockError::WouldBlock) => {
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "mdmail is being updated. Start it again when the update finishes.",
                ))
            }
            Err(TryLockError::Error(error)) => return Err(error),
        }
    }

    let dir = super::config_dir();
    let primary = lock_file(&dir.join("desktop-primary.lock"))?;
    let primary = exclusive(&primary)?.then_some(primary);
    let profile = lock_file(&dir.join("desktop-profile-use.lock"))?;
    profile.lock_shared()?;
    *state = Some(Locks {
        global: Arc::new(global),
        profile,
        primary,
        first,
    });
    Ok(())
}

pub(crate) fn first_instance() -> bool {
    LOCKS
        .lock()
        .unwrap()
        .as_ref()
        .is_some_and(|locks| locks.first && locks.primary.is_some())
}

pub(crate) fn first_of_profile() -> bool {
    LOCKS
        .lock()
        .unwrap()
        .as_ref()
        .is_some_and(|locks| locks.primary.is_some())
}

pub(crate) fn other_of_profile_running() -> bool {
    let state = LOCKS.lock().unwrap();
    let Some(locks) = &*state else {
        return true;
    };
    // Only the primary can rule out peers. Convert its shared lease briefly,
    // then restore it before another in-process query can see the descriptor.
    if locks.primary.is_none() {
        return true;
    }
    let alone = exclusive(&locks.profile).unwrap_or(false);
    let restored = locks.profile.lock_shared().is_ok();
    !alone || !restored
}

/// Protects the toolkit's swap from newly launched copies and other profiles.
pub(crate) struct UpdateLock(Arc<File>);

pub(crate) fn begin_update() -> Result<UpdateLock, String> {
    let global = LOCKS
        .lock()
        .unwrap()
        .as_ref()
        .map(|locks| Arc::clone(&locks.global))
        .ok_or("The mdmail process lock is unavailable.")?;
    match exclusive(&global) {
        Ok(true) => Ok(UpdateLock(global)),
        result => {
            // A failed flock conversion may have released our shared lease.
            global.lock_shared().map_err(|e| e.to_string())?;
            result.map_err(|e| e.to_string())?;
            Err("Another mdmail profile is running. Close it before updating.".into())
        }
    }
}

impl Drop for UpdateLock {
    fn drop(&mut self) {
        let _ = self.0.lock_shared();
    }
}

pub(crate) fn release() {
    LOCKS.lock().unwrap().take();
}
