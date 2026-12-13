#version 460

layout(location = 0) out vec2 v_uv;

void main() {
    // Fullscreen triangle covering [-1, 1] x [-1, 1], top-left UV (0, 0).
    vec2 pos = vec2((gl_VertexID == 1) ? 3.0 : -1.0, (gl_VertexID == 2) ? -3.0 : 1.0);
    v_uv = vec2((pos.x + 1.0) * 0.5, (1.0 - pos.y) * 0.5);
    gl_Position = vec4(pos, 0.0, 1.0);
}
