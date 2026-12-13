#include "dk_render.h"
#include <stdlib.h>
#include <string.h>

enum { DEFAULT_W = 1280, DEFAULT_H = 720 };

DkImageFormat nvs_map_format(uint32_t fmt, uint32_t *bw, uint32_t *bh, uint32_t *bb) {
    *bw = 1; *bh = 1; *bb = 4;
    switch (fmt) {
        case NVS_FMT_RGBA8_UNORM: return DkImageFormat_RGBA8_Unorm;
        case NVS_FMT_RGBA8_SRGB:  return DkImageFormat_RGBA8_Unorm_sRGB;
        case NVS_FMT_BGRA8_SRGB:  return DkImageFormat_BGRA8_Unorm_sRGB;
        case NVS_FMT_R8_UNORM:    *bb = 1; return DkImageFormat_R8_Unorm;
        case NVS_FMT_RG8_UNORM:   *bb = 2; return DkImageFormat_RG8_Unorm;
        case NVS_FMT_RGBA16F:     *bb = 8; return DkImageFormat_RGBA16_Float;
        case NVS_FMT_R32F:        *bb = 4; return DkImageFormat_R32_Float;
        case NVS_FMT_BC1_UNORM:   *bw = 4; *bh = 4; *bb = 8;  return DkImageFormat_RGBA_BC1;
        case NVS_FMT_BC1_SRGB:    *bw = 4; *bh = 4; *bb = 8;  return DkImageFormat_RGBA_BC1_sRGB;
        case NVS_FMT_BC2_UNORM:   *bw = 4; *bh = 4; *bb = 16; return DkImageFormat_RGBA_BC2;
        case NVS_FMT_BC2_SRGB:    *bw = 4; *bh = 4; *bb = 16; return DkImageFormat_RGBA_BC2_sRGB;
        case NVS_FMT_BC3_UNORM:   *bw = 4; *bh = 4; *bb = 16; return DkImageFormat_RGBA_BC3;
        case NVS_FMT_BC3_SRGB:    *bw = 4; *bh = 4; *bb = 16; return DkImageFormat_RGBA_BC3_sRGB;
        case NVS_FMT_BC4_UNORM:   *bw = 4; *bh = 4; *bb = 8;  return DkImageFormat_R_BC4_Unorm;
        case NVS_FMT_BC5_UNORM:   *bw = 4; *bh = 4; *bb = 16; return DkImageFormat_RG_BC5_Unorm;
        case NVS_FMT_BC7_UNORM:   *bw = 4; *bh = 4; *bb = 16; return DkImageFormat_RGBA_BC7_Unorm;
        case NVS_FMT_BC7_SRGB:    *bw = 4; *bh = 4; *bb = 16; return DkImageFormat_RGBA_BC7_Unorm_sRGB;
        default:                  return DkImageFormat_RGBA8_Unorm;
    }
}

