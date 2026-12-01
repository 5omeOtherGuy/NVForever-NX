//! `fnvtool pbr survey`: what NVForever does with a texture pack's files, before the game is
//! run (docs/cli-contract.md `fnv.pbr.survey/1`; docs/spec-notes/pbr-materials.md "Surveying
//! a pack"). Read-only: nothing is written but the `--json` file.
//!
//! A pack is one or more folders of loose `textures\...` and `meshes\...` files and `.bsa`
//! archives at their top, mounted as one namespace (later folders over earlier ones, loose
//! files over archives, as the engine layers mods). The survey reports five groups:
//!
//! 1. **textures**: every texture outside `textures\pbr\`, whether it replaces one of the
//!    game's (with `--data`: its path is among the game's files) and whether the engine's
//!    texture loader takes it ([`load_check`]);
//! 2. **game heights**: every shape of a pack NIF with a slot-3 texture: drawn, flat (and
//!    why) or not loaded, as the engine decides when it builds the shape's material;
//! 3. **ground**: landscape diffuses, whether their alpha becomes terrain heights (#3829);
//! 4. **authored**: the sets under `textures\pbr\`, `pbr check`'s findings summarised and the
//!    `_orm` files the engine refuses;
//! 5. **unread**: files nothing reads, counted by name suffix.
//!
//! The decisions are the engine's own where they are pure and shared: fnv-pbr
//! `height::height_gate`, `shape::{nif_alpha, game_height_slot, parallax_flag, is_decal,
//! refracts, stencil_double_sided}`, `ground::ground_alpha`, `orm_refusal`, `PbrIndex`;
//! fnv-dds `DdsHeader::check_layout` (the checks of `Dds::parse`) and `alpha_all_opaque`.
//! Where the engine's code is tied to its own types (Bevy's meshes and materials, its
//! `Props`), the survey follows the same documented rules here, each place naming the engine
//! function it mirrors ("Mirrors ..."). Memory stays bounded: NIFs are read one at a time per
//! worker, textures by their headers, and a texture whose pixels a rule needs (a ground
//! diffuse's alpha, a blended shape's diffuse) is read whole, alone, and let go.

use crate::pbr_check;
use fnv_dds::{DdsHeader, Format};
use fnv_nif::scene::{scene_objects, Decoded, SceneObject};
use fnv_nif::{NifFile, Schema, Struct};
use fnv_pbr::ground::{ground_alpha, GroundAlpha};
use fnv_pbr::height::{height_gate, HeightInputs};
use fnv_pbr::shape::{game_height_slot, nif_alpha, NifAlpha};
use fnv_pbr::{classify, Member, PbrIndex, SetState, PBR_DIR};
use fnv_vfs::Vfs;
use rayon::prelude::*;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

/// The schema name of the JSON document.
pub const SCHEMA: &str = "fnv.pbr.survey/1";

/// How many example paths the text output shows per line.
const TEXT_EXAMPLES: usize = 3;

/// How many example paths the JSON keeps per name suffix of the unread files.
const JSON_EXAMPLES: usize = 10;

/// The folder of landscape textures, as a normalised VFS prefix.
const LANDSCAPE_DIR: &str = "textures\\landscape\\";

/// Landscape LOD textures: not layers of the terrain.
const LANDSCAPE_LOD_DIR: &str = "textures\\landscape\\lod\\";

/// The files a survey reads: the pack's namespace, the game's (with `--data`) for presence and
/// for files a rule must read.
pub struct Mounts {
    pub pack: Vfs,
    pub game: Option<Vfs>,
    /// The pack folders as given.
    pub folders: Vec<PathBuf>,
    /// The archives mounted, as (display name, file).
    pub archives: Vec<(String, PathBuf)>,
    /// The landscape layers' diffuses (`fnv_vfs::texture_path` form) the LTEX records of the
    /// game's masters and the pack's own plugins name, and the default ground texture
    /// ([`ltex_diffuses`]); `None` without `--data`, without a master in it or without the
    /// ESM schema: the ground diffuses are then told by their folder.
    pub ground_list: Option<BTreeSet<String>>,
    /// Plugins read for the LTEX list (file names), and those left out with why.
    pub plugins: Vec<String>,
    pub plugins_dropped: Vec<String>,
}

/// Mount the pack folders: every `.bsa` at the top of each (folder order, then name order)
/// below every loose file, later folders' loose files over earlier ones'. `data`: the game's
/// Data folder, mounted with its archives in the shipped order for the masters it holds and its
/// loose files; with `esm_schema` (the ESM schema folder) its masters' and the pack's plugins'
/// LTEX records are read for the ground diffuses ([`ltex_diffuses`]).
pub fn mount(folders: &[PathBuf], data: Option<&Path>, esm_schema: Option<&Path>) -> anyhow::Result<Mounts> {
    anyhow::ensure!(!folders.is_empty(), "no pack folder given");
    let mut archives = Vec::new();
    for f in folders {
        anyhow::ensure!(f.is_dir(), "{}: not a folder", f.display());
        let mut names: Vec<String> = std::fs::read_dir(f)?
            .flatten()
            .filter(|e| e.path().is_file())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.to_ascii_lowercase().ends_with(".bsa"))
            .collect();
        names.sort_by_key(|n| n.to_ascii_lowercase());
        for n in names {
            archives.push((n.clone(), f.join(&n)));
        }
    }
    let mut pack = Vfs::open_files(&folders[0], &archives)?;
    for f in &folders[1..] {
        pack.add_loose_root(f);
    }
    let game = match data {
        None => None,
        Some(d) => {
            anyhow::ensure!(d.is_dir(), "{}: not a folder", d.display());
            let masters: Vec<&str> = fnv_vfs::DEFAULT_PLUGINS.iter().copied().filter(|p| d.join(p).is_file()).collect();
            let files: Vec<(String, PathBuf)> = Vfs::archive_order(d, &fnv_vfs::DEFAULT_ARCHIVE_LIST, &masters)
                .into_iter()
                .map(|n| {
                    let p = d.join(&n);
                    (n, p)
                })
                .filter(|(_, p)| p.is_file())
                .collect();
            Some(Vfs::open_files(d, &files)?)
        }
    };
    let (ground_list, plugins, plugins_dropped) = match (data, esm_schema) {
        (Some(d), Some(schema)) => ltex_diffuses(d, folders, schema)?,
        _ => (None, Vec::new(), Vec::new()),
    };
    Ok(Mounts { pack, game, folders: folders.to_vec(), archives, ground_list, plugins, plugins_dropped })
}

