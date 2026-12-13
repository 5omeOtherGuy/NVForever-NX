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
use core::sync::atomic::{AtomicUsize, Ordering};
use std::alloc::System;

use small_blocks::{Backend, Cache};

// newlib's own functions. The target links with `--wrap=_malloc_r`, `_calloc_r`, `_realloc_r`,
// `_free_r` (aarch64-nintendo-horizon.json) and `_memalign_r`, so every malloc, free and aligned
// allocation of the program, C and C++ included, comes to the `__wrap_` functions below; the
// cache's blocks come from and go back to the `__real_` ones, so they never come back here.
unsafe extern "C" {
    fn __real__malloc_r(reent: *mut c_void, size: usize) -> *mut c_void;
    fn __real__calloc_r(reent: *mut c_void, count: usize, size: usize) -> *mut c_void;
    fn __real__realloc_r(reent: *mut c_void, ptr: *mut c_void, size: usize) -> *mut c_void;
    fn __real__free_r(reent: *mut c_void, ptr: *mut c_void);
    fn __real__memalign_r(reent: *mut c_void, align: usize, size: usize) -> *mut c_void;
    fn _malloc_usable_size_r(reent: *mut c_void, ptr: *mut c_void) -> usize;
    fn __getreent() -> *mut c_void;
}

/// The kernel's per-thread Thread Local Region address (`tpidrro_el0`), 0x200 bytes apart and
/// unique to each live thread from instruction 0 (valid before `TPIDR_EL0` setup in
/// `userAppInit` / `thread_start`, on unwrapped threads, and during TLS teardown).
#[inline]
fn current_tlr() -> usize {
    let tlr: usize;
    unsafe {
        core::arch::asm!("mrs {}, tpidrro_el0", out(reg) tlr, options(nomem, nostack, preserves_flags))
    };
    tlr
}

/// Per-thread guard for `__real__memalign_r`.
///
/// newlib's `_memalign_r` calls `_malloc_r` (over-allocating `nb + align + 32`), then takes
/// `__malloc_lock`, splits prefix/suffix dlmalloc chunks in place, and calls `_free_r` while
/// still holding `__malloc_lock`. Without this guard, `--wrap=_malloc_r` can hand it a
/// `bh_region` block (no dlmalloc header -> corrupts adjacent region memory, leaks the split
/// tail, and acquires `region.mutex` under `__malloc_lock`) or a `CACHE` block (shrinking its
/// usable size below its size class).
///
/// Keyed by `tpidrro_el0 | 1` rather than `thread_local!` (`TPIDR_EL0`) so it works even before
/// `userAppInit` (devkitA64's `malloc(size >= 32)` calls `_memalign_r(reent, 32, size)`), on raw
/// libnx threads, and during TLS teardown, without affecting any other thread's routing.
static REAL_MEMALIGN_ACTIVE: AtomicUsize = AtomicUsize::new(0);
const REAL_MEMALIGN_SLOTS: usize = 128;
static REAL_MEMALIGN_THREADS: [AtomicUsize; REAL_MEMALIGN_SLOTS] =
    [const { AtomicUsize::new(0) }; REAL_MEMALIGN_SLOTS];

#[inline]
fn current_thread_token() -> usize {
    current_tlr() | 1
}

#[inline]
fn in_real_memalign() -> bool {
    if REAL_MEMALIGN_ACTIVE.load(Ordering::Relaxed) == 0 {
        return false;
    }
    let token = current_thread_token();
    REAL_MEMALIGN_THREADS
        .iter()
        .any(|slot| slot.load(Ordering::Relaxed) == token)
}

struct RealMemalignGuard {
    slot: Option<usize>,
}

impl RealMemalignGuard {
    #[inline]
    fn enter() -> Self {
        let token = current_thread_token();
        if REAL_MEMALIGN_ACTIVE.load(Ordering::Relaxed) != 0
            && REAL_MEMALIGN_THREADS
                .iter()
                .any(|slot| slot.load(Ordering::Relaxed) == token)
        {
            return Self { slot: None };
        }
        loop {
            for (idx, slot) in REAL_MEMALIGN_THREADS.iter().enumerate() {
                if slot.load(Ordering::Relaxed) == 0
                    && slot
                        .compare_exchange(0, token, Ordering::AcqRel, Ordering::Relaxed)
                        .is_ok()
                {
                    REAL_MEMALIGN_ACTIVE.fetch_add(1, Ordering::Relaxed);
                    return Self { slot: Some(idx) };
                }
            }
            core::hint::spin_loop();
        }
    }
}

