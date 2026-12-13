#version 460

layout(location = 0) in vec3  in_pos;
layout(location = 1) in vec4  in_nrm;
layout(location = 2) in vec4  in_tan;
layout(location = 3) in vec2  in_uv;
layout(location = 4) in vec4  in_col;
layout(location = 5) in uvec4 in_joints;
layout(location = 6) in vec4  in_weights;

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

struct BoneMat {
    vec4 r0;
    vec4 r1;
    vec4 r2;
};

layout(std430, binding = 1) readonly buffer BoneSsbo {
    BoneMat bones[];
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
    uint base = d.params1.y;

    vec4 w = in_weights;
    float wsum = w.x + w.y + w.z + w.w;
    if (wsum > 1e-5) {
        w /= wsum;
    } else {
        w = vec4(1.0, 0.0, 0.0, 0.0);
    }

    BoneMat b0 = bones[base + in_joints.x];
    BoneMat b1 = bones[base + in_joints.y];
    BoneMat b2 = bones[base + in_joints.z];
    BoneMat b3 = bones[base + in_joints.w];

    vec4 r0 = b0.r0 * w.x + b1.r0 * w.y + b2.r0 * w.z + b3.r0 * w.w;
    vec4 r1 = b0.r1 * w.x + b1.r1 * w.y + b2.r1 * w.z + b3.r1 * w.w;
    vec4 r2 = b0.r2 * w.x + b1.r2 * w.y + b2.r2 * w.z + b3.r2 * w.w;

    vec4 p4 = vec4(in_pos, 1.0);
    vec3 wp = vec3(dot(r0, p4), dot(r1, p4), dot(r2, p4));
    vec3 wn = normalize(vec3(dot(r0.xyz, in_nrm.xyz), dot(r1.xyz, in_nrm.xyz), dot(r2.xyz, in_nrm.xyz)) + vec3(0.0, 1e-6, 0.0));
    vec3 wt = normalize(vec3(dot(r0.xyz, in_tan.xyz), dot(r1.xyz, in_tan.xyz), dot(r2.xyz, in_tan.xyz)) + vec3(1e-6, 0.0, 0.0));

    vec4 clip = u_view_proj * vec4(wp, 1.0);
    if ((d.params1.x & 2u) != 0u) {
        clip.z = clip.w * (1.0 - 0.015625) + clip.z * 0.015625;
    }

    gl_Position = clip;
    v_world_pos = wp;
    v_world_nrm = wn;
    v_world_tan = vec4(wt, in_tan.w >= 0.0 ? 1.0 : -1.0);
    v_uv = in_uv;
    v_col = in_col;
    v_draw_idx = idx;
}