/// The landscape layers' diffuses: the TX00 of every LTEX record (`fnv_world::land::ltex_diffuses`,
/// the list nvforever's `terrain::ground_pack_diffuses` reads) of the base game's and add-ons'
/// masters in `data` and the plugins at the top of the pack folders (after them, in folder
/// and name order; one whose masters are missing is left out, `fnv_esm::loadorder::drop_unloadable`),
/// and the default ground texture (`fnv_world::land::DEFAULT_DIFFUSE`), as texture paths;
/// `None` when no master is in `data`. Then the plugins read and those left out.
#[allow(clippy::type_complexity)]
fn ltex_diffuses(data: &Path, folders: &[PathBuf], esm_schema: &Path) -> anyhow::Result<(Option<BTreeSet<String>>, Vec<String>, Vec<String>)> {
    use anyhow::Context;
    let mut opened = Vec::new();
    for m in fnv_vfs::DEFAULT_PLUGINS {
        let p = data.join(m);
        if p.is_file() {
            opened.push(fnv_esm::Plugin::open(&p).with_context(|| p.display().to_string())?);
        }
    }
    if opened.is_empty() {
        return Ok((None, Vec::new(), Vec::new()));
    }
    let mut dropped = Vec::new();
    for f in folders {
        let mut names: Vec<PathBuf> = std::fs::read_dir(f)?
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file() && p.extension().is_some_and(|e| ["esm", "esp", "esl"].iter().any(|x| e.eq_ignore_ascii_case(x))))
            .collect();
        names.sort();
        for p in names {
            match fnv_esm::Plugin::open(&p) {
                Ok(pl) => opened.push(pl),
                Err(e) => dropped.push(format!("{}: {e}", p.display())),
            }
        }
    }
    let (kept, refused) = fnv_esm::loadorder::drop_unloadable(opened);
    dropped.extend(refused.into_iter().map(|d| format!("{}: {}", d.plugin, d.reason)));
    let schema = fnv_esm::Schema::load_dir(esm_schema).with_context(|| format!("{}: the ESM schema folder (--esm-schema)", esm_schema.display()))?;
    let lo = fnv_esm::LoadOrder::new(&kept).map_err(|e| anyhow::anyhow!("{e}"))?;
    let list = fnv_world::land::ltex_diffuses(&lo, &schema).into_iter().flatten().chain([fnv_world::land::DEFAULT_DIFFUSE.to_string()]).map(|d| fnv_vfs::texture_path(&d)).collect();
    Ok((Some(list), kept.iter().map(|p| p.name.clone()).collect(), dropped))
}

/// The first `n` bytes of `path` and its whole length: a loose file's head alone, an archived
/// file read whole (an archive stores it compressed or not) and cut.
fn head(vfs: &Vfs, path: &str, n: usize) -> Option<(Vec<u8>, u64)> {
    use std::io::Read;
    if let Some(file) = vfs.loose_path(path) {
        let len = std::fs::metadata(&file).ok()?.len();
        let mut buf = Vec::with_capacity(n);
        std::fs::File::open(&file).ok()?.take(n as u64).read_to_end(&mut buf).ok()?;
        return Some((buf, len));
    }
    let mut bytes = vfs.read(path)?.ok()?;
    let len = bytes.len() as u64;
    bytes.truncate(n);
    Some((bytes, len))
}

fn whole(vfs: &Vfs, path: &str) -> Option<Vec<u8>> {
    vfs.read(path)?.ok()
}

/// The name suffix a survey counts files by: the last `_` part of the file name without its
/// extension when it is one to six ASCII letters (`rock_p.dds` → `_p`, `metal_rmaos.dds` →
/// `_rmaos`), else `(none)` (`dirt01.dds`, `sand_01.dds`). A file that is not `.dds` is counted
/// by its extension (`.tga`, `.txt`).
pub fn suffix_of(path: &str) -> String {
    let name = &path[path.rfind('\\').map_or(0, |i| i + 1)..];
    let (stem, ext) = name.rfind('.').map_or((name, ""), |i| (&name[..i], &name[i..]));
    if !ext.eq_ignore_ascii_case(".dds") {
        return if ext.is_empty() { "(no extension)".to_string() } else { ext.to_ascii_lowercase() };
    }
    match stem.rfind('_') {
        Some(i) if (2..=7).contains(&(stem.len() - i)) && i > 0 && stem[i + 1..].bytes().all(|b| b.is_ascii_alphabetic()) => stem[i..].to_ascii_lowercase(),
        _ => "(none)".to_string(),
    }
}

/// The role a texture is loaded in, which decides the formats the loader takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// A colour (sRGB) texture: diffuse, glow.
    Colour,
    /// A game normal map (`_n`).
    Normal,
    /// Linear data: a height map (`_p`), an environment mask (`_m`).
    Linear,
}

impl Role {
    /// The role by name: `_n` normal, `_p` and `_m` linear, everything else colour (the slots
    /// that name such files: 1, 3 and 5; nvf-assets `nif_spawn::shape_material_inner`).
    pub fn of(path: &str) -> Role {
        match suffix_of(path).as_str() {
            "_n" => Role::Normal,
            "_p" | "_m" => Role::Linear,
            _ => Role::Colour,
        }
    }
}

/// What the header of a texture says, when the loader takes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Loaded {
    pub format: String,
    pub width: u32,
    pub height: u32,
    pub levels: u32,
    pub cube: bool,
}

