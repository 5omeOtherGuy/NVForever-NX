//! The sun heightfield (#2671, stage T0 of `terrain-shadows`): a world-aligned height map
//! of the landscape around the camera, kept up to date as the camera moves, the height
//! source for terrain shadows beyond the sun's cascades. Nothing here draws or binds it: a
//! later stage computes a shadow-height map S(x, y) from it on the GPU
//! ([`shadow_height_reference`] is the CPU reference for that).
//!
//! **Layout** [engineering choice, #2671 plan; game space, as every terrain module here]:
//! - [`SIDE`] × [`SIDE`] texels of [`TEXEL`] world units (512 × 256 = 131,072 units, 32 × 32
//!   cells of `fnv_world::CELL_SIZE` = 4,096). Texel (col, row) covers game x from
//!   `origin.x + col · TEXEL` and game y (north) from `origin.y + row · TEXEL`; row 0 is the
//!   southernmost, as the LAND grid's rows run south to north (`fnv_world::land::Land`).
//!   Bevy world space has x = game x, y = up and z = −game y (`world::bevy_to_game`), so a
//!   Bevy position (bx, by, bz) reads texel ((bx − origin.x) / TEXEL, (−bz − origin.y) /
//!   TEXEL) and compares by with the height there.
//! - Texel edges lie on multiples of [`TEXEL`] and cell edges (a cell is 16 texels), and the
//!   window moves by whole cells, so the map does not swim: it is placed around the
//!   camera's cell (16 cells west and south of it, 15 east and north) and moved only when
//!   the camera is more than [`RECENTRE_CELLS`] cells from its centre cell. On a move the
//!   cells kept are copied to their new place; only the new ones are loaded.
//! - [`HeightGrid`] takes the texel size and side as values (any multiple of the LAND
//!   spacing that divides a cell, any side that is a multiple of the texels per cell), so a
//!   later stage can add a finer inner level beside this one.
//!
//! **Heights** [documented: land.rs, land_surface.rs]: LAND heights, 33 × 33 vertices per
//! cell, 128 units apart (`land::SIDE`, `land::SPACING`), read with `LandParts::HEIGHTS`
//! through the world index as `lodgen.rs` (`GenJob::gather`) reads them. A texel holds the
//! **maximum** of the LAND vertices on its closed square (3 × 3 at 256 units, the edge
//! vertices shared with the neighbours): the stored surface is triangles over those
//! vertices (`land_surface::grid_height_at`), so this is exactly the highest point of the
//! stored surface over the texel, and a ridge one vertex wide is never lost
//! ([`downsample_max`]). No minimum or mean is kept: the shadow-height producer needs the
//! highest occluder per texel; its self-shadowing on slopes comes from the texel's extent,
//! which a second value would not remove (module tests; report to T1).
//!
//! The heights are the **stored** LAND, not the smoothed surface drawn near the camera
//! (#2149): the smoothed surface stays within `Surface::bound` of the stored triangles
//! (`land_surface::DEFAULT_MAX_DEVIATION` = 8 units by default, at most
//! `land_surface::MAX_BOUND` = 16) [documented: land_surface.rs module notes]. A texel's
//! value is at least the stored surface anywhere over it, so it is at least the drawn
//! surface minus that bound: it may sit at most 16 units (8 by default) under a smoothed
//! crest, and above the drawn ground wherever the ground inside the texel is not at its
//! highest point (by up to the relief inside one texel). The distant terrain drawn from the
//! game's own LOD meshes is simplified and may differ from LAND by more [hypothesis].
//!
//! **Validity**: a texel is valid only when its cell's LAND was read and has heights. A cell
//! with no LAND, not loaded yet, or outside the worldspace (no cell record in its grid) is
//! invalid: its heights are [`INVALID_HEIGHT`], far below any terrain, and `valid` is 0, so
//! a reader that forgets the mask sees no occluder rather than a wall at 0 or sea level.
//! Water is not terrain and is not read. Negative cell coordinates are handled with floor
//! division throughout (`fnv_world::cell_of`).
//!
//! **Loading** [engineering choice]: [`LOADER_THREADS`] thread(s) of their own at the lowest
//! priority (as the generated-LOD bakes, `lodgen::Baker`, and for the same reason: Bevy's
//! task pools are shared with pipeline compilation), nearest cells first. The main thread
//! takes at most [`RESULTS_PER_FRAME`] finished cells a frame (each a copy of 256 heights;
//! that bounds the taking of results, not the frame's cost: a recentring copies the grid,
//! a publication copies it and uploads the image, and the shadow producer then dispatches
//! its whole map in one frame) and publishes at most once per [`PUBLISH_INTERVAL_SECS`] while cells keep arriving, and
//! at once when the last pending cell is in. Every request carries a generation, bumped
//! when the worldspace changes: results of an earlier worldspace are dropped, never shown.
//! Fast travel inside a worldspace moves the window; cells left outside it are dropped when
//! their results arrive. Interiors: nothing loaded, nothing kept (the loader stops and the
//! published map is emptied).
//!
//! **Output**: [`SunHeightfield`], a snapshot whose `version` is bumped only when its
//! contents change, whose `generation` is bumped on every emptying (a worldspace change,
//! always; an interior; switched off), so a reader can tell new heights of the same terrain
//! from another world's even when the emptying and the next publication fall in one update,
//! and an `Rg32Float` image of it (R = height, G = 1 valid / 0 invalid),
//! re-uploaded when the version changes. `Rg32Float` is a core sampled format in WebGPU and
//! wgpu (sample type unfilterable float: read with `textureLoad` or a non-filtering sampler)
//! on every backend the game runs on (Vulkan by default, DX12 by `WGPU_BACKEND`; docs/dlss.md)
//! [documented: WebGPU texture format capabilities]. Height and validity in one texel make
//! one load per sample. It is bound to no pipeline yet.
//!
//! Everything is behind [`SunHeightfieldWanted`], false by default; `NVF_PLAY_DEBUG_SUN_HEIGHTFIELD=1`
//! turns it on. While false: no thread, no allocation, nothing per frame beyond the run
//! condition. Each publication logs `sun heightfield: origin (x,z) texel … side … valid …% min
//! … max … version … in … ms` (origin in game x, y; the time is the publication's own cost),
//! followed by the cells still pending and the time since the footprint was placed or moved.

use crate::world::{bevy_to_game, Streamer, WorldData};
use bevy::asset::RenderAssetUsages;
use bevy::image::ImageSampler;
use bevy::math::Affine3A;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use fnv_esm::{LoadOrder, Schema};
use fnv_world::land::{load_land, LandParts, SIDE as LAND_SIDE, SPACING};
use fnv_world::{cell_of, WorldIndex, CELL_SIZE};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

/// World units per texel [engineering choice: two LAND vertex steps, 16 texels a cell].
pub const TEXEL: f32 = 256.0;
/// Texels per side [engineering choice: 32 × 32 cells, 131,072 units across].
pub const SIDE: usize = 512;
/// Finer heightfield resolution under Physical lighting [design]: one LAND vertex step per
/// texel (`128` units, 32 texels/cell) over the same 32 × 32 cell (`131,072`-unit) footprint,
/// halving slope bias and sharpening distant cliff/mesa/building shadow edges.
pub const PHYSICAL_TEXEL: f32 = 128.0;
pub const PHYSICAL_SIDE: usize = 1024;
/// Loader threads under Physical lighting (LAND + cached Level-4 object LOD block rasterization).
pub const PHYSICAL_LOADER_THREADS: usize = 2;
/// The window moves when the camera's cell is more than this many cells from its centre
/// cell (Chebyshev distance) [engineering choice: at least 11 cells, 45,056 units, of map
/// beyond the camera on every side, while a move happens at most every 4 cells].
pub const RECENTRE_CELLS: i32 = 4;
/// Finished cells taken per frame [engineering choice; each is a 256-height copy].
pub const RESULTS_PER_FRAME: usize = 64;
/// While cells keep arriving, a publication at most this often (seconds) [engineering
/// choice; each costs a copy of the map and its image, about 3.3 MB].
pub const PUBLISH_INTERVAL_SECS: f32 = 0.5;
/// Threads reading LAND [engineering choice: one, at the lowest priority].
pub const LOADER_THREADS: usize = 1;
/// Height of an invalid texel: no terrain is anywhere near it, and it is finite, so a
/// march subtracting distances from it stays finite (no infinities in shaders).
pub const INVALID_HEIGHT: f32 = -1.0e30;
/// The published image's format: R height, G validity (1 or 0).
pub const IMAGE_FORMAT: TextureFormat = TextureFormat::Rg32Float;

/// A cell's grid square (game x, y steps of `CELL_SIZE`).
pub type Cell = (i32, i32);

/// Where a cell of the window stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CellState {
    /// Asked for, not answered yet: invalid.
    Pending,
    /// No LAND or no heights there (or outside the worldspace): invalid for good.
    Empty,
    /// Its heights are in.
    Loaded,
}

/// The texel window and its contents (module notes).
pub struct HeightGrid {
    texel: f32,
    side: usize,
    /// LAND vertex steps per texel.
    step: usize,
    /// Texels per cell side.
    per_cell: usize,
    /// Cells per window side.
    cells: usize,
    /// The window's south-west cell; `None` until placed.
    origin_cell: Option<Cell>,
    heights: Vec<f32>,
    valid: Vec<u8>,
    state: Vec<CellState>,
    /// Contents (or the origin) changed since the last [`HeightGrid::mark_published`].
    changed: bool,
}

impl HeightGrid {
    /// A window of `side` × `side` texels of `texel` units. `texel` must be a whole number
    /// of LAND vertex steps that divides a cell; `side` a multiple of the texels per cell.
    pub fn new(texel: f32, side: usize) -> HeightGrid {
        let step = (texel / SPACING).round() as usize;
        assert!(step >= 1 && (step as f32 * SPACING - texel).abs() < 1e-3, "texel {texel} is not a whole number of LAND steps");
        assert_eq!((LAND_SIDE - 1) % step, 0, "texel {texel} does not divide a cell");
        let per_cell = (LAND_SIDE - 1) / step;
        assert_eq!(side % per_cell, 0, "side {side} is not a whole number of cells");
        let cells = side / per_cell;
        HeightGrid {
            texel,
            side,
            step,
            per_cell,
            cells,
            origin_cell: None,
            heights: vec![INVALID_HEIGHT; side * side],
            valid: vec![0; side * side],
            state: vec![CellState::Pending; cells * cells],
            changed: false,
        }
    }

    pub fn texel(&self) -> f32 {
        self.texel
    }

    pub fn side(&self) -> usize {
        self.side
    }

    /// LAND vertex steps per texel (for [`downsample_max`]).
    pub fn step(&self) -> usize {
        self.step
    }

    /// Game x, y of texel (0, 0)'s south-west corner; `None` until placed.
    pub fn origin(&self) -> Option<Vec2> {
        self.origin_cell.map(|(x, y)| Vec2::new(x as f32 * CELL_SIZE, y as f32 * CELL_SIZE))
    }

