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

use freminal_common::buffer_states::cursor::StateColors;
use freminal_common::buffer_states::fonts::FontDecorationFlags;
use freminal_common::buffer_states::multi_cursor::{ExtraCursors, ResolvedExtraCursorColor};
use freminal_common::buffer_states::tchar::TChar;
use freminal_terminal_emulator::LineWidth;
use freminal_terminal_emulator::snapshot::TerminalSnapshot;

use super::CursorQuadRect;
use crate::gui::renderer::extra_cursor_look::{
    ExtraCursorCellLook, ExtraCursorCover, extra_cursor_cell_look,
};
use crate::gui::renderer::{
    CursorBlinkPhase, ExtraCursorDraw, ExtraCursorTextOverrides, ExtraCursorTextRun,
    PaneDamageRect, PaneFrameDamage, cell_effective_fg, cursor_appearance_is_drawn,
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
    /// The text the extras recoloured at that frame: exactly what the
    /// foreground instances on screen were built with, because the foreground
    /// is rebuilt whenever this differs (see [`TextOverrideChange`]).
    pub(in crate::gui::terminal) text: ExtraCursorTextOverrides,
}

impl ExtraCursorBaseline {
    /// The state of a pane that has drawn no extras.
    #[must_use]
    pub(in crate::gui::terminal) fn none() -> Self {
        Self {
            cursors: Arc::new(ExtraCursors::empty()),
            appearance: CursorAppearance::Hidden,
            quads: Vec::new(),
            text: ExtraCursorTextOverrides::default(),
        }
    }

    /// Whether `current` recolours different text from what is on screen.
    #[must_use]
    pub(in crate::gui::terminal) fn text_change(
        &self,
        current: &ExtraCursorTextOverrides,
    ) -> TextOverrideChange {
        if self.text == *current {
            TextOverrideChange::Unchanged
        } else {
            TextOverrideChange::Changed
        }
    }

    /// The screen rows whose text colours differ between what is on screen and
    /// `current`: every row either side recolours, ascending, without
    /// duplicates. Empty when nothing changed, because rows recoloured the same
    /// way on both sides are already drawn correctly.
    ///
    /// Damage classification (`freminal-damage-model`): BOUNDABLE-NOW, both
    /// extents are known here, as screen rows.
    #[must_use]
    pub(in crate::gui::terminal) fn text_damage_rows(
        &self,
        current: &ExtraCursorTextOverrides,
    ) -> Vec<usize> {
        if self.text_change(current) == TextOverrideChange::Unchanged {
            return Vec::new();
        }
        let mut rows: Vec<usize> = self
            .text
            .runs()
            .iter()
            .chain(current.runs())
            .map(|run| run.row)
            .collect();
        rows.sort_unstable();
        rows.dedup();
        rows
    }
}

/// Whether the text the extras recolour differs from the foreground instances
/// already on screen, which then must be rebuilt for the affected rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::gui::terminal) enum TextOverrideChange {
    /// The same text is recoloured the same way: no foreground rebuild needed.
    Unchanged,
    /// A cell's text colour differs: rebuild the foreground, bounded to the
    /// rows [`ExtraCursorBaseline::text_damage_rows`] names.
    Changed,
}

/// The extras a frame redrew, which become the baseline once the frame's
/// damage has been built from the previous one.
#[derive(Debug, Clone)]
pub(in crate::gui::terminal) struct DrawnExtras {
    /// One rect per drawn run.
    pub(in crate::gui::terminal) quads: Vec<CursorQuadRect>,
    /// The text those runs recolour.
    pub(in crate::gui::terminal) text: ExtraCursorTextOverrides,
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

/// Reads the colours of the cells of one snapshot row, left to right.
///
/// A special cursor colour takes each covered cell's own foreground, which the
/// snapshot holds as format tags over the flattened characters. Reading it from
/// the snapshot (rather than from shaped lines) is what lets a frame that
/// rebuilds only the cursor tail still colour the cursor. Columns must be asked
/// for in non-decreasing order: the cursor walks the row once.
pub(in crate::gui::terminal) struct RowCellColors<'a> {
    snap: &'a TerminalSnapshot,
    /// Flat index of the cell covering the last column asked for; `None` once
    /// the row's content is exhausted.
    pos: Option<usize>,
    /// The first display column of the cell at `pos`.
    display_col: usize,
}