/// Whether the engine's texture loader takes a DDS file in `role`, from its head (at least the
/// 148 bytes of the headers, or the whole file when shorter) and its length: the layout checks
/// of `fnv_dds::Dds::parse` (`DdsHeader::check_layout`, shared), then the loader's own rules
/// for a flat texture. Mirrors nvf-assets `texture.rs` `dds_image_unguarded` and
/// `colour_shape_ok` (no cube map; no more mip levels than the size allows; BC7 only on the
/// 4-texel grid, as it is not decoded on the CPU; BC4 only as linear data; BC5 never as a
/// colour), for a GPU that samples BC formats. A cube map is judged by the layout only (the
/// cube loader, `dds_cube_image`, is not mirrored).
pub fn load_check(head: &[u8], len: u64, role: Role) -> Result<Loaded, String> {
    let h = DdsHeader::parse(head).map_err(|e| e.to_string())?;
    let payload = len.saturating_sub(h.data_offset() as u64);
    let format = h.check_layout(payload).map_err(|e| e.to_string())?;
    let name = h.format_name().map_or_else(|d| d, str::to_string);
    let (w, ht, levels) = (h.width, h.height, h.levels());
    let loaded = Loaded { format: name, width: w, height: ht, levels, cube: h.is_cubemap() };
    if loaded.cube {
        return Ok(loaded);
    }
    let most = 32 - w.max(ht).leading_zeros();
    if levels > most {
        return Err(format!("{levels} mip levels for a {w}x{ht} texture (at most {most})"));
    }
    let aligned = w.is_multiple_of(4) && ht.is_multiple_of(4);
    match format {
        Format::Bc7 if !aligned => Err(format!("BC7 needs sides that are multiples of 4 ({w}x{ht}); it is not decoded on the CPU")),
        Format::Bc4U | Format::Bc4S if role != Role::Linear => Err("BC4 has one channel; it loads only as linear data (a height or a mask)".into()),
        Format::Bc5U | Format::Bc5S if role == Role::Colour => Err("BC5 has no sRGB colour layout; it loads only as a normal map or linear data".into()),
        _ => Ok(loaded),
    }
}

/// The properties of a shape the survey reads, accumulated from its ancestors' and its own
/// property lists in that order. Mirrors the subset of nvf-assets `nif_spawn::apply_property`
/// and `shape_props` that the height decisions and the texture references ask.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShapeProps {
    /// The texture slots as written (a BSShaderTextureSet's, a no-lighting shader's file name,
    /// or an NiTexturingProperty's base texture).
    pub textures: Vec<String>,
    /// A lit shader property's parallax flag (bit 11).
    pub parallax: bool,
    /// A BSShaderNoLightingProperty.
    pub unlit: bool,
    shader_texture: bool,
    /// NiAlphaProperty flags and threshold.
    pub alpha: Option<(i64, i64)>,
    pub material_alpha: Option<f32>,
    /// The material property carries an NiAlphaController.
    pub alpha_controlled: bool,
    pub double_sided: bool,
    pub decal: bool,
    pub refract: bool,
    pub hair: bool,
    pub vertex_alpha: bool,
    pub lod_building: bool,
    /// A lit shader's Environment_Mapping flag (bit 7): slots 4 and 5 are read.
    pub env: bool,
    /// ... with Window_Environment_Mapping (bit 21).
    pub env_window: bool,
}

/// One shape of a pack NIF.
#[derive(Clone, Debug, PartialEq)]
pub struct Shape {
    /// The shape's name, or `#<block>` without one.
    pub name: String,
    pub props: ShapeProps,
    pub has_uv: bool,
    pub has_normals: bool,
    /// Some stored vertex alpha is below 1.
    pub vertex_alpha_below_one: bool,
}

fn text_list(s: &Struct, name: &str) -> Vec<String> {
    s.list(name)
        .unwrap_or_default()
        .iter()
        .map(|v| match v {
            fnv_nif::Value::Str { text: Some(t), .. } => t.clone(),
            _ => String::new(),
        })
        .collect()
}

/// Whether NiMaterialProperty block `r` has an NiAlphaController in its controller chain.
/// Mirrors nvf-assets `nif_spawn::material_alpha_controlled`; the engine also counts a model's
/// own clips that drive the alpha (`model.rs`, `animated_alpha`), which the survey does not
/// read.
fn alpha_controller(file: &NifFile, dec: &Decoded, r: i32) -> bool {
    let mut c = dec.get(r).and_then(|m| m.block_ref("controller"));
    for _ in 0..64 {
        let Some(cr) = c.filter(|&x| x >= 0) else { return false };
        if file.blocks.get(cr as usize).is_some_and(|b| b.type_name == "NiAlphaController") {
            return true;
        }
        c = dec.get(cr).and_then(|b| b.block_ref("next_controller"));
    }
    false
}

