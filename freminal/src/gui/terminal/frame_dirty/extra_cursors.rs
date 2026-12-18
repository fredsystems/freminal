// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The extra cursors of the kitty multiple-cursors protocol as the frame
//! decision sees them: which runs are drawn this frame, where, in what colour,
//! and whether anything about them changed since the last frame that drew.
//!
//! The snapshot carries the extras as screen-row runs. This module turns them
//! into draw runs ([`ExtraCursorDraw`]) by applying everything that is a
//! per-frame GUI fact rather than protocol state: the fold and row mapping
//! (a run on a row that is not on screen is dropped, as the main cursor is
//! hidden), the row's x scale on a double-width line, the appearance shared with
//! the main cursor (focus, unfocused preference, blink) and the blink gate.
//!
//! Change detection and damage use the same values the builder consumes, so
//! the pixels declared dirty and the pixels drawn come from one place.
//!
//! The invariant [`ExtraCursorBaseline`] holds: it describes what is on screen
//! after the last frame that **drew**, and is replaced only by such a frame.

use std::sync::Arc;

use freminal_common::buffer_states::multi_cursor::{ExtraCursors, ResolvedExtraCursorColor};
use freminal_terminal_emulator::LineWidth;
use freminal_terminal_emulator::snapshot::TerminalSnapshot;

use super::CursorQuadRect;
use crate::gui::renderer::{
    CursorBlinkPhase, ExtraCursorDraw, PaneDamageRect, PaneFrameDamage, cursor_appearance_is_drawn,
};
use crate::gui::terminal::cursor_appearance::{CursorAppearance, ExtraCursorAppearances};
use crate::gui::terminal::widget::FoldLayout;

/// The extra cursors as they were on screen after the last frame that drew.
#[derive(Debug, Clone)]
pub(in crate::gui::terminal) struct ExtraCursorBaseline {
    /// The snapshot's extras at that frame; compared by identity, because the
    /// snapshot shares the allocation until the extras or their colours change.
    pub(in crate::gui::terminal) cursors: Arc<ExtraCursors>,
    /// The follow-main appearance at that frame, which moves with the main
    /// style, the focus and the unfocused preference even while the main
    /// cursor is hidden (see [`ExtraCursorAppearances::follow_main`]).
    pub(in crate::gui::terminal) appearance: CursorAppearance,
    /// One rect per run drawn at that frame: the pixels a later frame must
    /// repaint to erase them.
    pub(in crate::gui::terminal) quads: Vec<CursorQuadRect>,
}

impl ExtraCursorBaseline {
    /// The state of a pane that has drawn no extras.
    #[must_use]
    pub(in crate::gui::terminal) fn none() -> Self {
        Self {
            cursors: Arc::new(ExtraCursors::empty()),
            appearance: CursorAppearance::Hidden,
            quads: Vec::new(),
        }
    }
}

/// Whether the extras drawn differ from those on screen, so the cursor tail
/// of the decoration buffer must be rebuilt.
///
/// A pane with no extras before and none now never reports a change, whatever
/// the allocation identity or the appearance: there is nothing to draw or
/// erase, so a focus change or a fresh empty `Arc` must not cost a frame.
/// Otherwise a change is a different allocation (the snapshot replaces it on
/// any change to the runs or their colours) or a different appearance.
#[must_use]
pub(in crate::gui::terminal) fn extra_cursors_changed(
    current: &Arc<ExtraCursors>,
    follow_main: &CursorAppearance,
    baseline: &ExtraCursorBaseline,
) -> bool {
    if current.is_empty() && baseline.cursors.is_empty() {
        return false;
    }
    !Arc::ptr_eq(current, &baseline.cursors) || *follow_main != baseline.appearance
}

/// The colour an extra cursor is drawn in: the shared cursor colour when set,
/// otherwise exactly the main cursor's.
///
/// The one place an extra's cursor colour is decided.
#[must_use]
pub(in crate::gui::terminal) fn extra_cursor_quad_color(
    cursor: ResolvedExtraCursorColor,
    main_cursor: [f32; 4],
) -> [f32; 4] {
    match cursor {
        ResolvedExtraCursorColor::Rgb(r, g, b) => [
            f32::from(r) / 255.0,
            f32::from(g) / 255.0,
            f32::from(b) / 255.0,
            1.0,
        ],
        // TODO(103.6): the special colour draws a block extra in reverse video;
        // until the foreground pass can recolour the text under it, it falls
        // back to the main cursor's colour like an unset one.
        ResolvedExtraCursorColor::Unset | ResolvedExtraCursorColor::Special => main_cursor,
    }
}

