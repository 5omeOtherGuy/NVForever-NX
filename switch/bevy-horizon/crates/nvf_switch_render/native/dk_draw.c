#include "dk_render.h"
#include <stdio.h>
#include <string.h>

static inline void mark_ts(NvsRenderer *r, DkCmdBuf cmd, uint32_t fslot, uint32_t idx) {
    DkGpuAddr addr = r->ts_gpu + ((uint64_t)(fslot * NVS_TS_SLOTS + idx) * 16ULL);
    dkCmdBufReportCounter(cmd, DkCounter_Timestamp, addr);
}

static inline float ts_diff_ms(const uint64_t *base, uint32_t a, uint32_t b) {
    /* Each report is 2 x uint64_t: [0]=counter, [1]=timestamp */
    uint64_t ta = base[a * 2 + 1];
    uint64_t tb = base[b * 2 + 1];
    if (tb <= ta) return 0.0f;
    return (float)dkTimestampToNs(tb - ta) * 1e-6f;
}

static void bind_vtx_layout(DkCmdBuf cmd, uint32_t vkind) {
    if (vkind == NVS_VTX_WORLD) {
        static const DkVtxAttribState attribs[5] = {
            { .bufferId = 0, .isFixed = 0, .offset =  0, .size = DkVtxAttribSize_3x32, .type = DkVtxAttribType_Float, .isBgra = 0 },
            { .bufferId = 0, .isFixed = 0, .offset = 12, .size = DkVtxAttribSize_4x16, .type = DkVtxAttribType_Snorm, .isBgra = 0 },
            { .bufferId = 0, .isFixed = 0, .offset = 20, .size = DkVtxAttribSize_4x16, .type = DkVtxAttribType_Snorm, .isBgra = 0 },
            { .bufferId = 0, .isFixed = 0, .offset = 28, .size = DkVtxAttribSize_2x32, .type = DkVtxAttribType_Float, .isBgra = 0 },
            { .bufferId = 0, .isFixed = 0, .offset = 36, .size = DkVtxAttribSize_4x8,  .type = DkVtxAttribType_Unorm, .isBgra = 0 },
        };
        static const DkVtxBufferState buf = { 40, 0 };
        dkCmdBufBindVtxAttribState(cmd, attribs, 5);
        dkCmdBufBindVtxBufferState(cmd, &buf, 1);
    } else if (vkind == NVS_VTX_SKINNED) {
        static const DkVtxAttribState attribs[7] = {
            { .bufferId = 0, .isFixed = 0, .offset =  0, .size = DkVtxAttribSize_3x32, .type = DkVtxAttribType_Float, .isBgra = 0 },
            { .bufferId = 0, .isFixed = 0, .offset = 12, .size = DkVtxAttribSize_4x16, .type = DkVtxAttribType_Snorm, .isBgra = 0 },
            { .bufferId = 0, .isFixed = 0, .offset = 20, .size = DkVtxAttribSize_4x16, .type = DkVtxAttribType_Snorm, .isBgra = 0 },
            { .bufferId = 0, .isFixed = 0, .offset = 28, .size = DkVtxAttribSize_2x32, .type = DkVtxAttribType_Float, .isBgra = 0 },
            { .bufferId = 0, .isFixed = 0, .offset = 36, .size = DkVtxAttribSize_4x8,  .type = DkVtxAttribType_Unorm, .isBgra = 0 },
            { .bufferId = 0, .isFixed = 0, .offset = 40, .size = DkVtxAttribSize_4x8,  .type = DkVtxAttribType_Uint,  .isBgra = 0 },
            { .bufferId = 0, .isFixed = 0, .offset = 44, .size = DkVtxAttribSize_4x8,  .type = DkVtxAttribType_Unorm, .isBgra = 0 },
        };
        static const DkVtxBufferState buf = { 48, 0 };
        dkCmdBufBindVtxAttribState(cmd, attribs, 7);
        dkCmdBufBindVtxBufferState(cmd, &buf, 1);
    } else if (vkind == NVS_VTX_FOLIAGE) {
        static const DkVtxAttribState attribs[6] = {
            { .bufferId = 0, .isFixed = 0, .offset =  0, .size = DkVtxAttribSize_3x32, .type = DkVtxAttribType_Float, .isBgra = 0 },
            { .bufferId = 0, .isFixed = 0, .offset = 12, .size = DkVtxAttribSize_4x16, .type = DkVtxAttribType_Snorm, .isBgra = 0 },
            { .bufferId = 0, .isFixed = 0, .offset = 20, .size = DkVtxAttribSize_4x16, .type = DkVtxAttribType_Snorm, .isBgra = 0 },
            { .bufferId = 0, .isFixed = 0, .offset = 28, .size = DkVtxAttribSize_2x32, .type = DkVtxAttribType_Float, .isBgra = 0 },
            { .bufferId = 0, .isFixed = 0, .offset = 36, .size = DkVtxAttribSize_2x32, .type = DkVtxAttribType_Float, .isBgra = 0 },
            { .bufferId = 0, .isFixed = 0, .offset = 44, .size = DkVtxAttribSize_4x8,  .type = DkVtxAttribType_Unorm, .isBgra = 0 },
        };
        static const DkVtxBufferState buf = { 48, 0 };
        dkCmdBufBindVtxAttribState(cmd, attribs, 6);
        dkCmdBufBindVtxBufferState(cmd, &buf, 1);
    } else {
        /* NVS_VTX_TERRAIN: 72 bytes */
        static const DkVtxAttribState attribs[8] = {
            { .bufferId = 0, .isFixed = 0, .offset =  0, .size = DkVtxAttribSize_3x32, .type = DkVtxAttribType_Float, .isBgra = 0 },
            { .bufferId = 0, .isFixed = 0, .offset = 12, .size = DkVtxAttribSize_4x16, .type = DkVtxAttribType_Snorm, .isBgra = 0 },
            { .bufferId = 0, .isFixed = 0, .offset = 20, .size = DkVtxAttribSize_4x16, .type = DkVtxAttribType_Snorm, .isBgra = 0 },
            { .bufferId = 0, .isFixed = 0, .offset = 28, .size = DkVtxAttribSize_2x32, .type = DkVtxAttribType_Float, .isBgra = 0 },
            { .bufferId = 0, .isFixed = 0, .offset = 36, .size = DkVtxAttribSize_2x32, .type = DkVtxAttribType_Float, .isBgra = 0 },
            { .bufferId = 0, .isFixed = 0, .offset = 44, .size = DkVtxAttribSize_4x8,  .type = DkVtxAttribType_Unorm, .isBgra = 0 },
            { .bufferId = 0, .isFixed = 0, .offset = 48, .size = DkVtxAttribSize_4x32, .type = DkVtxAttribType_Float, .isBgra = 0 },
            { .bufferId = 0, .isFixed = 0, .offset = 64, .size = DkVtxAttribSize_2x32, .type = DkVtxAttribType_Float, .isBgra = 0 },
        };
        static const DkVtxBufferState buf = { 72, 0 };
        dkCmdBufBindVtxAttribState(cmd, attribs, 8);
        dkCmdBufBindVtxBufferState(cmd, &buf, 1);
    }
}