/// Mirrors nvf-assets `nif_spawn::apply_property` for the fields of [`ShapeProps`].
fn apply_property(file: &NifFile, dec: &Decoded, r: i32, p: &mut ShapeProps) {
    let Some(s) = dec.get(r) else { return };
    let ty = file.blocks[r as usize].type_name.as_str();
    if let Some(ts) = s.block_ref("texture_set").and_then(|t| dec.get(t)) {
        p.textures = text_list(ts, "textures");
    }
    if dec.is_a(r as usize, "BSShaderProperty") {
        let flags = s.int("shader_flags").unwrap_or(0);
        p.vertex_alpha = flags & (1 << 3) != 0 || (ty == "BSShaderNoLightingProperty" && flags & (1 << 19) != 0);
        p.hair = flags & (1 << 18) != 0;
        p.decal = fnv_pbr::shape::is_decal(flags);
        p.refract = fnv_pbr::shape::refracts(flags);
        p.lod_building = s.int("shader_flags_2").unwrap_or(0) & (1 << 2) != 0;
        let lit = dec.is_a(r as usize, "BSShaderPPLightingProperty");
        p.parallax = lit && fnv_pbr::shape::parallax_flag(flags);
        p.env = lit && flags & (1 << 7) != 0;
        p.env_window = p.env && flags & (1 << 21) != 0;
    }
    match ty {
        "BSShaderNoLightingProperty" => {
            p.unlit = true;
            if let Some(f) = s.text("file_name") {
                p.textures = vec![f.to_string()];
                p.shader_texture = !f.is_empty();
            }
        }
        "NiTexturingProperty" if p.shader_texture => {}
        "NiTexturingProperty" => {
            let src = s.strukt("base_texture").and_then(|b| b.block_ref("source")).and_then(|r| dec.get(r));
            if let Some(f) = src.and_then(|t| t.text("file_name")) {
                p.textures = vec![f.to_string()];
            }
        }
        "NiAlphaProperty" => p.alpha = Some((s.int("flags").unwrap_or(0), s.int("threshold").unwrap_or(128))),
        "NiMaterialProperty" => {
            p.material_alpha = s.float("alpha");
            p.alpha_controlled = alpha_controller(file, dec, r);
        }
        "NiStencilProperty" => {
            let mode = s.int("draw_mode").or_else(|| s.int("flags").map(|f| (f >> 10) & 3)).unwrap_or(0);
            p.double_sided = fnv_pbr::shape::stencil_double_sided(mode);
        }
        _ => {}
    }
}

/// The shapes of a NIF file with their properties and the mesh facts the height rules ask.
/// Shapes without a data block are left out, as the engine draws none.
pub fn nif_shapes(bytes: &[u8], schema: &Schema) -> Result<Vec<Shape>, String> {
    let file = NifFile::parse(bytes, Some(schema)).map_err(|e| e.to_string())?;
    let dec = Decoded::new(&file, bytes, schema);
    let objects = scene_objects(&file, &dec);
    let by_block: HashMap<usize, &SceneObject> = objects.iter().map(|o| (o.block, o)).collect();
    let mut out = Vec::new();
    for o in objects.iter().filter(|o| !o.is_node) {
        let Ok(shape) = &dec.blocks[o.block] else { continue };
        let Some(data) = shape.block_ref("data").and_then(|r| dec.get(r)) else { continue };
        let mut chain = vec![o.block];
        let mut cur = o.parent;
        while let Some(p) = cur {
            if chain.len() > 512 {
                break;
            }
            chain.push(p);
            cur = by_block.get(&p).and_then(|x| x.parent);
        }
        let mut props = ShapeProps::default();
        for b in chain.iter().rev() {
            if let Some(refs) = dec.blocks[*b].as_ref().ok().and_then(|s| s.refs("properties")) {
                for &r in refs {
                    apply_property(&file, &dec, r, &mut props);
                }
            }
        }
        let summary = fnv_nif::scene::shape_summary(o.block, &file.blocks[o.block].type_name, data);
        let below_one = data.floats("vertex_colors").is_some_and(|f| f.as_chunks::<4>().0.iter().any(|c| c[3].is_finite() && c[3] < 1.0));
        out.push(Shape {
            name: o.name.clone().unwrap_or_else(|| format!("#{}", o.block)),
            props,
            has_uv: summary.uv_sets > 0,
            has_normals: summary.has_normals,
            vertex_alpha_below_one: below_one,
        });
    }
    Ok(out)
}

/// The texture paths (as the engine looks them up: `fnv_vfs::texture_path`) a shape's material
/// reads: the diffuse, normal and glow slots (0 to 2), slot 3 when it is the shape's own height
/// map ([`game_height_slot`]), slots 4 and 5 under the environment flag; an unlit shader's file.
pub fn shape_reads(p: &ShapeProps) -> Vec<String> {
    let t = &p.textures;
    let mut out: Vec<&str> = t.iter().take(3).map(String::as_str).collect();
    if let Some(h) = game_height_slot(t, p.parallax, p.unlit) {
        out.push(h);
    }
    if p.env {
        out.extend(t.iter().skip(4).take(2).map(String::as_str));
    }
    out.into_iter().filter(|s| !s.is_empty()).map(fnv_vfs::texture_path).collect()
}

/// The alpha a lit shape is drawn with, as far as the height gate asks. Mirrors nvf-assets
/// `nif_spawn::shape_alpha_mode` (the NiAlphaProperty by [`nif_alpha`], else object LOD
/// geometry tested, else opaque; its unlit branches do not reach a lit shape), `blend_cut` (a
/// tested blend whose vertex alpha falls below 1 blends) and `blend_is_opaque` (a SRC_ALPHA /
/// INV_SRC_ALPHA blend nothing thins, over a diffuse whose every texel is opaque, is drawn
/// opaque: `diffuse_opaque` is asked last, and only then).
pub fn shape_alpha(s: &Shape, diffuse_opaque: impl FnOnce() -> bool) -> NifAlpha {
    let p = &s.props;
    let mode = match p.alpha {
        Some((flags, threshold)) => nif_alpha(flags, threshold),
        None if p.lod_building => NifAlpha::Mask(128.5 / 255.0),
        None => NifAlpha::Opaque,
    };
    let Some((flags, _)) = p.alpha else { return mode };
    let cut = flags & 1 != 0 && p.vertex_alpha && matches!(mode, NifAlpha::Mask(_)) && s.vertex_alpha_below_one;
    if cut {
        return NifAlpha::Blend;
    }
    let source_over = (flags >> 1) & 0xF == 6 && (flags >> 5) & 0xF == 7;
    let nothing_thins_it = !p.vertex_alpha
        && p.material_alpha.unwrap_or(1.0) >= 1.0
        && !p.alpha_controlled
        && !p.unlit
        && !p.decal
        && !p.refract
        && !p.hair
        && !p.env_window;
    if mode == NifAlpha::Blend && source_over && nothing_thins_it && diffuse_opaque() {
        NifAlpha::Opaque
    } else {
        mode
    }
}

