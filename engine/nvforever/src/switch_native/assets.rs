//! GPU mesh & texture residency manager for the native deko3d renderer.
//!
//! Keyed strictly by `AssetId<Mesh>` / `AssetId<Image>` (never holding strong `Handle`s so
//! `AssetReleasePlugin` can evict unused assets normally). Drains CPU bytes of `RENDER_WORLD`-only
//! assets immediately after queueing their DMA upload so Switch's ~3.2 GiB unified RAM is never
//! doubled, while preserving `MAIN_WORLD | RENDER_WORLD` assets (morphs, font atlases, dynamic UI).

use std::collections::{HashMap, HashSet};

use bevy::asset::RenderAssetUsages;
use bevy::image::{Image, ImageAddressMode, ImageFilterMode, ImageSampler};
use bevy::mesh::{Indices, Mesh, VertexAttributeValues};
use bevy::prelude::*;
use bevy::render::render_resource::TextureFormat;

use nvf_switch_render::pack::{
    as_bytes, compute_bounds_sphere, pack_foliage_vertices, pack_skinned_vertices,
    pack_terrain_vertices, pack_world_vertices,
};
use nvf_switch_render::types::{
    TexFormat, VertexKind, WorldVertex, MAX_IMAGES, MAX_MESHES, SAMP_REPEAT_NOMIP,
    SAMP_UI_LINEAR, SAMP_UI_NEAREST, SAMP_WORLD_CLAMP, SAMP_WORLD_REPEAT, TEX_RTT_BASE,
    TEX_USER_BASE,
};
use nvf_switch_render::{FramePacket, MeshUploadOwned, TexUploadOwned};

/// Maximum CPU bytes retained for small static meshes eligible for spatial per-cell batching.
const MAX_BATCH_CPU_BYTES: usize = 20 * 1024 * 1024;
const MAX_BATCH_MESH_VERTS: usize = 2048;

#[derive(Copy, Clone)]
pub struct GpuMeshInfo {
    pub index_count: u32,
    pub center: [f32; 3],
    pub radius: f32,
}

pub struct GpuMeshRecord {
    pub mesh_id: u32,
    pub vertex_kind: VertexKind,
    pub index_count: u32,
    pub center: [f32; 3],
    pub radius: f32,
    pub cpu_world: Option<(Vec<WorldVertex>, Vec<u32>)>,
}

pub struct GpuTexRecord {
    pub tex_id: u32,
    pub width: u32,
    pub height: u32,
    pub sampler_id: u32,
}

pub struct GpuAssets {
    pub meshes: HashMap<AssetId<Mesh>, GpuMeshRecord>,
    pub textures: HashMap<AssetId<Image>, GpuTexRecord>,
    pub rtt_images: HashMap<AssetId<Image>, u32>,
    free_mesh_ids: Vec<u32>,
    delayed_free_mesh_ids: Vec<u32>,
    next_mesh_id: u32,
    free_tex_ids: Vec<u32>,
    delayed_free_tex_ids: Vec<u32>,
    next_tex_id: u32,
    dirty_meshes: HashSet<AssetId<Mesh>>,
    dirty_textures: HashSet<AssetId<Image>>,
    pub batch_cpu_bytes: usize,
    pub pending_mesh_frees: Vec<u32>,
    pub pending_tex_frees: Vec<u32>,
}

impl Default for GpuAssets {
    fn default() -> Self {
        Self {
            meshes: HashMap::with_capacity(2048),
            textures: HashMap::with_capacity(1024),
            rtt_images: HashMap::with_capacity(8),
            free_mesh_ids: Vec::new(),
            delayed_free_mesh_ids: Vec::new(),
            next_mesh_id: 1,
            free_tex_ids: Vec::new(),
            delayed_free_tex_ids: Vec::new(),
            next_tex_id: TEX_USER_BASE,
            dirty_meshes: HashSet::new(),
            dirty_textures: HashSet::new(),
            batch_cpu_bytes: 0,
            pending_mesh_frees: Vec::new(),
            pending_tex_frees: Vec::new(),
        }
    }
}

impl GpuAssets {
    #[inline]
    pub fn mesh_info(&self, id: AssetId<Mesh>) -> GpuMeshInfo {
        let r = &self.meshes[&id];
        GpuMeshInfo {
            index_count: r.index_count,
            center: r.center,
            radius: r.radius,
        }
    }

    pub fn alloc_mesh_id(&mut self) -> Option<u32> {
        if let Some(id) = self.free_mesh_ids.pop() {
            return Some(id);
        }
        if self.next_mesh_id < MAX_MESHES {
            let id = self.next_mesh_id;
            self.next_mesh_id += 1;
            return Some(id);
        }
        None
    }