static bool init_samplers(NvsRenderer *r) {
    uint64_t bytes = (uint64_t)NVS_MAX_SAMPLERS * sizeof(DkSamplerDescriptor);
    r->samp_desc_mem = nvs_create_memblock(r->device, bytes, DkMemBlockFlags_CpuUncached | DkMemBlockFlags_GpuCached);
    if (!r->samp_desc_mem) return false;
    r->samp_descs = (DkSamplerDescriptor *)dkMemBlockGetCpuAddr(r->samp_desc_mem);
    r->samp_desc_gpu = dkMemBlockGetGpuAddr(r->samp_desc_mem);
    memset(r->samp_descs, 0, bytes);

    DkSampler s;
    /* 0: World repeat trilinear aniso8 */
    dkSamplerDefaults(&s);
    s.minFilter = DkFilter_Linear; s.magFilter = DkFilter_Linear; s.mipFilter = DkMipFilter_Linear;
    s.wrapMode[0] = s.wrapMode[1] = s.wrapMode[2] = DkWrapMode_Repeat;
    s.maxAnisotropy = 8.0f;
    dkSamplerDescriptorInitialize(&r->samp_descs[NVS_SAMP_WORLD_REPEAT], &s);

    /* 1: World clamp trilinear aniso4 */
    s.wrapMode[0] = s.wrapMode[1] = s.wrapMode[2] = DkWrapMode_ClampToEdge;
    s.maxAnisotropy = 4.0f;
    dkSamplerDescriptorInitialize(&r->samp_descs[NVS_SAMP_WORLD_CLAMP], &s);

    /* 2: UI / post linear */
    dkSamplerDefaults(&s);
    s.minFilter = DkFilter_Linear; s.magFilter = DkFilter_Linear; s.mipFilter = DkMipFilter_None;
    s.wrapMode[0] = s.wrapMode[1] = s.wrapMode[2] = DkWrapMode_ClampToEdge;
    dkSamplerDescriptorInitialize(&r->samp_descs[NVS_SAMP_UI_LINEAR], &s);

    /* 3: UI / depth nearest */
    dkSamplerDefaults(&s);
    s.minFilter = DkFilter_Nearest; s.magFilter = DkFilter_Nearest; s.mipFilter = DkMipFilter_None;
    s.wrapMode[0] = s.wrapMode[1] = s.wrapMode[2] = DkWrapMode_ClampToEdge;
    dkSamplerDescriptorInitialize(&r->samp_descs[NVS_SAMP_UI_NEAREST], &s);

    /* 4: Repeat linear no mip */
    dkSamplerDefaults(&s);
    s.minFilter = DkFilter_Linear; s.magFilter = DkFilter_Linear; s.mipFilter = DkMipFilter_None;
    s.wrapMode[0] = s.wrapMode[1] = s.wrapMode[2] = DkWrapMode_Repeat;
    dkSamplerDescriptorInitialize(&r->samp_descs[NVS_SAMP_REPEAT_NOMIP], &s);

    /* 5: Shadow PCF compare (standard Z: fragment z <= shadow depth => lit) */
    dkSamplerDefaults(&s);
    s.minFilter = DkFilter_Linear; s.magFilter = DkFilter_Linear; s.mipFilter = DkMipFilter_None;
    s.wrapMode[0] = s.wrapMode[1] = s.wrapMode[2] = DkWrapMode_ClampToBorder;
    s.borderColor[0].value_f = 1.0f; s.borderColor[1].value_f = 1.0f;
    s.borderColor[2].value_f = 1.0f; s.borderColor[3].value_f = 1.0f;
    s.compareEnable = true;
    s.compareOp = DkCompareOp_Lequal;
    dkSamplerDescriptorInitialize(&r->samp_descs[NVS_SAMP_SHADOW_PCF], &s);
    return true;
}

static bool init_fallbacks(NvsRenderer *r) {
    DkImageLayoutMaker lm;
    DkImageLayout layout;
    dkImageLayoutMakerDefaults(&lm, r->device);
    lm.type = DkImageType_2D;
    lm.format = DkImageFormat_RGBA8_Unorm;
    lm.dimensions[0] = 1; lm.dimensions[1] = 1; lm.dimensions[2] = 1;
    lm.mipLevels = 1;
    dkImageLayoutInitialize(&layout, &lm);
    uint64_t sz = dkImageLayoutGetSize(&layout);
    uint64_t align = dkImageLayoutGetAlignment(&layout);
    if (align < 512) align = 512;
    uint64_t stride = (sz + align - 1) & ~(align - 1);

    r->fallback_mem = nvs_create_memblock(r->device, stride * 3,
        DkMemBlockFlags_Image | DkMemBlockFlags_CpuUncached | DkMemBlockFlags_GpuCached);
    if (!r->fallback_mem) return false;

    const uint8_t pixels[3][4] = {
        {255, 255, 255, 255}, /* 0: white */
        {128, 128, 255,   0}, /* 1: flat normal + spec 0 */
        {  0,   0,   0,   0}, /* 2: transparent black */
    };

    dkCmdBufClear(r->cmd[0]);
    nvs_ring_reset(&r->upload_ring[0]);
    for (uint32_t i = 0; i < 3; ++i) {
        dkImageInitialize(&r->fallback_imgs[i], &layout, r->fallback_mem, (uint32_t)(i * stride));
        DkImageView view;
        dkImageViewDefaults(&view, &r->fallback_imgs[i]);
        dkImageDescriptorInitialize(&r->img_descs[i], &view, false, false);

        uint8_t *cpu = NULL;
        DkGpuAddr gpu = 0;
        if (!nvs_ring_alloc(&r->upload_ring[0], 16, 16, &cpu, &gpu)) return false;
        memcpy(cpu, pixels[i], 4);
        DkCopyBuf cb = { gpu, 4, 4 };
        DkImageRect rect = { 0, 0, 0, 1, 1, 1 };
        dkCmdBufCopyBufferToImage(r->cmd[0], &cb, &view, &rect, 0);
    }
    dkCmdBufBarrier(r->cmd[0], DkBarrier_Primitives, DkInvalidateFlags_Image | DkInvalidateFlags_Descriptors);
    dkQueueSubmitCommands(r->queue, dkCmdBufFinishList(r->cmd[0]));
    dkQueueWaitIdle(r->queue);
    return true;
}

