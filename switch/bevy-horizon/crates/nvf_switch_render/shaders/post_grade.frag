#version 460

layout(location = 0) in vec2 v_uv;

layout(std140, binding = 0) uniform PostGradeUbo {
    vec4 u_bcs;       // x=brightness, y=contrast, z=saturation, w=exposure
    vec4 u_tint;      // rgb=tint_color, a=tint_strength
    vec4 u_fade;      // rgb=fade_color, a=fade_amount
    vec4 u_cinematic; // x=tonemap_mode (0=legacy clamp, 1=ACES), y=fxaa_on, z=1/w, w=1/h
    vec4 u_blur;      // x=blur_radius, y=double_vision, z=radial_str, w=contrast_avg_lum
};

layout(binding = 0) uniform sampler2D u_hdr;

layout(location = 0) out vec4 o_color;

float luma(vec3 c) {
    return dot(c, vec3(0.2125, 0.7154, 0.0721));
}

void main() {
    vec3 c = texture(u_hdr, v_uv).rgb;
    if (u_cinematic.y > 0.5) {
        // Lightweight single-pass FXAA-style edge anti-aliasing on HDR target.
        vec2 px = u_cinematic.zw;
        vec3 nw = texture(u_hdr, v_uv + vec2(-px.x, -px.y)).rgb;
        vec3 ne = texture(u_hdr, v_uv + vec2( px.x, -px.y)).rgb;
        vec3 sw = texture(u_hdr, v_uv + vec2(-px.x,  px.y)).rgb;
        vec3 se = texture(u_hdr, v_uv + vec2( px.x,  px.y)).rgb;
        float lm = luma(c);
        float lnw = luma(nw), lne = luma(ne), lsw = luma(sw), lse = luma(se);
        float lmin = min(lm, min(min(lnw, lne), min(lsw, lse)));
        float lmax = max(lm, max(max(lnw, lne), max(lsw, lse)));
        float range = lmax - lmin;
        if (range > max(0.05, lmax * 0.125)) {
            vec2 dir = vec2(-((lnw + lne) - (lsw + lse)), ((lnw + lsw) - (lne + lse)));
            float dmin = max((lnw + lne + lsw + lse) * 0.03125, 0.0078125);
            float rcp = 1.0 / (min(abs(dir.x), abs(dir.y)) + dmin);
            dir = clamp(dir * rcp, vec2(-4.0), vec2(4.0)) * px;
            vec3 a = 0.5 * (texture(u_hdr, v_uv + dir * (1.0 / 3.0 - 0.5)).rgb +
                            texture(u_hdr, v_uv + dir * (2.0 / 3.0 - 0.5)).rgb);
            vec3 b = a * 0.5 + 0.25 * (texture(u_hdr, v_uv + dir * -0.5).rgb +
                                       texture(u_hdr, v_uv + dir *  0.5).rgb);
            float lb = luma(b);
            c = (lb < lmin || lb > lmax) ? a : b;
        }
    }

    c *= u_bcs.w;

    // Optional IMAD double-vision / blur blend.
    if (u_blur.y > 0.002) {
        vec2 off = vec2(u_blur.y * 0.015, 0.0);
        c = 0.5 * c + 0.25 * texture(u_hdr, v_uv + off).rgb + 0.25 * texture(u_hdr, v_uv - off).rgb;
    }

    // Tone mapping (0 = FNV legacy clip, 1 = ACES filmic).
    if (u_cinematic.x > 0.5) {
        vec3 x = max(c, vec3(0.0));
        c = clamp((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14), 0.0, 1.0);
    } else {
        c = clamp(c, 0.0, 1.0);
    }

    // Convert linear -> sRGB display space for swapchain RGBA8_Unorm output.
    c = pow(max(c, vec3(0.0)), vec3(1.0 / 2.2));

    // Exact NVForever ImageSpaceGrade (imagespace.wesl:141-145):
    // saturation -> luminance-weighted tint -> brightness -> contrast around contrast_avg_lum -> fade.
    float lum = luma(c);
    c = mix(vec3(lum), c, u_bcs.z);
    c = mix(c, lum * u_tint.rgb, clamp(u_tint.a, 0.0, 1.0));
    c *= u_bcs.x;
    float avg_lum = u_blur.w > 0.001 ? u_blur.w : 0.5;
    c = mix(vec3(avg_lum), c, u_bcs.y);
    c = mix(c, u_fade.rgb, clamp(u_fade.a, 0.0, 1.0));

    o_color = vec4(clamp(c, 0.0, 1.0), 1.0);
}
