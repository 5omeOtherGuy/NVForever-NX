#ifndef NVS_DK_RENDER_H
#define NVS_DK_RENDER_H

#include <deko3d.h>
#include <switch.h>
#include <stdbool.h>
#include <stdint.h>
#include <stddef.h>

enum {
    NVS_FRAMES_IN_FLIGHT  = 2,
    NVS_SWAPCHAIN_IMAGES  = 2,
    NVS_MAX_IMAGES        = 4096,
    NVS_MAX_SAMPLERS      = 16,
    NVS_MAX_MESHES        = 8192,
    NVS_MAX_RTTS          = 8,
    NVS_MAX_BUF_SLABS     = 32,   /* 32 x 16 MiB = 512 MiB max geometry pool */
    NVS_MAX_IMG_SLABS     = 32,   /* 32 x 32 MiB = 1024 MiB max texture pool */
    NVS_BUF_SLAB_BYTES    = 16 * 1024 * 1024,
    NVS_IMG_SLAB_BYTES    = 32 * 1024 * 1024,
    NVS_CMD_MEM_BYTES     = 4 * 1024 * 1024,
    NVS_UPLOAD_RING_BYTES = 24 * 1024 * 1024,
    NVS_FRAME_RING_BYTES  = 16 * 1024 * 1024,
    NVS_SHADOW_SIZE       = 1024,
    NVS_TS_SLOTS          = 16,

    /* Reserved image descriptor slots */
    NVS_TEX_WHITE         = 0,
    NVS_TEX_FLAT_NORMAL   = 1,
    NVS_TEX_BLACK         = 2,
    NVS_TEX_HDR_COLOR     = 3,
    NVS_TEX_SCENE_DEPTH   = 4,
    NVS_TEX_SHADOW0       = 5,
    NVS_TEX_SHADOW1       = 6,
    NVS_TEX_RTT_BASE      = 7,    /* 7..14 */
    NVS_TEX_USER_BASE     = 16,

    /* Static sampler IDs */
    NVS_SAMP_WORLD_REPEAT = 0,    /* Repeat, Linear, MipLinear, Aniso 8 */
    NVS_SAMP_WORLD_CLAMP  = 1,    /* Clamp,  Linear, MipLinear, Aniso 4 */
    NVS_SAMP_UI_LINEAR    = 2,    /* Clamp,  Linear, MipNone,   Aniso 1 */
    NVS_SAMP_UI_NEAREST   = 3,    /* Clamp,  Nearest, MipNone,  Aniso 1 */
    NVS_SAMP_REPEAT_NOMIP = 4,    /* Repeat, Linear, MipNone,   Aniso 1 */
    NVS_SAMP_SHADOW_PCF   = 5,    /* ClampBorder(1), Linear, Compare<=  */
};

/* Shader indices matching build.rs embedded DKSH order. */
typedef enum {
    NVS_SH_WORLD_VERT = 0,
    NVS_SH_SKINNED_VERT,
    NVS_SH_FOLIAGE_VERT,
    NVS_SH_TERRAIN_VERT,
    NVS_SH_SKY_VERT,
    NVS_SH_WATER_VERT,
    NVS_SH_SHADOW_VERT,
    NVS_SH_SHADOW_SKINNED_VERT,
    NVS_SH_POST_VERT,
    NVS_SH_UI_VERT,
    NVS_SH_WORLD_OPAQUE_FRAG,
    NVS_SH_WORLD_CUTOUT_FRAG,
    NVS_SH_WORLD_BLEND_FRAG,
    NVS_SH_TERRAIN_FRAG,
    NVS_SH_SKY_FRAG,
    NVS_SH_WATER_FRAG,
    NVS_SH_SHADOW_CUTOUT_FRAG,
    NVS_SH_POST_FRAG,
    NVS_SH_UI_FRAG,
    NVS_SH_COUNT
} NvsShaderId;

typedef enum {
    NVS_FMT_RGBA8_UNORM = 0,
    NVS_FMT_RGBA8_SRGB  = 1,
    NVS_FMT_BGRA8_SRGB  = 2,
    NVS_FMT_R8_UNORM    = 3,
    NVS_FMT_RG8_UNORM   = 4,
    NVS_FMT_RGBA16F     = 5,
    NVS_FMT_R32F        = 6,
    NVS_FMT_BC1_UNORM   = 7,
    NVS_FMT_BC1_SRGB    = 8,
    NVS_FMT_BC2_UNORM   = 9,
    NVS_FMT_BC2_SRGB    = 10,
    NVS_FMT_BC3_UNORM   = 11,
    NVS_FMT_BC3_SRGB    = 12,
    NVS_FMT_BC4_UNORM   = 13,
    NVS_FMT_BC5_UNORM   = 14,
    NVS_FMT_BC7_UNORM   = 15,
    NVS_FMT_BC7_SRGB    = 16,
} NvsTexFormat;

