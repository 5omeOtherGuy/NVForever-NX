#include "dk_render.h"
#include <stdlib.h>
#include <string.h>

static uint64_t align_up64(uint64_t v, uint64_t a) {
    return (v + a - 1) & ~(a - 1);
}

static uint32_t align_up32(uint32_t v, uint32_t a) {
    if (a <= 1) return v;
    return (v + a - 1) & ~(a - 1);
}

DkMemBlock nvs_create_memblock(DkDevice device, uint64_t size, uint32_t flags) {
    uint64_t aligned = align_up64(size, DK_MEMBLOCK_ALIGNMENT);
    if (!aligned || aligned > (uint64_t)UINT32_MAX)
        return NULL;
    DkMemBlockMaker maker;
    dkMemBlockMakerDefaults(&maker, device, (uint32_t)aligned);
    maker.flags = flags;
    DkMemBlock blk = dkMemBlockCreate(&maker);
    if (!blk && bh_small_cache_release) {
        if (bh_small_cache_release()) {
            blk = dkMemBlockCreate(&maker);
        }
    }
    return blk;
}

static bool slab_try_alloc(NvsSlab *slab, uint32_t size, uint32_t align, uint32_t *off_out) {
    NvsFreeSpan **prev = &slab->free_list;
    NvsFreeSpan *cur = slab->free_list;
    while (cur) {
        uint32_t aligned = align_up32(cur->offset, align);
        uint32_t pad = aligned - cur->offset;
        if (cur->size >= pad + size) {
            uint32_t tail_off = aligned + size;
            uint32_t tail_sz = (cur->offset + cur->size) - tail_off;
            if (pad > 0 && tail_sz > 0) {
                NvsFreeSpan *tail = (NvsFreeSpan *)malloc(sizeof(NvsFreeSpan));
                if (!tail) return false;
                tail->offset = tail_off;
                tail->size = tail_sz;
                tail->next = cur->next;
                cur->size = pad;
                cur->next = tail;
            } else if (pad > 0) {
                cur->size = pad;
            } else if (tail_sz > 0) {
                cur->offset = tail_off;
                cur->size = tail_sz;
            } else {
                *prev = cur->next;
                free(cur);
            }
            slab->used += size;
            *off_out = aligned;
            return true;
        }
        prev = &cur->next;
        cur = cur->next;
    }
    return false;
}

static void slab_free_span(NvsSlab *slab, uint32_t offset, uint32_t size) {
    if (!size) return;
    if (slab->used >= size) slab->used -= size;
    else slab->used = 0;

    NvsFreeSpan **prev = &slab->free_list;
    NvsFreeSpan *cur = slab->free_list;
    while (cur && cur->offset < offset) {
        prev = &cur->next;
        cur = cur->next;
    }

    NvsFreeSpan *node = (NvsFreeSpan *)malloc(sizeof(NvsFreeSpan));
    if (!node) return;
    node->offset = offset;
    node->size = size;
    node->next = cur;
    *prev = node;

    /* Coalesce with next span. */
    if (node->next && node->offset + node->size == node->next->offset) {
        NvsFreeSpan *n = node->next;
        node->size += n->size;
        node->next = n->next;
        free(n);
    }

    /* Coalesce with previous span if adjacent. */
    if (slab->free_list != node) {
        NvsFreeSpan *p = slab->free_list;
        while (p && p->next != node) p = p->next;
        if (p && p->offset + p->size == node->offset) {
            p->size += node->size;
            p->next = node->next;
            free(node);
        }
    }
}

