// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What a window with a user shader paints, against the same window without
//! one.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fmt::Write as _;

use conv2::{ApproxFrom, ConvUtil, RoundToZero};
use freminal_common::config::{PaneTitleBar, TabBarPosition};
use freminal_common::themes::{CATPPUCCIN_MOCHA, DRACULA, NORD};
use freminal_terminal_emulator::interface::TerminalEmulator;
use freminal_terminal_emulator::snapshot::TerminalSnapshot;
use freminal_windowing::frame_paint_harness::Readback;

use crate::gui::live_window::Live;
use crate::gui::painted_window::{GUTTER, HEIGHT, MARGIN, Painted, Present, WIDTH, preset, screen};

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

/// A plain window and one with a shader that changes nothing, split or not, at
/// `opacity`.
fn twins(opacity: f32, live: fn() -> Live) -> Option<(Painted, Painted)> {
    let plain = Painted::new(live(), opacity)?;
    let mut shaded = Painted::new(live(), opacity)?;
    shaded.set_shader(NO_OP);
    Some((plain, shaded))
}

fn lone() -> Live {
    Live::new(1)
}

/// Publish `snapshots` to the window's panes, in order.
fn show(window: &mut Painted, snapshots: &[TerminalSnapshot]) {
    let panes = window.panes();
    assert_eq!(panes.len(), snapshots.len(), "premise: one each");
    for (pane, snapshot) in panes.into_iter().zip(snapshots) {
        window.publish(pane, snapshot.clone());
    }
}

/// Paint a frame of each and assert them equal, returning it.
#[track_caller]
fn assert_twin_frames(plain: &mut Painted, shaded: &mut Painted, what: &str) -> Readback {
    let expected = plain.frame(Present::Everything).readback;
    let got = shaded.frame(Present::Everything).readback;
    assert_same(&expected, &got, what);
    got
}

#[test]
fn a_translucent_pane_of_its_own_colour_is_no_more_opaque_under_a_shader() {
    let backgrounds = [
        ("a preset", preset(&NORD)),
        ("OSC 11", screen(b"\x1b]11;#102030\x07")),
        ("a reversed screen", screen(b"\x1b[?5h")),
    ];
    for (what, snapshot) in backgrounds {
        let Some((mut plain, mut shaded)) = twins(0.5, lone) else {
            return;
        };
        show(&mut plain, std::slice::from_ref(&snapshot));
        show(&mut shaded, std::slice::from_ref(&snapshot));

        for frame in ["the first frame", "the second frame"] {
            let got = assert_twin_frames(&mut plain, &mut shaded, &format!("{what}, {frame}"));

            assert_shader_runs(&shaded);
            let value = got.pixel(WIDTH / 2, HEIGHT / 2).unwrap();
            assert!(
                value[3].abs_diff(127) <= 1,
                "premise: half opaque: {value:?}"
            );
            for y in 0..HEIGHT {
                for x in 0..WIDTH {
                    assert_eq!(got.pixel(x, y), Some(value), "{what}: ({x}, {y})");
                }
            }
        }
    }
}

#[test]
fn a_pane_of_the_windows_colour_keeps_its_fill_beside_one_that_is_cleared() {
    let Some((mut plain, mut shaded)) = twins(0.5, Live::split) else {
        return;
    };
    let snapshots = [preset(&NORD), screen(b"")];
    show(&mut plain, &snapshots);
    show(&mut shaded, &snapshots);

    let got = assert_twin_frames(&mut plain, &mut shaded, "split");

    assert_shader_runs(&shaded);
    assert_ne!(
        got.pixel(WIDTH / 4, HEIGHT / 2),
        got.pixel(3 * WIDTH / 4, HEIGHT / 2),
        "premise: the panes differ"
    );
}

#[test]
fn a_pane_hidden_by_a_zoom_clears_nothing() {
    let Some((mut plain, mut shaded)) = twins(0.5, Live::split) else {
        return;
    };
    let snapshots = [preset(&DRACULA), preset(&NORD)];
    show(&mut plain, &snapshots);
    show(&mut shaded, &snapshots);
    assert_twin_frames(&mut plain, &mut shaded, "before the zoom");
    // The second, so that the hidden pane comes first in the tree.
    let panes = shaded.panes();
    for window in [&mut plain, &mut shaded] {
        let second = window.panes()[1];
        window.live.win.tabs.active_tab_mut().zoomed_pane = Some(second);
    }

    assert_twin_frames(&mut plain, &mut shaded, "zoomed");

    assert_shader_runs(&shaded);
    let stale = shaded
        .live
        .pane(panes[0])
        .render_cache
        .pointer_report_inputs;
    assert!(
        shaded.terminal_area().contains_rect(stale.terminal_rect)
            && stale.terminal_rect.width() < shaded.terminal_area().width() / 2.0,
        "premise: the hidden pane still holds its old rectangle: {stale:?}"
    );
}