    /// The cell the window is centred on.
    pub fn centre(&self) -> Option<Cell> {
        let half = (self.cells / 2) as i32;
        self.origin_cell.map(|(x, y)| (x + half, y + half))
    }

    pub fn heights(&self) -> &[f32] {
        &self.heights
    }

    pub fn valid(&self) -> &[u8] {
        &self.valid
    }

    fn slot(&self, cell: Cell) -> Option<usize> {
        self.slot_in(self.origin_cell?, cell)
    }

    /// The slot of `cell` in a window whose south-west cell is `origin`.
    fn slot_in(&self, (ox, oy): Cell, (x, y): Cell) -> Option<usize> {
        let (dx, dy) = (x - ox, y - oy);
        let n = self.cells as i32;
        ((0..n).contains(&dx) && (0..n).contains(&dy)).then(|| (dy * n + dx) as usize)
    }

    fn cell_of_slot(&self, origin: Cell, slot: usize) -> Cell {
        (origin.0 + (slot % self.cells) as i32, origin.1 + (slot / self.cells) as i32)
    }

    /// Index of the first texel of each of the cell's texel rows, south to north.
    fn rows_of_slot(&self, slot: usize) -> impl Iterator<Item = usize> + '_ {
        let (cx, cy) = (slot % self.cells, slot / self.cells);
        (0..self.per_cell).map(move |r| (cy * self.per_cell + r) * self.side + cx * self.per_cell)
    }

    /// The texel holding game position (`x`, `y`), if inside the window.
    #[cfg_attr(not(test), allow(dead_code))] // for the shadow-height producer (#2671 T1)
    pub fn texel_index(&self, x: f32, y: f32) -> Option<usize> {
        let o = self.origin()?;
        let (fx, fy) = (((x - o.x) / self.texel).floor(), ((y - o.y) / self.texel).floor());
        let n = self.side as f32;
        ((0.0..n).contains(&fx) && (0.0..n).contains(&fy)).then(|| fy as usize * self.side + fx as usize)
    }

    /// Follow the camera's cell `at`: place the window around it, or move it there when
    /// `at` is more than [`RECENTRE_CELLS`] cells from the centre. True when it was placed
    /// or moved (new cells are pending).
    pub fn follow(&mut self, at: Cell) -> bool {
        let half = (self.cells / 2) as i32;
        if self.centre().is_some_and(|c| (at.0 - c.0).abs().max((at.1 - c.1).abs()) <= RECENTRE_CELLS) {
            return false;
        }
        self.move_to((at.0 - half, at.1 - half));
        true
    }

    /// Put the window's south-west cell at `origin`, keeping what overlaps.
    fn move_to(&mut self, origin: Cell) {
        let n = self.side * self.side;
        let mut heights = vec![INVALID_HEIGHT; n];
        let mut valid = vec![0u8; n];
        let mut state = vec![CellState::Pending; self.cells * self.cells];
        if let Some(old) = self.origin_cell {
            let per = self.per_cell;
            for (slot, &st) in self.state.iter().enumerate() {
                if st == CellState::Pending {
                    continue;
                }
                let Some(to) = self.slot_in(origin, self.cell_of_slot(old, slot)) else { continue };
                state[to] = st;
                for (from, dst) in self.rows_of_slot(slot).zip(self.rows_of_slot(to)) {
                    heights[dst..dst + per].copy_from_slice(&self.heights[from..from + per]);
                    valid[dst..dst + per].copy_from_slice(&self.valid[from..from + per]);
                }
            }
        }
        self.origin_cell = Some(origin);
        self.heights = heights;
        self.valid = valid;
        self.state = state;
        self.changed = true;
    }

    /// The window's cells not answered yet, nearest the centre first.
    pub fn pending_cells(&self) -> Vec<Cell> {
        let (Some(origin), Some(c)) = (self.origin_cell, self.centre()) else { return Vec::new() };
        let mut out: Vec<Cell> = self.state.iter().enumerate().filter(|(_, &s)| s == CellState::Pending).map(|(i, _)| self.cell_of_slot(origin, i)).collect();
        out.sort_by_key(|&(x, y)| {
            let (dx, dy) = (x - c.0, y - c.1);
            (dx.abs().max(dy.abs()), dx * dx + dy * dy, y, x)
        });
        out
    }

    /// Cells of the window not answered yet.
    pub fn pending(&self) -> usize {
        self.state.iter().filter(|&&s| s == CellState::Pending).count()
    }

    /// Take a cell's answer: its downsampled tile (`per_cell²` heights, rows south to
    /// north), or `None` for no LAND. False (and nothing changes) when the cell is not in
    /// the window or not pending.
    pub fn apply(&mut self, cell: Cell, tile: Option<&[f32]>) -> bool {
        let Some(slot) = self.slot(cell) else { return false };
        if self.state[slot] != CellState::Pending {
            return false;
        }
        let Some(tile) = tile.filter(|t| t.len() == self.per_cell * self.per_cell) else {
            self.state[slot] = CellState::Empty;
            return true;
        };
        let per = self.per_cell;
        let (cx, cy) = (slot % self.cells, slot / self.cells);
        for (r, src) in tile.chunks_exact(per).enumerate() {
            let dst = (cy * per + r) * self.side + cx * per;
            self.heights[dst..dst + per].copy_from_slice(src);
            self.valid[dst..dst + per].fill(1);
        }
        self.state[slot] = CellState::Loaded;
        self.changed = true;
        true
    }

    /// Valid texels, and the lowest and highest valid height (0, 0 when none).
    pub fn stats(&self) -> (usize, f32, f32) {
        let mut n = 0;
        let (mut lo, mut hi) = (f32::INFINITY, f32::NEG_INFINITY);
        for (&h, _) in self.heights.iter().zip(&self.valid).filter(|(_, &v)| v != 0) {
            n += 1;
            lo = lo.min(h);
            hi = hi.max(h);
        }
        if n == 0 {
            (0, 0.0, 0.0)
        } else {
            (n, lo, hi)
        }
    }

    /// Whether contents or origin changed since the last publication.
    pub fn changed(&self) -> bool {
        self.changed
    }

    pub fn mark_published(&mut self) {
        self.changed = false;
    }

    /// Unplace the window: nothing valid, nothing pending, nothing to publish.
    pub fn clear(&mut self) {
        self.origin_cell = None;
        self.heights.fill(INVALID_HEIGHT);
        self.valid.fill(0);
        self.state.fill(CellState::Pending);
        self.changed = false;
    }
}

/// A cell's texels from its LAND heights (`land::SIDE²`, rows south to north): each texel
/// the maximum of the (`step` + 1)² vertices on its closed square (module notes).
pub fn downsample_max(land: &[f32], step: usize) -> Vec<f32> {
    assert_eq!(land.len(), LAND_SIDE * LAND_SIDE);
    let per = (LAND_SIDE - 1) / step;
    let mut out = Vec::with_capacity(per * per);
    for ty in 0..per {
        for tx in 0..per {
            let mut m = f32::NEG_INFINITY;
            for r in ty * step..=(ty + 1) * step {
                for c in tx * step..=(tx + 1) * step {
                    m = m.max(land[r * LAND_SIDE + c]);
                }
            }
            out.push(m);
        }
    }
    out
}

/// One cell asked of the loader.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Request {
    pub generation: u64,
    pub world: u32,
    pub cell: Cell,
}

/// The loader's answer: the cell's texels, `None` for no LAND.
#[derive(Clone, Debug, PartialEq)]
pub struct CellResult {
    pub generation: u64,
    pub cell: Cell,
    pub tile: Option<Vec<f32>>,
}

/// Where LAND heights come from (the records; synthetic grids in tests).
pub trait HeightSource: Send + Sync {
    /// The `land::SIDE²` LAND heights of `cell` in worldspace `world`; `None` when it has
    /// no cell record, no LAND or no heights.
    fn cell_heights(&self, world: u32, cell: Cell) -> Option<Vec<f32>>;

    /// Optional static cliff/mesa/building maximum heights (`per_cell × per_cell`, rows south
    /// to north) rasterized from Level-4 object LOD blocks under Physical lighting [design].
    /// `None` leaves the cell purely `LAND`-driven (display-value mode and synthetic tests).
    fn cell_occluder_tile(&self, _world: u32, _cell: Cell, _per_cell: usize) -> Option<Vec<f32>> {
        None
    }
}

/// Cached metadata for a worldspace's Level-4 object LOD blocks.
#[derive(Clone)]
struct LodWorldMeta {
    /// The LOD world's name (`lod::lod_world_name`).
    name: String,
    /// Its LOD grid origin (`lod::named_grid_origin`).
    origin: Cell,
}

/// The south-west cell of the Level-4 object LOD square holding `cell`, on the LOD grid
/// starting at `origin` (`lod::grid_origin`; not always a multiple of 4: Freeside's is
/// (-10, -8)).
pub fn lod_square_of(cell: Cell, origin: Cell) -> Cell {
    (crate::lod::align(cell.0, origin.0, crate::lod::LEVEL), crate::lod::align(cell.1, origin.1, crate::lod::LEVEL))
}

/// Cell `cell`'s `per_cell × per_cell` tile (rows south to north) out of the rasterised
/// heights of the Level-4 square whose south-west cell is `square` (`block`: `LEVEL ·
/// per_cell` texels a side, rows south to north). `None` when the cell is not in that
/// square or `block` is not that size.
pub fn slice_cell_tile(block: &[f32], square: Cell, cell: Cell, per_cell: usize) -> Option<Vec<f32>> {
    let level = crate::lod::LEVEL as usize;
    let block_side = per_cell * level;
    if block.len() != block_side * block_side {
        return None;
    }
    let dx = usize::try_from(cell.0 - square.0).ok().filter(|&d| d < level)?;
    let dy = usize::try_from(cell.1 - square.1).ok().filter(|&d| d < level)?;
    let mut out = Vec::with_capacity(per_cell * per_cell);
    for r in 0..per_cell {
        let start = (dy * per_cell + r) * block_side + dx * per_cell;
        out.extend_from_slice(&block[start..start + per_cell]);
    }
    Some(out)
}

/// Rasterised Level-4 object LOD squares kept by [`RecordSource`]: at most
/// [`LOD_BLOCK_CACHE_SQUARES`]. The window of 32 × 32 cells touches at most 9 × 9 = 81
/// squares (8 × 8 when it lines up with the LOD grid), so the cap keeps the whole window
/// with room to spare. At Physical lighting's 32 texels a cell a square is 128 × 128 heights
/// (64 KiB), so a full cache holds at most 8 MiB; squares without a block cost only their
/// entry.
pub const LOD_BLOCK_CACHE_SQUARES: usize = 128;

