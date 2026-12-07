// Cloud-Aware Physical Sky IBL Compute Shaders (physical_ibl.rs; Bauer, SIGGRAPH 2019,
// slides 66-68) [documented:
// cited paper]. Clean-room implementation for Physical lighting outdoors only.
//
// Three compute entry points update the persistent EnvironmentMapLight cubemaps in-place:
// 1. `cloud_ibl_compose` (32x32x6): composites a lightweight 10-step macro volumetric cloud
//    + 8 km cirrus pass over the CPU-synthesized clear-sky+ground `base_sky` cubemap,
//    attenuating the specular sun disc/aureole by actual cloud transmittance along each ray.
// 2. `cloud_ibl_diffuse` (16x16x6): 32-tap cosine-weighted Fibonacci hemisphere irradiance
//    convolution matching `physical_ibl.rs::convolve_diffuse`.
// 3. `cloud_ibl_specular` (mips 1..4): GGX importance-sampled specular prefilter matching
//    `physical_ibl.rs::prefilter_specular`.

struct CloudIblUniform {
    // rgb: physical direct sun colour; w: diffuse sky_lut boost (0.85 when physical sky LUT active, else 1.0).
    sun_color: vec4<f32>,
    // xyz: unit sun direction; w: > 0.5 outdoors.
    sun_dir: vec4<f32>,
    // xyz: camera world position (Bevy); w: specular mip level (1..4) for `cloud_ibl_specular`.
    cam_mip: vec4<f32>,
}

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

// Pass 1 bindings (@group(0): IBL compose inputs/outputs, @group(1): CloudArchetypeGpu).
@group(0) @binding(0) var<uniform> ibl: CloudIblUniform;
@group(0) @binding(1) var base_sky: texture_cube<f32>;
@group(0) @binding(2) var cube_sampler: sampler;
@group(0) @binding(3) var env_diff_out: texture_storage_2d_array<rgba16float, write>;
@group(0) @binding(4) var env_spec_out: texture_storage_2d_array<rgba16float, write>;
@group(0) @binding(5) var target_spec_mip0: texture_storage_2d_array<rgba16float, write>;

@group(1) @binding(0) var<uniform> vc_arch: CloudArchetypeUniform;
@group(1) @binding(1) var vc_archetypes: texture_2d_array<f32>;
@group(1) @binding(2) var vc_height_lut: texture_2d<f32>;
@group(1) @binding(3) var vc_curl_map: texture_2d<f32>;
@group(1) @binding(4) var vc_repeat_sampler: sampler;
@group(1) @binding(5) var vc_clamp_sampler: sampler;
@group(1) @binding(6) var vc_shape_volume: texture_3d<f32>;
@group(1) @binding(7) var vc_detail_volume: texture_3d<f32>;
@group(1) @binding(8) var vc_shadow_field: texture_2d<f32>;

const IBL_TAU: f32 = 6.28318530718;
const IBL_GOLDEN_ANGLE: f32 = 2.3999632;
const IBL_SPEC_MIPS: u32 = 5u;
const IBL_LIP: f32 = 780.0;
const IBL_RAMP_FLOOR: f32 = 0.15;

// Matches `physical_ibl.rs::sample_cube_dir` + `cube_to_world`.
fn ibl_face_world_dir(u: f32, v: f32, face: u32) -> vec3<f32> {
    let sc = 2.0 * u - 1.0;
    let tc = 2.0 * v - 1.0;
    var d = vec3<f32>(0.0, 1.0, 0.0);
    if face == 0u {
        d = vec3<f32>(1.0, -tc, -sc);
    } else if face == 1u {
        d = vec3<f32>(-1.0, -tc, sc);
    } else if face == 2u {
        d = vec3<f32>(sc, 1.0, tc);
    } else if face == 3u {
        d = vec3<f32>(sc, -1.0, -tc);
    } else if face == 4u {
        d = vec3<f32>(sc, -tc, 1.0);
    } else {
        d = vec3<f32>(-sc, -tc, -1.0);
    }
    let n = normalize(d);
    return vec3<f32>(n.x, n.y, -n.z);
}

fn ibl_world_to_cube(w_dir: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(w_dir.x, w_dir.y, -w_dir.z);
}

fn ibl_hg(cos_t: f32, g: f32) -> f32 {
    let g2 = g * g;
    let denom = max(1.0 + g2 - 2.0 * g * cos_t, 0.015);
    return (1.0 - g2) / (denom * sqrt(denom));
}