typedef enum {
    NVS_VTX_WORLD   = 0,  /* 40 B */
    NVS_VTX_SKINNED = 1,  /* 48 B */
    NVS_VTX_FOLIAGE = 2,  /* 48 B */
    NVS_VTX_TERRAIN = 3,  /* 72 B */
} NvsVertexKind;

typedef enum {
    NVS_PASS_OPAQUE         = 0,
    NVS_PASS_TERRAIN        = 1,
    NVS_PASS_SKINNED_OPAQUE = 2,
    NVS_PASS_SKY            = 3,
    NVS_PASS_CUTOUT         = 4,
    NVS_PASS_SKINNED_CUTOUT = 5,
    NVS_PASS_FOLIAGE        = 6,
    NVS_PASS_WATER          = 7,
    NVS_PASS_BLEND          = 8,
    NVS_PASS_SKINNED_BLEND  = 9,
    NVS_PASS_ADDITIVE       = 10,
} NvsPassKind;

/* Must match Rust #[repr(C)] types in src/types.rs byte-for-byte. */
typedef struct {
    const uint8_t *data;
    uint32_t       size;
} NvsShaderBlob;

typedef struct {
    float    view_proj[16];
    float    inv_view_proj[16];
    float    shadow_vp[2][16];
    float    cam_pos[4];
    float    cam_right[4];
    float    cam_up[4];
    float    sun_dir[4];
    float    sun_color[4];
    float    ambient_color[4];
    float    fog_color[4];
    float    fog_params[4];
    float    shadow_splits[4];
    float    viewport[4];
    uint32_t counts[4];
} NvsFrameUniforms;

typedef struct {
    float    model[16];
    float    base_color[4];
    float    emissive_color[4];
    float    params0[4];
    uint32_t params1[4];
} NvsDrawGpu;

typedef struct {
    float r0[4];
    float r1[4];
    float r2[4];
} NvsBoneMat;

typedef struct {
    float pos_range[4];
    float color_int[4];
    float dir_cone[4];
} NvsLightGpu;

typedef struct {
    float bcs[4];
    float tint[4];
    float fade[4];
    float cinematic[4];
    float blur[4];
} NvsPostGrade;

typedef struct {
    float   pos[2];
    float   uv[2];
    uint8_t col[4];
    float   extra[4];
} NvsUiVertex;

typedef struct {
    uint32_t mesh_id;
    uint32_t vertex_kind;
    uint32_t vertex_bytes;
    uint32_t index_bytes;
    uint32_t index_count;
    uint32_t index_is_u16;
    const uint8_t *vertices;
    const uint8_t *indices;
} NvsMeshUpload;

typedef struct {
    uint32_t tex_id;       /* NVS_TEX_USER_BASE .. NVS_MAX_IMAGES-1 */
    uint32_t width;
    uint32_t height;
    uint32_t mip_levels;
    uint32_t format;       /* NvsTexFormat */
    uint32_t data_bytes;
    const uint8_t *data;
} NvsTexUpload;

typedef struct {
    uint32_t mesh_id;
    uint32_t draw_idx;
    uint32_t pass_kind;    /* NvsPassKind */
    uint32_t cull_mode;    /* 0=none, 1=front, 2=back */
    uint32_t sampler_id;   /* NVS_SAMP_* */
    uint32_t tex_count;
    uint32_t tex_ids[14];  /* albedo/normal/emissive or terrain base+6x(diff,norm) */
    uint32_t first_index;
    uint32_t index_count;
    int32_t  vertex_offset;
    uint32_t instance_count;
    uint32_t cast_shadow;
    uint32_t depth_write;
} NvsDrawCmd;

typedef struct {
    uint32_t tex_id;
    uint32_t sampler_id;
    uint32_t first_vertex;
    uint32_t vertex_count;
    int32_t  scissor_x;
    int32_t  scissor_y;
    uint32_t scissor_w;
    uint32_t scissor_h;
} NvsUiBatch;

