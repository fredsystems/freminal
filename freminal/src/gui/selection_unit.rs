// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The unit under a double or triple click: its extent inside the snapshot
//! window, and widening it with the answer to a request when it reaches past.
//!
//! A *unit* is a word (double click) or a logical line (triple click), and
//! both continue over soft wraps. A *logical line* is a run of rows joined by
//! soft wraps. xterm (`button.c`, `ComputeSelect` for `Select_LINE` and
//! `Select_WORD`: `LineTstWrapped`, `isPrevWrapped`) and kitty (`screen.c`:
//! `continue_line_upwards`, `continue_line_downwards`, and the word siblings)
//! select all of it. The snapshot carries each window row's join
//! ([`TerminalSnapshot::row_joins`]) and the join of the row after the window
//! ([`TerminalSnapshot::join_below_window`]), which is enough to find the
//! unit's rows inside the window and to tell when it continues past it. The
//! GUI never reads the buffer: when the unit reaches past the window it asks
//! the PTY thread for the whole extent
//! ([`InputEvent::ResolveSelectionUnit`]) and widens the selection when the
//! answer arrives in a later snapshot ([`apply_resolved_unit`]).
//!
//! The start of a line is column 0 of its first row, so indentation is kept
//! (xterm: `cutToBeginningOfLine`). The end of a line is freminal's own rule,
//! built on kitty's per-row trim in `screen_selection_range_for_line_`: the
//! last non-blank cell of the whole line, found by scanning its rows backward,
//! so a trailing blank is not selected and the copy carries no newline. (Kitty
//! itself ends at the last row's last non-blank cell, or at column 0 of a
//! blank last row.) A line with no non-blank cell selects only column 0 of its
//! first row.
//!
//! A word continues over a wrap when both cells at the wrap are word
//! characters. A wide glyph that did not fit at the end of a row leaves its
//! last column unused; the word continues past it as xterm does (it stops at
//! `LastTextCol`, the last column holding text), where kitty tests the
//! physical last column and stops.
//!
//! Whether the unit holds any text ([`UnitText`]) decides what a release does
//! with it: a unit that holds text stays selected even when it is one cell (a
//! one-letter word, a lone delimiter, a line of one character), and a unit
//! that holds none collapses like an empty click.

use crossbeam_channel::Sender;
use freminal_terminal_emulator::{
    MappedCell, ReflowSince, RowJoin, UnitCell, UnitText,
    io::{InputEvent, SelectionUnitKind, UnitRequestId, UnitRequestSlot},
    snapshot::{ResolvedSelectionUnit, TerminalSnapshot, UnitResolution},
};

use freminal_common::buffer_states::{
    tchar::TChar,
    word_characters::WordScan,
    wrap_gap::{WrappedHead, wrap_gap_joins},
};

use crate::gui::terminal::primary_selection::{PrimarySelectionPolicy, publish_settled_selection};
use crate::gui::view_state::{
    EdgeState, EdgeWidening, LogicalCell, PrimaryOffer, SelectionState, SelectionUnit, UnitSide,
    ViewState, collect_row_cells_at,
};

/// The cells of window row `row` of `snap`, found through the snapshot's row
/// offsets so the cost is the row's own length.
fn row_cells(snap: &TerminalSnapshot, row: usize) -> Vec<(usize, usize, TChar)> {
    collect_row_cells_at(
        &snap.visible_chars,
        &snap.visible_widths,
        &snap.row_offsets,
        row,
    )
}

/// Whether `cells[index]`, a cell of one window row, is a word character
/// under the rule the snapshot carries, in the direction `scan`. The same
/// decision `Buffer::resolve_word_around` makes, `://` look-ahead included.
fn is_word_cell(
    snap: &TerminalSnapshot,
    cells: &[(usize, usize, TChar)],
    index: usize,
    scan: WordScan,
) -> bool {
    snap.word_characters
        .is_word_at(cells, index, |cell| cell.2, scan, &snap.clusters)
}

/// The first and last indexes of the run of word cells around `hit`: the
/// cells to its left are decided as a backward scan, those to its right as a
/// forward scan.
fn word_bounds(
    snap: &TerminalSnapshot,
    cells: &[(usize, usize, TChar)],
    hit: usize,
) -> (usize, usize) {
    let mut lo = hit;
    while lo > 0 && is_word_cell(snap, cells, lo - 1, WordScan::Backward) {
        lo -= 1;
    }
    let mut hi = hit;
    while hi + 1 < cells.len() && is_word_cell(snap, cells, hi + 1, WordScan::Forward) {
        hi += 1;
    }
    (lo, hi)
}

/// Whether a word continues from window row `upper` onto the row that
/// soft-wraps from it, given the last column its last cell reaches and the
/// width of the lower row's first cell.
///
/// The buffer's whole-word resolution applies the same rule (see
/// `Buffer::resolve_word_around`): a row only wraps once it is full, so the
/// last cell reaches the wrap column (the terminal's width, halved on a
/// double-width row). A gap smaller than the lower row's first cell needs is
/// the room that glyph or block did not fit in before it moved whole. A wider
/// gap is left when that head is overwritten by something narrower or erased;
/// a copy of the text pads it with blanks, so the word stops there.
fn wraps_over_gap(
    snap: &TerminalSnapshot,
    upper: usize,
    upper_end: usize,
    lower_first: (usize, TChar),
) -> bool {
    let wrap_width = match snap.visible_line_widths.get(upper) {
        Some(width) if width.is_double_width() => (snap.term_width / 2).max(1),
        _ => snap.term_width,
    };
    wrap_gap_joins(
        wrap_width.saturating_sub(upper_end.saturating_add(1)),
        wrapped_head(lower_first),
    )
}

/// What the lower row's first cell, `(width, text)`, is as the head of a wrap.
///
/// The snapshot carries a block's top row as its text over the block's whole
/// width and every lower row of it as a space over the same width, so an entry
/// two or more columns wide with text is a wide glyph or a block's top-left
/// cell, and a blank one is a lower row of a tall block.
const fn wrapped_head((width, text): (usize, TChar)) -> WrappedHead {
    if text.is_selection_blank() {
        WrappedHead::Ordinary
    } else if width == 2 {
        WrappedHead::WideGlyph
    } else if width > 2 {
        WrappedHead::BlockOrigin { columns: width }
    } else {
        WrappedHead::Ordinary
    }
}

/// How a unit found inside the snapshot window relates to the window's edges.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowReach {
    /// The unit starts and ends inside the window.
    Within,
    /// The unit continues above the window's first row.
    PastTop,
    /// The unit continues below the window's last row.
    PastBottom,
    /// The unit continues both above and below the window.
    PastBoth,
}

/// What a cell that is not a word character holds.
const fn text_of_cell(cell: TChar) -> UnitText {
    if cell.is_selection_blank() {
        UnitText::Blank
    } else {
        UnitText::Present
    }
}

impl WindowReach {
    /// The reach of a unit that continues above the window, below it, both or
    /// neither.
    const fn from_edges(above: bool, below: bool) -> Self {
        match (above, below) {
            (false, false) => Self::Within,
            (true, false) => Self::PastTop,
            (false, true) => Self::PastBottom,
            (true, true) => Self::PastBoth,
        }
    }

    /// Whether the unit continues above the window.
    #[must_use]
    pub const fn reaches_above(self) -> bool {
        matches!(self, Self::PastTop | Self::PastBoth)
    }

    /// Whether the unit continues below the window.
    #[must_use]
    pub const fn reaches_below(self) -> bool {
        matches!(self, Self::PastBottom | Self::PastBoth)
    }