/// A square's key: worldspace, then the square's south-west cell.
type BlockKey = (u32, i32, i32);
/// A square's rasterised heights, `None` where it has no block (or none could be read).
type BlockHeights = Option<Arc<Vec<f32>>>;

/// The cache behind [`RecordSource::cell_occluder_tile`] [engineering choice]: an entry
/// answers only for the texel size it was made at (another is a miss and is made again),
/// and when full, the entry evicted is one of another worldspace if any, otherwise the
/// one farthest (Chebyshev, in cells) from the square being added, so the squares around
/// the camera stay.
#[derive(Default)]
struct BlockCache {
    entries: HashMap<BlockKey, (usize, BlockHeights)>,
}

impl BlockCache {
    /// The square's rasterised heights made at `side` texels a side: `Some(None)` for a
    /// square known to have no block, `None` when not cached at that side.
    pub fn get(&self, key: BlockKey, side: usize) -> Option<BlockHeights> {
        self.entries.get(&key).filter(|(s, _)| *s == side).map(|(_, h)| h.clone())
    }

    /// Keep a square's heights (`None`: no block there), evicting first when full.
    pub fn insert(&mut self, key: BlockKey, side: usize, heights: BlockHeights) {
        if !self.entries.contains_key(&key) && self.entries.len() >= LOD_BLOCK_CACHE_SQUARES {
            let (world, x, y) = key;
            let victim = self
                .entries
                .keys()
                .copied()
                .max_by_key(|&(w, kx, ky)| (w != world, (kx - x).abs().max((ky - y).abs()), kx, ky, w));
            if let Some(victim) = victim {
                self.entries.remove(&victim);
            }
        }
        self.entries.insert(key, (side, heights));
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.entries.len()
    }

    #[cfg(test)]
    fn contains(&self, key: BlockKey) -> bool {
        self.entries.contains_key(&key)
    }
}

fn nif_affine(t: &fnv_nif::scene::Transform) -> Affine3A {
    let m = Mat3::from_cols_array(&t.rotation).transpose();
    Affine3A::from_mat3_translation(m * t.scale, Vec3::from_array(t.translation))
}

/// Rasterize one world-space triangle `(v0, v1, v2)` (game axes: x east, y north, z up) into a
/// top-down max-height grid `out` (`side × side`, `texel` world units per texel, south-west
/// corner at `origin_xy`). Skips vertical/paper-thin cards (trees, fences, lattice billboards)
/// whose horizontal projection or upward normal is tiny so only solid cliffs, mesas, canyons,
/// roofs, and buildings cast heightfield shadows [design].
pub fn rasterize_triangle_max(
    v0: Vec3,
    v1: Vec3,
    v2: Vec3,
    origin_xy: Vec2,
    texel: f32,
    side: usize,
    out: &mut [f32],
) {
    if !v0.is_finite() || !v1.is_finite() || !v2.is_finite() || side == 0 || texel <= 0.0 {
        return;
    }
    let e1 = v1 - v0;
    let e2 = v2 - v0;
    let normal = e1.cross(e2);
    let n_len = normal.length();
    // Twice the signed horizontal (XY) area of the triangle in game units².
    let area2 = normal.z;
    // Skip near-vertical billboards (crossed tree/bush cards, fences) and sub-pixel slivers.
    if n_len <= 1e-4 || area2.abs() < 64.0 || normal.z.abs() < 0.14 * n_len {
        return;
    }
    let inv_texel = 1.0 / texel;
    let max_idx = (side - 1) as i32;

    // Also stamp each finite vertex's own texel so narrow cliff crests/spires are never missed
    // between texel centres.
    for v in [v0, v1, v2] {
        if !(-100_000.0..=100_000.0).contains(&v.z) {
            continue;
        }
        let ix = ((v.x - origin_xy.x) * inv_texel).floor() as i32;
        let iy = ((v.y - origin_xy.y) * inv_texel).floor() as i32;
        if (0..=max_idx).contains(&ix) && (0..=max_idx).contains(&iy) {
            let idx = iy as usize * side + ix as usize;
            if v.z > out[idx] {
                out[idx] = v.z;
            }
        }
    }

    let min_x = v0.x.min(v1.x).min(v2.x);
    let max_x = v0.x.max(v1.x).max(v2.x);
    let min_y = v0.y.min(v1.y).min(v2.y);
    let max_y = v0.y.max(v1.y).max(v2.y);
    let x0 = (((min_x - origin_xy.x) * inv_texel).floor() as i32).clamp(0, max_idx);
    let x1 = (((max_x - origin_xy.x) * inv_texel).floor() as i32).clamp(0, max_idx);
    let y0 = (((min_y - origin_xy.y) * inv_texel).floor() as i32).clamp(0, max_idx);
    let y1 = (((max_y - origin_xy.y) * inv_texel).floor() as i32).clamp(0, max_idx);
    if x0 > x1 || y0 > y1 {
        return;
    }

    // Ensure positive orientation for barycentric inside test.
    let (a, b, c, inv_area2) = if area2 > 0.0 {
        (v0, v1, v2, 1.0 / area2)
    } else {
        (v0, v2, v1, -1.0 / area2)
    };
    let eps = -1e-4 * area2.abs();
    for iy in y0..=y1 {
        let py = origin_xy.y + (iy as f32 + 0.5) * texel;
        let row = iy as usize * side;
        for ix in x0..=x1 {
            let px = origin_xy.x + (ix as f32 + 0.5) * texel;
            let w0 = (b.x - px) * (c.y - py) - (b.y - py) * (c.x - px);
            let w1 = (c.x - px) * (a.y - py) - (c.y - py) * (a.x - px);
            let w2 = (a.x - px) * (b.y - py) - (a.y - py) * (b.x - px);
            if w0 >= eps && w1 >= eps && w2 >= eps {
                let z = (w0 * a.z + w1 * b.z + w2 * c.z) * inv_area2;
                if (-100_000.0..=100_000.0).contains(&z) {
                    let idx = row + ix as usize;
                    if z > out[idx] {
                        out[idx] = z;
                    }
                }
            }
        }
    }
}

/// Parse a Level-4 object LOD block `.nif` and rasterize its solid cliff/mesa/structure
/// triangles into a `side × side` top-down max-height grid (`INVALID_HEIGHT` where empty).
///
/// A shape's vertices go to game space through every node above it, its tree's root
/// included, the same product as `lod.rs` draws blocks with (`PreparedModel::root ∘
/// PreparedShape::transform`, nvf_assets model.rs) for a file with one root. Unlike the
/// model loader, it keeps shapes hidden in the file, editor markers and helper shapes, and
/// gives a shape under a second root its own root's transform rather than the first's.
pub fn rasterize_lod_block_heights(
    bytes: &[u8],
    schema: &fnv_nif::Schema,
    origin_xy: Vec2,
    texel: f32,
    side: usize,
) -> Option<Vec<f32>> {
    let nif = fnv_nif::NifFile::parse(bytes, Some(schema)).ok()?;
    let dec = fnv_nif::scene::Decoded::new(&nif, bytes, schema);
    let objects = fnv_nif::scene::scene_objects(&nif, &dec);
    if objects.is_empty() {
        return None;
    }
    let by_block: HashMap<usize, &fnv_nif::scene::SceneObject> = objects.iter().map(|o| (o.block, o)).collect();
    let mut world_xforms: HashMap<usize, Affine3A> = HashMap::with_capacity(objects.len());
    for o in &objects {
        let mut chain = Vec::new();
        let mut cur = Some(o.block);
        while let Some(b) = cur {
            if let Some(&cached) = world_xforms.get(&b) {
                let mut acc = cached;
                for &node in chain.iter().rev() {
                    if let Some(obj) = by_block.get(&node) {
                        acc *= nif_affine(&obj.transform);
                        world_xforms.insert(node, acc);
                    }
                }
                chain.clear();
                break;
            }
            chain.push(b);
            cur = by_block.get(&b).and_then(|obj| obj.parent);
        }
        if !chain.is_empty() {
            let mut acc = Affine3A::IDENTITY;
            for &node in chain.iter().rev() {
                if let Some(obj) = by_block.get(&node) {
                    acc *= nif_affine(&obj.transform);
                    world_xforms.insert(node, acc);
                }
            }
        }
    }

    let mut grid = vec![INVALID_HEIGHT; side * side];
    let mut any = false;
    // Hidden in the file (flags bit 0, on the shape or a node above it): the drawn model
    // leaves these out (nvf_assets model.rs), so they cast nothing here either.
    let hidden = |mut b: usize| loop {
        if dec.get(b as i32).and_then(|s| s.int("flags")).unwrap_or(0) & 1 != 0 {
            break true;
        }
        match by_block.get(&b).and_then(|obj| obj.parent) {
            Some(parent) => b = parent,
            None => break false,
        }
    };
    for o in &objects {
        if o.is_node || hidden(o.block) {
            continue;
        }
        let Some(shape) = dec.get(o.block as i32) else { continue };
        let Some(data_ref) = shape.int("data") else { continue };
        let Some(data) = dec.get(data_ref as i32) else { continue };
        let mesh = fnv_nif::scene::mesh_data(data);
        if mesh.positions.is_empty() || mesh.triangles.is_empty() {
            continue;
        }
        let xform = world_xforms.get(&o.block).copied().unwrap_or(Affine3A::IDENTITY);
        let verts: Vec<Vec3> = mesh
            .positions
            .iter()
            .map(|&p| xform.transform_point3(Vec3::from_array(p)))
            .collect();
        for [i0, i1, i2] in mesh.triangles {
            let (Some(&v0), Some(&v1), Some(&v2)) = (verts.get(i0 as usize), verts.get(i1 as usize), verts.get(i2 as usize)) else {
                continue;
            };
            rasterize_triangle_max(v0, v1, v2, origin_xy, texel, side, &mut grid);
            any = true;
        }
    }
    any.then_some(grid)
}

/// LAND heights (and under Physical lighting, cached Level-4 object LOD cliff/structure
/// heights) through the world index and VFS.
pub struct RecordSource {
    pub lo: &'static LoadOrder<'static>,
    pub schema: &'static Schema,
    pub index: &'static WorldIndex,
    game: Option<nvf_assets::GameData>,
    lod_worlds: Mutex<HashMap<u32, Option<LodWorldMeta>>>,
    lod_blocks: Mutex<BlockCache>,
}

impl RecordSource {
    fn lod_meta(&self, world: u32) -> Option<LodWorldMeta> {
        let game = self.game.as_ref()?;
        let mut cache = self.lod_worlds.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(cached) = cache.get(&world) {
            return cached.clone();
        }
        let name = crate::lod::lod_world_name(self.index, world);
        let meta = (!name.is_empty()).then(|| {
            let origin = crate::lod::named_grid_origin(game, &name);
            LodWorldMeta { name, origin }
        });
        cache.insert(world, meta.clone());
        meta
    }
}