/// Everything [`build_extra_cursor_draws`] reads for one frame.
pub(in crate::gui::terminal) struct ExtraCursorFrameInputs<'a> {
    /// The snapshot being drawn.
    pub(in crate::gui::terminal) snap: &'a TerminalSnapshot,
    /// The fold layout: snapshot row to rendered row to screen row.
    pub(in crate::gui::terminal) layout: &'a FoldLayout,
    /// How each shape is drawn this frame.
    pub(in crate::gui::terminal) appearances: &'a ExtraCursorAppearances,
    /// The main cursor's colour, used for an unset extra colour.
    pub(in crate::gui::terminal) main_color: [f32; 4],
    /// The effective blink phase, shared with the main cursor.
    pub(in crate::gui::terminal) blink_on: CursorBlinkPhase,
}

/// The draw runs for this frame, in snapshot (row-major) order.
///
/// A run is omitted when its row maps to no screen row (collapsed inside a
/// fold, or above the window) or when its appearance draws nothing in this
/// blink phase, so every run returned puts geometry on screen and its rect is
/// exactly the area to repaint. With no extras this allocates nothing.
#[must_use]
pub(in crate::gui::terminal) fn build_extra_cursor_draws(
    inputs: &ExtraCursorFrameInputs<'_>,
) -> Vec<ExtraCursorDraw> {
    let ExtraCursorFrameInputs {
        snap,
        layout,
        appearances,
        main_color,
        blink_on,
    } = inputs;
    let extras = &snap.extra_cursors;
    if extras.is_empty() {
        return Vec::new();
    }
    let color = extra_cursor_quad_color(extras.cursor, *main_color);
    let mut draws = Vec::with_capacity(extras.runs.len());
    for run in &extras.runs {
        let appearance = appearances.of(run.shape);
        if !cursor_appearance_is_drawn(appearance, *blink_on) {
            continue;
        }
        let snap_row = run.row.saturating_add(snap.window_extra_rows);
        let Some(screen_row) = layout
            .row_map
            .snapshot_to_rendered(snap_row)
            .and_then(|rendered| layout.rendered_to_screen(rendered))
        else {
            continue;
        };
        let line_width = snap
            .visible_line_widths
            .get(snap_row)
            .copied()
            .unwrap_or(LineWidth::Normal);
        draws.push(ExtraCursorDraw {
            appearance: appearance.clone(),
            row: grid_f32(screen_row),
            col: grid_f32(run.left),
            cells: run.right.saturating_sub(run.left).saturating_add(1),
            color,
            x_scale: if line_width.is_double_width() {
                2.0
            } else {
                1.0
            },
            blink_on: *blink_on,
        });
    }
    draws
}

/// A grid coordinate as a float; `0.0` for a value too large to be one.
fn grid_f32(value: usize) -> f32 {
    use conv2::ConvUtil;
    value.approx_as::<f32>().unwrap_or(0.0)
}

/// The extents of the extra cursors a frame draws and the previous drawn frame
/// drew: every pixel the cursor tail can have changed in.
#[derive(Debug, Clone, Copy)]
pub(in crate::gui::terminal) struct ExtraQuads<'a> {
    /// One rect per run drawn by this frame.
    pub(in crate::gui::terminal) current: &'a [CursorQuadRect],
    /// One rect per run on screen after the last frame that drew.
    pub(in crate::gui::terminal) previous: &'a [CursorQuadRect],
}

impl ExtraQuads<'_> {
    /// No extras on either side.
    pub(in crate::gui::terminal) const NONE: ExtraQuads<'static> = ExtraQuads {
        current: &[],
        previous: &[],
    };

    /// Whether neither frame has an extra to paint or erase.
    #[must_use]
    pub(in crate::gui::terminal) const fn is_empty(&self) -> bool {
        self.current.is_empty() && self.previous.is_empty()
    }

    /// The rects as the `(x, y, width, height)` cells
    /// [`PaneDamageRect::from_cursor_cells`] takes, old then new.
    pub(in crate::gui::terminal) fn cells(&self) -> impl Iterator<Item = (f32, f32, f32, f32)> {
        self.previous
            .iter()
            .chain(self.current)
            .copied()
            .map(CursorQuadRect::as_damage_cell)
    }
}

