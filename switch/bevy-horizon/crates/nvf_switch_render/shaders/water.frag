#version 460

layout(location = 0) in vec3 v_world_pos;
layout(location = 1) in vec2 v_uv;
layout(location = 2) flat in uint v_draw_idx;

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
    vec4  base_color;     // shallow color (rgb) + opacity (a)
    vec4  emissive_color; // deep color (rgb) + fresnel_bias (a)
    vec4  params0;        // reflection color (rgb) + wave_scale (w)
    uvec4 params1;
};

layout(std430, binding = 0) readonly buffer DrawSsbo {
    DrawGpu draws[];
};

layout(binding = 0) uniform sampler2D u_noise;
layout(binding = 1) uniform sampler2D u_scene_depth;

layout(location = 0) out vec4 o_color;

float linear_depth_revz(float z) {
    float near_z = max(u_cam_right.w, 0.1);
    return near_z / max(z, 1e-6);
}

void main() {
    DrawGpu d = draws[v_draw_idx];
    float t = u_cam_pos.w;
    vec2 wuv = v_world_pos.xz * 0.0018;
    vec3 n1 = texture(u_noise, wuv + vec2(t * 0.03, t * 0.02)).xyz * 2.0 - 1.0;
    vec3 n2 = texture(u_noise, wuv * 1.7 + vec2(-t * 0.025, t * 0.035)).xyz * 2.0 - 1.0;
    vec3 to_cam = u_cam_pos.xyz - v_world_pos;
    float dist = length(to_cam);
    vec3 V = to_cam / max(dist, 1e-4);

    float ripple_fade = clamp(1.0 - dist / 10000.0, 0.0, 1.0);
    vec3 N = normalize(vec3((n1.x + n2.x) * 0.14 * ripple_fade, 1.0, (n1.y + n2.y) * 0.14 * ripple_fade));

    float ndv = clamp(dot(N, V), 0.0, 1.0);
    float fresnel = clamp(0.04 + 0.96 * pow(1.0 - ndv, 4.0), 0.0, 1.0);

    // Depth-aware shore absorption & foam using scene reverse-Z depth.
    vec2 suv = gl_FragCoord.xy * u_viewport.zw;
    float scene_z = texture(u_scene_depth, suv).r;
    float water_dist = linear_depth_revz(gl_FragCoord.z);
    float bed_dist = linear_depth_revz(scene_z);
    float depth_diff = max(bed_dist - water_dist, 0.0);
    float deep_t = clamp(depth_diff / 180.0, 0.0, 1.0);
    float shore_alpha = clamp(depth_diff / 28.0, 0.0, 1.0);

    vec3 water_col = mix(d.base_color.rgb, d.emissive_color.rgb, deep_t);
    vec3 refl_col = mix(u_fog_color.rgb, d.params0.rgb, 0.65);
    vec3 col = mix(water_col, refl_col, fresnel);

    // Sun specular glint.
    vec3 L = normalize(u_sun_dir.xyz);
    vec3 H = normalize(L + V);
    float spec = pow(max(dot(N, H), 0.0), 96.0) * u_sun_dir.w;
    col += u_sun_color.rgb * spec * 0.85;

    // Subtle shore foam edge.
    float foam = (1.0 - clamp(depth_diff / 18.0, 0.0, 1.0)) * 0.25;
    col += vec3(foam);

    // Distance fog.
    if (u_fog_color.a > 0.001) {
        float ft = clamp((dist - u_fog_params.x) / max(u_fog_params.y - u_fog_params.x, 1.0), 0.0, 1.0);
        float f = pow(ft, max(u_fog_params.z, 0.01)) * u_fog_color.a;
        col = mix(col, u_fog_color.rgb, f);
    }

    float alpha = clamp(mix(0.35, 0.94, deep_t) * shore_alpha * max(d.base_color.a, 0.8), 0.05, 0.98);
    o_color = vec4(col, alpha);
}
