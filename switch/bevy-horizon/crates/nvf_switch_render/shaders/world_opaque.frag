#version 460

layout(location = 0) in vec3 v_world_pos;
layout(location = 1) in vec3 v_world_nrm;
layout(location = 2) in vec4 v_world_tan;
layout(location = 3) in vec2 v_uv;
layout(location = 4) in vec4 v_col;
layout(location = 5) flat in uint v_draw_idx;

layout(std140, binding = 0) uniform FrameUbo {
    mat4  u_view_proj;
    mat4  u_inv_view_proj;
    mat4  u_shadow_vp[2];
    vec4  u_cam_pos;
    vec4  u_cam_right;
    vec4  u_cam_up;
    vec4  u_sun_dir;
    vec4  u_sun_color;
    vec4  u_ambient_color; // rgb=ambient (display if w>0.5 else linear), w=display_lighting
    vec4  u_fog_color;
    vec4  u_fog_params;
    vec4  u_shadow_splits;
    vec4  u_viewport;
    uvec4 u_counts;
};

struct DrawGpu {
    mat4  model;
    vec4  base_color;
    vec4  emissive_color;
    vec4  params0;
    uvec4 params1;
};

layout(std430, binding = 0) readonly buffer DrawSsbo {
    DrawGpu draws[];
};

struct LightGpu {
    vec4 pos_range;
    vec4 color_int;
    vec4 dir_cone;
};

layout(std430, binding = 2) readonly buffer LightSsbo {
    LightGpu lights[];
};

layout(binding = 0) uniform sampler2D u_albedo;
layout(binding = 1) uniform sampler2D u_normal;
layout(binding = 2) uniform sampler2D u_emissive;
layout(binding = 3) uniform sampler2DShadow u_shadow0;
layout(binding = 4) uniform sampler2DShadow u_shadow1;

layout(location = 0) out vec4 o_color;

