// Periodic 256x256 GPU Blurred Cloud Shadow Field (cloud_archetypes.rs; Bauer, SIGGRAPH 2019,
// slides 33-36) [documented: cited
// paper]. Clean-room implementation for Physical lighting only.
//
// Parameterized in map-UV space [0, 1)^2 so shadows drift pixel-rigidly with the clouds, wrap
// seamlessly across ARCHETYPE_WORLD_SPAN, and capture long-range cloud-on-cloud shadows at low
// sun without camera-motion swimming or per-ray shadow flicker.
//
// Channels stored in `shadow_out` (RGBA16Float):
// - R: macro optical depth toward light_dir from h_norm = 0.06 to 1.0
// - G: macro optical depth toward light_dir from h_norm = 0.36 to 1.0
// - B: macro optical depth toward light_dir from h_norm = 0.68 to 1.0
// - A: macro vertical sky-occlusion optical depth straight up from h_norm = 0.06 to 1.0

struct CloudArchetypeUniform {
    weights: vec4<f32>,
    map_xform: vec4<f32>,
    domain: vec4<f32>,
    light_dir: vec4<f32>,
    sun_color: vec4<f32>,
    sky_upper: vec4<f32>,
    sky_horizon: vec4<f32>,
    ground_bounce: vec4<f32>,
    flash: vec4<f32>,
    flash_pos: vec4<f32>,
    wind: vec4<f32>,
    shape: vec4<f32>,
    shape2: vec4<f32>,
    carve: vec4<f32>,
    lab0: vec4<f32>,
    lab1: vec4<f32>,
    lab2: vec4<f32>,
    lab3: vec4<f32>,
    lab4: vec4<f32>,
    lab5: vec4<f32>,
    lab6: vec4<f32>,
    lab7: vec4<f32>,
    lab8: vec4<f32>,
}

const SHADOW_SIZE: u32 = 256u;
const ARCH_LIP: f32 = 780.0;
const ARCH_RAMP_FLOOR: f32 = 0.15;
const ARCH_EDGE_FALLBACK: f32 = 0.45;
const ARCH_DETAIL_GAIN: f32 = 1.6;

@group(0) @binding(0) var<uniform> vc_arch: CloudArchetypeUniform;
@group(0) @binding(1) var vc_archetypes: texture_2d_array<f32>;
@group(0) @binding(2) var vc_height_lut: texture_2d<f32>;
@group(0) @binding(3) var vc_repeat_sampler: sampler;
@group(0) @binding(4) var vc_clamp_sampler: sampler;
@group(0) @binding(5) var shadow_out: texture_storage_2d<rgba16float, write>;

fn shadow_sample_cells(uv: vec2<f32>) -> vec3<f32> {
    let w = vc_arch.weights;
    var pvr = vec3<f32>(0.0);
    var w_cells = 0.0;
    if w.x > 0.005 {
        pvr += w.x * textureSampleLevel(vc_archetypes, vc_repeat_sampler, uv, 0, 1.0).rgb;
        w_cells += w.x;
    }
    if w.y > 0.005 {
        pvr += w.y * textureSampleLevel(vc_archetypes, vc_repeat_sampler, uv, 1, 1.0).rgb;
        w_cells += w.y;
    }
    if w_cells <= 0.0 {
        return vec3<f32>(0.0);
    }
    return pvr / w_cells;
}

