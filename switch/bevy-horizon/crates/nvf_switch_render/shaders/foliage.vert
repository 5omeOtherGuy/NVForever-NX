#version 460

layout(location = 0) in vec3 in_pos;
layout(location = 1) in vec4 in_nrm;
layout(location = 2) in vec4 in_tan;
layout(location = 3) in vec2 in_uv;
layout(location = 4) in vec2 in_uv1;
layout(location = 5) in vec4 in_col;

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

layout(std140, binding = 1) uniform DrawIndexUbo {
    uint  u_draw_index;
    uint  u_pass_flags;
    float u_extra0;
    float u_extra1;
};

layout(location = 0) out vec3 v_world_pos;
layout(location = 1) out vec3 v_world_nrm;
layout(location = 2) out vec4 v_world_tan;
layout(location = 3) out vec2 v_uv;
layout(location = 4) out vec4 v_col;
layout(location = 5) flat out uint v_draw_idx;

void main() {
    uint idx = u_draw_index + uint(gl_InstanceID);
    DrawGpu d = draws[idx];
    vec4 wp = d.model * vec4(in_pos, 1.0);
    vec3 wn = normalize(mat3(d.model) * in_nrm.xyz + vec3(0.0, 1e-6, 0.0));
    vec3 wt = normalize(mat3(d.model) * in_tan.xyz + vec3(1e-6, 0.0, 0.0));
    vec4 col = in_col;

    uint flags = d.params1.x;
    if ((flags & 64u) != 0u) {
        // SpeedTree LeafCards: camera-facing quad offset in in_uv1.
        float wind = sin(u_cam_pos.w * 2.1 + wp.x * 0.02 + wp.z * 0.02) * d.params0.w;
        wp.xyz += u_cam_right.xyz * (in_uv1.x + wind) + u_cam_up.xyz * in_uv1.y;
    } else if ((flags & 128u) != 0u) {
        // Distant TreeBillboards: vertical-axis billboard facing camera horizontally.
        vec3 to_cam = u_cam_pos.xyz - wp.xyz;
        to_cam.y = 0.0;
        float len = max(length(to_cam), 1e-4);
        vec3 right = vec3(-to_cam.z / len, 0.0, to_cam.x / len);
        wp.xyz += right * in_uv1.x + vec3(0.0, in_uv1.y, 0.0);
    } else if ((flags & 256u) != 0u) {
        // GrassSway: wind displacement weighted by vertex alpha + distance fade.
        float sway_w = in_col.a;
        float phase = u_cam_pos.w * 2.4 + wp.x * 0.015 + wp.z * 0.015;
        float sway = sin(phase) * d.params0.w * sway_w;
        wp.x += sway;
        wp.z += sway * 0.7;
        float dist = distance(wp.xyz, u_cam_pos.xyz);
        float fade_end = max(d.params0.z, 100.0);
        float fade = clamp((fade_end - dist) / max(fade_end * 0.25, 1.0), 0.0, 1.0);
        col = vec4(in_col.rgb, fade);
    }

    gl_Position = u_view_proj * wp;
    v_world_pos = wp.xyz;
    v_world_nrm = wn;
    v_world_tan = vec4(wt, in_tan.w >= 0.0 ? 1.0 : -1.0);
    v_uv = in_uv;
    v_col = col;
    v_draw_idx = idx;
}
