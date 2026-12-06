// Physical Volumetric Cloud Raymarch & 8 km Cirrus Layer (cloud_archetypes.rs;
// Bauer, SIGGRAPH 2019, slides
// 14–18, 28–35, 64) [documented: cited paper]. Clean-room implementation for Physical
// lighting only; display-value / Enhanced lighting never binds or executes this module.
//
// Reads:
// - `@group(2) @binding(0)`: `CloudArchetypeUniform` (weights, drift/span, domain, physical lighting)
// - `@group(2) @binding(1)`: 512×512×4 RGBA8 weather-archetype cloud map array (fair and broken layers:
//   R=percentile P, G=vigour V, A=cirrus; overcast and storm layers: R=cov, G=top, B=type, A=cirrus)
// - `@group(2) @binding(2)`: 128×8 RGBA8 height LUT: rows 0..3 height-density / softness / curl-wisp /
//   ambient (overcast and storm), rows 4..7 threshold raise / softness / wisp share / ambient (fair and broken)
// - `@group(2) @binding(3)`: 256x256 RGBA8 tileable 2D displacement map with its level chain: RG a
//   divergence-free curl vector, B an unrelated scalar (the vertical part), A spare
// - `@group(2) @binding(4)`: repeat trilinear sampler
// - `@group(2) @binding(5)`: clamp-to-edge linear sampler
// - `@group(2) @binding(6)`: 128^3 R8 shape volume of the fair and broken layers (what is removed)
// - `@group(2) @binding(7)`: 64^3 RGBA8 detail volume of the fair and broken layers (what is
//   removed: R and G wisps, B and A billows); both read with the trace's sampler, which repeats
//   in all three axes
// Plus the shared 3D Perlin-Worley base noise (128^3) and 3D Worley erosion (32^3) passed in
// from `medium_trace.wesl`, which the overcast and storm layers read.

struct CloudArchetypeUniform {
    // [w0_fair, w1_broken, w2_overcast, w3_storm], sum == 1.0 (generic WTHR metrics).
    weights: vec4<f32>,
    // xy: wrapped drift UV, z: 1.0 / ARCHETYPE_WORLD_SPAN, w: live WTHR cover amount [0, 1].
    map_xform: vec4<f32>,
    // x: cloud base altitude (Bevy y), y: layer thickness, z: bent shell radius R, w: horizon fade end.
    domain: vec4<f32>,
    // xyz: unit light direction (sun or moon), w: daylight visibility [0, 1].
    light_dir: vec4<f32>,
    // rgb: physical direct sun/moon colour, w: elapsed clock (seconds) for subtle convective boil.
    sun_color: vec4<f32>,
    // rgb: physical zenith sky colour, w: active (> 0.5).
    sky_upper: vec4<f32>,
    // rgb: physical horizon sky colour, w: cirrus intensity [0, 1].
    sky_horizon: vec4<f32>,
    // rgb: warm Mojave desert ground-bounce radiance, w: extinction density multiplier.
    ground_bounce: vec4<f32>,
    // rgb: linear lightning flash glow from `SkyState::flash`, w: overcast/storm billow gain.
    flash: vec4<f32>,
    // xyz: world-space center of active lightning strike inside the cloud shell (Bauer 2019 slide 40),
    // w: inverse exponential decay radius.
    flash_pos: vec4<f32>,
    // xy: the map's drift in world units, not wrapped to the map's span (wrapped far beyond it),
    // for the noise and the curl, whose periods do not divide the span; zw unused.
    wind: vec4<f32>,
    // The fair and broken layers (cloud_archetypes.rs `shape_params`): y the threshold on their
    // percentile map, z the window over which the coverage rises above it; x the contrast of
    // the blended percentile (1.0); w unused.
    shape: vec4<f32>,
    // The fair and broken layers: xy the column's top at vigour 0 and 1 (a share of the layer),
    // zw the cloud type (height-LUT row, 0..1) at vigour 0 and 1.
    shape2: vec4<f32>,
    // The fair and broken layers: x how far the shape noise carves, y and z the detail volume's
    // means as wisps and as billows (what the taps without a detail lookup use), w the stops
    // between the thinnest density and the core.
    carve: vec4<f32>,
    // LAB (NVF_CLOUD_LAB): x light model (0 slab, 1 octave sum, 2 two octaves with a
    // back-scatter floor), y the edge ramp when > 0, z the sun march's reach, w the second
    // octave's share of the optical depth.
    lab0: vec4<f32>,
    // LAB: x detail carve gain, y ambient gain, z direct gain, w the height bend's gain.
    lab1: vec4<f32>,
    // LAB: x the back-scatter floor of light 2, y the reach of the taps straight up and down,
    // z the curl displacement's gain, w the sky light left under the thickest cloud.
    lab2: vec4<f32>,
    // LAB light 2: x and y the two octaves' lobes (g), z the second octave's weight, w the
    // cap on a lobe's peak toward the sun.
    lab3: vec4<f32>,
    // LAB light 2: gains on the zenith, the horizon ring, the ground and the low-sun veil.
    lab4: vec4<f32>,
    // LAB: x the in-cloud step as a share of the base step, y how fast the depth toward the
    // sun also dims the ambient, z the detail carve's rescale (0 a plain difference, 1 a full
    // rescale), w the cirrus layer's strength.
    lab5: vec4<f32>,
    // LAB: x cirrus mip delta, y cirrus bend gain, z shadow mode (0 legacy 6-tap, 1 blurred shadow
    // field + 2 local taps, 2 blurred shadow field + 1 local tap), w local billow shadow gain.
    lab6: vec4<f32>,
    // LAB: x 3rd deep diffusion octave attenuation (att2), y 3rd octave weight (w2),
    // z crown edge ramp (edgetop), w base edge ramp (edgebot).
    lab7: vec4<f32>,
    // LAB: x vigour tower exponent (tower), y shape-volume vertical stretch (yshape),
    // z phase mode (0 dual HG, 1 Draine + soft g1), w far horizon haze assist (farhaze).
    lab8: vec4<f32>,
}

struct ArchCloudSample {
    colour: vec3<f32>,
    transmittance: f32,
    hit_distance: f32,
}

@group(2) @binding(0) var<uniform> vc_arch: CloudArchetypeUniform;
@group(2) @binding(1) var vc_archetypes: texture_2d_array<f32>;
@group(2) @binding(2) var vc_height_lut: texture_2d<f32>;
@group(2) @binding(3) var vc_curl_map: texture_2d<f32>;
@group(2) @binding(4) var vc_repeat_sampler: sampler;
@group(2) @binding(5) var vc_clamp_sampler: sampler;
@group(2) @binding(6) var vc_shape_volume: texture_3d<f32>;
@group(2) @binding(7) var vc_detail_volume: texture_3d<f32>;
@group(2) @binding(8) var vc_shadow_field: texture_2d<f32>;

const ARCH_PI: f32 = 3.14159265;

fn nvf_archetype_active() -> bool {
    return vc_arch.sky_upper.w > 0.5 && vc_arch.map_xform.w > 0.002;
}

// The sky's light from above on the clouds (zenith and horizon colours), graded by a visual
// preset's sky brightness and saturation (`sky_preset`: x brightness, y saturation, both 1
// unchanged) once at the start of `nvf_trace_archetype_clouds`, as volumetric_clouds.rs `inputs`
// grades the light from above for the plain volume and sky.rs `apply_sky_color_preset` the dome.
// The ground's bounce, the sun and moon on the clouds and the clouds' own colour are not graded.
// The cloud IBL (cloud_ibl.wesl) reads the ungraded uniform: physical_ibl.rs scales the whole
// environment map by the preset instead (`ibl_preset_scale`). [design, #5593]
var<private> arch_sky_upper: vec3<f32>;
var<private> arch_sky_horizon: vec3<f32>;

