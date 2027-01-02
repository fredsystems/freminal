// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What a window with a user shader paints, against the same window without
//! one.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fmt::Write as _;

use conv2::{ApproxFrom, ConvUtil, RoundToZero};
use freminal_common::config::TabBarPosition;
use freminal_common::themes::CATPPUCCIN_MOCHA;
use freminal_terminal_emulator::interface::TerminalEmulator;
use freminal_terminal_emulator::snapshot::TerminalSnapshot;
use freminal_windowing::frame_paint_harness::Readback;

use crate::gui::live_window::Live;
use crate::gui::painted_window::{GUTTER, HEIGHT, MARGIN, Painted, Present, WIDTH};

/// A shader that changes nothing.
const NO_OP: &str = "#version 330 core
in vec2 v_uv;
out vec4 frag_color;
uniform sampler2D u_terminal;
void main() { frag_color = texture(u_terminal, v_uv); }
";

/// A shader that shows nothing of what the panes drew.
const NOTHING: &str = "#version 330 core
out vec4 frag_color;
void main() { frag_color = vec4(0.0); }
";

/// A shader that paints opaque red wherever it is let.
const RED: &str = "#version 330 core
out vec4 frag_color;
void main() { frag_color = vec4(1.0, 0.0, 0.0, 1.0); }
";

#[derive(Clone, Copy, Debug)]
enum Layout {
    OnePane,
    TabBarAbove,
    TabBarBelow,
    Split,
}

impl Layout {
    fn window(self) -> Option<Painted> {
        let live = match self {
            Self::Split => Live::split(),
            Self::OnePane | Self::TabBarAbove | Self::TabBarBelow => Live::new(1),
        };
        let mut window = Painted::new(live, 1.0)?;
        match self {
            Self::TabBarAbove => window.show_tab_bar(TabBarPosition::Top),
            Self::TabBarBelow => window.show_tab_bar(TabBarPosition::Bottom),
            Self::OnePane | Self::Split => {}
        }
        // A blank frame, which says where the panes are.
        window.frame(Present::Everything);
        Some(window)
    }
}

fn whole(points: f32) -> u32 {
    <u32 as ApproxFrom<f32, RoundToZero>>::approx_from(points).unwrap()
}

/// A screen of `cols` by `rows` with text in every cell and background colours
/// on its first and last rows and columns.
fn filled_screen(cols: usize, rows: usize, cell: (u32, u32)) -> TerminalSnapshot {
    let (mut emulator, _replies) = TerminalEmulator::new_headless(None);
    emulator
        .set_win_size(
            cols,
            rows,
            cell.0.value_as::<usize>().unwrap(),
            cell.1.value_as::<usize>().unwrap(),
        )
        .unwrap();
    let mut output = String::from("\x1b[?25l");
    for row in 0..rows {
        write!(output, "\x1b[{};1H", row + 1).unwrap();
        for col in 0..cols {
            let edge = row == 0 || row == rows - 1 || col == 0 || col == cols - 1;
            let background = if edge || (row + col) % 7 < 3 {
                41 + (row + col) % 6
            } else {
                49
            };
            let glyph = char::from(b"Mg#@|_Wj"[(row * 3 + col) % 8]);
            write!(output, "\x1b[{background}m{glyph}").unwrap();
        }
    }
    emulator.handle_incoming_data(output.as_bytes());
    emulator.build_snapshot()
}

/// Give every pane of `window` a [`filled_screen`] of its own size.
fn fill(window: &mut Painted) {
    let cell = window.live.win.terminal_widget.cell_size();
    for (pane, rect) in window.pane_contents() {
        let cols = whole((rect.width() - GUTTER) / whole_f32(cell.0));
        let rows = whole(rect.height() / whole_f32(cell.1));
        window.publish(
            pane,
            filled_screen(cols.value_as().unwrap(), rows.value_as().unwrap(), cell),
        );
    }
}

fn whole_f32(pixels: u32) -> f32 {
    pixels.approx_as::<f32>().unwrap()
}

/// Whether the pixel `(x, y)` lies in `area`.
fn inside(area: egui::Rect, x: u32, y: u32) -> bool {
    area.contains(egui::pos2(whole_f32(x) + 0.5, whole_f32(y) + 0.5))
}

/// Assert that the first and last cells of every pane's grid, in both
/// directions, have something drawn in them.
#[track_caller]
fn assert_reaches_every_edge(window: &Painted, frame: &Readback) {
    let (cell_w, cell_h) = window.live.win.terminal_widget.cell_size();
    let (r, g, b) = CATPPUCCIN_MOCHA.background;
    for (pane, rect) in window.pane_contents() {
        let left = whole(rect.left() + GUTTER);
        let top = whole(rect.top());
        let cols = whole((rect.width() - GUTTER) / whole_f32(cell_w));
        let rows = whole(rect.height() / whole_f32(cell_h));
        for (col, row) in [(0, 0), (cols - 1, 0), (0, rows - 1), (cols - 1, rows - 1)] {
            let (x0, y0) = (left + col * cell_w, top + row * cell_h);
            assert!(
                (y0..y0 + cell_h)
                    .flat_map(|y| (x0..x0 + cell_w).map(move |x| (x, y)))
                    .any(|(x, y)| frame.pixel(x, y) != Some([r, g, b, 255])),
                "premise: {pane:?} draws its cell ({col}, {row})"
            );
        }
    }
}

