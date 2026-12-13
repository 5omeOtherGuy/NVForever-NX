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

layout(location = 0) out vec2 v_uv;
layout(location = 1) out vec4 v_col;
layout(location = 2) flat out uint v_draw_idx;

void main() {
    uint idx = u_draw_index + uint(gl_InstanceID);
    DrawGpu d = draws[idx];
    vec4 wp = d.model * vec4(in_pos, 1.0);
    vec4 clip = u_view_proj * wp;
    // Pin sky to reverse-Z far plane (0.00001 * w) so Early-Z rejects occluded sky pixels.
    clip.z = clip.w * 1e-5;
    gl_Position = clip;
    v_uv = in_uv;
    v_col = in_col;
    v_draw_idx = idx;
}