static void process_frees_and_uploads(NvsRenderer *r, DkCmdBuf cmd, uint32_t fslot, const NvsFrameDesc *desc, bool *did_upload) {
    /* 1. Defer frees for destroyed meshes & textures */
    for (uint32_t i = 0; i < desc->free_mesh_count; ++i) {
        uint32_t id = desc->free_meshes[i];
        if (id < NVS_MAX_MESHES && r->meshes[id].live) {
            nvs_defer_free(r, fslot, false, r->meshes[id].vtx);
            nvs_defer_free(r, fslot, false, r->meshes[id].idx);
            memset(&r->meshes[id], 0, sizeof(r->meshes[id]));
            if (r->live_meshes) r->live_meshes--;
        }
    }
    for (uint32_t i = 0; i < desc->free_texture_count; ++i) {
        uint32_t id = desc->free_textures[i];
        if (id >= NVS_TEX_USER_BASE && id < NVS_MAX_IMAGES && r->textures[id].live) {
            nvs_defer_free(r, fslot, true, r->textures[id].alloc);
            memset(&r->textures[id], 0, sizeof(r->textures[id]));
            /* Point descriptor back at white fallback so nothing samples invalid memory */
            r->img_descs[id] = r->img_descs[NVS_TEX_WHITE];
            if (r->live_textures) r->live_textures--;
        }
    }

    /* 2. Upload new/modified static meshes via DMA */
    for (uint32_t i = 0; i < desc->mesh_upload_count; ++i) {
        const NvsMeshUpload *u = &desc->mesh_uploads[i];
        if (u->mesh_id >= NVS_MAX_MESHES || !u->vertices || !u->vertex_bytes || !u->indices || !u->index_bytes)
            continue;
        uint8_t *v_cpu = NULL, *i_cpu = NULL;
        DkGpuAddr v_gpu = 0, i_gpu = 0;
        if (!nvs_ring_alloc(&r->upload_ring[fslot], u->vertex_bytes, 64, &v_cpu, &v_gpu)
            || !nvs_ring_alloc(&r->upload_ring[fslot], u->index_bytes, 64, &i_cpu, &i_gpu)) {
            fprintf(stderr, "[nvs] WARN upload ring full for mesh %u (%u+%u B)\n",
                u->mesh_id, u->vertex_bytes, u->index_bytes);
            continue;
        }

        NvsGpuAlloc v_alloc = {0}, i_alloc = {0};
        if (!nvs_pool_alloc(r, false, u->vertex_bytes, 256, &v_alloc)) {
            fprintf(stderr, "[nvs] WARN buf pool full for mesh %u vtx (%u B)\n", u->mesh_id, u->vertex_bytes);
            continue;
        }
        if (!nvs_pool_alloc(r, false, u->index_bytes, 256, &i_alloc)) {
            fprintf(stderr, "[nvs] WARN buf pool full for mesh %u idx (%u B)\n", u->mesh_id, u->index_bytes);
            nvs_pool_free_now(r, false, v_alloc);
            continue;
        }

        if (r->meshes[u->mesh_id].live) {
            nvs_defer_free(r, fslot, false, r->meshes[u->mesh_id].vtx);
            nvs_defer_free(r, fslot, false, r->meshes[u->mesh_id].idx);
        } else {
            r->live_meshes++;
        }

        memcpy(v_cpu, u->vertices, u->vertex_bytes);
        memcpy(i_cpu, u->indices, u->index_bytes);
        dkCmdBufCopyBuffer(cmd, v_gpu, v_alloc.gpu_addr, u->vertex_bytes);
        dkCmdBufCopyBuffer(cmd, i_gpu, i_alloc.gpu_addr, u->index_bytes);

        r->meshes[u->mesh_id].live = true;
        r->meshes[u->mesh_id].vertex_kind = u->vertex_kind;
        r->meshes[u->mesh_id].index_count = u->index_count;
        r->meshes[u->mesh_id].index_is_u16 = u->index_is_u16 != 0;
        r->meshes[u->mesh_id].vtx = v_alloc;
        r->meshes[u->mesh_id].idx = i_alloc;
        *did_upload = true;
    }

    /* 3. Upload new/modified textures via hardware DMA to block-linear images */
    for (uint32_t i = 0; i < desc->tex_upload_count; ++i) {
        const NvsTexUpload *u = &desc->tex_uploads[i];
        if (u->tex_id < NVS_TEX_USER_BASE || u->tex_id >= NVS_MAX_IMAGES || !u->data || !u->width || !u->height)
            continue;
        uint32_t bw = 1, bh = 1, bb = 4;
        DkImageFormat dkfmt = nvs_map_format(u->format, &bw, &bh, &bb);
        uint32_t mips = u->mip_levels ? u->mip_levels : 1;

        DkImageLayoutMaker lm;
        DkImageLayout layout;
        dkImageLayoutMakerDefaults(&lm, r->device);
        lm.type = DkImageType_2D;
        lm.format = dkfmt;
        lm.dimensions[0] = u->width;
        lm.dimensions[1] = u->height;
        lm.dimensions[2] = 1;
        lm.mipLevels = mips;
        dkImageLayoutInitialize(&layout, &lm);

        uint32_t img_sz = (uint32_t)dkImageLayoutGetSize(&layout);
        uint32_t img_align = (uint32_t)dkImageLayoutGetAlignment(&layout);
        if (img_align < 512) img_align = 512;

        uint8_t *stg_cpu = NULL;
        DkGpuAddr stg_gpu = 0;
        if (!nvs_ring_alloc(&r->upload_ring[fslot], u->data_bytes, 256, &stg_cpu, &stg_gpu)) {
            fprintf(stderr, "[nvs] WARN upload ring full for tex %u (%u B)\n", u->tex_id, u->data_bytes);
            continue;
        }

        NvsGpuAlloc img_alloc = {0};
        if (!nvs_pool_alloc(r, true, img_sz, img_align, &img_alloc)) {
            fprintf(stderr, "[nvs] WARN img pool full for tex %u (%u B)\n", u->tex_id, img_sz);
            continue;
        }

        if (r->textures[u->tex_id].live) {
            nvs_defer_free(r, fslot, true, r->textures[u->tex_id].alloc);
        } else {
            r->live_textures++;
        }

        memcpy(stg_cpu, u->data, u->data_bytes);

        NvsTexEntry *te = &r->textures[u->tex_id];
        te->live = true;
        te->width = u->width;
        te->height = u->height;
        te->mip_levels = mips;
        te->format = dkfmt;
        te->alloc = img_alloc;
        dkImageInitialize(&te->image, &layout, r->img_slabs[img_alloc.slab_idx].mem, img_alloc.offset);

        DkImageView desc_view;
        dkImageViewDefaults(&desc_view, &te->image);
        dkImageDescriptorInitialize(&r->img_descs[u->tex_id], &desc_view, false, false);

        uint32_t src_off = 0;
        for (uint32_t m = 0; m < mips; ++m) {
            uint32_t mw = u->width >> m;  if (!mw) mw = 1;
            uint32_t mh = u->height >> m; if (!mh) mh = 1;
            uint32_t bx = (mw + bw - 1) / bw;
            uint32_t by = (mh + bh - 1) / bh;
            uint32_t row_bytes = bx * bb;
            uint32_t mip_bytes = row_bytes * by;
            if (src_off + mip_bytes > u->data_bytes) break;

            DkImageView mview;
            dkImageViewDefaults(&mview, &te->image);
            mview.mipLevelOffset = (uint8_t)m;
            mview.mipLevelCount = 1;
            DkCopyBuf cb = { stg_gpu + src_off, row_bytes, mip_bytes };
            DkImageRect rect = { 0, 0, 0, mw, mh, 1 };
            dkCmdBufCopyBufferToImage(cmd, &cb, &mview, &rect, 0);
            src_off += mip_bytes;
        }
        *did_upload = true;
    }
}