fn ibl_shell_roots(origin: vec3<f32>, dir: vec3<f32>, target_h: f32) -> vec3<f32> {
    let twice_r = 2.0 * max(vc_arch.domain.z, 1.0);
    let a = dot(dir.xz, dir.xz) / twice_r;
    let b = dir.y;
    let c = (origin.y - vc_arch.domain.x) - target_h;
    if abs(a) < 1e-10 {
        if abs(b) < 1e-6 {
            return vec3<f32>(0.0);
        }
        let t = -c / b;
        return vec3<f32>(1.0, t, t);
    }
    let disc = b * b - 4.0 * a * c;
    if disc < 0.0 {
        return vec3<f32>(0.0);
    }
    let s = sqrt(disc);
    let inv = 0.5 / a;
    let r0 = (-b - s) * inv;
    let r1 = (-b + s) * inv;
    return vec3<f32>(1.0, min(r0, r1), max(r0, r1));
}

fn ibl_above(pos: vec3<f32>, cam_xz: vec2<f32>) -> f32 {
    let d = pos.xz - cam_xz;
    let drop = dot(d, d) / (2.0 * max(vc_arch.domain.z, 1.0));
    return pos.y - vc_arch.domain.x + drop;
}

// Fast macro cloud density + height fraction matching `cloud_shadow_field.wesl::shadow_macro_sigma`
// (2D archetype maps + height LUT only — exact at 32x32 cubemap angular resolution).
fn ibl_macro_density(pos: vec3<f32>, cam_xz: vec2<f32>) -> vec2<f32> {
    let domain_h = max(vc_arch.domain.y, 1.0);
    let above = ibl_above(pos, cam_xz);
    if above <= 0.0 || above >= domain_h {
        return vec2<f32>(0.0);
    }
    let h_norm = above / domain_h;
    let inv_span = vc_arch.map_xform.z;
    let base_uv = pos.xz * inv_span + vc_arch.map_xform.xy;
    let w = vc_arch.weights;
    let w_deck = clamp(w.z + w.w, 0.0, 1.0);

    var sigma_cells = 0.0;
    if w_deck < 0.995 {
        let lean_uv = vec2<f32>(1.0, 0.55) * (4200.0 * h_norm * inv_span);
        let uv_c = base_uv + lean_uv;
        var pvr = vec3<f32>(0.0);
        var w_cells = 0.0;
        if w.x > 0.005 {
            pvr += w.x * textureSampleLevel(vc_archetypes, vc_repeat_sampler, uv_c, 0, 2.0).rgb;
            w_cells += w.x;
        }
        if w.y > 0.005 {
            pvr += w.y * textureSampleLevel(vc_archetypes, vc_repeat_sampler, uv_c, 1, 2.0).rgb;
            w_cells += w.y;
        }
        if w_cells > 0.0 {
            let pv = pvr / w_cells;
            let p_b = clamp(0.5 + (pv.x - 0.5) * vc_arch.shape.x, 0.0, 1.0);
            let thr = vc_arch.shape.y;
            let inv_w = 1.0 / max(vc_arch.shape.z, 0.01);
            let d_cap = (p_b - thr) * inv_w;
            if d_cap > 0.0 {
                let tower_exp = max(vc_arch.lab8.x, 0.25);
                let vig = pow(clamp(pv.y, 0.0, 1.0), tower_exp);
                let top = max(mix(vc_arch.shape2.x, vc_arch.shape2.y, vig), 0.10);
                let h_in = h_norm / top;
                if h_in < 1.0 {
                    let row = mix(vc_arch.shape2.z, vc_arch.shape2.w, vig);
                    let lut = textureSampleLevel(vc_height_lut, vc_clamp_sampler, vec2<f32>(h_in, (4.5 + row * 3.0) / 8.0), 0.0);
                    let base_d = d_cap - lut.r;
                    if base_d > 0.0 {
                        let c_s = vc_arch.carve.x * mix(1.0, 0.55, smoothstep(0.0, 0.25, h_in));
                        let s_post = max(base_d - c_s * 0.48, 0.0);
                        let cap_s = max(1.0 - lut.r, 0.05);
                        let norm_s = clamp(s_post / cap_s, 0.0, 1.0);
                        let det_mean = mix(vc_arch.carve.y, vc_arch.carve.z, lut.b);
                        let det_cut = (1.6 * vc_arch.lab1.x) * (1.0 - det_mean) * 0.55;
                        let s_final = clamp(norm_s - det_cut * (1.0 - norm_s), 0.0, 1.0);
                        let ramp = mix(IBL_RAMP_FLOOR, 1.0, smoothstep(0.0, 0.50, s_final));
                        let base_fade = smoothstep(0.0, IBL_LIP, above);
                        let top_fade = smoothstep(0.0, IBL_LIP, (top - h_norm) * domain_h);
                        let mantle = exp2(-vc_arch.carve.w * (1.0 - ramp));
                        sigma_cells = vc_arch.ground_bounce.w * mantle * base_fade * top_fade;
                    }
                }
            }
        }
    }

    var sigma_deck = 0.0;
    if w_deck > 0.005 {
        let lean_uv = vec2<f32>(1.0, 0.55) * (2400.0 * h_norm * inv_span);
        let uv_d = base_uv + lean_uv;
        let cov_gain = mix(0.76, 1.18, smoothstep(0.08, 0.90, vc_arch.map_xform.w));
        var m = vec3<f32>(0.0);
        if w.z > 0.005 {
            let d = textureSampleLevel(vc_archetypes, vc_repeat_sampler, uv_d, 2, 2.0).rgb;
            m += (w.z / w_deck) * vec3<f32>(clamp(d.r * cov_gain, 0.0, 1.0), d.g, d.b);
        }
        if w.w > 0.005 {
            let a = textureSampleLevel(vc_archetypes, vc_repeat_sampler, uv_d, 3, 2.0).rgb;
            m += (w.w / w_deck) * vec3<f32>(clamp(a.r * cov_gain, 0.0, 1.0), a.g, a.b);
        }
        if m.x > 0.02 {
            let local_top = max(mix(0.24, 1.0, m.y), 0.16);
            let h_in = h_norm / local_top;
            if h_in < 1.0 {
                let lut = textureSampleLevel(vc_height_lut, vc_clamp_sampler, vec2<f32>(h_in, (0.5 + clamp(m.z, 0.0, 1.0) * 3.0) / 8.0), 0.0);
                let prof = lut.r;
                if prof > 0.01 {
                    let s_eff = clamp(m.x * prof - 0.18, 0.0, 1.0);
                    let base_fade = smoothstep(0.0, 900.0, above);
                    let top_fade = smoothstep(0.0, 1100.0, (local_top - h_norm) * domain_h);
                    let ramp = mix(0.18, 1.0, smoothstep(0.0, 0.55, s_eff));
                    let stops = clamp(vc_arch.carve.w * 0.72, 2.2, 4.0);
                    let deck_scale = mix(0.68, 0.95, clamp(w.w / w_deck, 0.0, 1.0));
                    sigma_deck = vc_arch.ground_bounce.w * deck_scale * exp2(-stops * (1.0 - ramp)) * base_fade * top_fade;
                }
            }
        }
    }

    return vec2<f32>(mix(sigma_cells, sigma_deck, w_deck), h_norm);
}

