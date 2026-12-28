//! Stand-ins for the unwind symbols `libgcc_s.so.1` would provide.
//!
//! The release build aborts instead of unwinding and drops `.eh_frame`, but
//! the prebuilt standard library still names `_Unwind_*`. Defining them here
//! lets the x86_64 linux gnu release skip that library. Nothing on the
//! success path calls them. `_Unwind_Resume` aborts, which is already what a
//! panic does in this build.

#![allow(non_snake_case)]

use std::process::abort;

#[no_mangle]
pub extern "C" fn _Unwind_Resume(_exception: *mut u8) -> ! {
    abort();
}

/// `_URC_END_OF_STACK`: a caller that asks for a trace gets none.
#[no_mangle]
pub extern "C" fn _Unwind_Backtrace(_trace: *mut u8, _data: *mut u8) -> i32 {
    5
}

#[no_mangle]
pub extern "C" fn _Unwind_GetIP(_ctx: *mut u8) -> usize {
    0
}

#[no_mangle]
pub extern "C" fn _Unwind_GetIPInfo(_ctx: *mut u8, ip_before: *mut i32) -> usize {
    if !ip_before.is_null() {
        unsafe { *ip_before = 0 };
    }
    0
}

#[no_mangle]
pub extern "C" fn _Unwind_GetLanguageSpecificData(_ctx: *mut u8) -> usize {
    0
}

#[no_mangle]
pub extern "C" fn _Unwind_GetRegionStart(_ctx: *mut u8) -> usize {
    0
}

#[no_mangle]
pub extern "C" fn _Unwind_GetDataRelBase(_ctx: *mut u8) -> usize {
    0
}

#[no_mangle]
pub extern "C" fn _Unwind_GetTextRelBase(_ctx: *mut u8) -> usize {
    0
}

#[no_mangle]
pub extern "C" fn _Unwind_SetGR(_ctx: *mut u8, _reg: i32, _value: usize) {}

#[no_mangle]
pub extern "C" fn _Unwind_SetIP(_ctx: *mut u8, _ip: usize) {}

/// Keep the stubs in the link. `#[used]` is only legal on a static, and a
/// release LTO pass would otherwise drop names nothing in this crate calls.
#[allow(dead_code)]
struct FnPtr(*const ());
// SAFETY: the address is a function in this module and is never dereferenced.
unsafe impl Sync for FnPtr {}

#[used]
static KEEP_UNWIND: [FnPtr; 10] = [
    FnPtr(_Unwind_Resume as *const ()),
    FnPtr(_Unwind_Backtrace as *const ()),
    FnPtr(_Unwind_GetIP as *const ()),
    FnPtr(_Unwind_GetIPInfo as *const ()),
    FnPtr(_Unwind_GetLanguageSpecificData as *const ()),
    FnPtr(_Unwind_GetRegionStart as *const ()),
    FnPtr(_Unwind_GetDataRelBase as *const ()),
    FnPtr(_Unwind_GetTextRelBase as *const ()),
    FnPtr(_Unwind_SetGR as *const ()),
    FnPtr(_Unwind_SetIP as *const ()),
];