/// What becomes of a shape's own height map.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GameHeight {
    /// Drawn: the shape passes the gate and the file loads.
    Drawn,
    /// Left flat, with the reason: a [`fnv_pbr::height::HeightSkip`] name, or
    /// `no-texture-coordinates`.
    Flat(&'static str),
    /// The shape may draw it, but the file is `missing` (neither in the pack nor, with
    /// `--data`, the game) or `does-not-load` (with the loader's reason).
    NotLoaded(&'static str, Option<String>),
    /// Slot 3 is set, but the shader has no parallax flag (or is unlit): never read.
    NotAsked,
}

impl GameHeight {
    pub fn result(&self) -> &'static str {
        match self {
            GameHeight::Drawn => "drawn",
            GameHeight::Flat(_) => "flat",
            GameHeight::NotLoaded(..) => "not-loaded",
            GameHeight::NotAsked => "not-asked",
        }
    }

    pub fn reason(&self) -> &'static str {
        match self {
            GameHeight::Drawn => "drawn",
            GameHeight::Flat(r) | GameHeight::NotLoaded(r, _) => r,
            GameHeight::NotAsked => "no-parallax-flag",
        }
    }
}

/// The gate's inputs for a lit shape drawn with `alpha`: tangents can be made where the mesh
/// has texture coordinates and normals (Bevy's tangent generation needs both; nvf-assets
/// `tangents.rs`), the alpha-tested switch off (its default), no holes (a NIF's material has
/// none when built).
pub fn gate_inputs(s: &Shape, alpha: NifAlpha) -> HeightInputs {
    HeightInputs {
        unlit: s.props.unlit,
        refract: s.props.refract,
        holes: false,
        alpha: alpha.class(),
        mask_switch: false,
        double_sided: s.props.double_sided,
        decal: s.props.decal,
        tangents: s.has_uv && s.has_normals,
    }
}

/// The decision on a shape with slot 3 set. `alpha` is asked only for a shape with the flag;
/// `file` only for one that passes the gate, and says whether the height file loads: `None`
/// missing, `Some(Err)` refused by the loader. Mirrors the order of nvf-assets
/// `nif_spawn::shape_material_inner` (the slot, texture coordinates, the gate before tangents,
/// then the gate with them) and `authored::apply_game_height` (drawn, flat, not loaded).
pub fn game_height(s: &Shape, alpha: impl FnOnce() -> NifAlpha, file: impl FnOnce() -> Option<Result<(), String>>) -> GameHeight {
    if game_height_slot(&s.props.textures, s.props.parallax, s.props.unlit).is_none() {
        return GameHeight::NotAsked;
    }
    if !s.has_uv {
        return GameHeight::Flat("no-texture-coordinates");
    }
    if let Err(why) = height_gate(&gate_inputs(s, alpha())) {
        return GameHeight::Flat(why.name());
    }
    match file() {
        None => GameHeight::NotLoaded("missing", None),
        Some(Err(why)) => GameHeight::NotLoaded("does-not-load", Some(why)),
        Some(Ok(())) => GameHeight::Drawn,
    }
}

/// One texture of the pack outside `textures\pbr\`.
#[derive(Clone, Debug)]
struct TextureRow {
    path: String,
    /// With `--data`: among the game's files.
    in_game: Option<bool>,
    role: Role,
    loads: Result<Loaded, String>,
}

/// One shape with slot 3 set.
#[derive(Clone, Debug)]
struct HeightRow {
    nif: String,
    shape: String,
    height: String,
    diffuse: String,
    verdict: GameHeight,
}

/// One landscape diffuse.
#[derive(Clone, Debug)]
struct GroundRow {
    path: String,
    in_game: Option<bool>,
    /// `authored-set` when an authored set covers it, else the [`GroundAlpha`] verdict.
    verdict: String,
    detail: Option<String>,
}

/// The survey's findings.
pub struct Survey {
    folders: Vec<String>,
    archives: Vec<String>,
    broken_archives: Vec<String>,
    data: Option<String>,
    nifs: usize,
    nif_errors: Vec<(String, String)>,
    shapes: usize,
    textures: Vec<TextureRow>,
    heights: Vec<HeightRow>,
    ground: Vec<GroundRow>,
    authored: Option<(pbr_check::PackCheck, Vec<(String, String)>)>,
    unread: BTreeMap<String, Vec<String>>,
    /// The ground diffuses were told by the LTEX records (`ltex`) or by folder (`folder`).
    ground_by: &'static str,
    ltex_diffuses: Option<usize>,
    plugins: Vec<String>,
    plugins_dropped: Vec<String>,
}