impl Drop for RealMemalignGuard {
    #[inline]
    fn drop(&mut self) {
        if let Some(idx) = self.slot {
            REAL_MEMALIGN_THREADS[idx].store(0, Ordering::Release);
            REAL_MEMALIGN_ACTIVE.fetch_sub(1, Ordering::Relaxed);
        }
    }
}

/// newlib's malloc, zeroed here when asked. Never `__real__calloc_r`: newlib's calloc calls
/// `_malloc_r`, which `--wrap` sends to `__wrap__malloc_r`, which can return a region block; calloc
/// then reads the word before it as a dlmalloc header and clears that many bytes, past the block
/// and past the heap's end (PHA-14, b4asyncni-1: `memset` from `_calloc_r+0x70`).
unsafe fn real_malloc(reent: *mut c_void, size: usize, zeroed: bool) -> *mut u8 {
    let ptr = unsafe { __real__malloc_r(reent, size) }.cast::<u8>();
    if zeroed && !ptr.is_null() {
        unsafe { ptr.write_bytes(0, size) };
    }
    ptr
}

struct Newlib;

impl Backend for Newlib {
    #[inline]
    unsafe fn alloc(size: usize, zeroed: bool) -> *mut u8 {
        unsafe { real_malloc(__getreent(), size, zeroed) }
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
        current_tlr() >> 9
    }
}

static CACHE: Cache<Newlib> = Cache::new();