    /// Whether the unit continues past the window on `side` of a unit: above
    /// for [`UnitSide::Before`], below for [`UnitSide::After`].
    #[must_use]
    pub const fn reaches_on(self, side: UnitSide) -> bool {
        match side {
            UnitSide::Before => self.reaches_above(),
            UnitSide::After => self.reaches_below(),
        }
    }

    /// Whether the unit reaches past the window on either side.
    #[must_use]
    pub const fn reaches_past(self) -> bool {
        !matches!(self, Self::Within)
    }
}

/// The part of a unit (a logical line or a word) the snapshot window holds.
///
/// Rows are indices into the snapshot's flattened window (the same index
/// `visible_chars` and `row_joins` use), not buffer rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowUnit {
    /// The unit's first row inside the window.
    first_row: usize,
    /// The column of the unit's first cell: 0 for a line.
    first_col: usize,
    /// The row of the unit's last cell.
    end_row: usize,
    /// The last column of the unit's last cell (a wide glyph's right half).
    end_col: usize,
    /// The window row and column of a cell the PTY thread can be asked about
    /// to resolve the whole unit.
    probe: (usize, usize),
    /// Whether the unit continues past the window.
    reach: WindowReach,
    /// Whether the part of the unit inside the window holds text.
    text: UnitText,
}

/// What a request for a unit that reaches past the window asks about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnitAsk {
    /// A line or a word.
    pub kind: SelectionUnitKind,
    /// The cell the unit is resolved around.
    pub cell: LogicalCell,
}

/// A drag's moving edge that needs the part of a unit outside the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EdgeAsk {
    /// The side of the clicked unit the edge is on.
    pub side: UnitSide,
    /// What to ask the PTY thread for.
    pub ask: UnitAsk,
    /// The unit's edge cell inside the window on `side`: the same for every
    /// row of the unit, so it names the unit however the pointer moves over it.
    pub key: LogicalCell,
}

impl WindowUnit {
    /// The extent of the word holding the cell at display column `col` of
    /// snapshot row `snap_row`, continued over soft wraps.
    ///
    /// A word is a run of cells that are word characters under the snapshot's
    /// rule ([`TerminalSnapshot::word_characters`]: letters and numbers, the
    /// configured set, a `:` that begins `://`), as the emulator's whole-word
    /// resolution (`Buffer::resolve_word_around`) finds it. The clicked cell,
    /// the cells to its left and the rows above are decided by the main set;
    /// the cells to its right and the rows below by the forward set when one
    /// is configured. The word continues into the next row when the rows are
    /// joined and the upper row's last cell and the lower row's first cell are both word
    /// characters, and past a row only when it spans all of it (xterm
    /// `Select_WORD`, kitty `continue_word_upwards_scrollback`). A click
    /// beyond the row's content takes its last cell, a non-word cell selects
    /// just its own span, and neither is continued.
    #[must_use]
    pub fn word_around(snap: &TerminalSnapshot, snap_row: usize, col: usize) -> Self {
        let cells_of = |row: usize| row_cells(snap, row);
        let single = |first: usize, last: usize, text: UnitText| Self {
            first_row: snap_row,
            first_col: first,
            end_row: snap_row,
            end_col: last,
            probe: (snap_row, first),
            reach: WindowReach::Within,
            text,
        };
        let cells = cells_of(snap_row);
        if cells.is_empty() {
            return single(col, col, UnitText::Blank);
        }
        let span = |&(start, width, _): &(usize, usize, TChar)| (start, start + width - 1);
        let hit = cells
            .iter()
            .position(|&(start, width, _)| col >= start && col < start + width)
            .unwrap_or(cells.len() - 1);
        if !is_word_cell(snap, &cells, hit, WordScan::Backward) {
            let (first, last) = span(&cells[hit]);
            return single(first, last, text_of_cell(cells[hit].2));
        }
        let (lo, hi) = word_bounds(snap, &cells, hit);
        let continues = |row: usize| snap.row_joins.get(row) == Some(&RowJoin::ContinueLogicalLine);
        let window_rows = snap.row_joins.len();

        let (mut first_row, mut first_col) = (snap_row, cells[lo].0);
        let mut lower_first = (cells[0].1, cells[0].2);
        let mut at_edge = lo == 0;
        let mut row = snap_row;
        let mut above = false;
        while at_edge && continues(row) {
            if row == 0 {
                // The window's first row continues something. Usually that is
                // a row above the window; it can also be the oldest retained
                // row of a line whose head was evicted, or a row of the
                // alternate screen, where nothing is above. The request is
                // expected then, and its answer equals what is shown.
                above = true;
                break;
            }
            let prev = cells_of(row - 1);
            let Some(&(last_start, last_width, _)) = prev.last() else {
                break;
            };
            if !is_word_cell(snap, &prev, prev.len() - 1, WordScan::Backward) {
                break;
            }
            if !wraps_over_gap(snap, row - 1, last_start + last_width - 1, lower_first) {
                break;
            }
            let boundary =
                (0..prev.len()).rfind(|&i| !is_word_cell(snap, &prev, i, WordScan::Backward));
            lower_first = (prev[0].1, prev[0].2);
            first_row = row - 1;
            first_col = prev[boundary.map_or(0, |b| b + 1)].0;
            at_edge = boundary.is_none();
            row -= 1;
        }

        let (mut end_row, mut end_col) = (snap_row, span(&cells[hi]).1);
        let mut at_edge = hi + 1 == cells.len();
        let mut row = snap_row;
        let mut below = false;
        while at_edge {
            if row + 1 >= window_rows {
                below = window_rows > 0
                    && row == window_rows - 1
                    && snap.join_below_window == RowJoin::ContinueLogicalLine;
                break;
            }
            if !continues(row + 1) {
                break;
            }
            let next = cells_of(row + 1);
            let Some(&(_, first_width, first_text)) = next.first() else {
                break;
            };
            if !is_word_cell(snap, &next, 0, WordScan::Forward) {
                break;
            }
            if !wraps_over_gap(snap, row, end_col, (first_width, first_text)) {
                break;
            }
            let stop = (0..next.len()).find(|&i| !is_word_cell(snap, &next, i, WordScan::Forward));
            end_row = row + 1;
            end_col = span(&next[stop.map_or(next.len() - 1, |s| s - 1)]).1;
            at_edge = stop.is_none();
            row += 1;
        }

        Self {
            first_row,
            first_col,
            end_row,
            end_col,
            probe: (snap_row, cells[hit].0),
            reach: WindowReach::from_edges(above, below),
            text: UnitText::Present,
        }
    }