/// Survey the mounted pack (`m`) with the NIF `schema`.
pub fn survey(m: &Mounts, schema: &Schema) -> Survey {
    let pack = &m.pack;
    let game = m.game.as_ref();
    let all = pack.paths(|k| k.starts_with("textures\\") || k.starts_with("meshes\\"));
    let nif_paths: Vec<&String> = all.iter().filter(|k| k.starts_with("meshes\\") && k.ends_with(".nif")).collect();
    let texture_paths: Vec<&String> = all.iter().filter(|k| k.starts_with("textures\\")).collect();
    let in_game = |p: &str| game.map(|g| g.exists(p));
    let exists = |p: &str| pack.exists(p) || game.is_some_and(|g| g.exists(p));

    // The NIFs, one at a time per worker; only their shapes are kept.
    let parsed: Vec<(String, Result<Vec<Shape>, String>)> = nif_paths
        .par_iter()
        .map(|p| {
            let shapes = match whole(pack, p) {
                Some(bytes) => nif_shapes(&bytes, schema),
                None => Err("cannot be read".to_string()),
            };
            ((*p).clone(), shapes)
        })
        .collect();
    let mut nif_errors = Vec::new();
    let mut refs: BTreeSet<String> = BTreeSet::new();
    let mut shapes = 0;
    let mut heights = Vec::new();
    // Per diffuse: every texel opaque (asked for blended shapes only); per height file: loads.
    let mut opaque: HashMap<String, bool> = HashMap::new();
    let mut loads: HashMap<String, Option<Result<(), String>>> = HashMap::new();
    for (nif, result) in parsed {
        let list = match result {
            Ok(l) => l,
            Err(e) => {
                nif_errors.push((nif, e));
                continue;
            }
        };
        for s in list {
            shapes += 1;
            refs.extend(shape_reads(&s.props));
            let Some(slot3) = s.props.textures.get(3).filter(|t| !t.is_empty()) else { continue };
            let height = fnv_vfs::texture_path(slot3);
            let diffuse = s.props.textures.first().filter(|t| !t.is_empty()).map(|d| fnv_vfs::texture_path(d)).unwrap_or_default();
            let verdict = game_height(
                &s,
                || {
                    shape_alpha(&s, || {
                        *opaque.entry(diffuse.clone()).or_insert_with(|| {
                            let bytes = whole(pack, &diffuse).or_else(|| game.and_then(|g| whole(g, &diffuse)));
                            bytes.and_then(|b| fnv_dds::alpha_all_opaque(&b)).unwrap_or(false)
                        })
                    })
                },
                || {
                    loads
                        .entry(height.clone())
                        .or_insert_with(|| {
                            if pack.exists(&height) {
                                Some(head(pack, &height, pbr_check::DDS_HEAD_LEN).ok_or_else(|| "cannot be read".to_string()).and_then(|(h, len)| load_check(&h, len, Role::Linear).map(|_| ())))
                            } else {
                                // A game file is taken to load: the game's own do.
                                exists(&height).then_some(Ok(()))
                            }
                        })
                        .clone()
                },
            );
            heights.push(HeightRow { nif: nif.clone(), shape: s.name.clone(), height, diffuse, verdict });
        }
    }

    // The authored sets: the pack's index, `pbr check` over its files.
    let pbr_paths: Vec<&String> = texture_paths.iter().copied().filter(|k| k.starts_with(PBR_DIR)).collect();
    let index = PbrIndex::build(pbr_paths.iter().map(|s| s.as_str()));
    let authored = (!pbr_paths.is_empty()).then(|| {
        let mut orm_refused = Vec::new();
        let inputs: Vec<(String, Vec<u8>, u64)> = pbr_paths
            .iter()
            .map(|p| {
                let n = pbr_check::head_len(p);
                let (h, len) = match n {
                    Some(0) => (Vec::new(), head(pack, p, 0).map_or(0, |(_, l)| l)),
                    Some(n) => head(pack, p, n).unwrap_or_default(),
                    None => whole(pack, p).map(|b| {
                        let l = b.len() as u64;
                        (b, l)
                    }).unwrap_or_default(),
                };
                if classify(p).is_some_and(|(_, m)| m == Member::Orm) {
                    if let Some(why) = DdsHeader::parse(&h).ok().and_then(|hd| hd.format().ok()).and_then(fnv_pbr::orm_refusal) {
                        orm_refused.push(((*p).clone(), why));
                    }
                }
                ((*p).clone(), h, len)
            })
            .collect();
        (pbr_check::check_pack(inputs), orm_refused)
    });

    // Landscape diffuses: those the LTEX records name, when they were read; else by folder:
    // under textures\landscape\ (not its LOD folder), no map suffix, named by no pack NIF
    // (those are object textures: rocks, rubble).
    let mut ground = Vec::new();
    let mut ground_set = BTreeSet::new();
    for p in &texture_paths {
        let is_ground = match &m.ground_list {
            Some(list) => list.contains(p.as_str()),
            None => p.starts_with(LANDSCAPE_DIR) && !p.starts_with(LANDSCAPE_LOD_DIR) && suffix_of(p) == "(none)" && !refs.contains(p.as_str()),
        };
        if !is_ground {
            continue;
        }
        ground_set.insert((*p).clone());
        let (verdict, detail) = if index.lookup(p).is_some() {
            ("authored-set".to_string(), Some("an authored set covers this layer, so its alpha is not read".to_string()))
        } else {
            match whole(pack, p).map(|b| ground_alpha(&b)) {
                None => ("unreadable".to_string(), Some("cannot be read".to_string())),
                Some(g) => {
                    let detail = match &g {
                        GroundAlpha::Height { least, most, level } => Some(format!("alpha {least}..{most} on level {level}")),
                        GroundAlpha::Flat { least, most } => Some(format!("alpha {least}..{most}, less than {} apart", fnv_pbr::ground::ALPHA_HEIGHT_RANGE)),
                        GroundAlpha::Refused(why) => Some(why.clone()),
                        _ => None,
                    };
                    (g.name().to_string(), detail)
                }
            }
        };
        ground.push(GroundRow { path: (*p).clone(), in_game: in_game(p), verdict, detail });
    }

    // Every texture outside textures\pbr\: its role and whether it loads.
    let mut textures = Vec::new();
    for p in &texture_paths {
        if p.starts_with(PBR_DIR) {
            continue;
        }
        let role = Role::of(p);
        let loads = if p.ends_with(".dds") {
            head(pack, p, pbr_check::DDS_HEAD_LEN).ok_or_else(|| "cannot be read".to_string()).and_then(|(h, len)| load_check(&h, len, role))
        } else {
            Err("not a DDS file (the engine loads DDS textures only)".to_string())
        };
        textures.push(TextureRow { path: (*p).clone(), in_game: in_game(p), role, loads });
    }

    // Files nothing reads.
    let mut unread: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for p in &texture_paths {
        let read = if p.starts_with(PBR_DIR) {
            match classify(p) {
                None | Some((_, Member::Albedo)) => false,
                Some((stem, _)) => index.get(&stem).is_some_and(|s| s.state() != SetState::Incomplete),
            }
        } else {
            refs.contains(p.as_str()) || in_game(p) == Some(true) || ground_set.contains(p.as_str())
        };
        if !read {
            unread.entry(suffix_of(p)).or_default().push((*p).clone());
        }
    }

    Survey {
        folders: m.folders.iter().map(|f| f.display().to_string()).collect(),
        archives: m.archives.iter().map(|(_, p)| p.display().to_string()).collect(),
        broken_archives: pack.broken_archives().iter().map(|(n, why)| format!("{n}: {why}")).collect(),
        data: game.map(|g| g.data_dir().display().to_string()),
        nifs: nif_paths.len(),
        nif_errors,
        shapes,
        textures,
        heights,
        ground,
        authored,
        unread,
        ground_by: if m.ground_list.is_some() { "ltex" } else { "folder" },
        ltex_diffuses: m.ground_list.as_ref().map(BTreeSet::len),
        plugins: m.plugins.clone(),
        plugins_dropped: m.plugins_dropped.clone(),
    }
}

