//! Pure-Rust vertex packing, reverse-Z frustum culling, and texel-snapped CSM matrices.

use crate::types::{FoliageVertex, SkinnedVertex, TerrainVertex, WorldVertex};

#[inline]
pub fn f32_to_snorm16(v: f32) -> i16 {
    (v.clamp(-1.0, 1.0) * 32767.0).round() as i16
}

#[inline]
pub fn pack_snorm16x4(v: [f32; 4]) -> [i16; 4] {
    [
        f32_to_snorm16(v[0]),
        f32_to_snorm16(v[1]),
        f32_to_snorm16(v[2]),
        f32_to_snorm16(v[3]),
    ]
}

#[inline]
pub fn pack_unorm8x4(v: [f32; 4]) -> [u8; 4] {
    [
        (v[0].clamp(0.0, 1.0) * 255.0).round() as u8,
        (v[1].clamp(0.0, 1.0) * 255.0).round() as u8,
        (v[2].clamp(0.0, 1.0) * 255.0).round() as u8,
        (v[3].clamp(0.0, 1.0) * 255.0).round() as u8,
    ]
}

pub fn pack_world_vertices(
    positions: &[[f32; 3]],
    normals: Option<&[[f32; 3]]>,
    tangents: Option<&[[f32; 4]]>,
    uvs: Option<&[[f32; 2]]>,
    colors: Option<&[[f32; 4]]>,
) -> Vec<WorldVertex> {
    let mut out = Vec::with_capacity(positions.len());
    for (i, &pos) in positions.iter().enumerate() {
        let n = normals.and_then(|s| s.get(i)).copied().unwrap_or([0.0, 1.0, 0.0]);
        let t = tangents.and_then(|s| s.get(i)).copied().unwrap_or([1.0, 0.0, 0.0, 1.0]);
        let uv = uvs.and_then(|s| s.get(i)).copied().unwrap_or([0.0, 0.0]);
        let col = colors.and_then(|s| s.get(i)).copied().unwrap_or([1.0, 1.0, 1.0, 1.0]);
        out.push(WorldVertex {
            pos,
            nrm: pack_snorm16x4([n[0], n[1], n[2], 0.0]),
            tan: pack_snorm16x4(t),
            uv,
            col: pack_unorm8x4(col),
        });
    }
    out
}

pub fn pack_skinned_vertices(
    positions: &[[f32; 3]],
    normals: Option<&[[f32; 3]]>,
    tangents: Option<&[[f32; 4]]>,
    uvs: Option<&[[f32; 2]]>,
    colors: Option<&[[f32; 4]]>,
    joints: &[[u16; 4]],
    weights: &[[f32; 4]],
) -> Vec<SkinnedVertex> {
    let mut out = Vec::with_capacity(positions.len());
    for (i, &pos) in positions.iter().enumerate() {
        let n = normals.and_then(|s| s.get(i)).copied().unwrap_or([0.0, 1.0, 0.0]);
        let t = tangents.and_then(|s| s.get(i)).copied().unwrap_or([1.0, 0.0, 0.0, 1.0]);
        let uv = uvs.and_then(|s| s.get(i)).copied().unwrap_or([0.0, 0.0]);
        let col = colors.and_then(|s| s.get(i)).copied().unwrap_or([1.0, 1.0, 1.0, 1.0]);
        let j = joints.get(i).copied().unwrap_or([0; 4]);
        let w = weights.get(i).copied().unwrap_or([1.0, 0.0, 0.0, 0.0]);
        out.push(SkinnedVertex {
            pos,
            nrm: pack_snorm16x4([n[0], n[1], n[2], 0.0]),
            tan: pack_snorm16x4(t),
            uv,
            col: pack_unorm8x4(col),
            joints: [
                j[0].min(255) as u8,
                j[1].min(255) as u8,
                j[2].min(255) as u8,
                j[3].min(255) as u8,
            ],
            weights: pack_unorm8x4(w),
        });
    }
    out
}