/// Add the extras' extents to a bounded-rebuild pane damage.
///
/// A bounded rebuild names the rows that changed and the main cursor's two
/// quads; when the extras changed too, their old and new runs must be repainted
/// as well or the old cursors stay on screen. Each run is its own rect, never
/// widened to the box spanning them, and a rect that does not resolve cannot be
/// bounded, so the result is [`PaneFrameDamage::Full`] rather than dropping it.
///
/// With no extras on either side the damage is returned unchanged. A `Region`
/// gains the rects; `Unchanged` (nothing but the extras changed) becomes a
/// `Region` of just them; `Full` stays `Full`. `CursorOnly` is not a bounded
/// rebuild's result, so it is escalated rather than guessed at.
///
/// Damage classification (`freminal-damage-model`): BOUNDABLE-NOW, both extents
/// are known here; no new `Full` trigger is added.
#[must_use]
pub(in crate::gui::terminal) fn with_extra_cursor_damage(
    damage: PaneFrameDamage,
    extras: ExtraQuads<'_>,
    vp_left_px: f32,
    vp_top_px: f32,
    fb_height_px: i32,
) -> PaneFrameDamage {
    if extras.is_empty() {
        return damage;
    }
    let mut rects = Vec::with_capacity(extras.previous.len() + extras.current.len());
    for cell in extras.cells() {
        let Some(rect) =
            PaneDamageRect::from_cursor_cells(vp_left_px, vp_top_px, fb_height_px, &[cell])
        else {
            return PaneFrameDamage::Full;
        };
        rects.push(rect);
    }
    match damage {
        PaneFrameDamage::Full | PaneFrameDamage::CursorOnly(_) => PaneFrameDamage::Full,
        PaneFrameDamage::Unchanged => PaneFrameDamage::Region(rects),
        PaneFrameDamage::Region(mut existing) => {
            existing.extend(rects);
            PaneFrameDamage::Region(existing)
        }
    }
}