static bool init_render_targets(NvsRenderer *r, uint32_t w, uint32_t h) {
    /* HDR Color Target (RGBA16_Float) */
    DkImageLayoutMaker lm;
    DkImageLayout layout;
    dkImageLayoutMakerDefaults(&lm, r->device);
    lm.type = DkImageType_2D;
    lm.flags = DkImageFlags_UsageRender | DkImageFlags_HwCompression;
    lm.format = DkImageFormat_RGBA16_Float;
    lm.dimensions[0] = w; lm.dimensions[1] = h; lm.dimensions[2] = 1;
    lm.mipLevels = 1;
    dkImageLayoutInitialize(&layout, &lm);
    r->hdr_mem = nvs_create_memblock(r->device, dkImageLayoutGetSize(&layout),
        DkMemBlockFlags_Image | DkMemBlockFlags_CpuUncached | DkMemBlockFlags_GpuCached);
    if (!r->hdr_mem) return false;
    dkImageInitialize(&r->hdr_img, &layout, r->hdr_mem, 0);
    dkImageViewDefaults(&r->hdr_view, &r->hdr_img);
    dkImageDescriptorInitialize(&r->img_descs[NVS_TEX_HDR_COLOR], &r->hdr_view, false, false);

    /* Reverse-Z Depth Target (ZF32) */
    dkImageLayoutMakerDefaults(&lm, r->device);
    lm.type = DkImageType_2D;
    lm.flags = DkImageFlags_UsageRender | DkImageFlags_HwCompression;
    lm.format = DkImageFormat_ZF32;
    lm.dimensions[0] = w; lm.dimensions[1] = h; lm.dimensions[2] = 1;
    lm.mipLevels = 1;
    dkImageLayoutInitialize(&layout, &lm);
    r->depth_mem = nvs_create_memblock(r->device, dkImageLayoutGetSize(&layout),
        DkMemBlockFlags_Image | DkMemBlockFlags_CpuUncached | DkMemBlockFlags_GpuCached);
    if (!r->depth_mem) return false;
    dkImageInitialize(&r->depth_img, &layout, r->depth_mem, 0);
    dkImageViewDefaults(&r->depth_view, &r->depth_img);
    dkImageDescriptorInitialize(&r->img_descs[NVS_TEX_SCENE_DEPTH], &r->depth_view, false, false);

    /* 2-Cascade Directional Shadow Maps (1024x1024 ZF32 each) */
    dkImageLayoutMakerDefaults(&lm, r->device);
    lm.type = DkImageType_2D;
    lm.flags = DkImageFlags_UsageRender | DkImageFlags_HwCompression;
    lm.format = DkImageFormat_ZF32;
    lm.dimensions[0] = NVS_SHADOW_SIZE; lm.dimensions[1] = NVS_SHADOW_SIZE; lm.dimensions[2] = 1;
    lm.mipLevels = 1;
    dkImageLayoutInitialize(&layout, &lm);
    uint64_t sh_sz = dkImageLayoutGetSize(&layout);
    for (uint32_t c = 0; c < 2; ++c) {
        r->shadow_mem[c] = nvs_create_memblock(r->device, sh_sz,
            DkMemBlockFlags_Image | DkMemBlockFlags_CpuUncached | DkMemBlockFlags_GpuCached);
        if (!r->shadow_mem[c]) return false;
        dkImageInitialize(&r->shadow_img[c], &layout, r->shadow_mem[c], 0);
        dkImageViewDefaults(&r->shadow_view[c], &r->shadow_img[c]);
        dkImageDescriptorInitialize(&r->img_descs[NVS_TEX_SHADOW0 + c], &r->shadow_view[c], false, false);
    }
    return true;
}

