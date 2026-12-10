//! [`CachedMalloc`], the `small_block_cache` feature: newlib's malloc with the small-block cache
//! of allocator/small_blocks.rs in front of it, for a game that sets its own `#[global_allocator]`
//! and so can't take `top_down_alloc`'s. It wraps the game's allocator's backing instead: blocks of
//! up to 32 KiB aligned to at most 16 bytes go through the cache, the rest straight to `System`.
//!
//! Why: in NVForever's menu on the console (CPU profile, 9/12/2026), `_free_r` and `_malloc_r`
//! took 46 % of all the CPU time, most of it waiting for malloc's one lock (`__malloc_lock`).
//! `BH_ALLOC_CACHE=0` turns the cache off (read by `HorizonPlugin`, as with `top_down_alloc`).

#[path = "allocator/small_blocks.rs"]
#[allow(dead_code)]
mod small_blocks;

use core::alloc::{GlobalAlloc, Layout};
use core::ffi::c_void;
use std::alloc::System;

use small_blocks::{Backend, Cache};

unsafe extern "C" {
    fn malloc(size: usize) -> *mut c_void;
    fn calloc(count: usize, size: usize) -> *mut c_void;
    fn free(ptr: *mut c_void);
    fn malloc_usable_size(ptr: *mut c_void) -> usize;
}

struct Newlib;

impl Backend for Newlib {
    #[inline]
    unsafe fn alloc(size: usize, zeroed: bool) -> *mut u8 {
        unsafe { if zeroed { calloc(1, size) } else { malloc(size) }.cast() }
    }

    #[inline]
    unsafe fn free(ptr: *mut u8) {
        unsafe { free(ptr.cast()) }
    }

    #[inline]
    unsafe fn usable_size(ptr: *mut u8) -> usize {
        unsafe { malloc_usable_size(ptr.cast()) }
    }

    /// The thread's local region (`tpidrro_el0`), 0x200 bytes apart per thread.
    #[inline]
    fn shard_hint() -> usize {
        let tlr: usize;
        unsafe {
            core::arch::asm!("mrs {}, tpidrro_el0", out(reg) tlr, options(nomem, nostack, preserves_flags))
        };
        tlr >> 9
    }
}

static CACHE: Cache<Newlib> = Cache::new();

/// Reads `BH_ALLOC_CACHE`: `0` turns the cache off and gives back what it holds.
pub(crate) fn configure_from_env() {
    if std::env::var_os("BH_ALLOC_CACHE").is_some_and(|value| value == "0") {
        CACHE.set_enabled(false);
        tracing::info!("BH_ALLOC_CACHE=0: the small-block cache is off");
    }
}

/// Gives the cached blocks back to malloc.
pub(crate) fn release_cache() -> bool {
    CACHE.release()
}

/// `ptr`, or if it's null because malloc ran out, what `again` gives once the cache has given
/// malloc its blocks.
#[inline]
fn or_after_drain(ptr: *mut u8, again: impl FnOnce() -> *mut u8) -> *mut u8 {
    if ptr.is_null() && CACHE.drain() { again() } else { ptr }
}

unsafe fn allocate(layout: Layout, zeroed: bool) -> *mut u8 {
    let once = || match CACHE.class_for(layout.size(), layout.align()) {
        Some(class) => unsafe { CACHE.alloc(class, layout.size(), zeroed) },
        None if zeroed => unsafe { System.alloc_zeroed(layout) },
        None => unsafe { System.alloc(layout) },
    };
    or_after_drain(once(), once)
}

unsafe fn deallocate(ptr: *mut u8, layout: Layout) {
    match CACHE.class_for(layout.size(), layout.align()) {
        Some(class) => unsafe { CACHE.free(ptr, class) },
        None => unsafe { System.dealloc(ptr, layout) },
    }
}

/// newlib's malloc behind the small-block cache. A game's `#[global_allocator]` (or the allocator
/// it wraps) can be this on Horizon.
pub struct CachedMalloc;

unsafe impl GlobalAlloc for CachedMalloc {
    #[inline]
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        unsafe { allocate(layout, false) }
    }

    #[inline]
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        unsafe { allocate(layout, true) }
    }

    #[inline]
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { deallocate(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: `GlobalAlloc::realloc`'s caller guarantees `new_size`, rounded up to the
        // alignment, doesn't overflow `isize`.
        let new_layout = unsafe { Layout::from_size_align_unchecked(new_size, layout.align()) };
        let (old_class, new_class) =
            (CACHE.class_for(layout.size(), layout.align()), CACHE.class_for(new_size, layout.align()));
        if old_class.is_none() && new_class.is_none() {
            let again = || unsafe { System.realloc(ptr, layout, new_size) };
            return or_after_drain(again(), again);
        }
        // A block that stays in its class stays put (it was allocated at the class's size, unless
        // the cache was off then); otherwise a new block, so every cached block is its class's size.
        if old_class == new_class && unsafe { CACHE.usable_size(ptr) } >= new_size {
            return ptr;
        }
        let new = unsafe { allocate(new_layout, false) };
        if !new.is_null() {
            unsafe {
                core::ptr::copy_nonoverlapping(ptr, new, layout.size().min(new_size));
                deallocate(ptr, layout);
            }
        }
        new
    }
}