fn ibl_trace_clouds(origin: vec3<f32>, dir: vec3<f32>) -> vec4<f32> {
    if dir.y <= 0.005 || vc_arch.sky_upper.w < 0.5 || vc_arch.map_xform.w <= 0.002 {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }
    let domain_h = max(vc_arch.domain.y, 1.0);
    let max_dist = min(vc_arch.domain.w, 460000.0);
    let r_bot = ibl_shell_roots(origin, dir, 0.0);
    let r_top = ibl_shell_roots(origin, dir, domain_h);
    if r_bot.x < 0.5 || r_bot.z <= 0.0 {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }
    let t_start = max(select(r_bot.y, r_bot.z, r_bot.y <= 0.0), 0.0);
    var t_end = max_dist;
    if r_top.x > 0.5 && r_top.z > t_start {
        t_end = min(select(r_top.y, r_top.z, r_top.y <= t_start), max_dist);
    }

    let cos_t = clamp(dot(dir, vc_arch.light_dir.xyz), -1.0, 1.0);
    let day = smoothstep(0.05, 0.55, vc_arch.light_dir.w);
    let night_w = 1.0 - smoothstep(0.02, 0.25, vc_arch.light_dir.w);
    let overcast_w = clamp(vc_arch.weights.z + vc_arch.weights.w, 0.0, 1.0);
    let sunup = smoothstep(0.0, 0.35, vc_arch.light_dir.y);
    let inv_span = vc_arch.map_xform.z;
    let reach = max(vc_arch.lab0.z, 0.05);
    let b2 = mix(vc_arch.lab0.w, min(vc_arch.lab0.w, 0.17), night_w);
    let p0 = min(ibl_hg(cos_t, vc_arch.lab3.x), vc_arch.lab3.w);
    let p1 = min(ibl_hg(cos_t, min(vc_arch.lab3.y, 0.25)), vc_arch.lab3.w);
    let flash_peak = max(vc_arch.flash.r, max(vc_arch.flash.g, vc_arch.flash.b));

    var accum = vec3<f32>(0.0);
    var trans = 1.0;

    if t_end > t_start + 50.0 {
        let steps = 10u;
        let dt = (t_end - t_start) / f32(steps);
        for (var i: u32 = 0u; i < steps; i++) {
            if trans < 0.02 {
                break;
            }
            let t = t_start + (f32(i) + 0.5) * dt;
            let pos = origin + dir * t;
            let samp = ibl_macro_density(pos, origin.xz);
            let sigma = samp.x * smoothstep(max_dist, max_dist * 0.72, t);
            if sigma > 1e-6 {
                let h_norm = samp.y;
                let sh_uv = pos.xz * inv_span + vc_arch.map_xform.xy;
                let sh = textureSampleLevel(vc_shadow_field, vc_repeat_sampler, sh_uv, 0.0);
                var tau_macro = 0.0;
                if h_norm <= 0.06 {
                    tau_macro = sh.r;
                } else if h_norm <= 0.36 {
                    tau_macro = mix(sh.r, sh.g, (h_norm - 0.06) / 0.30);
                } else if h_norm <= 0.68 {
                    tau_macro = mix(sh.g, sh.b, (h_norm - 0.36) / 0.32);
                } else {
                    tau_macro = mix(sh.b, 0.0, (h_norm - 0.68) / 0.32);
                }
                let tau_sun = tau_macro * reach;
                let tau_up = sh.a * pow(max(1.0 - h_norm, 0.0), 1.25) * max(vc_arch.lab2.y, 0.05);
                let sky_ao = mix(0.28, 1.0, exp(-0.42 * tau_up));
                let back = vc_arch.lab2.x * 0.65 * mix(1.0, 0.52, night_w);
                let two = max(p0, back) * exp(-tau_sun) + vc_arch.lab3.z * max(p1, back) * exp(-b2 * tau_sun)
                    + vc_arch.lab7.y * exp(-vc_arch.lab7.x * tau_sun);
                let direct = vc_arch.sun_color.rgb * (0.29 * two * vc_arch.lab1.z);
                let zenith_amb = vc_arch.sky_upper.rgb * (0.35 + 0.65 * h_norm) * sky_ao * 0.80;
                let ring_amb = vc_arch.sky_horizon.rgb * (1.0 - 0.55 * h_norm) * mix(0.35, 1.0, exp(-0.35 * tau_sun))
                    * mix(0.45, 0.14, smoothstep(0.55, 1.0, sunup));
                let ground_amb = vc_arch.ground_bounce.rgb * (0.05 * (1.0 - h_norm));
                let amb_gain = mix(2.2 * pow(0.13, sunup), 1.35, night_w) * vc_arch.lab1.y;
                let cell_lit = direct + (zenith_amb * 1.15 + ring_amb * 0.90 + ground_amb * 0.60) * amb_gain;
                let ov_sky = mix(vc_arch.sky_horizon.rgb, vc_arch.sky_upper.rgb, 0.45 + 0.30 * h_norm);
                let ov_occ = mix(0.28, 1.0, exp(-0.44 * tau_sun * 0.72)) * mix(0.42, 1.0, sky_ao);
                let ov_lit = direct * 1.05 + ov_sky * (0.60 + 0.55 * h_norm) * ov_occ * 0.64;
                var lit = mix(cell_lit, ov_lit, overcast_w);
                if flash_peak > 1e-4 {
                    let d_f = length(vc_arch.flash_pos.xyz - pos);
                    lit += vc_arch.flash.rgb * (0.16 + 1.8 * exp(-d_f * max(vc_arch.flash_pos.w, 1e-6)));
                }
                let step_t = exp(-sigma * dt);
                accum += trans * (1.0 - step_t) * lit;
                trans *= step_t;
            }
        }
    }

    // Analytical 8 km cirrus veil contribution for upper-hemisphere sky IBL.
    let cirrus_strength = vc_arch.sky_horizon.w;
    if trans > 0.05 && cirrus_strength > 0.01 && dir.y > 0.02 {
        let rc = ibl_shell_roots(origin, dir, domain_h + 20000.0);
        if rc.x > 0.5 && rc.z > 0.0 {
            let tc = select(rc.y, rc.z, rc.y <= 0.0);
            if tc > 0.0 && tc < 420000.0 {
                let hit_xz = (origin + dir * tc).xz;
                let uv_c = hit_xz * 0.68 * inv_span + vc_arch.map_xform.xy;
                let w = vc_arch.weights;
                let c_a = w.x * textureSampleLevel(vc_archetypes, vc_repeat_sampler, uv_c, 0, 2.0).a
                    + w.y * textureSampleLevel(vc_archetypes, vc_repeat_sampler, uv_c, 1, 2.0).a
                    + w.z * textureSampleLevel(vc_archetypes, vc_repeat_sampler, uv_c, 2, 2.0).a
                    + w.w * textureSampleLevel(vc_archetypes, vc_repeat_sampler, uv_c, 3, 2.0).a;
                let alpha = clamp(c_a * cirrus_strength * 0.42 * vc_arch.lab5.w * smoothstep(420000.0, 190000.0, tc), 0.0, 0.35);
                if alpha > 1e-4 {
                    let ph_c = min(mix(0.62, ibl_hg(cos_t, 0.64), 0.50), 2.8);
                    let c_col = vc_arch.sun_color.rgb * (0.58 * ph_c) + mix(vc_arch.sky_horizon.rgb, vc_arch.sky_upper.rgb, 0.45) * 0.42;
                    accum += trans * c_col * alpha;
                    trans *= (1.0 - alpha);
                }
            }
        }
    }

    // Clamp to keep half-float cubemap finite and well-behaved for GGX prefiltering.
    return vec4<f32>(clamp(accum, vec3<f32>(0.0), vec3<f32>(256.0)), clamp(trans, 0.0, 1.0));
}

