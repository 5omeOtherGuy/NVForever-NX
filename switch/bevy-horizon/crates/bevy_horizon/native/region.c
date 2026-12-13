// The top-down region without NVK: one owner for the top of the heap, shared by deko3d's memory
// blocks (bridge.c's allocation callbacks) and bevy_horizon's large Rust blocks (cached_malloc.rs).
//
// Ported from the region in bevy-horizon's patches/mesa-switch/0001-top-down-gpu-backing.patch
// (mesa-switch's src/nouveau/horizon/nouveau_horizon_memory.c; MIT, mesa-switch by danfromtico and
// NaGaa95, region by bevy-horizon), with libnx's Mutex for Mesa's simple_mtx. One addition: a
// bitmap of each block's lowest granule, so a block can be freed without its size, as deko3d's
// DkFreeFunc frees.
//
// newlib's malloc grows the heap up through sbrk, and libnx's _sbrk_r refuses to move the break past
// fake_heap_end, rereading it on every call. Lowering fake_heap_end hands the memory above it to the
// region without a fixed reservation; freed granules at the region's bottom go back by raising it.
// fake_heap_end only changes under newlib's malloc lock, which malloc holds around its sbrk calls.
// The lock order is the region's mutex, then the malloc lock; nothing here calls malloc.
//
// The region is off until bh_region_enable. bevy_horizon calls it only without its `vulkan` feature,
// whose NVK has its own region on fake_heap_end; off, every block here comes from malloc.
#include <malloc.h>
#include <reent.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <switch.h>

extern char *fake_heap_end;

#define GRANULE_B 0x10000ull
// 8 GiB of 64 KiB granules, more than any Switch heap.
#define MAX_GRANULES (1u << 17)
// Room the region always leaves above the CPU heap's break, so a region block never takes the CPU
// heap's last room to grow. Past this point blocks come from malloc.
#define CPU_RESERVE_B (16ull << 20)

static struct {
    Mutex mutex;
    bool enabled;
    bool initialized;
    // fake_heap_end before the region existed, and that rounded down to a granule. The region is
    // [top - granules * GRANULE_B, top). Granule 0 is the highest; a block's granules run from
    // its highest (first) to its lowest (first + count - 1).
    uintptr_t heap_end;
    uintptr_t top;
    uint32_t granules;
    uint64_t used_B;
    uint64_t gpu_used_B;
    uint64_t peak_B;
    // Blocks the region couldn't place while on, which came from malloc: deko3d's, Rust's.
    uint64_t gpu_fallbacks;
    uint64_t cpu_fallbacks;
    uint64_t used[MAX_GRANULES / 64];
    // Each block's lowest granule.
    uint64_t start[MAX_GRANULES / 64];
    // Granules belonging to GPU (deko3d) blocks, for GPU vs Rust accounting.
    uint64_t gpu[MAX_GRANULES / 64];
} region;

static bool bit(const uint64_t *map, uint32_t granule) {
    return (map[granule / 64] >> (granule % 64)) & 1;
}

static void set_bits(uint64_t *map, uint32_t first, uint32_t count, bool on) {
    for (uint32_t granule = first; granule < first + count; granule++) {
        const uint64_t mask = 1ull << (granule % 64);
        if (on)
            map[granule / 64] |= mask;
        else
            map[granule / 64] &= ~mask;
    }
}

static uintptr_t region_low(void) {
    return region.top - (uintptr_t)region.granules * GRANULE_B;
}

// Best fit among the region's free runs, at the high end of the run. 0 when no run fits.
static uintptr_t find_locked(uint64_t size_B, uint64_t align_B) {
    const uintptr_t top = region.top;
    const uint32_t granules = region.granules;
    uintptr_t best = 0;
    uint32_t best_run = UINT32_MAX;

    uint32_t granule = 0;
    while (granule < granules) {
        if (granule % 64 == 0 && granule + 64 <= granules && region.used[granule / 64] == UINT64_MAX) {
            granule += 64;
            continue;
        }
        if (bit(region.used, granule)) {
            granule++;
            continue;
        }
        const uint32_t run_first = granule;
        while (granule < granules && !bit(region.used, granule)) {
            if (granule % 64 == 0 && granule + 64 <= granules && region.used[granule / 64] == 0)
                granule += 64;
            else
                granule++;
        }
        const uint32_t run = granule - run_first;
        if ((uint64_t)run * GRANULE_B < size_B || run >= best_run)
            continue;
        // The run covers [run_low, run_high).
        const uintptr_t run_low = top - (uintptr_t)granule * GRANULE_B;
        const uintptr_t run_high = top - (uintptr_t)run_first * GRANULE_B;
        const uintptr_t start = (run_high - (uintptr_t)size_B) & ~(uintptr_t)(align_B - 1);
        if (start >= run_low) {
            best = start;
            best_run = run;
        }
    }
    return best;
}

