//! Spatial per-cell static geometry batcher (NewVitas cell-batching idea adapted for dynamic ECS).
//!
//! Merges static opaque & cutout meshes sharing `(spatial_chunk_2048u, material_key)` into
//! baked world-space GPU vertex/index buffers capped at `MAX_BATCH_VERTICES`, reducing hundreds
//! of static Goodsprings draws into a small number of frustum-culled batched draws.

use crate::pack::{compute_bounds_sphere, pack_snorm16x4};
use crate::types::{PassKind, WorldVertex};
use std::collections::HashMap;

pub const CHUNK_SIZE: f32 = 2048.0;
pub const MAX_BATCH_VERTICES: usize = 32_768;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BatchKey {
    pub chunk_x: i32,
    pub chunk_z: i32,
    pub pass_kind: PassKind,
    pub tex0: u32,
    pub tex1: u32,
    pub tex2: u32,
    pub cull_mode: u32,
    pub sampler_id: u32,
    pub flags: u32,
    pub alpha_cut_q: u16,
    pub roughness_q: u8,
    pub spec_q: u8,
}

impl BatchKey {
    pub fn chunk_of(world_pos: [f32; 3]) -> (i32, i32) {
        (
            (world_pos[0] / CHUNK_SIZE).floor() as i32,
            (world_pos[2] / CHUNK_SIZE).floor() as i32,
        )
    }
}

pub struct StaticBatchInput<'a> {
    pub vertices: &'a [WorldVertex],
    pub indices: &'a [u32],
    pub model: [f32; 16],
    pub base_color: [f32; 4],
}

pub struct BuiltBatch {
    pub key: BatchKey,
    pub vertices: Vec<WorldVertex>,
    pub indices: Vec<u32>,
    pub center: [f32; 3],
    pub radius: f32,
}

#[inline]
fn xform_point(m: &[f32; 16], p: [f32; 3]) -> [f32; 3] {
    [
        m[0] * p[0] + m[4] * p[1] + m[8] * p[2] + m[12],
        m[1] * p[0] + m[5] * p[1] + m[9] * p[2] + m[13],
        m[2] * p[0] + m[6] * p[1] + m[10] * p[2] + m[14],
    ]
}

#[inline]
fn xform_dir(m: &[f32; 16], v: [f32; 3]) -> [f32; 3] {
    let x = m[0] * v[0] + m[4] * v[1] + m[8] * v[2];
    let y = m[1] * v[0] + m[5] * v[1] + m[9] * v[2];
    let z = m[2] * v[0] + m[6] * v[1] + m[10] * v[2];
    let l = (x * x + y * y + z * z).sqrt().max(1e-8);
    [x / l, y / l, z / l]
}

#[inline]
fn unpack_snorm16(v: i16) -> f32 {
    (v as f32 / 32767.0).clamp(-1.0, 1.0)
}

/// Merges grouped static inputs into world-baked `BuiltBatch` chunks (each <= `MAX_BATCH_VERTICES`).
pub fn build_static_batches(key: BatchKey, inputs: &[StaticBatchInput<'_>]) -> Vec<BuiltBatch> {
    let mut batches = Vec::new();
    let mut cur_verts: Vec<WorldVertex> = Vec::new();
    let mut cur_idxs: Vec<u32> = Vec::new();
    let mut cur_pos: Vec<[f32; 3]> = Vec::new();

    let flush = |verts: &mut Vec<WorldVertex>,
                 idxs: &mut Vec<u32>,
                 pos: &mut Vec<[f32; 3]>,
                 out: &mut Vec<BuiltBatch>| {
        if verts.is_empty() || idxs.is_empty() {
            verts.clear();
            idxs.clear();
            pos.clear();
            return;
        }
        let (center, radius) = compute_bounds_sphere(pos);
        out.push(BuiltBatch {
            key,
            vertices: core::mem::take(verts),
            indices: core::mem::take(idxs),
            center,
            radius,
        });
        pos.clear();
    };

    for inp in inputs {
        if inp.vertices.is_empty() || inp.indices.is_empty() {
            continue;
        }
        if !cur_verts.is_empty() && cur_verts.len() + inp.vertices.len() > MAX_BATCH_VERTICES {
            flush(&mut cur_verts, &mut cur_idxs, &mut cur_pos, &mut batches);
        }
        let base_v = cur_verts.len() as u32;
        let bc = inp.base_color;
        for v in inp.vertices {
            let wp = xform_point(&inp.model, v.pos);
            let wn = xform_dir(
                &inp.model,
                [unpack_snorm16(v.nrm[0]), unpack_snorm16(v.nrm[1]), unpack_snorm16(v.nrm[2])],
            );
            let wt = xform_dir(
                &inp.model,
                [unpack_snorm16(v.tan[0]), unpack_snorm16(v.tan[1]), unpack_snorm16(v.tan[2])],
            );
            let tw = if v.tan[3] >= 0 { 1.0 } else { -1.0 };
            let col = [
                (((v.col[0] as f32 / 255.0) * bc[0]).clamp(0.0, 1.0) * 255.0).round() as u8,
                (((v.col[1] as f32 / 255.0) * bc[1]).clamp(0.0, 1.0) * 255.0).round() as u8,
                (((v.col[2] as f32 / 255.0) * bc[2]).clamp(0.0, 1.0) * 255.0).round() as u8,
                (((v.col[3] as f32 / 255.0) * bc[3]).clamp(0.0, 1.0) * 255.0).round() as u8,
            ];
            cur_pos.push(wp);
            cur_verts.push(WorldVertex {
                pos: wp,
                nrm: pack_snorm16x4([wn[0], wn[1], wn[2], 0.0]),
                tan: pack_snorm16x4([wt[0], wt[1], wt[2], tw]),
                uv: v.uv,
                col,
            });
        }
        for &idx in inp.indices {
            cur_idxs.push(base_v + idx);
        }
    }
    flush(&mut cur_verts, &mut cur_idxs, &mut cur_pos, &mut batches);
    batches
}

/// Helper to group arbitrary keyed items and count merge ratio.
pub fn group_by_key<T>(items: Vec<(BatchKey, T)>) -> HashMap<BatchKey, Vec<T>> {
    let mut map: HashMap<BatchKey, Vec<T>> = HashMap::new();
    for (k, v) in items {
        map.entry(k).or_default().push(v);
    }
    map
}