/// Counts by key, sorted by count (highest first), then key.
fn ranked<'a>(keys: impl Iterator<Item = &'a str>) -> Vec<(&'a str, usize)> {
    let mut m: BTreeMap<&str, usize> = BTreeMap::new();
    for k in keys {
        *m.entry(k).or_default() += 1;
    }
    let mut v: Vec<(&str, usize)> = m.into_iter().collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    v
}

fn counts_json(v: &[(&str, usize)]) -> Value {
    Value::Object(v.iter().map(|(k, n)| (k.to_string(), json!(n))).collect::<Map<String, Value>>())
}

impl Survey {
    fn replacers(&self) -> impl Iterator<Item = &TextureRow> {
        self.textures.iter().filter(|t| t.in_game == Some(true))
    }

    /// The `fnv.pbr.survey/1` document.
    pub fn json(&self) -> Value {
        let texture = |t: &TextureRow| {
            let l = t.loads.as_ref().ok();
            json!({
                "path": t.path,
                "in_game": t.in_game,
                "role": match t.role { Role::Colour => "colour", Role::Normal => "normal", Role::Linear => "linear" },
                "loads": t.loads.is_ok(),
                "why": t.loads.as_ref().err(),
                "format": l.map(|l| l.format.clone()),
                "width": l.map(|l| l.width),
                "height": l.map(|l| l.height),
                "levels": l.map(|l| l.levels),
            })
        };
        let refused: Vec<&str> = self.textures.iter().filter_map(|t| t.loads.as_ref().err().map(String::as_str)).collect();
        let heights: Vec<Value> = self
            .heights
            .iter()
            .map(|h| {
                json!({
                    "nif": h.nif, "shape": h.shape, "height_map": h.height, "diffuse": h.diffuse,
                    "result": h.verdict.result(), "reason": h.verdict.reason(),
                    "detail": match &h.verdict { GameHeight::NotLoaded(_, d) => d.clone(), _ => None },
                })
            })
            .collect();
        let by = |r: &str| ranked(self.heights.iter().filter(|h| h.verdict.result() == r).map(|h| h.verdict.reason()));
        let ground: Vec<Value> = self.ground.iter().map(|g| json!({"path": g.path, "in_game": g.in_game, "result": g.verdict, "detail": g.detail})).collect();
        let authored = self.authored.as_ref().map(|(pack, orm)| {
            let doc = pack.json(json!(null));
            let codes = ranked(pack.findings().iter().map(|f| f.code));
            json!({
                "totals": doc["totals"],
                "findings_by_code": counts_json(&codes),
                "findings": doc["findings"],
                "engine_refuses_orm": orm.iter().map(|(p, why)| json!({"path": p, "why": why})).collect::<Vec<_>>(),
            })
        });
        let unread: Map<String, Value> = self
            .unread
            .iter()
            .map(|(k, v)| (k.clone(), json!({"count": v.len(), "examples": v.iter().take(JSON_EXAMPLES).collect::<Vec<_>>()})))
            .collect();
        json!({
            "schema": SCHEMA,
            "packs": self.folders,
            "archives": self.archives,
            "broken_archives": self.broken_archives,
            "data": self.data,
            "nifs": {"total": self.nifs, "unreadable": self.nif_errors.len(), "errors": self.nif_errors.iter().map(|(p, e)| json!({"path": p, "error": e})).collect::<Vec<_>>(), "shapes": self.shapes},
            "textures": {
                "total": self.textures.len(),
                "replacers": self.data.as_ref().map(|_| self.replacers().count()),
                "replacers_refused": self.data.as_ref().map(|_| self.replacers().filter(|t| t.loads.is_err()).count()),
                "loads": self.textures.iter().filter(|t| t.loads.is_ok()).count(),
                "refused": refused.len(),
                "refused_by_reason": counts_json(&ranked(refused.into_iter())),
                "files": self.textures.iter().map(texture).collect::<Vec<_>>(),
            },
            "game_heights": {
                "shapes": self.heights.len(),
                "drawn": self.heights.iter().filter(|h| h.verdict == GameHeight::Drawn).count(),
                "flat": counts_json(&by("flat")),
                "not_loaded": counts_json(&by("not-loaded")),
                "not_asked": self.heights.iter().filter(|h| h.verdict == GameHeight::NotAsked).count(),
                "nifs_drawing": self.heights.iter().filter(|h| h.verdict == GameHeight::Drawn).map(|h| h.nif.as_str()).collect::<BTreeSet<_>>().len(),
                "shapes_list": heights,
            },
            "ground": {
                "told_by": self.ground_by,
                "ltex_diffuses": self.ltex_diffuses,
                "plugins": self.plugins,
                "plugins_dropped": self.plugins_dropped,
                "diffuses": self.ground.len(),
                "heights": self.ground.iter().filter(|g| g.verdict == "height").count(),
                "by_result": counts_json(&ranked(self.ground.iter().map(|g| g.verdict.as_str()))),
                "files": ground,
            },
            "authored": authored,
            "unread": {"files": self.unread.values().map(Vec::len).sum::<usize>(), "by_suffix": unread},
        })
    }

