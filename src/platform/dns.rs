//! Shared SRV and TXT lookups through the macOS and Linux system resolver.
use crate::jmap_discovery::Srv;
use std::ffi::{c_char, c_void, CString};
use std::sync::Mutex;

const TXT: i32 = 16;
const SRV: i32 = 33;
type RecordFn = extern "C" fn(*mut c_void, *const u8, usize, u16, u16, u16);

extern "C" {
    fn mdmail_dns_records(
        name: *const c_char,
        kind: i32,
        emit: RecordFn,
        context: *mut c_void,
    ) -> i32;
}

fn query<T>(name: &str, kind: i32, emit: RecordFn) -> Result<Vec<T>, ()> {
    // Absolute names avoid search-suffix lookups for discovery.
    let name = CString::new(format!("{}.", name.trim_end_matches('.'))).map_err(|_| ())?;
    let mut records = Vec::new();
    static RESOLVER: Mutex<()> = Mutex::new(());
    let _guard = RESOLVER.lock().unwrap_or_else(|e| e.into_inner());
    // The native resolver calls emit synchronously with this vector and borrowed records.
    let status = unsafe {
        mdmail_dns_records(
            name.as_ptr(),
            kind,
            emit,
            (&mut records as *mut Vec<T>).cast(),
        )
    };
    if status == 0 {
        Ok(records)
    } else {
        Err(())
    }
}

pub(crate) fn srv(name: &str) -> Vec<Srv> {
    extern "C" fn emit(
        out: *mut c_void,
        data: *const u8,
        size: usize,
        priority: u16,
        weight: u16,
        port: u16,
    ) {
        let bytes = unsafe { std::slice::from_raw_parts(data, size) };
        if let Ok(target) = std::str::from_utf8(bytes) {
            let out = unsafe { &mut *out.cast::<Vec<Srv>>() };
            out.push(Srv {
                target: target.into(),
                port,
                priority,
                weight,
            });
        }
    }
    query(name, SRV, emit).unwrap_or_default()
}

fn decode_txt(mut data: &[u8]) -> Option<String> {
    let mut joined = Vec::with_capacity(data.len());
    while let Some((&len, rest)) = data.split_first() {
        let (part, remaining) = rest.split_at_checked(usize::from(len))?;
        joined.extend_from_slice(part);
        data = remaining;
    }
    String::from_utf8(joined).ok()
}

pub(crate) fn txt(name: &str) -> Result<Vec<String>, ()> {
    extern "C" fn emit(out: *mut c_void, data: *const u8, size: usize, _: u16, _: u16, _: u16) {
        let bytes = unsafe { std::slice::from_raw_parts(data, size) };
        if let Some(text) = decode_txt(bytes) {
            let out = unsafe { &mut *out.cast::<Vec<String>>() };
            out.push(text);
        }
    }
    query(name, TXT, emit)
}

#[cfg(test)]
#[test]
fn txt_chunks_join_before_utf8_decoding() {
    assert_eq!(decode_txt(&[2, b'a', 0xc3, 1, 0xa9]).as_deref(), Some("aé"));
    assert_eq!(decode_txt(&[2, b'a']), None);
}
