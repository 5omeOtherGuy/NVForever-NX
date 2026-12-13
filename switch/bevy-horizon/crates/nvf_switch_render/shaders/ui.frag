#version 460

layout(location = 0) in vec2 v_uv;
layout(location = 1) in vec4 v_col;
layout(location = 2) in vec4 v_extra; // x=mode (0=solid, 1=tex, 2=alpha_mask_glyph), y/z/w reserved

layout(binding = 0) uniform sampler2D u_tex;

layout(location = 0) out vec4 o_color;

void main() {
    float mode = v_extra.x;
    vec4 c = v_col;
    if (mode > 1.5) {
        // FontAtlas alpha-mask glyph: texture alpha (or red channel) modulates text color.
        vec4 t = texture(u_tex, v_uv);
        c.a *= t.a;
    } else if (mode > 0.5) {
        // Textured UI quad (ImageNode, bitmap .fnt glyphs, loading screens, Pip-Boy/menus).
        vec4 t = texture(u_tex, v_uv);
        // Hardware sRGB texture samples linear; UI swapchain is RGBA8_Unorm, convert linear -> sRGB.
        vec3 srgb = pow(max(t.rgb, vec3(0.0)), vec3(1.0 / 2.2));
        c.rgb *= srgb;
        c.a *= t.a;
    }
    if (c.a <= 0.002) discard;
    o_color = c;
}