/// Relaxed counter snapshot: no allocation, cache lock, or cache release.
pub(crate) fn cache_stats() -> impl core::fmt::Debug {
    CACHE.stats()
}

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
    use core::sync::atomic::{AtomicBool, Ordering::{Acquire, Release}};

    /// Blocks this big and up go to the region. A smaller one would waste more of its last granule.
    pub(super) const LARGE: usize = 256 << 10;
    /// region.c's granule: its blocks are whole granules, aligned to at least one.
    pub(super) const GRANULE: usize = 64 << 10;

    unsafe extern "C" {
        fn bh_region_enable();
        /// A block in the region, or null when the region can't place it. Not zeroed.
        fn bh_region_alloc(align: usize, size: usize, gpu: bool) -> *mut u8;
        /// Frees a block, or the granules at its end, given the size asked for. False, freeing
        /// nothing, when `ptr` isn't in the region.
        fn bh_region_free(ptr: *mut u8, size: usize) -> bool;
        /// Frees a live block in the region without knowing the size asked for.
        fn bh_region_free_unsized(ptr: *mut u8) -> bool;
        /// Exact rounded byte size of a live block in the region, or 0 when not a live block.
        fn bh_region_usable_size(ptr: *const u8) -> usize;
    }

    static ENABLED: AtomicBool = AtomicBool::new(false);

    /// Turns the region on at the first allocation once the heap limit is initialized, so deko3d's,
    /// Rust's, and C/C++'s large blocks never start out in malloc. Doesn't allocate; region.c only
    /// initializes once, under its lock, so threads that race here before `ENABLED` is set all wait
    /// until the region is on.
    #[inline]
    pub(super) fn enable() {
        if !ENABLED.load(Acquire) && crate::memory::heap_limit() >= GRANULE {
            unsafe { bh_region_enable() };
            ENABLED.store(true, Release);
        }
    }

    #[inline]
    pub(super) fn checked_rounded(size: usize) -> Option<usize> {
        size.checked_next_multiple_of(GRANULE)
    }

    /// Whether `ptr` is the region's: malloc's blocks lie below `sbrk`'s break, which never passes
    /// `fake_heap_end`, the region's low end. Returns false before the region is enabled or when
    /// `fake_heap_end` is still zero.
    #[inline]
    pub(super) fn contains(ptr: *mut u8) -> bool {
        if !ENABLED.load(Acquire) {
            return false;
        }
        let limit = crate::memory::heap_limit();
        limit != 0 && ptr as usize >= limit
    }

    pub(super) unsafe fn alloc(layout: Layout, zeroed: bool) -> *mut u8 {
        let ptr = unsafe { bh_region_alloc(layout.align(), layout.size(), false) };
        // A granule can come back from an earlier block, so it isn't zero.
        if zeroed && !ptr.is_null() {
            unsafe { ptr.write_bytes(0, layout.size()) };
        }
        ptr
    }

    /// Allocates a C/C++ block (16-byte aligned; region blocks are 64 KiB aligned).
    pub(super) unsafe fn alloc_c(size: usize, zeroed: bool) -> *mut u8 {
        let ptr = unsafe { bh_region_alloc(super::small_blocks::MAX_ALIGN, size, false) };
        if zeroed && !ptr.is_null() {
            unsafe { ptr.write_bytes(0, size) };
        }
        ptr
    }

    /// Allocates an aligned C/C++ block (`align` must be a power of two; region blocks are at
    /// least 64 KiB aligned). Not zeroed.
    pub(super) unsafe fn alloc_aligned(align: usize, size: usize) -> *mut u8 {
        unsafe { bh_region_alloc(align, size, false) }
    }

    /// Frees a block [`contains`] says is the region's.
    pub(super) unsafe fn free(ptr: *mut u8, size: usize) {
        unsafe { bh_region_free(ptr, size) };
    }

    /// Frees a C/C++ block [`contains`] says is the region's without knowing the requested size.
    pub(super) unsafe fn free_unsized(ptr: *mut u8) {
        unsafe { bh_region_free_unsized(ptr) };
    }

    /// Returns the exact granule-rounded usable byte size of a region block, or 0 if invalid.
    pub(super) unsafe fn usable_size(ptr: *const u8) -> usize {
        unsafe { bh_region_usable_size(ptr) }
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
            let Some(old_rounded) = region::checked_rounded(layout.size()) else {
                return core::ptr::null_mut();
            };
            let Some(new_rounded) = region::checked_rounded(new_size) else {
                return core::ptr::null_mut();
            };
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
    if in_real_memalign() {
        // `_memalign_r` calls `_malloc_r` before taking `__malloc_lock`; keep the block strictly
        // in dlmalloc so its in-place chunk split never touches `bh_region` or `CACHE`.
        let once = || unsafe { __real__malloc_r(reent, size) }.cast();
        return or_after_drain(once(), once).cast();
    }
    #[cfg(all(feature = "deko3d", not(feature = "vulkan")))]
    {
        region::enable();
        if size >= region::LARGE {
            let ptr = unsafe { region::alloc_c(size, false) };
            if !ptr.is_null() {
                return ptr.cast();
            }
        }
    }
    let once = || match CACHE.class_for(size, small_blocks::MAX_ALIGN) {
        Some(class) if size > 0 => unsafe { CACHE.alloc(class, size, false) },
        _ => unsafe { __real__malloc_r(reent, size) }.cast(),
    };
    let ptr = or_after_drain(once(), once);
    #[cfg(all(feature = "deko3d", not(feature = "vulkan")))]
    if ptr.is_null() && size > 0 && size < region::LARGE {
        return unsafe { region::alloc_c(size, false) }.cast();
    }
    ptr.cast()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn __wrap__calloc_r(reent: *mut c_void, count: usize, size: usize) -> *mut c_void {
    let Some(total) = count.checked_mul(size) else {
        return unsafe { __real__calloc_r(reent, count, size) };
    };
    #[cfg(all(feature = "deko3d", not(feature = "vulkan")))]
    {
        region::enable();
        if total >= region::LARGE {
            let ptr = unsafe { region::alloc_c(total, true) };
            if !ptr.is_null() {
                return ptr.cast();
            }
        }
    }
    let once = || match CACHE.class_for(total, small_blocks::MAX_ALIGN) {
        Some(class) if total > 0 => unsafe { CACHE.alloc(class, total, true) },
        _ => unsafe { real_malloc(reent, total, true) },
    };
    let ptr = or_after_drain(once(), once);
    #[cfg(all(feature = "deko3d", not(feature = "vulkan")))]
    if ptr.is_null() && total > 0 && total < region::LARGE {
        return unsafe { region::alloc_c(total, true) }.cast();
    }
    ptr.cast()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn __wrap__free_r(reent: *mut c_void, ptr: *mut c_void) {
    if ptr.is_null() {
        return;
    }
    if in_real_memalign() {
        // Only the prefix/suffix slices of the `__real__malloc_r` block just allocated on this
        // thread reach here while `_memalign_r` holds `__malloc_lock`; never touch `CACHE` or
        // `region.mutex` under `__malloc_lock`.
        unsafe { __real__free_r(reent, ptr) };
        return;
    }
    #[cfg(all(feature = "deko3d", not(feature = "vulkan")))]
    if region::contains(ptr.cast()) {
        unsafe { region::free_unsized(ptr.cast()) };
        return;
    }
    let usable = unsafe { _malloc_usable_size_r(reent, ptr) };
    match class_held(usable).filter(|_| CACHE.class_for(usable.min(small_blocks::MAX_SIZE), 1).is_some()) {
        Some(class) => unsafe { CACHE.free(ptr.cast(), class) },
        None => unsafe { __real__free_r(reent, ptr) },
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn __wrap__memalign_r(
    reent: *mut c_void,
    align: usize,
    size: usize,
) -> *mut c_void {
    // Match newlib `_memalign_r` (`cmp x1, #0x10; b.ls _malloc_r`): small/zero alignments use
    // malloc directly (guaranteed 16-byte aligned) and go through the cache/region normally.
    if align <= small_blocks::MAX_ALIGN {
        return unsafe { __wrap__malloc_r(reent, size) };
    }
    #[cfg(all(feature = "deko3d", not(feature = "vulkan")))]
    let mut tried_region = false;
    #[cfg(all(feature = "deko3d", not(feature = "vulkan")))]
    if size > 0 && align.is_power_of_two() && (size >= region::LARGE || align >= region::GRANULE) {
        region::enable();
        tried_region = true;
        let ptr = unsafe { region::alloc_aligned(align, size) };
        if !ptr.is_null() {
            return ptr.cast();
        }
    }
    let ptr = {
        let _guard = RealMemalignGuard::enter();
        unsafe { __real__memalign_r(reent, align, size) }
    };
    #[cfg(all(feature = "deko3d", not(feature = "vulkan")))]
    if ptr.is_null() && !tried_region && size > 0 && align.is_power_of_two() {
        region::enable();
        return unsafe { region::alloc_aligned(align, size) }.cast();
    }
    ptr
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
    #[cfg(all(feature = "deko3d", not(feature = "vulkan")))]
    if region::contains(ptr.cast()) {
        let old_usable = unsafe { region::usable_size(ptr.cast()) };
        if old_usable == 0 {
            return core::ptr::null_mut();
        }
        let Some(new_rounded) = region::checked_rounded(size) else {
            return unsafe { __real__malloc_r(reent, size) };
        };
        if new_rounded == old_usable {
            return ptr;
        }
        if new_rounded < old_usable && size >= region::LARGE {
            unsafe { region::release_tail(ptr.cast(), new_rounded, old_usable) };
            return ptr;
        }
        let new = unsafe { __wrap__malloc_r(reent, size) };
        if !new.is_null() {
            unsafe {
                core::ptr::copy_nonoverlapping(ptr.cast::<u8>(), new.cast::<u8>(), old_usable.min(size));
                region::free_unsized(ptr.cast());
            }
            return new;
        }
        if new_rounded < old_usable {
            unsafe { region::release_tail(ptr.cast(), new_rounded, old_usable) };
            return ptr;
        }
        return core::ptr::null_mut();
    }
    let usable = unsafe { _malloc_usable_size_r(reent, ptr) };
    #[cfg(all(feature = "deko3d", not(feature = "vulkan")))]
    if size >= region::LARGE {
        region::enable();
        let new = unsafe { region::alloc_c(size, false) };
        if !new.is_null() {
            unsafe {
                core::ptr::copy_nonoverlapping(ptr.cast::<u8>(), new, usable.min(size));
                __wrap__free_r(reent, ptr);
            }
            return new.cast();
        }
        let once = || unsafe { __real__realloc_r(reent, ptr, size) }.cast();
        return or_after_drain(once(), once).cast();
    }
    let big = small_blocks::MAX_SIZE;
    if size <= usable && usable <= big {
        return ptr;
    }
    if usable > big && size > big {
        let once = || unsafe { __real__realloc_r(reent, ptr, size) }.cast();
        let new = or_after_drain(once(), once);
        if !new.is_null() {
            return new.cast();
        }
        #[cfg(all(feature = "deko3d", not(feature = "vulkan")))]
        {
            region::enable();
            let rescue = unsafe { region::alloc_c(size, false) };
            if !rescue.is_null() {
                unsafe {
                    core::ptr::copy_nonoverlapping(ptr.cast::<u8>(), rescue, usable.min(size));
                    __real__free_r(reent, ptr);
                }
                return rescue.cast();
            }
        }
        return core::ptr::null_mut();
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
