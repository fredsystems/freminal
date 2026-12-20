// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The lock glyph a pane shows in place of its cursor while echo is off (a
//! password prompt).
//!
//! The renderer draws no cursor geometry for [`CursorAppearance::Locked`]; the
//! pane paints the glyph through egui. Everything about where it is and what
//! it covers comes from the cursor: it is painted at the cursor's drawn
//! rectangle, and the cells that rectangle spans are what the pane records as
//! the cursor's damage, so a lock that moves, scrolls away or disappears
//! leaves nothing behind. This module owns the glyph's font and its measured
//! size so that the paint and the extent damage is derived from cannot
//! disagree.
//!
//! [`CursorAppearance::Locked`]: super::cursor_appearance::CursorAppearance::Locked

use conv2::{ConvUtil, RoundToPosInf};

use crate::gui::icons::ChromeIcon;
use crate::gui::renderer::CursorBlockExtent;

/// The font the lock is laid out and painted in: monospace, so it resolves
/// from the bundled Nerd Font rather than a system emoji font, and as tall as
/// a cell.
const fn lock_font(logical_cell_h: f32) -> egui::FontId {
    egui::FontId::monospace(logical_cell_h)
}

/// The lock's laid-out glyph and the ink box egui paints for it, relative to
/// the paint origin (its top-left corner), in logical pixels.
///
/// The box is the union of the advance box and the tessellated ink, so a glyph
/// whose ink starts left of, or above, its origin or runs past its advance is
/// covered in full.
fn lock_ink(painter: &egui::Painter, logical_cell_h: f32) -> egui::Rect {
    let galley = painter.layout_no_wrap(
        ChromeIcon::Lock.glyph(),
        lock_font(logical_cell_h),
        egui::Color32::WHITE,
    );
    galley.rect.union(galley.mesh_bounds)
}

/// The cells the lock glyph's ink covers, rounded outward, relative to the
/// cell its paint origin is on: so the extent over-reports rather than
/// under-reports whatever the glyph's advance, height or overhang is.
///
/// `cell` is one cell's size in physical pixels; `ppp` converts the glyph's
/// logical size to physical.
#[must_use]
pub(super) fn lock_extent(
    painter: &egui::Painter,
    logical_cell_h: f32,
    cell: (f32, f32),
    ppp: f32,
) -> CursorBlockExtent {
    let ink = lock_ink(painter, logical_cell_h);
    let cells = |extent: f32, unit: f32| -> usize {
        if unit <= 0.0 || !extent.is_finite() {
            return 0;
        }
        (extent / unit)
            .max(0.0)
            .approx_as_by::<usize, RoundToPosInf>()
            .unwrap_or(0)
    };
    let cells_left = cells(-ink.min.x * ppp, cell.0);
    let rows_above = cells(-ink.min.y * ppp, cell.1);
    CursorBlockExtent {
        cells_left,
        rows_above,
        columns: (cells_left + cells(ink.max.x * ppp, cell.0)).max(1),
        rows: (rows_above + cells(ink.max.y * ppp, cell.1)).max(1),
    }
}

/// Paint the lock inside the cursor's drawn rectangle, whose top-left corner
/// is `quad_min` (logical pixels): the paint origin sits as many cells in from
/// that corner as the ink reaches left of and above it.
pub(super) fn paint_lock(
    ui: &egui::Ui,
    quad_min: egui::Pos2,
    logical_cell_h: f32,
    cell: (f32, f32),
    ppp: f32,
) {
    let extent = lock_extent(ui.painter(), logical_cell_h, cell, ppp);
    let origin = quad_min
        + egui::vec2(
            gl_count(extent.cells_left) * cell.0 / ppp,
            gl_count(extent.rows_above) * cell.1 / ppp,
        );
    // Tinted to the palette's warning colour rather than a hard-coded amber.
    ui.painter().text(
        origin,
        egui::Align2::LEFT_TOP,
        ChromeIcon::Lock.glyph(),
        lock_font(logical_cell_h),
        ui.visuals().warn_fg_color,
    );
}

/// A small cell count as `f32`.
fn gl_count(n: usize) -> f32 {
    n.approx_as::<f32>().unwrap_or(0.0)
}
