// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Which cell of the screen each tag is drawn at.

use conv2::ValueFrom;
use freminal_terminal_emulator::{hints::HintTarget, snapshot::TerminalSnapshot};

use super::{HintStage, HintTag, HintsState};
use crate::gui::terminal::widget::FoldLayout;

/// A cell of the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ScreenCell {
    /// The column, in cells of normal width.
    pub(super) column: usize,
    /// The row, from the top of the screen.
    pub(super) row: usize,
}

/// Where the first row of `target` that is on the screen starts: not folded
/// away, and not scrolled off.
pub(super) fn first_cell_on_screen(
    target: &HintTarget,
    snapshot: &TerminalSnapshot,
    layout: &FoldLayout,
) -> Option<ScreenCell> {
    let top = snapshot.row_number_at(layout.flat_window_start);
    target.cells.iter().find_map(|cells| {
        let in_window = cells.row.rows_after(top)?;
        let screen = layout.snapshot_to_screen(i64::value_from(in_window).ok()?)?;
        let row = usize::value_from(screen)
            .ok()
            .filter(|row| *row < snapshot.term_height)?;
        let double = snapshot
            .visible_line_widths
            .get(in_window)
            .is_some_and(|width| width.is_double_width());
        let column = cells.columns.start * if double { 2 } else { 1 };
        Some(ScreenCell { column, row })
    })
}

/// The tags to draw and where. Once a first letter is typed, only those that
/// start with it; while an address is being confirmed, none.
pub(super) fn labels(
    state: &HintsState,
    snapshot: &TerminalSnapshot,
    layout: &FoldLayout,
) -> Vec<(HintTag, ScreenCell)> {
    if matches!(state.stage(), HintStage::Confirming(_)) {
        return Vec::new();
    }
    state
        .tagged()
        .iter()
        .filter(|tagged| {
            state
                .typed()
                .is_none_or(|letter| tagged.tag.first() == letter)
        })
        .filter_map(|tagged| {
            first_cell_on_screen(&tagged.target, snapshot, layout).map(|cell| (tagged.tag, cell))
        })
        .collect()
}
