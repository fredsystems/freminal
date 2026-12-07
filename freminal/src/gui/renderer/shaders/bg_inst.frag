#version 330 core

in vec4  v_bg_color;

out vec4 frag_color;

void main() {
    // The alpha is final: only cells whose background differs from the
    // pane's default have an instance, and those stay opaque at any
    // background opacity (the opacity applies to the base fill alone).
    frag_color = vec4(v_bg_color.rgb * v_bg_color.a, v_bg_color.a);
}
