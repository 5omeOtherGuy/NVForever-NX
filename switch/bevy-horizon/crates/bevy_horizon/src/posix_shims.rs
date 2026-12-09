//! POSIX functions newlib on Horizon lacks but that desktop-minded crates still link against
//! (Claude, 3/12/2026, NVForever's first link for the Switch). Each one is the honest
//! "not available" answer, except `pread`, which works.
//!
//! - `dlopen`/`dlsym`/`dlclose`/`dlerror`: `libloading`, pulled in by `ash` through bevy_render's
//!   `raw_vulkan_init`. The Switch has no dynamic libraries and renders through deko3d, so a
//!   Vulkan loader that asks gets "no library".
//! - `getuid`/`getpwuid_r`: `dirs-sys`' home lookup. There are no users; "not found" makes
//!   `dirs::home_dir` return `None`, as on a desktop with no passwd entry.
//! - `pread`: std's `FileExt::read_at`. newlib has `lseek` and `read`; the offset is put back
//!   afterwards, and a lock keeps two `read_at` calls from interleaving their seeks.

use core::ffi::{c_char, c_int, c_long, c_void};
use std::sync::Mutex;

unsafe extern "C" {
    fn __errno() -> *mut c_int;
    fn lseek(fd: c_int, offset: c_long, whence: c_int) -> c_long;
    fn read(fd: c_int, buf: *mut c_void, count: usize) -> isize;
}

const ENOENT: c_int = 2;
const SEEK_SET: c_int = 0;
const SEEK_CUR: c_int = 1;

static NO_DL: &[u8] = b"dynamic libraries are not available on Horizon\0";

#[unsafe(no_mangle)]
pub extern "C" fn dlopen(_file: *const c_char, _mode: c_int) -> *mut c_void {
    core::ptr::null_mut()
}

#[unsafe(no_mangle)]
pub extern "C" fn dlsym(_handle: *mut c_void, _name: *const c_char) -> *mut c_void {
    core::ptr::null_mut()
}

#[unsafe(no_mangle)]
pub extern "C" fn dlclose(_handle: *mut c_void) -> c_int {
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn dlerror() -> *const c_char {
    NO_DL.as_ptr().cast()
}

#[unsafe(no_mangle)]
pub extern "C" fn getuid() -> u32 {
    0
}

/// No passwd database: `*result` is null and the call reports `ENOENT`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn getpwuid_r(_uid: u32, _pwd: *mut c_void, _buf: *mut c_char, _len: usize,
                                     result: *mut *mut c_void) -> c_int {
    if !result.is_null() {
        // SAFETY: the caller passes a valid out pointer (POSIX), checked for null above.
        unsafe { *result = core::ptr::null_mut() };
    }
    ENOENT
}

static PREAD: Mutex<()> = Mutex::new(());

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pread(fd: c_int, buf: *mut c_void, count: usize, offset: c_long) -> isize {
    let _guard = PREAD.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: newlib's lseek/read on a descriptor and buffer the caller owns (POSIX contract).
    unsafe {
        let before = lseek(fd, 0, SEEK_CUR);
        if before < 0 || lseek(fd, offset, SEEK_SET) < 0 {
            return -1;
        }
        let n = read(fd, buf, count);
        let errno = *__errno();
        lseek(fd, before, SEEK_SET);
        *__errno() = errno;
        n
    }
}