static bool init_shaders(NvsRenderer *r, const NvsShaderBlob *blobs, uint32_t count) {
    if (count != NVS_SH_COUNT) return false;
    uint64_t total = 0;
    for (uint32_t i = 0; i < count; ++i) {
        if (!blobs[i].data || !blobs[i].size) return false;
        total = (total + DK_SHADER_CODE_ALIGNMENT - 1) & ~(uint64_t)(DK_SHADER_CODE_ALIGNMENT - 1);
        total += blobs[i].size;
    }
    total += DK_SHADER_CODE_UNUSABLE_SIZE;
    r->shader_mem = nvs_create_memblock(r->device, total,
        DkMemBlockFlags_CpuUncached | DkMemBlockFlags_GpuCached | DkMemBlockFlags_Code);
    if (!r->shader_mem) return false;
    uint8_t *dst = (uint8_t *)dkMemBlockGetCpuAddr(r->shader_mem);
    uint32_t off = 0;
    for (uint32_t i = 0; i < count; ++i) {
        off = (off + DK_SHADER_CODE_ALIGNMENT - 1) & ~(uint32_t)(DK_SHADER_CODE_ALIGNMENT - 1);
        memcpy(dst + off, blobs[i].data, blobs[i].size);
        DkShaderMaker sm;
        dkShaderMakerDefaults(&sm, r->shader_mem, off);
        dkShaderInitialize(&r->shaders[i], &sm);
        if (!dkShaderIsValid(&r->shaders[i])) return false;
        off += blobs[i].size;
    }
    return true;
}

bool nvs_renderer_ensure_rtt(NvsRenderer *r, uint32_t rtt_slot, uint32_t w, uint32_t h) {
    if (rtt_slot >= NVS_MAX_RTTS || !w || !h) return false;
    NvsRttTarget *t = &r->rtts[rtt_slot];
    if (t->live && t->width == w && t->height == h) return true;
    if (t->live) {
        dkQueueWaitIdle(r->queue);
        dkMemBlockDestroy(t->mem);
        memset(t, 0, sizeof(*t));
    }
    DkImageLayoutMaker lm;
    DkImageLayout layout;
    dkImageLayoutMakerDefaults(&lm, r->device);
    lm.type = DkImageType_2D;
    lm.flags = DkImageFlags_UsageRender | DkImageFlags_HwCompression;
    lm.format = DkImageFormat_RGBA8_Unorm;
    lm.dimensions[0] = w; lm.dimensions[1] = h; lm.dimensions[2] = 1;
    lm.mipLevels = 1;
    dkImageLayoutInitialize(&layout, &lm);
    t->mem = nvs_create_memblock(r->device, dkImageLayoutGetSize(&layout),
        DkMemBlockFlags_Image | DkMemBlockFlags_CpuUncached | DkMemBlockFlags_GpuCached);
    if (!t->mem) return false;
    dkImageInitialize(&t->image, &layout, t->mem, 0);
    dkImageViewDefaults(&t->view, &t->image);
    t->width = w;
    t->height = h;
    t->live = true;
    dkImageDescriptorInitialize(&r->img_descs[NVS_TEX_RTT_BASE + rtt_slot], &t->view, false, false);
    return true;
}