// Extends the region down by lowering fake_heap_end. 0 when that would come within CPU_RESERVE_B of
// the CPU heap's break.
static uintptr_t grow_locked(uint64_t size_B, uint64_t align_B) {
    const uintptr_t low = region_low();
    if (low < size_B)
        return 0;
    const uintptr_t start = (low - (uintptr_t)size_B) & ~(uintptr_t)(align_B - 1);
    const uint64_t granules = (region.top - start) / GRANULE_B;
    if (granules > MAX_GRANULES)
        return 0;

    bool grown = false;
    __malloc_lock(_REENT);
    const uintptr_t brk = (uintptr_t)_sbrk_r(_REENT, 0);
    if (brk != (uintptr_t)-1 && start >= brk && start - brk >= CPU_RESERVE_B) {
        fake_heap_end = (char *)start;
        grown = true;
    }
    __malloc_unlock(_REENT);
    if (!grown)
        return 0;
    region.granules = (uint32_t)granules;
    return start;
}

// Gives unused granules at the bottom of the region back to sbrk.
static void shrink_locked(void) {
    uint32_t granules = region.granules;
    while (granules > 0 && !bit(region.used, granules - 1))
        granules--;
    if (granules == region.granules)
        return;
    region.granules = granules;
    const uintptr_t end = granules == 0 ? region.heap_end : region_low();
    __malloc_lock(_REENT);
    fake_heap_end = (char *)end;
    __malloc_unlock(_REENT);
}

void bh_region_enable(void) {
    mutexLock(&region.mutex);
    if (!region.initialized) {
        __malloc_lock(_REENT);
        const uintptr_t end = (uintptr_t)fake_heap_end;
        __malloc_unlock(_REENT);
        const uintptr_t top = end & ~(uintptr_t)(GRANULE_B - 1);
        if (top != 0) {
            region.heap_end = end;
            region.top = top;
            region.enabled = true;
            region.initialized = true;
        }
    }
    mutexUnlock(&region.mutex);
}

// A block of whole granules aligned to at least one, not zeroed; NULL when the region is off or
// can't place it, and the caller then uses malloc. gpu says whose block it is, for the counts.
void *bh_region_alloc(size_t align, size_t size, bool gpu) {
    if (size == 0 || (uint64_t)size > (1ull << 40) || align == 0 || (align & (align - 1)))
        return NULL;
    const uint64_t align_B = align < GRANULE_B ? GRANULE_B : align;
    const uint64_t size_B = ((uint64_t)size + GRANULE_B - 1) & ~(GRANULE_B - 1);

    mutexLock(&region.mutex);
    uintptr_t start = 0;
    if (region.enabled) {
        start = find_locked(size_B, align_B);
        if (start == 0)
            start = grow_locked(size_B, align_B);
        if (start != 0) {
            const uint32_t first = (uint32_t)((region.top - (start + (uintptr_t)size_B)) / GRANULE_B);
            const uint32_t count = (uint32_t)(size_B / GRANULE_B);
            set_bits(region.used, first, count, true);
            set_bits(region.start, first + count - 1, 1, true);
            if (gpu) {
                set_bits(region.gpu, first, count, true);
                region.gpu_used_B += size_B;
            }
            region.used_B += size_B;
            if (region.used_B > region.peak_B)
                region.peak_B = region.used_B;
        } else if (gpu) {
            region.gpu_fallbacks++;
        } else {
            region.cpu_fallbacks++;
        }
    }
    mutexUnlock(&region.mutex);
    return (void *)start;
}

static void report_bad_free(void) {
    static const char line[] = "bh_region: a free doesn't match a block in the region; leaking it\n";
    svcOutputDebugString(line, sizeof(line) - 1);
}

// Frees count granules from first, the highest; the region's lock is held. A sized free may be a
// block's tail (its high end), which leaves the block's lowest granule and its mark in place.
static bool release_locked(uint32_t first, uint32_t count) {
    bool valid = count != 0 && first + count <= region.granules;
    uint32_t gpu_granules = 0;
    for (uint32_t granule = first; valid && granule < first + count; granule++) {
        valid = bit(region.used, granule) && (granule == first + count - 1 || !bit(region.start, granule));
        if (bit(region.gpu, granule))
            gpu_granules++;
    }
    if (!valid)
        return false;
    set_bits(region.used, first, count, false);
    set_bits(region.start, first + count - 1, 1, false);
    if (gpu_granules != 0) {
        set_bits(region.gpu, first, count, false);
        region.gpu_used_B -= (uint64_t)gpu_granules * GRANULE_B;
    }
    region.used_B -= (uint64_t)count * GRANULE_B;
    shrink_locked();
    return true;
}

static bool in_region_locked(uintptr_t addr) {
    return region.granules != 0 && addr >= region_low() && addr < region.top;
}