pub fn pack_foliage_vertices(
    positions: &[[f32; 3]],
    normals: Option<&[[f32; 3]]>,
    tangents: Option<&[[f32; 4]]>,
    uv0: Option<&[[f32; 2]]>,
    uv1: Option<&[[f32; 2]]>,
    colors: Option<&[[f32; 4]]>,
) -> Vec<FoliageVertex> {
    let mut out = Vec::with_capacity(positions.len());
    for (i, &pos) in positions.iter().enumerate() {
        let n = normals.and_then(|s| s.get(i)).copied().unwrap_or([0.0, 1.0, 0.0]);
        let t = tangents.and_then(|s| s.get(i)).copied().unwrap_or([1.0, 0.0, 0.0, 1.0]);
        let u0 = uv0.and_then(|s| s.get(i)).copied().unwrap_or([0.0, 0.0]);
        let u1 = uv1.and_then(|s| s.get(i)).copied().unwrap_or([0.0, 0.0]);
        let col = colors.and_then(|s| s.get(i)).copied().unwrap_or([1.0, 1.0, 1.0, 1.0]);
        out.push(FoliageVertex {
            pos,
            nrm: pack_snorm16x4([n[0], n[1], n[2], 0.0]),
            tan: pack_snorm16x4(t),
            uv: u0,
            uv1: u1,
            col: pack_unorm8x4(col),
        });
    }
    out
}

pub fn pack_terrain_vertices(
    positions: &[[f32; 3]],
    normals: Option<&[[f32; 3]]>,
    tangents: Option<&[[f32; 4]]>,
    uv0: Option<&[[f32; 2]]>,
    uv1: Option<&[[f32; 2]]>,
    colors: Option<&[[f32; 4]]>,
    uses_world_uv: bool,
) -> Vec<TerrainVertex> {
    let mut out = Vec::with_capacity(positions.len());
    for (i, &pos) in positions.iter().enumerate() {
        let n = normals.and_then(|s| s.get(i)).copied().unwrap_or([0.0, 1.0, 0.0]);
        let t = tangents.and_then(|s| s.get(i)).copied().unwrap_or([1.0, 0.0, 0.0, 1.0]);
        let u0 = uv0.and_then(|s| s.get(i)).copied().unwrap_or([0.0, 0.0]);
        let u1 = uv1.and_then(|s| s.get(i)).copied().unwrap_or([0.0, 0.0]);
        let col = colors.and_then(|s| s.get(i)).copied().unwrap_or([1.0, 1.0, 1.0, 0.0]);

        // NVForever folded TerrainLayers encoding (terrain.rs:1638-1651):
        // layer0 = col.a, layer1 = uv1.x, layer2 = uv1.y, layer3 = abs(tan.w) - 1.0,
        // layer4 = uv0.x (when world UV), layer5 = uv0.y (when world UV).
        let w0 = col[3].clamp(0.0, 1.0);
        let w1 = u1[0].clamp(0.0, 1.0);
        let w2 = u1[1].clamp(0.0, 1.0);
        let w3 = (t[3].abs() - 1.0).clamp(0.0, 1.0);
        let (w4, w5) = if uses_world_uv {
            (u0[0].clamp(0.0, 1.0), u0[1].clamp(0.0, 1.0))
        } else {
            (0.0, 0.0)
        };
        let tan_sign = if t[3] >= 0.0 { 1.0 } else { -1.0 };

        out.push(TerrainVertex {
            pos,
            nrm: pack_snorm16x4([n[0], n[1], n[2], 0.0]),
            tan: pack_snorm16x4([t[0], t[1], t[2], tan_sign]),
            uv0: u0,
            uv1: u1,
            col: pack_unorm8x4([col[0], col[1], col[2], 1.0]),
            w03: [w0, w1, w2, w3],
            w45: [w4, w5],
        });
    }
    out
}

pub fn as_bytes<T>(slice: &[T]) -> &[u8] {
    unsafe {
        core::slice::from_raw_parts(slice.as_ptr() as *const u8, core::mem::size_of_val(slice))
    }
}

/// 6-plane frustum extracted from a column-major reverse-Z `[1..0]` view-projection matrix.
#[derive(Clone, Copy, Debug)]
pub struct Frustum {
    pub planes: [[f32; 4]; 6],
}