    pub fn release_mesh_id(&mut self, id: u32, pkt: &mut FramePacket) {
        if id > 0 && id < MAX_MESHES {
            pkt.free_meshes.push(id);
            self.delayed_free_mesh_ids.push(id);
        }
    }

    fn alloc_tex_id(&mut self) -> Option<u32> {
        if let Some(id) = self.free_tex_ids.pop() {
            return Some(id);
        }
        if self.next_tex_id < MAX_IMAGES {
            let id = self.next_tex_id;
            self.next_tex_id += 1;
            return Some(id);
        }
        None
    }

    pub fn register_rtt_image(&mut self, img_id: AssetId<Image>, rtt_slot: u32) {
        self.rtt_images.insert(img_id, TEX_RTT_BASE + rtt_slot);
    }

    /// Processes `AssetEvent<Mesh>` and `AssetEvent<Image>` for frees & dynamic modifications.
    pub fn process_events(
        &mut self,
        mesh_events: &mut MessageReader<AssetEvent<Mesh>>,
        image_events: &mut MessageReader<AssetEvent<Image>>,
        pkt: &mut FramePacket,
    ) {
        // IDs freed on the previous frame have already been queued for GPU free; now safe to reuse.
        self.free_mesh_ids.append(&mut self.delayed_free_mesh_ids);
        self.free_tex_ids.append(&mut self.delayed_free_tex_ids);

        for ev in mesh_events.read() {
            match *ev {
                AssetEvent::Modified { id } => {
                    if self.meshes.contains_key(&id) {
                        self.dirty_meshes.insert(id);
                    }
                }
                AssetEvent::Removed { id } | AssetEvent::Unused { id } => {
                    self.dirty_meshes.remove(&id);
                    if let Some(rec) = self.meshes.remove(&id) {
                        if let Some((ref v, ref idx)) = rec.cpu_world {
                            self.batch_cpu_bytes = self
                                .batch_cpu_bytes
                                .saturating_sub(v.len() * 40 + idx.len() * 4);
                        }
                        self.pending_mesh_frees.push(rec.mesh_id);
                        self.delayed_free_mesh_ids.push(rec.mesh_id);
                    }
                }
                _ => {}
            }
        }

        for ev in image_events.read() {
            match *ev {
                AssetEvent::Modified { id } => {
                    if self.textures.contains_key(&id) {
                        self.dirty_textures.insert(id);
                    }
                }
                AssetEvent::Removed { id } | AssetEvent::Unused { id } => {
                    self.dirty_textures.remove(&id);
                    if let Some(rec) = self.textures.remove(&id) {
                        self.pending_tex_frees.push(rec.tex_id);
                        self.delayed_free_tex_ids.push(rec.tex_id);
                    }
                }
                _ => {}
            }
        }

        pkt.free_meshes.append(&mut self.pending_mesh_frees);
        pkt.free_textures.append(&mut self.pending_tex_frees);
    }