void nvs_renderer_close(void *ptr) {
    NvsRenderer *r = (NvsRenderer *)ptr;
    if (!r) return;
    if (r->queue) dkQueueWaitIdle(r->queue);
    if (r->swapchain) dkSwapchainDestroy(r->swapchain);
    for (uint32_t i = 0; i < NVS_SWAPCHAIN_IMAGES; ++i)
        if (r->swap_mem[i]) dkMemBlockDestroy(r->swap_mem[i]);
    if (r->hdr_mem) dkMemBlockDestroy(r->hdr_mem);
    if (r->depth_mem) dkMemBlockDestroy(r->depth_mem);
    for (uint32_t c = 0; c < 2; ++c)
        if (r->shadow_mem[c]) dkMemBlockDestroy(r->shadow_mem[c]);
    for (uint32_t i = 0; i < NVS_MAX_RTTS; ++i)
        if (r->rtts[i].mem) dkMemBlockDestroy(r->rtts[i].mem);
    nvs_pools_destroy(r);
    if (r->fallback_mem) dkMemBlockDestroy(r->fallback_mem);
    if (r->shader_mem) dkMemBlockDestroy(r->shader_mem);
    if (r->img_desc_mem) dkMemBlockDestroy(r->img_desc_mem);
    if (r->samp_desc_mem) dkMemBlockDestroy(r->samp_desc_mem);
    if (r->ts_mem) dkMemBlockDestroy(r->ts_mem);
    for (uint32_t f = 0; f < NVS_FRAMES_IN_FLIGHT; ++f) {
        nvs_ring_destroy(&r->upload_ring[f]);
        nvs_ring_destroy(&r->frame_ring[f]);
        if (r->cmd[f]) dkCmdBufDestroy(r->cmd[f]);
        if (r->cmd_mem[f]) dkMemBlockDestroy(r->cmd_mem[f]);
    }
    if (r->queue) dkQueueDestroy(r->queue);
    if (r->device) dkDeviceDestroy(r->device);
    free(r);
}