typedef struct {
    uint32_t rtt_slot;     /* 0 .. NVS_MAX_RTTS-1 (tex_id = NVS_TEX_RTT_BASE + rtt_slot) */
    uint32_t width;
    uint32_t height;
    float    clear_color[4];
    const NvsUiVertex *vertices;
    uint32_t           vertex_count;
    const NvsUiBatch  *batches;
    uint32_t           batch_count;
} NvsRttPass;

typedef struct {
    uint32_t draw_3d;
    uint32_t draw_shadows;
    float    clear_color[4];
    NvsFrameUniforms uniforms;
    NvsPostGrade     post_grade;

    const uint32_t      *free_meshes;
    uint32_t             free_mesh_count;
    const uint32_t      *free_textures;
    uint32_t             free_texture_count;

    const NvsMeshUpload *mesh_uploads;
    uint32_t             mesh_upload_count;
    const NvsTexUpload  *tex_uploads;
    uint32_t             tex_upload_count;

    const NvsDrawGpu    *draws_gpu;
    uint32_t             draws_gpu_count;
    const NvsBoneMat    *bones;
    uint32_t             bone_count;
    const NvsLightGpu   *lights;
    uint32_t             light_count;

    const NvsDrawCmd    *cmds;
    uint32_t             cmd_count;

    const NvsRttPass    *rtt_passes;
    uint32_t             rtt_pass_count;

    const NvsUiVertex   *ui_vertices;
    uint32_t             ui_vertex_count;
    const NvsUiBatch    *ui_batches;
    uint32_t             ui_batch_count;
} NvsFrameDesc;

typedef struct {
    float    gpu_total_ms;
    float    gpu_upload_ms;
    float    gpu_shadow_ms;
    float    gpu_opaque_ms;
    float    gpu_terrain_ms;
    float    gpu_actors_ms;
    float    gpu_sky_water_ms;
    float    gpu_blend_ms;
    float    gpu_post_ms;
    float    gpu_ui_ms;
    uint64_t buf_pool_used_bytes;
    uint64_t buf_pool_cap_bytes;
    uint64_t img_pool_used_bytes;
    uint64_t img_pool_cap_bytes;
    uint32_t live_meshes;
    uint32_t live_textures;
    uint32_t draw_calls;
    uint32_t swap_width;
    uint32_t swap_height;
} NvsGpuStats;

/* Internal slab / GPU resource structures */
typedef struct NvsFreeSpan {
    uint32_t offset;
    uint32_t size;
    struct NvsFreeSpan *next;
} NvsFreeSpan;

typedef struct {
    DkMemBlock   mem;
    DkGpuAddr    gpu_base;
    uint32_t     capacity;
    uint32_t     used;
    NvsFreeSpan *free_list;
} NvsSlab;

typedef struct {
    uint32_t slab_idx;
    uint32_t offset;
    uint32_t size;
    DkGpuAddr gpu_addr;
} NvsGpuAlloc;

typedef struct {
    bool        live;
    uint32_t    vertex_kind;
    uint32_t    index_count;
    bool        index_is_u16;
    NvsGpuAlloc vtx;
    NvsGpuAlloc idx;
} NvsMeshEntry;

typedef struct {
    bool        live;
    uint32_t    width;
    uint32_t    height;
    uint32_t    mip_levels;
    DkImageFormat format;
    DkImage     image;
    NvsGpuAlloc alloc;
} NvsTexEntry;

typedef struct {
    bool        live;
    uint32_t    width;
    uint32_t    height;
    DkMemBlock  mem;
    DkImage     image;
    DkImageView view;
} NvsRttTarget;

typedef struct NvsDeferredFree {
    bool        is_img;
    NvsGpuAlloc alloc;
} NvsDeferredFree;

typedef struct {
    DkMemBlock mem;
    uint8_t   *cpu;
    DkGpuAddr  gpu;
    uint32_t   cap;
    uint32_t   head;
} NvsLinearRing;