    /// Ensures `id` is uploaded with `desired_kind` (within `upload_budget`), draining CPU bytes
    /// of `RENDER_WORLD`-only meshes right after queueing the DMA copy.
    pub fn ensure_mesh(
        &mut self,
        id: AssetId<Mesh>,
        desired_kind: VertexKind,
        terrain_world_uv: bool,
        want_batch_cpu: bool,
        meshes: &mut Assets<Mesh>,
        pkt: &mut FramePacket,
        upload_budget: &mut usize,
    ) -> Option<u32> {
        let needs_reupload = self.dirty_meshes.remove(&id);
        let existing_matches = self.meshes.get(&id).is_some_and(|r| {
            !needs_reupload
                && (r.vertex_kind == desired_kind
                    || (desired_kind == VertexKind::Skinned && r.vertex_kind == VertexKind::World))
        });
        if existing_matches {
            return self.meshes.get(&id).map(|r| r.mesh_id);
        }

        let mesh = meshes.get_mut_untracked(id)?;
        let pos = match mesh.attribute(Mesh::ATTRIBUTE_POSITION)? {
            VertexAttributeValues::Float32x3(v) => v,
            _ => return None,
        };
        if pos.is_empty() {
            return None;
        }
        let nrm = mesh.attribute(Mesh::ATTRIBUTE_NORMAL).and_then(|a| match a {
            VertexAttributeValues::Float32x3(v) => Some(v.as_slice()),
            _ => None,
        });
        let tan = mesh.attribute(Mesh::ATTRIBUTE_TANGENT).and_then(|a| match a {
            VertexAttributeValues::Float32x4(v) => Some(v.as_slice()),
            _ => None,
        });
        let uv0 = mesh.attribute(Mesh::ATTRIBUTE_UV_0).and_then(|a| match a {
            VertexAttributeValues::Float32x2(v) => Some(v.as_slice()),
            _ => None,
        });
        let uv1 = mesh.attribute(Mesh::ATTRIBUTE_UV_1).and_then(|a| match a {
            VertexAttributeValues::Float32x2(v) => Some(v.as_slice()),
            _ => None,
        });
        let col = mesh.attribute(Mesh::ATTRIBUTE_COLOR).and_then(|a| match a {
            VertexAttributeValues::Float32x4(v) => Some(v.as_slice()),
            _ => None,
        });

        let keep_batch_cpu = want_batch_cpu
            && desired_kind == VertexKind::World
            && pos.len() <= MAX_BATCH_MESH_VERTS
            && self.batch_cpu_bytes < MAX_BATCH_CPU_BYTES;

        let (indices_u32, indices_bytes, index_count, index_is_u16): (Option<Vec<u32>>, Vec<u8>, u32, bool) =
            match mesh.indices() {
                Some(Indices::U32(v)) => {
                    let keep = if keep_batch_cpu { Some(v.clone()) } else { None };
                    (keep, as_bytes(v).to_vec(), v.len() as u32, false)
                }
                Some(Indices::U16(v)) => {
                    let keep = if keep_batch_cpu {
                        Some(v.iter().map(|&x| x as u32).collect())
                    } else {
                        None
                    };
                    (keep, as_bytes(v).to_vec(), v.len() as u32, true)
                }
                None => {
                    let v: Vec<u32> = (0..pos.len() as u32).collect();
                    let bytes = as_bytes(&v).to_vec();
                    let len = v.len() as u32;
                    let keep = if keep_batch_cpu { Some(v) } else { None };
                    (keep, bytes, len, false)
                }
            };
        if index_count == 0 {
            return None;
        }

        let (center, radius) = compute_bounds_sphere(pos);
        let mut cpu_world: Option<(Vec<WorldVertex>, Vec<u32>)> = None;

        let (actual_kind, vert_bytes) = match desired_kind {
            VertexKind::Skinned => {
                let joints = mesh.attribute(Mesh::ATTRIBUTE_JOINT_INDEX).and_then(|a| match a {
                    VertexAttributeValues::Uint16x4(v) => Some(v.as_slice()),
                    _ => None,
                });
                let weights = mesh.attribute(Mesh::ATTRIBUTE_JOINT_WEIGHT).and_then(|a| match a {
                    VertexAttributeValues::Float32x4(v) => Some(v.as_slice()),
                    _ => None,
                });
                if let (Some(j), Some(w)) = (joints, weights) {
                    let v = pack_skinned_vertices(pos, nrm, tan, uv0, col, j, w);
                    (VertexKind::Skinned, as_bytes(&v).to_vec())
                } else {
                    let v = pack_world_vertices(pos, nrm, tan, uv0, col);
                    (VertexKind::World, as_bytes(&v).to_vec())
                }
            }
            VertexKind::Foliage => {
                let v = pack_foliage_vertices(pos, nrm, tan, uv0, uv1, col);
                (VertexKind::Foliage, as_bytes(&v).to_vec())
            }
            VertexKind::Terrain => {
                let v = pack_terrain_vertices(pos, nrm, tan, uv0, uv1, col, terrain_world_uv);
                (VertexKind::Terrain, as_bytes(&v).to_vec())
            }
            VertexKind::World => {
                let v = pack_world_vertices(pos, nrm, tan, uv0, col);
                let bytes = as_bytes(&v).to_vec();
                if want_batch_cpu
                    && v.len() <= MAX_BATCH_MESH_VERTS
                    && self.batch_cpu_bytes < MAX_BATCH_CPU_BYTES
                {
                    if let Some(iu32) = indices_u32 {
                        self.batch_cpu_bytes += v.len() * 40 + iu32.len() * 4;
                        cpu_world = Some((v, iu32));
                    }
                }
                (VertexKind::World, bytes)
            }
        };

        let total_bytes = vert_bytes.len() + indices_bytes.len() + 512;
        if total_bytes > *upload_budget {
            if needs_reupload {
                self.dirty_meshes.insert(id);
                return self.meshes.get(&id).map(|r| r.mesh_id);
            }
            return None;
        }
        *upload_budget = upload_budget.saturating_sub(total_bytes);

        let mesh_id = if let Some(rec) = self.meshes.get(&id) {
            rec.mesh_id
        } else {
            self.alloc_mesh_id()?
        };

        // Drain CPU mesh bytes when MAIN_WORLD isn't needed (matches RenderAssetPlugin).
        if !mesh.asset_usage.contains(RenderAssetUsages::MAIN_WORLD) {
            let _ = mesh.take_gpu_data();
        }

        pkt.mesh_uploads.push(MeshUploadOwned {
            mesh_id,
            vertex_kind: actual_kind,
            index_count,
            index_is_u16,
            vertices: vert_bytes,
            indices: indices_bytes,
        });

        self.meshes.insert(
            id,
            GpuMeshRecord {
                mesh_id,
                vertex_kind: actual_kind,
                index_count,
                center,
                radius,
                cpu_world,
            },
        );
        Some(mesh_id)
    }