impl HeightSource for RecordSource {
    fn cell_heights(&self, world: u32, cell: Cell) -> Option<Vec<f32>> {
        let id = self.index.worldspaces.get(&world)?.grid.get(&cell)?;
        let land = self.index.cells.get(id)?.land?;
        load_land(self.lo, self.schema, land, LandParts::HEIGHTS)?.heights
    }

    fn cell_occluder_tile(&self, world: u32, cell: Cell, per_cell: usize) -> Option<Vec<f32>> {
        let game = self.game.as_ref()?;
        let meta = self.lod_meta(world)?;
        let square = lod_square_of(cell, meta.origin);
        let block_side = per_cell * crate::lod::LEVEL as usize;
        let key = (world, square.0, square.1);

        // The lock is taken only to look up and to store, never across the file read and
        // the parse below. Two loader threads asking for cells of the same square at once
        // may both miss and both make it; the second store replaces the first with the same
        // heights, which costs one parse and nothing else [engineering choice].
        let cached = self.lod_blocks.lock().unwrap_or_else(PoisonError::into_inner).get(key, block_side);
        let block_heights = match cached {
            Some(found) => found,
            None => {
                let path = crate::lod::block_path(&meta.name, square.0, square.1);
                let origin_xy = Vec2::new(square.0 as f32 * CELL_SIZE, square.1 as f32 * CELL_SIZE);
                let texel = CELL_SIZE / per_cell as f32;
                let parsed = game
                    .read(&path)
                    .and_then(|bytes| rasterize_lod_block_heights(&bytes, &game.schema, origin_xy, texel, block_side))
                    .map(Arc::new);
                self.lod_blocks.lock().unwrap_or_else(PoisonError::into_inner).insert(key, block_side, parsed.clone());
                parsed
            }
        }?;
        slice_cell_tile(&block_heights, square, cell, per_cell)
    }
}

/// Answer one request (what a loader thread does).
pub fn run_request(source: &dyn HeightSource, step: usize, req: Request) -> CellResult {
    let tile = source.cell_heights(req.world, req.cell).filter(|h| h.len() == LAND_SIDE * LAND_SIDE).map(|h| {
        let mut t = downsample_max(&h, step);
        let per = (LAND_SIDE - 1) / step;
        if let Some(occ) = source.cell_occluder_tile(req.world, req.cell, per) {
            if occ.len() == t.len() {
                for (dst, src) in t.iter_mut().zip(occ) {
                    if src > *dst {
                        *dst = src;
                    }
                }
            }
        }
        t
    });
    CellResult { generation: req.generation, cell: req.cell, tile }
}

/// The grid with the worldspace and generation its requests belong to.
pub struct HeightTracker {
    generation: u64,
    world: Option<u32>,
    pub grid: HeightGrid,
}

impl HeightTracker {
    pub fn new(texel: f32, side: usize) -> HeightTracker {
        HeightTracker { generation: 0, world: None, grid: HeightGrid::new(texel, side) }
    }

    pub fn world(&self) -> Option<u32> {
        self.world
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Start over in worldspace `world`: a new generation, nothing valid or placed; results
    /// of earlier generations are refused from now on.
    pub fn begin(&mut self, world: u32) {
        self.generation += 1;
        self.world = Some(world);
        self.grid.clear();
    }

    /// Follow the camera's cell; when the window was placed or moved, the requests for all
    /// its pending cells, nearest first (they replace the loader's queue).
    pub fn follow(&mut self, at: Cell) -> Option<Vec<Request>> {
        let world = self.world?;
        if !self.grid.follow(at) {
            return None;
        }
        let generation = self.generation;
        Some(self.grid.pending_cells().into_iter().map(|cell| Request { generation, world, cell }).collect())
    }

    /// Take a loader result; false when it is of an earlier generation or no longer wanted.
    pub fn accept(&mut self, r: CellResult) -> bool {
        r.generation == self.generation && self.grid.apply(r.cell, r.tile.as_deref())
    }
}

struct LoaderShared {
    state: Mutex<LoaderQueue>,
    wake: Condvar,
}

#[derive(Default)]
struct LoaderQueue {
    waiting: VecDeque<Request>,
    done: VecDeque<CellResult>,
    closed: bool,
}

/// Threads answering [`Request`]s from a [`HeightSource`], at the lowest priority.
pub struct Loader {
    shared: Arc<LoaderShared>,
}

impl Loader {
    pub fn new(source: Arc<dyn HeightSource>, step: usize, threads: usize) -> Loader {
        let shared = Arc::new(LoaderShared { state: Mutex::new(LoaderQueue::default()), wake: Condvar::new() });
        for i in 0..threads.max(1) {
            let (shared, source) = (shared.clone(), source.clone());
            let spawned = std::thread::Builder::new().name(format!("sun heightfield {i}")).spawn(move || {
                crate::lodgen::lowest_thread_priority();
                while let Some(req) = shared.next() {
                    let result = run_request(source.as_ref(), step, req);
                    shared.queue().done.push_back(result);
                }
            });
            if let Err(e) = spawned {
                warn!("sun heightfield: cannot start a loader thread: {e}");
            }
        }
        Loader { shared }
    }

    /// Make `want` (the first to load first) the waiting requests.
    pub fn schedule(&self, want: Vec<Request>) {
        self.shared.queue().waiting = want.into();
        self.shared.wake.notify_all();
    }

    /// A finished request, if any.
    pub fn try_recv(&self) -> Option<CellResult> {
        self.shared.queue().done.pop_front()
    }
}

impl Drop for Loader {
    fn drop(&mut self) {
        let mut s = self.shared.queue();
        s.closed = true;
        s.waiting.clear();
        drop(s);
        self.shared.wake.notify_all();
    }
}

impl LoaderShared {
    /// The queue, also after a thread panicked while holding it: the queue is two lists and
    /// a flag, each left whole by any one statement, so a poisoned lock is taken over instead
    /// of panicking every other loader thread and the main thread's `schedule`/`try_recv`.
    fn queue(&self) -> MutexGuard<'_, LoaderQueue> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The next request, waiting for one; `None` once the loader is dropped.
    fn next(&self) -> Option<Request> {
        let mut s = self.queue();
        loop {
            if s.closed {
                return None;
            }
            if let Some(r) = s.waiting.pop_front() {
                return Some(r);
            }
            s = self.wake.wait(s).unwrap_or_else(PoisonError::into_inner);
        }
    }
}

/// Whether the sun heightfield is built. Off by default; the `terrain-shadows` settings row
/// turns it on (terrain_shadows.rs `follow_wanted`), as does `NVF_PLAY_DEBUG_SUN_HEIGHTFIELD=1`.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SunHeightfieldWanted(pub bool);

/// The last published heightfield (module notes). Empty (no heights, no image) while off,
/// indoors, and between a worldspace change and its first publication.
#[derive(Resource, Default)]
pub struct SunHeightfield {
    /// `side²` heights (world units), rows south to north; [`INVALID_HEIGHT`] where invalid.
    pub heights: Vec<f32>,
    /// `side²`, 1 where the height is terrain, 0 where unknown.
    pub valid: Vec<u8>,
    /// Game x, y of texel (0, 0)'s south-west corner (Bevy x, −z).
    pub origin: Vec2,
    /// World units per texel.
    pub texel: f32,
    /// Texels per side (0 while empty).
    pub side: usize,
    /// Bumped whenever the contents (or origin) change, emptying included.
    pub version: u64,
    /// The discontinuity generation: bumped on every emptying ([`SunHeightfield::clear`]: a
    /// worldspace change, always, even with nothing published; an interior; switched off),
    /// never by a publication. Heights of two generations are not the same terrain:
    /// whatever was computed from an earlier one is dropped (terrain_shadows.rs, review of
    /// f8d532cca finding 2). Not the loader's [`HeightTracker::generation`], which restarts
    /// with every new loader; this one only grows.
    pub generation: u64,
    /// Lowest and highest valid height (0, 0 when none is valid).
    pub min: f32,
    pub max: f32,
    pub valid_texels: usize,
    /// The same as an [`IMAGE_FORMAT`] image, `side` × `side`, row 0 the southernmost;
    /// uploaded again on every new version. Bevy's `GpuImage` preparation (engine/vendor
    /// bevy_render `texture/gpu_image.rs`) writes a version of the same size and usage into
    /// the existing texture and keeps its view, so a version is not a new texture: whatever
    /// binds it reads the new contents through the same view, with nothing to rebuild.
    pub image: Option<Handle<Image>>,
}

impl SunHeightfield {
    pub fn is_empty(&self) -> bool {
        self.heights.is_empty()
    }

    /// The valid height at game (`x`, `y`), if any.
    #[cfg_attr(not(test), allow(dead_code))] // for the shadow-height producer (#2671 T1)
    pub fn height_at(&self, x: f32, y: f32) -> Option<f32> {
        if self.is_empty() {
            return None;
        }
        let (fx, fy) = (((x - self.origin.x) / self.texel).floor(), ((y - self.origin.y) / self.texel).floor());
        let n = self.side as f32;
        if !(0.0..n).contains(&fx) || !(0.0..n).contains(&fy) {
            return None;
        }
        let i = fy as usize * self.side + fx as usize;
        (self.valid[i] != 0).then(|| self.heights[i])
    }