typedef struct {
    DkDevice    device;
    DkQueue     queue;
    DkCmdBuf    cmd[NVS_FRAMES_IN_FLIGHT];
    DkMemBlock  cmd_mem[NVS_FRAMES_IN_FLIGHT];
    DkFence     frame_fences[NVS_FRAMES_IN_FLIGHT];
    bool        frame_pending[NVS_FRAMES_IN_FLIGHT];

    NvsLinearRing upload_ring[NVS_FRAMES_IN_FLIGHT];
    NvsLinearRing frame_ring[NVS_FRAMES_IN_FLIGHT];

    /* Hardware timestamp reports: 16 bytes each (value + timestamp) */
    DkMemBlock  ts_mem;
    uint64_t   *ts_cpu;
    DkGpuAddr   ts_gpu;

    /* Swapchain + main offscreen HDR & reverse-Z depth */
    DkMemBlock  swap_mem[NVS_SWAPCHAIN_IMAGES];
    DkImage     swap_imgs[NVS_SWAPCHAIN_IMAGES];
    DkImage const *swap_ptrs[NVS_SWAPCHAIN_IMAGES];
    DkSwapchain swapchain;
    uint32_t    width;
    uint32_t    height;
    uint32_t    swap_interval;

    DkMemBlock  hdr_mem;
    DkImage     hdr_img;
    DkImageView hdr_view;

    DkMemBlock  depth_mem;
    DkImage     depth_img;
    DkImageView depth_view;

    DkMemBlock  shadow_mem[2];
    DkImage     shadow_img[2];
    DkImageView shadow_view[2];

    NvsRttTarget rtts[NVS_MAX_RTTS];

    /* Persistent descriptor sets */
    DkMemBlock         img_desc_mem;
    DkImageDescriptor *img_descs;
    DkGpuAddr          img_desc_gpu;

    DkMemBlock           samp_desc_mem;
    DkSamplerDescriptor *samp_descs;
    DkGpuAddr            samp_desc_gpu;

    /* Fallback 1x1 textures */
    DkMemBlock fallback_mem;
    DkImage    fallback_imgs[3];

    /* Precompiled DKSH shaders */
    DkMemBlock shader_mem;
    DkShader   shaders[NVS_SH_COUNT];

    /* Sub-allocated GPU pools */
    NvsSlab  buf_slabs[NVS_MAX_BUF_SLABS];
    uint32_t buf_slab_count;
    NvsSlab  img_slabs[NVS_MAX_IMG_SLABS];
    uint32_t img_slab_count;

    NvsMeshEntry meshes[NVS_MAX_MESHES];
    NvsTexEntry  textures[NVS_MAX_IMAGES];
    uint32_t     live_meshes;
    uint32_t     live_textures;

    /* Deferred frees per frame slot */
    NvsDeferredFree *defer[NVS_FRAMES_IN_FLIGHT];
    uint32_t         defer_len[NVS_FRAMES_IN_FLIGHT];
    uint32_t         defer_cap[NVS_FRAMES_IN_FLIGHT];

    uint64_t    frame_index;
    NvsGpuStats last_stats;
} NvsRenderer;

/* Exported from bevy_horizon::cached_malloc (weak/extern on Horizon). */
extern bool bh_small_cache_release(void) __attribute__((weak));

/* dk_mem.c */
DkMemBlock nvs_create_memblock(DkDevice device, uint64_t size, uint32_t flags);
bool       nvs_pool_alloc(NvsRenderer *r, bool is_img, uint32_t size, uint32_t align, NvsGpuAlloc *out);
void       nvs_pool_free_now(NvsRenderer *r, bool is_img, NvsGpuAlloc alloc);
void       nvs_defer_free(NvsRenderer *r, uint32_t slot, bool is_img, NvsGpuAlloc alloc);
void       nvs_flush_deferred(NvsRenderer *r, uint32_t slot);
void       nvs_pools_destroy(NvsRenderer *r);
void       nvs_pool_totals(const NvsRenderer *r, uint64_t *buf_used, uint64_t *buf_cap, uint64_t *img_used, uint64_t *img_cap);
bool       nvs_ring_init(DkDevice device, NvsLinearRing *ring, uint32_t cap, uint32_t flags);
void       nvs_ring_destroy(NvsLinearRing *ring);
void       nvs_ring_reset(NvsLinearRing *ring);
bool       nvs_ring_alloc(NvsLinearRing *ring, uint32_t size, uint32_t align, uint8_t **cpu_out, DkGpuAddr *gpu_out);

/* dk_core.c */
void      *nvs_renderer_open(const NvsShaderBlob *blobs, uint32_t blob_count, uint32_t swap_interval, uint32_t *w_out, uint32_t *h_out, int *step_out);
void       nvs_renderer_close(void *ptr);
bool       nvs_renderer_ensure_rtt(NvsRenderer *r, uint32_t rtt_slot, uint32_t w, uint32_t h);
DkImageFormat nvs_map_format(uint32_t fmt, uint32_t *block_w, uint32_t *block_h, uint32_t *block_bytes);

/* dk_draw.c */
int        nvs_renderer_submit(void *ptr, const NvsFrameDesc *desc, NvsGpuStats *stats_out);

#endif /* NVS_DK_RENDER_H */