    pub fn ensure_texture(
        &mut self,
        id: AssetId<Image>,
        fallback: u32,
        images: &mut Assets<Image>,
        pkt: &mut FramePacket,
        upload_budget: &mut usize,
    ) -> (u32, u32) {
        if let Some(&rtt_tex) = self.rtt_images.get(&id) {
            return (rtt_tex, SAMP_UI_LINEAR);
        }

        let needs_reupload = self.dirty_textures.remove(&id);
        if !needs_reupload {
            if let Some(rec) = self.textures.get(&id) {
                return (rec.tex_id, rec.sampler_id);
            }
        }

        let Some(img) = images.get_mut_untracked(id) else {
            return (fallback, SAMP_WORLD_REPEAT);
        };
        let w = img.texture_descriptor.size.width;
        let h = img.texture_descriptor.size.height;
        if w == 0 || h == 0 {
            return (fallback, SAMP_WORLD_REPEAT);
        }
        let Some(fmt) = map_bevy_format(img.texture_descriptor.format) else {
            return (fallback, SAMP_WORLD_REPEAT);
        };
        let Some(raw) = img.data.as_ref() else {
            return self
                .textures
                .get(&id)
                .map(|r| (r.tex_id, r.sampler_id))
                .unwrap_or((fallback, SAMP_WORLD_REPEAT));
        };
        if raw.is_empty() {
            return (fallback, SAMP_WORLD_REPEAT);
        }

        let mips = img.texture_descriptor.mip_level_count.max(1);
        let sampler_id = choose_sampler(&img.sampler, mips);
        let single_layer_bytes = calc_mip_chain_bytes(w, h, mips, fmt).min(raw.len());
        if single_layer_bytes == 0 {
            return (fallback, sampler_id);
        }

        let ring_cost = single_layer_bytes + 512;
        if ring_cost > *upload_budget {
            if needs_reupload {
                self.dirty_textures.insert(id);
                if let Some(rec) = self.textures.get(&id) {
                    return (rec.tex_id, rec.sampler_id);
                }
            }
            return (fallback, sampler_id);
        }
        *upload_budget = upload_budget.saturating_sub(ring_cost);

        let tex_id = if let Some(rec) = self.textures.get(&id) {
            rec.tex_id
        } else {
            match self.alloc_tex_id() {
                Some(t) => t,
                None => return (fallback, sampler_id),
            }
        };

        let bytes = if !img.asset_usage.contains(RenderAssetUsages::MAIN_WORLD) {
            let mut owned = img.data.take().unwrap_or_default();
            owned.truncate(single_layer_bytes);
            owned
        } else {
            raw[..single_layer_bytes].to_vec()
        };

        pkt.tex_uploads.push(TexUploadOwned {
            tex_id,
            width: w,
            height: h,
            mip_levels: mips,
            format: fmt,
            data: bytes,
        });

        self.textures.insert(
            id,
            GpuTexRecord {
                tex_id,
                width: w,
                height: h,
                sampler_id,
            },
        );
        (tex_id, sampler_id)
    }

    pub fn texture_size(&self, id: AssetId<Image>, images: &Assets<Image>) -> Option<(u32, u32)> {
        if let Some(rec) = self.textures.get(&id) {
            return Some((rec.width, rec.height));
        }
        images
            .get(id)
            .map(|i| (i.texture_descriptor.size.width, i.texture_descriptor.size.height))
    }

