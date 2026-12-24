#version 330 core

in vec4  v_bg_color;

out vec4 frag_color;

void main() {
    // The alpha is final: 1 for an ordinary background, the listed opacity
    // for a transparent background colour, halved when the cell is faint.
    // The instance colour is straight; it is premultiplied here.
    frag_color = vec4(v_bg_color.rgb * v_bg_color.a, v_bg_color.a);
}
