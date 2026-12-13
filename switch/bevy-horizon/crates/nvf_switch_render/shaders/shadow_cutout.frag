#version 460

layout(location = 0) in vec2 v_uv;
layout(location = 1) in float v_alpha_cut;

layout(binding = 0) uniform sampler2D u_albedo;

void main() {
    float a = texture(u_albedo, v_uv).a;
    if (a < max(v_alpha_cut, 0.25)) discard;
}
