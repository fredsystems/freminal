// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Extra-cursor state and replies for the kitty multiple-cursors protocol
//! (`CSI > SHAPE ; TYPE:COORDS ... SP q`) on [`TerminalHandler`].
//!
//! [`MultiCursorState`] holds the extra cursors as a dense, row-major grid of
//! the screen's size, allocated on the first cursor set and freed when the last
//! one is removed. A coordinate group is applied as a slice fill over the rows
//! it covers, so a request costs the same order as one erase of the display and
//! never a per-cell insertion; the CSI length cap bounds how many groups one
//! request can carry.
//!
//! Coordinates are screen coordinates, 1-based on the wire, whatever the origin
//! mode and the margins are. A cell outside the screen is ignored and a
//! rectangle is clipped to its intersection with the screen. A main-cursor
//! target is resolved to a cell when the request is applied, so later cursor
//! movement does not move the extra.
//!
//! Scrolling and editing controls leave the extras alone. The erase-display
//! variants that remove the whole screen, a screen switch and a reset remove
//! them (a reset also returns the colour pair to unset).
//!
//! Reference: the kitty multiple-cursors protocol specification
//! (<https://sw.kovidgoyal.net/kitty/multiple-cursors-protocol/>).

use std::fmt::Write;

use freminal_common::buffer_states::multi_cursor::{
    CursorTarget, ExtraCursorColor, ExtraCursorColorTarget, ExtraCursorRun, ExtraCursorShape,
    MultiCursorAction, MultiCursorCommand, MultiCursorQuery,
};

use super::TerminalHandler;

/// The body of the support reply: the shapes, colours and queries understood.
const SUPPORT_REPLY: &str = ">1;2;3;29;30;40;100;101 q";

/// The extra cursors, their shared colour pair and a change counter.
#[derive(Debug, Clone)]
pub struct MultiCursorState {
    /// Row-major cells of `width * height`; empty while no extra is set.
    cells: Vec<Option<ExtraCursorShape>>,
    /// Number of `Some` cells.
    set_count: usize,
    /// Width of the grid in `cells`.
    width: usize,
    /// Height of the grid in `cells`.
    height: usize,
    /// Colour of the text under an extra cursor.
    text: ExtraCursorColor,
    /// Colour of the extra cursor itself.
    cursor: ExtraCursorColor,
    /// Bumped whenever a cell or a colour actually changes.
    generation: u64,
}

impl Default for MultiCursorState {
    fn default() -> Self {
        Self {
            cells: Vec::new(),
            set_count: 0,
            width: 0,
            height: 0,
            text: ExtraCursorColor::Unset,
            cursor: ExtraCursorColor::Unset,
            generation: 0,
        }
    }
}

/// Set every cell of `slice` to `value`; returns `(changed, were_set)`: how
/// many cells held something else, and how many held a cursor before.
fn fill_slice(
    slice: &mut [Option<ExtraCursorShape>],
    value: Option<ExtraCursorShape>,
) -> (usize, usize) {
    let mut changed = 0;
    let mut were_set = 0;
    for cell in slice.iter() {
        changed += usize::from(*cell != value);
        were_set += usize::from(cell.is_some());
    }
    if changed > 0 {
        slice.fill(value);
    }
    (changed, were_set)
}

impl MultiCursorState {
    /// How many cells hold an extra cursor.
    #[cfg(test)]
    const fn len(&self) -> usize {
        self.set_count
    }

    const fn bump(&mut self) {
        self.generation = self.generation.wrapping_add(1);
    }

    /// Make the grid match `(width, height)` before it is written to.
    fn fit(&mut self, size: (usize, usize)) {
        if self.cells.is_empty() {
            self.width = size.0;
            self.height = size.1;
        } else if (self.width, self.height) != size {
            self.refit(size);
        }
    }