#[test]
fn removing_the_shader_restores_the_fill_on_the_frame_that_removes_it() {
    let Some((mut plain, mut shaded)) = twins(0.5, lone) else {
        return;
    };
    show(&mut plain, &[preset(&NORD)]);
    show(&mut shaded, &[preset(&NORD)]);
    assert_twin_frames(&mut plain, &mut shaded, "with the shader");
    assert_shader_runs(&shaded);

    shaded
        .live
        .win
        .window_post
        .lock()
        .unwrap()
        .request_shader_clear();

    assert_twin_frames(&mut plain, &mut shaded, "the frame that removes it");
    let active = shaded.live.win.window_post.lock().unwrap().is_active();
    assert!(!active, "premise: the shader is gone");
}

#[test]
fn an_opaque_pane_of_its_own_colour_looks_the_same_under_a_shader() {
    let Some((mut plain, mut shaded)) = twins(1.0, lone) else {
        return;
    };
    show(&mut plain, &[preset(&NORD)]);
    show(&mut shaded, &[preset(&NORD)]);

    assert_twin_frames(&mut plain, &mut shaded, "opaque");

    assert_shader_runs(&shaded);
}

#[test]
fn an_opaque_pane_keeps_its_background_where_a_shader_outputs_nothing() {
    let Some(mut window) = Painted::new(Live::new(1), 1.0) else {
        return;
    };
    window.set_shader(NOTHING);
    show(&mut window, &[preset(&NORD)]);

    let frame = window.frame(Present::Everything).readback;

    assert_shader_runs(&window);
    let (r, g, b) = NORD.background;
    let area = window.terminal_area();
    for y in 0..HEIGHT {
        for x in (0..WIDTH).filter(|&x| inside(area, x, y)) {
            assert_eq!(frame.pixel(x, y), Some([r, g, b, 255]), "({x}, {y})");
        }
    }
}

#[test]
fn translucent_panes_under_title_bars_look_the_same_under_a_shader() {
    let Some((mut plain, mut shaded)) = twins(0.5, Live::split) else {
        return;
    };
    let snapshots = [preset(&NORD), screen(b"")];
    for window in [&mut plain, &mut shaded] {
        window.title_bars = PaneTitleBar::Split;
        show(window, &snapshots);
    }

    for frame in ["the first frame", "the second frame"] {
        assert_twin_frames(&mut plain, &mut shaded, frame);
        assert_shader_runs(&shaded);
    }

    let margin = whole_f32(MARGIN);
    for (pane, rect) in shaded.pane_contents() {
        assert!(
            rect.top() > margin,
            "premise: a bar above {pane:?}: {rect:?}"
        );
    }
}

/// A window's panes, and what each is given to show.
type Published = (fn() -> Live, Vec<TerminalSnapshot>);

#[test]
fn translucent_panes_look_the_same_under_a_shader_at_a_fractional_scale() {
    let layouts: [Published; 2] = [
        (lone, vec![preset(&NORD)]),
        (Live::split, vec![preset(&NORD), screen(b"")]),
    ];
    for scale in [1.25_f32, 1.5] {
        for (live, snapshots) in &layouts {
            let Some((mut plain, mut shaded)) = twins(0.5, *live) else {
                return;
            };
            for window in [&mut plain, &mut shaded] {
                window.set_scale(scale);
                show(window, snapshots);
            }

            for frame in ["the first frame", "the second frame"] {
                let what = format!("scale {scale}, {} panes, {frame}", snapshots.len());
                assert_twin_frames(&mut plain, &mut shaded, &what);
                assert_shader_runs(&shaded);
            }

            let right = whole_f32(WIDTH) / scale - whole_f32(MARGIN);
            let area = shaded.terminal_area();
            assert!(
                (area.right() - right).abs() < 1.0,
                "premise: laid out at the scale: {area:?}"
            );
        }
    }
}