    /// Empty it (worldspace change, interior, switched off): a new version and a new
    /// generation, image dropped.
    fn clear(&mut self) {
        let (version, generation) = (self.version + 1, self.generation + 1);
        *self = SunHeightfield { version, generation, ..default() };
    }
}

/// Texel size, texels per side and loader threads: Physical lighting's finer grid, or the
/// display-value one.
fn grid_layout(physical: bool) -> (f32, usize, usize) {
    if physical {
        (PHYSICAL_TEXEL, PHYSICAL_SIDE, PHYSICAL_LOADER_THREADS)
    } else {
        (TEXEL, SIDE, LOADER_THREADS)
    }
}

/// What runs while wanted outdoors.
struct Work {
    tracker: HeightTracker,
    loader: Loader,
    /// Address of the world index the loader reads (a new one restarts it).
    index: usize,
    /// When the footprint was placed or last moved (for the log).
    placed: Instant,
    last_publish: Option<Instant>,
}

impl Work {
    fn new(world: &WorldData, game: Option<nvf_assets::GameData>) -> Work {
        let physical = nvf_assets::authored::physical_pbr();
        let (texel, side, threads) = grid_layout(physical);
        let tracker = HeightTracker::new(texel, side);
        let source = Arc::new(RecordSource {
            lo: world.lo,
            schema: world.schema,
            index: world.index,
            game: if physical { game } else { None },
            lod_worlds: Mutex::new(HashMap::new()),
            lod_blocks: Mutex::new(BlockCache::default()),
        });
        let loader = Loader::new(source, tracker.grid.step(), threads);
        Work { tracker, loader, index: world.index as *const WorldIndex as usize, placed: Instant::now(), last_publish: None }
    }
}

#[derive(Resource, Default)]
pub(crate) struct HeightWork(Option<Work>);

pub struct SunHeightfieldPlugin;

impl Plugin for SunHeightfieldPlugin {
    fn build(&self, app: &mut App) {
        if nvf_play::dialogue::debug_switch(std::env::var("NVF_PLAY_DEBUG_SUN_HEIGHTFIELD").ok().as_deref()) {
            app.insert_resource(SunHeightfieldWanted(true));
        } else {
            app.init_resource::<SunHeightfieldWanted>();
        }
        app.init_resource::<SunHeightfield>().init_resource::<HeightWork>().add_systems(
            Update,
            (stop_heightfield.run_if(|w: Res<SunHeightfieldWanted>| w.is_changed() && !w.0), update_heightfield.run_if(|w: Res<SunHeightfieldWanted>| w.0))
                .chain()
                .after(crate::world::stream),
        );
    }
}

/// Switched off: stop the loader, free everything.
pub(crate) fn stop_heightfield(mut work: ResMut<HeightWork>, mut field: ResMut<SunHeightfield>) {
    if work.0.take().is_some() || !field.is_empty() {
        field.clear();
        info!("sun heightfield: off");
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn update_heightfield(
    world: Option<Res<WorldData>>,
    game: Option<Res<nvf_assets::GameData>>,
    streamer: Option<Res<Streamer>>,
    camera: Query<&GlobalTransform, crate::fly::WorldCamera>,
    mut work: ResMut<HeightWork>,
    mut field: ResMut<SunHeightfield>,
    mut images: ResMut<Assets<Image>>,
) {
    let (Some(world), Some(streamer)) = (world, streamer) else { return };
    if streamer.interior.is_some() {
        if work.0.take().is_some() || !field.is_empty() {
            field.clear();
            info!("sun heightfield: interior, nothing kept");
        }
        return;
    }
    let index = world.index as *const WorldIndex as usize;
    if work.0.as_ref().is_none_or(|w| w.index != index) {
        work.0 = Some(Work::new(&world, game.as_deref().cloned()));
    }
    let Some(w) = work.0.as_mut() else { return };
    if w.tracker.world() != Some(world.world) {
        w.tracker.begin(world.world);
        w.loader.schedule(Vec::new());
        w.last_publish = None;
        // Always, even when nothing was published: the new generation tells the shadow
        // producer that whatever it holds or computes was of another worldspace, and this
        // same update can publish the new world's first heights before it runs.
        field.clear();
        info!("sun heightfield: worldspace {:08X}, generation {}", world.world, w.tracker.generation());
    }
    let at = streamer.arrival.or_else(|| {
        camera.single().ok().map(|cam| {
            let g = bevy_to_game(cam.translation());
            cell_of(g.x, g.y)
        })
    });
    if let Some(requests) = at.and_then(|at| w.tracker.follow(at)) {
        w.placed = Instant::now();
        w.loader.schedule(requests);
    }
    for _ in 0..RESULTS_PER_FRAME {
        let Some(r) = w.loader.try_recv() else { break };
        w.tracker.accept(r);
    }
    let pending = w.tracker.grid.pending();
    let due = pending == 0 || w.last_publish.is_none_or(|t| t.elapsed().as_secs_f32() >= PUBLISH_INTERVAL_SECS);
    if w.tracker.grid.changed() && due {
        publish(w, pending, &mut field, &mut images);
    }
}

/// Copy the grid into [`SunHeightfield`] and its image, and log it.
fn publish(w: &mut Work, pending: usize, field: &mut SunHeightfield, images: &mut Assets<Image>) {
    let started = Instant::now();
    let g = &mut w.tracker.grid;
    let Some(origin) = g.origin() else { return };
    let (valid_texels, min, max) = g.stats();
    field.heights.clear();
    field.heights.extend_from_slice(g.heights());
    field.valid.clear();
    field.valid.extend_from_slice(g.valid());
    field.origin = origin;
    field.texel = g.texel();
    field.side = g.side();
    field.min = min;
    field.max = max;
    field.valid_texels = valid_texels;
    field.version += 1;
    let (bytes, mips) = image_bytes_with_mips(&field.heights, &field.valid, field.side);
    // Replace the asset handle so Bevy uploads the full max-height mip pyramid cleanly via
    // `create_texture_with_data` (reusing an existing COPY_DST GpuImage only writes mip 0).
    field.image = Some(images.add(heightfield_image(bytes, field.side, mips)));
    g.mark_published();
    w.last_publish = Some(Instant::now());
    let percent = 100.0 * field.valid_texels as f32 / (field.side * field.side) as f32;
    info!(
        "sun heightfield: origin ({:.0},{:.0}) texel {} side {} valid {:.1}% min {:.0} max {:.0} version {} in {:.2} ms; {} cells pending, {:.0} ms since the footprint was placed",
        field.origin.x,
        field.origin.y,
        field.texel,
        field.side,
        percent,
        field.min,
        field.max,
        field.version,
        started.elapsed().as_secs_f64() * 1000.0,
        pending,
        w.placed.elapsed().as_secs_f64() * 1000.0
    );
}

/// Maximum exact power-of-two mip index for a `side x side` heightfield (`side >> max_mip` is exact).
/// For 512 this is 9 (10 mip levels: 512..=1); for 96 this is 5 (6 mip levels: 96..=3).
pub fn max_mip_level(side: usize) -> u32 {
    if side == 0 { 0 } else { side.trailing_zeros() }
}

/// Build the Tevs 2008 maximum-height mip pyramid on the CPU: each level `m` stores
/// `(max_valid_height, any_valid)` over the `2^m x 2^m` footprint in `heights` [documented:
/// Tevs, Ihrke & Seidel, "Maximum Mipmaps for Fast, Accurate, and Scalable Dynamic Height Field
/// Rendering", I3D 2008].
pub fn build_max_mip_pyramid(heights: &[f32], valid: &[u8], side: usize) -> Vec<(usize, Vec<f32>, Vec<u8>)> {
    let levels = max_mip_level(side) as usize + 1;
    let mut pyramid = Vec::with_capacity(levels);
    pyramid.push((side, heights.to_vec(), valid.to_vec()));
    for _ in 1..levels {
        let (prev_side, prev_h, prev_v) = pyramid.last().unwrap();
        let next_side = prev_side / 2;
        let mut next_h = vec![INVALID_HEIGHT; next_side * next_side];
        let mut next_v = vec![0u8; next_side * next_side];
        for y in 0..next_side {
            let sy = y * 2;
            for x in 0..next_side {
                let sx = x * 2;
                let mut best = INVALID_HEIGHT;
                let mut any = 0u8;
                for dy in 0..2 {
                    let row = (sy + dy) * prev_side;
                    for dx in 0..2 {
                        let idx = row + sx + dx;
                        if prev_v[idx] != 0 {
                            if any == 0 || prev_h[idx] > best {
                                best = prev_h[idx];
                            }
                            any = 1;
                        }
                    }
                }
                let dst = y * next_side + x;
                next_h[dst] = best;
                next_v[dst] = any;
            }
        }
        pyramid.push((next_side, next_h, next_v));
    }
    pyramid
}

/// The [`IMAGE_FORMAT`] texels with full Tevs 2008 max-height mip chain packed in LayerMajor order.
pub fn image_bytes_with_mips(heights: &[f32], valid: &[u8], side: usize) -> (Vec<u8>, u32) {
    let pyramid = build_max_mip_pyramid(heights, valid, side);
    let total_texels: usize = pyramid.iter().map(|(_, h, _)| h.len()).sum();
    let mut out = Vec::with_capacity(total_texels * 8);
    for (_, h_lvl, v_lvl) in &pyramid {
        for (&h, &v) in h_lvl.iter().zip(v_lvl) {
            out.extend_from_slice(&h.to_le_bytes());
            out.extend_from_slice(&(if v != 0 { 1.0f32 } else { 0.0 }).to_le_bytes());
        }
    }
    (out, pyramid.len() as u32)
}

/// The [`IMAGE_FORMAT`] texels: height, then 1.0 valid / 0.0 invalid, little-endian.
#[cfg_attr(not(test), allow(dead_code))]
pub fn image_bytes(heights: &[f32], valid: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(heights.len() * 8);
    for (&h, &v) in heights.iter().zip(valid) {
        out.extend_from_slice(&h.to_le_bytes());
        out.extend_from_slice(&(if v != 0 { 1.0f32 } else { 0.0 }).to_le_bytes());
    }
    out
}

fn heightfield_image(bytes: Vec<u8>, side: usize, mips: u32) -> Image {
    let mut image = Image {
        data: Some(bytes),
        texture_descriptor: bevy::render::render_resource::TextureDescriptor {
            label: Some("nvf_sun_heightfield"),
            size: Extent3d { width: side as u32, height: side as u32, depth_or_array_layers: 1 },
            mip_level_count: mips.max(1),
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: IMAGE_FORMAT,
            usage: bevy::render::render_resource::TextureUsages::TEXTURE_BINDING
                | bevy::render::render_resource::TextureUsages::COPY_DST,
            view_formats: &[],
        },
        sampler: ImageSampler::nearest(),
        asset_usage: RenderAssetUsages::RENDER_WORLD,
        ..default()
    };
    image.data_order = bevy::render::render_resource::TextureDataOrder::LayerMajor;
    image
}

/// CPU reference for the shadow-height producer (T1): for every texel centre p,
/// S(p) = max over t > 0 of [H(p + t·d) − t·tan(e)], where `light_dir` points towards
/// the light (game space: x east, y north, z up), d is its horizontal direction and e its
/// elevation. H is the texel's height, constant over its square, so along the ray the
/// maximum over a texel is where the ray enters it: the march visits every texel the ray
/// crosses (a grid traversal, a texel touched at a corner included) and is exact for that
/// H. The receiver's own texel is left out (its maximum includes the receiver's own ground,
/// so it would shadow every slope; T1 must make the same choice or bias for it). Invalid
/// texels cast nothing; no occluder (or the light at or below the horizon, or straight
/// overhead) gives [`INVALID_HEIGHT`]. A receiver at height z is shadowed when z < S
/// ([`shadowed`]).
#[cfg_attr(not(test), allow(dead_code))] // the reference T1's GPU producer is tested against
pub fn shadow_height_reference(heights: &[f32], valid: &[u8], side: usize, texel: f32, light_dir: Vec3) -> Vec<f32> {
    assert_eq!(heights.len(), side * side);
    assert_eq!(valid.len(), side * side);
    let mut out = vec![INVALID_HEIGHT; side * side];
    let flat = light_dir.truncate();
    let horizontal = flat.length();
    if light_dir.z <= 0.0 || horizontal <= 1e-6 {
        return out;
    }
    let dir = flat / horizontal;
    let rise = light_dir.z / horizontal * texel;
    let Some(top) = heights.iter().zip(valid).filter(|(_, &v)| v != 0).map(|(&h, _)| h).reduce(f32::max) else { return out };
    for (i, s) in out.iter_mut().enumerate() {
        *s = march(heights, valid, side, (i % side, i / side), dir, rise, top);
    }
    out
}

/// One receiver texel's S: `rise` is the height lost per texel of horizontal distance.
fn march(heights: &[f32], valid: &[u8], side: usize, (col, row): (usize, usize), dir: Vec2, rise: f32, top: f32) -> f32 {
    let axis = |d: f32| -> (i64, f32) {
        if d == 0.0 {
            (0, f32::INFINITY)
        } else {
            (if d > 0.0 { 1 } else { -1 }, 1.0 / d.abs())
        }
    };
    let ((step_x, delta_x), (step_y, delta_y)) = (axis(dir.x), axis(dir.y));
    // From the texel centre the first edge on each axis is half a texel away.
    let (mut next_x, mut next_y) = (0.5 * delta_x, 0.5 * delta_y);
    let (mut x, mut y) = (col as i64, row as i64);
    let n = side as i64;
    let mut best = INVALID_HEIGHT;
    loop {
        let t = if next_x < next_y {
            x += step_x;
            let t = next_x;
            next_x += delta_x;
            t
        } else {
            y += step_y;
            let t = next_y;
            next_y += delta_y;
            t
        };
        if x < 0 || y < 0 || x >= n || y >= n {
            break;
        }
        let fall = t * rise;
        if top - fall <= best {
            break;
        }
        let i = (y * n + x) as usize;
        if valid[i] != 0 {
            best = best.max(heights[i] - fall);
        }
    }
    best
}

/// Whether a receiver at height `z` lies in the shadow of shadow height `s`.
#[cfg_attr(not(test), allow(dead_code))] // the reference T1's GPU producer is tested against
pub fn shadowed(z: f32, s: f32) -> bool {
    z < s
}

#[cfg(test)]
mod tests {
    use super::*;

    /// LAND grids from a function of world and cell (flat at its value; `None`: no LAND).
    struct Synthetic(fn(u32, Cell) -> Option<f32>);

    impl HeightSource for Synthetic {
        fn cell_heights(&self, world: u32, cell: Cell) -> Option<Vec<f32>> {
            (self.0)(world, cell).map(|h| vec![h; LAND_SIDE * LAND_SIDE])
        }
    }

    fn per_cell() -> usize {
        (CELL_SIZE / TEXEL) as usize
    }

    /// Index of texel (`tx`, `ty`) of the cell `slot` cells east and north of the origin.
    fn texel_of(cell: (usize, usize), (tx, ty): (usize, usize)) -> usize {
        (cell.1 * per_cell() + ty) * SIDE + cell.0 * per_cell() + tx
    }

    #[test]
    fn height_tiles_negative_coordinates() {
        let mut g = HeightGrid::new(TEXEL, SIDE);
        assert!(g.follow((-3, -2)));
        assert_eq!(g.centre(), Some((-3, -2)));
        assert_eq!(g.origin(), Some(Vec2::new(-19.0 * CELL_SIZE, -18.0 * CELL_SIZE)));
        let tile: Vec<f32> = (0..256).map(|i| -500.0 + i as f32).collect();
        assert!(g.apply((-1, -1), Some(&tile)));
        // Cell (-1, -1) is 18 cells east and 17 north of (-19, -18).
        let last = g.texel_index(-1.0, -1.0).unwrap();
        assert_eq!(last, texel_of((18, 17), (15, 15)));
        assert_eq!((g.heights()[last], g.valid()[last]), (tile[255], 1));
        let first = g.texel_index(-CELL_SIZE, -CELL_SIZE).unwrap();
        assert_eq!(first, texel_of((18, 17), (0, 0)));
        assert_eq!(g.heights()[first], tile[0]);
        // Texel (3, 2) of the cell: rows run south to north.
        let i = g.texel_index(-CELL_SIZE + 3.5 * TEXEL, -CELL_SIZE + 2.5 * TEXEL).unwrap();
        assert_eq!(g.heights()[i], tile[2 * 16 + 3]);
        // Game (0, 0) is in cell (0, 0), not loaded.
        let origin = g.texel_index(0.0, 0.0).unwrap();
        assert_eq!(origin, texel_of((19, 18), (0, 0)));
        assert_eq!(g.valid()[origin], 0);
        // The window's edges: its south-west corner is in, one unit west of it is not.
        assert_eq!(g.texel_index(-19.0 * CELL_SIZE, -18.0 * CELL_SIZE), Some(0));
        assert_eq!(g.texel_index(-19.0 * CELL_SIZE - 1.0, 0.0), None);
        assert_eq!(g.texel_index(13.0 * CELL_SIZE, 0.0), None);
        assert!(!g.apply((13, 0), Some(&tile)), "outside the window");
    }

    #[test]
    fn height_missing_is_invalid() {
        let src = Synthetic(|_, c| match c {
            (0, 0) => None,
            (1, 0) => Some(0.0),
            _ => Some(50.0),
        });
        let mut t = HeightTracker::new(TEXEL, SIDE);
        t.begin(7);
        let reqs = t.follow((0, 0)).unwrap();
        assert_eq!(reqs.len(), 32 * 32);
        assert_eq!(reqs[0].cell, (0, 0), "nearest first");
        for r in reqs.iter().filter(|r| r.cell == (0, 0) || r.cell == (1, 0)) {
            assert!(t.accept(run_request(&src, t.grid.step(), *r)));
        }
        let g = &t.grid;
        // (0, 0) has no LAND, (2, 0) is not answered: invalid, never height 0.
        for cell in [(16, 16), (18, 16)] {
            for ty in 0..16 {
                for tx in 0..16 {
                    let i = texel_of(cell, (tx, ty));
                    assert_eq!((g.valid()[i], g.heights()[i]), (0, INVALID_HEIGHT));
                }
            }
        }
        // (1, 0) is land at height 0, which is valid.
        let i = texel_of((17, 16), (5, 5));
        assert_eq!((g.valid()[i], g.heights()[i]), (1, 0.0));
        assert_eq!(g.stats(), (256, 0.0, 0.0));
        assert_eq!(g.pending(), 32 * 32 - 2);
        // A cell with no LAND is answered for good, not asked again.
        assert!(!g.pending_cells().contains(&(0, 0)));
        // Image texels carry the mask.
        let bytes = image_bytes(g.heights(), g.valid());
        let at = |i: usize| f32::from_le_bytes(bytes[i * 8 + 4..i * 8 + 8].try_into().unwrap());
        assert_eq!((at(texel_of((16, 16), (0, 0))), at(texel_of((17, 16), (0, 0)))), (0.0, 1.0));
    }

    #[test]
    fn height_world_switch_discards_old_jobs() {
        let src = Synthetic(|w, _| Some(if w == 1 { 100.0 } else { 200.0 }));
        let mut t = HeightTracker::new(TEXEL, SIDE);
        t.begin(1);
        let reqs = t.follow((0, 0)).unwrap();
        let step = t.grid.step();
        let old: Vec<CellResult> = reqs.iter().take(10).map(|r| run_request(&src, step, *r)).collect();
        t.begin(2);
        assert_eq!(t.grid.origin(), None);
        assert!(!t.grid.changed(), "nothing to publish until the new world loads");
        let reqs = t.follow((0, 0)).unwrap();
        assert!(reqs.iter().all(|r| r.world == 2 && r.generation == t.generation()));
        for r in old {
            assert!(!t.accept(r), "a result of the earlier worldspace is dropped");
        }
        assert_eq!(t.grid.stats().0, 0);
        for r in reqs.iter().take(10) {
            assert!(t.accept(run_request(&src, step, *r)));
        }
        assert_eq!(t.grid.stats(), (10 * 256, 200.0, 200.0));
    }

    #[test]
    fn height_downsample_keeps_ridge() {
        let mut land = vec![0.0f32; LAND_SIDE * LAND_SIDE];
        // A ridge one vertex wide inside texel column 2 (vertices 4..=6) ...
        for r in 0..LAND_SIDE {
            land[r * LAND_SIDE + 5] = 900.0;
        }
        // ... and one on vertex row 20, the edge between texel rows 9 and 10.
        for c in 0..LAND_SIDE {
            land[20 * LAND_SIDE + c] = 700.0;
        }
        let t = downsample_max(&land, 2);
        assert_eq!(t.len(), 256);
        for ty in 0..16 {
            for tx in 0..16 {
                let want = if tx == 2 {
                    900.0
                } else if ty == 9 || ty == 10 {
                    700.0
                } else {
                    0.0
                };
                assert_eq!(t[ty * 16 + tx], want, "texel ({tx}, {ty})");
            }
        }
        // At 128 units (one step) the ridge column stays one texel wide: texels 4 and 5
        // share vertex 5.
        let fine = downsample_max(&land, 1);
        assert_eq!((fine[3], fine[4], fine[5], fine[6]), (0.0, 900.0, 900.0, 0.0));
    }

    #[test]
    fn height_recentre_shifts_not_reloads() {
        let src = Synthetic(|_, (x, y)| Some(10.0 * x as f32 + y as f32));
        let mut t = HeightTracker::new(TEXEL, SIDE);
        t.begin(1);
        let step = t.grid.step();
        for r in t.follow((0, 0)).unwrap() {
            assert!(t.accept(run_request(&src, step, r)));
        }
        assert_eq!(t.grid.pending(), 0);
        t.grid.mark_published();
        // Within RECENTRE_CELLS of the centre: no move.
        assert!(t.follow((4, 0)).is_none());
        assert!(t.follow((-4, 4)).is_none());
        assert!(!t.grid.changed());
        // Five cells east: the window moves five cells; only the new column strip loads.
        let reqs = t.follow((5, 0)).unwrap();
        assert!(t.grid.changed());
        assert_eq!(t.grid.origin(), Some(Vec2::new(-11.0 * CELL_SIZE, -16.0 * CELL_SIZE)));
        assert_eq!(reqs.len(), 5 * 32);
        assert!(reqs.iter().all(|r| (16..=20).contains(&r.cell.0) && (-16..=15).contains(&r.cell.1)));
        // The cells kept carry their heights at their new place.
        for (x, y) in [(-11, -16), (0, 0), (15, 15), (-3, 7)] {
            let p = Vec2::new(x as f32 * CELL_SIZE + 100.0, y as f32 * CELL_SIZE + 3000.0);
            let i = t.grid.texel_index(p.x, p.y).unwrap();
            assert_eq!((t.grid.valid()[i], t.grid.heights()[i]), (1, 10.0 * x as f32 + y as f32), "cell ({x}, {y})");
        }
        // The new strip is invalid until loaded.
        let i = t.grid.texel_index(16.0 * CELL_SIZE + 1.0, 0.0).unwrap();
        assert_eq!(t.grid.valid()[i], 0);
        assert_eq!(t.grid.stats().0, 27 * 32 * 256);
    }

    #[test]
    fn height_loader_threads_return_every_request() {
        let src: Arc<dyn HeightSource> = Arc::new(Synthetic(|_, (x, _)| (x != 3).then_some(5.0)));
        let loader = Loader::new(src, 2, 1);
        let reqs: Vec<Request> = (0..8).map(|x| Request { generation: 4, world: 1, cell: (x, -1) }).collect();
        loader.schedule(reqs);
        let mut got = Vec::new();
        let deadline = Instant::now() + std::time::Duration::from_secs(20);
        while got.len() < 8 && Instant::now() < deadline {
            match loader.try_recv() {
                Some(r) => got.push(r),
                None => std::thread::yield_now(),
            }
        }
        assert_eq!(got.len(), 8);
        assert!(got.iter().all(|r| r.generation == 4 && r.tile.is_some() == (r.cell.0 != 3)));
    }

    /// `side` × `side` texels at height 0 with a ridge column `col` of height `h`.
    fn ridge(side: usize, col: usize, h: f32) -> (Vec<f32>, Vec<u8>) {
        let heights = (0..side * side).map(|i| if i % side == col { h } else { 0.0 }).collect();
        (heights, vec![1; side * side])
    }

    #[test]
    fn ridge_shadow_matches_analytic() {
        // Sun in the west, tan(elevation) = 0.25: a 500-unit ridge shades 2,000 units east of it.
        let (side, col, h, tan_e) = (64, 20, 500.0f32, 0.25f32);
        let (heights, valid) = ridge(side, col, h);
        let s = shadow_height_reference(&heights, &valid, side, TEXEL, Vec3::new(-1.0, 0.0, tan_e));
        let reach = h / tan_e;
        let ground = -0.5 * TEXEL * tan_e; // the flat texel next door, entered half a texel away
        for row in [0, 10, side - 1] {
            for i in 0..side {
                let got = s[row * side + i];
                let want = if i == 0 {
                    INVALID_HEIGHT // nothing west of the map's first column
                } else if i <= col {
                    ground
                } else {
                    // The ray enters the ridge texel at its east edge.
                    let d = (i as f32 - col as f32 - 0.5) * TEXEL;
                    (h - d * tan_e).max(ground)
                };
                assert!((got - want).abs() < 1e-2, "column {i}: {got} against {want}");
                let d = (i as f32 - col as f32 - 0.5) * TEXEL;
                assert_eq!(shadowed(0.0, got), i > col && d < reach, "column {i}");
            }
        }
        // Columns 21..=28 are shaded (d = 128 … 1,920 < 2,000), 29 (2,176) is not.
        assert!(shadowed(0.0, s[10 * side + 28]) && !shadowed(0.0, s[10 * side + 29]));
    }

    #[test]
    fn peak_shadow_on_the_diagonal() {
        // A one-texel peak, the sun to the south-west: the ray from each texel on the
        // diagonal passes through texel corners and enters the peak at its north-east corner.
        let (side, peak, h, tan_e) = (48usize, 10usize, 1000.0f32, 0.2f32);
        let mut heights = vec![0.0; side * side];
        heights[peak * side + peak] = h;
        let valid = vec![1; side * side];
        let dir = Vec3::new(-1.0, -1.0, 0.0).normalize() + Vec3::Z * tan_e;
        let s = shadow_height_reference(&heights, &valid, side, TEXEL, dir);
        // The ground next door is entered at the first corner, half a diagonal away.
        let ground = -0.5 * std::f32::consts::SQRT_2 * TEXEL * tan_e;
        let mut shaded = 0;
        for k in 1..20 {
            let i = (peak + k) * side + peak + k;
            let d = (k as f32 - 0.5) * std::f32::consts::SQRT_2 * TEXEL;
            let want = (h - d * tan_e).max(ground);
            assert!((s[i] - want).abs() < 0.05, "k {k}: {} against {want}", s[i]);
            shaded += usize::from(shadowed(0.0, s[i]));
        }
        // 1,000 / 0.2 = 5,000 units: k = 14 (4,887) is shaded, k = 15 (5,250) is not.
        assert_eq!(shaded, 14);
    }

    #[test]
    fn raised_receiver_above_shadow() {
        let (side, col, h, tan_e) = (64, 20, 500.0f32, 0.25f32);
        let (heights, valid) = ridge(side, col, h);
        let s = shadow_height_reference(&heights, &valid, side, TEXEL, Vec3::new(-1.0, 0.0, tan_e));
        // Four columns east of the ridge: S = 500 − 3.5 · 256 · 0.25 = 276.
        let at = s[5 * side + 24];
        assert!((at - 276.0).abs() < 1e-2);
        assert!(shadowed(0.0, at), "the ground is shaded");
        assert!(shadowed(250.0, at), "a roof under the ridge's line is shaded");
        assert!(!shadowed(300.0, at), "a roof above it is lit");
    }

    #[test]
    fn flat_ground_unshadowed() {
        let side = 32;
        let heights = vec![100.0; side * side];
        let valid = vec![1; side * side];
        for dir in [Vec3::new(-1.0, 0.0, 0.25), Vec3::new(1.0, 1.0, 0.1), Vec3::new(-0.3, 0.8, 0.05), Vec3::new(0.0, -1.0, 2.0)] {
            let s = shadow_height_reference(&heights, &valid, side, TEXEL, dir);
            assert!(s.iter().all(|&s| !shadowed(100.0, s)), "light {dir}");
        }
        // The light overhead or below the horizon: no occluder anywhere.
        for dir in [Vec3::Z, Vec3::new(1.0, 0.0, -0.1)] {
            assert!(shadow_height_reference(&heights, &valid, side, TEXEL, dir).iter().all(|&s| s == INVALID_HEIGHT));
        }
    }

    #[test]
    fn snapshot_reads_valid_heights_only() {
        let mut g = HeightGrid::new(TEXEL, SIDE);
        g.follow((-1, 0));
        g.apply((-1, 0), Some(&[42.0; 256]));
        let field = SunHeightfield { heights: g.heights().to_vec(), valid: g.valid().to_vec(), origin: g.origin().unwrap(), texel: TEXEL, side: SIDE, ..default() };
        assert_eq!(field.height_at(-10.0, 10.0), Some(42.0));
        assert_eq!(field.height_at(10.0, 10.0), None, "cell (0, 0) not loaded");
        assert_eq!(field.height_at(-1.0e7, 0.0), None, "outside");
        assert_eq!(SunHeightfield::default().height_at(0.0, 0.0), None, "empty");
    }

    #[test]
    fn invalid_texels_cast_nothing() {
        let (side, col) = (32, 10);
        let (heights, mut valid) = ridge(side, col, 5000.0);
        for row in 0..side {
            valid[row * side + col] = 0;
        }
        let s = shadow_height_reference(&heights, &valid, side, TEXEL, Vec3::new(-1.0, 0.0, 0.1));
        assert!(s.iter().all(|&s| !shadowed(0.0, s)));
    }

    #[test]
    fn rasterize_triangle_max_captures_mesas_and_skips_vertical_billboards() {
        let side = 8;
        let texel = 128.0;
        let origin = Vec2::ZERO;
        let mut grid = vec![INVALID_HEIGHT; side * side];

        // Vertical crossed-card billboard (tree/fence): zero horizontal area -> skipped.
        rasterize_triangle_max(
            Vec3::new(256.0, 256.0, 0.0),
            Vec3::new(384.0, 256.0, 0.0),
            Vec3::new(320.0, 256.0, 900.0),
            origin,
            texel,
            side,
            &mut grid,
        );
        assert!(grid.iter().all(|&h| h == INVALID_HEIGHT), "vertical billboard must not stamp heightfield");

        // Horizontal mesa top at z = 640 covering texels (2..5, 2..5).
        rasterize_triangle_max(
            Vec3::new(256.0, 256.0, 640.0),
            Vec3::new(640.0, 256.0, 640.0),
            Vec3::new(256.0, 640.0, 640.0),
            origin,
            texel,
            side,
            &mut grid,
        );
        assert_eq!(grid[2 * side + 2], 640.0);
        assert_eq!(grid[3 * side + 2], 640.0);
        assert_eq!(grid[0], INVALID_HEIGHT);
    }

    /// The slope z = y over the grid's south-west: (0, 0), (1,024, 0), (0, 1,024, 1,024).
    const SLOPE: [Vec3; 3] = [Vec3::new(0.0, 0.0, 0.0), Vec3::new(1024.0, 0.0, 0.0), Vec3::new(0.0, 1024.0, 1024.0)];

    #[test]
    fn rasterize_triangle_max_interpolates_a_slope() {
        let (side, texel) = (8, 128.0);
        let mut grid = vec![INVALID_HEIGHT; side * side];
        rasterize_triangle_max(SLOPE[0], SLOPE[1], SLOPE[2], Vec2::ZERO, texel, side, &mut grid);
        // Texel (1, 2): centre (192, 320), inside (x + y < 1,024): the height there is 320.
        assert!((grid[2 * side + 1] - 320.0).abs() < 1e-3, "{}", grid[2 * side + 1]);
        // Texel (3, 3): centre (448, 448), inside: 448.
        assert!((grid[3 * side + 3] - 448.0).abs() < 1e-3, "{}", grid[3 * side + 3]);
        // Texel (5, 5): centre (704, 704), outside (x + y > 1,024): untouched.
        assert_eq!(grid[5 * side + 5], INVALID_HEIGHT);
        // Texel (0, 0) holds vertex (0, 0, 0) and its centre's height 64: the larger.
        assert!((grid[0] - 64.0).abs() < 1e-3, "{}", grid[0]);
    }

    #[test]
    fn rasterize_triangle_max_winding_does_not_matter() {
        let (side, texel) = (8, 128.0);
        let mut ccw = vec![INVALID_HEIGHT; side * side];
        let mut cw = vec![INVALID_HEIGHT; side * side];
        rasterize_triangle_max(SLOPE[0], SLOPE[1], SLOPE[2], Vec2::ZERO, texel, side, &mut ccw);
        rasterize_triangle_max(SLOPE[0], SLOPE[2], SLOPE[1], Vec2::ZERO, texel, side, &mut cw);
        assert_eq!(ccw, cw);
        assert!(ccw.iter().any(|&h| h != INVALID_HEIGHT));
    }

    #[test]
    fn rasterize_triangle_max_clamps_to_the_grid() {
        let (side, texel) = (4, 128.0);
        // A flat triangle far larger than the 512-unit grid, reaching past it on every side
        // but the north-east: every texel centre (x + y ≤ 896) is inside.
        let mut grid = vec![INVALID_HEIGHT; side * side];
        let big = [Vec3::new(-1000.0, -1000.0, 50.0), Vec3::new(2000.0, -1000.0, 50.0), Vec3::new(-1000.0, 2000.0, 50.0)];
        rasterize_triangle_max(big[0], big[1], big[2], Vec2::ZERO, texel, side, &mut grid);
        assert!(grid.iter().all(|&h| (h - 50.0).abs() < 1e-3), "{grid:?}");
        // Wholly outside the grid: nothing changes, nothing panics.
        let mut grid = vec![INVALID_HEIGHT; side * side];
        let away = [Vec3::new(5000.0, 5000.0, 9.0), Vec3::new(6000.0, 5000.0, 9.0), Vec3::new(5000.0, 6000.0, 9.0)];
        rasterize_triangle_max(away[0], away[1], away[2], Vec2::ZERO, texel, side, &mut grid);
        let below = [Vec3::new(-6000.0, -6000.0, 9.0), Vec3::new(-5000.0, -6000.0, 9.0), Vec3::new(-6000.0, -5000.0, 9.0)];
        rasterize_triangle_max(below[0], below[1], below[2], Vec2::ZERO, texel, side, &mut grid);
        assert!(grid.iter().all(|&h| h == INVALID_HEIGHT));
    }

    #[test]
    fn rasterize_triangle_max_ignores_non_finite_input() {
        let (side, texel) = (4, 128.0);
        let mut grid = vec![INVALID_HEIGHT; side * side];
        for bad in [Vec3::new(f32::NAN, 0.0, 0.0), Vec3::new(0.0, f32::INFINITY, 0.0), Vec3::new(0.0, 0.0, f32::NEG_INFINITY)] {
            rasterize_triangle_max(bad, Vec3::new(512.0, 0.0, 100.0), Vec3::new(0.0, 512.0, 100.0), Vec2::ZERO, texel, side, &mut grid);
            rasterize_triangle_max(Vec3::new(0.0, 0.0, 100.0), Vec3::new(512.0, 0.0, 100.0), bad, Vec2::ZERO, texel, side, &mut grid);
        }
        // A zero or negative texel size, or an empty grid: nothing.
        rasterize_triangle_max(Vec3::ZERO, Vec3::new(512.0, 0.0, 0.0), Vec3::new(0.0, 512.0, 0.0), Vec2::ZERO, 0.0, side, &mut grid);
        rasterize_triangle_max(Vec3::ZERO, Vec3::new(512.0, 0.0, 0.0), Vec3::new(0.0, 512.0, 0.0), Vec2::ZERO, -128.0, side, &mut grid);
        rasterize_triangle_max(Vec3::ZERO, Vec3::new(512.0, 0.0, 0.0), Vec3::new(0.0, 512.0, 0.0), Vec2::ZERO, texel, 0, &mut []);
        assert!(grid.iter().all(|&h| h == INVALID_HEIGHT));
    }

    #[test]
    fn rasterize_triangle_max_stamps_a_thin_spire() {
        let (side, texel) = (4, 128.0);
        let mut grid = vec![INVALID_HEIGHT; side * side];
        // A small steep face inside texel (1, 1) that misses its centre (192, 192): only its
        // vertices mark it, the highest (300) kept. Its horizontal area (2,496 doubled) and
        // slope (normal z 0.16 of its length) pass the billboard test.
        let spire = [Vec3::new(130.0, 130.0, 0.0), Vec3::new(180.0, 132.0, 0.0), Vec3::new(132.0, 180.0, 300.0)];
        rasterize_triangle_max(spire[0], spire[1], spire[2], Vec2::ZERO, texel, side, &mut grid);
        for (i, &h) in grid.iter().enumerate() {
            assert_eq!(h, if i == side + 1 { 300.0 } else { INVALID_HEIGHT }, "texel {i}");
        }
    }

    /// Flat LAND at `land` and a fixed occluder tile (`None`: the trait's default answer).
    struct WithOccluders {
        land: Option<f32>,
        occ: Option<Vec<f32>>,
    }

    impl HeightSource for WithOccluders {
        fn cell_heights(&self, _: u32, _: Cell) -> Option<Vec<f32>> {
            self.land.map(|h| vec![h; LAND_SIDE * LAND_SIDE])
        }

        fn cell_occluder_tile(&self, world: u32, cell: Cell, per_cell: usize) -> Option<Vec<f32>> {
            match &self.occ {
                Some(t) => Some(t.clone()),
                None => Synthetic(|_, _| None).cell_occluder_tile(world, cell, per_cell),
            }
        }
    }

    #[test]
    fn run_request_max_merges_occluders() {
        let req = Request { generation: 3, world: 1, cell: (-2, 5) };
        let step = 2;
        let per = (LAND_SIDE - 1) / step;
        // Raises above LAND, lower ones and invalid texels leave LAND alone.
        let mut occ = vec![INVALID_HEIGHT; per * per];
        occ[0] = 500.0;
        occ[1] = 50.0;
        occ[per * per - 1] = 100.5;
        let got = run_request(&WithOccluders { land: Some(100.0), occ: Some(occ) }, step, req);
        assert_eq!((got.generation, got.cell), (3, (-2, 5)));
        let tile = got.tile.unwrap();
        assert_eq!(tile.len(), per * per);
        assert_eq!((tile[0], tile[1], tile[2], tile[per * per - 1]), (500.0, 100.0, 100.0, 100.5));
        assert!(tile[2..per * per - 1].iter().all(|&h| h == 100.0));
        // A tile of the wrong length is ignored.
        let got = run_request(&WithOccluders { land: Some(100.0), occ: Some(vec![900.0; per * per - 1]) }, step, req);
        assert_eq!(got.tile, Some(vec![100.0; per * per]));
        // No occluders (the trait's default): exactly the LAND-only result.
        let plain = run_request(&Synthetic(|_, _| Some(100.0)), step, req);
        assert_eq!(run_request(&WithOccluders { land: Some(100.0), occ: None }, step, req), plain);
        assert_eq!(plain.tile, Some(downsample_max(&[100.0; LAND_SIDE * LAND_SIDE], step)));
        // No LAND: no tile, whatever the occluders.
        assert_eq!(run_request(&WithOccluders { land: None, occ: Some(vec![900.0; per * per]) }, step, req).tile, None);
    }

    #[test]
    fn lod_squares_follow_the_lod_origin() {
        // WastelandNV's origin (-64, -64), a multiple of 4.
        assert_eq!(lod_square_of((-1, -1), (-64, -64)), (-4, -4));
        assert_eq!(lod_square_of((0, 0), (-64, -64)), (0, 0));
        assert_eq!(lod_square_of((3, -5), (-64, -64)), (0, -8));
        // Freeside's (-10, -8), not a multiple of 4 (lod.rs tests).
        assert_eq!(lod_square_of((-3, -6), (-10, -8)), (-6, -8));
        assert_eq!(lod_square_of((-10, -8), (-10, -8)), (-10, -8));
        assert_eq!(lod_square_of((-11, -9), (-10, -8)), (-14, -12));
        assert_eq!(lod_square_of((0, 0), (-10, -8)), (-2, 0));
    }

    #[test]
    fn slice_cell_tile_takes_one_cells_rows() {
        // Two texels a cell: the square is 8 × 8, rows south to north, texel i holding i.
        let per = 2;
        let block: Vec<f32> = (0..64).map(|i| i as f32).collect();
        let square = (-6, -8);
        // The square's south-west cell: rows 0 and 1, columns 0 and 1.
        assert_eq!(slice_cell_tile(&block, square, (-6, -8), per), Some(vec![0.0, 1.0, 8.0, 9.0]));
        // One east, two north: rows 4 and 5, columns 2 and 3.
        assert_eq!(slice_cell_tile(&block, square, (-5, -6), per), Some(vec![34.0, 35.0, 42.0, 43.0]));
        // The north-east cell.
        assert_eq!(slice_cell_tile(&block, square, (-3, -5), per), Some(vec![54.0, 55.0, 62.0, 63.0]));
        // Every texel goes to exactly one of the 16 cells.
        let b: &[f32] = &block;
        let mut seen: Vec<f32> = (0..4).flat_map(move |y| (0..4).flat_map(move |x| slice_cell_tile(b, square, (square.0 + x, square.1 + y), per).unwrap())).collect();
        seen.sort_by(f32::total_cmp);
        assert_eq!(seen, block);
        // Outside the square (west, south, east, north) or a block of the wrong size: none.
        for cell in [(-7, -8), (-6, -9), (-2, -8), (-6, -4)] {
            assert_eq!(slice_cell_tile(&block, square, cell, per), None, "{cell:?}");
        }
        assert_eq!(slice_cell_tile(&block[..63], square, square, per), None);
    }

    #[test]
    fn block_cache_misses_on_another_side() {
        let mut c = BlockCache::default();
        let key = (1, -6, -8);
        let heights = Arc::new(vec![7.0; 128 * 128]);
        c.insert(key, 128, Some(heights.clone()));
        assert_eq!(c.get(key, 128), Some(Some(heights)));
        assert_eq!(c.get(key, 64), None, "made at another texel size: made again");
        c.insert(key, 64, None);
        assert_eq!(c.get(key, 64), Some(None), "known to have no block");
        assert_eq!(c.get(key, 128), None);
        assert_eq!(c.len(), 1);
    }

    #[test]
    fn block_cache_keeps_the_squares_near_the_camera() {
        let mut c = BlockCache::default();
        c.insert((2, 0, 0), 128, None);
        for i in 0..LOD_BLOCK_CACHE_SQUARES as i32 - 1 {
            c.insert((1, 4 * i, 0), 128, None);
        }
        assert_eq!(c.len(), LOD_BLOCK_CACHE_SQUARES);
        // Full: another worldspace's square goes first.
        c.insert((1, 0, 4), 128, None);
        assert!(!c.contains((2, 0, 0)));
        assert_eq!(c.len(), LOD_BLOCK_CACHE_SQUARES);
        // Then the one farthest from the square added.
        let far = (1, 4 * (LOD_BLOCK_CACHE_SQUARES as i32 - 2), 0);
        assert!(c.contains(far));
        c.insert((1, 0, 8), 128, None);
        assert!(!c.contains(far));
        assert!(c.contains((1, 0, 0)) && c.contains((1, 0, 4)) && c.contains((1, 0, 8)));
        assert_eq!(c.len(), LOD_BLOCK_CACHE_SQUARES);
        // Replacing a cached square evicts nothing.
        c.insert((1, 0, 8), 64, None);
        assert_eq!(c.len(), LOD_BLOCK_CACHE_SQUARES);
        assert!(c.contains((1, 4, 0)));
    }

    #[test]
    fn display_value_grid_keeps_its_layout() {
        assert_eq!(grid_layout(false), (TEXEL, SIDE, LOADER_THREADS));
        assert_eq!(grid_layout(true), (PHYSICAL_TEXEL, PHYSICAL_SIDE, PHYSICAL_LOADER_THREADS));
        // Both cover the same 32 × 32 cells.
        for physical in [false, true] {
            let (texel, side, _) = grid_layout(physical);
            assert_eq!(texel * side as f32, 32.0 * CELL_SIZE);
            assert_eq!(HeightTracker::new(texel, side).grid.side(), side);
        }
    }
}