    /// The extent of the logical line holding snapshot row `snap_row`.
    ///
    /// Walks up while a row continues the one above it and down while the
    /// next row continues this one, over `row_joins`. A snapshot with no
    /// joins (or a row beyond them) holds a line of one row.
    #[must_use]
    pub fn line_around(snap: &TerminalSnapshot, snap_row: usize) -> Self {
        let continues = |row: usize| snap.row_joins.get(row) == Some(&RowJoin::ContinueLogicalLine);

        let mut first_row = snap_row;
        while first_row > 0 && continues(first_row) {
            first_row -= 1;
        }
        let mut last_row = snap_row;
        while continues(last_row.saturating_add(1)) {
            last_row += 1;
        }

        let window_rows = snap.row_joins.len();
        let above = first_row == 0 && continues(0);
        let below = window_rows > 0
            && last_row == window_rows - 1
            && snap.join_below_window == RowJoin::ContinueLogicalLine;
        let reach = match (above, below) {
            (false, false) => WindowReach::Within,
            (true, false) => WindowReach::PastTop,
            (false, true) => WindowReach::PastBottom,
            (true, true) => WindowReach::PastBoth,
        };

        // The last non-blank cell, scanning from the last row backward.
        let last_text = (first_row..=last_row).rev().find_map(|row| {
            row_cells(snap, row)
                .into_iter()
                .rev()
                .find(|&(_, _, c)| !c.is_selection_blank())
                .map(|(start, span, _)| (row, start + span.saturating_sub(1)))
        });
        let (end_row, end_col) = last_text.unwrap_or((first_row, 0));

        Self {
            first_row,
            first_col: 0,
            end_row,
            end_col,
            probe: (snap_row, 0),
            reach,
            text: if last_text.is_some() {
                UnitText::Present
            } else {
                UnitText::Blank
            },
        }
    }

    /// What to ask the PTY thread to resolve this unit as `kind`.
    #[must_use]
    pub fn ask(
        &self,
        snap: &TerminalSnapshot,
        window_start: usize,
        kind: SelectionUnitKind,
    ) -> UnitAsk {
        UnitAsk {
            kind,
            cell: LogicalCell {
                col: self.probe.1,
                row: snap.row_number_at(window_start.saturating_add(self.probe.0)),
            },
        }
    }

    /// Whether the unit continues past the window, and on which side.
    #[must_use]
    pub const fn reach(&self) -> WindowReach {
        self.reach
    }

    /// The unit's first and last selected cells as stable row numbers.
    ///
    /// `window_start` is the buffer index of the snapshot window's first
    /// (flattened) row, the base `visible_chars` row 0 is numbered from.
    #[must_use]
    pub fn cells(
        &self,
        snap: &TerminalSnapshot,
        window_start: usize,
    ) -> (LogicalCell, LogicalCell) {
        let row = |index: usize| snap.row_number_at(window_start.saturating_add(index));
        (
            LogicalCell {
                col: self.first_col,
                row: row(self.first_row),
            },
            LogicalCell {
                col: self.end_col,
                row: row(self.end_row),
            },
        )
    }

    /// The unit's edge on `side` of a unit: its first cell for
    /// [`UnitSide::Before`], its last for [`UnitSide::After`].
    #[must_use]
    pub fn edge(
        &self,
        snap: &TerminalSnapshot,
        window_start: usize,
        side: UnitSide,
    ) -> LogicalCell {
        let (first, last) = self.cells(snap, window_start);
        match side {
            UnitSide::Before => first,
            UnitSide::After => last,
        }
    }

    /// The part of the unit inside the window as a selection unit.
    #[must_use]
    pub fn unit(&self, snap: &TerminalSnapshot, window_start: usize) -> SelectionUnit {
        let (start, end) = self.cells(snap, window_start);
        SelectionUnit {
            start,
            end,
            text: self.text,
        }
    }

    /// What a drag whose moving edge is on `side` asks for: the unit around
    /// the pointer, named by its edge cell inside the window on that side.
    #[must_use]
    pub fn edge_ask(
        &self,
        snap: &TerminalSnapshot,
        window_start: usize,
        side: UnitSide,
        kind: SelectionUnitKind,
    ) -> EdgeAsk {
        EdgeAsk {
            side,
            ask: self.ask(snap, window_start, kind),
            key: self.edge(snap, window_start, side),
        }
    }
}

/// Ask the PTY thread for the whole unit of `ask` and return the id the
/// answer will carry, or `None` when the channel is closed (the pane is going
/// away and nothing will answer).
///
/// The cell is numbered in `snap`'s reflow generation.
pub fn request_unit(
    view_state: &mut ViewState,
    snap: &TerminalSnapshot,
    input_tx: &Sender<InputEvent>,
    ask: UnitAsk,
    slot: UnitRequestSlot,
) -> Option<UnitRequestId> {
    let request = view_state.issue_unit_request();
    input_tx
        .send(InputEvent::ResolveSelectionUnit {
            request,
            slot,
            kind: ask.kind,
            row: ask.cell.row,
            col: ask.cell.col,
            reflow: snap.reflow_latest,
        })
        .ok()
        .map(|()| request)
}

/// Keep the widening of a drag's moving edge in step with a drag that just
/// moved it.
///
/// When the pointer's unit reaches past the window on `widen`'s side, the edge
/// set by the drag is only the part inside the window. A move that stays on
/// the unit and side already asked for needs nothing new, whichever of the
/// unit's rows the pointer is on: the answer is awaited, or is already known
/// and the edge is put back where it resolved, or it was answered with
/// nothing and the edge keeps what the window shows. Any other unit or side
/// asks for the rest of the unit around the cell under the pointer; the newer
/// moving-edge request replaces the older one, and the request that widens the
/// clicked unit is not touched. When the edge needs nothing, the widening is
/// forgotten, so the answer to a unit the pointer left cannot drag the edge
/// back there.
pub fn track_edge_request(
    view_state: &mut ViewState,
    snap: &TerminalSnapshot,
    input_tx: &Sender<InputEvent>,
    widen: Option<EdgeAsk>,
) {
    let Some(EdgeAsk { side, ask, key }) = widen else {
        view_state.selection.edge_widening = None;
        return;
    };
    if let Some(held) = view_state.selection.edge_widening
        && (held.side, held.kind, held.key, held.reflow)
            == (side, ask.kind, key, snap.reflow_latest)
    {
        if let EdgeState::Resolved(edge) = held.state {
            view_state.selection.end = Some(edge);
        }
        return;
    }
    view_state.selection.edge_widening =
        request_unit(view_state, snap, input_tx, ask, UnitRequestSlot::MovingEdge).map(|request| {
            EdgeWidening {
                key,
                kind: ask.kind,
                side,
                reflow: snap.reflow_latest,
                state: EdgeState::Pending(request),
            }
        });
}

/// Carry `cell` from the generation `from` to the snapshot's.
fn follow_to_snapshot(
    snap: &TerminalSnapshot,
    from: UnitCell,
    stages: &ReflowSince<'_>,
) -> Option<LogicalCell> {
    let (row, col) = match stages {
        ReflowSince::Current => (from.row, from.col),
        ReflowSince::Stages(stages) => {
            stages
                .iter()
                .try_fold((from.row, from.col), |(row, col), stage| {
                    match stage.follow_cell(row, col) {
                        MappedCell::At(row, col) => Some((row, col)),
                        MappedCell::Gone => None,
                    }
                })?
        }
        ReflowSince::Gap => return None,
    };
    Some(LogicalCell {
        col: col.min(snap.term_width.saturating_sub(1)),
        row,
    })
}

/// The extent `answer` found, in the snapshot's reflow generation, with
/// whether it holds text, or `None` when it found nothing or a reflow dropped
/// its rows.
fn resolved_extent(
    snap: &TerminalSnapshot,
    answer: &ResolvedSelectionUnit,
) -> Option<(LogicalCell, LogicalCell, UnitText)> {
    let UnitResolution::Resolved(extent) = answer.resolution else {
        return None;
    };
    let stages = snap.reflow_since(answer.reflow);
    Some((
        follow_to_snapshot(snap, extent.start, &stages)?,
        follow_to_snapshot(snap, extent.end, &stages)?,
        extent.text,
    ))
}

