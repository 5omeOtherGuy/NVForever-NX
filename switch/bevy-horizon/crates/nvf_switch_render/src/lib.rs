//! Native direct deko3d rendering pipeline for NVForever on Nintendo Switch.
//!
//! Bypasses Bevy's `bevy_render`, wgpu, naga, and runtime shader compilation. All 19 Maxwell
//! shaders are compiled ahead of time via host `uam` (with GM107 scheduling fixes) and embedded
//! in the binary. Frame submission optionally runs on a dedicated Core-2 render thread with
//! 1-frame pipelining so Core 0 simulates frame N+1 while Core 2 records & submits frame N.

pub mod batch;
pub mod pack;
pub mod types;

use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc, Mutex,
};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use types::*;

pub struct MeshUploadOwned {
    pub mesh_id: u32,
    pub vertex_kind: VertexKind,
    pub index_count: u32,
    pub index_is_u16: bool,
    pub vertices: Vec<u8>,
    pub indices: Vec<u8>,
}

pub struct TexUploadOwned {
    pub tex_id: u32,
    pub width: u32,
    pub height: u32,
    pub mip_levels: u32,
    pub format: TexFormat,
    pub data: Vec<u8>,
}

pub struct RttPassOwned {
    pub rtt_slot: u32,
    pub width: u32,
    pub height: u32,
    pub clear_color: [f32; 4],
    pub vertices: Vec<UiVertex>,
    pub batches: Vec<UiBatch>,
}

pub struct FramePacket {
    pub draw_3d: bool,
    pub draw_shadows: bool,
    pub clear_color: [f32; 4],
    pub uniforms: FrameUniforms,
    pub post_grade: PostGrade,
    pub free_meshes: Vec<u32>,
    pub free_textures: Vec<u32>,
    pub mesh_uploads: Vec<MeshUploadOwned>,
    pub tex_uploads: Vec<TexUploadOwned>,
    pub draws_gpu: Vec<DrawGpu>,
    pub bones: Vec<BoneMat>,
    pub lights: Vec<LightGpu>,
    pub cmds: Vec<DrawCmd>,
    pub rtt_passes: Vec<RttPassOwned>,
    pub ui_vertices: Vec<UiVertex>,
    pub ui_batches: Vec<UiBatch>,
}