static void record_ui_batches(NvsRenderer *r, DkCmdBuf cmd, uint32_t fslot,
                              uint32_t target_w, uint32_t target_h,
                              const NvsUiVertex *verts, uint32_t vert_count,
                              const NvsUiBatch *batches, uint32_t batch_count,
                              uint32_t *draw_calls) {
    if (!vert_count || !batch_count) return;

    uint32_t vbytes = vert_count * sizeof(NvsUiVertex);
    uint8_t *vcpu = NULL; DkGpuAddr vgpu = 0;
    if (!nvs_ring_alloc(&r->frame_ring[fslot], vbytes, 64, &vcpu, &vgpu)) return;
    memcpy(vcpu, verts, vbytes);

    uint8_t *ucpu = NULL; DkGpuAddr ugpu = 0;
    if (!nvs_ring_alloc(&r->frame_ring[fslot], 256, 256, &ucpu, &ugpu)) return;
    float screen_ubo[4] = { (float)target_w, (float)target_h, 2.0f / (float)target_w, 2.0f / (float)target_h };
    memcpy(ucpu, screen_ubo, sizeof(screen_ubo));

    const DkShader *sh[2] = { &r->shaders[NVS_SH_UI_VERT], &r->shaders[NVS_SH_UI_FRAG] };
    dkCmdBufBindShaders(cmd, DkStageFlag_GraphicsMask, sh, 2);

    DkRasterizerState rast;
    dkRasterizerStateDefaults(&rast);
    rast.cullMode = DkFace_None;
    dkCmdBufBindRasterizerState(cmd, &rast);

    DkDepthStencilState ds;
    dkDepthStencilStateDefaults(&ds);
    ds.depthTestEnable = false;
    ds.depthWriteEnable = false;
    dkCmdBufBindDepthStencilState(cmd, &ds);

    DkColorState cs;
    dkColorStateDefaults(&cs);
    dkColorStateSetBlendEnable(&cs, 0, true);
    dkCmdBufBindColorState(cmd, &cs);

    DkColorWriteState cws;
    dkColorWriteStateDefaults(&cws);
    dkCmdBufBindColorWriteState(cmd, &cws);

    DkBlendState bs;
    dkBlendStateDefaults(&bs);
    dkBlendStateSetFactors(&bs, DkBlendFactor_SrcAlpha, DkBlendFactor_InvSrcAlpha,
                           DkBlendFactor_One, DkBlendFactor_InvSrcAlpha);
    dkCmdBufBindBlendStates(cmd, 0, &bs, 1);

    static const DkVtxAttribState ui_attribs[4] = {
        { .bufferId = 0, .isFixed = 0, .offset =  0, .size = DkVtxAttribSize_2x32, .type = DkVtxAttribType_Float, .isBgra = 0 },
        { .bufferId = 0, .isFixed = 0, .offset =  8, .size = DkVtxAttribSize_2x32, .type = DkVtxAttribType_Float, .isBgra = 0 },
        { .bufferId = 0, .isFixed = 0, .offset = 16, .size = DkVtxAttribSize_4x8,  .type = DkVtxAttribType_Unorm, .isBgra = 0 },
        { .bufferId = 0, .isFixed = 0, .offset = 20, .size = DkVtxAttribSize_4x32, .type = DkVtxAttribType_Float, .isBgra = 0 },
    };
    static const DkVtxBufferState ui_vbuf = { sizeof(NvsUiVertex), 0 };
    dkCmdBufBindVtxAttribState(cmd, ui_attribs, 4);
    dkCmdBufBindVtxBufferState(cmd, &ui_vbuf, 1);

    DkBufExtents vext = { vgpu, vbytes };
    dkCmdBufBindVtxBuffers(cmd, 0, &vext, 1);
    dkCmdBufBindUniformBuffer(cmd, DkStage_Vertex, 0, ugpu, 256);

    uint32_t last_tex = UINT32_MAX;
    uint32_t last_samp = UINT32_MAX;
    for (uint32_t i = 0; i < batch_count; ++i) {
        const NvsUiBatch *b = &batches[i];
        if (!b->vertex_count) continue;
        int32_t sx = b->scissor_x < 0 ? 0 : b->scissor_x;
        int32_t sy = b->scissor_y < 0 ? 0 : b->scissor_y;
        uint32_t sw = b->scissor_w;
        uint32_t sh_h = b->scissor_h;
        if ((uint32_t)sx >= target_w || (uint32_t)sy >= target_h || !sw || !sh_h) continue;
        if ((uint32_t)sx + sw > target_w) sw = target_w - (uint32_t)sx;
        if ((uint32_t)sy + sh_h > target_h) sh_h = target_h - (uint32_t)sy;
        DkScissor sc = { (uint32_t)sx, (uint32_t)sy, sw, sh_h };
        dkCmdBufSetScissors(cmd, 0, &sc, 1);

        uint32_t tid = (b->tex_id < NVS_MAX_IMAGES) ? b->tex_id : NVS_TEX_WHITE;
        uint32_t sid = (b->sampler_id < NVS_MAX_SAMPLERS) ? b->sampler_id : NVS_SAMP_UI_LINEAR;
        if (tid != last_tex || sid != last_samp) {
            DkResHandle h = dkMakeTextureHandle(tid, sid);
            dkCmdBufBindTextures(cmd, DkStage_Fragment, 0, &h, 1);
            last_tex = tid;
            last_samp = sid;
        }
        dkCmdBufDraw(cmd, DkPrimitive_Triangles, b->vertex_count, 1, b->first_vertex, 0);
        (*draw_calls)++;
    }
}