@compute @workgroup_size(8, 8, 1)
fn cloud_ibl_compose(@builtin(global_invocation_id) gid: vec3<u32>) {
    if gid.x >= 32u || gid.y >= 32u || gid.z >= 6u {
        return;
    }
    let u = (f32(gid.x) + 0.5) / 32.0;
    let v = (f32(gid.y) + 0.5) / 32.0;
    let dir = ibl_face_world_dir(u, v, gid.z);
    let base = textureSampleLevel(base_sky, cube_sampler, ibl_world_to_cube(dir), 0.0).rgb;

    let horizon_vis = smoothstep(-0.08, 0.15, ibl.sun_dir.y);
    let ground_mask = smoothstep(-0.05, 0.02, dir.y);
    let cos_s = clamp(dot(dir, ibl.sun_dir.xyz), 0.0, 1.0);
    let aureole = 0.22 * pow(cos_s, 12.0) + 1.2 * pow(cos_s, 64.0);
    let disc = smoothstep(0.9985, 0.9996, cos_s) * 8.0;
    let sun_term = ibl.sun_color.rgb * (horizon_vis * ground_mask * (aureole + disc));

    let clouds = ibl_trace_clouds(ibl.cam_mip.xyz, dir);
    let cloud_t = clouds.a;
    let cloud_rgb = clouds.rgb;

    let overcast_cover = clamp((vc_arch.weights.z + vc_arch.weights.w) * vc_arch.map_xform.w, 0.0, 1.0);
    let ground_atten = select(1.0, mix(1.0, 0.78, overcast_cover), dir.y < 0.0);

    let diff_col = max((base * ibl.sun_color.w * ground_atten) * cloud_t + cloud_rgb * 0.85, vec3<f32>(0.0));
    let spec_col = max((base * ground_atten) * cloud_t + cloud_rgb + sun_term * cloud_t, vec3<f32>(0.0));

    let px = vec2<i32>(gid.xy);
    let layer = i32(gid.z);
    textureStore(env_diff_out, px, layer, vec4<f32>(diff_col, 1.0));
    textureStore(env_spec_out, px, layer, vec4<f32>(spec_col, 1.0));
    textureStore(target_spec_mip0, px, layer, vec4<f32>(spec_col, 1.0));
}