/// Collapse a settled selection that holds no more than an empty click does:
/// one cell that is not a unit holding text.
fn collapse_if_empty(selection: &mut SelectionState) {
    if !selection.is_selecting && selection.anchor.is_some() && !selection.has_selection() {
        selection.clear();
    }
}

/// Set the selection's endpoints from the clicked unit and the moving edge, as
/// a drag over them sets them, whichever answer arrived last.
///
/// The selection always covers the whole clicked unit; the anchor is the
/// clicked unit's edge away from the pointer and the moving end is the far
/// side of the pointer's unit, so an answer for either unit only changes the
/// input here and the result does not depend on the order they arrive in. The
/// moving edge is the one its answer resolved, or the end the drag set from
/// the window while it is unanswered. The side is the edge's when a request
/// for it was made, otherwise where the end sits against the unit (`shown`,
/// the unit as the window showed it, counts as part of the unit). A pointer
/// unit that overlaps the clicked unit yields the union with it.
fn fit_endpoints_to_units(selection: &mut SelectionState, shown: Option<SelectionUnit>) {
    let (Some(unit), Some(_), Some(end)) = (selection.unit, selection.anchor, selection.end) else {
        return;
    };
    let moving = match selection.edge_widening {
        Some(EdgeWidening {
            state: EdgeState::Resolved(edge),
            ..
        }) => edge,
        _ => end,
    };
    let at = |cell: LogicalCell| (cell.row, cell.col);
    let on = |lo: LogicalCell, hi: LogicalCell| at(lo) <= at(moving) && at(moving) <= at(hi);
    let side = match selection.edge_widening {
        Some(widening) => Some(widening.side),
        None if on(unit.start, unit.end)
            || shown.is_some_and(|shown| on(shown.start, shown.end)) =>
        {
            None
        }
        None if at(moving) < at(unit.start) => Some(UnitSide::Before),
        None => Some(UnitSide::After),
    };
    match side {
        Some(UnitSide::Before) => {
            selection.anchor = Some(unit.end);
            selection.end = Some(if at(moving) < at(unit.start) {
                moving
            } else {
                unit.start
            });
        }
        Some(UnitSide::After) => {
            selection.anchor = Some(unit.start);
            selection.end = Some(if at(moving) > at(unit.end) {
                moving
            } else {
                unit.end
            });
        }
        None => {
            selection.anchor = Some(unit.start);
            selection.end = Some(unit.end);
        }
    }
}

/// Apply the answers in `snap` to the pane's pending requests, for the ones
/// that are still waiting.
///
/// This changes only the selection; offering it to PRIMARY is owed and done by
/// [`apply_resolved_unit`]. It is called from the reflow follow for every pane
/// of every tab, shown or not, after the pane's anchors have followed the
/// snapshot's reflows and before the reflow is acknowledged: the answer's
/// cells are numbered in the generation it was resolved in, and once the
/// reflows are acknowledged the log that translates them may be gone. Until
/// the pane's anchors have followed every reflow in the snapshot the selection
/// and the answer are in different generations, and the requests are left
/// pending. An answer for any other request is stale and ignored. A request
/// that finds nothing ([`UnitResolution::Gone`]), or whose rows a reflow
/// dropped, is forgotten and the selection keeps what it has.
///
/// The answer to the clicked unit's request replaces the unit. Where the
/// moving end of the selection sits against the units says how: inside the
/// resolved unit or the unit that was shown, both ends become the resolved
/// unit; after both, the anchor becomes the resolved start; before both, the
/// anchor becomes the resolved end. So a drag
/// that has moved the edge keeps the whole unit and the far edge it chose,
/// also when the old unit was one cell. A settled selection that then holds no
/// text (a line of blanks, a click on a blank cell) collapses, as it would
/// have on release had the unit been inside the window. The answer to the
/// moving edge's request moves just that edge to the far side of the
/// unit.
pub(in crate::gui) fn settle_resolved_units(view_state: &mut ViewState, snap: &TerminalSnapshot) {
    let selection = &mut view_state.selection;
    let clicked = selection.pending_unit.and_then(|pending| {
        snap.resolved_units
            .get(UnitRequestSlot::ClickedUnit)
            .filter(|answer| answer.request == pending.request)
    });
    let edge = selection.edge_widening.and_then(|widening| {
        let EdgeState::Pending(pending) = widening.state else {
            return None;
        };
        snap.resolved_units
            .get(UnitRequestSlot::MovingEdge)
            .filter(|answer| answer.request == pending)
            .map(|answer| (widening, answer))
    });
    if clicked.is_none() && edge.is_none() {
        return;
    }
    if !matches!(
        snap.reflow_since(view_state.applied_reflow),
        ReflowSince::Current
    ) {
        return;
    }
    let selection = &mut view_state.selection;
    let before = (selection.anchor, selection.end, selection.unit);
    // The unit that was in the window when the click was made, before the
    // answer replaces it.
    let shown = selection.unit;
    let mut resolved_any = false;

    if let Some(answer) = clicked {
        selection.pending_unit = None;
        if let (Some((start, end, text)), Some(_)) =
            (resolved_extent(snap, &answer), selection.unit)
        {
            selection.unit = Some(SelectionUnit { start, end, text });
            resolved_any = true;
        }
    }

    if let Some((widening, answer)) = edge {
        selection.edge_widening = Some(match resolved_extent(snap, &answer) {
            Some((start, end, _)) if selection.anchor.is_some() && selection.end.is_some() => {
                let resolved = match widening.side {
                    UnitSide::Before => start,
                    UnitSide::After => end,
                };
                resolved_any = true;
                EdgeWidening {
                    state: EdgeState::Resolved(resolved),
                    ..widening
                }
            }
            _ => EdgeWidening {
                state: EdgeState::Failed,
                ..widening
            },
        });
    }

    if resolved_any {
        fit_endpoints_to_units(selection, shown);
    }
    if clicked.is_some() {
        collapse_if_empty(selection);
    }
    if (selection.anchor, selection.end, selection.unit) != before {
        selection.primary_offer = PrimaryOffer::Owed;
    }
}