int nvs_renderer_submit(void *ptr, const NvsFrameDesc *desc, NvsGpuStats *stats_out) {
    NvsRenderer *r = (NvsRenderer *)ptr;
    if (!r || !r->swapchain || !desc) return -1;

    uint32_t fslot = (uint32_t)(r->frame_index % NVS_FRAMES_IN_FLIGHT);
    if (r->frame_pending[fslot]) {
        dkFenceWait(&r->frame_fences[fslot], -1);
        r->frame_pending[fslot] = false;

        /* Read back completed GPU pass timestamps from this frame slot */
        const uint64_t *ts = r->ts_cpu + (fslot * NVS_TS_SLOTS * 2);
        r->last_stats.gpu_upload_ms    = ts_diff_ms(ts, 0, 1);
        r->last_stats.gpu_shadow_ms    = ts_diff_ms(ts, 1, 2);
        r->last_stats.gpu_opaque_ms    = ts_diff_ms(ts, 2, 3);
        r->last_stats.gpu_terrain_ms   = ts_diff_ms(ts, 3, 4);
        r->last_stats.gpu_actors_ms    = ts_diff_ms(ts, 4, 5);
        r->last_stats.gpu_sky_water_ms = ts_diff_ms(ts, 5, 6);
        r->last_stats.gpu_blend_ms     = ts_diff_ms(ts, 6, 7);
        r->last_stats.gpu_post_ms      = ts_diff_ms(ts, 7, 8);
        r->last_stats.gpu_ui_ms        = ts_diff_ms(ts, 8, 9);
        r->last_stats.gpu_total_ms     = ts_diff_ms(ts, 0, 9);
    }

    /* Safe to reclaim GPU allocations freed 2 frames ago */
    nvs_flush_deferred(r, fslot);

    int swap_slot = -1;
    DkFence acquire_fence;
    dkSwapchainAcquireImage(r->swapchain, &swap_slot, &acquire_fence);
    if (swap_slot < 0) return -1;
    dkQueueWaitFence(r->queue, &acquire_fence);

    DkCmdBuf cmd = r->cmd[fslot];
    dkCmdBufClear(cmd);
    nvs_ring_reset(&r->upload_ring[fslot]);
    nvs_ring_reset(&r->frame_ring[fslot]);

    dkCmdBufBindImageDescriptorSet(cmd, r->img_desc_gpu, NVS_MAX_IMAGES);
    dkCmdBufBindSamplerDescriptorSet(cmd, r->samp_desc_gpu, NVS_MAX_SAMPLERS);

    DkMultisampleState ms;
    dkMultisampleStateDefaults(&ms);
    dkCmdBufBindMultisampleState(cmd, &ms);

    /* Ensure requested offscreen UI RTT targets exist before recording */
    for (uint32_t i = 0; i < desc->rtt_pass_count; ++i) {
        nvs_renderer_ensure_rtt(r, desc->rtt_passes[i].rtt_slot,
                                desc->rtt_passes[i].width, desc->rtt_passes[i].height);
    }

    mark_ts(r, cmd, fslot, 0);

    /* 1. GPU uploads */
    bool did_upload = false;
    process_frees_and_uploads(r, cmd, fslot, desc, &did_upload);
    if (did_upload) {
        dkCmdBufBarrier(cmd, DkBarrier_Primitives,
            DkInvalidateFlags_Image | DkInvalidateFlags_Descriptors | DkInvalidateFlags_L2Cache);
    }

    uint32_t draw_calls = 0;

    /* 2. Offscreen UI RTT passes (Pip-Boy, Terminal, Projected UI) */
    for (uint32_t i = 0; i < desc->rtt_pass_count; ++i) {
        const NvsRttPass *rp = &desc->rtt_passes[i];
        if (rp->rtt_slot >= NVS_MAX_RTTS || !r->rtts[rp->rtt_slot].live) continue;
        NvsRttTarget *tgt = &r->rtts[rp->rtt_slot];
        dkCmdBufBindRenderTarget(cmd, &tgt->view, NULL);
        DkViewport vp = { 0.0f, 0.0f, (float)tgt->width, (float)tgt->height, 0.0f, 1.0f };
        DkScissor sc = { 0, 0, tgt->width, tgt->height };
        dkCmdBufSetViewports(cmd, 0, &vp, 1);
        dkCmdBufSetScissors(cmd, 0, &sc, 1);
        dkCmdBufClearColorFloat(cmd, 0, DkColorMask_RGBA,
            rp->clear_color[0], rp->clear_color[1], rp->clear_color[2], rp->clear_color[3]);
        record_ui_batches(r, cmd, fslot, tgt->width, tgt->height,
                          rp->vertices, rp->vertex_count, rp->batches, rp->batch_count, &draw_calls);
    }
    if (desc->rtt_pass_count > 0) {
        dkCmdBufBarrier(cmd, DkBarrier_Fragments, DkInvalidateFlags_Image);
    }

    mark_ts(r, cmd, fslot, 1);

    /* Allocate & upload shared frame UBO + Draw/Bone/Light SSBOs */
    DkGpuAddr frame_ubo_gpu = 0, draw_idx_ubo_gpu = 0;
    DkGpuAddr draws_ssbo_gpu = 0, bones_ssbo_gpu = 0, lights_ssbo_gpu = 0;
    uint32_t draws_ssbo_sz = 0, bones_ssbo_sz = 0, lights_ssbo_sz = 0;

    if (desc->draw_3d) {
        uint8_t *cpu = NULL;
        uint32_t frame_ubo_sz = (sizeof(NvsFrameUniforms) + 255) & ~255U;
        if (nvs_ring_alloc(&r->frame_ring[fslot], frame_ubo_sz, 256, &cpu, &frame_ubo_gpu)) {
            memcpy(cpu, &desc->uniforms, sizeof(NvsFrameUniforms));
        }
        if (nvs_ring_alloc(&r->frame_ring[fslot], 256, 256, &cpu, &draw_idx_ubo_gpu)) {
            memset(cpu, 0, 256);
        }
        draws_ssbo_sz = desc->draws_gpu_count ? desc->draws_gpu_count * sizeof(NvsDrawGpu) : sizeof(NvsDrawGpu);
        if (nvs_ring_alloc(&r->frame_ring[fslot], draws_ssbo_sz, 64, &cpu, &draws_ssbo_gpu)) {
            if (desc->draws_gpu_count && desc->draws_gpu)
                memcpy(cpu, desc->draws_gpu, draws_ssbo_sz);
            else
                memset(cpu, 0, draws_ssbo_sz);
        }
        bones_ssbo_sz = desc->bone_count ? desc->bone_count * sizeof(NvsBoneMat) : sizeof(NvsBoneMat);
        if (nvs_ring_alloc(&r->frame_ring[fslot], bones_ssbo_sz, 64, &cpu, &bones_ssbo_gpu)) {
            if (desc->bone_count && desc->bones)
                memcpy(cpu, desc->bones, bones_ssbo_sz);
            else
                memset(cpu, 0, bones_ssbo_sz);
        }
        lights_ssbo_sz = desc->light_count ? desc->light_count * sizeof(NvsLightGpu) : sizeof(NvsLightGpu);
        if (nvs_ring_alloc(&r->frame_ring[fslot], lights_ssbo_sz, 64, &cpu, &lights_ssbo_gpu)) {
            if (desc->light_count && desc->lights)
                memcpy(cpu, desc->lights, lights_ssbo_sz);
            else
                memset(cpu, 0, lights_ssbo_sz);
        }

        DkBufExtents ssbo_draws  = { draws_ssbo_gpu, draws_ssbo_sz };
        DkBufExtents ssbo_bones  = { bones_ssbo_gpu, bones_ssbo_sz };
        DkBufExtents ssbo_lights = { lights_ssbo_gpu, lights_ssbo_sz };

        /* 3. Shadow Cascades (standard Z 0..1, DkCompareOp_Less, depth-only) */
        if (desc->draw_shadows && desc->cmd_count > 0 && frame_ubo_gpu && draws_ssbo_gpu) {
            DkViewport svp = { 0.0f, 0.0f, (float)NVS_SHADOW_SIZE, (float)NVS_SHADOW_SIZE, 0.0f, 1.0f };
            DkScissor ssc = { 0, 0, NVS_SHADOW_SIZE, NVS_SHADOW_SIZE };
            DkDepthStencilState sds;
            dkDepthStencilStateDefaults(&sds);
            sds.depthTestEnable = true;
            sds.depthWriteEnable = true;
            sds.depthCompareOp = DkCompareOp_Less;
            DkColorWriteState scws;
            scws.masks = 0;
            DkRasterizerState srast;
            dkRasterizerStateDefaults(&srast);
            srast.cullMode = DkFace_None;
            srast.depthBiasEnableMask = 7;

            for (uint32_t c = 0; c < 2; ++c) {
                uint8_t *fcpu = NULL; DkGpuAddr fgpu = 0;
                if (!nvs_ring_alloc(&r->frame_ring[fslot], frame_ubo_sz, 256, &fcpu, &fgpu)) break;
                NvsFrameUniforms su = desc->uniforms;
                su.counts[2] = c;
                memcpy(fcpu, &su, sizeof(su));

                dkCmdBufBindRenderTarget(cmd, NULL, &r->shadow_view[c]);
                dkCmdBufSetViewports(cmd, 0, &svp, 1);
                dkCmdBufSetScissors(cmd, 0, &ssc, 1);
                dkCmdBufClearDepthStencil(cmd, true, 1.0f, 0, 0);
                dkCmdBufBindDepthStencilState(cmd, &sds);
                dkCmdBufBindColorWriteState(cmd, &scws);
                dkCmdBufBindRasterizerState(cmd, &srast);
                dkCmdBufSetDepthBias(cmd, 2.0f, 0.0f, 2.5f);

                dkCmdBufBindUniformBuffer(cmd, DkStage_Vertex, 0, fgpu, frame_ubo_sz);
                dkCmdBufBindUniformBuffer(cmd, DkStage_Vertex, 1, draw_idx_ubo_gpu, 256);
                dkCmdBufBindStorageBuffers(cmd, DkStage_Vertex, 0, &ssbo_draws, 1);
                dkCmdBufBindStorageBuffers(cmd, DkStage_Vertex, 1, &ssbo_bones, 1);

                uint32_t cur_mode = UINT32_MAX;
                for (uint32_t i = 0; i < desc->cmd_count; ++i) {
                    const NvsDrawCmd *dc = &desc->cmds[i];
                    if (!dc->cast_shadow || dc->mesh_id >= NVS_MAX_MESHES || !r->meshes[dc->mesh_id].live) continue;
                    const NvsMeshEntry *me = &r->meshes[dc->mesh_id];
                    bool is_skin = (me->vertex_kind == NVS_VTX_SKINNED);
                    bool is_cut = (dc->pass_kind == NVS_PASS_CUTOUT || dc->pass_kind == NVS_PASS_SKINNED_CUTOUT);
                    uint32_t mode = (is_skin ? 2u : 0u) | (is_cut ? 1u : 0u);
                    if (mode != cur_mode) {
                        if (is_cut) {
                            const DkShader *sh[2] = {
                                &r->shaders[is_skin ? NVS_SH_SHADOW_SKINNED_VERT : NVS_SH_SHADOW_VERT],
                                &r->shaders[NVS_SH_SHADOW_CUTOUT_FRAG]
                            };
                            dkCmdBufBindShaders(cmd, DkStageFlag_GraphicsMask, sh, 2);
                        } else {
                            const DkShader *sh[1] = {
                                &r->shaders[is_skin ? NVS_SH_SHADOW_SKINNED_VERT : NVS_SH_SHADOW_VERT]
                            };
                            dkCmdBufBindShaders(cmd, DkStageFlag_GraphicsMask, sh, 1);
                        }
                        bind_vtx_layout(cmd, is_skin ? NVS_VTX_SKINNED : NVS_VTX_WORLD);
                        cur_mode = mode;
                    }
                    if (is_cut) {
                        uint32_t tid = (dc->tex_count > 0 && dc->tex_ids[0] < NVS_MAX_IMAGES) ? dc->tex_ids[0] : NVS_TEX_WHITE;
                        DkResHandle h = dkMakeTextureHandle(tid, NVS_SAMP_WORLD_REPEAT);
                        dkCmdBufBindTextures(cmd, DkStage_Fragment, 0, &h, 1);
                    }
                    uint32_t push[4] = { dc->draw_idx, c, 0, 0 };
                    dkCmdBufPushConstants(cmd, draw_idx_ubo_gpu, 256, 0, 16, push);
                    DkBufExtents ve = { me->vtx.gpu_addr, me->vtx.size };
                    dkCmdBufBindVtxBuffers(cmd, 0, &ve, 1);
                    dkCmdBufBindIdxBuffer(cmd, me->index_is_u16 ? DkIdxFormat_Uint16 : DkIdxFormat_Uint32, me->idx.gpu_addr);
                    uint32_t ic = dc->index_count ? dc->index_count : me->index_count;
                    uint32_t inst = dc->instance_count ? dc->instance_count : 1;
                    dkCmdBufDrawIndexed(cmd, DkPrimitive_Triangles, ic, inst, dc->first_index, dc->vertex_offset, 0);
                    draw_calls++;
                }
            }
            dkCmdBufBarrier(cmd, DkBarrier_Fragments, DkInvalidateFlags_Image | DkInvalidateFlags_Zcull);
        }

        mark_ts(r, cmd, fslot, 2);

        /* 4. Main 3D HDR + Reverse-Z Pass */
        dkCmdBufBindRenderTarget(cmd, &r->hdr_view, &r->depth_view);
        DkViewport vp = { 0.0f, 0.0f, (float)r->width, (float)r->height, 0.0f, 1.0f };
        DkScissor sc = { 0, 0, r->width, r->height };
        dkCmdBufSetViewports(cmd, 0, &vp, 1);
        dkCmdBufSetScissors(cmd, 0, &sc, 1);
        dkCmdBufClearColorFloat(cmd, 0, DkColorMask_RGBA,
            desc->clear_color[0], desc->clear_color[1], desc->clear_color[2], 1.0f);
        /* Reverse-Z: far = 0.0, near = 1.0 */
        dkCmdBufClearDepthStencil(cmd, true, 0.0f, 0, 0);

        DkColorWriteState cws;
        dkColorWriteStateDefaults(&cws);
        dkCmdBufBindColorWriteState(cmd, &cws);

        dkCmdBufBindUniformBuffer(cmd, DkStage_Vertex,   0, frame_ubo_gpu, frame_ubo_sz);
        dkCmdBufBindUniformBuffer(cmd, DkStage_Fragment, 0, frame_ubo_gpu, frame_ubo_sz);
        dkCmdBufBindUniformBuffer(cmd, DkStage_Vertex,   1, draw_idx_ubo_gpu, 256);
        dkCmdBufBindStorageBuffers(cmd, DkStage_Vertex,   0, &ssbo_draws, 1);
        dkCmdBufBindStorageBuffers(cmd, DkStage_Vertex,   1, &ssbo_bones, 1);
        dkCmdBufBindStorageBuffers(cmd, DkStage_Fragment, 0, &ssbo_draws, 1);
        dkCmdBufBindStorageBuffers(cmd, DkStage_Fragment, 2, &ssbo_lights, 1);

        DkResHandle sh0_h = dkMakeTextureHandle(NVS_TEX_SHADOW0, NVS_SAMP_SHADOW_PCF);
        DkResHandle sh1_h = dkMakeTextureHandle(NVS_TEX_SHADOW1, NVS_SAMP_SHADOW_PCF);

        uint32_t cur_pass = UINT32_MAX;
        uint32_t cur_cull = UINT32_MAX;
        uint32_t cur_dw   = UINT32_MAX;
        bool ts_marked[8] = { false };

        for (uint32_t i = 0; i < desc->cmd_count; ++i) {
            const NvsDrawCmd *dc = &desc->cmds[i];
            /* cast_shadow == 2 marks off-camera shadow-only casters (already drawn in shadow pass). */
            if (dc->cast_shadow == 2 || dc->mesh_id >= NVS_MAX_MESHES || !r->meshes[dc->mesh_id].live) continue;
            const NvsMeshEntry *me = &r->meshes[dc->mesh_id];

            if (dc->pass_kind != cur_pass) {
                /* Timestamp transitions between major pass groups */
                if (!ts_marked[3] && dc->pass_kind >= NVS_PASS_TERRAIN)        { mark_ts(r, cmd, fslot, 3); ts_marked[3] = true; }
                if (!ts_marked[4] && dc->pass_kind >= NVS_PASS_SKINNED_OPAQUE) { mark_ts(r, cmd, fslot, 4); ts_marked[4] = true; }
                if (!ts_marked[5] && dc->pass_kind >= NVS_PASS_SKY)            { mark_ts(r, cmd, fslot, 5); ts_marked[5] = true; }
                if (!ts_marked[6] && dc->pass_kind >= NVS_PASS_BLEND)          { mark_ts(r, cmd, fslot, 6); ts_marked[6] = true; }

                /* Water reads scene depth -> barrier before water pass */
                if (dc->pass_kind == NVS_PASS_WATER) {
                    dkCmdBufBarrier(cmd, DkBarrier_Fragments, DkInvalidateFlags_Image | DkInvalidateFlags_Zcull);
                }

                NvsShaderId vs = NVS_SH_WORLD_VERT;
                NvsShaderId fs = NVS_SH_WORLD_OPAQUE_FRAG;
                uint32_t vkind = NVS_VTX_WORLD;
                DkDepthStencilState ds;
                dkDepthStencilStateDefaults(&ds);
                ds.depthTestEnable = true;
                ds.depthWriteEnable = true;
                ds.depthCompareOp = DkCompareOp_Gequal;

                DkColorState cs;
                dkColorStateDefaults(&cs);
                DkBlendState bs;
                dkBlendStateDefaults(&bs);

                switch (dc->pass_kind) {
                    case NVS_PASS_OPAQUE:
                        vs = NVS_SH_WORLD_VERT; fs = NVS_SH_WORLD_OPAQUE_FRAG; vkind = NVS_VTX_WORLD;
                        break;
                    case NVS_PASS_TERRAIN:
                        vs = NVS_SH_TERRAIN_VERT; fs = NVS_SH_TERRAIN_FRAG; vkind = NVS_VTX_TERRAIN;
                        break;
                    case NVS_PASS_SKINNED_OPAQUE:
                        vs = NVS_SH_SKINNED_VERT; fs = NVS_SH_WORLD_OPAQUE_FRAG; vkind = NVS_VTX_SKINNED;
                        break;
                    case NVS_PASS_SKY:
                        vs = NVS_SH_SKY_VERT; fs = NVS_SH_SKY_FRAG; vkind = NVS_VTX_WORLD;
                        ds.depthWriteEnable = false;
                        ds.depthCompareOp = DkCompareOp_Gequal;
                        dkColorStateSetBlendEnable(&cs, 0, true);
                        dkBlendStateSetFactors(&bs, DkBlendFactor_SrcAlpha, DkBlendFactor_InvSrcAlpha,
                                               DkBlendFactor_One, DkBlendFactor_InvSrcAlpha);
                        break;
                    case NVS_PASS_CUTOUT:
                        vs = NVS_SH_WORLD_VERT; fs = NVS_SH_WORLD_CUTOUT_FRAG; vkind = NVS_VTX_WORLD;
                        break;
                    case NVS_PASS_SKINNED_CUTOUT:
                        vs = NVS_SH_SKINNED_VERT; fs = NVS_SH_WORLD_CUTOUT_FRAG; vkind = NVS_VTX_SKINNED;
                        break;
                    case NVS_PASS_FOLIAGE:
                        vs = NVS_SH_FOLIAGE_VERT; fs = NVS_SH_WORLD_CUTOUT_FRAG; vkind = NVS_VTX_FOLIAGE;
                        break;
                    case NVS_PASS_WATER:
                        vs = NVS_SH_WATER_VERT; fs = NVS_SH_WATER_FRAG; vkind = NVS_VTX_WORLD;
                        ds.depthWriteEnable = false;
                        dkColorStateSetBlendEnable(&cs, 0, true);
                        dkBlendStateSetFactors(&bs, DkBlendFactor_SrcAlpha, DkBlendFactor_InvSrcAlpha,
                                               DkBlendFactor_One, DkBlendFactor_InvSrcAlpha);
                        break;
                    case NVS_PASS_BLEND:
                        vs = NVS_SH_WORLD_VERT; fs = NVS_SH_WORLD_BLEND_FRAG; vkind = NVS_VTX_WORLD;
                        ds.depthWriteEnable = false;
                        dkColorStateSetBlendEnable(&cs, 0, true);
                        dkBlendStateSetFactors(&bs, DkBlendFactor_SrcAlpha, DkBlendFactor_InvSrcAlpha,
                                               DkBlendFactor_One, DkBlendFactor_InvSrcAlpha);
                        break;
                    case NVS_PASS_SKINNED_BLEND:
                        vs = NVS_SH_SKINNED_VERT; fs = NVS_SH_WORLD_BLEND_FRAG; vkind = NVS_VTX_SKINNED;
                        ds.depthWriteEnable = false;
                        dkColorStateSetBlendEnable(&cs, 0, true);
                        dkBlendStateSetFactors(&bs, DkBlendFactor_SrcAlpha, DkBlendFactor_InvSrcAlpha,
                                               DkBlendFactor_One, DkBlendFactor_InvSrcAlpha);
                        break;
                    case NVS_PASS_ADDITIVE:
                        vs = NVS_SH_WORLD_VERT; fs = NVS_SH_WORLD_BLEND_FRAG; vkind = NVS_VTX_WORLD;
                        ds.depthWriteEnable = false;
                        dkColorStateSetBlendEnable(&cs, 0, true);
                        dkBlendStateSetFactors(&bs, DkBlendFactor_SrcAlpha, DkBlendFactor_One,
                                               DkBlendFactor_One, DkBlendFactor_One);
                        break;
                    default:
                        break;
                }

                const DkShader *sh[2] = { &r->shaders[vs], &r->shaders[fs] };
                dkCmdBufBindShaders(cmd, DkStageFlag_GraphicsMask, sh, 2);
                bind_vtx_layout(cmd, vkind);
                dkCmdBufBindDepthStencilState(cmd, &ds);
                dkCmdBufBindColorState(cmd, &cs);
                dkCmdBufBindBlendStates(cmd, 0, &bs, 1);

                cur_pass = dc->pass_kind;
                cur_dw = ds.depthWriteEnable ? 1u : 0u;
                cur_cull = UINT32_MAX;
            }

            if (dc->cull_mode != cur_cull) {
                DkRasterizerState rast;
                dkRasterizerStateDefaults(&rast);
                rast.frontFace = DkFrontFace_CCW;
                rast.cullMode = (dc->cull_mode == 1) ? DkFace_Front : (dc->cull_mode == 2 ? DkFace_Back : DkFace_None);
                dkCmdBufBindRasterizerState(cmd, &rast);
                cur_cull = dc->cull_mode;
            }
            if (dc->depth_write != cur_dw && dc->pass_kind >= NVS_PASS_BLEND) {
                DkDepthStencilState ds;
                dkDepthStencilStateDefaults(&ds);
                ds.depthTestEnable = true;
                ds.depthWriteEnable = dc->depth_write != 0;
                ds.depthCompareOp = DkCompareOp_Gequal;
                dkCmdBufBindDepthStencilState(cmd, &ds);
                cur_dw = dc->depth_write;
            }

            uint32_t sid = (dc->sampler_id < NVS_MAX_SAMPLERS) ? dc->sampler_id : NVS_SAMP_WORLD_REPEAT;
            if (dc->pass_kind == NVS_PASS_TERRAIN) {
                DkResHandle th[16];
                for (uint32_t t = 0; t < 14; ++t) {
                    uint32_t def = (t == 1 || t >= 8) ? NVS_TEX_FLAT_NORMAL : NVS_TEX_WHITE;
                    uint32_t tid = (t < dc->tex_count && dc->tex_ids[t] < NVS_MAX_IMAGES) ? dc->tex_ids[t] : def;
                    th[t] = dkMakeTextureHandle(tid, sid);
                }
                th[14] = sh0_h;
                th[15] = sh1_h;
                dkCmdBufBindTextures(cmd, DkStage_Fragment, 0, th, 16);
            } else if (dc->pass_kind == NVS_PASS_WATER) {
                uint32_t n_tid = (dc->tex_count > 0 && dc->tex_ids[0] < NVS_MAX_IMAGES) ? dc->tex_ids[0] : NVS_TEX_FLAT_NORMAL;
                DkResHandle wh[2] = {
                    dkMakeTextureHandle(n_tid, NVS_SAMP_REPEAT_NOMIP),
                    dkMakeTextureHandle(NVS_TEX_SCENE_DEPTH, NVS_SAMP_UI_NEAREST),
                };
                dkCmdBufBindTextures(cmd, DkStage_Fragment, 0, wh, 2);
            } else if (dc->pass_kind == NVS_PASS_SKY) {
                uint32_t tid = (dc->tex_count > 0 && dc->tex_ids[0] < NVS_MAX_IMAGES) ? dc->tex_ids[0] : NVS_TEX_WHITE;
                DkResHandle h = dkMakeTextureHandle(tid, NVS_SAMP_WORLD_CLAMP);
                dkCmdBufBindTextures(cmd, DkStage_Fragment, 0, &h, 1);
            } else {
                uint32_t t0 = (dc->tex_count > 0 && dc->tex_ids[0] < NVS_MAX_IMAGES) ? dc->tex_ids[0] : NVS_TEX_WHITE;
                uint32_t t1 = (dc->tex_count > 1 && dc->tex_ids[1] < NVS_MAX_IMAGES) ? dc->tex_ids[1] : NVS_TEX_FLAT_NORMAL;
                uint32_t t2 = (dc->tex_count > 2 && dc->tex_ids[2] < NVS_MAX_IMAGES) ? dc->tex_ids[2] : NVS_TEX_BLACK;
                DkResHandle wh[5] = {
                    dkMakeTextureHandle(t0, sid),
                    dkMakeTextureHandle(t1, sid),
                    dkMakeTextureHandle(t2, sid),
                    sh0_h,
                    sh1_h,
                };
                dkCmdBufBindTextures(cmd, DkStage_Fragment, 0, wh, (dc->pass_kind >= NVS_PASS_BLEND) ? 3 : 5);
            }

            uint32_t push[4] = { dc->draw_idx, dc->pass_kind, 0, 0 };
            dkCmdBufPushConstants(cmd, draw_idx_ubo_gpu, 256, 0, 16, push);

            DkBufExtents ve = { me->vtx.gpu_addr, me->vtx.size };
            dkCmdBufBindVtxBuffers(cmd, 0, &ve, 1);
            dkCmdBufBindIdxBuffer(cmd, me->index_is_u16 ? DkIdxFormat_Uint16 : DkIdxFormat_Uint32, me->idx.gpu_addr);
            uint32_t ic = dc->index_count ? dc->index_count : me->index_count;
            uint32_t inst = dc->instance_count ? dc->instance_count : 1;
            dkCmdBufDrawIndexed(cmd, DkPrimitive_Triangles, ic, inst, dc->first_index, dc->vertex_offset, 0);
            draw_calls++;
        }

        if (!ts_marked[3]) mark_ts(r, cmd, fslot, 3);
        if (!ts_marked[4]) mark_ts(r, cmd, fslot, 4);
        if (!ts_marked[5]) mark_ts(r, cmd, fslot, 5);
        if (!ts_marked[6]) mark_ts(r, cmd, fslot, 6);
        mark_ts(r, cmd, fslot, 7);

        /* Barrier before post-process reads HDR color buffer */
        dkCmdBufBarrier(cmd, DkBarrier_Fragments, DkInvalidateFlags_Image);
    } else {
        for (uint32_t t = 2; t <= 7; ++t) mark_ts(r, cmd, fslot, t);
    }

    /* 5. Post-Process (HDR -> Swapchain RGBA8) or Clear Swapchain when Main Menu holds 3D off */
    DkImageView swap_view;
    dkImageViewDefaults(&swap_view, &r->swap_imgs[swap_slot]);
    dkCmdBufBindRenderTarget(cmd, &swap_view, NULL);
    DkViewport vp = { 0.0f, 0.0f, (float)r->width, (float)r->height, 0.0f, 1.0f };
    DkScissor sc = { 0, 0, r->width, r->height };
    dkCmdBufSetViewports(cmd, 0, &vp, 1);
    dkCmdBufSetScissors(cmd, 0, &sc, 1);

    if (desc->draw_3d) {
        uint8_t *pcpu = NULL; DkGpuAddr pgpu = 0;
        if (nvs_ring_alloc(&r->frame_ring[fslot], 256, 256, &pcpu, &pgpu)) {
            memcpy(pcpu, &desc->post_grade, sizeof(NvsPostGrade));
            const DkShader *sh[2] = { &r->shaders[NVS_SH_POST_VERT], &r->shaders[NVS_SH_POST_FRAG] };
            dkCmdBufBindShaders(cmd, DkStageFlag_GraphicsMask, sh, 2);
            dkCmdBufBindVtxAttribState(cmd, NULL, 0);
            dkCmdBufBindVtxBufferState(cmd, NULL, 0);

            DkRasterizerState rast; dkRasterizerStateDefaults(&rast); rast.cullMode = DkFace_None;
            dkCmdBufBindRasterizerState(cmd, &rast);
            DkDepthStencilState ds; dkDepthStencilStateDefaults(&ds);
            ds.depthTestEnable = false; ds.depthWriteEnable = false;
            dkCmdBufBindDepthStencilState(cmd, &ds);
            DkColorState cs; dkColorStateDefaults(&cs);
            dkCmdBufBindColorState(cmd, &cs);
            DkColorWriteState cws; dkColorWriteStateDefaults(&cws);
            dkCmdBufBindColorWriteState(cmd, &cws);

            dkCmdBufBindUniformBuffer(cmd, DkStage_Fragment, 0, pgpu, 256);
            DkResHandle hdr_h = dkMakeTextureHandle(NVS_TEX_HDR_COLOR, NVS_SAMP_UI_LINEAR);
            dkCmdBufBindTextures(cmd, DkStage_Fragment, 0, &hdr_h, 1);
            dkCmdBufDraw(cmd, DkPrimitive_Triangles, 3, 1, 0, 0);
            draw_calls++;
        }
    } else {
        dkCmdBufClearColorFloat(cmd, 0, DkColorMask_RGBA,
            desc->clear_color[0], desc->clear_color[1], desc->clear_color[2], 1.0f);
    }

    mark_ts(r, cmd, fslot, 8);

    /* 6. Primary Window 2D UI Pass directly on Swapchain */
    record_ui_batches(r, cmd, fslot, r->width, r->height,
                      desc->ui_vertices, desc->ui_vertex_count,
                      desc->ui_batches, desc->ui_batch_count, &draw_calls);

    mark_ts(r, cmd, fslot, 9);

    dkQueueSubmitCommands(r->queue, dkCmdBufFinishList(cmd));
    dkQueueSignalFence(r->queue, &r->frame_fences[fslot], false);
    dkQueuePresentImage(r->queue, r->swapchain, swap_slot);

    r->frame_pending[fslot] = true;
    r->frame_index++;

    nvs_pool_totals(r, &r->last_stats.buf_pool_used_bytes, &r->last_stats.buf_pool_cap_bytes,
                    &r->last_stats.img_pool_used_bytes, &r->last_stats.img_pool_cap_bytes);
    r->last_stats.live_meshes = r->live_meshes;
    r->last_stats.live_textures = r->live_textures;
    r->last_stats.draw_calls = draw_calls;
    r->last_stats.swap_width = r->width;
    r->last_stats.swap_height = r->height;
    if (stats_out) *stats_out = r->last_stats;
    return swap_slot;
}
