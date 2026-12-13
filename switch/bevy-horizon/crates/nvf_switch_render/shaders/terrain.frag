#version 460

layout(location = 0) in vec3 v_world_pos;
layout(location = 1) in vec3 v_world_nrm;
layout(location = 2) in vec4 v_world_tan;
layout(location = 3) in vec2 v_uv;
layout(location = 4) in vec4 v_col;
layout(location = 5) in vec4 v_w03;
layout(location = 6) in vec2 v_w45;
layout(location = 7) flat in uint v_draw_idx;

layout(std140, binding = 0) uniform FrameUbo {
    mat4  u_view_proj;
    mat4  u_inv_view_proj;
    mat4  u_shadow_vp[2];
    vec4  u_cam_pos;
    vec4  u_cam_right;
    vec4  u_cam_up;
    vec4  u_sun_dir;
    vec4  u_sun_color;
    vec4  u_ambient_color;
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

// Base + up to 6 folded terrain layers + 2 shadow cascades = 16 samplers (exact Maxwell limit).
layout(binding = 0)  uniform sampler2D u_base_diff;
layout(binding = 1)  uniform sampler2D u_base_norm;
layout(binding = 2)  uniform sampler2D u_diff0;
layout(binding = 3)  uniform sampler2D u_diff1;
layout(binding = 4)  uniform sampler2D u_diff2;
layout(binding = 5)  uniform sampler2D u_diff3;
layout(binding = 6)  uniform sampler2D u_diff4;
layout(binding = 7)  uniform sampler2D u_diff5;
layout(binding = 8)  uniform sampler2D u_norm0;
layout(binding = 9)  uniform sampler2D u_norm1;
layout(binding = 10) uniform sampler2D u_norm2;
layout(binding = 11) uniform sampler2D u_norm3;
layout(binding = 12) uniform sampler2D u_norm4;
layout(binding = 13) uniform sampler2D u_norm5;
layout(binding = 14) uniform sampler2DShadow u_shadow0;
layout(binding = 15) uniform sampler2DShadow u_shadow1;

layout(location = 0) out vec4 o_color;

void main() {
    DrawGpu d = draws[v_draw_idx];
    uint count = d.params1.z;

    vec3 alb = texture(u_base_diff, v_uv).rgb;
    vec4 nrm_s = texture(u_base_norm, v_uv);

    if (count > 0u && v_w03.x > 0.002) {
        alb = mix(alb, texture(u_diff0, v_uv).rgb, v_w03.x);
        nrm_s = mix(nrm_s, texture(u_norm0, v_uv), v_w03.x);
    }
    if (count > 1u && v_w03.y > 0.002) {
        alb = mix(alb, texture(u_diff1, v_uv).rgb, v_w03.y);
        nrm_s = mix(nrm_s, texture(u_norm1, v_uv), v_w03.y);
    }
    if (count > 2u && v_w03.z > 0.002) {
        alb = mix(alb, texture(u_diff2, v_uv).rgb, v_w03.z);
        nrm_s = mix(nrm_s, texture(u_norm2, v_uv), v_w03.z);
    }
    if (count > 3u && v_w03.w > 0.002) {
        alb = mix(alb, texture(u_diff3, v_uv).rgb, v_w03.w);
        nrm_s = mix(nrm_s, texture(u_norm3, v_uv), v_w03.w);
    }
    if (count > 4u && v_w45.x > 0.002) {
        alb = mix(alb, texture(u_diff4, v_uv).rgb, v_w45.x);
        nrm_s = mix(nrm_s, texture(u_norm4, v_uv), v_w45.x);
    }
    if (count > 5u && v_w45.y > 0.002) {
        alb = mix(alb, texture(u_diff5, v_uv).rgb, v_w45.y);
        nrm_s = mix(nrm_s, texture(u_norm5, v_uv), v_w45.y);
    }

    alb *= v_col.rgb * d.base_color.rgb;

    vec3 N = normalize(v_world_nrm);
    vec3 tn = vec3(nrm_s.xy * 2.0 - 1.0, 0.0);
    tn.z = sqrt(max(1.0 - dot(tn.xy, tn.xy), 0.0));
    vec3 T = normalize(v_world_tan.xyz - N * dot(N, v_world_tan.xyz));
    vec3 B = cross(N, T) * v_world_tan.w;
    N = normalize(T * tn.x + B * tn.y + N * tn.z);

    vec3 to_cam = u_cam_pos.xyz - v_world_pos;
    float dist = length(to_cam);
    vec3 V = to_cam / max(dist, 1e-4);
    bool disp_lit = u_ambient_color.w > 0.5;

    vec3 lit = u_ambient_color.rgb * (0.90 + 0.10 * N.y);
    vec3 L = normalize(u_sun_dir.xyz);
    float ndl = max(dot(N, L), 0.0);
    vec3 spec_acc = vec3(0.0);
    if (ndl > 0.0 && u_sun_dir.w > 0.0) {
        float sh = 1.0;
        if (u_sun_color.w >= 0.5) {
            float bias = u_shadow_splits.z;
            vec3 op = v_world_pos + N * (bias * (dist < u_shadow_splits.x ? 1.0 : 2.5));
            if (dist < u_shadow_splits.x) {
                vec4 sc = u_shadow_vp[0] * vec4(op, 1.0);
                vec3 p = sc.xyz / sc.w;
                vec2 uv = vec2(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
                if (uv.x > 0.01 && uv.x < 0.99 && uv.y > 0.01 && uv.y < 0.99 && p.z > 0.0 && p.z < 1.0) {
                    float t = 1.0 / 1024.0;
                    sh = 0.25 * (
                        texture(u_shadow0, vec3(uv + vec2(-t, -t), p.z)) +
                        texture(u_shadow0, vec3(uv + vec2( t, -t), p.z)) +
                        texture(u_shadow0, vec3(uv + vec2(-t,  t), p.z)) +
                        texture(u_shadow0, vec3(uv + vec2( t,  t), p.z))
                    );
                }
            } else if (dist < u_shadow_splits.y) {
                vec4 sc = u_shadow_vp[1] * vec4(op, 1.0);
                vec3 p = sc.xyz / sc.w;
                vec2 uv = vec2(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
                if (uv.x > 0.01 && uv.x < 0.99 && uv.y > 0.01 && uv.y < 0.99 && p.z > 0.0 && p.z < 1.0) {
                    sh = texture(u_shadow1, vec3(uv, p.z));
                }
            }
        }
        vec3 srad = u_sun_color.rgb * (u_sun_dir.w * sh);
        lit += srad * ndl;
        vec3 H = normalize(L + V);
        vec3 s_col = disp_lit ? pow(max(srad, vec3(0.0)), vec3(2.2)) : srad;
        spec_acc += s_col * (pow(max(dot(N, H), 0.0), 16.0) * nrm_s.a * 0.18);
    }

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
        if (lg.color_int.w < 0.0) {
            float cos_a = dot(-ldir, normalize(lg.dir_cone.xyz));
            float cone = clamp((cos_a - lg.dir_cone.w) / max(1.0 - lg.dir_cone.w, 0.05), 0.0, 1.0);
            atten *= cone * cone;
        }
        lit += lg.color_int.rgb * (abs(lg.color_int.w) * atten * ndl_p);
    }

    vec3 color;
    if (disp_lit) {
        vec3 alb_disp = pow(max(alb, vec3(0.0)), vec3(1.0 / 2.2));
        color = pow(clamp(alb_disp * lit, vec3(0.0), vec3(1.0)), vec3(2.2)) + spec_acc;
    } else {
        color = alb * lit + spec_acc;
    }

    if (u_fog_color.a > 0.001) {
        float t = clamp((dist - u_fog_params.x) / max(u_fog_params.y - u_fog_params.x, 1.0), 0.0, 1.0);
        float f = (t > 0.0 ? pow(t, max(u_fog_params.z, 0.01)) : 0.0) * u_fog_color.a;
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