/// Apply the answers in `snap` to the pane's pending requests (see
/// [`settle_resolved_units`], which the reflow follow has normally run
/// already), then offer a selection that grew to PRIMARY again, as it now
/// covers more text.
pub fn apply_resolved_unit(
    view_state: &mut ViewState,
    snap: &TerminalSnapshot,
    input_tx: &Sender<InputEvent>,
    primary_selection: PrimarySelectionPolicy,
) {
    settle_resolved_units(view_state, snap);
    if view_state.selection.primary_offer == PrimaryOffer::Owed {
        view_state.selection.primary_offer = PrimaryOffer::Settled;
        publish_settled_selection(primary_selection, view_state, input_tx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    use freminal_common::buffer_states::word_characters::{WordCharacterSet, WordCharacters};
    use freminal_common::buffer_states::{row_number::RowNumber, tchar::TChar};

    const NEW: RowJoin = RowJoin::NewLogicalLine;
    const CONT: RowJoin = RowJoin::ContinueLogicalLine;

    /// A snapshot whose rows hold `rows` (one-column cells), joined as `joins`
    /// say, with `below` the join of the row after the window.
    fn snapshot(rows: &[&[TChar]], joins: &[RowJoin], below: RowJoin) -> TerminalSnapshot {
        let mut snap = TerminalSnapshot::empty();
        let mut chars = Vec::new();
        for row in rows {
            chars.extend_from_slice(row);
            chars.push(TChar::NewLine);
        }
        snap.visible_widths = Arc::new(vec![1; chars.len()]);
        snap.visible_chars = Arc::new(chars);
        snap.row_joins = Arc::from(joins);
        snap.join_below_window = below;
        snap
    }

    fn text(s: &str) -> Vec<TChar> {
        s.bytes()
            .map(|b| {
                if b == b' ' {
                    TChar::Space
                } else {
                    TChar::Ascii(b)
                }
            })
            .collect()
    }

    fn extent_cells(snap: &TerminalSnapshot, row: usize) -> ((usize, u64), (usize, u64)) {
        let (start, end) = WindowUnit::line_around(snap, row).cells(snap, 0);
        ((start.col, start.row.get()), (end.col, end.row.get()))
    }

    #[test]
    fn a_line_inside_the_window_reaches_past_nothing() {
        let (a, b, c) = (text("abc"), text("de"), text("fg"));
        let snap = snapshot(&[&a, &b, &c], &[NEW, CONT, NEW], NEW);
        for row in [0, 1] {
            let extent = WindowUnit::line_around(&snap, row);
            assert_eq!(extent.reach(), WindowReach::Within);
            assert_eq!(extent_cells(&snap, row), ((0, 0), (1, 1)));
        }
        assert_eq!(extent_cells(&snap, 2), ((0, 2), (1, 2)));
    }

    #[test]
    fn a_line_reaches_past_the_edge_it_continues_over() {
        let (a, b, c) = (text("abc"), text("de"), text("fg"));
        let top = snapshot(&[&a, &b, &c], &[CONT, CONT, NEW], NEW);
        assert_eq!(
            WindowUnit::line_around(&top, 1).reach(),
            WindowReach::PastTop
        );
        let bottom = snapshot(&[&a, &b, &c], &[NEW, NEW, CONT], CONT);
        assert_eq!(
            WindowUnit::line_around(&bottom, 2).reach(),
            WindowReach::PastBottom
        );
        let both = snapshot(&[&a, &b, &c], &[CONT, CONT, CONT], CONT);
        assert_eq!(
            WindowUnit::line_around(&both, 1).reach(),
            WindowReach::PastBoth
        );
        // A line that stops short of the bottom row is not cut by the window
        // even when the row below the window continues something else.
        let short = snapshot(&[&a, &b, &c], &[NEW, CONT, NEW], CONT);
        assert_eq!(
            WindowUnit::line_around(&short, 1).reach(),
            WindowReach::Within
        );
    }

    #[test]
    fn the_end_is_the_last_non_blank_cell_and_the_start_keeps_indentation() {
        let (a, b) = (text("  ab  "), text("   "));
        let snap = snapshot(&[&a, &b], &[NEW, CONT], NEW);
        assert_eq!(extent_cells(&snap, 0), ((0, 0), (3, 0)));
        assert_eq!(extent_cells(&snap, 1), ((0, 0), (3, 0)));
    }

    #[test]
    fn a_trailing_blank_stored_as_an_ascii_space_is_trimmed_too() {
        let row: Vec<TChar> = "ab  ".bytes().map(TChar::Ascii).collect();
        let snap = snapshot(&[&row], &[NEW], NEW);
        assert_eq!(extent_cells(&snap, 0), ((0, 0), (1, 0)));
    }

    #[test]
    fn a_line_with_no_non_blank_cell_ends_where_it_starts() {
        let (a, b) = (text("    "), text("  "));
        let snap = snapshot(&[&a, &b], &[NEW, CONT], NEW);
        assert_eq!(extent_cells(&snap, 1), ((0, 0), (0, 0)));
    }

    #[test]
    fn a_trailing_wide_glyph_ends_at_its_right_half() {
        let mut snap = snapshot(&[&text("a"), &text("b")], &[NEW, NEW], NEW);
        // `a`, a two-column glyph, then a space: the glyph's right half is 2.
        snap.visible_chars = Arc::new(vec![
            TChar::Ascii(b'a'),
            TChar::from('中'),
            TChar::Space,
            TChar::NewLine,
        ]);
        snap.visible_widths = Arc::new(vec![1, 2, 1, 1]);
        snap.row_joins = Arc::from([NEW]);
        assert_eq!(extent_cells(&snap, 0), ((0, 0), (2, 0)));
    }

    #[test]
    fn rows_are_numbered_from_the_windows_first_row() {
        let (a, b) = (text("ab"), text("cd"));
        let mut snap = snapshot(&[&a, &b], &[NEW, CONT], NEW);
        snap.row_base = RowNumber::new(100);
        let (start, end) = WindowUnit::line_around(&snap, 1).cells(&snap, 7);
        assert_eq!((start.row.get(), start.col), (107, 0));
        assert_eq!((end.row.get(), end.col), (108, 1));
    }

    #[test]
    fn a_snapshot_without_joins_holds_one_row_per_line() {
        let a = text("abc");
        let mut snap = snapshot(&[&a], &[], NEW);
        snap.row_joins = Arc::from([]);
        let extent = WindowUnit::line_around(&snap, 0);
        assert_eq!(extent.reach(), WindowReach::Within);
        assert_eq!(extent_cells(&snap, 0), ((0, 0), (2, 0)));
    }

    fn word_cells(snap: &TerminalSnapshot, row: usize, col: usize) -> ((usize, u64), (usize, u64)) {
        let (start, end) = WindowUnit::word_around(snap, row, col).cells(snap, 0);
        ((start.col, start.row.get()), (end.col, end.row.get()))
    }

    fn row_of(s: &str) -> Vec<TChar> {
        text(s)
    }

    #[test]
    fn a_word_inside_a_row_is_found_from_any_of_its_cells() {
        let a = row_of("foo_bar baz");
        let snap = snapshot(&[&a], &[NEW], NEW);
        for col in [0, 3, 6] {
            assert_eq!(word_cells(&snap, 0, col), ((0, 0), (6, 0)), "col {col}");
        }
        assert_eq!(word_cells(&snap, 0, 8), ((8, 0), (10, 0)));
        assert_eq!(
            WindowUnit::word_around(&snap, 0, 2).reach(),
            WindowReach::Within
        );
    }

    #[test]
    fn a_delimiter_selects_only_its_own_cell_and_a_blank_row_its_column() {
        let a = row_of("ab,cd");
        let empty: Vec<TChar> = Vec::new();
        let snap = snapshot(&[&a, &empty], &[NEW, NEW], NEW);
        assert_eq!(word_cells(&snap, 0, 2), ((2, 0), (2, 0)));
        assert_eq!(word_cells(&snap, 1, 7), ((7, 1), (7, 1)));
    }

    #[test]
    fn a_click_beyond_the_row_takes_the_last_word() {
        let a = row_of("ab cd");
        let snap = snapshot(&[&a], &[NEW], NEW);
        assert_eq!(word_cells(&snap, 0, 30), ((3, 0), (4, 0)));
    }

    #[test]
    fn a_word_spans_the_stored_width_of_its_cells() {
        let mut snap = snapshot(&[&row_of("xy z")], &[NEW], NEW);
        // `x` spans two columns.
        snap.visible_widths = Arc::new(vec![2, 1, 1, 1, 1]);
        assert_eq!(word_cells(&snap, 0, 1), ((0, 0), (2, 0)));
    }

    #[test]
    fn a_word_continues_over_a_wrap_when_both_edge_cells_are_word_characters() {
        let (a, b) = (row_of("say quickb"), row_of("rown end"));
        let snap = snapshot(&[&a, &b], &[NEW, CONT], NEW);
        for (row, col) in [(0, 6), (1, 1)] {
            let unit = WindowUnit::word_around(&snap, row, col);
            assert_eq!(unit.reach(), WindowReach::Within);
            assert_eq!(
                word_cells(&snap, row, col),
                ((4, 0), (3, 1)),
                "({col},{row})"
            );
        }
    }

    #[test]
    fn a_space_at_a_wrap_or_a_hard_break_stops_the_word() {
        let (a, b) = (row_of("say hello "), row_of("world"));
        let joined = snapshot(&[&a, &b], &[NEW, CONT], NEW);
        assert_eq!(word_cells(&joined, 0, 5), ((4, 0), (8, 0)));
        assert_eq!(word_cells(&joined, 1, 2), ((0, 1), (4, 1)));
        assert_eq!(
            WindowUnit::word_around(&joined, 1, 2).reach(),
            WindowReach::Within
        );

        let (a, b) = (row_of("say hello"), row_of("world"));
        let hard = snapshot(&[&a, &b], &[NEW, NEW], NEW);
        assert_eq!(word_cells(&hard, 0, 5), ((4, 0), (8, 0)));
    }

    #[test]
    fn a_word_runs_through_a_row_it_fills_and_stops_after_it() {
        let (a, b, c) = (row_of("ab cdef"), row_of("ghij"), row_of("kl mn"));
        let snap = snapshot(&[&a, &b, &c], &[NEW, CONT, CONT], NEW);
        assert_eq!(word_cells(&snap, 1, 2), ((3, 0), (1, 2)));
        // A row that is not filled ends the run.
        let (a, b, c) = (row_of("ab cdef"), row_of("gh j"), row_of("kl"));
        let snap = snapshot(&[&a, &b, &c], &[NEW, CONT, CONT], NEW);
        assert_eq!(word_cells(&snap, 0, 4), ((3, 0), (1, 1)));
    }

    #[test]
    fn a_word_reaches_past_the_window_edge_it_runs_to() {
        let (a, b) = (row_of("quickb"), row_of("rown end"));
        let top = snapshot(&[&a, &b], &[CONT, CONT], NEW);
        assert_eq!(
            WindowUnit::word_around(&top, 0, 2).reach(),
            WindowReach::PastTop
        );
        // The word stops inside the row, so nothing above can join it.
        let inside = snapshot(&[&row_of("x hello")], &[CONT], NEW);
        assert_eq!(
            WindowUnit::word_around(&inside, 0, 4).reach(),
            WindowReach::Within
        );
        let bottom = snapshot(&[&b, &a], &[NEW, NEW], CONT);
        assert_eq!(
            WindowUnit::word_around(&bottom, 1, 2).reach(),
            WindowReach::PastBottom
        );
        let not_bottom = snapshot(&[&a, &row_of("ab cd")], &[NEW, NEW], CONT);
        assert_eq!(
            WindowUnit::word_around(&not_bottom, 1, 0).reach(),
            WindowReach::Within
        );
    }

    #[test]
    fn a_unit_holds_text_when_the_window_part_has_a_non_blank_cell() {
        let (x, blank) = (text("x"), text("   "));
        let snap = snapshot(&[&x, &blank], &[NEW, NEW], NEW);
        assert_eq!(
            WindowUnit::line_around(&snap, 0).unit(&snap, 0).text,
            UnitText::Present
        );
        assert_eq!(
            WindowUnit::line_around(&snap, 1).unit(&snap, 0).text,
            UnitText::Blank
        );
        let row = text("a - b");
        let words = snapshot(&[&row], &[NEW], NEW);
        for (col, expected) in [
            (0, UnitText::Present),
            (1, UnitText::Blank),
            (2, UnitText::Present),
            (30, UnitText::Present),
        ] {
            assert_eq!(
                WindowUnit::word_around(&words, 0, col).unit(&words, 0).text,
                expected,
                "col {col}"
            );
        }
    }

    #[test]
    fn a_trailing_blank_stored_as_an_ascii_space_does_not_make_the_unit_blank() {
        let row: Vec<TChar> = "  ".bytes().map(TChar::Ascii).collect();
        let snap = snapshot(&[&row], &[NEW], NEW);
        assert_eq!(
            WindowUnit::line_around(&snap, 0).unit(&snap, 0).text,
            UnitText::Blank
        );
    }

    #[test]
    fn every_row_of_a_far_unit_has_the_same_edge_key() {
        let (a, b, c) = (text("abcdefghij"), text("klmnopqrst"), text("uvwxy"));
        let snap = snapshot(&[&a, &b, &c], &[NEW, CONT, CONT], CONT);
        let keys: Vec<LogicalCell> = [0, 1, 2]
            .into_iter()
            .map(|row| {
                WindowUnit::line_around(&snap, row)
                    .edge_ask(&snap, 0, UnitSide::After, SelectionUnitKind::Line)
                    .key
            })
            .collect();
        assert_eq!(keys[0], keys[1]);
        assert_eq!(keys[1], keys[2]);
    }

    // ── A wrap over a short upper row, against the emulator's resolution ──

    /// A word's first and last cell as `(row, col)`.
    type Cells = ((u64, usize), (u64, usize));

    /// A snapshot of a 10x4 terminal fed `data`, with the emulator. `rule` is
    /// the `(main, forward)` word-character sets to set before the snapshot is
    /// built; `None` keeps the default rule.
    fn emulator_with(
        data: &[u8],
        rule: Option<(&str, &str)>,
    ) -> (
        freminal_terminal_emulator::interface::TerminalEmulator,
        TerminalSnapshot,
    ) {
        let (mut emu, _pty) =
            freminal_terminal_emulator::interface::TerminalEmulator::new_headless(None);
        let _ = emu.set_win_size(10, 4, 8, 16);
        if let Some((main, forward)) = rule {
            emu.internal
                .handler
                .buffer_mut()
                .set_word_characters(Arc::new(WordCharacters::new(
                    WordCharacterSet::new(main),
                    WordCharacterSet::new(forward),
                )));
        }
        emu.handle_incoming_data(data);
        let snap = emu.build_snapshot();
        (emu, snap)
    }

    /// The word the snapshot gives for a click at `(row, col)` and the one the
    /// emulator's buffer resolves, as `((row, col), (row, col))` of both ends.
    fn both_words(
        emu: &freminal_terminal_emulator::interface::TerminalEmulator,
        snap: &TerminalSnapshot,
        row: usize,
        col: usize,
    ) -> (Cells, Cells) {
        let (first, last) = WindowUnit::word_around(snap, row, col).cells(snap, 0);
        let base = snap.row_base.get();
        let gui = (
            (first.row.get() - base, first.col),
            (last.row.get() - base, last.col),
        );
        let row_number = freminal_common::buffer_states::row_number::RowNumber::new(
            snap.row_base.get() + u64::try_from(row).unwrap(),
        );
        let found = emu
            .internal
            .handler
            .buffer()
            .resolve_word_around(row_number, col)
            .expect("the row exists");
        let buffer = (
            (found.start.row.get() - base, found.start.col),
            (found.end.row.get() - base, found.end.col),
        );
        (gui, buffer)
    }

    /// The word cases: bytes fed to a 10x4 terminal and the word each half of
    /// the wrap resolves to, as `(upper (start, end), lower (start, end))`
    /// with cells as `(row, col)`.
    fn gap_cases() -> Vec<(&'static str, &'static [u8], Cells, Cells)> {
        vec![
            (
                "a gap of three before a narrow head",
                b"abcdefg\x1b]66;w=4;y\x07\x1b[2;1Hklm",
                ((0, 0), (0, 6)),
                ((1, 0), (1, 2)),
            ),
            (
                "a gap of three before a wide head",
                "abcdefg\x1b]66;w=4;y\x07\x1b[2;1H\u{4e2d}xy".as_bytes(),
                ((0, 0), (0, 6)),
                ((1, 0), (1, 3)),
            ),
            (
                "no gap",
                b"abcdefghijklm",
                ((0, 0), (1, 2)),
                ((0, 0), (1, 2)),
            ),
            (
                "a gap of one before a wide head",
                "abcdefghi\u{4e2d}xy".as_bytes(),
                ((0, 0), (1, 3)),
                ((0, 0), (1, 3)),
            ),
            (
                "a gap of one before a narrow head",
                "abcdefghi\u{4e2d}xy\x1b[2;1Hklm".as_bytes(),
                ((0, 0), (0, 8)),
                ((1, 0), (1, 3)),
            ),
            (
                "a double-width row filled to its halved width",
                b"\x1b#6abcdefgh",
                ((0, 0), (1, 2)),
                ((0, 0), (1, 2)),
            ),
            (
                "a gap of one on a double-width row",
                "\x1b#6abcd\u{4e2d}\x1b[2;1Hklm".as_bytes(),
                ((0, 0), (0, 3)),
                ((1, 0), (1, 2)),
            ),
            (
                "a gap of two on a double-width row",
                b"\x1b#6abc\x1b]66;w=4;y\x07\x1b[2;1Hklm",
                ((0, 0), (0, 2)),
                ((1, 0), (1, 2)),
            ),
        ]
    }

    #[test]
    fn a_word_over_a_wrap_agrees_with_the_buffer_from_both_halves() {
        for (name, data, upper, lower) in gap_cases() {
            let (emu, snap) = emulator_with(data, None);
            assert_eq!(snap.row_joins[1], CONT, "{name}: setup");
            // Columns with text in every case (a click past the text is the
            // documented difference between the two).
            for col in 0..3 {
                let (gui, buffer) = both_words(&emu, &snap, 1, col);
                assert_eq!(gui, buffer, "{name}: lower half, col {col}");
                assert_eq!(gui, lower, "{name}: lower half, col {col}");
            }
            let (gui, buffer) = both_words(&emu, &snap, 0, 2);
            assert_eq!(gui, buffer, "{name}: upper half");
            assert_eq!(gui, upper, "{name}: upper half");
        }
    }

    #[test]
    fn a_word_stops_at_the_gap_an_erased_wide_head_left_in_the_gui_and_the_buffer() {
        // ECH erases the glyph that wrapped from the start of the lower row,
        // which keeps the wrap above it.
        let (emu, snap) = emulator_with("abcdefghi\u{4e2d}xy\x1b[2;1H\x1b[2X".as_bytes(), None);
        assert_eq!(snap.row_joins[1], CONT, "setup");
        let (gui, buffer) = both_words(&emu, &snap, 0, 2);
        assert_eq!(gui, buffer, "upper half");
        assert_eq!(gui, ((0, 0), (0, 8)), "upper half");
        for col in 2..4 {
            let (gui, buffer) = both_words(&emu, &snap, 1, col);
            assert_eq!(gui, buffer, "lower half, col {col}");
            assert_eq!(gui, ((1, 2), (1, 3)), "lower half, col {col}");
        }
    }

    #[test]
    fn an_erased_tail_ends_the_wrap_for_the_gui_and_the_buffer() {
        let (emu, snap) = emulator_with(b"abcdefghijklm\x1b[1;7H\x1b[K", None);
        assert_eq!(snap.row_joins[1], NEW);
        let (gui, buffer) = both_words(&emu, &snap, 1, 0);
        assert_eq!(gui, buffer, "lower row");
        assert_eq!(gui, ((1, 0), (1, 2)), "lower row");
        let (gui, buffer) = both_words(&emu, &snap, 0, 2);
        assert_eq!(gui, buffer, "upper row");
        assert_eq!(gui, ((0, 0), (0, 5)), "upper row");
    }

    /// The rules the wrap cases are also run under: a forward set only, and a
    /// set that makes a blank a word character.
    const OTHER_RULES: [(&str, &str); 2] = [("", "-"), (" ", "")];

    #[test]
    fn a_word_over_a_wrap_agrees_with_the_buffer_under_other_rules() {
        for (main, forward) in OTHER_RULES {
            for (name, data, _, _) in gap_cases() {
                let (emu, snap) = emulator_with(data, Some((main, forward)));
                assert_eq!(snap.row_joins[1], CONT, "{name}: setup");
                for row in 0..2 {
                    for (start, width, _) in row_cells(&snap, row) {
                        for col in start..start + width {
                            let (gui, buffer) = both_words(&emu, &snap, row, col);
                            assert_eq!(
                                gui, buffer,
                                "{name} under ({main:?}, {forward:?}): row {row} col {col}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_word_over_a_wrap_agrees_with_the_buffer_under_other_rules_for_blocks() {
        for (main, forward) in OTHER_RULES {
            for data in [
                &b"abcdefghi\x1b]66;w=2;x\x07"[..],
                b"abcdefgh\x1b]66;w=3;x\x07",
                b"abcdefg\x1b]66;s=2:w=2;x\x07",
                b"abcdefgh\x1b]66;w=3;y\x07\x1b[2;1H\x1b]66;w=2;x\x07",
            ] {
                let (emu, snap) = emulator_with(data, Some((main, forward)));
                for row in 0..snap.term_height {
                    for (start, width, _) in row_cells(&snap, row) {
                        for col in start..start + width {
                            let (gui, buffer) = both_words(&emu, &snap, row, col);
                            assert_eq!(
                                gui, buffer,
                                "{data:?} under ({main:?}, {forward:?}): row {row} col {col}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_word_over_a_wrapped_block_agrees_with_the_buffer_from_both_halves() {
        // Bytes, then the word each half resolves to as (upper, lower).
        let cases: Vec<(&str, &[u8], Cells, Cells)> = vec![
            (
                "a two-column block after nine letters",
                b"abcdefghi\x1b]66;w=2;x\x07",
                ((0, 0), (1, 1)),
                ((0, 0), (1, 1)),
            ),
            (
                "a three-column block after eight letters",
                b"abcdefgh\x1b]66;w=3;x\x07",
                ((0, 0), (1, 2)),
                ((0, 0), (1, 2)),
            ),
            (
                "a scale-two block after seven letters",
                b"abcdefg\x1b]66;s=2:w=2;x\x07",
                ((0, 0), (1, 3)),
                ((0, 0), (1, 3)),
            ),
            (
                "a tail wider than the block after it",
                b"abcdefg\x1b]66;w=4;y\x07\x1b[2;1H\x1b]66;w=2;x\x07",
                ((0, 0), (0, 6)),
                ((1, 0), (1, 1)),
            ),
            (
                "a tail as wide as the block after it",
                b"abcdefgh\x1b]66;w=3;y\x07\x1b[2;1H\x1b]66;w=2;x\x07",
                ((0, 0), (0, 7)),
                ((1, 0), (1, 1)),
            ),
        ];
        for (name, data, upper, lower) in cases {
            let (emu, snap) = emulator_with(data, None);
            assert_eq!(snap.row_joins[1], CONT, "{name}: setup");
            let (gui, buffer) = both_words(&emu, &snap, 1, 0);
            assert_eq!(gui, buffer, "{name}: lower half");
            assert_eq!(gui, lower, "{name}: lower half");
            let (gui, buffer) = both_words(&emu, &snap, 0, 2);
            assert_eq!(gui, buffer, "{name}: upper half");
            assert_eq!(gui, upper, "{name}: upper half");
        }
    }

    // ── The configured word-character rule, against the emulator's ─────

    /// Both walks give the same word for every cell that holds text, and the
    /// word of the cell at `click` is `expected`.
    fn check_words(
        name: &str,
        data: &[u8],
        main: &str,
        forward: &str,
        expected: &[((usize, usize), Cells)],
    ) {
        let (emu, snap) = emulator_with(data, Some((main, forward)));
        for row in 0..snap.term_height {
            for (start, width, _) in row_cells(&snap, row) {
                for col in start..start + width {
                    let (gui, buffer) = both_words(&emu, &snap, row, col);
                    assert_eq!(gui, buffer, "{name}: row {row} col {col}");
                }
            }
        }
        for &((row, col), want) in expected {
            let (gui, buffer) = both_words(&emu, &snap, row, col);
            assert_eq!(gui, want, "{name}: gui at ({row}, {col})");
            assert_eq!(buffer, want, "{name}: buffer at ({row}, {col})");
        }
    }

    /// The word the buffer resolves at the cell the snapshot's own ask names,
    /// which is what widens the GUI's part of the word once the answer
    /// settles, must end where the GUI's word ends.
    #[test]
    fn the_cell_asked_about_resolves_to_the_clicked_words_extent() {
        // Five rows of a word: the window's first row continues one above it,
        // and the clicked `r` is right of a `.` that only the main set allows.
        let data = [&b"a".repeat(40)[..], b"foo.bar"].concat();
        let (emu, snap) = emulator_with(&data, Some(("@-./_~?&=%+#", "-")));
        assert_eq!(
            snap.row_joins[0], CONT,
            "setup: the word reaches past the top"
        );
        let foo_row = (0..snap.term_height)
            .find(|&row| {
                row_cells(&snap, row)
                    .first()
                    .is_some_and(|cell| cell.2 == TChar::Ascii(b'f'))
            })
            .expect("setup: the window shows `foo.bar`");
        let unit = WindowUnit::word_around(&snap, foo_row, 6);
        assert!(
            unit.reach().reaches_above(),
            "setup: the buffer must be asked"
        );
        let window_start = snap.total_rows - snap.term_height;
        let (_, gui_end) = unit.cells(&snap, window_start);

        let ask = unit.ask(&snap, window_start, SelectionUnitKind::Word);
        let found = emu
            .internal
            .handler
            .buffer()
            .resolve_word_around(ask.cell.row, ask.cell.col)
            .expect("the row exists");

        assert_eq!(
            (found.end.row, found.end.col),
            (gui_end.row, gui_end.col),
            "the buffer's word ends where the clicked word does"
        );
    }

    #[test]
    fn every_default_set_character_joins_letters_in_both_walks() {
        for c in "@-./_~?&=%+#".chars() {
            let data = format!("ab{c}cd");
            let whole: Cells = ((0, 0), (0, 4));
            check_words(
                &format!("{c:?}"),
                data.as_bytes(),
                "@-./_~?&=%+#",
                "",
                &[((0, 0), whole), ((0, 2), whole), ((0, 4), whole)],
            );
        }
    }

    #[test]
    fn punctuation_outside_the_default_set_splits_words_in_both_walks() {
        for c in ":,;".chars() {
            let data = format!("ab{c}cd");
            check_words(
                &format!("{c:?}"),
                data.as_bytes(),
                "@-./_~?&=%+#",
                "",
                &[
                    ((0, 0), ((0, 0), (0, 1))),
                    ((0, 2), ((0, 2), (0, 2))),
                    ((0, 3), ((0, 3), (0, 4))),
                ],
            );
        }
    }

    #[test]
    fn a_custom_set_an_empty_set_and_a_forward_set_agree() {
        check_words(
            "a custom set",
            b"a,b c.d",
            ",",
            "",
            &[((0, 0), ((0, 0), (0, 2))), ((0, 4), ((0, 4), (0, 4)))],
        );
        check_words(
            "an empty set",
            b"ab-cd.ef",
            "",
            "",
            &[((0, 0), ((0, 0), (0, 1))), ((0, 3), ((0, 3), (0, 4)))],
        );
        // Right of the click only `-` counts; left of it the defaults do.
        check_words(
            "a forward set",
            b"a-b.c",
            "@-./_~?&=%+#",
            "-",
            &[
                ((0, 0), ((0, 0), (0, 2))),
                ((0, 2), ((0, 0), (0, 2))),
                ((0, 4), ((0, 0), (0, 4))),
            ],
        );
    }

    #[test]
    fn urls_and_colons_agree() {
        let defaults = "@-./_~?&=%+#";
        check_words(
            "a scheme",
            b"ab://c",
            defaults,
            "",
            &[((0, 2), ((0, 0), (0, 5))), ((0, 5), ((0, 0), (0, 5)))],
        );
        check_words(
            "a url that wraps",
            b"https://h/x",
            defaults,
            "",
            &[((0, 3), ((0, 0), (1, 0))), ((1, 0), ((0, 0), (1, 0)))],
        );
        check_words(
            "a colon and one slash",
            b"a:/b",
            defaults,
            "",
            &[
                ((0, 0), ((0, 0), (0, 0))),
                ((0, 1), ((0, 1), (0, 1))),
                ((0, 3), ((0, 2), (0, 3))),
            ],
        );
        check_words(
            "a colon that ends its row",
            b"abcdefghi://x",
            defaults,
            "",
            &[((0, 0), ((0, 0), (0, 8))), ((1, 0), ((1, 0), (1, 2)))],
        );
    }

    #[test]
    fn non_ascii_text_agrees() {
        let defaults = "@-./_~?&=%+#";
        check_words(
            "letters and delimiters",
            "é中│a—b".as_bytes(),
            defaults,
            "",
            &[
                ((0, 0), ((0, 0), (0, 2))),
                ((0, 3), ((0, 3), (0, 3))),
                ((0, 4), ((0, 4), (0, 4))),
                ((0, 6), ((0, 6), (0, 6))),
            ],
        );
        check_words(
            "a configured delimiter",
            "é中│a—b".as_bytes(),
            "│",
            "",
            &[((0, 0), ((0, 0), (0, 4))), ((0, 6), ((0, 6), (0, 6)))],
        );
    }

    #[test]
    fn a_word_over_a_wrap_uses_the_set_for_the_direction_it_walks() {
        let defaults = "@-./_~?&=%+#";
        let whole: Cells = ((0, 0), (1, 1));
        check_words(
            "the wrap falls on a set character",
            b"abcdefghi-jk",
            defaults,
            "",
            &[((0, 3), whole), ((1, 0), whole)],
        );
        check_words(
            "the wrap falls on a letter",
            b"abcdefghijkl",
            defaults,
            "",
            &[((0, 3), whole), ((1, 1), whole)],
        );
        // Downward the forward set allows the `-`; upward the (empty) main set
        // does not, so the two halves resolve differently.
        check_words(
            "the wrap falls on a forward-only character",
            b"abcdefghi-jk",
            "",
            "-",
            &[((0, 3), whole), ((1, 0), ((1, 0), (1, 1)))],
        );
        check_words(
            "the wrap falls on a character no set allows",
            b"abcdefghi-jk",
            "",
            "",
            &[((0, 3), ((0, 0), (0, 8))), ((1, 0), ((1, 0), (1, 1)))],
        );
    }
}
