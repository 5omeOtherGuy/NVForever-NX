#version 460

layout(location = 0) in vec2 v_uv;
layout(location = 1) in vec4 v_col;
layout(location = 2) flat in uint v_draw_idx;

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

layout(binding = 0) uniform sampler2D u_tex;

layout(location = 0) out vec4 o_color;

void main() {
    DrawGpu d = draws[v_draw_idx];
    vec4 tex = texture(u_tex, v_uv);
    vec4 c = tex * d.base_color * v_col;
    o_color = vec4(c.rgb + d.emissive_color.rgb, c.a);
}
