#version 460

layout(location = 0) in vec2 in_pos;
layout(location = 1) in vec2 in_uv;
layout(location = 2) in vec4 in_col;
layout(location = 3) in vec4 in_extra;

layout(std140, binding = 0) uniform UiUbo {
    vec4 u_screen; // x=width, y=height, z=2/width, w=2/height
};

layout(location = 0) out vec2 v_uv;
layout(location = 1) out vec4 v_col;
layout(location = 2) out vec4 v_extra;

void main() {
    // Screen pixel space (origin top-left, +Y down) -> clip space (+Y up).
    float nx = in_pos.x * u_screen.z - 1.0;
    float ny = 1.0 - in_pos.y * u_screen.w;
    gl_Position = vec4(nx, ny, 0.5, 1.0);
    v_uv = in_uv;
    v_col = in_col;
    v_extra = in_extra;
}