// Pass 2 & 3 bindings (@group(0): shared uniform + sampler at 0 & 2, source cube at 6, dst array at 7).
@group(0) @binding(6) var conv_src: texture_cube<f32>;
@group(0) @binding(7) var conv_dst: texture_storage_2d_array<rgba16float, write>;

fn ibl_tangent_basis(n: vec3<f32>) -> mat2x3<f32> {
    let s = select(-1.0, 1.0, n.z >= 0.0);
    let a = -1.0 / (s + n.z);
    let b = n.x * n.y * a;
    let t = vec3<f32>(1.0 + s * n.x * n.x * a, s * b, -s * n.x);
    let bt = vec3<f32>(b, s + n.y * n.y * a, -n.y);
    return mat2x3<f32>(t, bt);
}

fn ibl_radical_inverse_vdc(bits_in: u32) -> f32 {
    var bits = (bits_in << 16u) | (bits_in >> 16u);
    bits = ((bits & 0x55555555u) << 1u) | ((bits & 0xAAAAAAAAu) >> 1u);
    bits = ((bits & 0x33333333u) << 2u) | ((bits & 0xCCCCCCCCu) >> 2u);
    bits = ((bits & 0x0F0F0F0Fu) << 4u) | ((bits & 0xF0F0F0F0u) >> 4u);
    bits = ((bits & 0x00FF00FFu) << 8u) | ((bits & 0xFF00FF00u) >> 8u);
    return f32(bits) * 2.3283064e-10;
}