void main() {
    DrawGpu d = draws[v_draw_idx];
    uint flags = d.params1.x;
    vec4 tex = texture(u_albedo, v_uv);
    vec4 albedo = tex * d.base_color * v_col;

    vec3 to_cam = u_cam_pos.xyz - v_world_pos;
    float dist = length(to_cam);
    vec3 V = to_cam / max(dist, 1e-4);

    vec3 color;
    if ((flags & 32u) != 0u) {
        // Pip-Boy RTT screen: unlit emissive, no fog.
        color = albedo.rgb;
    } else if ((flags & 1u) != 0u) {
        color = albedo.rgb + d.emissive_color.rgb * u_shadow_splits.w;
    } else {
        vec3 N = normalize(v_world_nrm);
        if (!gl_FrontFacing) N = -N;
        float spec_mask = d.params0.y;
        if ((flags & 4u) != 0u) {
            vec4 ns = texture(u_normal, v_uv);
            vec3 tn = vec3(ns.xy * 2.0 - 1.0, 0.0);
            tn.z = sqrt(max(1.0 - dot(tn.xy, tn.xy), 0.0));
            vec3 T = normalize(v_world_tan.xyz - N * dot(N, v_world_tan.xyz));
            vec3 B = cross(N, T) * v_world_tan.w;
            N = normalize(T * tn.x + B * tn.y + N * tn.z);
            spec_mask *= ns.a;
        }

        // Subtle hemisphere modulation preserves form in ambient-only shadows.
        float hemi = 0.90 + 0.10 * N.y;
        vec3 lit = u_ambient_color.rgb * hemi;
        vec3 spec_acc = vec3(0.0);
        float shininess = mix(64.0, 8.0, clamp(d.params0.x, 0.0, 1.0));
        bool disp_lit = u_ambient_color.w > 0.5;

        // Directional sun / moon light + 2-cascade PCF shadow (inlined, no CAL/PRET).
        vec3 L = normalize(u_sun_dir.xyz);
        float ndl = max(dot(N, L), 0.0);
        if (ndl > 0.0 && u_sun_dir.w > 0.0) {
            float sh = 1.0;
            if (u_sun_color.w >= 0.5) {
                float bias = u_shadow_splits.z;
                vec3 offset_pos = v_world_pos + N * (bias * (dist < u_shadow_splits.x ? 1.0 : 2.5));
                if (dist < u_shadow_splits.x) {
                    vec4 sc = u_shadow_vp[0] * vec4(offset_pos, 1.0);
                    vec3 p = sc.xyz / sc.w;
                    vec2 uv = vec2(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
                    if (uv.x > 0.01 && uv.x < 0.99 && uv.y > 0.01 && uv.y < 0.99 && p.z > 0.0 && p.z < 1.0) {
                        float t = 1.0 / 1024.0;
                        float s = 0.0;
                        s += texture(u_shadow0, vec3(uv + vec2(-t, -t), p.z));
                        s += texture(u_shadow0, vec3(uv + vec2( t, -t), p.z));
                        s += texture(u_shadow0, vec3(uv + vec2(-t,  t), p.z));
                        s += texture(u_shadow0, vec3(uv + vec2( t,  t), p.z));
                        sh = s * 0.25;
                    }
                } else if (dist < u_shadow_splits.y) {
                    vec4 sc = u_shadow_vp[1] * vec4(offset_pos, 1.0);
                    vec3 p = sc.xyz / sc.w;
                    vec2 uv = vec2(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
                    if (uv.x > 0.01 && uv.x < 0.99 && uv.y > 0.01 && uv.y < 0.99 && p.z > 0.0 && p.z < 1.0) {
                        float t = 1.0 / 1024.0;
                        float s = 0.0;
                        s += texture(u_shadow1, vec3(uv + vec2(-t, -t), p.z));
                        s += texture(u_shadow1, vec3(uv + vec2( t, -t), p.z));
                        s += texture(u_shadow1, vec3(uv + vec2(-t,  t), p.z));
                        s += texture(u_shadow1, vec3(uv + vec2( t,  t), p.z));
                        sh = s * 0.25;
                    }
                }
            }
            vec3 sun_rad = u_sun_color.rgb * (u_sun_dir.w * sh);
            lit += sun_rad * ndl;
            if (spec_mask > 0.01) {
                vec3 H = normalize(L + V);
                float ndh = max(dot(N, H), 0.0);
                vec3 s_col = disp_lit ? pow(max(sun_rad, vec3(0.0)), vec3(2.2)) : sun_rad;
                spec_acc += s_col * (pow(ndh, shininess) * spec_mask * 0.25);
            }
        }

        // Active dynamic point & spot lights (exact FNV GAME_ATTENUATION: 1 - d^2 / r^2).
        uint nlights = min(u_counts.x, 64u);
        for (uint i = 0u; i < nlights; ++i) {
            LightGpu lg = lights[i];
            vec3 to_l = lg.pos_range.xyz - v_world_pos;
            float d2 = dot(to_l, to_l);
            float r = max(lg.pos_range.w, 1.0);
            float r2 = r * r;
            if (d2 >= r2) continue;
            float inv_d = inversesqrt(max(d2, 1e-4));
            vec3 ldir = to_l * inv_d;
            float ndl_p = max(dot(N, ldir), 0.0);
            if (ndl_p <= 0.0) continue;
            float atten = clamp(1.0 - d2 / r2, 0.0, 1.0);
            float inten = abs(lg.color_int.w);
            if (lg.color_int.w < 0.0) {
                float cos_a = dot(-ldir, normalize(lg.dir_cone.xyz));
                float cone = clamp((cos_a - lg.dir_cone.w) / max(1.0 - lg.dir_cone.w, 0.05), 0.0, 1.0);
                atten *= cone * cone;
            }
            vec3 rad = lg.color_int.rgb * (inten * atten);
            lit += rad * ndl_p;
            if (spec_mask > 0.01) {
                vec3 H = normalize(ldir + V);
                vec3 s_col = disp_lit ? pow(max(rad, vec3(0.0)), vec3(2.2)) : rad;
                spec_acc += s_col * (pow(max(dot(N, H), 0.0), shininess) * spec_mask * 0.18);
            }
        }

        vec3 emissive = d.emissive_color.rgb;
        if ((flags & 8u) != 0u) {
            emissive *= texture(u_emissive, v_uv).rgb;
        }
        if (disp_lit) {
            // Exact NVForever display-value lighting sum: display(albedo) * sum_display -> linear.
            vec3 alb_disp = pow(max(albedo.rgb, vec3(0.0)), vec3(1.0 / 2.2));
            vec3 diff_disp = clamp(alb_disp * lit, vec3(0.0), vec3(1.0));
            color = pow(diff_disp, vec3(2.2)) + spec_acc + emissive * u_shadow_splits.w;
        } else {
            color = albedo.rgb * lit + spec_acc + emissive * u_shadow_splits.w;
        }
    }

    // Distance fog (single inline evaluation; skipped for Pip-Boy RTT & NO_FOG).
    if ((flags & (32u | 2048u)) == 0u && u_fog_color.a > 0.001) {
        float near_d = u_fog_params.x;
        float far_d = u_fog_params.y;
        float power = max(u_fog_params.z, 0.01);
        float t = clamp((dist - near_d) / max(far_d - near_d, 1.0), 0.0, 1.0);
        float f = (t > 0.0 ? pow(t, power) : 0.0) * u_fog_color.a;
        if (u_fog_params.w > 0.5) {
            vec3 c_srgb = pow(max(color, vec3(0.0)), vec3(1.0 / 2.2));
            vec3 f_srgb = pow(max(u_fog_color.rgb, vec3(0.0)), vec3(1.0 / 2.2));
            color = pow(max(mix(c_srgb, f_srgb, f), vec3(0.0)), vec3(2.2));
        } else {
            color = mix(color, u_fog_color.rgb, f);
        }
    }

    o_color = vec4(color, 1.0);
}