/// The cell extent of each drawn run, for damage and the next frame's baseline.
///
/// Built from the runs the builder will draw, through the same
/// [`ExtraCursorDraw::pixel_extent`] the quad builder anchors on.
#[must_use]
pub(in crate::gui::terminal) fn extra_cursor_quads(
    draws: &[ExtraCursorDraw],
    cell_width: u32,
    cell_height: u32,
) -> Vec<CursorQuadRect> {
    use conv2::ConvUtil;
    let cell_h = cell_height.approx_as::<f32>().unwrap_or(0.0);
    draws
        .iter()
        .map(|draw| {
            let (x, y, width) = draw.pixel_extent(cell_width, cell_height);
            CursorQuadRect {
                x,
                y,
                width,
                height: cell_h,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use freminal_common::buffer_states::command_block::CommandBlockId;
    use freminal_common::buffer_states::multi_cursor::{ExtraCursorRun, ExtraCursorShape};
    use freminal_common::config::UnfocusedCursorStyle;
    use freminal_common::cursor::CursorVisualStyle;

    use super::*;
    use crate::gui::folding::{FoldRange, RowMap};
    use crate::gui::terminal::cursor_appearance::{
        CursorAppearanceInputs, CursorFocus, CursorVisibility, EchoState,
    };

    const MAIN_COLOR: [f32; 4] = [0.25, 0.5, 0.75, 1.0];

    fn run(row: usize, left: usize, right: usize, shape: ExtraCursorShape) -> ExtraCursorRun {
        ExtraCursorRun {
            row,
            left,
            right,
            shape,
        }
    }

    fn extras(runs: Vec<ExtraCursorRun>, cursor: ResolvedExtraCursorColor) -> Arc<ExtraCursors> {
        Arc::new(ExtraCursors {
            runs: runs.into_boxed_slice(),
            text: ResolvedExtraCursorColor::Unset,
            cursor,
        })
    }

    fn snapshot(extra_cursors: Arc<ExtraCursors>) -> TerminalSnapshot {
        let mut snap = TerminalSnapshot::empty();
        snap.term_width = 10;
        snap.term_height = 5;
        snap.extra_cursors = extra_cursors;
        snap
    }

    fn appearances(
        focus: CursorFocus,
        style: CursorVisualStyle,
        visibility: CursorVisibility,
    ) -> ExtraCursorAppearances {
        ExtraCursorAppearances::resolve(&CursorAppearanceInputs {
            snapshot_visible: visibility,
            echo: EchoState::Normal,
            focus,
            style,
            unfocused_style: UnfocusedCursorStyle::Hollow,
        })
    }

    fn draws(
        snap: &TerminalSnapshot,
        layout: &FoldLayout,
        appearances: &ExtraCursorAppearances,
        blink_on: CursorBlinkPhase,
    ) -> Vec<ExtraCursorDraw> {
        build_extra_cursor_draws(&ExtraCursorFrameInputs {
            snap,
            layout,
            appearances,
            main_color: MAIN_COLOR,
            blink_on,
        })
    }

    fn identity_layout(snap: &TerminalSnapshot) -> FoldLayout {
        FoldLayout::new(snap, &HashSet::new())
    }

    fn focused_steady() -> ExtraCursorAppearances {
        appearances(
            CursorFocus::Focused,
            CursorVisualStyle::BlockCursorSteady,
            CursorVisibility::Shown,
        )
    }

    #[test]
    fn the_cursor_colour_is_the_shared_one_or_the_main_cursors() {
        assert_eq!(
            extra_cursor_quad_color(ResolvedExtraCursorColor::Rgb(255, 0, 51), MAIN_COLOR),
            [1.0, 0.0, 51.0 / 255.0, 1.0]
        );
        assert_eq!(
            extra_cursor_quad_color(ResolvedExtraCursorColor::Unset, MAIN_COLOR),
            MAIN_COLOR
        );
        // Until the text pass can recolour reverse video, special is the
        // main cursor's colour too.
        assert_eq!(
            extra_cursor_quad_color(ResolvedExtraCursorColor::Special, MAIN_COLOR),
            MAIN_COLOR
        );
    }

    #[test]
    fn no_extras_means_no_draws() {
        let snap = snapshot(Arc::new(ExtraCursors::empty()));
        let layout = identity_layout(&snap);
        assert_eq!(
            draws(&snap, &layout, &focused_steady(), CursorBlinkPhase::On),
            Vec::new()
        );
    }

    #[test]
    fn a_run_becomes_one_draw_with_its_cells_position_and_colour() {
        let snap = snapshot(extras(
            vec![run(2, 3, 6, ExtraCursorShape::Beam)],
            ResolvedExtraCursorColor::Rgb(0, 255, 0),
        ));
        let layout = identity_layout(&snap);
        let got = draws(&snap, &layout, &focused_steady(), CursorBlinkPhase::On);

        assert_eq!(got.len(), 1);
        assert_eq!(got[0].cells, 4, "columns 3 to 6 inclusive");
        assert!((got[0].row - 2.0).abs() < f32::EPSILON);
        assert!((got[0].col - 3.0).abs() < f32::EPSILON);
        assert_eq!(got[0].color, [0.0, 1.0, 0.0, 1.0]);
        assert!((got[0].x_scale - 1.0).abs() < f32::EPSILON);
        assert_eq!(
            got[0].appearance,
            CursorAppearance::Solid(CursorVisualStyle::VerticalLineCursorSteady)
        );
    }

    #[test]
    fn an_unset_colour_is_exactly_the_main_cursors() {
        let snap = snapshot(extras(
            vec![run(0, 0, 0, ExtraCursorShape::Block)],
            ResolvedExtraCursorColor::Unset,
        ));
        let layout = identity_layout(&snap);
        let got = draws(&snap, &layout, &focused_steady(), CursorBlinkPhase::On);
        assert_eq!(got[0].color, MAIN_COLOR);
    }

    #[test]
    fn a_double_width_row_uses_that_rows_x_scale() {
        let mut snap = snapshot(extras(
            vec![
                run(1, 0, 1, ExtraCursorShape::Block),
                run(2, 0, 1, ExtraCursorShape::Block),
            ],
            ResolvedExtraCursorColor::Unset,
        ));
        let mut widths = vec![freminal_terminal_emulator::LineWidth::Normal; 5];
        widths[2] = freminal_terminal_emulator::LineWidth::DoubleWidth;
        snap.visible_line_widths = Arc::new(widths);
        let layout = identity_layout(&snap);
        let got = draws(&snap, &layout, &focused_steady(), CursorBlinkPhase::On);

        assert_eq!(got.len(), 2);
        assert!((got[0].x_scale - 1.0).abs() < f32::EPSILON);
        assert!((got[1].x_scale - 2.0).abs() < f32::EPSILON);
    }

    #[test]
    fn runs_on_extra_window_rows_are_shifted_into_snapshot_rows() {
        let mut snap = snapshot(extras(
            vec![run(0, 0, 0, ExtraCursorShape::Block)],
            ResolvedExtraCursorColor::Unset,
        ));
        snap.window_extra_rows = 2;
        let layout = identity_layout(&snap);
        let got = draws(&snap, &layout, &focused_steady(), CursorBlinkPhase::On);
        // The window has `term_height + 2` rows and the bottom five fill the
        // screen, so screen row 0 is snapshot row 2: the run stays on row 0.
        assert_eq!(got.len(), 1);
        assert!((got[0].row - 0.0).abs() < f32::EPSILON);
    }

    /// A run on a row a fold hides is dropped, and its neighbours stay.
    #[test]
    fn folded_rows_drop_their_extras() {
        let snap = snapshot(extras(
            vec![
                run(0, 0, 0, ExtraCursorShape::Block),
                run(2, 0, 3, ExtraCursorShape::Block),
                run(4, 5, 5, ExtraCursorShape::Block),
            ],
            ResolvedExtraCursorColor::Unset,
        ));
        let fold = FoldRange {
            command_block_id: CommandBlockId(0),
            start_row: 1,
            end_row: 3,
            block_total_rows: 3,
        };
        // Five snapshot rows with rows 1..=3 collapsed to one placeholder:
        // three rendered rows, so screen rows 0..3 and a skip of zero.
        let layout = FoldLayout::from_parts(0, RowMap::new(5, &[fold]), 0);
        let got = draws(&snap, &layout, &focused_steady(), CursorBlinkPhase::On);

        let rows: Vec<f32> = got.iter().map(|d| d.row).collect();
        assert_eq!(rows.len(), 2, "the run on a hidden row is gone");
        assert!((rows[0] - 0.0).abs() < f32::EPSILON);
        assert!(
            (rows[1] - 2.0).abs() < f32::EPSILON,
            "row 4 sits two rendered rows down after the fold collapses"
        );
    }

    #[test]
    fn rows_scrolled_off_the_top_are_dropped() {
        let snap = snapshot(extras(
            vec![
                run(0, 0, 0, ExtraCursorShape::Block),
                run(3, 0, 0, ExtraCursorShape::Block),
            ],
            ResolvedExtraCursorColor::Unset,
        ));
        // A skip of two puts snapshot rows 0 and 1 above the screen.
        let layout = FoldLayout::from_parts(0, RowMap::new(5, &[]), 2);
        let got = draws(&snap, &layout, &focused_steady(), CursorBlinkPhase::On);
        assert_eq!(got.len(), 1);
        assert!((got[0].row - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn a_blink_off_phase_hides_solid_blinking_extras_and_keeps_steady_ones() {
        let snap = snapshot(extras(
            vec![run(1, 1, 2, ExtraCursorShape::Block)],
            ResolvedExtraCursorColor::Unset,
        ));
        let layout = identity_layout(&snap);
        let blinking = appearances(
            CursorFocus::Focused,
            CursorVisualStyle::BlockCursorBlink,
            CursorVisibility::Shown,
        );
        assert_eq!(
            draws(&snap, &layout, &blinking, CursorBlinkPhase::On).len(),
            1
        );
        assert_eq!(
            draws(&snap, &layout, &blinking, CursorBlinkPhase::Off),
            Vec::new()
        );
        assert_eq!(
            draws(&snap, &layout, &focused_steady(), CursorBlinkPhase::Off).len(),
            1
        );
    }

    #[test]
    fn an_inactive_pane_draws_hollow_extras_or_none() {
        let snap = snapshot(extras(
            vec![run(1, 1, 2, ExtraCursorShape::Beam)],
            ResolvedExtraCursorColor::Unset,
        ));
        let layout = identity_layout(&snap);
        let mut inputs = CursorAppearanceInputs {
            snapshot_visible: CursorVisibility::Shown,
            echo: EchoState::Normal,
            focus: CursorFocus::InactivePane,
            style: CursorVisualStyle::BlockCursorBlink,
            unfocused_style: UnfocusedCursorStyle::Hollow,
        };
        let hollow = ExtraCursorAppearances::resolve(&inputs);
        let got = draws(&snap, &layout, &hollow, CursorBlinkPhase::Off);
        assert_eq!(got.len(), 1, "hollow ignores the blink phase");
        assert_eq!(got[0].appearance, CursorAppearance::Hollow);

        inputs.unfocused_style = UnfocusedCursorStyle::Hidden;
        let hidden = ExtraCursorAppearances::resolve(&inputs);
        assert_eq!(
            draws(&snap, &layout, &hidden, CursorBlinkPhase::On),
            Vec::new()
        );
    }

    #[test]
    fn a_hidden_main_cursor_does_not_hide_the_extras() {
        let snap = snapshot(extras(
            vec![run(1, 1, 2, ExtraCursorShape::Block)],
            ResolvedExtraCursorColor::Unset,
        ));
        let layout = identity_layout(&snap);
        let hidden_main = appearances(
            CursorFocus::Focused,
            CursorVisualStyle::BlockCursorSteady,
            CursorVisibility::Hidden,
        );
        assert_eq!(
            draws(&snap, &layout, &hidden_main, CursorBlinkPhase::On).len(),
            1
        );
    }

    #[test]
    fn follow_main_takes_the_main_style_live() {
        let snap = snapshot(extras(
            vec![run(0, 0, 0, ExtraCursorShape::FollowMain)],
            ResolvedExtraCursorColor::Unset,
        ));
        let layout = identity_layout(&snap);
        for style in [
            CursorVisualStyle::UnderlineCursorSteady,
            CursorVisualStyle::VerticalLineCursorSteady,
            CursorVisualStyle::BlockCursorSteady,
        ] {
            let appearances =
                appearances(CursorFocus::Focused, style.clone(), CursorVisibility::Shown);
            let got = draws(&snap, &layout, &appearances, CursorBlinkPhase::On);
            assert_eq!(got[0].appearance, CursorAppearance::Solid(style));
        }
    }

    #[test]
    fn quads_are_the_runs_pixel_extent() {
        let snap = snapshot(extras(
            vec![run(2, 3, 5, ExtraCursorShape::Block)],
            ResolvedExtraCursorColor::Unset,
        ));
        let layout = identity_layout(&snap);
        let got = draws(&snap, &layout, &focused_steady(), CursorBlinkPhase::On);
        let quads = extra_cursor_quads(&got, 8, 16);

        assert_eq!(quads.len(), 1);
        assert_eq!(
            (quads[0].x, quads[0].y, quads[0].width, quads[0].height),
            (24.0, 32.0, 24.0, 16.0),
            "three cells of eight pixels from column three, on row two"
        );
    }

    // --- change detection ---

    fn baseline_of(
        cursors: &Arc<ExtraCursors>,
        appearance: CursorAppearance,
    ) -> ExtraCursorBaseline {
        ExtraCursorBaseline {
            cursors: Arc::clone(cursors),
            appearance,
            quads: Vec::new(),
        }
    }

    #[test]
    fn the_same_allocation_and_appearance_is_no_change() {
        let cursors = extras(
            vec![run(0, 0, 0, ExtraCursorShape::Block)],
            ResolvedExtraCursorColor::Unset,
        );
        let appearance = CursorAppearance::Hollow;
        assert!(!extra_cursors_changed(
            &cursors,
            &appearance,
            &baseline_of(&cursors, appearance.clone())
        ));
    }

    #[test]
    fn a_new_allocation_is_a_change_even_when_equal() {
        let before = extras(
            vec![run(0, 0, 0, ExtraCursorShape::Block)],
            ResolvedExtraCursorColor::Unset,
        );
        let after = extras(
            vec![run(0, 0, 0, ExtraCursorShape::Block)],
            ResolvedExtraCursorColor::Unset,
        );
        let appearance = CursorAppearance::Hollow;
        assert!(extra_cursors_changed(
            &after,
            &appearance,
            &baseline_of(&before, appearance.clone())
        ));
    }

    #[test]
    fn a_changed_appearance_is_a_change() {
        let cursors = extras(
            vec![run(0, 0, 0, ExtraCursorShape::Block)],
            ResolvedExtraCursorColor::Unset,
        );
        assert!(extra_cursors_changed(
            &cursors,
            &CursorAppearance::Hollow,
            &baseline_of(&cursors, CursorAppearance::Hidden)
        ));
    }

    #[test]
    fn clearing_and_setting_are_changes() {
        let set = extras(
            vec![run(0, 0, 0, ExtraCursorShape::Block)],
            ResolvedExtraCursorColor::Unset,
        );
        let empty = Arc::new(ExtraCursors::empty());
        let appearance = CursorAppearance::Hollow;
        assert!(extra_cursors_changed(
            &empty,
            &appearance,
            &baseline_of(&set, appearance.clone())
        ));
        assert!(extra_cursors_changed(
            &set,
            &appearance,
            &baseline_of(&empty, appearance.clone())
        ));
    }

    /// Nothing to draw or erase on either side is never a change: a fresh
    /// empty allocation, or a focus change, must not cost a frame.
    #[test]
    fn empty_on_both_sides_is_never_a_change() {
        let before = Arc::new(ExtraCursors::empty());
        let after = Arc::new(ExtraCursors::empty());
        assert!(!extra_cursors_changed(
            &after,
            &CursorAppearance::Hollow,
            &baseline_of(&before, CursorAppearance::Hidden)
        ));
        assert!(!extra_cursors_changed(
            &after,
            &CursorAppearance::Hollow,
            &ExtraCursorBaseline::none()
        ));
    }

    // --- damage ---

    fn quad(x: f32, y: f32) -> CursorQuadRect {
        CursorQuadRect {
            x,
            y,
            width: 8.0,
            height: 16.0,
        }
    }

    fn rect_of(quad: CursorQuadRect) -> PaneDamageRect {
        PaneDamageRect::from_cursor_cells(0.0, 0.0, 400, &[quad.as_damage_cell()])
            .expect("a quad inside the framebuffer resolves")
    }

    #[test]
    fn no_extras_leave_the_damage_untouched() {
        let rects = vec![rect_of(quad(0.0, 0.0))];
        for damage in [
            PaneFrameDamage::Full,
            PaneFrameDamage::Unchanged,
            PaneFrameDamage::Region(rects),
        ] {
            assert_eq!(
                with_extra_cursor_damage(damage.clone(), ExtraQuads::NONE, 0.0, 0.0, 400),
                damage
            );
        }
    }

    #[test]
    fn old_and_new_runs_each_add_their_own_rect() {
        let old = [quad(8.0, 16.0)];
        let new = [quad(80.0, 160.0), quad(80.0, 176.0)];
        let existing = rect_of(quad(0.0, 0.0));
        let got = with_extra_cursor_damage(
            PaneFrameDamage::Region(vec![existing]),
            ExtraQuads {
                current: &new,
                previous: &old,
            },
            0.0,
            0.0,
            400,
        );
        assert_eq!(
            got,
            PaneFrameDamage::Region(vec![
                existing,
                rect_of(old[0]),
                rect_of(new[0]),
                rect_of(new[1]),
            ]),
            "the old run, then the new ones, never merged into a box"
        );
    }

    #[test]
    fn an_extras_only_change_becomes_a_region_of_just_the_runs() {
        let new = [quad(80.0, 160.0)];
        let got = with_extra_cursor_damage(
            PaneFrameDamage::Unchanged,
            ExtraQuads {
                current: &new,
                previous: &[],
            },
            0.0,
            0.0,
            400,
        );
        assert_eq!(got, PaneFrameDamage::Region(vec![rect_of(new[0])]));
    }

    #[test]
    fn full_stays_full_and_an_unresolvable_run_escalates() {
        let new = [quad(80.0, 160.0)];
        let extras = ExtraQuads {
            current: &new,
            previous: &[],
        };
        assert_eq!(
            with_extra_cursor_damage(PaneFrameDamage::Full, extras, 0.0, 0.0, 400),
            PaneFrameDamage::Full
        );
        // A framebuffer of zero height clamps every rect away.
        assert_eq!(
            with_extra_cursor_damage(PaneFrameDamage::Unchanged, extras, 0.0, 0.0, 0),
            PaneFrameDamage::Full,
            "a run that cannot be bounded is never dropped"
        );
    }
}