@compute @workgroup_size(8, 8, 1)
fn cloud_ibl_diffuse(@builtin(global_invocation_id) gid: vec3<u32>) {
    if gid.x >= 16u || gid.y >= 16u || gid.z >= 6u {
        return;
    }
    let u = (f32(gid.x) + 0.5) / 16.0;
    let v = (f32(gid.y) + 0.5) / 16.0;
    let n = ibl_face_world_dir(u, v, gid.z);
    let basis = ibl_tangent_basis(n);
    let t = basis[0];
    let b = basis[1];
    var sum = vec3<f32>(0.0);
    for (var i: u32 = 0u; i < 32u; i++) {
        let r2 = (f32(i) + 0.5) / 32.0;
        let sin_theta = sqrt(r2);
        let cos_theta = sqrt(max(1.0 - r2, 0.0));
        let phi = f32(i) * IBL_GOLDEN_ANGLE;
        let l = normalize(t * (sin_theta * cos(phi)) + b * (sin_theta * sin(phi)) + n * cos_theta);
        sum += textureSampleLevel(conv_src, cube_sampler, ibl_world_to_cube(l), 0.0).rgb;
    }
    textureStore(conv_dst, vec2<i32>(gid.xy), i32(gid.z), vec4<f32>(sum / 32.0, 1.0));
}

@compute @workgroup_size(8, 8, 1)
fn cloud_ibl_specular(@builtin(global_invocation_id) gid: vec3<u32>) {
    let mip = u32(round(ibl.cam_mip.w));
    let side = max(32u >> mip, 1u);
    if gid.x >= side || gid.y >= side || gid.z >= 6u {
        return;
    }
    let u = (f32(gid.x) + 0.5) / f32(side);
    let v = (f32(gid.y) + 0.5) / f32(side);
    let n = ibl_face_world_dir(u, v, gid.z);
    let pr = f32(mip) / f32(IBL_SPEC_MIPS - 1u);
    let alpha = max(pr * pr, 0.045 * 0.045);
    let a2 = alpha * alpha;
    var sample_count = 64u;
    if mip == 1u {
        sample_count = 32u;
    } else if mip == 2u {
        sample_count = 48u;
    }
    let basis = ibl_tangent_basis(n);
    let t = basis[0];
    let b = basis[1];
    var sum = vec3<f32>(0.0);
    var weight = 0.0;
    for (var i: u32 = 0u; i < sample_count; i++) {
        let xi_u = f32(i) / f32(sample_count);
        let xi_v = ibl_radical_inverse_vdc(i);
        let phi = IBL_TAU * xi_u;
        let cos_theta = sqrt(max((1.0 - xi_v) / (1.0 + (a2 - 1.0) * xi_v), 0.0));
        let sin_theta = sqrt(max(1.0 - cos_theta * cos_theta, 0.0));
        let h = t * (sin_theta * cos(phi)) + b * (sin_theta * sin(phi)) + n * cos_theta;
        let l = normalize(2.0 * dot(n, h) * h - n);
        let ndl = max(dot(n, l), 0.0);
        if ndl > 0.0 {
            sum += textureSampleLevel(conv_src, cube_sampler, ibl_world_to_cube(l), 0.0).rgb * ndl;
            weight += ndl;
        }
    }
    let out_col = select(
        textureSampleLevel(conv_src, cube_sampler, ibl_world_to_cube(n), 0.0).rgb,
        sum / weight,
        weight > 0.0,
    );
    textureStore(conv_dst, vec2<i32>(gid.xy), i32(gid.z), vec4<f32>(out_col, 1.0));
}