    /// Set (`Some`) or clear (`None`) the inclusive 0-based rectangle.
    ///
    /// The caller has clipped it to the grid. Returns whether anything changed.
    fn fill_rect(
        &mut self,
        (top, left): (usize, usize),
        (bottom, right): (usize, usize),
        value: Option<ExtraCursorShape>,
    ) -> bool {
        if self.width == 0 || self.height == 0 {
            return false;
        }
        if self.cells.is_empty() {
            if value.is_none() {
                return false;
            }
            self.cells = vec![None; self.width.saturating_mul(self.height)];
        }
        let rows = bottom.saturating_sub(top).saturating_add(1);
        let mut changed_total = 0;
        let mut set_count = self.set_count;
        for row in self.cells.chunks_exact_mut(self.width).skip(top).take(rows) {
            let Some(span) = row.get_mut(left..=right) else {
                continue;
            };
            let (changed, were_set) = fill_slice(span, value);
            changed_total += changed;
            // Every cell counted as set is part of `set_count`, so it cannot
            // go below zero; saturate rather than wrap if that ever broke.
            debug_assert!(were_set <= set_count, "set_count undercounts the grid");
            set_count = set_count.saturating_sub(were_set);
            if value.is_some() {
                set_count += span.len();
            }
        }
        self.set_count = set_count;
        if self.set_count == 0 {
            self.cells = Vec::new();
        }
        if changed_total > 0 {
            self.bump();
        }
        changed_total > 0
    }

    /// Apply one shape request over a screen of `size`, with the main cursor
    /// at the 0-based `main` cell.
    pub fn apply_shape(
        &mut self,
        action: MultiCursorAction,
        targets: &[CursorTarget],
        main: (usize, usize),
        size: (usize, usize),
    ) {
        let (width, height) = size;
        if width == 0 || height == 0 {
            return;
        }
        self.fit(size);
        let value = match action {
            MultiCursorAction::Clear => None,
            MultiCursorAction::Set(shape) => Some(shape),
        };
        for target in targets {
            // 0-based inclusive (top, left, bottom, right), or nothing.
            let rect = match *target {
                CursorTarget::MainCursor => {
                    let (x, y) = (main.0.min(width - 1), main.1.min(height - 1));
                    Some((y, x, y, x))
                }
                CursorTarget::Point { row, col } => {
                    if row == 0 || col == 0 || row > height || col > width {
                        None
                    } else {
                        Some((row - 1, col - 1, row - 1, col - 1))
                    }
                }
                CursorTarget::Rect {
                    top,
                    left,
                    bottom,
                    right,
                } => {
                    let (top, left) = (top.max(1), left.max(1));
                    let (bottom, right) = (bottom.min(height), right.min(width));
                    if bottom < top || right < left {
                        None
                    } else {
                        Some((top - 1, left - 1, bottom - 1, right - 1))
                    }
                }
                CursorTarget::FullScreen => Some((0, 0, height - 1, width - 1)),
            };
            if let Some((top, left, bottom, right)) = rect {
                self.fill_rect((top, left), (bottom, right), value);
            }
        }
    }

    /// Set one colour of the shared pair, bumping the generation on a change.
    pub fn set_color(&mut self, which: ExtraCursorColorTarget, color: ExtraCursorColor) {
        let slot = match which {
            ExtraCursorColorTarget::Text => &mut self.text,
            ExtraCursorColorTarget::Cursor => &mut self.cursor,
        };
        if *slot != color {
            *slot = color;
            self.bump();
        }
    }

    /// Remove every extra cursor and keep the colour pair.
    pub fn clear_cells(&mut self) {
        if !self.cells.is_empty() {
            self.cells = Vec::new();
            self.set_count = 0;
            self.bump();
        }
    }

    /// Remove every extra cursor and return the colour pair to unset.
    pub fn reset(&mut self) {
        let had_colors =
            (self.text, self.cursor) != (ExtraCursorColor::Unset, ExtraCursorColor::Unset);
        self.clear_cells();
        if had_colors {
            self.text = ExtraCursorColor::Unset;
            self.cursor = ExtraCursorColor::Unset;
            self.bump();
        }
    }

