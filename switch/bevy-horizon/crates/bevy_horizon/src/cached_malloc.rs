//! [`CachedMalloc`], the `small_block_cache` feature: newlib's malloc with the small-block cache
//! of allocator/small_blocks.rs in front of it, for a game that sets its own `#[global_allocator]`
//! and so can't take `top_down_alloc`'s. It wraps the game's allocator's backing instead: blocks of
//! up to 32 KiB aligned to at most 16 bytes go through the cache, the rest straight to `System`.
//!
//! Why: in NVForever's menu on the console (CPU profile, 9/12/2026), `_free_r` and `_malloc_r`
//! took 46 % of all the CPU time, most of it waiting for malloc's one lock (`__malloc_lock`).
//! `BH_ALLOC_CACHE=0` turns the cache off (read by `HorizonPlugin`, as with `top_down_alloc`).
//!
//! With `deko3d` and without `vulkan`, blocks of 256 KiB and up go to the top-down region at the top
//! of the heap (wgpu_deko3d's native/region.c), which deko3d's memory blocks share, as allocator.rs
//! does with NVK's region under `top_down_alloc`: newlib's malloc has no mmap, so otherwise large
//! blocks sit between small ones and freeing them leaves holes nothing large fits. A block the region
//! can't place comes from malloc, and a small block malloc can't place may come from a free run.

#[path = "allocator/small_blocks.rs"]
#[allow(dead_code)]
mod small_blocks;

use core::alloc::{GlobalAlloc, Layout};
use core::ffi::c_void;
use std::alloc::System;

use small_blocks::{Backend, Cache};

// newlib's own functions. The target links with `--wrap=_malloc_r`, `_calloc_r`, `_realloc_r`
// and `_free_r` (aarch64-nintendo-horizon.json), so every malloc and free of the program, C and
// C++ included, comes to the `__wrap_` functions below; the cache's blocks come from and go back
// to the `__real_` ones, so they never come back here.
unsafe extern "C" {
    fn __real__malloc_r(reent: *mut c_void, size: usize) -> *mut c_void;
    fn __real__calloc_r(reent: *mut c_void, count: usize, size: usize) -> *mut c_void;
    fn __real__realloc_r(reent: *mut c_void, ptr: *mut c_void, size: usize) -> *mut c_void;
    fn __real__free_r(reent: *mut c_void, ptr: *mut c_void);
    fn _malloc_usable_size_r(reent: *mut c_void, ptr: *mut c_void) -> usize;
    fn __getreent() -> *mut c_void;
}

struct Newlib;

impl Backend for Newlib {
    #[inline]
    unsafe fn alloc(size: usize, zeroed: bool) -> *mut u8 {
        unsafe {
            let r = __getreent();
            if zeroed { __real__calloc_r(r, 1, size) } else { __real__malloc_r(r, size) }.cast()
        }
    }

    #[inline]
    unsafe fn free(ptr: *mut u8) {
        unsafe { __real__free_r(__getreent(), ptr.cast()) }
    }

