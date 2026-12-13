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

layout(binding = 0) uniform sampler2D u_albedo;
layout(binding = 1) uniform sampler2D u_normal;
layout(binding = 2) uniform sampler2D u_emissive;

layout(location = 0) out vec4 o_color;

void main() {
    DrawGpu d = draws[v_draw_idx];
    uint flags = d.params1.x;
    vec4 tex = texture(u_albedo, v_uv);
    vec4 albedo = tex * d.base_color * v_col;
    if (albedo.a <= 0.002) discard;

    float dist = distance(u_cam_pos.xyz, v_world_pos);
    vec3 color;
    if ((flags & 1u) != 0u || (flags & 16u) != 0u) {
        color = albedo.rgb + d.emissive_color.rgb * u_shadow_splits.w;
    } else {
        vec3 N = normalize(v_world_nrm);
        if (!gl_FrontFacing) N = -N;
        vec3 lit = u_ambient_color.rgb * (0.90 + 0.10 * N.y);
        vec3 L = normalize(u_sun_dir.xyz);
        lit += u_sun_color.rgb * (u_sun_dir.w * max(dot(N, L), 0.0));

        uint nlights = min(u_counts.x, 32u);
        for (uint i = 0u; i < nlights; ++i) {
            LightGpu lg = lights[i];
            vec3 to_l = lg.pos_range.xyz - v_world_pos;
            float d2 = dot(to_l, to_l);
            float r = max(lg.pos_range.w, 1.0);
            float r2 = r * r;
            if (d2 >= r2) continue;
            float atten = clamp(1.0 - d2 / r2, 0.0, 1.0);
            float inv_d = inversesqrt(max(d2, 1e-4));
            lit += lg.color_int.rgb * (abs(lg.color_int.w) * atten * max(dot(N, to_l * inv_d), 0.0));
        }

        vec3 emissive = d.emissive_color.rgb;
        if ((flags & 8u) != 0u) emissive *= texture(u_emissive, v_uv).rgb;
        if (u_ambient_color.w > 0.5) {
            vec3 alb_disp = pow(max(albedo.rgb, vec3(0.0)), vec3(1.0 / 2.2));
            color = pow(clamp(alb_disp * lit, vec3(0.0), vec3(1.0)), vec3(2.2)) + emissive * u_shadow_splits.w;
        } else {
            color = albedo.rgb * lit + emissive * u_shadow_splits.w;
        }
    }

    if ((flags & 2048u) == 0u && (flags & 16u) == 0u && u_fog_color.a > 0.001) {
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

    o_color = vec4(color, albedo.a);
}