    /// Fit the grid to a screen of `size`, keeping every cell still on it and
    /// dropping the rest.
    pub fn refit(&mut self, size: (usize, usize)) {
        let (width, height) = size;
        if self.cells.is_empty() {
            self.width = width;
            self.height = height;
            return;
        }
        if (self.width, self.height) == size {
            return;
        }
        let mut cells = vec![None; width.saturating_mul(height)];
        let mut set_count = 0;
        if width > 0 {
            let keep = self.width.min(width);
            for (new_row, old_row) in cells
                .chunks_exact_mut(width)
                .zip(self.cells.chunks_exact(self.width))
            {
                for (new, old) in new_row.iter_mut().zip(old_row.iter().take(keep)) {
                    *new = *old;
                    set_count += usize::from(old.is_some());
                }
            }
        }
        self.width = width;
        self.height = height;
        self.set_count = set_count;
        self.cells = if set_count == 0 { Vec::new() } else { cells };
        self.bump();
    }

    /// The colour pair: the text colour, then the cursor colour.
    #[must_use]
    pub const fn colors(&self) -> (ExtraCursorColor, ExtraCursorColor) {
        (self.text, self.cursor)
    }

    /// The change counter; it moves only when a cell or a colour changes.
    #[must_use]
    pub const fn generation(&self) -> u64 {
        self.generation
    }

    /// The extra cursors as horizontal runs of one shape, row by row and left
    /// to right.
    pub fn runs(&self) -> impl Iterator<Item = ExtraCursorRun> + '_ {
        Runs {
            state: self,
            index: 0,
        }
    }
}

/// Iterator over the runs of a [`MultiCursorState`].
struct Runs<'a> {
    state: &'a MultiCursorState,
    index: usize,
}

impl Iterator for Runs<'_> {
    type Item = ExtraCursorRun;

    fn next(&mut self) -> Option<ExtraCursorRun> {
        let state = self.state;
        let width = state.width;
        if width == 0 {
            return None;
        }
        let rest = state.cells.get(self.index..)?;
        let skipped = rest.iter().position(Option::is_some)?;
        let start = self.index + skipped;
        let shape = state.cells.get(start).copied().flatten()?;
        let row = start / width;
        let left = start % width;
        let row_end = (row + 1) * width;
        let mut end = start + 1;
        while end < row_end && state.cells.get(end).copied().flatten() == Some(shape) {
            end += 1;
        }
        self.index = end;
        Some(ExtraCursorRun {
            row,
            left,
            right: left + (end - start) - 1,
            shape,
        })
    }
}

/// The most bytes of the `CSI > 100 SP q` reply body (everything before the
/// closing ` q`).
///
/// A screen can hold one run per alternate cell, so an unbounded reply would be
/// megabytes the sender chose by painting a pattern; this is the order of the
/// CSI input cap. kitty has no such cap.
pub const MAX_MULTI_CURSOR_REPLY_BYTES: usize = 64 * 1024;

/// Whether every run made it into a reply body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReplyFit {
    /// All runs are in the body.
    Complete,
    /// The body stops before a run that would pass the cap; `groups` runs are
    /// in it.
    Truncated { groups: usize },
}

/// A `CSI > 100 SP q` reply body and whether it holds every run.
struct CursorsReply {
    body: String,
    fit: ReplyFit,
}