fn shadow_macro_sigma(uv: vec2<f32>, h_norm: f32) -> f32 {
    if h_norm <= 0.0 || h_norm >= 1.0 {
        return 0.0;
    }
    let domain_h = max(vc_arch.domain.y, 1.0);
    let above = h_norm * domain_h;
    let inv_span = vc_arch.map_xform.z;
    let w = vc_arch.weights;
    let w_deck = clamp(w.z + w.w, 0.0, 1.0);

    var sigma_cells = 0.0;
    if w_deck < 0.995 {
        let lean_uv = vec2<f32>(1.0, 0.55) * (4200.0 * h_norm * inv_span);
        let pv = shadow_sample_cells(uv + lean_uv);
        let p_b = clamp(0.5 + (pv.x - 0.5) * vc_arch.shape.x, 0.0, 1.0);
        let thr = vc_arch.shape.y;
        let inv_w = 1.0 / max(vc_arch.shape.z, 0.01);
        let d_cap = (p_b - thr) * inv_w;
        if d_cap > 0.0 {
            let tower_exp = max(vc_arch.lab8.x, 0.25);
            let vig = pow(clamp(pv.y, 0.0, 1.0), tower_exp);
            let regime = clamp(pv.z, 0.0, 1.0);
            let top = clamp(mix(vc_arch.shape2.x, vc_arch.shape2.y, vig) * mix(0.84, 1.18, regime), 0.06, 1.0);
            let h_local = h_norm / top;
            if h_local < 1.0 {
                let row = clamp(mix(vc_arch.shape2.z, vc_arch.shape2.w, vig) + (regime - 0.5) * 0.44, 0.0, 1.0);
                let lut = textureSampleLevel(vc_height_lut, vc_clamp_sampler, vec2<f32>(h_local, (4.5 + row * 3.0) / 8.0), 0.0);
                let lip = clamp(1.0 - above / ARCH_LIP, 0.0, 1.0);
                let d_prof = min(d_cap - (1.0 - thr) * inv_w * max(lut.r, 0.55 * lip * lip), 1.0);
                if d_prof > 0.0 {
                    let z_soft = max(0.35 + 1.4 * lut.g, 1.0);
                    // Mean shape removal (~0.46) and mean detail removal (carve.yz) so the macro
                    // shadow matches the average extinction of the 3D-carved cloud volume.
                    let c_s = vc_arch.carve.x * 0.46;
                    let s1 = clamp((d_prof - c_s) / max(z_soft - c_s, ARCH_RAMP_FLOOR), 0.0, 1.0);
                    if s1 > 0.0 {
                        let wisp = lut.b;
                        let f_bil = clamp(0.5 + 0.8 * s1 - 1.2 * wisp, 0.0, 1.0);
                        let n_d = mix(vc_arch.carve.y, vc_arch.carve.z, f_bil);
                        let c_d = mix(0.60, 0.80, wisp) * n_d * (ARCH_DETAIL_GAIN * vc_arch.lab1.x);
                        let s2 = clamp((s1 - c_d) / max(1.0 - vc_arch.lab5.z * c_d, 0.25), 0.0, 1.0);
                        if s2 > 0.0 {
                            var z_edge = select(
                                select(ARCH_EDGE_FALLBACK, vc_arch.lab0.y, vc_arch.lab0.y > 0.0),
                                clamp(1.4 * lut.g, 0.22, 1.0),
                                vc_arch.lab0.y < 0.0,
                            );
                            if vc_arch.lab7.z > 0.0 && vc_arch.lab7.w > 0.0 {
                                let regime_soft = smoothstep(0.55, 0.95, regime) * 0.14;
                                let edge_h = mix(vc_arch.lab7.w, vc_arch.lab7.z, smoothstep(0.06, 0.55, h_local)) + regime_soft;
                                let body_firm = smoothstep(0.10, 0.55, d_cap);
                                z_edge = clamp(mix(max(vc_arch.lab7.w, 0.85), edge_h, body_firm), 0.10, 1.0);
                            }
                            let s3 = clamp(s2 / max(z_edge, 0.05), 0.0, 1.0);
                            sigma_cells = vc_arch.ground_bounce.w * exp2(-vc_arch.carve.w * (1.0 - s3))
                                * smoothstep(0.0, 0.10, s3) * smoothstep(0.0, 600.0, above);
                        }
                    }
                }
            }
        }
    }

    var sigma_deck = 0.0;
    if w_deck > 0.005 {
        let cov_gain = mix(0.76, 1.18, smoothstep(0.08, 0.90, vc_arch.map_xform.w));
        let w_storm = clamp(w.w / w_deck, 0.0, 1.0);
        let lean_uv = vec2<f32>(1.0, 0.55) * (2400.0 * h_norm * inv_span);
        let d_uv = uv + lean_uv;
        var m = vec3<f32>(0.0);
        if w.z > 0.005 {
            let d = textureSampleLevel(vc_archetypes, vc_repeat_sampler, d_uv, 2, 1.0).rgb;
            m += (w.z / w_deck) * vec3<f32>(clamp(d.r * cov_gain, 0.0, 1.0), d.g, d.b);
        }
        if w.w > 0.005 {
            let a = textureSampleLevel(vc_archetypes, vc_repeat_sampler, d_uv, 3, 1.0).rgb;
            m += (w.w / w_deck) * vec3<f32>(clamp(a.r * cov_gain, 0.0, 1.0), a.g, a.b);
        }
        let cov = clamp(m.x, 0.0, 1.0);
        let local_top = max(mix(0.24, 1.0, m.y), 0.16);
        if cov > 0.02 && h_norm < local_top {
            let h_local = clamp(h_norm / local_top, 0.0, 1.0);
            let lut_v = (0.5 + clamp(m.z, 0.0, 1.0) * 3.0) / 8.0;
            let height_profile = textureSampleLevel(vc_height_lut, vc_clamp_sampler, vec2<f32>(h_local, lut_v), 0.0).r;
            let d_prof = clamp(cov * height_profile * 1.12, 0.0, 1.0);
            let ov_k = clamp(vc_arch.flash.w, 0.25, 2.5);
            let c_s = mix(0.48, 0.54, w_storm) * clamp(0.65 + 0.35 * ov_k, 0.5, 1.4) * 0.46;
            let s1 = clamp((d_prof - c_s) / max(1.0 - 0.65 * c_s, 0.25), 0.0, 1.0);
            if s1 > 0.0 {
                let wisp = clamp(1.0 - smoothstep(0.05, 0.42, h_local), 0.0, 1.0) * 0.65 + (1.0 - smoothstep(0.15, 0.60, s1)) * 0.35;
                let f_bil = clamp(0.55 + 0.65 * s1 - 0.90 * wisp, 0.0, 1.0);
                let n_d = mix(vc_arch.carve.y, vc_arch.carve.z, f_bil);
                let c_d = mix(0.38, 0.68, wisp) * n_d * (ARCH_DETAIL_GAIN * 0.72 * vc_arch.lab1.x);
                let s2 = clamp((s1 - c_d) / max(1.0 - 0.55 * c_d, 0.28), 0.0, 1.0);
                if s2 > 0.0 {
                    let z_edge = mix(0.76, 0.42, smoothstep(0.14, 0.68, cov));
                    let s3 = clamp(s2 / z_edge, 0.0, 1.0);
                    let deck_stops = max(vc_arch.carve.w * 0.84, 3.2);
                    sigma_deck = vc_arch.ground_bounce.w * 1.18 * exp2(-deck_stops * (1.0 - s3))
                        * smoothstep(0.0, 0.08, s3) * smoothstep(0.0, 500.0, above);
                }
            }
        }
    }

    return (1.0 - w_deck) * sigma_cells + w_deck * sigma_deck;
}

