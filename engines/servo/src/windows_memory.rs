use std::ffi::{c_char, c_void};
use std::mem::transmute;

use windows::Win32::Graphics::Dxgi::IDXGIDevice3;
use windows::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
use windows::core::{IUnknown, Interface, s};

type CurrentDisplay = unsafe extern "system" fn() -> *mut c_void;
type GetEglProc = unsafe extern "system" fn(*const c_char) -> *mut c_void;
type QueryEglAttribute = unsafe extern "system" fn(*mut c_void, i32, *mut isize) -> u32;

const EGL_DEVICE_EXT: i32 = 0x322c;
const EGL_D3D11_DEVICE_ANGLE: i32 = 0x33a1;

/// Release graphics memory after returning a shrunk ANGLE context to the idle pool.
/// The caller has made only that context current and dropped its WebRender painter.
pub(super) fn trim_current_device() {
    if let Some(device) = current_dxgi_device() {
        // SAFETY: the interface owns a COM reference. Trim preserves device state.
        unsafe { device.Trim() };
    }
}

fn current_dxgi_device() -> Option<IDXGIDevice3> {
    // SAFETY: surfman owns libEGL and the current display while the context is alive.
    // The exports and extensions are optional and use the EGL API's signatures.
    unsafe {
        let egl = GetModuleHandleA(s!("libEGL.dll")).ok()?;
        let current_display: CurrentDisplay = transmute(GetProcAddress(egl, s!("eglGetCurrentDisplay"))?);
        let get_proc: GetEglProc = transmute(GetProcAddress(egl, s!("eglGetProcAddress"))?);
        let query_display = get_proc(c"eglQueryDisplayAttribEXT".as_ptr());
        let query_device = get_proc(c"eglQueryDeviceAttribEXT".as_ptr());
        let display = current_display();
        if display.is_null() || query_display.is_null() || query_device.is_null() {
            return None;
        }

        let query_display: QueryEglAttribute = transmute(query_display);
        let query_device: QueryEglAttribute = transmute(query_device);
        let mut egl_device = 0;
        if query_display(display, EGL_DEVICE_EXT, &mut egl_device) == 0 || egl_device == 0 {
            return None;
        }
        let mut d3d_device = 0;
        if query_device(egl_device as *mut c_void, EGL_D3D11_DEVICE_ANGLE, &mut d3d_device) == 0 {
            return None;
        }
        // EGL lends the ID3D11Device. QueryInterface takes a separate reference for Trim.
        IUnknown::from_raw_borrowed(&(d3d_device as *mut c_void))?.cast().ok()
    }
}