impl Default for FramePacket {
    fn default() -> Self {
        Self {
            draw_3d: false,
            draw_shadows: false,
            clear_color: [0.0, 0.0, 0.0, 1.0],
            uniforms: FrameUniforms::default(),
            post_grade: PostGrade::default(),
            free_meshes: Vec::new(),
            free_textures: Vec::new(),
            mesh_uploads: Vec::new(),
            tex_uploads: Vec::new(),
            draws_gpu: Vec::new(),
            bones: Vec::new(),
            lights: Vec::new(),
            cmds: Vec::new(),
            rtt_passes: Vec::new(),
            ui_vertices: Vec::new(),
            ui_batches: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct FrameReport {
    pub gpu: GpuStats,
    pub record_ms: f32,
    pub frames_submitted: u64,
}

#[cfg(target_os = "horizon")]
mod ffi {
    use super::types::*;
    use core::ffi::c_void;

    #[repr(C)]
    pub struct NvsShaderBlob {
        pub data: *const u8,
        pub size: u32,
    }

    #[repr(C)]
    pub struct NvsMeshUpload {
        pub mesh_id: u32,
        pub vertex_kind: u32,
        pub vertex_bytes: u32,
        pub index_bytes: u32,
        pub index_count: u32,
        pub index_is_u16: u32,
        pub vertices: *const u8,
        pub indices: *const u8,
    }

    #[repr(C)]
    pub struct NvsTexUpload {
        pub tex_id: u32,
        pub width: u32,
        pub height: u32,
        pub mip_levels: u32,
        pub format: u32,
        pub data_bytes: u32,
        pub data: *const u8,
    }

    #[repr(C)]
    pub struct NvsRttPass {
        pub rtt_slot: u32,
        pub width: u32,
        pub height: u32,
        pub clear_color: [f32; 4],
        pub vertices: *const UiVertex,
        pub vertex_count: u32,
        pub batches: *const UiBatch,
        pub batch_count: u32,
    }

    #[repr(C)]
    pub struct NvsFrameDesc {
        pub draw_3d: u32,
        pub draw_shadows: u32,
        pub clear_color: [f32; 4],
        pub uniforms: FrameUniforms,
        pub post_grade: PostGrade,
        pub free_meshes: *const u32,
        pub free_mesh_count: u32,
        pub free_textures: *const u32,
        pub free_texture_count: u32,
        pub mesh_uploads: *const NvsMeshUpload,
        pub mesh_upload_count: u32,
        pub tex_uploads: *const NvsTexUpload,
        pub tex_upload_count: u32,
        pub draws_gpu: *const DrawGpu,
        pub draws_gpu_count: u32,
        pub bones: *const BoneMat,
        pub bone_count: u32,
        pub lights: *const LightGpu,
        pub light_count: u32,
        pub cmds: *const DrawCmd,
        pub cmd_count: u32,
        pub rtt_passes: *const NvsRttPass,
        pub rtt_pass_count: u32,
        pub ui_vertices: *const UiVertex,
        pub ui_vertex_count: u32,
        pub ui_batches: *const UiBatch,
        pub ui_batch_count: u32,
    }

    unsafe extern "C" {
        pub fn nvs_renderer_open(
            blobs: *const NvsShaderBlob,
            blob_count: u32,
            swap_interval: u32,
            w_out: *mut u32,
            h_out: *mut u32,
            step_out: *mut i32,
        ) -> *mut c_void;
        pub fn nvs_renderer_close(ptr: *mut c_void);
        pub fn nvs_renderer_submit(
            ptr: *mut c_void,
            desc: *const NvsFrameDesc,
            stats_out: *mut GpuStats,
        ) -> i32;
        pub fn svcSetThreadCoreMask(handle: u32, ideal_core: i32, mask: u64) -> u32;
        pub fn svcGetInfo(out: *mut u64, info_type: u32, handle: u32, info_sub_id: u64) -> u32;
    }

    pub static SHADERS: &[&[u8]] = &[
        include_bytes!(concat!(env!("OUT_DIR"), "/world.vert.dksh")),
        include_bytes!(concat!(env!("OUT_DIR"), "/skinned.vert.dksh")),
        include_bytes!(concat!(env!("OUT_DIR"), "/foliage.vert.dksh")),
        include_bytes!(concat!(env!("OUT_DIR"), "/terrain.vert.dksh")),
        include_bytes!(concat!(env!("OUT_DIR"), "/sky.vert.dksh")),
        include_bytes!(concat!(env!("OUT_DIR"), "/water.vert.dksh")),
        include_bytes!(concat!(env!("OUT_DIR"), "/shadow.vert.dksh")),
        include_bytes!(concat!(env!("OUT_DIR"), "/shadow_skinned.vert.dksh")),
        include_bytes!(concat!(env!("OUT_DIR"), "/post_grade.vert.dksh")),
        include_bytes!(concat!(env!("OUT_DIR"), "/ui.vert.dksh")),
        include_bytes!(concat!(env!("OUT_DIR"), "/world_opaque.frag.dksh")),
        include_bytes!(concat!(env!("OUT_DIR"), "/world_cutout.frag.dksh")),
        include_bytes!(concat!(env!("OUT_DIR"), "/world_blend.frag.dksh")),
        include_bytes!(concat!(env!("OUT_DIR"), "/terrain.frag.dksh")),
        include_bytes!(concat!(env!("OUT_DIR"), "/sky.frag.dksh")),
        include_bytes!(concat!(env!("OUT_DIR"), "/water.frag.dksh")),
        include_bytes!(concat!(env!("OUT_DIR"), "/shadow_cutout.frag.dksh")),
        include_bytes!(concat!(env!("OUT_DIR"), "/post_grade.frag.dksh")),
        include_bytes!(concat!(env!("OUT_DIR"), "/ui.frag.dksh")),
    ];

    pub fn pin_render_thread() {
        const CUR_PROCESS: u32 = 0xFFFF_8001;
        const CUR_THREAD: u32 = 0xFFFF_8000;
        const INFO_CORE_MASK: u32 = 0;
        let mut mask = 0u64;
        let rc = unsafe { svcGetInfo(&mut mask, INFO_CORE_MASK, CUR_PROCESS, 0) };
        if rc != 0 {
            return;
        }
        // Prefer core 2 on real Switch (3 app cores: 0=main, 1=workers, 2=render); use core 3 if Eden exposes it.
        let target = if (mask & (1u64 << 3)) != 0 {
            3
        } else if (mask & (1u64 << 2)) != 0 {
            2
        } else if (mask & (1u64 << 1)) != 0 {
            1
        } else {
            return;
        };
        let _ = unsafe { svcSetThreadCoreMask(CUR_THREAD, target, 1u64 << target) };
    }
}

struct RawDevice {
    #[cfg(target_os = "horizon")]
    ptr: *mut core::ffi::c_void,
    width: u32,
    height: u32,
}

#[cfg(target_os = "horizon")]
unsafe impl Send for RawDevice {}

impl RawDevice {
    #[cfg(target_os = "horizon")]
    fn open(swap_interval: u32) -> Result<Self, String> {
        const STEPS: [&str; 5] = [
            "device",
            "queue",
            "command buffers & rings",
            "descriptors & precompiled shaders",
            "swapchain & render targets",
        ];
        let blobs: Vec<ffi::NvsShaderBlob> = ffi::SHADERS
            .iter()
            .map(|b| ffi::NvsShaderBlob {
                data: b.as_ptr(),
                size: b.len() as u32,
            })
            .collect();
        let (mut w, mut h, mut step) = (0u32, 0u32, 0i32);
        let ptr = unsafe {
            ffi::nvs_renderer_open(
                blobs.as_ptr(),
                blobs.len() as u32,
                swap_interval,
                &mut w,
                &mut h,
                &mut step,
            )
        };
        if ptr.is_null() {
            let name = STEPS.get(step.max(0) as usize).copied().unwrap_or("unknown step");
            return Err(format!("nvs_renderer_open failed at {name} (step {step})"));
        }
        Ok(Self { ptr, width: w, height: h })
    }

    #[cfg(not(target_os = "horizon"))]
    fn open(_swap_interval: u32) -> Result<Self, String> {
        Ok(Self { width: 1280, height: 720 })
    }

    #[cfg(target_os = "horizon")]
    fn submit(&mut self, pkt: &FramePacket) -> (bool, GpuStats) {
        let mesh_uploads: Vec<ffi::NvsMeshUpload> = pkt
            .mesh_uploads
            .iter()
            .map(|u| ffi::NvsMeshUpload {
                mesh_id: u.mesh_id,
                vertex_kind: u.vertex_kind as u32,
                vertex_bytes: u.vertices.len() as u32,
                index_bytes: u.indices.len() as u32,
                index_count: u.index_count,
                index_is_u16: u.index_is_u16 as u32,
                vertices: u.vertices.as_ptr(),
                indices: u.indices.as_ptr(),
            })
            .collect();
        let tex_uploads: Vec<ffi::NvsTexUpload> = pkt
            .tex_uploads
            .iter()
            .map(|u| ffi::NvsTexUpload {
                tex_id: u.tex_id,
                width: u.width,
                height: u.height,
                mip_levels: u.mip_levels,
                format: u.format as u32,
                data_bytes: u.data.len() as u32,
                data: u.data.as_ptr(),
            })
            .collect();
        let rtt_passes: Vec<ffi::NvsRttPass> = pkt
            .rtt_passes
            .iter()
            .map(|rp| ffi::NvsRttPass {
                rtt_slot: rp.rtt_slot,
                width: rp.width,
                height: rp.height,
                clear_color: rp.clear_color,
                vertices: rp.vertices.as_ptr(),
                vertex_count: rp.vertices.len() as u32,
                batches: rp.batches.as_ptr(),
                batch_count: rp.batches.len() as u32,
            })
            .collect();

        let desc = ffi::NvsFrameDesc {
            draw_3d: pkt.draw_3d as u32,
            draw_shadows: pkt.draw_shadows as u32,
            clear_color: pkt.clear_color,
            uniforms: pkt.uniforms,
            post_grade: pkt.post_grade,
            free_meshes: pkt.free_meshes.as_ptr(),
            free_mesh_count: pkt.free_meshes.len() as u32,
            free_textures: pkt.free_textures.as_ptr(),
            free_texture_count: pkt.free_textures.len() as u32,
            mesh_uploads: mesh_uploads.as_ptr(),
            mesh_upload_count: mesh_uploads.len() as u32,
            tex_uploads: tex_uploads.as_ptr(),
            tex_upload_count: tex_uploads.len() as u32,
            draws_gpu: pkt.draws_gpu.as_ptr(),
            draws_gpu_count: pkt.draws_gpu.len() as u32,
            bones: pkt.bones.as_ptr(),
            bone_count: pkt.bones.len() as u32,
            lights: pkt.lights.as_ptr(),
            light_count: pkt.lights.len() as u32,
            cmds: pkt.cmds.as_ptr(),
            cmd_count: pkt.cmds.len() as u32,
            rtt_passes: rtt_passes.as_ptr(),
            rtt_pass_count: rtt_passes.len() as u32,
            ui_vertices: pkt.ui_vertices.as_ptr(),
            ui_vertex_count: pkt.ui_vertices.len() as u32,
            ui_batches: pkt.ui_batches.as_ptr(),
            ui_batch_count: pkt.ui_batches.len() as u32,
        };
        let mut stats = GpuStats::default();
        let slot = unsafe { ffi::nvs_renderer_submit(self.ptr, &desc, &mut stats) };
        (slot >= 0, stats)
    }

    #[cfg(not(target_os = "horizon"))]
    fn submit(&mut self, pkt: &FramePacket) -> (bool, GpuStats) {
        let stats = GpuStats {
            draw_calls: pkt.cmds.len() as u32 + pkt.ui_batches.len() as u32,
            swap_width: self.width,
            swap_height: self.height,
            ..Default::default()
        };
        (true, stats)
    }
}

impl Drop for RawDevice {
    fn drop(&mut self) {
        #[cfg(target_os = "horizon")]
        unsafe {
            ffi::nvs_renderer_close(self.ptr);
        }
    }
}

enum Mode {
    Inline(RawDevice),
    Threaded {
        tx: Option<mpsc::SyncSender<FramePacket>>,
        handle: Option<JoinHandle<()>>,
        report: Arc<Mutex<FrameReport>>,
        alive: Arc<AtomicBool>,
    },
}

/// High-level direct deko3d renderer (supports inline or 1-frame-pipelined Core-2 render thread).
pub struct NativeRenderer {
    pub width: u32,
    pub height: u32,
    pub threaded: bool,
    mode: Mode,
    last_report: FrameReport,
}

impl NativeRenderer {
    pub fn open(swap_interval: u32, threaded: bool) -> Result<Self, String> {
        if !threaded {
            let dev = RawDevice::open(swap_interval)?;
            let (width, height) = (dev.width, dev.height);
            return Ok(Self {
                width,
                height,
                threaded: false,
                mode: Mode::Inline(dev),
                last_report: FrameReport::default(),
            });
        }

        let (init_tx, init_rx) = mpsc::channel::<Result<(u32, u32), String>>();
        // Capacity 1 = 1-frame pipelined (Core 0 simulates N+1 while Core 2 records & submits N).
        let (tx, rx) = mpsc::sync_channel::<FramePacket>(1);
        let report = Arc::new(Mutex::new(FrameReport::default()));
        let report_bg = Arc::clone(&report);
        let alive = Arc::new(AtomicBool::new(true));
        let alive_bg = Arc::clone(&alive);

        let handle = std::thread::Builder::new()
            .name("nvs-render".into())
            .stack_size(1024 * 1024)
            .spawn(move || {
                #[cfg(target_os = "horizon")]
                ffi::pin_render_thread();

                let mut dev = match RawDevice::open(swap_interval) {
                    Ok(d) => {
                        let _ = init_tx.send(Ok((d.width, d.height)));
                        d
                    }
                    Err(e) => {
                        let _ = init_tx.send(Err(e));
                        alive_bg.store(false, Ordering::Release);
                        return;
                    }
                };
                let mut frames = 0u64;
                while let Ok(pkt) = rx.recv() {
                    let t0 = Instant::now();
                    let (_ok, gpu) = dev.submit(&pkt);
                    let record_ms = t0.elapsed().as_secs_f32() * 1e3;
                    frames += 1;
                    if let Ok(mut g) = report_bg.lock() {
                        g.gpu = gpu;
                        g.record_ms = record_ms;
                        g.frames_submitted = frames;
                    }
                }
                alive_bg.store(false, Ordering::Release);
            })
            .map_err(|e| format!("failed spawning nvs-render thread: {e}"))?;

        let (width, height) = init_rx
            .recv_timeout(Duration::from_secs(10))
            .map_err(|_| "nvs-render thread init timed out".to_string())??;

        Ok(Self {
            width,
            height,
            threaded: true,
            mode: Mode::Threaded {
                tx: Some(tx),
                handle: Some(handle),
                report,
                alive,
            },
            last_report: FrameReport::default(),
        })
    }

    pub fn submit(&mut self, pkt: FramePacket) -> bool {
        match &mut self.mode {
            Mode::Inline(dev) => {
                let t0 = Instant::now();
                let (ok, gpu) = dev.submit(&pkt);
                self.last_report.gpu = gpu;
                self.last_report.record_ms = t0.elapsed().as_secs_f32() * 1e3;
                self.last_report.frames_submitted += 1;
                ok
            }
            Mode::Threaded { tx, report, alive, .. } => {
                if !alive.load(Ordering::Acquire) {
                    return false;
                }
                let ok = tx.as_ref().is_some_and(|s| s.send(pkt).is_ok());
                if let Ok(g) = report.lock() {
                    self.last_report = *g;
                }
                ok
            }
        }
    }

    pub fn report(&self) -> FrameReport {
        self.last_report
    }
}

impl Drop for NativeRenderer {
    fn drop(&mut self) {
        if let Mode::Threaded { tx, handle, .. } = &mut self.mode {
            let _ = tx.take();
            if let Some(h) = handle.take() {
                let _ = h.join();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::batch::*;
    use crate::pack::*;

    #[test]
    fn pack_vertices_preserves_attributes_and_bounds() {
        let pos = [[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [0.0, 10.0, 0.0]];
        let nrm = [[0.0, 0.0, 1.0]; 3];
        let uv = [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]];
        let verts = pack_world_vertices(&pos, Some(&nrm), None, Some(&uv), None);
        assert_eq!(verts.len(), 3);
        assert_eq!(verts[0].nrm[2], 32767);
        assert_eq!(verts[1].col, [255, 255, 255, 255]);
        let (c, r) = compute_bounds_sphere(&pos);
        assert!((c[0] - 5.0).abs() < 1e-4 && (c[1] - 5.0).abs() < 1e-4);
        assert!((r - 50.0f32.sqrt()).abs() < 1e-3);
    }

    #[test]
    fn frustum_culls_behind_reverse_z_camera() {
        // Simple reverse-Z perspective projection looking down -Z (near=1, far=100)
        let f = 1.0;
        let near = 1.0;
        let vp = [
            f, 0.0, 0.0, 0.0,
            0.0, f, 0.0, 0.0,
            0.0, 0.0, 0.0, -1.0,
            0.0, 0.0, near, 0.0,
        ];
        let fr = Frustum::from_reverse_z_view_proj(&vp);
        assert!(fr.intersects_sphere([0.0, 0.0, -10.0], 1.0));
        assert!(!fr.intersects_sphere([0.0, 0.0, 10.0], 1.0));
        assert!(!fr.intersects_sphere([50.0, 0.0, -10.0], 1.0));
    }

    #[test]
    fn static_batcher_merges_and_bakes_world_transforms() {
        let v = pack_world_vertices(
            &[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            None,
            None,
            None,
            None,
        );
        let idx = [0u32, 1, 2];
        let mut m2 = IDENTITY_MAT4;
        m2[12] = 100.0;
        let key = BatchKey {
            chunk_x: 0,
            chunk_z: 0,
            pass_kind: PassKind::Opaque,
            tex0: TEX_WHITE,
            tex1: TEX_FLAT_NORMAL,
            tex2: TEX_BLACK,
            cull_mode: CULL_BACK,
            sampler_id: SAMP_WORLD_REPEAT,
            flags: 0,
            alpha_cut_q: 0,
            roughness_q: 128,
            spec_q: 64,
        };
        let built = build_static_batches(
            key,
            &[
                StaticBatchInput { vertices: &v, indices: &idx, model: IDENTITY_MAT4, base_color: [1.0; 4] },
                StaticBatchInput { vertices: &v, indices: &idx, model: m2, base_color: [0.5, 1.0, 1.0, 1.0] },
            ],
        );
        assert_eq!(built.len(), 1);
        assert_eq!(built[0].vertices.len(), 6);
        assert_eq!(built[0].indices, vec![0, 1, 2, 3, 4, 5]);
        assert!((built[0].vertices[3].pos[0] - 100.0).abs() < 1e-4);
        assert_eq!(built[0].vertices[3].col[0], 128);
    }

    #[test]
    fn shadow_ortho_matrix_produces_valid_depth_range() {
        let m = shadow_ortho_matrix([0.0, 0.0, 0.0], [0.0, 0.0, -1.0], [0.0, 1.0, 0.0], 1000.0, 0.0, 1024.0);
        // Point at origin should map near z = 0.5
        let z = m[2] * 0.0 + m[6] * 0.0 + m[10] * 0.0 + m[14];
        assert!(z > 0.4 && z < 0.6, "unexpected shadow z={z}");
    }

    #[test]
    fn threaded_renderer_pipeline_roundtrips_packets() {
        let mut r = NativeRenderer::open(1, true).expect("open stub renderer");
        for _ in 0..5 {
            let mut pkt = FramePacket::default();
            pkt.draw_3d = true;
            assert!(r.submit(pkt));
        }
        drop(r);
    }
}