    pub fn ensure_opt_texture(
        &mut self,
        opt: Option<&Handle<Image>>,
        fallback: u32,
        images: &mut Assets<Image>,
        pkt: &mut FramePacket,
        upload_budget: &mut usize,
    ) -> (u32, u32) {
        match opt {
            Some(h) => self.ensure_texture(h.id(), fallback, images, pkt, upload_budget),
            None => (fallback, SAMP_WORLD_REPEAT),
        }
    }
}

fn map_bevy_format(f: TextureFormat) -> Option<TexFormat> {
    match f {
        TextureFormat::Rgba8Unorm => Some(TexFormat::Rgba8Unorm),
        TextureFormat::Rgba8UnormSrgb => Some(TexFormat::Rgba8Srgb),
        TextureFormat::Bgra8UnormSrgb | TextureFormat::Bgra8Unorm => Some(TexFormat::Bgra8Srgb),
        TextureFormat::R8Unorm | TextureFormat::R8Snorm => Some(TexFormat::R8Unorm),
        TextureFormat::Rg8Unorm | TextureFormat::Rg8Snorm => Some(TexFormat::Rg8Unorm),
        TextureFormat::Rgba16Float => Some(TexFormat::Rgba16F),
        TextureFormat::R32Float => Some(TexFormat::R32F),
        TextureFormat::Bc1RgbaUnorm => Some(TexFormat::Bc1Unorm),
        TextureFormat::Bc1RgbaUnormSrgb => Some(TexFormat::Bc1Srgb),
        TextureFormat::Bc2RgbaUnorm => Some(TexFormat::Bc2Unorm),
        TextureFormat::Bc2RgbaUnormSrgb => Some(TexFormat::Bc2Srgb),
        TextureFormat::Bc3RgbaUnorm => Some(TexFormat::Bc3Unorm),
        TextureFormat::Bc3RgbaUnormSrgb => Some(TexFormat::Bc3Srgb),
        TextureFormat::Bc4RUnorm | TextureFormat::Bc4RSnorm => Some(TexFormat::Bc4Unorm),
        TextureFormat::Bc5RgUnorm | TextureFormat::Bc5RgSnorm => Some(TexFormat::Bc5Unorm),
        TextureFormat::Bc7RgbaUnorm => Some(TexFormat::Bc7Unorm),
        TextureFormat::Bc7RgbaUnormSrgb => Some(TexFormat::Bc7Srgb),
        _ => None,
    }
}

fn calc_mip_chain_bytes(w: u32, h: u32, mips: u32, fmt: TexFormat) -> usize {
    let (bw, bh, bb): (u32, u32, u32) = match fmt {
        TexFormat::Rgba8Unorm | TexFormat::Rgba8Srgb | TexFormat::Bgra8Srgb | TexFormat::R32F => (1, 1, 4),
        TexFormat::R8Unorm => (1, 1, 1),
        TexFormat::Rg8Unorm => (1, 1, 2),
        TexFormat::Rgba16F => (1, 1, 8),
        TexFormat::Bc1Unorm | TexFormat::Bc1Srgb | TexFormat::Bc4Unorm => (4, 4, 8),
        TexFormat::Bc2Unorm
        | TexFormat::Bc2Srgb
        | TexFormat::Bc3Unorm
        | TexFormat::Bc3Srgb
        | TexFormat::Bc5Unorm
        | TexFormat::Bc7Unorm
        | TexFormat::Bc7Srgb => (4, 4, 16),
    };
    let mut total = 0usize;
    for m in 0..mips {
        let mw = (w >> m).max(1);
        let mh = (h >> m).max(1);
        let bx = mw.div_ceil(bw) as usize;
        let by = mh.div_ceil(bh) as usize;
        total += bx * by * (bb as usize);
    }
    total
}

fn choose_sampler(sampler: &ImageSampler, mips: u32) -> u32 {
    match sampler {
        ImageSampler::Default => {
            if mips > 1 { SAMP_WORLD_REPEAT } else { SAMP_REPEAT_NOMIP }
        }
        ImageSampler::Descriptor(d) => {
            let nearest = matches!(d.mag_filter, ImageFilterMode::Nearest)
                && matches!(d.min_filter, ImageFilterMode::Nearest);
            let clamp = matches!(d.address_mode_u, ImageAddressMode::ClampToEdge)
                && matches!(d.address_mode_v, ImageAddressMode::ClampToEdge);
            if nearest {
                SAMP_UI_NEAREST
            } else if clamp {
                if mips > 1 { SAMP_WORLD_CLAMP } else { SAMP_UI_LINEAR }
            } else if mips > 1 {
                SAMP_WORLD_REPEAT
            } else {
                SAMP_REPEAT_NOMIP
            }
        }
    }
}
