//! C-ABI types matching `native/dk_render.h` byte-for-byte.

pub const MAX_IMAGES: u32 = 4096;
pub const MAX_MESHES: u32 = 8192;
pub const MAX_RTTS: u32 = 8;

pub const TEX_WHITE: u32 = 0;
pub const TEX_FLAT_NORMAL: u32 = 1;
pub const TEX_BLACK: u32 = 2;
pub const TEX_HDR_COLOR: u32 = 3;
pub const TEX_SCENE_DEPTH: u32 = 4;
pub const TEX_SHADOW0: u32 = 5;
pub const TEX_SHADOW1: u32 = 6;
pub const TEX_RTT_BASE: u32 = 7;
pub const TEX_USER_BASE: u32 = 16;

pub const SAMP_WORLD_REPEAT: u32 = 0;
pub const SAMP_WORLD_CLAMP: u32 = 1;
pub const SAMP_UI_LINEAR: u32 = 2;
pub const SAMP_UI_NEAREST: u32 = 3;
pub const SAMP_REPEAT_NOMIP: u32 = 4;
pub const SAMP_SHADOW_PCF: u32 = 5;

pub const DRAW_FLAG_UNLIT: u32 = 1 << 0;
pub const DRAW_FLAG_FIRST_PERSON: u32 = 1 << 1;
pub const DRAW_FLAG_HAS_NORMAL_MAP: u32 = 1 << 2;
pub const DRAW_FLAG_HAS_EMISSIVE_MAP: u32 = 1 << 3;
pub const DRAW_FLAG_ADDITIVE: u32 = 1 << 4;
pub const DRAW_FLAG_PIPBOY_SCREEN: u32 = 1 << 5;
pub const DRAW_FLAG_FOLIAGE_LEAF: u32 = 1 << 6;
pub const DRAW_FLAG_FOLIAGE_BILLBOARD: u32 = 1 << 7;
pub const DRAW_FLAG_FOLIAGE_GRASS: u32 = 1 << 8;
pub const DRAW_FLAG_BARK_WIND: u32 = 1 << 9;
pub const DRAW_FLAG_SOFT_PARTICLE: u32 = 1 << 10;
pub const DRAW_FLAG_NO_FOG: u32 = 1 << 11;

pub const CULL_NONE: u32 = 0;
pub const CULL_FRONT: u32 = 1;
pub const CULL_BACK: u32 = 2;

#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TexFormat {
    Rgba8Unorm = 0,
    Rgba8Srgb = 1,
    Bgra8Srgb = 2,
    R8Unorm = 3,
    Rg8Unorm = 4,
    Rgba16F = 5,
    R32F = 6,
    Bc1Unorm = 7,
    Bc1Srgb = 8,
    Bc2Unorm = 9,
    Bc2Srgb = 10,
    Bc3Unorm = 11,
    Bc3Srgb = 12,
    Bc4Unorm = 13,
    Bc5Unorm = 14,
    Bc7Unorm = 15,
    Bc7Srgb = 16,
}

#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum VertexKind {
    World = 0,
    Skinned = 1,
    Foliage = 2,
    Terrain = 3,
}