// Frees a block, or the granules at its high end, given the size asked for. False, freeing nothing,
// when ptr isn't in the region (the block is malloc's).
bool bh_region_free(void *ptr, size_t size) {
    const uintptr_t addr = (uintptr_t)ptr;
    if (ptr == NULL)
        return true;
    mutexLock(&region.mutex);
    if (!in_region_locked(addr)) {
        mutexUnlock(&region.mutex);
        return false;
    }
    const uint64_t size_B = ((uint64_t)size + GRANULE_B - 1) & ~(GRANULE_B - 1);
    bool valid = size_B != 0 && addr % GRANULE_B == 0 && size_B <= region.top - addr;
    if (valid) {
        const uint32_t first = (uint32_t)((region.top - (addr + (uintptr_t)size_B)) / GRANULE_B);
        valid = release_locked(first, (uint32_t)(size_B / GRANULE_B));
    }
    mutexUnlock(&region.mutex);
    if (!valid)
        report_bad_free();
    return true;
}

// Frees the block at ptr whatever its size: its granules from its lowest, which carries a mark, up
// to a free granule, another block's mark, or the top. False when ptr isn't in the region.
bool bh_region_free_unsized(void *ptr) {
    const uintptr_t addr = (uintptr_t)ptr;
    if (ptr == NULL)
        return true;
    mutexLock(&region.mutex);
    if (!in_region_locked(addr)) {
        mutexUnlock(&region.mutex);
        return false;
    }
    bool valid = addr % GRANULE_B == 0;
    if (valid) {
        const uint32_t lowest = (uint32_t)((region.top - addr) / GRANULE_B) - 1;
        valid = bit(region.start, lowest) && bit(region.used, lowest);
        if (valid) {
            uint32_t first = lowest;
            while (first > 0 && bit(region.used, first - 1) && !bit(region.start, first - 1))
                first--;
            valid = release_locked(first, lowest - first + 1);
        }
    }
    mutexUnlock(&region.mutex);
    if (!valid)
        report_bad_free();
    return true;
}

// Size in bytes of the live region block starting at ptr (a multiple of GRANULE_B), or 0 when ptr
// is not a valid live block in the region.
size_t bh_region_usable_size(const void *ptr) {
    const uintptr_t addr = (uintptr_t)ptr;
    if (ptr == NULL)
        return 0;
    mutexLock(&region.mutex);
    if (!in_region_locked(addr) || addr % GRANULE_B != 0) {
        mutexUnlock(&region.mutex);
        return 0;
    }
    const uint32_t lowest = (uint32_t)((region.top - addr) / GRANULE_B) - 1;
    size_t bytes = 0;
    if (bit(region.start, lowest) && bit(region.used, lowest)) {
        uint32_t first = lowest;
        while (first > 0 && bit(region.used, first - 1) && !bit(region.start, first - 1))
            first--;
        bytes = (size_t)(lowest - first + 1) * GRANULE_B;
    }
    mutexUnlock(&region.mutex);
    return bytes;
}

static uint64_t largest_free_run_locked(void) {
    const uint32_t granules = region.granules;
    uint32_t max_run = 0;
    uint32_t granule = 0;
    while (granule < granules) {
        if (granule % 64 == 0 && granule + 64 <= granules && region.used[granule / 64] == UINT64_MAX) {
            granule += 64;
            continue;
        }
        if (bit(region.used, granule)) {
            granule++;
            continue;
        }
        const uint32_t run_first = granule;
        while (granule < granules && !bit(region.used, granule)) {
            if (granule % 64 == 0 && granule + 64 <= granules && region.used[granule / 64] == 0)
                granule += 64;
            else
                granule++;
        }
        const uint32_t run = granule - run_first;
        if (run > max_run)
            max_run = run;
    }
    return (uint64_t)max_run * GRANULE_B;
}

// Extended stats: extent, total live bytes, GPU live bytes, peak, largest contiguous free run, and fallbacks.
void bh_region_stats_ext(uint64_t *size_B, uint64_t *used_B, uint64_t *gpu_used_B, uint64_t *peak_B,
                         uint64_t *largest_free_B, uint64_t *gpu_fallbacks, uint64_t *cpu_fallbacks) {
    mutexLock(&region.mutex);
    if (size_B)
        *size_B = (uint64_t)region.granules * GRANULE_B;
    if (used_B)
        *used_B = region.used_B;
    if (gpu_used_B)
        *gpu_used_B = region.gpu_used_B;
    if (peak_B)
        *peak_B = region.peak_B;
    if (largest_free_B)
        *largest_free_B = largest_free_run_locked();
    if (gpu_fallbacks)
        *gpu_fallbacks = region.gpu_fallbacks;
    if (cpu_fallbacks)
        *cpu_fallbacks = region.cpu_fallbacks;
    mutexUnlock(&region.mutex);
}

// The region's extent, the bytes in its blocks now and at the most, and the blocks it couldn't place.
void bh_region_stats(uint64_t *size_B, uint64_t *used_B, uint64_t *peak_B, uint64_t *gpu_fallbacks,
                     uint64_t *cpu_fallbacks) {
    bh_region_stats_ext(size_B, used_B, NULL, peak_B, NULL, gpu_fallbacks, cpu_fallbacks);
}