/// `> 100` then one `SHAPE:4:ROW:LEFT:ROW:RIGHT` group per run (1-based), at
/// most `max_bytes` long. Stops pulling runs from the iterator at the first
/// group that does not fit.
fn cursors_reply_body(
    runs: impl Iterator<Item = ExtraCursorRun>,
    max_bytes: usize,
) -> CursorsReply {
    let mut body = String::from(">100");
    let mut group = String::new();
    let mut groups = 0_usize;
    for run in runs {
        group.clear();
        let _ = write!(
            group,
            ";{}:4:{}:{}:{}:{}",
            run.shape.wire_value(),
            run.row.saturating_add(1),
            run.left.saturating_add(1),
            run.row.saturating_add(1),
            run.right.saturating_add(1)
        );
        if body.len().saturating_add(group.len()) > max_bytes {
            return CursorsReply {
                body,
                fit: ReplyFit::Truncated { groups },
            };
        }
        body.push_str(&group);
        groups = groups.saturating_add(1);
    }
    CursorsReply {
        body,
        fit: ReplyFit::Complete,
    }
}

/// The wire form of a colour of the pair in the `101` reply.
fn color_wire(color: ExtraCursorColor) -> String {
    match color {
        ExtraCursorColor::Unset => "0".to_owned(),
        ExtraCursorColor::Special => "1".to_owned(),
        ExtraCursorColor::Rgb(r, g, b) => format!("2:{r}:{g}:{b}"),
        ExtraCursorColor::Indexed(index) => format!("5:{index}"),
    }
}

impl TerminalHandler {
    /// Apply one multiple-cursors request: set or clear cells, set a colour,
    /// or answer a query.
    pub(super) fn handle_multi_cursor(&mut self, command: &MultiCursorCommand) {
        match command {
            MultiCursorCommand::SetShape { action, targets } => {
                let pos = self.buffer.cursor_screen_pos();
                let size = self.win_size();
                self.multi_cursor
                    .apply_shape(*action, targets, (pos.x, pos.y), size);
            }
            MultiCursorCommand::SetColor { which, color } => {
                self.multi_cursor.set_color(*which, *color);
            }
            MultiCursorCommand::Query(MultiCursorQuery::Support) => {
                self.write_csi_response(SUPPORT_REPLY);
            }
            MultiCursorCommand::Query(MultiCursorQuery::Cursors) => self.reply_multi_cursors(),
            MultiCursorCommand::Query(MultiCursorQuery::Colors) => {
                let (text, cursor) = self.multi_cursor.colors();
                self.write_csi_response(&format!(
                    ">101;30:{};40:{} q",
                    color_wire(text),
                    color_wire(cursor)
                ));
            }
        }
    }

    /// Answer `CSI > 100 SP q`: `> 100` then one `SHAPE:4:ROW:LEFT:ROW:RIGHT`
    /// group per run, 1-based, row-major.
    ///
    /// The body is capped at [`MAX_MULTI_CURSOR_REPLY_BYTES`]: groups are added
    /// whole until the next would pass it, so the reply stays one well-formed
    /// escape that ends in ` q` and keeps its place in the reply order (a
    /// reply that was dropped would let a following reply overtake it). A
    /// screen with more runs than fit gets the first ones in row-major order.
    fn reply_multi_cursors(&self) {
        let reply = cursors_reply_body(self.multi_cursor.runs(), MAX_MULTI_CURSOR_REPLY_BYTES);
        if let ReplyFit::Truncated { groups } = reply.fit {
            tracing::debug!(
                groups,
                cap_bytes = MAX_MULTI_CURSOR_REPLY_BYTES,
                "multiple-cursors query reply truncated at the byte cap"
            );
        }
        let mut body = reply.body;
        body.push_str(" q");
        self.write_csi_response(&body);
    }

    /// Remove every extra cursor, keeping the colour pair.
    pub(super) fn clear_multi_cursor_cells(&mut self) {
        self.multi_cursor.clear_cells();
    }

    /// Fit the extra cursors to the screen's current size after a resize,
    /// dropping those outside it.
    pub(super) fn refit_multi_cursor(&mut self) {
        let size = self.win_size();
        self.multi_cursor.refit(size);
    }