impl<'a> RowCellColors<'a> {
    /// A cursor at the start of snapshot row `snap_row`.
    pub(in crate::gui::terminal) fn new(snap: &'a TerminalSnapshot, snap_row: usize) -> Self {
        Self {
            snap,
            pos: snap.row_offsets.get(snap_row).copied(),
            display_col: 0,
        }
    }

    /// The colours and decorations of the cell at display column `col`: the
    /// defaults past the end of the row's content.
    pub(in crate::gui::terminal) fn cell(
        &mut self,
        col: usize,
    ) -> (StateColors, FontDecorationFlags) {
        while let Some(pos) = self.pos {
            if matches!(
                self.snap.visible_chars.get(pos),
                None | Some(TChar::NewLine)
            ) {
                self.pos = None;
                break;
            }
            let width = self
                .snap
                .visible_widths
                .get(pos)
                .map_or(1, |&w| usize::from(w));
            if col < self.display_col.saturating_add(width) {
                break;
            }
            self.display_col = self.display_col.saturating_add(width);
            self.pos = Some(pos.saturating_add(1));
        }
        let Some(pos) = self.pos else {
            return (StateColors::default(), FontDecorationFlags::empty());
        };
        let tags = &self.snap.visible_tags;
        let index = tags.partition_point(|tag| tag.end <= pos);
        tags.get(index)
            .filter(|tag| tag.start <= pos)
            .or_else(|| tags.first())
            .map_or_else(
                || (StateColors::default(), FontDecorationFlags::empty()),
                |tag| (tag.colors, tag.attributes.decorations()),
            )
    }

    /// The colour the text at `col` is drawn in, exactly as the foreground
    /// pass draws it.
    fn effective_fg(&mut self, col: usize) -> [f32; 4] {
        let (colors, decorations) = self.cell(col);
        cell_effective_fg(
            &colors,
            decorations,
            self.snap.screen_inversion,
            &self.snap.resolved_colors,
        )
    }
}

/// Everything [`build_extra_cursor_frame`] reads for one frame.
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

/// The extras of one frame: what to draw and what text to recolour.
#[derive(Debug, Clone, Default, PartialEq)]
pub(in crate::gui::terminal) struct ExtraCursorFrame {
    /// The draw runs, in snapshot (row-major) order.
    pub(in crate::gui::terminal) draws: Vec<ExtraCursorDraw>,
    /// The text the draw runs recolour, by screen row.
    pub(in crate::gui::terminal) text: ExtraCursorTextOverrides,
}

/// Where one run of extras is drawn, for [`emit_segment`].
struct RunPlacement<'a> {
    appearance: &'a CursorAppearance,
    screen_row: usize,
    x_scale: f32,
    blink_on: CursorBlinkPhase,
}

/// Append the draw (and text override) for columns `left..=right` of a run.
fn emit_segment(
    frame: &mut ExtraCursorFrame,
    text: &mut Vec<ExtraCursorTextRun>,
    placement: &RunPlacement<'_>,
    columns: (usize, usize),
    look: ExtraCursorCellLook,
) {
    let (left, right) = columns;
    frame.draws.push(ExtraCursorDraw {
        appearance: placement.appearance.clone(),
        row: grid_f32(placement.screen_row),
        col: grid_f32(left),
        cells: right.saturating_sub(left).saturating_add(1),
        color: look.quad,
        x_scale: placement.x_scale,
        blink_on: placement.blink_on,
    });
    if let Some(color) = look.text {
        text.push(ExtraCursorTextRun {
            row: placement.screen_row,
            left,
            right,
            color,
        });
    }
}