bool nvs_pool_alloc(NvsRenderer *r, bool is_img, uint32_t size, uint32_t align, NvsGpuAlloc *out) {
    if (!size) return false;
    if (align < 256) align = 256;
    size = align_up32(size, 64);

    NvsSlab *slabs = is_img ? r->img_slabs : r->buf_slabs;
    uint32_t *count = is_img ? &r->img_slab_count : &r->buf_slab_count;
    const uint32_t max_slabs = is_img ? NVS_MAX_IMG_SLABS : NVS_MAX_BUF_SLABS;
    const uint32_t default_cap = is_img ? NVS_IMG_SLAB_BYTES : NVS_BUF_SLAB_BYTES;

    for (uint32_t i = 0; i < *count; ++i) {
        if (!slabs[i].mem) continue;
        uint32_t off = 0;
        if (slab_try_alloc(&slabs[i], size, align, &off)) {
            out->slab_idx = i;
            out->offset = off;
            out->size = size;
            out->gpu_addr = slabs[i].gpu_base + off;
            return true;
        }
    }

    uint32_t idx = *count;
    for (uint32_t i = 0; i < *count; ++i) {
        if (!slabs[i].mem) {
            idx = i;
            break;
        }
    }
    if (idx >= max_slabs) return false;
    uint32_t cap = default_cap;
    if (size + align > cap) {
        cap = (uint32_t)align_up64((uint64_t)size + align, 1024 * 1024);
    }
    uint32_t flags = is_img
        ? (DkMemBlockFlags_Image | DkMemBlockFlags_CpuUncached | DkMemBlockFlags_GpuCached)
        : (DkMemBlockFlags_CpuUncached | DkMemBlockFlags_GpuCached);
    DkMemBlock mem = nvs_create_memblock(r->device, cap, flags);
    if (!mem) return false;

    NvsFreeSpan *initial = (NvsFreeSpan *)malloc(sizeof(NvsFreeSpan));
    if (!initial) {
        dkMemBlockDestroy(mem);
        return false;
    }
    initial->offset = 0;
    initial->size = cap;
    initial->next = NULL;

    if (idx == *count) {
        (*count)++;
    }
    slabs[idx].mem = mem;
    slabs[idx].gpu_base = dkMemBlockGetGpuAddr(mem);
    slabs[idx].capacity = cap;
    slabs[idx].used = 0;
    slabs[idx].free_list = initial;

    uint32_t off = 0;
    if (!slab_try_alloc(&slabs[idx], size, align, &off)) {
        free(initial);
        dkMemBlockDestroy(mem);
        memset(&slabs[idx], 0, sizeof(slabs[idx]));
        return false;
    }
    out->slab_idx = idx;
    out->offset = off;
    out->size = size;
    out->gpu_addr = slabs[idx].gpu_base + off;
    return true;
}

void nvs_pool_free_now(NvsRenderer *r, bool is_img, NvsGpuAlloc alloc) {
    if (!alloc.size) return;
    NvsSlab *slabs = is_img ? r->img_slabs : r->buf_slabs;
    uint32_t count = is_img ? r->img_slab_count : r->buf_slab_count;
    if (alloc.slab_idx >= count || !slabs[alloc.slab_idx].mem) return;
    slab_free_span(&slabs[alloc.slab_idx], alloc.offset, alloc.size);
}

void nvs_defer_free(NvsRenderer *r, uint32_t slot, bool is_img, NvsGpuAlloc alloc) {
    if (!alloc.size) return;
    slot %= NVS_FRAMES_IN_FLIGHT;
    if (r->defer_len[slot] == r->defer_cap[slot]) {
        uint32_t ncap = r->defer_cap[slot] ? r->defer_cap[slot] * 2 : 128;
        NvsDeferredFree *nb = (NvsDeferredFree *)realloc(r->defer[slot], ncap * sizeof(NvsDeferredFree));
        if (!nb) return;
        r->defer[slot] = nb;
        r->defer_cap[slot] = ncap;
    }
    r->defer[slot][r->defer_len[slot]++] = (NvsDeferredFree){ .is_img = is_img, .alloc = alloc };
}

static void reclaim_empty_slabs(NvsSlab *slabs, uint32_t *count, uint32_t keep_resident) {
    for (uint32_t i = keep_resident; i < *count; ++i) {
        if (slabs[i].mem && slabs[i].used == 0) {
            NvsFreeSpan *cur = slabs[i].free_list;
            while (cur) {
                NvsFreeSpan *n = cur->next;
                free(cur);
                cur = n;
            }
            dkMemBlockDestroy(slabs[i].mem);
            memset(&slabs[i], 0, sizeof(slabs[i]));
        }
    }
    while (*count > keep_resident && !slabs[*count - 1].mem) {
        (*count)--;
    }
}