fn march_sun_slice(uv0: vec2<f32>, h0: f32, steps: u32) -> f32 {
    let domain_h = max(vc_arch.domain.y, 1.0);
    let inv_span = vc_arch.map_xform.z;
    let ldir = vc_arch.light_dir.xyz;
    // Clamp sun elevation slightly above horizontal so low-sun rays exit cleanly within ~150k units.
    let ly = max(ldir.y, 0.10);
    let horiz = ldir.xz;
    let h_span = max(1.0 - h0, 0.01);
    let total_dist = min((h_span * domain_h) / ly, 150000.0);
    let ds = total_dist / f32(steps);
    let step_uv = horiz * (ds * inv_span);
    let step_h = (ly * ds) / domain_h;
    var tau = 0.0;
    for (var i: u32 = 0u; i < steps; i++) {
        let f = f32(i) + 0.5;
        let h = h0 + step_h * f;
        if h >= 1.0 {
            break;
        }
        let uv = uv0 + step_uv * f;
        tau += shadow_macro_sigma(uv, h) * ds;
    }
    return tau;
}

@compute @workgroup_size(8, 8, 1)
fn shadow_march(@builtin(global_invocation_id) gid: vec3<u32>) {
    if gid.x >= SHADOW_SIZE || gid.y >= SHADOW_SIZE {
        return;
    }
    let uv = (vec2<f32>(gid.xy) + 0.5) / f32(SHADOW_SIZE);
    let tau_low = march_sun_slice(uv, 0.06, 16u);
    let tau_mid = march_sun_slice(uv, 0.36, 12u);
    let tau_high = march_sun_slice(uv, 0.68, 8u);

    // Vertical column optical depth straight up from base (for smooth sky ambient occlusion).
    let domain_h = max(vc_arch.domain.y, 1.0);
    let up_steps = 10u;
    let dh = 0.94 / f32(up_steps);
    let dy = dh * domain_h;
    var tau_up = 0.0;
    for (var i: u32 = 0u; i < up_steps; i++) {
        let h = 0.06 + (f32(i) + 0.5) * dh;
        tau_up += shadow_macro_sigma(uv, h) * dy;
    }
    textureStore(shadow_out, vec2<i32>(gid.xy), vec4<f32>(tau_low, tau_mid, tau_high, tau_up));
}

// Separable 9-tap periodic Gaussian blur (sigma ~ 2.0 texels ~ 2,200 u at 280k span).
@group(0) @binding(6) var blur_in: texture_2d<f32>;
@group(0) @binding(7) var blur_out: texture_storage_2d<rgba16float, write>;

fn blur_1d(gid: vec2<u32>, axis: vec2<i32>) {
    if gid.x >= SHADOW_SIZE || gid.y >= SHADOW_SIZE {
        return;
    }
    let weights = array<f32, 5>(0.2026, 0.1790, 0.1240, 0.0672, 0.0285);
    let n = i32(SHADOW_SIZE);
    let base = vec2<i32>(gid);
    var acc = textureLoad(blur_in, base, 0) * weights[0];
    for (var k: i32 = 1; k <= 4; k++) {
        let p = (base + axis * k + vec2<i32>(n)) % vec2<i32>(n);
        let m = (base - axis * k + vec2<i32>(n)) % vec2<i32>(n);
        acc += (textureLoad(blur_in, p, 0) + textureLoad(blur_in, m, 0)) * weights[k];
    }
    textureStore(blur_out, base, acc);
}

@compute @workgroup_size(8, 8, 1)
fn shadow_blur_h(@builtin(global_invocation_id) gid: vec3<u32>) {
    blur_1d(gid.xy, vec2<i32>(1, 0));
}

@compute @workgroup_size(8, 8, 1)
fn shadow_blur_v(@builtin(global_invocation_id) gid: vec3<u32>) {
    blur_1d(gid.xy, vec2<i32>(0, 1));
}