    /// The extra cursors' change counter: it moves only when a cursor or a
    /// colour of the shared pair changes.
    #[must_use]
    pub const fn multi_cursor_generation(&self) -> u64 {
        self.multi_cursor.generation()
    }

    /// The extra cursors as runs, row by row and left to right.
    #[must_use]
    pub fn multi_cursor_runs(&self) -> Box<[ExtraCursorRun]> {
        self.multi_cursor.runs().collect()
    }

    /// The extra cursors' colour pair: the text colour, then the cursor colour.
    #[must_use]
    pub const fn multi_cursor_colors(&self) -> (ExtraCursorColor, ExtraCursorColor) {
        self.multi_cursor.colors()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLOCK: Option<ExtraCursorShape> = Some(ExtraCursorShape::Block);

    fn set(
        state: &mut MultiCursorState,
        shape: ExtraCursorShape,
        targets: &[CursorTarget],
        size: (usize, usize),
    ) {
        state.apply_shape(MultiCursorAction::Set(shape), targets, (0, 0), size);
    }

    fn runs(state: &MultiCursorState) -> Vec<(usize, usize, usize, usize)> {
        state
            .runs()
            .map(|r| (r.row, r.left, r.right, r.shape.wire_value()))
            .collect()
    }

    #[test]
    fn point_sets_one_cell_and_ignores_outside() {
        let mut s = MultiCursorState::default();
        let targets = [
            CursorTarget::Point { row: 2, col: 3 },
            CursorTarget::Point { row: 0, col: 3 },
            CursorTarget::Point { row: 2, col: 0 },
            CursorTarget::Point { row: 5, col: 1 },
            CursorTarget::Point { row: 1, col: 11 },
        ];
        set(&mut s, ExtraCursorShape::Block, &targets, (10, 4));
        assert_eq!(runs(&s), vec![(1, 2, 2, 1)]);
        assert_eq!(s.len(), 1);
    }

    #[test]
    fn rect_is_clipped_and_zero_edges_are_one() {
        let mut s = MultiCursorState::default();
        let rect = CursorTarget::Rect {
            top: 0,
            left: 0,
            bottom: 2,
            right: 99,
        };
        set(&mut s, ExtraCursorShape::Beam, &[rect], (4, 3));
        assert_eq!(runs(&s), vec![(0, 0, 3, 2), (1, 0, 3, 2)]);
        assert_eq!(s.len(), 8);
    }

    #[test]
    fn inverted_rect_is_empty() {
        let mut s = MultiCursorState::default();
        let rect = CursorTarget::Rect {
            top: 3,
            left: 1,
            bottom: 2,
            right: 4,
        };
        set(&mut s, ExtraCursorShape::Block, &[rect], (4, 4));
        assert_eq!(s.len(), 0);
        assert_eq!(s.generation(), 0);
    }

    #[test]
    fn full_screen_sets_and_clear_frees_the_grid() {
        let mut s = MultiCursorState::default();
        set(
            &mut s,
            ExtraCursorShape::Underline,
            &[CursorTarget::FullScreen],
            (5, 2),
        );
        assert_eq!(s.len(), 10);
        s.apply_shape(
            MultiCursorAction::Clear,
            &[CursorTarget::FullScreen],
            (0, 0),
            (5, 2),
        );
        assert_eq!(s.len(), 0);
        assert_eq!(s.cells.capacity(), 0);
    }

    #[test]
    fn main_cursor_is_captured_and_clamped() {
        let mut s = MultiCursorState::default();
        s.apply_shape(
            MultiCursorAction::Set(ExtraCursorShape::Block),
            &[CursorTarget::MainCursor],
            (40, 40),
            (10, 4),
        );
        assert_eq!(runs(&s), vec![(3, 9, 9, 1)]);
    }

    #[test]
    fn generation_moves_only_on_change() {
        let mut s = MultiCursorState::default();
        let size = (4, 4);
        let pt = [CursorTarget::Point { row: 1, col: 1 }];
        set(&mut s, ExtraCursorShape::Block, &pt, size);
        let g = s.generation();
        assert_eq!(g, 1);
        set(&mut s, ExtraCursorShape::Block, &pt, size);
        assert_eq!(s.generation(), g, "same shape again");
        set(&mut s, ExtraCursorShape::Beam, &pt, size);
        assert_eq!(s.generation(), g + 1, "different shape");
        s.apply_shape(
            MultiCursorAction::Clear,
            &[CursorTarget::Point { row: 4, col: 4 }],
            (0, 0),
            size,
        );
        assert_eq!(s.generation(), g + 1, "clearing an empty cell");
        s.set_color(ExtraCursorColorTarget::Cursor, ExtraCursorColor::Special);
        assert_eq!(s.generation(), g + 2);
        s.set_color(ExtraCursorColorTarget::Cursor, ExtraCursorColor::Special);
        assert_eq!(s.generation(), g + 2, "same colour again");
        s.clear_cells();
        assert_eq!(s.generation(), g + 3);
        s.clear_cells();
        assert_eq!(s.generation(), g + 3, "nothing to clear");
    }

    #[test]
    fn reset_clears_cells_and_colors_but_clear_cells_keeps_colors() {
        let mut s = MultiCursorState::default();
        set(
            &mut s,
            ExtraCursorShape::Block,
            &[CursorTarget::FullScreen],
            (3, 3),
        );
        s.set_color(ExtraCursorColorTarget::Text, ExtraCursorColor::Indexed(7));
        s.clear_cells();
        assert_eq!(s.colors().0, ExtraCursorColor::Indexed(7));
        s.reset();
        assert_eq!(
            s.colors(),
            (ExtraCursorColor::Unset, ExtraCursorColor::Unset)
        );
    }

    #[test]
    fn refit_keeps_cells_on_the_new_screen_and_drops_the_rest() {
        let mut s = MultiCursorState::default();
        let targets = [
            CursorTarget::Point { row: 1, col: 1 },
            CursorTarget::Point { row: 1, col: 8 },
            CursorTarget::Point { row: 4, col: 2 },
        ];
        set(&mut s, ExtraCursorShape::Block, &targets, (10, 5));
        let g = s.generation();
        s.refit((5, 3));
        assert_eq!(runs(&s), vec![(0, 0, 0, 1)]);
        assert_eq!(s.len(), 1);
        assert!(s.generation() > g);
        s.refit((20, 10));
        assert_eq!(runs(&s), vec![(0, 0, 0, 1)]);
        s.refit((2, 2));
        s.apply_shape(
            MultiCursorAction::Clear,
            &[CursorTarget::FullScreen],
            (0, 0),
            (2, 2),
        );
        s.refit((9, 9));
        assert_eq!(s.cells.capacity(), 0);
    }

    #[test]
    fn refit_to_a_screen_holding_none_frees_the_grid() {
        let mut s = MultiCursorState::default();
        set(
            &mut s,
            ExtraCursorShape::Block,
            &[CursorTarget::Point { row: 3, col: 3 }],
            (5, 5),
        );
        s.refit((2, 2));
        assert_eq!(s.cells.capacity(), 0);
        assert_eq!(s.len(), 0);
    }

    #[test]
    fn apply_refits_a_stale_grid_first() {
        let mut s = MultiCursorState::default();
        set(
            &mut s,
            ExtraCursorShape::Block,
            &[CursorTarget::Point { row: 1, col: 1 }],
            (4, 4),
        );
        set(
            &mut s,
            ExtraCursorShape::Beam,
            &[CursorTarget::Point { row: 2, col: 2 }],
            (3, 3),
        );
        assert_eq!(runs(&s), vec![(0, 0, 0, 1), (1, 1, 1, 2)]);
    }

    #[test]
    fn runs_split_at_shape_changes_and_row_ends() {
        let mut s = MultiCursorState::default();
        let size = (4, 2);
        set(
            &mut s,
            ExtraCursorShape::Block,
            &[CursorTarget::FullScreen],
            size,
        );
        set(
            &mut s,
            ExtraCursorShape::FollowMain,
            &[CursorTarget::Point { row: 1, col: 2 }],
            size,
        );
        assert_eq!(
            runs(&s),
            vec![(0, 0, 0, 1), (0, 1, 1, 29), (0, 2, 3, 1), (1, 0, 3, 1)]
        );
    }

    #[test]
    fn zero_sized_screen_is_ignored() {
        let mut s = MultiCursorState::default();
        set(
            &mut s,
            ExtraCursorShape::Block,
            &[CursorTarget::FullScreen],
            (0, 5),
        );
        assert_eq!(s.len(), 0);
        assert_eq!(s.runs().count(), 0);
    }

    #[test]
    fn color_wire_forms() {
        assert_eq!(color_wire(ExtraCursorColor::Unset), "0");
        assert_eq!(color_wire(ExtraCursorColor::Special), "1");
        assert_eq!(color_wire(ExtraCursorColor::Rgb(1, 2, 3)), "2:1:2:3");
        assert_eq!(color_wire(ExtraCursorColor::Indexed(9)), "5:9");
    }

    #[test]
    fn fill_slice_counts_changes() {
        let mut cells = [BLOCK, None, None];
        assert_eq!(fill_slice(&mut cells, BLOCK), (2, 1));
        assert_eq!(cells, [BLOCK; 3]);
        assert_eq!(fill_slice(&mut cells, BLOCK), (0, 3));
    }

    /// `count` one-cell block runs on row 0, columns 0, 1, 2, ... (each group
    /// is `;1:4:1:C:1:C`, 12 bytes while `C` has one digit).
    fn one_cell_runs(count: usize) -> impl Iterator<Item = ExtraCursorRun> {
        (0..count).map(|i| ExtraCursorRun {
            row: 0,
            left: i,
            right: i,
            shape: ExtraCursorShape::Block,
        })
    }

    /// Bytes of the body for `count` single-digit runs: `>100` plus a 12-byte
    /// group each.
    const fn body_len(count: usize) -> usize {
        4 + 12 * count
    }

    #[test]
    fn a_reply_that_fits_exactly_at_the_cap_is_complete() {
        let reply = cursors_reply_body(one_cell_runs(3), body_len(3));
        assert_eq!(reply.fit, ReplyFit::Complete);
        assert_eq!(reply.body.len(), body_len(3));
        assert_eq!(reply.body, ">100;1:4:1:1:1:1;1:4:1:2:1:2;1:4:1:3:1:3");
    }

    #[test]
    fn one_group_past_the_cap_is_cut_at_a_group_boundary() {
        let reply = cursors_reply_body(one_cell_runs(4), body_len(3));
        assert_eq!(reply.fit, ReplyFit::Truncated { groups: 3 });
        assert_eq!(reply.body, ">100;1:4:1:1:1:1;1:4:1:2:1:2;1:4:1:3:1:3");
    }

    #[test]
    fn the_run_iterator_is_not_drained_past_the_cap() {
        let mut pulled = 0_usize;
        let runs = one_cell_runs(1_000_000).inspect(|_| pulled += 1);
        let reply = cursors_reply_body(runs, body_len(3));
        assert_eq!(reply.fit, ReplyFit::Truncated { groups: 3 });
        assert_eq!(pulled, 4, "three kept and the one that did not fit");
    }

    #[test]
    fn a_reply_with_no_runs_is_just_the_header() {
        let reply = cursors_reply_body(std::iter::empty(), MAX_MULTI_CURSOR_REPLY_BYTES);
        assert_eq!(
            (reply.body.as_str(), reply.fit),
            (">100", ReplyFit::Complete)
        );
    }
}