/// Assert that the two frames are the same, byte for byte.
#[track_caller]
fn assert_same(plain: &Readback, shaded: &Readback, what: &str) {
    let mut count = 0_u32;
    let mut largest = 0_u8;
    let mut bounds = egui::Rect::NOTHING;
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let (a, b) = (plain.pixel(x, y).unwrap(), shaded.pixel(x, y).unwrap());
            if a != b {
                count += 1;
                bounds.extend_with(egui::pos2(whole_f32(x), whole_f32(y)));
                for (a, b) in a.into_iter().zip(b) {
                    largest = largest.max(a.abs_diff(b));
                }
            }
        }
    }
    assert_eq!(
        count, 0,
        "{what}: {count} pixels differ, by up to {largest} in a channel, within {bounds:?}"
    );
}

#[track_caller]
fn assert_shader_runs(window: &Painted) {
    let (error, active, pending) = {
        let post = window.live.win.window_post.lock().unwrap();
        (
            post.last_error.clone(),
            post.is_active(),
            post.pending_shader.clone(),
        )
    };
    assert_eq!(error, None, "premise: the shader compiles");
    assert!(
        active && pending.is_none(),
        "premise: the shader is what composited the frame"
    );
}

fn a_no_op_shader_changes_no_pixel(layout: Layout) {
    let (Some(mut plain), Some(mut shaded), Some(mut blanked)) =
        (layout.window(), layout.window(), layout.window())
    else {
        return;
    };
    fill(&mut plain);
    fill(&mut shaded);
    fill(&mut blanked);
    shaded.set_shader(NO_OP);
    blanked.set_shader(NOTHING);

    // The first frame compiles the shader as it draws it; the second has it
    // from the start.
    for frame in ["the first frame", "the second frame"] {
        let expected = plain.frame(Present::Everything).readback;
        let got = shaded.frame(Present::Everything).readback;
        let nothing = blanked.frame(Present::Everything).readback;

        assert_shader_runs(&shaded);
        assert_shader_runs(&blanked);
        assert_reaches_every_edge(&plain, &expected);
        let (r, g, b) = CATPPUCCIN_MOCHA.background;
        let area = blanked.terminal_area();
        for y in 0..HEIGHT {
            for x in (0..WIDTH).filter(|&x| inside(area, x, y)) {
                assert_eq!(
                    nothing.pixel(x, y),
                    Some([r, g, b, 255]),
                    "premise: the panes draw into the buffer, not the screen: ({x}, {y})"
                );
            }
        }
        assert_same(&expected, &got, &format!("{layout:?}, {frame}"));
    }
}

#[test]
fn a_no_op_shader_leaves_a_lone_pane_where_it_is() {
    a_no_op_shader_changes_no_pixel(Layout::OnePane);
}

#[test]
fn a_no_op_shader_leaves_the_panes_under_a_tab_bar_where_they_are() {
    a_no_op_shader_changes_no_pixel(Layout::TabBarAbove);
}

#[test]
fn a_no_op_shader_leaves_the_panes_over_a_tab_bar_where_they_are() {
    a_no_op_shader_changes_no_pixel(Layout::TabBarBelow);
}

#[test]
fn a_no_op_shader_leaves_split_panes_where_they_are() {
    a_no_op_shader_changes_no_pixel(Layout::Split);
}

#[test]
fn an_opaque_shader_paints_the_terminal_area_and_nothing_else() {
    for layout in [Layout::OnePane, Layout::TabBarAbove, Layout::TabBarBelow] {
        let (Some(mut plain), Some(mut shaded)) = (layout.window(), layout.window()) else {
            return;
        };
        fill(&mut plain);
        fill(&mut shaded);
        shaded.set_shader(RED);

        let expected = plain.frame(Present::Everything).readback;
        let got = shaded.frame(Present::Everything).readback;

        assert_shader_runs(&shaded);
        let area = shaded.terminal_area();
        let margin = whole_f32(MARGIN);
        match layout {
            Layout::TabBarAbove => assert!(area.top() > margin, "premise: a bar: {area:?}"),
            Layout::TabBarBelow => assert!(
                area.bottom() < whole_f32(HEIGHT) - margin,
                "premise: a bar: {area:?}"
            ),
            Layout::OnePane | Layout::Split => {}
        }
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let want = if inside(area, x, y) {
                    Some([255, 0, 0, 255])
                } else {
                    expected.pixel(x, y)
                };
                assert_eq!(got.pixel(x, y), want, "{layout:?} at ({x}, {y})");
            }
        }
    }
}
