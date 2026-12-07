#version 330 core

in vec4  v_bg_color;

out vec4 frag_color;

uniform float u_bg_opacity;

void main() {
    // A negative alpha marks a default-background cell: its magnitude is
    // scaled by the pane's background opacity. Every other background has a
    // non-negative alpha, which is final, so it stays opaque at any opacity.
    float alpha = v_bg_color.a < 0.0 ? -v_bg_color.a * u_bg_opacity : v_bg_color.a;
    frag_color = vec4(v_bg_color.rgb * alpha, alpha);
}