    /// The text report: one block per group.
    pub fn text(&self) -> String {
        use std::fmt::Write;
        let mut o = String::new();
        let examples = |v: &mut dyn Iterator<Item = String>| v.take(TEXT_EXAMPLES).collect::<Vec<_>>().join(", ");
        let _ = writeln!(o, "pbr survey: {} pack folder(s), {} archive(s); {} NIFs ({} unreadable), {} shapes; {} textures", self.folders.len(), self.archives.len(), self.nifs, self.nif_errors.len(), self.shapes, self.textures.len() + self.authored.as_ref().map_or(0, |(p, _)| p.files.len()));
        let _ = writeln!(o, "game data: {}", self.data.as_deref().unwrap_or("not given (--data): replacers and game files are not told apart"));
        for b in &self.broken_archives {
            let _ = writeln!(o, "warning: damaged archive (the engine refuses to start with it): {b}");
        }
        for (p, e) in self.nif_errors.iter().take(TEXT_EXAMPLES) {
            let _ = writeln!(o, "warning: NIF not read: {p}: {e}");
        }

        let _ = writeln!(o, "\n1. Textures outside textures\\pbr\\ (does the engine's loader take them)");
        let loads = self.textures.iter().filter(|t| t.loads.is_ok()).count();
        if self.data.is_some() {
            let r: Vec<&TextureRow> = self.replacers().collect();
            let _ = writeln!(o, "   replacers of the game's textures: {} ({} load, {} refused); new paths: {}", r.len(), r.iter().filter(|t| t.loads.is_ok()).count(), r.iter().filter(|t| t.loads.is_err()).count(), self.textures.len() - r.len());
        }
        let _ = writeln!(o, "   all: {} ({loads} load, {} refused)", self.textures.len(), self.textures.len() - loads);
        for (why, n) in ranked(self.textures.iter().filter_map(|t| t.loads.as_ref().err().map(String::as_str))) {
            let ex = examples(&mut self.textures.iter().filter(|t| t.loads.as_ref().err().is_some_and(|e| e == why)).map(|t| t.path.clone()));
            let _ = writeln!(o, "   refused {n:>5}  {why}  e.g. {ex}");
        }

        let _ = writeln!(o, "\n2. Game height maps (texture-set slot 3) per NIF shape");
        let drawn = self.heights.iter().filter(|h| h.verdict == GameHeight::Drawn).count();
        let nifs_drawing = self.heights.iter().filter(|h| h.verdict == GameHeight::Drawn).map(|h| h.nif.as_str()).collect::<BTreeSet<_>>().len();
        let _ = writeln!(o, "   shapes with slot 3: {}; drawn {drawn} (in {nifs_drawing} NIFs)", self.heights.len());
        for r in ["flat", "not-loaded", "not-asked"] {
            for (why, n) in ranked(self.heights.iter().filter(|h| h.verdict.result() == r).map(|h| h.verdict.reason())) {
                let ex = examples(&mut self.heights.iter().filter(|h| h.verdict.result() == r && h.verdict.reason() == why).map(|h| format!("{} [{}]", h.nif, h.shape)));
                let _ = writeln!(o, "   {r:<10} {n:>5}  {why}  e.g. {ex}");
            }
        }

        match self.ltex_diffuses {
            Some(n) => {
                let _ = writeln!(o, "\n3. Ground packs: the pack's textures among the {n} landscape diffuses the LTEX records of {} plugin(s) name", self.plugins.len());
            }
            None => {
                let _ = writeln!(o, "\n3. Ground packs: landscape diffuses told by folder (textures\\landscape\\, not lod\\, no map suffix, no pack NIF names them; --data with a master reads the LTEX records instead)");
            }
        }
        for d in self.plugins_dropped.iter().take(TEXT_EXAMPLES) {
            let _ = writeln!(o, "   plugin left out: {d}");
        }
        let _ = writeln!(o, "   diffuses: {}; alpha read as terrain height: {}", self.ground.len(), self.ground.iter().filter(|g| g.verdict == "height").count());
        for (v, n) in ranked(self.ground.iter().map(|g| g.verdict.as_str())) {
            let ex = examples(&mut self.ground.iter().filter(|g| g.verdict == v).map(|g| g.path.clone()));
            let _ = writeln!(o, "   {v:<16} {n:>5}  e.g. {ex}");
        }

        let _ = writeln!(o, "\n4. Authored sets (textures\\pbr\\)");
        match &self.authored {
            None => {
                let _ = writeln!(o, "   none");
            }
            Some((pack, orm)) => {
                let c = pack.index.counts();
                let _ = writeln!(o, "   sets: {} ({} authored, {} height only, {} incomplete); files {}; pbr check: {} errors, {} warnings", c.sets, c.authored, c.height_only, c.incomplete, pack.files.len(), pack.errors(), pack.warnings());
                for (code, n) in ranked(pack.findings().iter().map(|f| f.code)) {
                    let ex = examples(&mut pack.findings().iter().filter(|f| f.code == code).map(|f| f.path.clone()));
                    let _ = writeln!(o, "   {code:<26} {n:>5}  e.g. {ex}");
                }
                if !orm.is_empty() {
                    let _ = writeln!(o, "   _orm the engine refuses: {}  e.g. {}", orm.len(), examples(&mut orm.iter().map(|(p, w)| format!("{p} {w}"))));
                }
            }
        }

        let _ = writeln!(o, "\n5. Files nothing reads (no pack NIF names them{}; not a ground diffuse; not a member of an active set)", if self.data.is_some() { ", not a game texture path" } else { "" });
        let total: usize = self.unread.values().map(Vec::len).sum();
        let _ = writeln!(o, "   files: {total}");
        let mut by: Vec<(&String, &Vec<String>)> = self.unread.iter().collect();
        by.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then(a.0.cmp(b.0)));
        for (suffix, v) in by {
            let _ = writeln!(o, "   {suffix:<16} {:>5}  e.g. {}", v.len(), examples(&mut v.iter().cloned()));
        }
        o
    }
}

#[cfg(test)]
#[path = "pbr_survey_tests.rs"]
mod tests;
