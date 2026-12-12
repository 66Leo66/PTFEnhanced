//! No-op C ABI stubs for `punktfunk_console_*` declared in `include/punktfunk_console.h`.
//!
//! `PunktfunkKit` compiles `ConsoleBridge.swift`, which links against these symbols even though
//! PTFEnhanced renders its own `egui` UI and never instantiates the upstream Skia console.
//! Stubbing them here eliminates the `skia-safe` dependency (~30 MB) from the iOS staticlib.

use std::ffi::{c_char, c_void};

#[repr(C)]
pub struct PunktfunkConsole {
    _private: [u8; 0],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct PunktfunkInsets {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn punktfunk_console_new(
    _options_json: *const c_char,
    _mtl_device: *mut c_void,
    _mtl_queue: *mut c_void,
) -> *mut PunktfunkConsole {
    std::ptr::null_mut()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn punktfunk_console_free(_c: *mut PunktfunkConsole) {}

#[unsafe(no_mangle)]
pub extern "C" fn punktfunk_console_wants_frame(
    _c: *const PunktfunkConsole,
    _width: u32,
    _height: u32,
) -> bool {
    false
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn punktfunk_console_frame(
    _c: *const PunktfunkConsole,
    _mtl_texture: *mut c_void,
    _width: u32,
    _height: u32,
    _insets: PunktfunkInsets,
    _scale: f64,
) -> bool {
    false
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn punktfunk_console_menu(
    _c: *const PunktfunkConsole,
    _event: u8,
    _source: u8,
) -> bool {
    false
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn punktfunk_console_at_root(_c: *const PunktfunkConsole) -> bool {
    true
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn punktfunk_console_holds_launch(_c: *const PunktfunkConsole) -> bool {
    false
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn punktfunk_console_pointer(
    _c: *const PunktfunkConsole,
    _kind: u8,
    _x: f32,
    _y: f32,
    _dy: f32,
) -> bool {
    false
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn punktfunk_console_key(
    _c: *const PunktfunkConsole,
    _key: u8,
    _shift: bool,
    _repeat: bool,
) -> bool {
    false
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn punktfunk_console_text(
    _c: *const PunktfunkConsole,
    _utf8: *const c_char,
) {
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn punktfunk_console_phase(
    _c: *const PunktfunkConsole,
    _phase: u8,
    _message: *const c_char,
) {
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn punktfunk_console_take_unlock(
    _c: *const PunktfunkConsole,
    _out: *mut u8,
    _cap: usize,
    stay: *mut bool,
) -> usize {
    if !stay.is_null() {
        // SAFETY: caller provides null or a writable `bool`.
        unsafe { *stay = false };
    }
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn punktfunk_console_push(
    _c: *const PunktfunkConsole,
    _kind: u8,
    _json_text: *const c_char,
) {
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn punktfunk_console_art(
    _c: *const PunktfunkConsole,
    _id: *const c_char,
    _bytes: *const u8,
    _len: usize,
) {
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn punktfunk_console_avatar(
    _c: *const PunktfunkConsole,
    _url: *const c_char,
    _bytes: *const u8,
    _len: usize,
) {
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn punktfunk_console_next_event(
    _c: *const PunktfunkConsole,
) -> *mut c_char {
    std::ptr::null_mut()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn punktfunk_console_drain_cmds(
    _c: *const PunktfunkConsole,
) -> *mut c_char {
    std::ptr::null_mut()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn punktfunk_console_palettes() -> *mut c_char {
    std::ptr::null_mut()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn punktfunk_console_set_languages(_languages_json: *const c_char) {}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn punktfunk_console_string_free(_s: *mut c_char) {}