fn arch_sky_grade(rgb: vec3<f32>, sky_preset: vec2<f32>) -> vec3<f32> {
    if sky_preset.x == 1.0 && sky_preset.y == 1.0 {
        return rgb;
    }
    let luma = dot(rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
    return max(vec3<f32>(luma) + (rgb - vec3<f32>(luma)) * sky_preset.y, vec3<f32>(0.0)) * sky_preset.x;
}

fn nvf_archetype_horizon_colour(sky_preset: vec2<f32>) -> vec3<f32> {
    return arch_sky_grade(vc_arch.sky_horizon.rgb, sky_preset);
}

// Bent spherical shell height above the cloud base (`y_above`), matching NVForever's horizon bend.
fn arch_above(pos: vec3<f32>, cam_xz: vec2<f32>) -> f32 {
    let d = pos.xz - cam_xz;
    let drop = dot(d, d) / (2.0 * max(vc_arch.domain.z, 1.0));
    return pos.y - vc_arch.domain.x + drop;
}

// Solve curved shell intersection `arch_above(origin + t * dir) == target_h` -> (has_hit, t0, t1).
fn arch_shell_roots(origin: vec3<f32>, dir: vec3<f32>, target_h: f32) -> vec3<f32> {
    let twice_r = 2.0 * max(vc_arch.domain.z, 1.0);
    let a = dot(dir.xz, dir.xz) / twice_r;
    let b = dir.y;
    let c = (origin.y - vc_arch.domain.x) - target_h;
    if abs(a) < 1e-10 {
        if abs(b) < 1e-6 {
            return vec3<f32>(0.0, 0.0, 0.0);
        }
        let t = -c / b;
        return vec3<f32>(1.0, t, t);
    }
    let disc = b * b - 4.0 * a * c;
    if disc < 0.0 {
        return vec3<f32>(0.0, 0.0, 0.0);
    }
    let s = sqrt(disc);
    let inv = 0.5 / a;
    let r0 = (-b - s) * inv;
    let r1 = (-b + s) * inv;
    return vec3<f32>(1.0, min(r0, r1), max(r0, r1));
}

fn arch_remap(v: f32, lo: f32, hi: f32) -> f32 {
    return clamp((v - lo) / max(hi - lo, 1e-4), 0.0, 1.0);
}

// Henyey-Greenstein phase function normalized so isotropic == 1.0 (4*pi*p).
// Draine's phase function at Jendersie and d'Eon's fit for 10 um droplets (g 0.5557, alpha
// 21.99), isotropic = 1: the wide lobe of cloud droplets, peak 14 toward the sun.
fn arch_draine(mu: f32) -> f32 {
    let d = 1.3088 - 1.1114 * mu;
    return 0.6912 / (d * sqrt(d)) * (1.0 + 21.99 * mu * mu) / 12.857;
}

fn arch_hg(cos_t: f32, g: f32) -> f32 {
    let g2 = g * g;
    let denom = max(1.0 + g2 - 2.0 * g * cos_t, 0.015);
    return (1.0 - g2) / (denom * sqrt(denom));
}

// Sample the crossfaded 512×512×4 weather-archetype cloud map at world XZ with explicit mip.
fn arch_sample_map(world_xz: vec2<f32>, mip: f32) -> vec4<f32> {
    let uv = world_xz * vc_arch.map_xform.z + vc_arch.map_xform.xy;
    let w = vc_arch.weights;
    var acc = vec4<f32>(0.0);
    if w.x > 0.005 {
        acc += w.x * textureSampleLevel(vc_archetypes, vc_repeat_sampler, uv, 0, mip);
    }
    if w.y > 0.005 {
        acc += w.y * textureSampleLevel(vc_archetypes, vc_repeat_sampler, uv, 1, mip);
    }
    if w.z > 0.005 {
        acc += w.z * textureSampleLevel(vc_archetypes, vc_repeat_sampler, uv, 2, mip);
    }
    if w.w > 0.005 {
        acc += w.w * textureSampleLevel(vc_archetypes, vc_repeat_sampler, uv, 3, mip);
    }
    return acc;
}

// Coverage, top and cloud type at world XZ, as (x, y, z), blended by the weights [design].
// The fair and broken layers hold a percentile P (R) and the vigour V (G): their coverage is P
// against the threshold the CPU derives from the weather's cloud amount, their top and type
// come from V through the uniform. The overcast and storm layers hold a baked coverage, top and
// type, scaled by the cloud amount as before.
fn arch_sample_shape(world_xz: vec2<f32>, mip: f32) -> vec3<f32> {
    let uv = world_xz * vc_arch.map_xform.z + vc_arch.map_xform.xy;
    let w = vc_arch.weights;
    var acc = vec3<f32>(0.0);
    var pv = vec2<f32>(0.0);
    var w_cells: f32 = 0.0;
    if w.x > 0.005 {
        pv += w.x * textureSampleLevel(vc_archetypes, vc_repeat_sampler, uv, 0, mip).rg;
        w_cells += w.x;
    }
    if w.y > 0.005 {
        pv += w.y * textureSampleLevel(vc_archetypes, vc_repeat_sampler, uv, 1, mip).rg;
        w_cells += w.y;
    }
    if w_cells > 0.0 {
        pv = pv / w_cells;
        let cov_cells = clamp((pv.x - vc_arch.shape.y) / max(vc_arch.shape.z, 0.01), 0.0, 1.0);
        let top_cells = mix(vc_arch.shape2.x, vc_arch.shape2.y, pv.y);
        let type_cells = mix(vc_arch.shape2.z, vc_arch.shape2.w, pv.y);
        acc += w_cells * vec3<f32>(cov_cells, top_cells, type_cells);
    }
    let cov_gain = mix(0.76, 1.18, smoothstep(0.08, 0.90, vc_arch.map_xform.w));
    if w.z > 0.005 {
        let deck = textureSampleLevel(vc_archetypes, vc_repeat_sampler, uv, 2, mip).rgb;
        acc += w.z * vec3<f32>(clamp(deck.r * cov_gain, 0.0, 1.0), deck.g, deck.b);
    }
    if w.w > 0.005 {
        let anvil = textureSampleLevel(vc_archetypes, vc_repeat_sampler, uv, 3, mip).rgb;
        acc += w.w * vec3<f32>(clamp(anvil.r * cov_gain, 0.0, 1.0), anvil.g, anvil.b);
    }
    return acc;
}

// Thin-medium overcast and storm deck density (`weights.z` overcast + `weights.w` storm),
// carved with the same 128^3 shape + 64^3 detail + 256^2 curl volumes and exponential
// optical-depth ramp as the cell path so storm/overcast ceilings share coherent 3D billow relief,
// dark rain-belly volume, and luminous silver sun-breaks.
fn arch_density_deck(
    pos: vec3<f32>,
    cam_xz: vec2<f32>,
    dist: f32,
    detailed: bool,
    _noise_base: texture_3d<f32>,
    noise_sampler: sampler,
    _noise_erosion: texture_3d<f32>,
) -> vec3<f32> {
    let domain_h = max(vc_arch.domain.y, 1.0);
    let above = arch_above(pos, cam_xz);
    if above <= 0.0 || above >= domain_h {
        return vec3<f32>(0.0, 0.0, 1.0);
    }
    let h_norm = above / domain_h;
    let w = vc_arch.weights;
    let w_deck = max(w.z + w.w, 1e-5);
    let w_storm = clamp(w.w / w_deck, 0.0, 1.0);

    let lean = vec2<f32>(1.0, 0.55) * (2400.0 * h_norm);
    let map_mip = clamp(log2(max(dist / 220000.0, 1.0)), 0.0, 2.5);
    let bulge = textureSampleLevel(
        vc_curl_map,
        vc_repeat_sampler,
        (pos.xz * 0.55 + pos.y * vec2<f32>(0.7, -0.6) + vc_arch.wind.xy) * (1.0 / 54000.0),
        2.0 + map_mip,
    ).rg * 2.0 - 1.0;
    let uv = (pos.xz + lean + bulge * (2200.0 * smoothstep(0.0, 0.25, h_norm))) * vc_arch.map_xform.z + vc_arch.map_xform.xy;
    let cov_gain = mix(0.76, 1.18, smoothstep(0.08, 0.90, vc_arch.map_xform.w));
    var m = vec3<f32>(0.0);
    if w.z > 0.005 {
        let d = textureSampleLevel(vc_archetypes, vc_repeat_sampler, uv, 2, map_mip).rgb;
        m += (w.z / w_deck) * vec3<f32>(clamp(d.r * cov_gain, 0.0, 1.0), d.g, d.b);
    }
    if w.w > 0.005 {
        let a = textureSampleLevel(vc_archetypes, vc_repeat_sampler, uv, 3, map_mip).rgb;
        m += (w.w / w_deck) * vec3<f32>(clamp(a.r * cov_gain, 0.0, 1.0), a.g, a.b);
    }
    let cov = clamp(m.x, 0.0, 1.0);
    if cov <= 0.02 {
        return vec3<f32>(0.0, h_norm, 1.0);
    }
    let local_top = max(mix(0.24, 1.0, m.y), 0.16);
    if h_norm >= local_top {
        return vec3<f32>(0.0, 1.0, 1.0);
    }
    let h_local = clamp(h_norm / local_top, 0.0, 1.0);

    // Rows 0..3 of the height LUT: R profile, G softness, B curl weight, A ambient lift.
    let lut_v = (0.5 + clamp(m.z, 0.0, 1.0) * 3.0) / 8.0;
    let lut = textureSampleLevel(vc_height_lut, vc_clamp_sampler, vec2<f32>(h_local, lut_v), 0.0);
    let amb_h = lut.a;
    let d_prof = clamp(cov * lut.r * 1.12, 0.0, 1.0);
    if d_prof <= 0.015 {
        return vec3<f32>(0.0, h_local, amb_h);
    }

    // Broad undulating storm/overcast billows from the 128^3 shape volume.
    let ov_k = clamp(vc_arch.flash.w, 0.25, 2.5);
    let adv = vec3<f32>(vc_arch.wind.x + lean.x, -vc_arch.sun_color.w * 16.0, vc_arch.wind.y + lean.y);
    let foot = max(dist * ARCH_FOOT_PER_UNIT, 1.0);
    let shape_mip = clamp(log2(foot / ARCH_SHAPE_TEXEL), 0.0, 5.0);
    let n_s = textureSampleLevel(
        vc_shape_volume,
        noise_sampler,
        (pos + adv) * vec3<f32>(0.82, 0.90, 0.82) * ARCH_INV_SHAPE,
        shape_mip,
    ).r;
    let c_s = mix(0.48, 0.54, w_storm) * clamp(0.65 + 0.35 * ov_k, 0.5, 1.4) * n_s;
    let s1 = clamp((d_prof - c_s) / max(1.0 - 0.65 * c_s, 0.25), 0.0, 1.0);
    if s1 <= 0.0 {
        return vec3<f32>(0.0, h_local, amb_h);
    }

    // Turbulent 64^3 billow & wisp underside carving (footprint-matched mip, zero 32^3 erosion).
    var s2 = s1;
    {
        let wisp = clamp(1.0 - smoothstep(0.05, 0.42, h_local), 0.0, 1.0) * 0.65 + (1.0 - smoothstep(0.15, 0.60, s1)) * 0.35;
        let f_bil = clamp(0.55 + 0.65 * s1 - 0.90 * wisp, 0.0, 1.0);
        var n_d = mix(vc_arch.carve.y, vc_arch.carve.z, f_bil);
        let detail_mip = log2(foot / ARCH_DETAIL_TEXEL) + vc_arch.wind.z;
        if detailed && detail_mip < 4.5 {
            var pd = pos + adv;
            let curl_mip = clamp(log2(foot / ARCH_CURL_TEXEL) + 0.5, 0.0, 6.0);
            let c_xz = textureSampleLevel(vc_curl_map, vc_repeat_sampler, (pd.xz + pos.y * vec2<f32>(0.5, 0.4)) * ARCH_INV_CURL, curl_mip).rg * 2.0 - 1.0;
            let body_keep = mix(0.18, 0.85, wisp);
            pd += vec3<f32>(c_xz.x, 0.0, c_xz.y) * (ARCH_WISP_AMP * 0.55 * body_keep);
            let e = textureSampleLevel(vc_detail_volume, noise_sampler, pd * (0.82 * ARCH_INV_DETAIL), max(detail_mip, 0.0));
            let live = mix(mix(e.r, e.g, ARCH_DETAIL_WISP_MIX), mix(e.b, e.a, ARCH_DETAIL_BILLOW_MIX), f_bil);
            n_d = mix(live, n_d, smoothstep(3.0, 4.5, detail_mip));
        }
        let c_d = mix(0.38, 0.68, wisp) * n_d * (ARCH_DETAIL_GAIN * 0.72 * vc_arch.lab1.x);
        s2 = clamp((s1 - c_d) / max(1.0 - 0.55 * c_d, 0.28), 0.0, 1.0);
    }

    // Thin-medium exponential extinction: soft translucent silver breaks where cov is low,
    // weighty turbulent rain-bellies where cov is thick, with undulating cloud base relief so
    // overhead overcast decks never cut off along a flat ceiling plane.
    let z_edge = mix(0.76, 0.44, smoothstep(0.14, 0.68, cov));
    let s3 = clamp(s2 / z_edge, 0.0, 1.0);
    let deck_stops = max(vc_arch.carve.w * 0.86, 3.2);
    let base_undulate = mix(1400.0, 2400.0, w_storm) * n_s;
    let sigma = vc_arch.ground_bounce.w * 1.15 * exp2(-deck_stops * (1.0 - s3))
        * smoothstep(0.0, 0.08, s3) * smoothstep(base_undulate, base_undulate + 1500.0, above);
    return vec3<f32>(sigma, h_local, amb_h);
}

// The fair and broken layers' percentile P, vigour V, and spatial regime R at world XZ, as
// (x, y, z): the two layers mixed by their weights (zero when neither is in play).
fn arch_sample_cells(world_xz: vec2<f32>, mip: f32) -> vec3<f32> {
    let uv = world_xz * vc_arch.map_xform.z + vc_arch.map_xform.xy;
    let w = vc_arch.weights;
    var pvr = vec3<f32>(0.0);
    var w_cells: f32 = 0.0;
    if w.x > 0.005 {
        pvr += w.x * textureSampleLevel(vc_archetypes, vc_repeat_sampler, uv, 0, mip).rgb;
        w_cells += w.x;
    }
    if w.y > 0.005 {
        pvr += w.y * textureSampleLevel(vc_archetypes, vc_repeat_sampler, uv, 1, mip).rgb;
        w_cells += w.y;
    }
    if w_cells <= 0.0 {
        return vec3<f32>(0.0);
    }
    return pvr / w_cells;
}

// One repeat and one texel of the shape volume (128 a side), the detail volume (64 a side) and
// the curl map (256 a side), in world units [design].
const ARCH_INV_SHAPE: f32 = 1.0 / 32768.0;
const ARCH_SHAPE_TEXEL: f32 = 256.0;
const ARCH_INV_DETAIL: f32 = 1.0 / 16384.0;
const ARCH_DETAIL_TEXEL: f32 = 256.0;
const ARCH_INV_CURL: f32 = 1.0 / 32768.0;
const ARCH_CURL_TEXEL: f32 = 128.0;
// The width one sample stands for, per unit of distance: the trace's texel angle at the
// two-fifths buffer (about 110 units at 35,000), until the trace passes its own [design].
const ARCH_FOOT_PER_UNIT: f32 = 0.0032;
// How far the curl map moves the detail lookup where the wisp share is 1, in world units;
// a quarter of it on firm crowns [design; doubled with the thin medium, lab w1].
const ARCH_WISP_AMP: f32 = 1700.0;
// The share of the ramp from a cloud's edge to its core over which a tuft reaches the core's
// extinction [design: tuned by eye, lab f1 and f2, 0.3 to 0.5 gives tufted margins and deep middles,
// 1.0 a soft blur]. With the thin medium this does not make a surface: the core's mean
// free path is about 530 units (cloud_archetypes.rs: 1 / 0.00190 on the fair layer, 1 / 0.00178
// = 560 on the broken one).
const ARCH_EDGE: f32 = 0.45;
// The detail carve's gain [design: tuned by eye, lab t4, w1]: with it the detail tears thin density
// into tufts; in the body the rescale leaves most of the density.
const ARCH_DETAIL_GAIN: f32 = 1.6;
// The share of the detail's G in its wisp value and of A in its billow value; the means in
// `carve.yz` are measured with the same two (cloud_noise.rs) [design].
const ARCH_DETAIL_WISP_MIX: f32 = 0.45;
const ARCH_DETAIL_BILLOW_MIX: f32 = 0.40;
// Below this height over the layer's floor only strong columns reach down: the base's lip, in
// world units, so clouds of every size share one base level [design].
const ARCH_LIP: f32 = 780.0;
// The shortest ramp from a cloud's edge to its core, in units of the profile D [design].
const ARCH_RAMP_FLOOR: f32 = 0.15;

// The fair and broken layers [design]. Returns vec3(extinction, local height 0..1, ambient lift).
//  1. The map's percentile P against the threshold the weather's cloud amount sets.
//  2. Height raises the threshold (the height LUT's R): low down every column above the cut
//     exists and neighbours share one flat base; higher only the map's peaks remain, so a
//     column's top is the map's relief.
//  3. The shape noise is the floor of a rescale: what is deep inside stays whole whatever the
//     noise, the rest breaks into heaps.
//  4. The detail noise erodes thin density only (it leaves 1 at 1): wisps (the detail's R and
//     G, their lookup drawn out by the curl map) where the density is thin and low, billows (B
//     and A) where it is dense and high.
//  5. The result s maps to extinction exponentially, so a ramp that is even in space is even in
//     optical depth: the thin outer part of a cloud is see-through, not a hard edge.
// `detailed` false (far and upward light taps): the detail noise at its mean, no lookup.
// Both volumes store what is removed. Every lookup takes the level of the sample's footprint.
// The shared base and erosion textures are not read here. No coverage floor: a cell just over
// the threshold starts at the thinnest extinction and fades in.
fn arch_density_cells(
    pos: vec3<f32>,
    cam_xz: vec2<f32>,
    dist: f32,
    detailed: bool,
    noise_base: texture_3d<f32>,
    noise_sampler: sampler,
    noise_erosion: texture_3d<f32>,
) -> vec3<f32> {
    let domain_h = max(vc_arch.domain.y, 1.0);
    let above = arch_above(pos, cam_xz);
    if above <= 0.0 || above >= domain_h {
        return vec3<f32>(0.0, 0.0, 1.0);
    }
    let h_norm = above / domain_h;
    // Tops lead downwind: the map and the noise take the same offset, so they lean together.
    let lean = vec2<f32>(1.0, 0.55) * (4200.0 * h_norm);

    // 1. The map.
    let map_mip = clamp(log2(max(dist / 220000.0, 1.0)), 0.0, 2.5);
    // The map is the same all the way up a column, so a cloud cut from it alone is an
    // extrusion with upright walls. A slow curl field that turns with height moves the lookup
    // sideways: bulges, overhangs and undercut flanks.
    let bulge = textureSampleLevel(vc_curl_map, vc_repeat_sampler, (pos.xz * 0.6 + pos.y * vec2<f32>(0.9, -0.7) + vc_arch.wind.xy) * (1.0 / 49152.0), 2.0 + map_mip).rg * 2.0 - 1.0;
    let pv = arch_sample_cells(pos.xz + lean + bulge * (3200.0 * vc_arch.lab1.w * smoothstep(0.0, 0.25, h_norm)), map_mip);
    let p_b = clamp(0.5 + (pv.x - 0.5) * vc_arch.shape.x, 0.0, 1.0);
    let thr = vc_arch.shape.y;
    let inv_w = 1.0 / max(vc_arch.shape.z, 0.01);
    let d_cap = (p_b - thr) * inv_w;
    if d_cap <= 0.0 {
        return vec3<f32>(0.0, h_norm, 1.0);
    }

    // 2. The contour stack (modulated by the independent spatial regime channel B so a single
    // clear sky organically mixes flat-bottomed humilis, towering congestus, and softer lifted
    // corridors via smooth density attenuation — never a hard mid-domain cutoff that aliases steps).
    let tower_exp = max(vc_arch.lab8.x, 0.25);
    let vig = pow(clamp(pv.y, 0.0, 1.0), tower_exp);
    let regime = clamp(pv.z, 0.0, 1.0);
    let top = clamp(mix(vc_arch.shape2.x, vc_arch.shape2.y, vig) * mix(0.84, 1.18, regime), 0.06, 1.0);
    let h_local = h_norm / top;
    if h_local >= 1.0 {
        return vec3<f32>(0.0, 1.0, 1.0);
    }
    let row = clamp(mix(vc_arch.shape2.z, vc_arch.shape2.w, vig) + (regime - 0.5) * 0.44, 0.0, 1.0);
    // Rows 4..7 of the height LUT: R the raise, G the softness z, B the wisp share, A the ambient lift.
    let lut = textureSampleLevel(vc_height_lut, vc_clamp_sampler, vec2<f32>(h_local, (4.5 + row * 3.0) / 8.0), 0.0);
    let amb_h = lut.a;
    let lip = clamp(1.0 - above / ARCH_LIP, 0.0, 1.0);
    // Held just over one: a profile far above the softness pinned the body at full density
    // whatever the shape noise read, and the crowns came out as smooth pillows.
    let d_prof = min(d_cap - (1.0 - thr) * inv_w * max(lut.r, 0.55 * lip * lip), 1.0);
    if d_prof <= 0.0 {
        return vec3<f32>(0.0, h_local, amb_h);
    }
    // The softness: firm crowns, torn bases (the map's lee-side channel is not built yet).
    // Never under one: with (d - c) / (z - c), any profile at or above z is full density
    // whatever the noise reads, so a softness below the profile's ceiling leaves nothing to carve.
    let z_soft = max(0.35 + 1.4 * lut.g, 1.0);
    let wisp = lut.b;

    // 3. The shape noise.
    let adv = vec3<f32>(vc_arch.wind.x + lean.x, -vc_arch.sun_color.w * 18.0, vc_arch.wind.y + lean.y);
    let foot = max(dist * ARCH_FOOT_PER_UNIT, 1.0);
    let shape_mip = clamp(log2(foot / ARCH_SHAPE_TEXEL), 0.0, 5.0);
    let y_stretch = max(vc_arch.lab8.y, 0.35);
    let n_s = textureSampleLevel(vc_shape_volume, noise_sampler, (pos + adv) * vec3<f32>(1.0, y_stretch, 1.0) * ARCH_INV_SHAPE, shape_mip).r;
    let c_s = vc_arch.carve.x * n_s;
    let s1 = clamp((d_prof - c_s) / max(z_soft - c_s, ARCH_RAMP_FLOOR), 0.0, 1.0);
    if s1 <= 0.0 {
        return vec3<f32>(0.0, h_local, amb_h);
    }

    // 4. The detail noise: the core is untouched by it, so the core skips it (and the curl map).
    var s2 = s1;
    var n_d_billow = vc_arch.carve.z;
    {
        // Dense and high: billows. Thin and low: wisps.
        let f_bil = clamp(0.5 + 0.8 * s1 - 1.2 * wisp, 0.0, 1.0);
        var n_d = mix(vc_arch.carve.y, vc_arch.carve.z, f_bil);
        let detail_mip = log2(foot / ARCH_DETAIL_TEXEL) + vc_arch.wind.z;
        if detailed && detail_mip < 4.5 {
            var pd = pos + adv;
            // Two planes of the curl map (across the ground and upright): one plane alone is the
            // same all the way up a column and combs the wisps into vertical streaks.
            // Dense crowns take less curl warp (shape.w = bodywarp) so billows stay sculpted
            // while thin bases and fringes keep wispy shear.
            let curl_mip = clamp(log2(foot / ARCH_CURL_TEXEL) + 0.5, 0.0, 6.0);
            let c_xz = textureSampleLevel(vc_curl_map, vc_repeat_sampler, (pd.xz + pos.y * vec2<f32>(0.55, 0.45)) * ARCH_INV_CURL, curl_mip).rg * 2.0 - 1.0;
            let c_xy = textureSampleLevel(vc_curl_map, vc_repeat_sampler, vec2<f32>(pd.x + pd.z * 0.5, pd.y) * ARCH_INV_CURL, curl_mip).rg * 2.0 - 1.0;
            let body_keep = mix(vc_arch.shape.w, 1.0, wisp) * (1.0 - 0.55 * s1 * (1.0 - wisp));
            pd += vec3<f32>(c_xz.x + 0.5 * c_xy.x, 0.25 * c_xy.y, c_xz.y) * (ARCH_WISP_AMP * vc_arch.lab2.z * body_keep);
            let e = textureSampleLevel(vc_detail_volume, noise_sampler, pd * ARCH_INV_DETAIL, max(detail_mip, 0.0));
            let live = mix(mix(e.r, e.g, ARCH_DETAIL_WISP_MIX), mix(e.b, e.a, ARCH_DETAIL_BILLOW_MIX), f_bil);
            n_d = mix(live, n_d, smoothstep(3.0, 4.5, detail_mip));
        }
        n_d_billow = n_d;
        let c_d = mix(0.60, 0.80, wisp) * n_d * (ARCH_DETAIL_GAIN * vc_arch.lab1.x);
        // The billows crease full-density crowns too (the divisor no longer cancels the carve there).
        s2 = clamp((s1 - c_d) / max(1.0 - vc_arch.lab5.z * c_d, 0.25), 0.0, 1.0);
    }

    // 5. Extinction: each step of s the same factor; the last of it eased to zero; the base fades in.
    // LAB: edgetop/edgebot (> 0) ramp smoothly from soft frayed bases to crisp convective crowns
    // on thick bodies (d_cap high), while small outer/detached fragments (d_cap low) keep a wide
    // translucent ramp so thin edge pieces vary in opacity instead of clamping to opaque cutouts.
    var z_edge = select(select(ARCH_EDGE, vc_arch.lab0.y, vc_arch.lab0.y > 0.0), clamp(1.4 * lut.g, 0.22, 1.0), vc_arch.lab0.y < 0.0);
    if vc_arch.lab7.z > 0.0 && vc_arch.lab7.w > 0.0 {
        let regime_soft = smoothstep(0.55, 0.95, regime) * 0.14;
        let edge_h = mix(vc_arch.lab7.w, vc_arch.lab7.z, smoothstep(0.06, 0.55, h_local)) + regime_soft;
        let body_firm = smoothstep(0.10, 0.55, d_cap);
        z_edge = clamp(mix(max(vc_arch.lab7.w, 0.85), edge_h, body_firm), 0.10, 1.0);
    }
    let s3 = clamp(s2 / max(z_edge, 0.05), 0.0, 1.0);
    // Preserve 3D internal cauliflower density variation inside dense cloud bodies (where s3
    // would otherwise clamp flat to 1.0) while leaving thin outer wisps (s3 < 0.25) untouched,
    // and vary the base ramp with the 128^3 shape field for real hanging underside lobes.
    let core_w = smoothstep(0.25, 0.90, s3);
    let core_mod = mix(1.0, clamp(1.50 - 0.56 * n_s - 0.54 * n_d_billow, 0.34, 1.42), core_w);
    let base_ramp = mix(420.0, 2200.0, n_s);
    let sigma = vc_arch.ground_bounce.w * exp2(-vc_arch.carve.w * (1.0 - s3)) * core_mod
        * smoothstep(0.0, 0.10, s3) * smoothstep(0.0, base_ramp, above);
    return vec3<f32>(sigma, h_local, amb_h);
}

// The share of the sky the overcast and storm layers hold: their density is the deck path's,
// the fair and broken layers' the cell path's.
fn arch_deck_share() -> f32 {
    return clamp(vc_arch.weights.z + vc_arch.weights.w, 0.0, 1.0);
}

// Returns vec3(extinction_density, local_h_norm, ambient_height_lift): the cell path and the
// deck path mixed by the deck's share of the weights; the height and the lift are those of
// whichever path gave the density.
fn arch_sample_density(
    pos: vec3<f32>,
    cam_xz: vec2<f32>,
    dist: f32,
    detailed: bool,
    noise_base: texture_3d<f32>,
    noise_sampler: sampler,
    noise_erosion: texture_3d<f32>,
) -> vec3<f32> {
    let w_deck = arch_deck_share();
    var cells = vec3<f32>(0.0, 0.0, 1.0);
    if w_deck < 0.995 {
        cells = arch_density_cells(pos, cam_xz, dist, detailed, noise_base, noise_sampler, noise_erosion);
        if w_deck <= 0.005 {
            return cells;
        }
    }
    let deck = arch_density_deck(pos, cam_xz, dist, detailed, noise_base, noise_sampler, noise_erosion);
    if w_deck >= 0.995 {
        return deck;
    }
    let above_mix = arch_above(pos, cam_xz);
    let cell_base_blend = mix(1.0, smoothstep(0.0, 2200.0, above_mix), smoothstep(0.20, 0.55, w_deck));
    let part_cells = (1.0 - w_deck) * cells.x * cell_base_blend;
    let part_deck = w_deck * deck.x;
    let total = part_cells + part_deck;
    if total <= 1e-9 {
        return vec3<f32>(0.0, mix(cells.y, deck.y, w_deck), mix(cells.z, deck.z, w_deck));
    }
    return vec3<f32>(total, (part_cells * cells.yz + part_deck * deck.yz) / total);
}

// 6-step exponentially-spaced sun shadow march (tight near taps catch individual 3D Worley
// cauliflower billows and protruding edge tufts!) + 3-octave Bauer multi-scattering lighting.
fn arch_eval_light(
    pos: vec3<f32>,
    dir: vec3<f32>,
    cam_xz: vec2<f32>,
    dist: f32,
    sigma: f32,
    h_local: f32,
    amb_h: f32,
    cos_t: f32,
    jitter: f32,
    noise_base: texture_3d<f32>,
    noise_sampler: sampler,
    noise_erosion: texture_3d<f32>,
) -> vec3<f32> {
    let ldir = vc_arch.light_dir.xyz;
    var tau_sun = 0.0;
    var tau_up = 0.0;
    var tau_macro_dbg = 0.0;
    var tau_local_ao = 0.0;
    if vc_arch.lab6.z >= 0.5 {
        // Blurred macro Cloud Shadow Field + 1-2 short unjittered local billow taps
        // (Bauer 2019 slides 33-36): eliminates 6-tap shadow shimmer inside dark bellies, adds
        // long-range cloud-on-cloud shadows, and drops lighting lookups from 8 to 2-3 per step.
        let domain_h = max(vc_arch.domain.y, 1.0);
        let inv_span = vc_arch.map_xform.z;
        let billow_g = max(vc_arch.lab6.w, 0.0);
        let reach = max(vc_arch.lab0.z, 0.05);
        // Local high-frequency cauliflower billow self-shadowing (zero per-frame random jitter).
        let sd0 = 480.0;
        let s0 = arch_sample_density(pos + ldir * sd0, cam_xz, dist + sd0, true, noise_base, noise_sampler, noise_erosion).x;
        var tau_local = s0 * 800.0;
        var handoff = 1200.0;
        if vc_arch.lab6.z < 1.5 {
            // Medium-scale puff-on-puff shadow uses `detailed = false` (128^3 shape volume only),
            // skipping 2x curl + 64^3 detail fetches while keeping crisp sculpted billow contrast.
            let sd1 = 1400.0;
            let s1 = arch_sample_density(pos + ldir * sd1, cam_xz, dist + sd1, false, noise_base, noise_sampler, noise_erosion).x;
            tau_local += s1 * 1250.0;
            handoff = 2200.0;
        }
        // Blurred macro shadow shifted past the local taps so near & far don't double-count.
        let far_p = pos + ldir * handoff;
        let far_h = clamp(arch_above(far_p, cam_xz) / domain_h, 0.0, 1.0);
        let sh_uv = far_p.xz * inv_span + vc_arch.map_xform.xy;
        let sh = textureSampleLevel(vc_shadow_field, vc_repeat_sampler, sh_uv, 0.0);
        var tau_macro = 0.0;
        if far_h <= 0.06 {
            tau_macro = sh.r;
        } else if far_h <= 0.36 {
            tau_macro = mix(sh.r, sh.g, (far_h - 0.06) / 0.30);
        } else if far_h <= 0.68 {
            tau_macro = mix(sh.g, sh.b, (far_h - 0.36) / 0.32);
        } else {
            tau_macro = mix(sh.b, 0.0, (far_h - 0.68) / 0.32);
        }
        tau_macro_dbg = tau_macro * reach;
        tau_sun = tau_local * billow_g + tau_macro * reach;
        // Bauer 2019 slide 36: reuse the local high-frequency density taps to occlude ambient
        // skylight inside shadowed cloud bellies for crisp 3D billow crevices.
        tau_local_ao = tau_local * 0.45;

        // Smooth macro sky occlusion from above + local 3D billow crevice occlusion.
        let h_here = clamp(arch_above(pos, cam_xz) / domain_h, 0.0, 1.0);
        let sh_here = textureSampleLevel(vc_shadow_field, vc_repeat_sampler, pos.xz * inv_span + vc_arch.map_xform.xy, 0.0);
        let up_r = max(vc_arch.lab2.y, 0.05);
        tau_up = sh_here.a * pow(max(1.0 - h_here, 0.0), 1.25) * up_r + tau_local_ao;
    } else {
        // Legacy 6-tap sun shadow march + 2 vertical taps (kept selectable via shadow=0).
        let edges = array<f32, 7>(0.0, 180.0, 500.0, 1200.0, 2800.0, 6400.0, 14000.0);
        let far_scale = mix(1.0, 0.75, arch_deck_share());
        for (var k: u32 = 0u; k < 6u; k++) {
            let near_j = fract(jitter + f32(k) * 0.61803399);
            let reach = max(vc_arch.lab0.z, 0.05) * mix(1.5, 1.0, arch_deck_share());
            let sd = reach * mix(edges[k], edges[k + 1u], select(mix(0.5, near_j, 0.15), near_j, k < 3u));
            let sp = pos + ldir * sd;
            let near_tap = k < 3u;
            let s_samp = arch_sample_density(sp, cam_xz, dist + sd, near_tap, noise_base, noise_sampler, noise_erosion);
            tau_sun += s_samp.x * select(far_scale, 1.0, near_tap) * reach * (edges[k + 1u] - edges[k]);
        }
        let up_r = max(vc_arch.lab2.y, 0.05) * mix(4.0, 1.0, arch_deck_share());
        let up_a = arch_sample_density(pos + vec3<f32>(0.0, 700.0 * up_r, 0.0), cam_xz, dist, false, noise_base, noise_sampler, noise_erosion);
        let up_b = arch_sample_density(pos + vec3<f32>(0.0, 2400.0 * up_r, 0.0), cam_xz, dist, false, noise_base, noise_sampler, noise_erosion);
        tau_up = (up_a.x * 1400.0 + up_b.x * 2600.0) * 0.58 * up_r;
        tau_macro_dbg = tau_sun;
    }
    let day = smoothstep(0.25, 0.85, vc_arch.light_dir.w);
    let night_w = (1.0 - day) * (1.0 - smoothstep(0.02, 0.25, vc_arch.light_dir.w));
    // How high the sun stands, for the cells' sky light: 1 from about 24 degrees up, 0 at the
    // horizon and all night. A low sun crosses a cloud lengthwise and lights little of it,
    // so the sky's share has to grow well before sunset [design: tuned by eye, lab g2, g4 at 13 degrees].
    let sunup = day * smoothstep(0.0, 0.40, vc_arch.light_dir.y);
    // What is left of the sky's light under the thickest cloud. Cells: little with a high sun
    // (dark middles), ~0.40 at night so thick cloud bellies read as velvety cool midnight slate
    // instead of pitch-black cutouts, half at dusk [design: tuned by eye, lab c1, k3, d2, n1].
    let ao_floor = select(mix(mix(mix(0.50, 0.22, sunup), 0.42, night_w), 0.20, arch_deck_share()), vc_arch.lab2.w, vc_arch.lab2.w >= 0.0);
    let dens_norm = clamp(sigma / max(vc_arch.ground_bounce.w, 1e-7), 0.0, 1.4);
    // Sculpted 3D billow relief inside shadowed bellies (denser hanging puffs shade deeper into
    // cool crevices while recessed pockets between puffs admit soft filtered skylight).
    let puff_ao = mix(1.0, clamp(1.18 - 0.42 * dens_norm, 0.64, 1.18), 0.75) * mix(0.76, 1.06, exp(-0.55 * tau_local_ao));
    let sky_ao = mix(ao_floor, 1.0, exp(-0.6 * tau_up)) * puff_ao;

    // Bauer 2019 Slide 29: 3-octave energy-conserving multi-scattering sum with dual-lobe HG.
    var ms_direct = 0.0;
    var att = 1.0;
    var contrib = 1.0;
    var ecc = 1.0;
    for (var oct: u32 = 0u; oct < 3u; oct++) {
        let ph = mix(arch_hg(cos_t, 0.78 * ecc), arch_hg(cos_t, -0.32 * ecc), 0.22);
        ms_direct += contrib * exp(-tau_sun * att) * ph;
        att *= 0.34;
        contrib *= 0.52;
        ecc *= 0.55;
    }
    // Normalize octave weights and cap forward silver-lining peak cleanly.
    ms_direct = min(ms_direct * 0.56, 3.6);

    // Sculpted beer-powder contrast on billows viewed away from the sun (reveals 3D lobe creases).
    let away_sun = clamp(0.5 - 0.5 * cos_t, 0.0, 1.0);
    // The powder term by the depth toward the sun, not the local density: thin sunward rims
    // seen from the far side darken, deep billows keep their light [design].
    let powder = min(mix(1.0, 2.0 * (1.0 - exp(-2.0 * tau_sun)), 0.45 * away_sun), 1.35);
    let direct = vc_arch.sun_color.rgb * (0.98 * ms_direct * powder);

    // Colour-temperature separation: bright warm-ivory sunlit crowns against cooler
    // atmospheric blue-slate shaded flanks/crevices, with subtle Mojave desert warmth ONLY at
    // the very base so overhead undersides pop with true 3D volume instead of flat beige!
    let overcast_w = clamp(vc_arch.weights.z + vc_arch.weights.w * 0.35, 0.0, 1.0);
    let fair_w = clamp(vc_arch.weights.x, 0.0, 1.0);
    let sky_top = mix(arch_sky_horizon, arch_sky_upper, 0.56);
    let thin_break = smoothstep(3.0, 0.35, tau_sun) * overcast_w;
    let upper_amb = sky_top * mix(mix(0.06, 0.32, overcast_w), mix(0.80, 0.96, overcast_w), amb_h) * (0.52 + 0.85 * thin_break);
    // By day the ground's bounce; as the sun sets the horizon's glow takes its place under the
    // clouds (the sky colours the uniform already carries) [design].
    let dusk_glow = arch_sky_horizon * (1.0 - smoothstep(0.25, 0.85, vc_arch.light_dir.w)) * mix(0.9, 0.25, amb_h);
    let lower_amb = dusk_glow + vc_arch.ground_bounce.rgb * mix(mix(0.46, 0.10, fair_w), 0.10, amb_h);
    let occ_floor = mix(mix(0.44, 0.18, fair_w), 0.20, overcast_w);
    let occ_k = mix(0.45, 0.44, overcast_w);
    let core_occ = mix(occ_floor, 1.0, exp(-occ_k * tau_sun));
    let low_sun = smoothstep(0.60, 0.04, vc_arch.light_dir.y);
    let sun_veil = pow(max(cos_t, 0.0), 3.0) * low_sun * (1.0 - overcast_w * 0.60);
    let deck_ambient = (upper_amb + lower_amb) * core_occ
        + vc_arch.sun_color.rgb * (0.50 * thin_break + 0.34 * sun_veil);
    // Fair cells [design]: three lobes of the sky the uniform carries. The zenith on what the
    // cloud above leaves open; the horizon's ring under the crowns, more as the sun gets low
    // (after sunset it is the brightest light there is); a little of the ground's bounce.
    let zenith_amb = arch_sky_upper * (0.35 + 0.65 * amb_h) * sky_ao * 0.80;
    let ring_amb = arch_sky_horizon * (1.0 - 0.55 * amb_h) * mix(0.35, 1.0, exp(-0.35 * tau_sun)) * mix(0.50, 0.08 + 0.10 * low_sun, smoothstep(0.25, 0.85, vc_arch.light_dir.w));
    let ground_amb = vc_arch.ground_bounce.rgb * (0.05 * (1.0 - amb_h));
    let fair_ambient = zenith_amb + ring_amb + ground_amb + vc_arch.sun_color.rgb * (0.20 * sun_veil);
    let ambient = mix(fair_ambient, deck_ambient, overcast_w);

    // Fair and broken skies: the lit crowns stay under the display's shoulder so the shaded
    // flanks and bases read against them [design].
    let fair_level = 1.0 - overcast_w;
    let deck_lit = direct * mix(1.0, 0.85, fair_level) + ambient * mix(1.0, mix(1.0, 0.52, day), fair_level);

    // Fair and broken cells.
    var cells_out = vec3<f32>(0.0);
    if vc_arch.lab0.x < 0.5 {
        // LAB light 0, what the cells had before [design B]: single scattering exactly, then two
        // octaves of multiple scattering built up by the depth toward the sun and by how much
        // cloud the column holds. It leaves thin cloud dim and thick cloud bright, the reverse
        // of the references from the ground; kept for comparison only.
        let dn = arch_sample_density(pos - vec3<f32>(0.0, 1800.0, 0.0), cam_xz, dist, false, noise_base, noise_sampler, noise_erosion);
        let tau_col = tau_up + dn.x * 3600.0 + sigma * 800.0;
        let sun_s = vc_arch.sun_color.rgb * 0.42;
        let a2 = 0.22;
        let build = (1.0 - 0.8 * exp(-tau_col / 1.5)) * (1.0 - 0.7 * exp(-tau_sun));
        let cell_direct = 0.25 * arch_draine(cos_t) * exp(-tau_sun)
            + build * (1.69 * arch_hg(cos_t, 0.40) * exp(-0.40 * tau_sun) + 1.51 * arch_hg(cos_t, 0.15) * exp(-a2 * tau_sun));
        let w_up = (0.14 * (tau_col - tau_up) + 0.6667) / (0.14 * tau_col + 1.3333);
        let t_gc = vec3<f32>(0.80, 0.72, 0.58);
        let ground_l = dot(vc_arch.ground_bounce.rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
        let amb_lower = mix(vc_arch.ground_bounce.rgb, vec3<f32>(ground_l), 0.4) * t_gc * (0.42 * 0.55) + arch_sky_horizon * (vec3<f32>(1.0) - t_gc);
        let amb_upper = 0.5 * (arch_sky_upper + arch_sky_horizon);
        let deep = sun_s * (0.22 * max(vc_arch.light_dir.y, 0.0) * (1.0 - exp(-a2 * tau_sun)));
        cells_out = 0.42 * (sun_s * cell_direct + w_up * (amb_upper + deep) + (1.0 - w_up) * amb_lower);
    } else if vc_arch.lab0.x < 1.5 {
        // LAB light 1: the octave sum of the deck path, as the cells had at r19.
        cells_out = direct * (0.85 * vc_arch.lab1.z) + fair_ambient * (mix(1.0, 0.52, day) * vc_arch.lab1.y);
    } else {
        // Two octaves of direct light [documented: Bauer 2019, slides 28-30]: the first by the
        // full depth toward the sun, the second by a share of it with a wider lobe; dense cloud
        // never scatters less than a floor toward any side. Thin cloud in the sun takes the most
        // light and the thick middle the least: the bright margin and the dark core of a cloud
        // seen from the ground [design: tuned by eye, lab w1, w2].
        let b2 = vc_arch.lab0.w;
        // Low-sun underside grazing: when the setting sun shines from the horizon (below/sideways
        // onto cloud bottoms), ease the shadow field's upward-clamped macro optical depth on lower
        // flanks so fiery sunset/twilight sunlight wraps naturally across cloud undersides.
        let sunset_graze = smoothstep(0.18, 0.0, vc_arch.light_dir.y)
            * smoothstep(-0.085, -0.025, vc_arch.light_dir.y)
            * clamp(vc_arch.wind.w, 0.0, 2.5);
        let tau_eff = tau_sun * mix(1.0, 0.44, clamp(sunset_graze * 1.35 * (1.0 - 0.50 * amb_h), 0.0, 0.85));
        // Keep a gentler back-scatter floor on thin cloud wisps so sunlit outer fragments don't
        // darken to half the body's luminance at side/overhead viewing angles. At night, ease
        // multi-scattering into thick cores so directional moonlight wraps smoothly from luminous
        // silver rims into velvety cool midnight-slate bellies (no pitch-black cutouts).
        let back = vc_arch.lab2.x * mix(0.38, 1.0, arch_remap(dens_norm, 0.04, 0.55)) * mix(1.0, 0.52, night_w);
        var p0 = min(arch_hg(cos_t, vc_arch.lab3.x), vc_arch.lab3.w);
        var p1 = min(arch_hg(cos_t, vc_arch.lab3.y), vc_arch.lab3.w);
        if vc_arch.lab8.z >= 0.5 {
            // Phase mode 1: Draine Mie droplet forward corona on 1st octave + softer multi-scatter
            // lobe on 2nd octave so thin backlit rims out-scatter shadowed cores near the sun.
            p0 = min(arch_draine(cos_t), vc_arch.lab3.w);
            p1 = min(arch_hg(cos_t, min(vc_arch.lab3.y, 0.25)), vc_arch.lab3.w);
        }
        // Thin sunlit wisps & translucent edge fragments transmit bright direct light right
        // through them (zero on shadowed bellies where tau_sun is high, zero on solid cores).
        let thin_sun = (1.0 - smoothstep(0.04, 0.50, dens_norm)) * exp(-0.85 * tau_eff);
        let wisp_trans = thin_sun * (0.42 + 0.38 * max(cos_t, 0.0));
        // Optional 3rd low-attenuation isotropic diffusion octave (att2 = lab7.x, w2 = lab7.y)
        // prevents thick bellies from crushing to charcoal black while keeping medium cores rich.
        let deep_ms = vc_arch.lab7.y * exp(-vc_arch.lab7.x * tau_eff) * mix(1.0, 1.35, night_w);
        // At night, forward-scattering lunar corona & silver-lining wrap around the moon disc
        // (active at every moon elevation, zero by day and during sunset/twilight).
        let lunar_fwd = smoothstep(0.25, 0.92, cos_t);
        let moon_rim = pow(max(cos_t, 0.0), 4.0) * exp(-0.38 * tau_eff);
        let moon_corona = pow(max(cos_t, 0.0), 16.0) * exp(-0.20 * tau_eff);
        let lunar_glow = night_w * (moon_rim * 1.65 + moon_corona * 3.10);
        let night_soft = mix(mix(0.45, 1.0, lunar_fwd), 1.0, max(day, sunset_graze));
        let b2_eff = mix(b2, min(b2, 0.17), night_w);
        let two = (max(p0, back) * exp(-tau_eff) + vc_arch.lab3.z * max(p1, back) * exp(-b2_eff * tau_eff) + wisp_trans) * night_soft + lunar_glow + deep_ms;
        // The sky's light. While the setting sun still illuminates cloud undersides directly
        // (sunset_graze > 0), keep ambient restrained so fiery crimson/amber sunset sunlight
        // dominates instead of washing clouds into flat grey-pink. At night keep velvety indigo
        // sky fill balanced so shadowed cloud cores stay readable without flattening lunar rims.
        let sunup_amb = max(sunup, clamp(sunset_graze * 0.78, 0.0, 1.0));
        let amb_gain = mix(2.2 * pow(0.13, sunup_amb), 1.35, night_w) * vc_arch.lab1.y;
        let ring_cells = arch_sky_horizon * (1.0 - 0.55 * amb_h) * mix(0.35, 1.0, exp(-0.35 * tau_eff))
            * mix(mix(0.62, 0.14, smoothstep(0.55, 1.0, sunup)), 0.42, night_w);
        let cell_amb = (zenith_amb * (mix(1.5, 1.12, max(sunup_amb, night_w)) * vc_arch.lab4.x)
            + ring_cells * vc_arch.lab4.y
            + ground_amb * (mix(1.0, 0.5, max(sunup, night_w)) * vc_arch.lab4.z)) * exp(-vc_arch.lab5.y * tau_eff);
        // The glow toward a low sun keeps the weight it had; at night a lunar Mie halo glows on
        // thin cloud margins around the moon regardless of moon elevation.
        let night_veil = pow(max(cos_t, 0.0), 5.0) * exp(-0.32 * tau_eff) * night_w * 0.55;
        let veil = vc_arch.sun_color.rgb * ((0.20 * sun_veil * mix(1.0, 0.52, day) + night_veil) * vc_arch.lab4.w);
        cells_out = vc_arch.sun_color.rgb * (0.2875 * two * vc_arch.lab1.z) + cell_amb * amb_gain + veil;
        // Overcast & storm deck lighting unified on the same blurred Cloud Shadow Field + 3-octave
        // Draine scattering: heavy cool slate-grey rain bellies with 3D underside billow relief
        // contrasted against luminous silver sun-breaks (ground bounce restrained to prevent beige wash).
        let ov_k = clamp(vc_arch.flash.w, 0.25, 2.5);
        let tau_ov = tau_eff * 0.72;
        let ov_break = smoothstep(2.6, 0.22, tau_ov) * (0.65 + 0.75 * max(cos_t, 0.0));
        let ov_two = (max(p0, back * 0.85) * exp(-tau_ov)
            + vc_arch.lab3.z * max(p1, back * 0.85) * exp(-b2_eff * tau_ov)
            + wisp_trans * 1.15
            + ov_break * 0.55 * ov_k) * night_soft + lunar_glow * 0.65 + deep_ms * 1.35;
        let ov_sky = mix(arch_sky_horizon, arch_sky_upper, 0.45 + 0.30 * amb_h);
        let ov_puff = mix(0.68, 1.32, 1.0 - smoothstep(0.06, 0.86, dens_norm));
        let ov_occ = mix(0.24, 1.0, exp(-0.44 * tau_ov)) * mix(0.42, 1.0, sky_ao) * ov_puff;
        let ov_amb = ov_sky * (0.50 + 0.55 * amb_h + 0.65 * ov_break) * ov_occ
            + vc_arch.ground_bounce.rgb * (0.06 * (1.0 - amb_h) * ov_occ);
        let ov_lit = vc_arch.sun_color.rgb * (0.31 * ov_two * vc_arch.lab1.z) + ov_amb * (0.64 * vc_arch.lab1.y) + veil * 0.75;
        cells_out = mix(cells_out, ov_lit, overcast_w);
        if vc_arch.lab0.x > 9.5 {
            // LAB debug views: 10 second octave sun, 11 sky_ao, 12 sigma share, 13 macro shadow field.
            var dbg = exp(-b2 * tau_sun);
            if vc_arch.lab0.x > 10.5 { dbg = sky_ao; }
            if vc_arch.lab0.x > 11.5 { dbg = clamp(sigma / max(vc_arch.ground_bounce.w, 1e-7), 0.0, 1.0); }
            if vc_arch.lab0.x > 12.5 { dbg = exp(-b2 * tau_macro_dbg); }
            cells_out = vec3<f32>(dot(vc_arch.sun_color.rgb, vec3<f32>(0.3333)) * 0.30 * dbg);
        }
    }
    let final_lit = select(mix(cells_out, deck_lit, overcast_w), cells_out, vc_arch.lab0.x >= 1.5);
    let flash_peak = max(vc_arch.flash.r, max(vc_arch.flash.g, vc_arch.flash.b));
    if flash_peak > 1e-4 {
        // Bauer 2019 slide 40: localized 3D point-light illumination inside the storm cloud volume
        // driven solely by the live WTHR/scripted `SkyState::flash`, plus a gentle storm-deck bounce
        // so neighboring clouds catch the stroke naturally without fighting scripted bolts.
        let to_flash = vc_arch.flash_pos.xyz - pos;
        let d_flash = length(to_flash);
        let l_flash = to_flash / max(d_flash, 1.0);
        let cos_f = clamp(dot(dir, l_flash), -1.0, 1.0);
        let core_atten = exp(-d_flash * max(vc_arch.flash_pos.w, 1e-6));
        let phase_f = mix(0.38, min(arch_hg(cos_f, 0.50), 4.0), 0.55);
        let local_trans = exp(-tau_local_ao * 0.42);
        let local_glow = core_atten * phase_f * local_trans * 2.6;
        let deck_bounce = 0.16 * exp(-tau_up * 0.22);
        return final_lit + vc_arch.flash.rgb * (local_glow + deck_bounce);
    }
    return final_lit;
}

// Analytical 8 km high-altitude feathery desert cirrus filaments (1 shell hit, zero marble curl!).
fn arch_eval_cirrus(
    origin: vec3<f32>,
    dir: vec3<f32>,
    cos_t: f32,
) -> vec4<f32> {
    let cirrus_strength = vc_arch.sky_horizon.w;
    if cirrus_strength <= 0.01 || dir.y <= 0.012 {
        return vec4<f32>(0.0);
    }
    let alt_cirrus = vc_arch.domain.y + 20000.0;
    let roots = arch_shell_roots(origin, dir, alt_cirrus);
    if roots.x < 0.5 || roots.z <= 0.0 {
        return vec4<f32>(0.0);
    }
    let t = select(roots.y, roots.z, roots.y <= 0.0);
    if t <= 0.0 || t > 420000.0 {
        return vec4<f32>(0.0);
    }
    let hit_pos = origin + dir * t;
    let mip = clamp(log2(max(t / 260000.0, 1.0)), 0.0, 1.8);
    // Non-aligned jet-stream scale (0.68x) with ZERO tight swirl distortion so ice filaments
    // stay long, feathery, and straight-combed overhead.
    // A slow curl bends the filaments and breaks them into patches (straight ones read as
    // contrails) [design].
    let c_curl = textureSampleLevel(vc_curl_map, vc_repeat_sampler, (hit_pos.xz + vc_arch.wind.xy / 0.68) / 150000.0, 1.0).rg * 2.0 - 1.0;
    let c_patch = smoothstep(0.35, 0.70, textureSampleLevel(vc_curl_map, vc_repeat_sampler, (hit_pos.xz + vc_arch.wind.xy / 0.68) / 310000.0 + vec2<f32>(0.37, 0.11), 2.0).r);
    // Feathery cirrus streaks sampled crisply near mip 0.5 (cirmip adjusts relative to it).
    let m = arch_sample_map((hit_pos.xz + c_curl * (2100.0 * vc_arch.lab6.y)) * 0.68, max(mip + 0.5 + vc_arch.lab6.x, 0.0));
    let horizon_fade = smoothstep(420000.0, 190000.0, t) * smoothstep(0.012, 0.08, dir.y);
    // Smooth quadratic feathering at low density prevents a visible contour step at the f16 cutoff.
    let soft_a = m.a * smoothstep(0.015, 0.22, m.a);
    let alpha = clamp(soft_a * cirrus_strength * 0.56 * vc_arch.lab5.w * c_patch * horizon_fade, 0.0, 0.40);
    if alpha <= 1e-5 {
        return vec4<f32>(0.0);
    }
    let ph_cirrus = mix(0.62, arch_hg(cos_t, 0.64), 0.50);
    let night_c = 1.0 - smoothstep(0.02, 0.25, vc_arch.light_dir.w);
    let moon_cirrus = 0.20 + 4.0 * pow(max(cos_t, 0.0), 3.0) + 7.5 * pow(max(cos_t, 0.0), 12.0);
    let ph_c = mix(min(ph_cirrus, 2.8), moon_cirrus, night_c);
    var col = vc_arch.sun_color.rgb * (0.58 * ph_c) + mix(arch_sky_horizon, arch_sky_upper, 0.45) * 0.42;
    let flash_peak = max(vc_arch.flash.r, max(vc_arch.flash.g, vc_arch.flash.b));
    if flash_peak > 1e-4 {
        let d_f = length(vc_arch.flash_pos.xyz - hit_pos);
        col += vc_arch.flash.rgb * (0.12 + 0.35 * exp(-d_f * max(vc_arch.flash_pos.w, 1e-6)));
    }
    return vec4<f32>(col * alpha, alpha);
}

fn nvf_trace_archetype_clouds(
    origin: vec3<f32>,
    dir: vec3<f32>,
    dither: f32,
    noise_base: texture_3d<f32>,
    noise_sampler: sampler,
    noise_erosion: texture_3d<f32>,
    sky_preset: vec2<f32>,
) -> ArchCloudSample {
    arch_sky_upper = arch_sky_grade(vc_arch.sky_upper.rgb, sky_preset);
    arch_sky_horizon = arch_sky_grade(vc_arch.sky_horizon.rgb, sky_preset);
    let domain_h = max(vc_arch.domain.y, 1.0);
    let max_dist = min(vc_arch.domain.w, 650000.0);
    let cos_t = clamp(dot(dir, vc_arch.light_dir.xyz), -1.0, 1.0);

    // Find ray entry/exit through the bent cloud shell [0, domain_h].
    let r_bot = arch_shell_roots(origin, dir, 0.0);
    let r_top = arch_shell_roots(origin, dir, domain_h);
    let start_above = origin.y - vc_arch.domain.x;

    var t_start = 0.0;
    var t_end = 0.0;
    if start_above < 0.0 {
        if r_bot.x < 0.5 || r_bot.z <= 0.0 {
            return ArchCloudSample(vec3<f32>(0.0), 1.0, -1.0);
        }
        t_start = max(select(r_bot.y, r_bot.z, r_bot.y <= 0.0), 0.0);
        if r_top.x > 0.5 && r_top.z > t_start {
            t_end = select(r_top.y, r_top.z, r_top.y <= t_start);
        } else {
            t_end = max_dist;
        }
    } else if start_above <= domain_h {
        t_start = 0.0;
        let t_out_top = select(max_dist, r_top.z, r_top.x > 0.5 && r_top.z > 0.0);
        let t_out_bot = select(max_dist, r_bot.z, r_bot.x > 0.5 && r_bot.z > 0.0);
        t_end = min(t_out_top, t_out_bot);
    } else {
        if r_top.x < 0.5 || r_top.z <= 0.0 {
            return ArchCloudSample(vec3<f32>(0.0), 1.0, -1.0);
        }
        t_start = max(r_top.y, 0.0);
        t_end = select(r_top.z, r_bot.y, r_bot.x > 0.5 && r_bot.y > t_start);
    }

    t_end = min(t_end, max_dist);
    var accum = vec3<f32>(0.0);
    var trans = 1.0;
    var hit_w_sum = 0.0;
    var hit_d_sum = 0.0;

    if t_end > t_start + 10.0 {
        // Adaptive step count: coarse empty-sky skip with exact full-stride back-step on entry
        // so close overhead cloud undersides never show concentric step-entry rings!
        let span = t_end - t_start;
        let steps = clamp(u32(mix(56.0, 96.0, clamp(span / 160000.0, 0.0, 1.0))), 44u, 96u);
        let base_dt = span / f32(steps);
        // In cloud: 0.6 of the base step for the cells (a quarter to a half of their mean free
        // path; 0.34 showed no difference in stills, lab c2), 0.34 for the deck path as before.
        let fine_dt = base_dt * mix(vc_arch.lab5.x, 0.34, arch_deck_share());
        let skip_dt = base_dt * 1.15;
        var t = t_start + fine_dt * dither;
        var empty_streak: u32 = 0u;
        var in_cloud = false;
        var last_step = fine_dt;

        for (var i: u32 = 0u; i < 160u; i++) {
            if t >= t_end || trans < 0.018 {
                break;
            }
            let skipping = empty_streak >= 2u;
            // Steps lengthen with distance so grazing rays reach the horizon inside the step budget.
            let far_stretch = 1.0 + max(t - 120000.0, 0.0) / 260000.0;
            let skip_len = min(skip_dt * far_stretch, mix(2200.0, 9000.0, smoothstep(300000.0, 420000.0, t)));
            let dt = min(select(select(base_dt, fine_dt, in_cloud) * far_stretch, skip_len, skipping), t_end - t);
            let pos = origin + dir * t;
            let samp = arch_sample_density(pos, origin.xz, t, true, noise_base, noise_sampler, noise_erosion);
            let sigma = samp.x;

            if sigma > 1e-6 {
                // Full back-step to the exact prior empty sample + one fine step so no ray
                // ever enters the cloud at a coarse skip-phase boundary.
                if skipping {
                    empty_streak = 0u;
                    in_cloud = true;
                    t = max(t - last_step + fine_dt, t_start);
                    last_step = fine_dt;
                    continue;
                }
                empty_streak = 0u;
                in_cloud = true;
                let h_fade = smoothstep(max_dist, max_dist * 0.76, t);
                let eff_sigma = sigma * h_fade;
                if eff_sigma > 1e-6 {
                    let step_t = exp(-eff_sigma * dt);
                    let lit = arch_eval_light(
                        pos, dir, origin.xz, t, eff_sigma, samp.y, samp.z, cos_t, dither,
                        noise_base, noise_sampler, noise_erosion,
                    );
                    let taken = trans * (1.0 - step_t);
                    accum += taken * lit;
                    hit_w_sum += taken;
                    hit_d_sum += taken * t;
                    trans *= step_t;
                }
            } else {
                empty_streak += 1u;
                if empty_streak >= 2u {
                    in_cloud = false;
                }
            }
            last_step = dt;
            t += dt;
        }
    }

    // Layer the analytical 8 km high-altitude cirrus veil behind the lower cumulus deck.
    if trans > 0.02 {
        let cirrus = arch_eval_cirrus(origin, dir, cos_t);
        if cirrus.a > 1e-5 {
            accum += trans * cirrus.rgb;
            let c_w = trans * cirrus.a;
            hit_w_sum += c_w;
            hit_d_sum += c_w * min(t_end + 40000.0, max_dist);
            trans *= (1.0 - cirrus.a);
        }
    }

    let hit_dist = select(-1.0, hit_d_sum / max(hit_w_sum, 1e-5), hit_w_sum > 1e-4);
    var out_col = max(accum, vec3<f32>(0.0));
    var out_trans = clamp(trans, 0.0, 1.0);
    var out_hit = hit_dist;
    if vc_arch.lab8.w > 0.001 && out_hit > 0.0 && out_trans < 0.999 {
        // Optional distant horizon haze lift (farhaze) toward horizon sky colour on far clouds.
        let far_t = smoothstep(160000.0, 460000.0, out_hit) * clamp(vc_arch.lab8.w, 0.0, 0.85);
        let haze_col = arch_sky_horizon * (1.0 - out_trans);
        out_col = mix(out_col, haze_col, far_t);
    }

    // Distant cloud-occluded god rays / crepuscular sunbeams in the hazy air beneath broken and
    // overcast cloud gaps (Bauer 2019 slides 62-63): 8 cheap 2D shadow-field taps along the view
    // ray below the cloud deck, strictly gated on cloud cover and sunward Mie forward scatter so
    // clear skies and anti-solar vistas stay completely untouched.
    let cover_gate = smoothstep(0.26, 0.58, vc_arch.map_xform.w)
        * smoothstep(0.12, 0.52, 1.0 - vc_arch.weights.x * 0.80);
    let elev_env = smoothstep(-0.02, 0.04, dir.y) * smoothstep(0.74, 0.14, dir.y);
    let sun_above = smoothstep(0.015, 0.14, vc_arch.light_dir.y);
    if cover_gate > 0.01 && elev_env > 0.01 && sun_above > 0.01 && cos_t > 0.10 {
        let t_air_start = 8000.0;
        let t_air_cap = select(min(max(t_start, 130000.0), 190000.0), min(out_hit, 190000.0), out_hit > 0.0);
        if t_air_cap > t_air_start + 4000.0 {
            let air_span = t_air_cap - t_air_start;
            let air_dt = air_span / 8.0;
            let ldir = vc_arch.light_dir.xyz;
            let inv_ly = 1.0 / max(ldir.y, 0.10);
            var vis_sum = 0.0;
            var rho_sum = 0.0;
            for (var k: u32 = 0u; k < 8u; k++) {
                let tk = t_air_start + (f32(k) + dither) * air_dt;
                let pk = origin + dir * tk;
                let dy_cloud = max(vc_arch.domain.x - pk.y, 0.0);
                if dy_cloud > 10.0 {
                    let h_cam = max(pk.y - origin.y, 0.0);
                    let rho = exp(-h_cam / 28000.0);
                    let hit_xz = pk.xz + ldir.xz * min(dy_cloud * inv_ly, 260000.0);
                    let sh_uv = hit_xz * vc_arch.map_xform.z + vc_arch.map_xform.xy;
                    let tau_c = textureSampleLevel(vc_shadow_field, vc_repeat_sampler, sh_uv, 0.0).r;
                    let vis = exp(-tau_c * 1.05);
                    vis_sum += vis * rho;
                    rho_sum += rho;
                }
            }
            if rho_sum > 1e-4 {
                let lit_frac = vis_sum / rho_sum;
                let ray_tau = clamp((rho_sum / 8.0) * air_span * 1.15e-6 * cover_gate * elev_env, 0.0, 0.14);
                let t_air = exp(-ray_tau);
                let phase_ray = min(arch_hg(cos_t, 0.72), 9.0) * smoothstep(0.10, 0.55, cos_t);
                let beam_scale = mix(0.28, 1.0, smoothstep(0.02, 0.25, vc_arch.light_dir.w)) * sun_above;
                let l_air = vc_arch.sun_color.rgb * (phase_ray * lit_frac * (1.0 - t_air) * 1.15 * beam_scale);
                out_col = l_air + t_air * out_col;
                out_trans = t_air * out_trans;
                if out_hit < 0.0 && (1.0 - out_trans) > 1e-4 {
                    out_hit = 0.5 * (t_air_start + t_air_cap);
                }
            }
        }
    }

    return ArchCloudSample(out_col, out_trans, out_hit);
}