void *nvs_renderer_open(const NvsShaderBlob *blobs, uint32_t blob_count, uint32_t swap_interval,
                        uint32_t *w_out, uint32_t *h_out, int *step_out) {
    *step_out = 0;
    NvsRenderer *r = (NvsRenderer *)calloc(1, sizeof(NvsRenderer));
    if (!r) return NULL;
    r->swap_interval = swap_interval ? swap_interval : 1;

    /* Step 1: Device */
    DkDeviceMaker dm;
    dkDeviceMakerDefaults(&dm);
    dm.flags = DkDeviceFlags_DepthZeroToOne | DkDeviceFlags_OriginUpperLeft;
    r->device = dkDeviceCreate(&dm);
    if (!r->device) goto fail;
    *step_out = 1;

    /* Step 2: Queue */
    DkQueueMaker qm;
    dkQueueMakerDefaults(&qm, r->device);
    qm.flags = DkQueueFlags_Graphics | DkQueueFlags_EnableZcull;
    qm.commandMemorySize = 256 * 1024;
    qm.flushThreshold = 64 * 1024;
    r->queue = dkQueueCreate(&qm);
    if (!r->queue) goto fail;
    *step_out = 2;

    /* Step 3: Command buffers & per-frame rings */
    for (uint32_t f = 0; f < NVS_FRAMES_IN_FLIGHT; ++f) {
        DkCmdBufMaker cm;
        dkCmdBufMakerDefaults(&cm, r->device);
        r->cmd[f] = dkCmdBufCreate(&cm);
        r->cmd_mem[f] = nvs_create_memblock(r->device, NVS_CMD_MEM_BYTES,
            DkMemBlockFlags_CpuUncached | DkMemBlockFlags_GpuUncached);
        if (!r->cmd[f] || !r->cmd_mem[f]) goto fail;
        dkCmdBufAddMemory(r->cmd[f], r->cmd_mem[f], 0, NVS_CMD_MEM_BYTES);

        if (!nvs_ring_init(r->device, &r->upload_ring[f], NVS_UPLOAD_RING_BYTES,
                DkMemBlockFlags_CpuUncached | DkMemBlockFlags_GpuCached)) goto fail;
        if (!nvs_ring_init(r->device, &r->frame_ring[f], NVS_FRAME_RING_BYTES,
                DkMemBlockFlags_CpuUncached | DkMemBlockFlags_GpuCached)) goto fail;
    }
    r->ts_mem = nvs_create_memblock(r->device, NVS_FRAMES_IN_FLIGHT * NVS_TS_SLOTS * 16,
        DkMemBlockFlags_CpuUncached | DkMemBlockFlags_GpuUncached);
    if (!r->ts_mem) goto fail;
    r->ts_cpu = (uint64_t *)dkMemBlockGetCpuAddr(r->ts_mem);
    r->ts_gpu = dkMemBlockGetGpuAddr(r->ts_mem);
    memset(r->ts_cpu, 0, NVS_FRAMES_IN_FLIGHT * NVS_TS_SLOTS * 16);
    *step_out = 3;

    /* Step 4: Descriptor sets & shaders */
    uint64_t img_desc_bytes = (uint64_t)NVS_MAX_IMAGES * sizeof(DkImageDescriptor);
    r->img_desc_mem = nvs_create_memblock(r->device, img_desc_bytes,
        DkMemBlockFlags_CpuUncached | DkMemBlockFlags_GpuCached);
    if (!r->img_desc_mem) goto fail;
    r->img_descs = (DkImageDescriptor *)dkMemBlockGetCpuAddr(r->img_desc_mem);
    r->img_desc_gpu = dkMemBlockGetGpuAddr(r->img_desc_mem);
    memset(r->img_descs, 0, img_desc_bytes);

    if (!init_samplers(r)) goto fail;
    if (!init_fallbacks(r)) goto fail;
    if (!init_shaders(r, blobs, blob_count)) goto fail;
    *step_out = 4;

    /* Step 5: Swapchain + HDR/Depth/Shadow targets */
    NWindow *win = nwindowGetDefault();
    uint32_t w = 0, h = 0;
    if (R_FAILED(nwindowGetDimensions(win, &w, &h)) || !w || !h) {
        w = DEFAULT_W; h = DEFAULT_H;
        nwindowSetDimensions(win, w, h);
    }
    /* Cap internal render resolution to 1280x720 for handheld 30 FPS performance. */
    if (w > 1280) { w = 1280; h = 720; nwindowSetDimensions(win, w, h); }

    DkImageLayoutMaker lm;
    DkImageLayout layout;
    dkImageLayoutMakerDefaults(&lm, r->device);
    lm.type = DkImageType_2D;
    lm.flags = DkImageFlags_UsageRender | DkImageFlags_UsagePresent | DkImageFlags_HwCompression;
    lm.format = DkImageFormat_RGBA8_Unorm;
    lm.dimensions[0] = w; lm.dimensions[1] = h; lm.dimensions[2] = 1;
    lm.mipLevels = 1;
    dkImageLayoutInitialize(&layout, &lm);
    uint64_t swap_sz = dkImageLayoutGetSize(&layout);
    for (uint32_t i = 0; i < NVS_SWAPCHAIN_IMAGES; ++i) {
        r->swap_mem[i] = nvs_create_memblock(r->device, swap_sz,
            DkMemBlockFlags_Image | DkMemBlockFlags_CpuUncached | DkMemBlockFlags_GpuCached);
        if (!r->swap_mem[i]) goto fail;
        dkImageInitialize(&r->swap_imgs[i], &layout, r->swap_mem[i], 0);
        r->swap_ptrs[i] = &r->swap_imgs[i];
    }

    DkSwapchainMaker sm;
    dkSwapchainMakerDefaults(&sm, r->device, win, r->swap_ptrs, NVS_SWAPCHAIN_IMAGES);
    r->swapchain = dkSwapchainCreate(&sm);
    if (!r->swapchain) goto fail;
    dkSwapchainSetSwapInterval(r->swapchain, r->swap_interval);

    if (!init_render_targets(r, w, h)) goto fail;
    *step_out = 5;

    r->width = w;
    r->height = h;
    *w_out = w;
    *h_out = h;
    return r;

fail:
    nvs_renderer_close(r);
    return NULL;
}