impl Frustum {
    pub fn from_reverse_z_view_proj(m: &[f32; 16]) -> Self {
        let row = |r: usize| [m[r], m[4 + r], m[8 + r], m[12 + r]];
        let r0 = row(0);
        let r1 = row(1);
        let r2 = row(2);
        let r3 = row(3);
        let norm = |p: [f32; 4]| {
            let len = (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt().max(1e-8);
            [p[0] / len, p[1] / len, p[2] / len, p[3] / len]
        };
        let add = |a: [f32; 4], b: [f32; 4]| [a[0] + b[0], a[1] + b[1], a[2] + b[2], a[3] + b[3]];
        let sub = |a: [f32; 4], b: [f32; 4]| [a[0] - b[0], a[1] - b[1], a[2] - b[2], a[3] - b[3]];

        // Left: r3+r0 >= 0, Right: r3-r0 >= 0, Bottom: r3+r1 >= 0, Top: r3-r1 >= 0,
        // Reverse-Z near (z <= w): r3-r2 >= 0, far (z >= 0): r2 >= 0.
        Self {
            planes: [
                norm(add(r3, r0)),
                norm(sub(r3, r0)),
                norm(add(r3, r1)),
                norm(sub(r3, r1)),
                norm(sub(r3, r2)),
                norm(r2),
            ],
        }
    }

    #[inline]
    pub fn intersects_sphere(&self, center: [f32; 3], radius: f32) -> bool {
        for p in &self.planes {
            let d = p[0] * center[0] + p[1] * center[1] + p[2] * center[2] + p[3];
            if d < -radius {
                return false;
            }
        }
        true
    }
}

pub fn compute_bounds_sphere(positions: &[[f32; 3]]) -> ([f32; 3], f32) {
    if positions.is_empty() {
        return ([0.0; 3], 0.0);
    }
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for p in positions {
        for k in 0..3 {
            if p[k] < min[k] { min[k] = p[k]; }
            if p[k] > max[k] { max[k] = p[k]; }
        }
    }
    let c = [
        0.5 * (min[0] + max[0]),
        0.5 * (min[1] + max[1]),
        0.5 * (min[2] + max[2]),
    ];
    let mut r2 = 0.0f32;
    for p in positions {
        let dx = p[0] - c[0];
        let dy = p[1] - c[1];
        let dz = p[2] - c[2];
        let d2 = dx * dx + dy * dy + dz * dz;
        if d2 > r2 { r2 = d2; }
    }
    (c, r2.sqrt())
}

fn vec3_norm(v: [f32; 3]) -> [f32; 3] {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-8);
    [v[0] / l, v[1] / l, v[2] / l]
}

fn vec3_cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn vec3_dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Builds a texel-snapped standard-Z `[0..1]` orthographic shadow matrix for cascade `extent`.
pub fn shadow_ortho_matrix(
    cam_pos: [f32; 3],
    cam_fwd: [f32; 3],
    sun_dir: [f32; 3],
    extent: f32,
    forward_bias: f32,
    shadow_size: f32,
) -> [f32; 16] {
    let l = vec3_norm(sun_dir);
    let up = if l[1].abs() > 0.98 { [0.0, 0.0, 1.0] } else { [0.0, 1.0, 0.0] };
    let right = vec3_norm(vec3_cross(up, l));
    let real_up = vec3_cross(l, right);

    let center = [
        cam_pos[0] + cam_fwd[0] * forward_bias,
        cam_pos[1] + cam_fwd[1] * forward_bias,
        cam_pos[2] + cam_fwd[2] * forward_bias,
    ];

    // Snap light-space center to shadow texel grid to prevent shimmering during movement.
    let texel = (2.0 * extent) / shadow_size.max(1.0);
    let cx = (vec3_dot(center, right) / texel).floor() * texel;
    let cy = (vec3_dot(center, real_up) / texel).floor() * texel;
    let cz = vec3_dot(center, l);

    let depth_half = (extent * 2.5).max(4000.0);
    let inv_e = 1.0 / extent.max(1.0);
    let inv_d = 1.0 / (2.0 * depth_half);

    // Light view maps world p -> (dot(p, right) - cx, dot(p, real_up) - cy, -(dot(p, l) - (cz + depth_half)))
    // Ortho [0..1] depth: z_ndc = (cz + depth_half - dot(p, l)) / (2 * depth_half)
    let sx = right[0] * inv_e;
    let sy = right[1] * inv_e;
    let sz = right[2] * inv_e;
    let ux = real_up[0] * inv_e;
    let uy = real_up[1] * inv_e;
    let uz = real_up[2] * inv_e;
    let fx = -l[0] * inv_d;
    let fy = -l[1] * inv_d;
    let fz = -l[2] * inv_d;

    let tx = -cx * inv_e;
    let ty = -cy * inv_e;
    let tz = (cz + depth_half) * inv_d;

    // Column-major 4x4
    [
        sx, ux, fx, 0.0,
        sy, uy, fy, 0.0,
        sz, uz, fz, 0.0,
        tx, ty, tz, 1.0,
    ]
}