/// The draw runs and recoloured text for this frame, in snapshot (row-major)
/// order.
///
/// A run is omitted when its row maps to no screen row (collapsed inside a
/// fold, or above the window) or when its appearance draws nothing in this
/// blink phase, so every run returned puts geometry on screen, its rect is
/// exactly the area to repaint, and an extra that is not drawn recolours no
/// text. A run splits where the cursor colour differs between its cells (only a
/// special colour does, since it follows each cell's own foreground). With no
/// extras this allocates nothing.
#[must_use]
pub(in crate::gui::terminal) fn build_extra_cursor_frame(
    inputs: &ExtraCursorFrameInputs<'_>,
) -> ExtraCursorFrame {
    let ExtraCursorFrameInputs {
        snap,
        layout,
        appearances,
        main_color,
        blink_on,
    } = inputs;
    let extras = &snap.extra_cursors;
    let mut frame = ExtraCursorFrame::default();
    if extras.is_empty() {
        return frame;
    }
    frame.draws.reserve(extras.runs.len());
    let mut text = Vec::new();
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
        // A double-width row shows only the left half of the columns, each
        // drawn twice as wide: columns past it would land beyond the pane, so
        // the run is clipped to the visible half (and dropped if none of it is
        // visible). This clips the text overrides too, as they come from the
        // same segments.
        let double = line_width.is_double_width();
        let last_visible = if double {
            (snap.term_width / 2).checked_sub(1)
        } else {
            Some(usize::MAX)
        };
        let Some(last_visible) = last_visible else {
            continue;
        };
        if run.left > last_visible {
            continue;
        }
        let run_right = run.right.min(last_visible);
        let placement = RunPlacement {
            appearance,
            screen_row,
            x_scale: if double { 2.0 } else { 1.0 },
            blink_on: *blink_on,
        };
        let cover = ExtraCursorCover::of(appearance);
        if !matches!(extras.cursor, ResolvedExtraCursorColor::Special) {
            let look = extra_cursor_cell_look(extras, cover, *main_color, || *main_color);
            emit_segment(
                &mut frame,
                &mut text,
                &placement,
                (run.left, run_right),
                look,
            );
            continue;
        }
        // A special cursor colour follows each cell's own foreground, so the
        // run splits wherever that changes.
        let mut cells = RowCellColors::new(snap, snap_row);
        let mut segment: Option<(usize, ExtraCursorCellLook)> = None;
        for col in run.left..=run_right {
            let look =
                extra_cursor_cell_look(extras, cover, *main_color, || cells.effective_fg(col));
            match segment {
                Some((_, open)) if open == look => {}
                Some((start, open)) => {
                    emit_segment(
                        &mut frame,
                        &mut text,
                        &placement,
                        (start, col.saturating_sub(1)),
                        open,
                    );
                    segment = Some((col, look));
                }
                None => segment = Some((col, look)),
            }
        }
        if let Some((start, open)) = segment {
            emit_segment(&mut frame, &mut text, &placement, (start, run_right), open);
        }
    }
    frame.text = ExtraCursorTextOverrides::new(text);
    frame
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

    /// The extras a cursor-only frame must repaint: both sides when what is
    /// drawn differs from what is on screen, [`Self::NONE`] otherwise.
    ///
    /// Differs means a changed allocation or follow-main appearance (the
    /// colours, the runs, how they are drawn) or a different set of drawn
    /// rects (a blink phase that hides or shows blinking extras). An extra
    /// that is drawn the same way as before is already correct on screen, so
    /// its rect must not widen the damage of a main-cursor blink or move.
    #[must_use]
    pub(in crate::gui::terminal) fn changed_since<'a>(
        current: &'a [CursorQuadRect],
        cursors: &Arc<ExtraCursors>,
        follow_main: &CursorAppearance,
        baseline: &'a ExtraCursorBaseline,
    ) -> ExtraQuads<'a> {
        if !extra_cursors_changed(cursors, follow_main, baseline) && current == baseline.quads {
            return ExtraQuads::NONE;
        }
        ExtraQuads {
            current,
            previous: &baseline.quads,
        }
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
    use freminal_common::buffer_states::fonts::FontDecorations;
    use freminal_common::buffer_states::format_tag::FormatTag;
    use freminal_common::buffer_states::multi_cursor::{ExtraCursorRun, ExtraCursorShape};
    use freminal_common::colors::TerminalColor;
    use freminal_common::config::UnfocusedCursorStyle;
    use freminal_common::cursor::CursorVisualStyle;

    use super::*;
    use crate::gui::folding::{FoldRange, RowMap};
    use crate::gui::renderer::ExtraCursorTextColor;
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
        frame(snap, layout, appearances, blink_on).draws
    }

    fn frame(
        snap: &TerminalSnapshot,
        layout: &FoldLayout,
        appearances: &ExtraCursorAppearances,
        blink_on: CursorBlinkPhase,
    ) -> ExtraCursorFrame {
        build_extra_cursor_frame(&ExtraCursorFrameInputs {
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

    // --- cells of the snapshot ---

    const UNSET: ResolvedExtraCursorColor = ResolvedExtraCursorColor::Unset;
    const SPECIAL: ResolvedExtraCursorColor = ResolvedExtraCursorColor::Special;
    const TEXT_RGB: ResolvedExtraCursorColor = ResolvedExtraCursorColor::Rgb(255, 0, 51);
    const TEXT_RGB_F: [f32; 4] = [1.0, 0.0, 51.0 / 255.0, 1.0];

    const COLS: usize = 10;

    fn tag(
        (start, end): (usize, usize),
        colors: StateColors,
        decorations: FontDecorationFlags,
    ) -> FormatTag {
        FormatTag {
            start,
            end,
            colors,
            attributes: {
                let mut attributes =
                    freminal_common::buffer_states::text_attributes::TextAttributes::default();
                attributes.set_decorations(decorations);
                attributes
            },
            ..FormatTag::default()
        }
    }

    /// A snapshot of `rows` ten-column rows of `x`, with `spans` (row, first
    /// column, past-the-last column, colours, decorations) laid over default
    /// text, and `extra_cursors` on it.
    fn snapshot_with_cells(
        extra_cursors: Arc<ExtraCursors>,
        spans: &[(usize, usize, usize, StateColors, FontDecorationFlags)],
    ) -> TerminalSnapshot {
        use freminal_common::buffer_states::tchar::TChar;
        let mut snap = snapshot(extra_cursors);
        let stride = COLS + 1;
        let mut chars = Vec::new();
        let mut widths = Vec::new();
        let mut offsets = Vec::new();
        for _ in 0..snap.term_height {
            offsets.push(chars.len());
            for _ in 0..COLS {
                chars.push(TChar::Ascii(b'x'));
                widths.push(1);
            }
            chars.push(TChar::NewLine);
            widths.push(0);
        }
        let mut ordered = spans.to_vec();
        ordered.sort_by_key(|&(row, left, ..)| (row, left));
        let mut tags = Vec::new();
        let mut next = 0;
        for (row, left, right, colors, decorations) in ordered {
            let start = row * stride + left;
            if start > next {
                tags.push(tag(
                    (next, start),
                    StateColors::default(),
                    FontDecorationFlags::empty(),
                ));
            }
            tags.push(tag((start, row * stride + right), colors, decorations));
            next = row * stride + right;
        }
        tags.push(tag(
            (next, usize::MAX),
            StateColors::default(),
            FontDecorationFlags::empty(),
        ));
        snap.visible_chars = Arc::new(chars);
        snap.visible_widths = Arc::new(widths);
        snap.row_offsets = Arc::new(offsets);
        snap.visible_tags = Arc::new(tags);
        snap
    }

    fn rgb_of(snap: &TerminalSnapshot, color: TerminalColor, alpha: f32) -> [f32; 4] {
        let (r, g, b) = snap.resolved_colors.rgb(color);
        [
            f32::from(r) / 255.0,
            f32::from(g) / 255.0,
            f32::from(b) / 255.0,
            alpha,
        ]
    }

    fn colored(fg: TerminalColor, bg: TerminalColor) -> StateColors {
        StateColors::default()
            .with_color(fg)
            .with_background_color(bg)
    }

    fn faint() -> FontDecorationFlags {
        let mut flags = FontDecorationFlags::empty();
        flags.insert(FontDecorations::Faint);
        flags
    }

    fn blocks(
        cursor: ResolvedExtraCursorColor,
        text: ResolvedExtraCursorColor,
        runs: Vec<ExtraCursorRun>,
    ) -> Arc<ExtraCursors> {
        Arc::new(ExtraCursors {
            runs: runs.into_boxed_slice(),
            text,
            cursor,
        })
    }

    /// A special block extra takes the cell's own effective foreground as its
    /// colour and draws the text in the cell's background; a neighbour with a
    /// different foreground gets its own colour, so the run splits.
    #[test]
    fn a_special_block_follows_each_cells_foreground_and_splits_the_run() {
        let red = colored(TerminalColor::Red, TerminalColor::Blue);
        let green = colored(TerminalColor::Green, TerminalColor::Default);
        let snap = snapshot_with_cells(
            blocks(SPECIAL, UNSET, vec![run(1, 2, 5, ExtraCursorShape::Block)]),
            &[
                (1, 2, 4, red, FontDecorationFlags::empty()),
                (1, 4, 6, green, FontDecorationFlags::empty()),
            ],
        );
        let layout = identity_layout(&snap);
        let got = frame(&snap, &layout, &focused_steady(), CursorBlinkPhase::On);

        assert_eq!(got.draws.len(), 2, "two foregrounds, two draws");
        assert_eq!(
            (got.draws[0].col.to_bits(), got.draws[0].cells),
            (2.0_f32.to_bits(), 2)
        );
        assert_eq!(got.draws[0].color, rgb_of(&snap, TerminalColor::Red, 1.0));
        assert_eq!(
            (got.draws[1].col.to_bits(), got.draws[1].cells),
            (4.0_f32.to_bits(), 2)
        );
        assert_eq!(got.draws[1].color, rgb_of(&snap, TerminalColor::Green, 1.0));
        assert_eq!(
            got.text
                .runs()
                .iter()
                .map(|r| (r.row, r.left, r.right))
                .collect::<Vec<_>>(),
            vec![(1, 2, 3), (1, 4, 5)]
        );
        assert!(
            got.text
                .runs()
                .iter()
                .all(|r| r.color == ExtraCursorTextColor::CellBackground)
        );
    }

    /// A special block extra on faint text: the quad is the dimmed foreground
    /// (half alpha, as the glyph itself is drawn) and the text is the cell's
    /// background, undimmed.
    #[test]
    fn a_special_block_on_a_faint_cell_uses_the_dimmed_foreground_and_an_undimmed_background() {
        let snap = snapshot_with_cells(
            blocks(SPECIAL, UNSET, vec![run(0, 3, 3, ExtraCursorShape::Block)]),
            &[(
                0,
                3,
                4,
                colored(TerminalColor::Red, TerminalColor::Blue),
                faint(),
            )],
        );
        let layout = identity_layout(&snap);
        let got = frame(&snap, &layout, &focused_steady(), CursorBlinkPhase::On);

        assert_eq!(got.draws[0].color, rgb_of(&snap, TerminalColor::Red, 0.5));
        assert_eq!(
            got.text.runs()[0].color,
            ExtraCursorTextColor::CellBackground,
            "resolved against the cell in the foreground pass, undimmed"
        );
    }

    /// DECSCNM swaps the foreground the cursor takes, exactly as the glyph is.
    #[test]
    fn a_special_cursor_follows_screen_inversion() {
        let mut snap = snapshot_with_cells(
            blocks(SPECIAL, UNSET, vec![run(0, 0, 0, ExtraCursorShape::Beam)]),
            &[(
                0,
                0,
                1,
                colored(TerminalColor::Red, TerminalColor::Blue),
                FontDecorationFlags::empty(),
            )],
        );
        let layout = identity_layout(&snap);
        let normal = frame(&snap, &layout, &focused_steady(), CursorBlinkPhase::On);
        assert_eq!(
            normal.draws[0].color,
            rgb_of(&snap, TerminalColor::Red, 1.0)
        );

        snap.screen_inversion =
            freminal_common::buffer_states::modes::decscnm::ScreenInversion::Reversed;
        let reversed = frame(&snap, &layout, &focused_steady(), CursorBlinkPhase::On);
        assert_eq!(
            reversed.draws[0].color,
            rgb_of(&snap, TerminalColor::Blue, 1.0)
        );
        assert!(reversed.text.is_empty(), "a beam leaves the text alone");
    }

    /// With the pair unset an extra on a cell whose colours differ from the
    /// main cursor's uses the main cursor's colour, not its own cell's, and
    /// recolours nothing.
    #[test]
    fn an_unset_pair_ignores_the_cell_it_sits_on() {
        let snap = snapshot_with_cells(
            blocks(UNSET, UNSET, vec![run(2, 1, 1, ExtraCursorShape::Block)]),
            &[(
                2,
                1,
                2,
                colored(TerminalColor::Red, TerminalColor::Blue),
                faint(),
            )],
        );
        let layout = identity_layout(&snap);
        let got = frame(&snap, &layout, &focused_steady(), CursorBlinkPhase::On);
        assert_eq!(got.draws[0].color, MAIN_COLOR);
        assert!(got.text.is_empty());
    }

    /// `30` as an ordinary colour under an ordinary-coloured block, and `30`
    /// special over it on a faint cell (undimmed background).
    #[test]
    fn text_under_an_ordinary_block_follows_the_text_colour() {
        let snap = snapshot_with_cells(
            blocks(
                ResolvedExtraCursorColor::Rgb(0, 0, 1),
                TEXT_RGB,
                vec![run(0, 0, 1, ExtraCursorShape::Block)],
            ),
            &[],
        );
        let layout = identity_layout(&snap);
        let got = frame(&snap, &layout, &focused_steady(), CursorBlinkPhase::On);
        assert_eq!(got.draws[0].color, [0.0, 0.0, 1.0 / 255.0, 1.0]);
        assert_eq!(
            got.text.runs(),
            &[ExtraCursorTextRun {
                row: 0,
                left: 0,
                right: 1,
                color: ExtraCursorTextColor::Color(TEXT_RGB_F),
            }]
        );

        let snap = snapshot_with_cells(
            blocks(
                ResolvedExtraCursorColor::Rgb(0, 0, 1),
                SPECIAL,
                vec![run(0, 3, 3, ExtraCursorShape::Block)],
            ),
            &[(
                0,
                3,
                4,
                colored(TerminalColor::Red, TerminalColor::Blue),
                faint(),
            )],
        );
        let layout = identity_layout(&snap);
        let got = frame(&snap, &layout, &focused_steady(), CursorBlinkPhase::On);
        assert_eq!(
            got.draws[0].color,
            [0.0, 0.0, 1.0 / 255.0, 1.0],
            "not special"
        );
        assert_eq!(
            got.text.runs()[0].color,
            ExtraCursorTextColor::CellBackground
        );
    }

    /// A beam, underline or hollow extra recolours no text.
    #[test]
    fn thin_extras_leave_the_text_alone() {
        for shape in [ExtraCursorShape::Beam, ExtraCursorShape::Underline] {
            let snap = snapshot_with_cells(blocks(UNSET, TEXT_RGB, vec![run(0, 0, 1, shape)]), &[]);
            let layout = identity_layout(&snap);
            assert!(
                frame(&snap, &layout, &focused_steady(), CursorBlinkPhase::On)
                    .text
                    .is_empty(),
                "{shape:?}"
            );
        }
        let snap = snapshot_with_cells(
            blocks(UNSET, TEXT_RGB, vec![run(0, 0, 1, ExtraCursorShape::Block)]),
            &[],
        );
        let layout = identity_layout(&snap);
        let hollow = appearances(
            CursorFocus::InactivePane,
            CursorVisualStyle::BlockCursorSteady,
            CursorVisibility::Shown,
        );
        let got = frame(&snap, &layout, &hollow, CursorBlinkPhase::On);
        assert_eq!(got.draws.len(), 1);
        assert!(got.text.is_empty(), "a hollow box leaves the glyph alone");
    }

    /// An extra that is not drawn this frame (blink-off phase) changes no text.
    #[test]
    fn a_blink_off_phase_removes_the_text_override() {
        let snap = snapshot_with_cells(
            blocks(UNSET, TEXT_RGB, vec![run(0, 0, 1, ExtraCursorShape::Block)]),
            &[],
        );
        let layout = identity_layout(&snap);
        let blinking = appearances(
            CursorFocus::Focused,
            CursorVisualStyle::BlockCursorBlink,
            CursorVisibility::Shown,
        );
        assert_eq!(
            frame(&snap, &layout, &blinking, CursorBlinkPhase::On)
                .text
                .runs()
                .len(),
            1
        );
        let off = frame(&snap, &layout, &blinking, CursorBlinkPhase::Off);
        assert_eq!(off.draws, Vec::new());
        assert!(off.text.is_empty());
    }

    /// An extra whose row is folded away changes no text either.
    #[test]
    fn an_unmapped_row_recolours_nothing() {
        let snap = snapshot_with_cells(
            blocks(UNSET, TEXT_RGB, vec![run(0, 0, 1, ExtraCursorShape::Block)]),
            &[],
        );
        let layout = FoldLayout::from_parts(0, RowMap::new(5, &[]), 2);
        let got = frame(&snap, &layout, &focused_steady(), CursorBlinkPhase::On);
        assert!(got.draws.is_empty() && got.text.is_empty());
    }

    /// Past the end of a row's content the cell has the default colours.
    #[test]
    fn a_special_cursor_past_the_row_content_takes_the_default_foreground() {
        let mut snap = snapshot_with_cells(
            blocks(SPECIAL, UNSET, vec![run(0, 4, 4, ExtraCursorShape::Block)]),
            &[],
        );
        // Row 0 holds three characters only.
        snap.visible_chars = Arc::new(vec![
            freminal_common::buffer_states::tchar::TChar::Ascii(b'x'),
            freminal_common::buffer_states::tchar::TChar::Ascii(b'x'),
            freminal_common::buffer_states::tchar::TChar::Ascii(b'x'),
            freminal_common::buffer_states::tchar::TChar::NewLine,
        ]);
        snap.visible_widths = Arc::new(vec![1, 1, 1, 0]);
        snap.row_offsets = Arc::new(vec![0]);
        snap.visible_tags = Arc::new(vec![tag(
            (0, usize::MAX),
            colored(TerminalColor::Red, TerminalColor::Blue),
            FontDecorationFlags::empty(),
        )]);
        let layout = identity_layout(&snap);
        let got = frame(&snap, &layout, &focused_steady(), CursorBlinkPhase::On);
        assert_eq!(
            got.draws[0].color,
            rgb_of(&snap, TerminalColor::Default, 1.0)
        );
    }

    // --- the text baseline ---

    fn overrides(rows: &[usize]) -> ExtraCursorTextOverrides {
        ExtraCursorTextOverrides::new(
            rows.iter()
                .map(|&row| ExtraCursorTextRun {
                    row,
                    left: 0,
                    right: 0,
                    color: ExtraCursorTextColor::CellBackground,
                })
                .collect(),
        )
    }

    fn baseline_with_text(rows: &[usize]) -> ExtraCursorBaseline {
        ExtraCursorBaseline {
            text: overrides(rows),
            ..ExtraCursorBaseline::none()
        }
    }

    #[test]
    fn text_change_compares_by_value() {
        let baseline = baseline_with_text(&[1, 4]);
        assert_eq!(
            baseline.text_change(&overrides(&[1, 4])),
            TextOverrideChange::Unchanged
        );
        assert_eq!(
            baseline.text_change(&overrides(&[1])),
            TextOverrideChange::Changed
        );
        assert_eq!(
            ExtraCursorBaseline::none().text_change(&ExtraCursorTextOverrides::default()),
            TextOverrideChange::Unchanged
        );
        let mut recoloured = overrides(&[1, 4]);
        recoloured = ExtraCursorTextOverrides::new(
            recoloured
                .runs()
                .iter()
                .map(|run| ExtraCursorTextRun {
                    color: ExtraCursorTextColor::Color(TEXT_RGB_F),
                    ..*run
                })
                .collect(),
        );
        assert_eq!(
            baseline.text_change(&recoloured),
            TextOverrideChange::Changed
        );
    }

    /// The rows to rebuild are the old and the new, once each; an unchanged
    /// set names none, so the cursor-only path is untouched.
    #[test]
    fn text_damage_rows_are_the_old_and_new_rows_or_none() {
        let baseline = baseline_with_text(&[1, 4]);
        assert_eq!(
            baseline.text_damage_rows(&overrides(&[4, 6])),
            vec![1, 4, 6]
        );
        assert_eq!(baseline.text_damage_rows(&overrides(&[])), vec![1, 4]);
        assert_eq!(
            ExtraCursorBaseline::none().text_damage_rows(&overrides(&[2])),
            vec![2]
        );
        assert_eq!(
            baseline.text_damage_rows(&overrides(&[1, 4])),
            Vec::<usize>::new()
        );
        assert_eq!(
            ExtraCursorBaseline::none().text_damage_rows(&ExtraCursorTextOverrides::default()),
            Vec::<usize>::new()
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
            text: ExtraCursorTextOverrides::default(),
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

    // --- what a cursor-only frame repaints ---

    #[test]
    fn unchanged_extras_are_left_out_of_a_cursor_only_frame() {
        let cursors = extras(
            vec![run(0, 0, 0, ExtraCursorShape::Block)],
            ResolvedExtraCursorColor::Unset,
        );
        let appearance = CursorAppearance::Hollow;
        let mut baseline = baseline_of(&cursors, appearance.clone());
        baseline.quads = vec![quad(0.0, 0.0)];
        let same = [quad(0.0, 0.0)];
        assert!(ExtraQuads::changed_since(&same, &cursors, &appearance, &baseline).is_empty());
    }

    #[test]
    fn a_different_drawn_set_or_identity_is_repainted_on_both_sides() {
        let cursors = extras(
            vec![run(0, 0, 0, ExtraCursorShape::Block)],
            ResolvedExtraCursorColor::Unset,
        );
        let appearance = CursorAppearance::Hollow;
        let mut baseline = baseline_of(&cursors, appearance.clone());
        baseline.quads = vec![quad(0.0, 0.0)];

        // A blink phase that hides the extra: nothing drawn now.
        let hidden = ExtraQuads::changed_since(&[], &cursors, &appearance, &baseline);
        assert_eq!((hidden.current.len(), hidden.previous.len()), (0, 1));

        // The same rect with new colours: a new allocation.
        let recoloured = extras(
            vec![run(0, 0, 0, ExtraCursorShape::Block)],
            ResolvedExtraCursorColor::Rgb(1, 2, 3),
        );
        let same = [quad(0.0, 0.0)];
        let got = ExtraQuads::changed_since(&same, &recoloured, &appearance, &baseline);
        assert_eq!((got.current.len(), got.previous.len()), (1, 1));

        // The same rect with a new follow-main appearance.
        let got = ExtraQuads::changed_since(&same, &cursors, &CursorAppearance::Hidden, &baseline);
        assert_eq!((got.current.len(), got.previous.len()), (1, 1));
    }

    // --- double-width rows ---

    fn double_width_snapshot(
        runs: Vec<ExtraCursorRun>,
        cursor: ResolvedExtraCursorColor,
    ) -> TerminalSnapshot {
        let mut snap = snapshot_with_cells(blocks(cursor, UNSET, runs), &[]);
        let mut widths = vec![freminal_terminal_emulator::LineWidth::Normal; 5];
        widths[1] = freminal_terminal_emulator::LineWidth::DoubleWidth;
        snap.visible_line_widths = Arc::new(widths);
        snap
    }

    /// On a 10-column double-width row only columns 0-4 are visible; a run
    /// reaching past them is cut at column 4, one wholly past them is gone.
    #[test]
    fn a_double_width_row_clips_runs_to_the_visible_half() {
        let snap = double_width_snapshot(
            vec![
                run(1, 3, 8, ExtraCursorShape::Block),
                run(1, 6, 9, ExtraCursorShape::Block),
                run(2, 6, 9, ExtraCursorShape::Block),
            ],
            UNSET,
        );
        let layout = identity_layout(&snap);
        let got = draws(&snap, &layout, &focused_steady(), CursorBlinkPhase::On);
        assert_eq!(got.len(), 2, "the run wholly past column 4 is dropped");
        assert_eq!((got[0].col.to_bits(), got[0].cells), (3.0_f32.to_bits(), 2));
        assert!((got[0].x_scale - 2.0).abs() < f32::EPSILON);
        assert_eq!(
            (got[1].col.to_bits(), got[1].cells),
            (6.0_f32.to_bits(), 4),
            "a normal-width row is not clipped"
        );
    }

    #[test]
    fn a_double_width_row_clips_a_special_colour_run_and_its_text() {
        let red = colored(TerminalColor::Red, TerminalColor::Blue);
        let mut snap = snapshot_with_cells(
            blocks(SPECIAL, UNSET, vec![run(1, 2, 9, ExtraCursorShape::Block)]),
            &[(1, 2, 10, red, FontDecorationFlags::empty())],
        );
        let mut widths = vec![freminal_terminal_emulator::LineWidth::Normal; 5];
        widths[1] = freminal_terminal_emulator::LineWidth::DoubleWidth;
        snap.visible_line_widths = Arc::new(widths);
        let layout = identity_layout(&snap);
        let got = frame(&snap, &layout, &focused_steady(), CursorBlinkPhase::On);

        assert_eq!(got.draws.len(), 1);
        assert_eq!(
            (got.draws[0].col.to_bits(), got.draws[0].cells),
            (2.0_f32.to_bits(), 3)
        );
        assert_eq!(
            got.text
                .runs()
                .iter()
                .map(|r| (r.row, r.left, r.right))
                .collect::<Vec<_>>(),
            vec![(1, 2, 4)],
            "the text override stops at the visible half too"
        );
    }

    #[test]
    fn a_double_width_row_of_width_one_shows_no_extras() {
        let mut snap = double_width_snapshot(vec![run(1, 0, 0, ExtraCursorShape::Block)], UNSET);
        snap.term_width = 1;
        let layout = identity_layout(&snap);
        assert_eq!(
            draws(&snap, &layout, &focused_steady(), CursorBlinkPhase::On),
            Vec::new()
        );
    }
}