void nvs_flush_deferred(NvsRenderer *r, uint32_t slot) {
    slot %= NVS_FRAMES_IN_FLIGHT;
    bool freed_any = r->defer_len[slot] > 0;
    for (uint32_t i = 0; i < r->defer_len[slot]; ++i) {
        nvs_pool_free_now(r, r->defer[slot][i].is_img, r->defer[slot][i].alloc);
    }
    r->defer_len[slot] = 0;
    if (freed_any) {
        /* Every span in an empty slab (used == 0) was already freed post-fence, so GPU is idle on it. */
        reclaim_empty_slabs(r->buf_slabs, &r->buf_slab_count, 2);
        reclaim_empty_slabs(r->img_slabs, &r->img_slab_count, 2);
    }
}

static void destroy_slab_array(NvsSlab *slabs, uint32_t count) {
    for (uint32_t i = 0; i < count; ++i) {
        NvsFreeSpan *cur = slabs[i].free_list;
        while (cur) {
            NvsFreeSpan *n = cur->next;
            free(cur);
            cur = n;
        }
        if (slabs[i].mem) dkMemBlockDestroy(slabs[i].mem);
    }
}

void nvs_pools_destroy(NvsRenderer *r) {
    for (uint32_t s = 0; s < NVS_FRAMES_IN_FLIGHT; ++s) {
        free(r->defer[s]);
        r->defer[s] = NULL;
        r->defer_len[s] = 0;
        r->defer_cap[s] = 0;
    }
    destroy_slab_array(r->buf_slabs, r->buf_slab_count);
    destroy_slab_array(r->img_slabs, r->img_slab_count);
    r->buf_slab_count = 0;
    r->img_slab_count = 0;
}

void nvs_pool_totals(const NvsRenderer *r, uint64_t *buf_used, uint64_t *buf_cap, uint64_t *img_used, uint64_t *img_cap) {
    uint64_t bu = 0, bc = 0, iu = 0, ic = 0;
    for (uint32_t i = 0; i < r->buf_slab_count; ++i) {
        bu += r->buf_slabs[i].used;
        bc += r->buf_slabs[i].capacity;
    }
    for (uint32_t i = 0; i < r->img_slab_count; ++i) {
        iu += r->img_slabs[i].used;
        ic += r->img_slabs[i].capacity;
    }
    *buf_used = bu;
    *buf_cap = bc;
    *img_used = iu;
    *img_cap = ic;
}

bool nvs_ring_init(DkDevice device, NvsLinearRing *ring, uint32_t cap, uint32_t flags) {
    memset(ring, 0, sizeof(*ring));
    ring->mem = nvs_create_memblock(device, cap, flags);
    if (!ring->mem) return false;
    ring->cpu = (uint8_t *)dkMemBlockGetCpuAddr(ring->mem);
    ring->gpu = dkMemBlockGetGpuAddr(ring->mem);
    ring->cap = cap;
    ring->head = 0;
    return true;
}

void nvs_ring_destroy(NvsLinearRing *ring) {
    if (ring->mem) dkMemBlockDestroy(ring->mem);
    memset(ring, 0, sizeof(*ring));
}

void nvs_ring_reset(NvsLinearRing *ring) {
    ring->head = 0;
}

bool nvs_ring_alloc(NvsLinearRing *ring, uint32_t size, uint32_t align, uint8_t **cpu_out, DkGpuAddr *gpu_out) {
    uint32_t off = align_up32(ring->head, align ? align : 16);
    if (off + size > ring->cap) return false;
    ring->head = off + size;
    if (cpu_out) *cpu_out = ring->cpu + off;
    if (gpu_out) *gpu_out = ring->gpu + off;
    return true;
}