#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PassKind {
    Opaque = 0,
    Terrain = 1,
    SkinnedOpaque = 2,
    Sky = 3,
    Cutout = 4,
    SkinnedCutout = 5,
    Foliage = 6,
    Water = 7,
    Blend = 8,
    SkinnedBlend = 9,
    Additive = 10,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct WorldVertex {
    pub pos: [f32; 3],
    pub nrm: [i16; 4],
    pub tan: [i16; 4],
    pub uv: [f32; 2],
    pub col: [u8; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct SkinnedVertex {
    pub pos: [f32; 3],
    pub nrm: [i16; 4],
    pub tan: [i16; 4],
    pub uv: [f32; 2],
    pub col: [u8; 4],
    pub joints: [u8; 4],
    pub weights: [u8; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct FoliageVertex {
    pub pos: [f32; 3],
    pub nrm: [i16; 4],
    pub tan: [i16; 4],
    pub uv: [f32; 2],
    pub uv1: [f32; 2],
    pub col: [u8; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct TerrainVertex {
    pub pos: [f32; 3],
    pub nrm: [i16; 4],
    pub tan: [i16; 4],
    pub uv0: [f32; 2],
    pub uv1: [f32; 2],
    pub col: [u8; 4],
    pub w03: [f32; 4],
    pub w45: [f32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct UiVertex {
    pub pos: [f32; 2],
    pub uv: [f32; 2],
    pub col: [u8; 4],
    pub extra: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct FrameUniforms {
    pub view_proj: [f32; 16],
    pub inv_view_proj: [f32; 16],
    pub shadow_vp: [[f32; 16]; 2],
    pub cam_pos: [f32; 4],
    pub cam_right: [f32; 4],
    pub cam_up: [f32; 4],
    pub sun_dir: [f32; 4],
    pub sun_color: [f32; 4],
    pub ambient_color: [f32; 4],
    pub fog_color: [f32; 4],
    pub fog_params: [f32; 4],
    pub shadow_splits: [f32; 4],
    pub viewport: [f32; 4],
    pub counts: [u32; 4],
}

impl Default for FrameUniforms {
    fn default() -> Self {
        Self {
            view_proj: IDENTITY_MAT4,
            inv_view_proj: IDENTITY_MAT4,
            shadow_vp: [IDENTITY_MAT4; 2],
            cam_pos: [0.0, 0.0, 0.0, 0.0],
            cam_right: [1.0, 0.0, 0.0, 5.0],
            cam_up: [0.0, 1.0, 0.0, 400_000.0],
            sun_dir: [0.3, 0.85, 0.4, 1.0],
            sun_color: [1.0, 0.96, 0.88, 0.0],
            ambient_color: [0.22, 0.24, 0.28, 1.0],
            fog_color: [0.62, 0.72, 0.85, 0.0],
            fog_params: [500.0, 40_000.0, 1.0, 1.0],
            shadow_splits: [1600.0, 6400.0, 1.2, 1.0],
            viewport: [1280.0, 720.0, 1.0 / 1280.0, 1.0 / 720.0],
            counts: [0; 4],
        }
    }
}

pub const IDENTITY_MAT4: [f32; 16] = [
    1.0, 0.0, 0.0, 0.0,
    0.0, 1.0, 0.0, 0.0,
    0.0, 0.0, 1.0, 0.0,
    0.0, 0.0, 0.0, 1.0,
];

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct DrawGpu {
    pub model: [f32; 16],
    pub base_color: [f32; 4],
    pub emissive_color: [f32; 4],
    pub params0: [f32; 4],
    pub params1: [u32; 4],
}

impl Default for DrawGpu {
    fn default() -> Self {
        Self {
            model: IDENTITY_MAT4,
            base_color: [1.0, 1.0, 1.0, 1.0],
            emissive_color: [0.0, 0.0, 0.0, 0.5],
            params0: [0.5, 0.25, 0.0, 0.0],
            params1: [0; 4],
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct BoneMat {
    pub r0: [f32; 4],
    pub r1: [f32; 4],
    pub r2: [f32; 4],
}

impl BoneMat {
    pub fn from_col_major_mat4(m: &[f32; 16]) -> Self {
        Self {
            r0: [m[0], m[4], m[8], m[12]],
            r1: [m[1], m[5], m[9], m[13]],
            r2: [m[2], m[6], m[10], m[14]],
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct LightGpu {
    pub pos_range: [f32; 4],
    pub color_int: [f32; 4],
    pub dir_cone: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct PostGrade {
    pub bcs: [f32; 4],
    pub tint: [f32; 4],
    pub fade: [f32; 4],
    pub cinematic: [f32; 4],
    pub blur: [f32; 4],
}

impl Default for PostGrade {
    fn default() -> Self {
        Self {
            bcs: [1.0, 1.0, 1.0, 1.0],
            tint: [0.0, 0.0, 0.0, 0.0],
            fade: [0.0, 0.0, 0.0, 0.0],
            cinematic: [0.0, 1.0, 1.0 / 1280.0, 1.0 / 720.0],
            blur: [0.0, 0.0, 0.0, 0.0],
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct DrawCmd {
    pub mesh_id: u32,
    pub draw_idx: u32,
    pub pass_kind: u32,
    pub cull_mode: u32,
    pub sampler_id: u32,
    pub tex_count: u32,
    pub tex_ids: [u32; 14],
    pub first_index: u32,
    pub index_count: u32,
    pub vertex_offset: i32,
    pub instance_count: u32,
    pub cast_shadow: u32,
    pub depth_write: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct UiBatch {
    pub tex_id: u32,
    pub sampler_id: u32,
    pub first_vertex: u32,
    pub vertex_count: u32,
    pub scissor_x: i32,
    pub scissor_y: i32,
    pub scissor_w: u32,
    pub scissor_h: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct GpuStats {
    pub gpu_total_ms: f32,
    pub gpu_upload_ms: f32,
    pub gpu_shadow_ms: f32,
    pub gpu_opaque_ms: f32,
    pub gpu_terrain_ms: f32,
    pub gpu_actors_ms: f32,
    pub gpu_sky_water_ms: f32,
    pub gpu_blend_ms: f32,
    pub gpu_post_ms: f32,
    pub gpu_ui_ms: f32,
    pub buf_pool_used_bytes: u64,
    pub buf_pool_cap_bytes: u64,
    pub img_pool_used_bytes: u64,
    pub img_pool_cap_bytes: u64,
    pub live_meshes: u32,
    pub live_textures: u32,
    pub draw_calls: u32,
    pub swap_width: u32,
    pub swap_height: u32,
}

const _: () = {
    assert!(core::mem::size_of::<WorldVertex>() == 40);
    assert!(core::mem::size_of::<SkinnedVertex>() == 48);
    assert!(core::mem::size_of::<FoliageVertex>() == 48);
    assert!(core::mem::size_of::<TerrainVertex>() == 72);
    assert!(core::mem::size_of::<UiVertex>() == 36);
    assert!(core::mem::size_of::<DrawGpu>() == 128);
    assert!(core::mem::size_of::<BoneMat>() == 48);
    assert!(core::mem::size_of::<LightGpu>() == 48);
};