    #[inline]
    unsafe fn usable_size(ptr: *mut u8) -> usize {
        unsafe { _malloc_usable_size_r(__getreent(), ptr.cast()) }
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

// Retry diagnostic: hands wgpu_deko3d's allocation callback (native/bridge.c, alloc-diag) the cache's
// byte count and release, so after a failed GPU allocation it can give malloc the cache's blocks
// once and retry. Neither allocates; the count is relaxed, so approximate.
#[cfg(feature = "deko3d")]
unsafe extern "C" {
    fn dkp_alloc_diag_cache_hooks(bytes: extern "C" fn() -> usize, release: extern "C" fn() -> bool);
}

#[cfg(feature = "deko3d")]
extern "C" fn alloc_diag_cache_bytes() -> usize {
    CACHE.stats().cached
}

#[cfg(feature = "deko3d")]
extern "C" fn alloc_diag_cache_release() -> bool {
    release_cache()
}

#[cfg(feature = "deko3d")]
pub(crate) fn register_alloc_diag_hooks() {
    unsafe { dkp_alloc_diag_cache_hooks(alloc_diag_cache_bytes, alloc_diag_cache_release) }
}

/// The top-down region's part (allocator.rs's, on region.c instead of NVK). With `vulkan`, NVK owns
/// the region on `fake_heap_end`, so this one stays off and everything goes to malloc.
#[cfg(all(feature = "deko3d", not(feature = "vulkan")))]
mod region {
    use core::alloc::Layout;
    use core::sync::atomic::{AtomicBool, Ordering::Relaxed};

    /// Blocks this big and up go to the region. A smaller one would waste more of its last granule.
    pub(super) const LARGE: usize = 256 << 10;
    /// region.c's granule: its blocks are whole granules, aligned to at least one.
    const GRANULE: usize = 64 << 10;

    unsafe extern "C" {
        fn bh_region_enable();
        /// A block in the region, or null when the region can't place it. Not zeroed.
        fn bh_region_alloc(align: usize, size: usize, gpu: bool) -> *mut u8;
        /// Frees a block, or the granules at its end, given the size asked for. False, freeing
        /// nothing, when `ptr` isn't in the region.
        fn bh_region_free(ptr: *mut u8, size: usize) -> bool;
    }

    static ENABLED: AtomicBool = AtomicBool::new(false);

    /// Turns the region on at the first allocation, so deko3d's and Rust's large blocks never start
    /// out in malloc. Doesn't allocate; region.c only does it once, under its lock, so threads that
    /// race here before `ENABLED` is set all wait until the region is on.
    #[inline]
    pub(super) fn enable() {
        if !ENABLED.load(Relaxed) {
            unsafe { bh_region_enable() };
            ENABLED.store(true, Relaxed);
        }
    }

    pub(super) fn rounded(size: usize) -> usize {
        size.next_multiple_of(GRANULE)
    }

    /// Whether `ptr` is the region's: malloc's blocks lie below `sbrk`'s break, which never passes
    /// `fake_heap_end`, the region's low end.
    pub(super) fn contains(ptr: *mut u8) -> bool {
        ptr as usize >= crate::memory::heap_limit()
    }

    pub(super) unsafe fn alloc(layout: Layout, zeroed: bool) -> *mut u8 {
        let ptr = unsafe { bh_region_alloc(layout.align(), layout.size(), false) };
        // A granule can come back from an earlier block, so it isn't zero.
        if zeroed && !ptr.is_null() {
            unsafe { ptr.write_bytes(0, layout.size()) };
        }
        ptr
    }

    /// Frees a block [`contains`] says is the region's.
    pub(super) unsafe fn free(ptr: *mut u8, size: usize) {
        unsafe { bh_region_free(ptr, size) };
    }

    /// Shrinks a region block in place, freeing its granules past `new_rounded`.
    pub(super) unsafe fn release_tail(ptr: *mut u8, new_rounded: usize, old_rounded: usize) {
        unsafe { bh_region_free(ptr.add(new_rounded), old_rounded - new_rounded) };
    }
}

/// `ptr`, or if it's null because malloc ran out, what `again` gives once the cache has given
/// malloc its blocks.
#[inline]
fn or_after_drain(ptr: *mut u8, again: impl FnOnce() -> *mut u8) -> *mut u8 {
    if ptr.is_null() && CACHE.drain() { again() } else { ptr }
}

unsafe fn allocate(layout: Layout, zeroed: bool) -> *mut u8 {
    #[cfg(all(feature = "deko3d", not(feature = "vulkan")))]
    {
        region::enable();
        if layout.size() >= region::LARGE {
            let ptr = unsafe { region::alloc(layout, zeroed) };
            if !ptr.is_null() {
                return ptr;
            }
        }
    }
    let once = || match CACHE.class_for(layout.size(), layout.align()) {
        Some(class) => unsafe { CACHE.alloc(class, layout.size(), zeroed) },
        None if zeroed => unsafe { System.alloc_zeroed(layout) },
        None => unsafe { System.alloc(layout) },
    };
    let ptr = or_after_drain(once(), once);
    // malloc is full, but a free run in the region can still hold a small block.
    #[cfg(all(feature = "deko3d", not(feature = "vulkan")))]
    if ptr.is_null() && layout.size() < region::LARGE {
        return unsafe { region::alloc(layout, zeroed) };
    }
    ptr
}

/// Copies a block to `new` and frees it.
unsafe fn moved(ptr: *mut u8, layout: Layout, new: *mut u8, new_size: usize) -> *mut u8 {
    unsafe {
        core::ptr::copy_nonoverlapping(ptr, new, layout.size().min(new_size));
        deallocate(ptr, layout);
    }
    new
}

unsafe fn deallocate(ptr: *mut u8, layout: Layout) {
    #[cfg(all(feature = "deko3d", not(feature = "vulkan")))]
    if region::contains(ptr) {
        return unsafe { region::free(ptr, layout.size()) };
    }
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
        // A failed realloc leaves the block as it was, in every branch.
        #[cfg(all(feature = "deko3d", not(feature = "vulkan")))]
        if region::contains(ptr) {
            let (old_rounded, new_rounded) = (region::rounded(layout.size()), region::rounded(new_size));
            if new_rounded == old_rounded {
                return ptr;
            }
            if new_rounded < old_rounded && new_size >= region::LARGE {
                unsafe { region::release_tail(ptr, new_rounded, old_rounded) };
                return ptr;
            }
            // Growing, or small enough for malloc now.
            let new = unsafe { allocate(new_layout, false) };
            if !new.is_null() {
                return unsafe { moved(ptr, layout, new, new_size) };
            }
            if new_rounded < old_rounded {
                unsafe { region::release_tail(ptr, new_rounded, old_rounded) };
                return ptr;
            }
            return new;
        }
        let (old_class, new_class) =
            (CACHE.class_for(layout.size(), layout.align()), CACHE.class_for(new_size, layout.align()));
        if old_class.is_none() && new_class.is_none() {
            #[cfg(all(feature = "deko3d", not(feature = "vulkan")))]
            if new_size >= region::LARGE {
                let new = unsafe { region::alloc(new_layout, false) };
                if !new.is_null() {
                    return unsafe { moved(ptr, layout, new, new_size) };
                }
            }
            let again = || unsafe { System.realloc(ptr, layout, new_size) };
            let new = or_after_drain(again(), again);
            #[cfg(all(feature = "deko3d", not(feature = "vulkan")))]
            if new.is_null() && new_size < region::LARGE {
                let new = unsafe { region::alloc(new_layout, false) };
                if !new.is_null() {
                    return unsafe { moved(ptr, layout, new, new_size) };
                }
            }
            return new;
        }
        // A block that stays in its class stays put (it was allocated at the class's size, unless
        // the cache was off then); otherwise a new block, so every cached block is its class's size.
        if old_class == new_class && unsafe { CACHE.usable_size(ptr) } >= new_size {
            return ptr;
        }
        let new = unsafe { allocate(new_layout, false) };
        if new.is_null() {
            return new;
        }
        unsafe { moved(ptr, layout, new, new_size) }
    }
}

// C's malloc and free through the same cache (#: the Switch's CPU profile of 9/12/2026 had
// `_free_r` at 30 % of all the CPU time, 67-74 % of each shader-compiling thread's, inside
// mesa's register allocator, which only C reaches). A block C frees goes in the largest class it
// can hold (its usable size, not the size it was asked for, which free doesn't know); every block
// in a class can hold the class's size, so any block of the class serves a request of that class,
// from Rust or from C. `BH_ALLOC_CACHE=0` turns this off with the rest of the cache.

/// The largest class whose size fits in `usable` bytes, if any.
#[inline]
fn class_held(usable: usize) -> Option<usize> {
    let up = small_blocks::class_of(usable, 1)?;
    if small_blocks::class_size(up) <= usable { Some(up) } else { up.checked_sub(1) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn __wrap__malloc_r(reent: *mut c_void, size: usize) -> *mut c_void {
    match CACHE.class_for(size, small_blocks::MAX_ALIGN) {
        Some(class) if size > 0 => {
            let once = || unsafe { CACHE.alloc(class, size, false) };
            or_after_drain(once(), once).cast()
        }
        _ => unsafe { __real__malloc_r(reent, size) },
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn __wrap__calloc_r(reent: *mut c_void, count: usize, size: usize) -> *mut c_void {
    let Some(total) = count.checked_mul(size) else { return unsafe { __real__calloc_r(reent, count, size) } };
    match CACHE.class_for(total, small_blocks::MAX_ALIGN) {
        Some(class) if total > 0 => {
            let once = || unsafe { CACHE.alloc(class, total, true) };
            or_after_drain(once(), once).cast()
        }
        _ => unsafe { __real__calloc_r(reent, count, size) },
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn __wrap__free_r(reent: *mut c_void, ptr: *mut c_void) {
    if ptr.is_null() {
        return;
    }
    let usable = unsafe { _malloc_usable_size_r(reent, ptr) };
    match class_held(usable).filter(|_| CACHE.class_for(usable.min(small_blocks::MAX_SIZE), 1).is_some()) {
        Some(class) => unsafe { CACHE.free(ptr.cast(), class) },
        None => unsafe { __real__free_r(reent, ptr) },
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn __wrap__realloc_r(reent: *mut c_void, ptr: *mut c_void, size: usize) -> *mut c_void {
    if ptr.is_null() {
        return unsafe { __wrap__malloc_r(reent, size) };
    }
    if size == 0 {
        unsafe { __wrap__free_r(reent, ptr) };
        return core::ptr::null_mut();
    }
    let usable = unsafe { _malloc_usable_size_r(reent, ptr) };
    let big = small_blocks::MAX_SIZE;
    if usable > big && size > big {
        return unsafe { __real__realloc_r(reent, ptr, size) };
    }
    if size <= usable && usable <= big {
        return ptr;
    }
    let new = unsafe { __wrap__malloc_r(reent, size) };
    if !new.is_null() {
        unsafe {
            core::ptr::copy_nonoverlapping(ptr.cast::<u8>(), new.cast::<u8>(), usable.min(size));
            __wrap__free_r(reent, ptr);
        }
    }
    new
}
