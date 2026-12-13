#version 460

layout(location = 0) in vec3 in_pos;
layout(location = 1) in vec4 in_nrm;
layout(location = 2) in vec4 in_tan;
layout(location = 3) in vec2 in_uv;
layout(location = 4) in vec4 in_col;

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
    vec3 lp = in_pos;

    // Gentle SpeedTree bark wind rock when BARK_WIND flag (512) is set.
    if ((d.params1.x & 512u) != 0u) {
        float h = max(lp.y, 0.0) * 0.01;
        float phase = u_cam_pos.w * 1.4 + d.model[3].x * 0.01 + d.model[3].z * 0.01;
        float sway = sin(phase) * d.params0.w * h * h;
        lp.x += sway;
        lp.z += sway * 0.6;
    }

    vec4 wp = d.model * vec4(lp, 1.0);
    mat3 nm = mat3(d.model);
    vec3 wn = normalize(nm * in_nrm.xyz + vec3(0.0, 1e-6, 0.0));
    vec3 wt = normalize(nm * in_tan.xyz + vec3(1e-6, 0.0, 0.0));

    vec4 clip = u_view_proj * wp;
    // First-person viewmodel reverse-Z depth squeeze into [1 - 1/64, 1.0].
    if ((d.params1.x & 2u) != 0u) {
        clip.z = clip.w * (1.0 - 0.015625) + clip.z * 0.015625;
    }

    gl_Position = clip;
    v_world_pos = wp.xyz;
    v_world_nrm = wn;
    v_world_tan = vec4(wt, in_tan.w >= 0.0 ? 1.0 : -1.0);
    v_uv = in_uv;
    v_col = in_col;
    v_draw_idx = idx;
}
