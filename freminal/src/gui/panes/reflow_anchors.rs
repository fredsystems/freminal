// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Keeping a pane's row anchors on their text through a reflow or a row drop.
//!
//! An *anchor* is a row number the GUI holds outside the emulator: the
//! selection's two endpoints, the last click, the context-menu cell, and the
//! selection an in-flight copy will clear. A width-changing resize renumbers
//! every buffer row, so an anchor left alone names different text afterwards.
//! A resize that drops the blank rows below the cursor does not renumber, but
//! the dropped rows' numbers go to the next rows written, so an anchor left
//! alone would name new text there; such an anchor is dropped instead.
//! The emulator publishes each of these in the snapshot's [`ReflowLog`]
//! ([`freminal_terminal_emulator::ReflowLog`]), carried only while it holds
//! entries; [`follow_reflow`] translates the anchors through every entry the
//! pane has not yet applied and records, in `ViewState::applied_reflow`, how
//! far it got. It then acknowledges that generation to the PTY thread so the
//! log can be pruned.
//!
//! # Every pane, every frame
//!
//! [`follow_reflows_in_tabs`] runs once per frame over every pane of every tab,
//! hidden tabs included. A hidden tab's pane is not drawn, but its PTY thread
//! still reflows when the window resizes, and the log is bounded: a pane that
//! only caught up when it was next shown could find the reflows it missed
//! already dropped.
//!
//! The common case is no reflow and no row drop at all. Then
//! [`TerminalSnapshot::reflow_since`] reports `Current` after a single
//! generation comparison, and nothing is allocated, translated or sent.
//!
//! # When the log does not reach back
//!
//! A pane that fell further behind than the log keeps (or whose row numbers
//! were reset outright) gets [`ReflowFollow::Lost`]: there is no chain to
//! translate through, so every anchor is dropped. Dropping is always safe; an
//! anchor translated through an incomplete chain would point at the wrong text.
//!
//! [`ReflowLog`]: freminal_terminal_emulator::ReflowLog
//! [`TerminalSnapshot::reflow_since`]: freminal_terminal_emulator::snapshot::TerminalSnapshot::reflow_since

use crossbeam_channel::Sender;
use freminal_terminal_emulator::{
    MappedCell, ReflowRemap, ReflowSince, io::InputEvent, snapshot::TerminalSnapshot,
};
use tracing::debug;

use crate::gui::search_engine::MatchSpan;
use crate::gui::selection_unit::settle_resolved_units;
use crate::gui::tabs::TabManager;
use crate::gui::view_state::{
    LogicalCell, PrimaryOffer, SelectionState, SelectionUnit, ViewState, first_affected_match,
};
use freminal_common::buffer_states::row_number::RowNumber;

/// The most match-through-stage steps one frame spends translating search
/// matches after a splice-only reflow; past it the matches are dropped and
/// re-found instead.
///
/// It also bounds bringing an answer from the search thread up to date.
///
/// Translating costs at most one step per match per stage, on the GUI thread, in
/// the frame the stages arrive: matches before the first row the stages can
/// affect are left where they are and cost nothing, so only the matches on and
/// after that row count against the budget. The stages are merged first
/// ([`merged_within_budget`]), so consecutive scrolls count once, but those
/// that do not merge can number up to 2048 in a pane that fell behind, while a
/// search on a common word can hold tens of thousands of matches below that
/// row. An answer from the search thread taken in during the same frame is
/// translated on its own, within a budget of the same size. Re-running the
/// search instead costs one corpus request, paid once.
const SEARCH_TRANSLATION_BUDGET: usize = 250_000;

/// Whether carrying `matches` search matches through `stages` stages fits
/// [`SEARCH_TRANSLATION_BUDGET`].
const fn within_search_budget(matches: usize, stages: usize) -> bool {
    matches.saturating_mul(stages) <= SEARCH_TRANSLATION_BUDGET
}

/// `stages` as one translation for the search matches `matches`, in row order,
/// or `None` when carrying those it can affect is past
/// [`SEARCH_TRANSLATION_BUDGET`].
///
/// The budget is applied to the merged stages, which are what each of those
/// matches is then carried through: a flood of output hands a pane many
/// separate scrolls that make a single stage.
pub fn merged_within_budget<'a>(
    matches: &[MatchSpan],
    stages: impl IntoIterator<Item = &'a ReflowRemap>,
) -> Option<ReflowRemap> {
    let mut merged = ReflowRemap::default();
    for stage in stages {
        merged.chain(stage.clone());
    }
    let carried = merged.first_affected_row().map_or(0, |first| {
        matches.len() - first_affected_match(matches, first)
    });
    within_search_budget(carried, merged.stage_count()).then_some(merged)
}

/// What [`follow_reflow`] did to a pane's anchors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReflowFollow {
    /// No reflow newer than the pane's applied generation: nothing changed.
    Current,
    /// The anchors were translated through every reflow the pane had missed.
    /// An individual anchor whose text no longer exists was dropped.
    Followed,
    /// The log no longer reaches back to the pane's generation, so every
    /// anchor was dropped.
    Lost,
}

/// The reflows a pane missed, applied to a [`LogicalCell`].
struct Translation<'a> {
    /// The missed reflows, oldest first.
    stages: &'a [&'a ReflowRemap],
    /// The last column of the snapshot's grid. A cell in blank space past a
    /// line's content maps past the last cell of its new row; it is brought
    /// back onto the grid.
    last_col: usize,
}

impl Translation<'_> {
    /// Where `cell`'s text is after every stage, or `None` if its row was
    /// evicted.
    fn cell(&self, cell: LogicalCell) -> Option<LogicalCell> {
        let (row, col) = self.follow(cell.row, cell.col)?;
        Some(LogicalCell {
            row,
            col: col.min(self.last_col),
        })
    }

    /// Where the text at (`row`, `col`) is after every stage, unclamped, or
    /// `None` if its row was evicted.
    fn follow(&self, row: RowNumber, col: usize) -> Option<(RowNumber, usize)> {
        self.stages
            .iter()
            .try_fold((row, col), |(row, col), stage| {
                // A cell past the last row (Select All in a young terminal,
                // a click below the text) has no text to follow; it keeps its
                // distance from the end of the rows.
                match stage.follow_cell(row, col) {
                    MappedCell::At(row, col) => Some((row, col)),
                    MappedCell::Gone => None,
                }
            })
    }

    /// Whether every stage only renumbers or removes whole rows.
    fn is_splice_only(&self) -> bool {
        self.stages.iter().all(|stage| stage.is_splice_only())
    }

    /// `selection` with both endpoints translated, or `None` if either text
    /// is gone. The drag and shape state is kept.
    ///
    /// Also what the selection held by an in-flight copy is rewritten with, so
    /// the live and held selections stay equal when they were equal.
    fn selection(&self, selection: &SelectionState) -> Option<SelectionState> {
        let carry = |endpoint: Option<LogicalCell>| {
            endpoint.map_or(Some(None), |cell| self.cell(cell).map(Some))
        };
        // A unit whose text is gone is dropped; the selection itself is kept.
        let unit = selection.unit.and_then(|unit| {
            Some(SelectionUnit {
                start: self.cell(unit.start)?,
                end: self.cell(unit.end)?,
                text: unit.text,
            })
        });
        Some(SelectionState {
            anchor: carry(selection.anchor)?,
            end: carry(selection.end)?,
            unit,
            ..selection.clone()
        })
    }

    /// Translate every anchor `view_state` holds.
    fn apply(&self, view_state: &mut ViewState) {
        match self.selection(&view_state.selection) {
            Some(translated) => view_state.selection = translated,
            None => view_state.selection.clear(),
        }
        view_state.last_click_pos = view_state.last_click_pos.and_then(|cell| self.cell(cell));
        view_state.context_menu_cell = view_state
            .context_menu_cell
            .and_then(|cell| self.cell(cell));
        view_state
            .copy_request
            .remap_held_selection(|held| self.selection(held));
    }
}

/// Drop every anchor `view_state` holds.
fn drop_anchors(view_state: &mut ViewState) {
    view_state.selection.clear();
    view_state.last_click_pos = None;
    view_state.context_menu_cell = None;
    // The held selection names text that can no longer be found. The copy
    // itself still completes (the PTY thread answers it with nothing), and a
    // selection made afterwards must survive its completion.
    view_state.copy_request.remap_held_selection(|_| None);
}

/// Bring `view_state`'s row anchors up to the reflows published in `snap`.
///
/// Idempotent per generation: once it has run for a snapshot, running it again
/// for that snapshot (or an older one) is `ReflowFollow::Current` and does
/// nothing. In every other case the pane's `applied_reflow` becomes the
/// snapshot's latest generation and that generation is acknowledged on
/// `input_tx`. A failed send means the pane is closing and is only logged.
///
/// Search matches follow their text when every missed stage is splice-only
/// (rows renumbered or removed, none re-wrapped). A match is a single-row span
/// and keeps its columns, so each the splices can affect is translated, a match
/// on a removed row is dropped, and the focused match stays focused
/// ([`SearchState::translate_matches`]). When the matches to translate, times
/// the stages left after merging, are past `SEARCH_TRANSLATION_BUDGET`, all the
/// matches are dropped instead. The splices are also kept for the corpora and
/// results still on their way ([`SearchState::follow_splices`]), so that output
/// which splices on every frame does not stop a search from finishing.
/// After a re-wrap a match can be split across rows or joined with another, so
/// there is nothing sound to translate it to: the matches are dropped and the
/// search asks for a fresh corpus on the next frame regardless of its refresh
/// throttle ([`SearchState::invalidate_for_reflow`]), so no highlight is drawn
/// on the wrong text in the meantime.
///
/// A block selection's two corners each follow their own cell. After a
/// re-wrap the rectangle between them therefore covers different text than it
/// did: a rectangle has no reflow-invariant meaning, because the columns it
/// spans are defined by a width that no longer exists, and following the
/// corners is the chosen behaviour.
///
/// [`SearchState::invalidate_for_reflow`]: crate::gui::view_state::SearchState::invalidate_for_reflow
/// [`SearchState::translate_matches`]: crate::gui::view_state::SearchState::translate_matches
/// [`SearchState::follow_splices`]: crate::gui::view_state::SearchState::follow_splices
pub fn follow_reflow(
    view_state: &mut ViewState,
    snap: &TerminalSnapshot,
    input_tx: &Sender<InputEvent>,
) -> ReflowFollow {
    let followed = match snap.reflow_since(view_state.applied_reflow) {
        ReflowSince::Current => {
            settle_resolved_units(view_state, snap);
            return ReflowFollow::Current;
        }
        ReflowSince::Stages(stages) => {
            let translation = Translation {
                stages: &stages,
                last_col: snap.term_width.saturating_sub(1),
            };
            translation.apply(view_state);
            if translation.is_splice_only() {
                let search = &mut view_state.search_state;
                // Merging is not free, and an ordinary frame has no matches.
                if search.is_open && !search.matches.is_empty() {
                    match merged_within_budget(&search.matches, stages.iter().copied()) {
                        Some(merged) => {
                            search.translate_matches(&merged);
                        }
                        None => search.drop_matches(),
                    }
                }
                let followed = view_state.applied_reflow;
                search.follow_splices(
                    snap.reflow_log
                        .iter()
                        .flat_map(|log| log.entries())
                        .filter(|entry| entry.generation() > followed),
                    snap.reflow_latest,
                );
            } else {
                view_state.search_state.invalidate_for_reflow();
            }
            ReflowFollow::Followed
        }
        ReflowSince::Gap => {
            drop_anchors(view_state);
            view_state.search_state.invalidate_for_reflow();
            ReflowFollow::Lost
        }
    };
    let latest = snap.reflow_latest;
    view_state.applied_reflow = latest;
    // The answer to a request is numbered in the generation it was resolved in.
    // It is applied here, for the pane whether or not it is shown, before the
    // acknowledgement lets the PTY thread drop the log that translates it.
    settle_resolved_units(view_state, snap);
    if let Err(e) = input_tx.send(InputEvent::ReflowApplied(latest)) {
        debug!("could not acknowledge a reflow to the PTY thread: {e}");
    }
    followed
}

/// [`follow_reflow`] for every pane of every tab of a window, shown or not,
/// each against its own latest published snapshot.
///
/// Returns how many panes were not already current, that is, how many had a
/// reflow to follow.
pub fn follow_reflows_in_tabs(tabs: &mut TabManager) -> usize {
    let mut followed: usize = 0;
    let active_tab = tabs.active_index();
    for (index, tab) in tabs.iter_mut().enumerate() {
        let is_active_tab = index == active_tab;
        let active_pane = tab.active_pane;
        let Ok(panes) = tab.pane_tree.iter_panes_mut() else {
            continue;
        };
        for pane in panes {
            let snap = pane.arc_swap.load();
            if follow_reflow(&mut pane.view_state, &snap, &pane.input_tx) != ReflowFollow::Current {
                followed = followed.saturating_add(1);
            }
            // Only the pane that has the frame's input handling can offer its
            // selection to PRIMARY, and it is the pane the user is looking at.
            // For any other pane the answer widened a selection that was
            // already offered on release; offering it later could overwrite a
            // newer selection made elsewhere, or one the frame then clears.
            if !(is_active_tab && pane.id == active_pane) {
                pane.view_state.selection.primary_offer = PrimaryOffer::Settled;
            }
        }
    }
    followed
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    use crossbeam_channel::Receiver;
    use freminal_common::buffer_states::row_number::RowNumber;
    use freminal_terminal_emulator::{
        MAX_REFLOW_LOG_ENTRIES, ReflowGeneration, UnitText, interface::TerminalEmulator,
        io::SelectionShape,
    };

    use crate::gui::panes::PaneIdGenerator;
    use crate::gui::panes::copy_request::{CopyDestination, CopyPoll, SelectionAfterCopy};
    use crate::gui::search_engine::MATCH_CAP;
    use crate::gui::tabs::{Tab, TabId};
    use crate::gui::test_support::pane_with_input_rx;
    use crate::gui::view_state::RowResidency;

    /// 32 distinct characters, so a column identifies its character.
    const ALPHABET: &str = "abcdefghijklmnopqrstuvwxyz012345";

    /// Line `n` of the fixture text: `L` and a three-digit number, then the
    /// alphabet. 36 characters, so it fits a 40-column terminal in one row and
    /// wraps into two at 20 columns.
    fn fixture_line(n: usize) -> String {
        format!("L{n:03}{ALPHABET}")
    }

    /// A headless emulator `width` columns wide holding 100 fixture lines on a
    /// 10-row grid, so most of them are scrollback.
    fn emulator_with_lines(width: usize) -> TerminalEmulator {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        emu.handle_resize_event(width, 10, 8, 16);
        for n in 0..100 {
            emu.handle_incoming_data(format!("{}\r\n", fixture_line(n)).as_bytes());
        }
        emu
    }

    /// The row of `snap`'s buffer holding the first piece of fixture line `n`,
    /// found by its text. Not computed from `n`: a reflow renumbers rows, and
    /// the first resize of a fresh emulator already does.
    fn row_of_line(emu: &TerminalEmulator, snap: &TerminalSnapshot, n: usize) -> RowNumber {
        let label = format!("L{n:03}");
        (0..snap.total_rows)
            .map(|index| snap.row_number_at(index))
            .find(|&row| {
                emu.extract_selection_text(row, 0, row, 3, SelectionShape::Linear) == label
            })
            .unwrap_or_else(|| panic!("no row holds {label}"))
    }

    /// Character `idx` of fixture line `n`, where a terminal `width` columns
    /// wide has put it, as `snap` numbers rows.
    fn cell_of(
        emu: &TerminalEmulator,
        snap: &TerminalSnapshot,
        n: usize,
        idx: usize,
        width: usize,
    ) -> LogicalCell {
        LogicalCell {
            row: row_of_line(emu, snap, n).saturating_add(idx / width),
            col: idx % width,
        }
    }

    /// The text of the one cell `cell` names.
    fn text_at(emu: &TerminalEmulator, cell: LogicalCell) -> String {
        emu.extract_selection_text(
            cell.row,
            cell.col,
            cell.row,
            cell.col,
            SelectionShape::Linear,
        )
    }

    /// Character `idx` of fixture line `n`.
    fn char_of(n: usize, idx: usize) -> String {
        fixture_line(n)
            .chars()
            .nth(idx)
            .map(String::from)
            .unwrap_or_default()
    }

    /// The anchors every test holds, as `(fixture line, character index)`.
    /// Index 30 and 33 wrap onto a second row at 20 columns.
    const SELECTION_START: (usize, usize) = (42, 3);
    const SELECTION_END: (usize, usize) = (45, 30);
    const CLICK: (usize, usize) = (60, 7);
    const MENU: (usize, usize) = (61, 33);

    /// A pane's emulator and view state, and the channel its acknowledgements
    /// travel on.
    struct World {
        emu: TerminalEmulator,
        view: ViewState,
        width: usize,
        tx: Sender<InputEvent>,
        rx: Receiver<InputEvent>,
    }

    impl World {
        /// A pane `width` columns wide whose view state is up to date.
        fn new(width: usize) -> Self {
            let mut emu = emulator_with_lines(width);
            let (tx, rx) = crossbeam_channel::unbounded();
            let mut view = ViewState::new();
            view.applied_reflow = emu.build_snapshot().reflow_latest;
            Self {
                emu,
                view,
                width,
                tx,
                rx,
            }
        }

        fn snapshot(&mut self) -> TerminalSnapshot {
            self.emu.build_snapshot()
        }

        /// Hold the four anchors on the text named by the constants above.
        fn hold_anchors(&mut self, shape: SelectionShape) {
            let snap = self.snapshot();
            let at = |emu: &TerminalEmulator, (n, idx): (usize, usize)| {
                cell_of(emu, &snap, n, idx, self.width)
            };
            self.view.selection = SelectionState {
                anchor: Some(at(&self.emu, SELECTION_START)),
                end: Some(at(&self.emu, SELECTION_END)),
                is_selecting: false,
                shape,
                unit: None,
                pending_unit: None,
                edge_widening: None,
                primary_offer: PrimaryOffer::Settled,
            };
            self.view.last_click_pos = Some(at(&self.emu, CLICK));
            self.view.context_menu_cell = Some(at(&self.emu, MENU));
        }

        fn resize(&mut self, width: usize) {
            self.emu.handle_resize_event(width, 10, 8, 16);
            self.width = width;
        }

        fn follow(&mut self, snap: &TerminalSnapshot) -> ReflowFollow {
            follow_reflow(&mut self.view, snap, &self.tx)
        }

        /// Follow everything published and acknowledge it, as a frame and the
        /// PTY thread do between them.
        fn follow_and_acknowledge(&mut self) {
            let snap = self.snapshot();
            let _ = self.follow(&snap);
            self.emu.acknowledge_reflow(self.view.applied_reflow);
        }

        fn sent(&self) -> Vec<InputEvent> {
            self.rx.try_iter().collect()
        }

        /// Assert that every anchor is on the text it was placed on, at the
        /// snapshot's width, both by position and by reading the cell.
        fn assert_anchors_on_their_text(&self, snap: &TerminalSnapshot, shape: SelectionShape) {
            let width = snap.term_width;
            let check = |held: Option<LogicalCell>, what: &str, (n, idx): (usize, usize)| {
                let cell = held.unwrap_or_else(|| panic!("{what} was dropped"));
                assert_eq!(cell, cell_of(&self.emu, snap, n, idx, width), "{what}");
                assert_eq!(text_at(&self.emu, cell), char_of(n, idx), "{what}'s text");
            };
            check(
                self.view.selection.anchor,
                "selection anchor",
                SELECTION_START,
            );
            check(self.view.selection.end, "selection end", SELECTION_END);
            check(self.view.last_click_pos, "last click", CLICK);
            check(self.view.context_menu_cell, "context-menu cell", MENU);
            assert_eq!(
                self.view.selection.shape, shape,
                "the selection keeps its shape"
            );
        }
    }

    #[test]
    fn a_linear_selection_and_clicks_follow_a_narrowing_reflow() {
        let mut world = World::new(40);
        world.hold_anchors(SelectionShape::Linear);
        let untranslated_end = world.view.selection.end;

        world.resize(20);
        let snap = world.snapshot();
        assert_eq!(snap.term_width, 20);
        assert_eq!(world.follow(&snap), ReflowFollow::Followed);

        world.assert_anchors_on_their_text(&snap, SelectionShape::Linear);
        assert_ne!(
            untranslated_end.map(|cell| text_at(&world.emu, cell)),
            Some(char_of(SELECTION_END.0, SELECTION_END.1)),
            "fixture: the old row numbers name other text after the reflow"
        );
    }

    #[test]
    fn a_selection_unit_follows_a_reflow_with_the_selection() {
        let mut world = World::new(40);
        world.hold_anchors(SelectionShape::Linear);
        let (start, end) = (world.view.selection.anchor, world.view.selection.end);
        world.view.selection.unit = start.zip(end).map(|(start, end)| SelectionUnit {
            start,
            end,
            text: UnitText::Present,
        });

        world.resize(20);
        let snap = world.snapshot();
        assert_eq!(world.follow(&snap), ReflowFollow::Followed);

        world.assert_anchors_on_their_text(&snap, SelectionShape::Linear);
        let unit = world.view.selection.unit.expect("the unit is kept");
        assert_eq!(Some(unit.start), world.view.selection.anchor);
        assert_eq!(Some(unit.end), world.view.selection.end);
        assert_ne!(Some(unit.end), end, "fixture: the reflow moved the cell");
    }

    #[test]
    fn a_linear_selection_and_clicks_follow_a_widening_reflow() {
        let mut world = World::new(20);
        world.hold_anchors(SelectionShape::Linear);
        let untranslated_end = world.view.selection.end;

        world.resize(40);
        let snap = world.snapshot();
        assert_eq!(snap.term_width, 40);
        assert_eq!(world.follow(&snap), ReflowFollow::Followed);

        world.assert_anchors_on_their_text(&snap, SelectionShape::Linear);
        assert_ne!(
            untranslated_end.map(|cell| text_at(&world.emu, cell)),
            Some(char_of(SELECTION_END.0, SELECTION_END.1)),
            "fixture: the old row numbers name other text after the reflow"
        );
    }

    #[test]
    fn a_block_selection_follows_narrowing_and_widening_reflows() {
        let mut world = World::new(40);
        world.hold_anchors(SelectionShape::Block);

        world.resize(20);
        let narrow = world.snapshot();
        assert_eq!(world.follow(&narrow), ReflowFollow::Followed);
        world.assert_anchors_on_their_text(&narrow, SelectionShape::Block);

        world.resize(40);
        let wide = world.snapshot();
        assert_eq!(world.follow(&wide), ReflowFollow::Followed);
        world.assert_anchors_on_their_text(&wide, SelectionShape::Block);
    }

    /// A pane whose screen was cleared and shows a prompt on its top row, with
    /// blank rows under it. Returns it with the prompt's row and the last row
    /// of the screen, nine below it (a blank one, which a shrink drops first).
    fn world_with_a_prompt_over_blank_rows() -> (World, RowNumber, RowNumber) {
        let mut world = World::new(40);
        world.emu.handle_incoming_data(b"\x1b[2J\x1b[Hprompt");
        let snap = world.snapshot();
        let prompt = (0..snap.total_rows)
            .map(|index| snap.row_number_at(index))
            .find(|&row| {
                world
                    .emu
                    .extract_selection_text(row, 0, row, 5, SelectionShape::Linear)
                    == "prompt"
            })
            .expect("the prompt is on a row");
        (world, prompt, prompt.saturating_add(9))
    }

    #[test]
    fn a_selection_ending_on_a_dropped_row_is_cleared_by_a_height_only_resize() {
        let (mut world, prompt, blank) = world_with_a_prompt_over_blank_rows();
        world.view.selection = SelectionState {
            anchor: Some(LogicalCell {
                row: prompt,
                col: 0,
            }),
            end: Some(LogicalCell { row: blank, col: 4 }),
            is_selecting: false,
            shape: SelectionShape::Linear,
            unit: None,
            pending_unit: None,
            edge_widening: None,
            primary_offer: PrimaryOffer::Settled,
        };
        world.view.last_click_pos = Some(LogicalCell { row: blank, col: 1 });
        world.view.context_menu_cell = Some(LogicalCell {
            row: prompt,
            col: 2,
        });

        world.emu.handle_resize_event(40, 6, 8, 16);
        let snap = world.snapshot();
        assert_eq!(world.follow(&snap), ReflowFollow::Followed);

        assert_eq!(world.view.selection.anchor, None, "the selection is gone");
        assert_eq!(world.view.selection.end, None);
        assert_eq!(world.view.last_click_pos, None, "so is a click on that row");
        assert_eq!(
            world.view.context_menu_cell,
            Some(LogicalCell {
                row: prompt,
                col: 2
            }),
            "an anchor on a kept row stays"
        );
    }

    #[test]
    fn a_selection_unit_on_a_dropped_row_is_dropped_but_the_selection_is_kept() {
        let (mut world, prompt, blank) = world_with_a_prompt_over_blank_rows();
        let on_prompt = |col| LogicalCell { row: prompt, col };
        // The endpoints are on the surviving prompt row; the unit's far cell
        // is on a row the height-only resize removes.
        world.view.selection = SelectionState {
            anchor: Some(on_prompt(0)),
            end: Some(on_prompt(4)),
            is_selecting: false,
            shape: SelectionShape::Linear,
            unit: Some(SelectionUnit {
                start: on_prompt(0),
                end: LogicalCell { row: blank, col: 4 },
                text: UnitText::Present,
            }),
            pending_unit: None,
            edge_widening: None,
            primary_offer: PrimaryOffer::Settled,
        };

        world.emu.handle_resize_event(40, 6, 8, 16);
        let snap = world.snapshot();
        assert_eq!(world.follow(&snap), ReflowFollow::Followed);

        assert_eq!(world.view.selection.anchor, Some(on_prompt(0)));
        assert_eq!(world.view.selection.end, Some(on_prompt(4)));
        assert_eq!(world.view.selection.unit, None, "the unit's text is gone");
    }

    #[test]
    fn a_selection_on_kept_rows_survives_a_height_only_resize_unchanged() {
        let (mut world, prompt, _blank) = world_with_a_prompt_over_blank_rows();
        let held = SelectionState {
            anchor: Some(LogicalCell {
                row: prompt,
                col: 0,
            }),
            end: Some(LogicalCell {
                row: prompt,
                col: 5,
            }),
            is_selecting: false,
            shape: SelectionShape::Linear,
            unit: None,
            pending_unit: None,
            edge_widening: None,
            primary_offer: PrimaryOffer::Settled,
        };
        world.view.selection = held.clone();

        world.emu.handle_resize_event(40, 6, 8, 16);
        let snap = world.snapshot();
        assert_eq!(world.follow(&snap), ReflowFollow::Followed);

        assert_eq!(world.view.selection.anchor, held.anchor);
        assert_eq!(world.view.selection.end, held.end);
    }

    #[test]
    fn nothing_new_changes_and_sends_nothing() {
        let mut world = World::new(40);
        world.hold_anchors(SelectionShape::Linear);
        let snap = world.snapshot();
        let before = (
            world.view.selection.anchor,
            world.view.selection.end,
            world.view.last_click_pos,
            world.view.context_menu_cell,
            world.view.applied_reflow,
        );

        assert_eq!(world.follow(&snap), ReflowFollow::Current);

        assert_eq!(
            before,
            (
                world.view.selection.anchor,
                world.view.selection.end,
                world.view.last_click_pos,
                world.view.context_menu_cell,
                world.view.applied_reflow,
            )
        );
        assert!(world.sent().is_empty(), "no acknowledgement is sent");
    }

    #[test]
    fn a_followed_reflow_is_acknowledged_once() {
        let mut world = World::new(40);
        world.hold_anchors(SelectionShape::Linear);
        world.resize(20);
        let snap = world.snapshot();
        let latest = snap.reflow_latest;

        assert_eq!(world.follow(&snap), ReflowFollow::Followed);
        assert_eq!(world.view.applied_reflow, latest);
        let sent = world.sent();
        assert!(
            matches!(sent.as_slice(), [InputEvent::ReflowApplied(g)] if *g == latest),
            "exactly one acknowledgement of the latest generation: {sent:?}"
        );

        // The same snapshot again is the per-frame fast path.
        assert_eq!(world.follow(&snap), ReflowFollow::Current);
        assert!(world.sent().is_empty());
        world.assert_anchors_on_their_text(&snap, SelectionShape::Linear);
    }

    #[test]
    fn every_reflow_a_snapshot_skipped_is_applied() {
        let mut world = World::new(40);
        world.hold_anchors(SelectionShape::Linear);
        let applied = world.view.applied_reflow;
        // Three reflows happen before the pane sees a snapshot again.
        for width in [20, 30, 25] {
            world.resize(width);
        }
        let snap = world.snapshot();
        assert!(
            matches!(snap.reflow_since(applied), ReflowSince::Stages(s) if s.len() == 3),
            "fixture: three reflows were missed"
        );

        assert_eq!(world.follow(&snap), ReflowFollow::Followed);

        assert_eq!(snap.term_width, 25);
        world.assert_anchors_on_their_text(&snap, SelectionShape::Linear);
        let sent = world.sent();
        assert!(
            matches!(sent.as_slice(), [InputEvent::ReflowApplied(g)] if *g == snap.reflow_latest),
            "one acknowledgement covers all three: {sent:?}"
        );
    }

    #[test]
    fn a_gap_in_the_log_drops_every_anchor_and_still_acknowledges() {
        let mut world = World::new(40);
        world.hold_anchors(SelectionShape::Linear);
        let applied = world.view.applied_reflow;
        for i in 0..=MAX_REFLOW_LOG_ENTRIES {
            world.resize(20 + (i % 2) * 10);
        }
        let snap = world.snapshot();
        assert!(
            matches!(snap.reflow_since(applied), ReflowSince::Gap),
            "fixture: the log no longer reaches back"
        );

        assert_eq!(world.follow(&snap), ReflowFollow::Lost);

        assert_eq!(world.view.selection.anchor, None);
        assert_eq!(world.view.selection.end, None);
        assert_eq!(world.view.last_click_pos, None);
        assert_eq!(world.view.context_menu_cell, None);
        assert_eq!(world.view.applied_reflow, snap.reflow_latest);
        let sent = world.sent();
        assert!(
            matches!(sent.as_slice(), [InputEvent::ReflowApplied(g)] if *g == snap.reflow_latest),
            "the acknowledgement still goes out: {sent:?}"
        );
    }

    #[test]
    fn an_anchor_whose_text_is_gone_is_dropped_alone() {
        let mut world = World::new(40);
        world.hold_anchors(SelectionShape::Linear);
        // Row 0 was evicted before the reflow (the first resize of a fresh
        // emulator advances the row base), so it names no text.
        world.view.last_click_pos = Some(LogicalCell {
            row: RowNumber::ZERO,
            col: 0,
        });
        world.resize(20);
        let snap = world.snapshot();

        assert_eq!(world.follow(&snap), ReflowFollow::Followed);

        assert_eq!(world.view.last_click_pos, None);
        assert!(
            world.view.context_menu_cell.is_some(),
            "an anchor on retained text is kept"
        );
    }

    #[test]
    fn a_selection_with_an_endpoint_whose_text_is_gone_is_cleared() {
        let mut world = World::new(40);
        world.hold_anchors(SelectionShape::Linear);
        world.view.selection.end = Some(LogicalCell {
            row: RowNumber::ZERO,
            col: 0,
        });
        world.resize(20);
        let snap = world.snapshot();

        assert_eq!(world.follow(&snap), ReflowFollow::Followed);

        assert_eq!(world.view.selection.anchor, None);
        assert_eq!(world.view.selection.end, None);
    }

    /// Complete the copy `world` has in flight with a reply, and return what
    /// `poll` reports.
    fn complete_copy(world: &mut World) -> CopyPoll {
        let (reply_tx, reply_rx) = crossbeam_channel::unbounded::<String>();
        reply_tx.send("copied".to_owned()).unwrap();
        world
            .view
            .copy_request
            .poll(&reply_rx, Instant::now(), &mut world.view.selection)
            .clipboard
    }

    #[test]
    fn a_copy_in_flight_across_a_reflow_still_clears_the_translated_selection() {
        let mut world = World::new(40);
        world.hold_anchors(SelectionShape::Linear);
        world.view.copy_request.begin(
            CopyDestination::Clipboard,
            SelectionAfterCopy::ClearIfUnchanged(world.view.selection.clone()),
            Instant::now(),
        );
        world.resize(20);
        let snap = world.snapshot();
        assert_eq!(world.follow(&snap), ReflowFollow::Followed);
        assert!(world.view.selection.has_selection(), "fixture");

        assert_eq!(
            complete_copy(&mut world),
            CopyPoll::Copied(CopyDestination::Clipboard, "copied".to_owned())
        );

        assert!(
            !world.view.selection.has_selection(),
            "the held and the live selection were translated the same way"
        );
    }

    #[test]
    fn a_copy_in_flight_across_a_gap_leaves_a_later_selection_alone() {
        let mut world = World::new(40);
        world.hold_anchors(SelectionShape::Linear);
        world.view.copy_request.begin(
            CopyDestination::Clipboard,
            SelectionAfterCopy::ClearIfUnchanged(world.view.selection.clone()),
            Instant::now(),
        );
        for i in 0..=MAX_REFLOW_LOG_ENTRIES {
            world.resize(20 + (i % 2) * 10);
        }
        let snap = world.snapshot();
        assert_eq!(world.follow(&snap), ReflowFollow::Lost);

        // The user selects again before the reply arrives.
        world.hold_anchors(SelectionShape::Linear);
        let reselected = world.view.selection.clone();

        assert_eq!(
            complete_copy(&mut world),
            CopyPoll::Copied(CopyDestination::Clipboard, "copied".to_owned())
        );

        assert_eq!(world.view.selection.anchor, reselected.anchor);
        assert_eq!(world.view.selection.end, reselected.end);
    }

    /// A headless emulator `width` columns wide on a 10-row grid holding only
    /// three fixture lines: a young terminal, whose window is taller than its
    /// text.
    fn young_emulator(width: usize) -> TerminalEmulator {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        emu.handle_resize_event(width, 10, 8, 16);
        for n in 0..3 {
            emu.handle_incoming_data(format!("{}\r\n", fixture_line(n)).as_bytes());
        }
        emu
    }

    /// How many rows past the last row of `snap`'s buffer `row` lies.
    fn rows_past_the_end(snap: &TerminalSnapshot, row: RowNumber) -> Option<usize> {
        row.rows_after(snap.row_base)
            .and_then(|index| index.checked_sub(snap.total_rows))
    }

    /// Select All in a young terminal at `width` columns, then a reflow to
    /// `resize_to`: the selection still starts on the first line's first
    /// character and still ends the same distance past the last row, and so
    /// does a click below the text.
    fn assert_past_end_anchors_follow(width: usize, resize_to: usize) {
        let mut emu = young_emulator(width);
        let snap = emu.build_snapshot();
        let mut view = ViewState::new();
        view.applied_reflow = snap.reflow_latest;
        view.selection.select_all(&snap);
        let end = view.selection.end.expect("Select All sets an end");
        assert_eq!(
            end.residency(&snap),
            RowResidency::PastEnd,
            "fixture: a young terminal's Select All ends past the last row"
        );
        let click = LogicalCell {
            row: snap.row_number_at(snap.total_rows + 2),
            col: 5,
        };
        view.last_click_pos = Some(click);
        let end_distance = rows_past_the_end(&snap, end.row);
        let click_distance = rows_past_the_end(&snap, click.row);
        assert!(
            end_distance.is_some() && click_distance.is_some(),
            "fixture"
        );

        emu.handle_resize_event(resize_to, 10, 8, 16);
        let snap = emu.build_snapshot();
        let (tx, _rx) = crossbeam_channel::unbounded();
        assert_eq!(follow_reflow(&mut view, &snap, &tx), ReflowFollow::Followed);

        let anchor = view.selection.anchor.expect("the selection is kept");
        assert_eq!(anchor, cell_of(&emu, &snap, 0, 0, resize_to));
        assert_eq!(text_at(&emu, anchor), "L");
        let end = view.selection.end.expect("the selection keeps its end");
        assert_eq!(end.residency(&snap), RowResidency::PastEnd);
        assert_eq!(rows_past_the_end(&snap, end.row), end_distance);
        let click = view.last_click_pos.expect("the click is kept");
        assert_eq!(click.residency(&snap), RowResidency::PastEnd);
        assert_eq!(rows_past_the_end(&snap, click.row), click_distance);
    }

    #[test]
    fn select_all_and_a_click_past_the_last_row_follow_a_narrowing_reflow() {
        assert_past_end_anchors_follow(40, 20);
    }

    #[test]
    fn select_all_and_a_click_past_the_last_row_follow_a_widening_reflow() {
        assert_past_end_anchors_follow(20, 40);
    }

    #[test]
    fn a_column_in_blank_space_is_kept_on_the_grid() {
        let mut world = World::new(40);
        world.hold_anchors(SelectionShape::Linear);
        world.emu.handle_incoming_data(b"short\r\n");
        let snap = world.snapshot();
        let short = (0..snap.total_rows)
            .map(|index| snap.row_number_at(index))
            .find(|&row| {
                world
                    .emu
                    .extract_selection_text(row, 0, row, 4, SelectionShape::Linear)
                    == "short"
            })
            .expect("the short line is in the buffer");
        // Column 39 of a five-character line is blank space past its text.
        world.view.last_click_pos = Some(LogicalCell {
            row: short,
            col: 39,
        });
        world.resize(20);
        let snap = world.snapshot();

        assert_eq!(world.follow(&snap), ReflowFollow::Followed);

        let held = world.view.last_click_pos.expect("the click is kept");
        assert_eq!(held.col, 19, "brought back to the last column of the grid");
        assert_eq!(
            text_at(&world.emu, LogicalCell { col: 0, ..held }),
            "s",
            "and still on the short line's row"
        );
    }

    /// A pane showing `emu`'s latest snapshot in a tab of its own.
    fn tab_showing(
        ids: &mut PaneIdGenerator,
        tab_id: TabId,
        emu: &mut TerminalEmulator,
    ) -> (Tab, Receiver<InputEvent>) {
        let (pane, rx) = pane_with_input_rx(ids.next_id(), emu.build_snapshot());
        (Tab::new(tab_id, pane), rx)
    }

    #[test]
    fn a_pane_that_is_not_shown_owes_no_primary_offer_after_the_follow() {
        let mut ids = PaneIdGenerator::new(0);
        let mut hidden_emu = emulator_with_lines(40);
        let mut shown_emu = emulator_with_lines(40);
        let (hidden_tab, _hidden_rx) = tab_showing(&mut ids, TabId::first(), &mut hidden_emu);
        let (shown_tab, _shown_rx) = tab_showing(&mut ids, TabId::offset(1), &mut shown_emu);
        let mut tabs = TabManager::new(hidden_tab);
        tabs.add_tab(shown_tab);
        assert_eq!(tabs.active_index(), 1, "fixture");
        for tab in tabs.iter_mut() {
            let pane = tab
                .pane_tree
                .iter_panes_mut()
                .ok()
                .and_then(|panes| panes.into_iter().next())
                .expect("one pane");
            pane.view_state.selection.primary_offer = PrimaryOffer::Owed;
        }

        let _ = follow_reflows_in_tabs(&mut tabs);

        let owed: Vec<PrimaryOffer> = tabs
            .iter_mut()
            .map(|tab| {
                tab.pane_tree
                    .iter_panes_mut()
                    .ok()
                    .and_then(|panes| panes.into_iter().next())
                    .map(|pane| pane.view_state.selection.primary_offer)
                    .expect("one pane")
            })
            .collect();
        assert_eq!(owed, [PrimaryOffer::Settled, PrimaryOffer::Owed]);
    }

    #[test]
    fn panes_in_hidden_tabs_follow_reflows_too() {
        let mut ids = PaneIdGenerator::new(0);
        let mut hidden_emu = emulator_with_lines(40);
        let mut shown_emu = emulator_with_lines(40);
        let (hidden_tab, hidden_rx) = tab_showing(&mut ids, TabId::first(), &mut hidden_emu);
        let (shown_tab, shown_rx) = tab_showing(&mut ids, TabId::offset(1), &mut shown_emu);
        let mut tabs = TabManager::new(hidden_tab);
        // Adding a tab switches to it, so the first tab is the hidden one.
        tabs.add_tab(shown_tab);
        assert_eq!(tabs.active_index(), 1, "fixture");

        // Each pane holds a selection on line 42..45 at the width it has.
        for (tab, emu) in tabs.iter_mut().zip([&mut hidden_emu, &mut shown_emu]) {
            let snap = emu.build_snapshot();
            let pane = tab
                .pane_tree
                .iter_panes_mut()
                .ok()
                .and_then(|panes| panes.into_iter().next())
                .expect("one pane");
            pane.view_state.applied_reflow = snap.reflow_latest;
            pane.view_state.selection = SelectionState {
                anchor: Some(cell_of(
                    emu,
                    &snap,
                    SELECTION_START.0,
                    SELECTION_START.1,
                    40,
                )),
                end: Some(cell_of(emu, &snap, SELECTION_END.0, SELECTION_END.1, 40)),
                ..SelectionState::default()
            };
        }

        // Both emulators reflow several times; each pane's snapshot is
        // published and nothing draws either of them.
        for (tab, emu) in tabs.iter_mut().zip([&mut hidden_emu, &mut shown_emu]) {
            for width in [20, 30, 25] {
                emu.handle_resize_event(width, 10, 8, 16);
            }
            let snap = emu.build_snapshot();
            let pane = tab
                .pane_tree
                .iter_panes_mut()
                .ok()
                .and_then(|panes| panes.into_iter().next())
                .expect("one pane");
            pane.arc_swap.store(std::sync::Arc::new(snap));
        }

        follow_reflows_in_tabs(&mut tabs);

        for ((tab, emu), rx) in tabs
            .iter_mut()
            .zip([&mut hidden_emu, &mut shown_emu])
            .zip([&hidden_rx, &shown_rx])
        {
            let snap = emu.build_snapshot();
            let pane = tab
                .pane_tree
                .iter_panes_mut()
                .ok()
                .and_then(|panes| panes.into_iter().next())
                .expect("one pane");
            let selection = &pane.view_state.selection;
            let (anchor, end) = (
                selection.anchor.expect("anchor kept"),
                selection.end.expect("end kept"),
            );
            assert_eq!(
                anchor,
                cell_of(emu, &snap, SELECTION_START.0, SELECTION_START.1, 25)
            );
            assert_eq!(
                text_at(emu, anchor),
                char_of(SELECTION_START.0, SELECTION_START.1)
            );
            assert_eq!(
                end,
                cell_of(emu, &snap, SELECTION_END.0, SELECTION_END.1, 25)
            );
            assert_eq!(text_at(emu, end), char_of(SELECTION_END.0, SELECTION_END.1));
            let sent: Vec<InputEvent> = rx.try_iter().collect();
            assert!(
                matches!(sent.as_slice(), [InputEvent::ReflowApplied(g)] if *g == snap.reflow_latest),
                "acknowledged: {sent:?}"
            );
        }
    }

    /// The search corpus is cut from the buffer the emulator has now, and the
    /// search numbers its matches from the corpus's own base row.
    fn matches_for(
        emu: &mut TerminalEmulator,
        search: &mut crate::gui::view_state::SearchState,
        snap: &TerminalSnapshot,
    ) -> Vec<crate::gui::search_engine::MatchSpan> {
        let corpus = emu.internal.handler.search_corpus(0);
        // The pane has followed as far as the buffer the corpus is cut from.
        let applied = snap.reflow_latest;
        let _ = search.step_corpus(
            Some(corpus),
            snap.extent(),
            snap.output_generation,
            applied,
            10.0,
        );
        assert!(
            search.needs_refresh(),
            "a new corpus makes the search re-run"
        );
        assert_eq!(
            search.last_known_extent,
            Some(snap.extent()),
            "corpus accepted"
        );
        search.settle(applied);
        search.matches.clone()
    }

    /// A pane whose open search holds a match for fixture line 42, found in a
    /// real corpus, with a corpus request just made.
    fn world_with_a_search_match() -> World {
        let mut world = World::new(40);
        world.view.search_state = crate::gui::view_state::SearchState {
            is_open: true,
            query: "L042".to_owned(),
            ..crate::gui::view_state::SearchState::default()
        };
        let snap = world.snapshot();
        let found = matches_for(&mut world.emu, &mut world.view.search_state, &snap);
        assert_eq!(found.len(), 1, "fixture");
        world.view.search_state.last_corpus_request_at = Some(10.0);
        // The real cut's time would decide what a re-wrap has to wait.
        world.view.search_state.last_cut_cost = Duration::ZERO;
        world
    }

    /// Between a reflow and the throttled corpus refresh the old matches name
    /// rows that now hold other text. They are dropped when the reflow is
    /// followed, and the next frame asks for a corpus without waiting out the
    /// throttle.
    #[test]
    fn a_followed_reflow_drops_stale_search_highlights_and_refreshes_at_once() {
        let mut world = world_with_a_search_match();
        let stale_row = world.view.search_state.matches[0].row;

        world.resize(20);
        let snap = world.snapshot();
        assert_eq!(world.follow(&snap), ReflowFollow::Followed);

        let search = &mut world.view.search_state;
        assert!(
            search.matches.iter().all(|m| m.row != stale_row),
            "no highlight is left on the pre-reflow row: {:?}",
            search.matches
        );
        assert_eq!(search.matches, Vec::new());
        assert_eq!(
            search.step_corpus(
                None,
                snap.extent(),
                snap.output_generation,
                ReflowGeneration::ZERO,
                10.01
            ),
            crate::gui::view_state::CorpusRequest::Send,
            "a request goes out inside the throttle that follows the last one"
        );

        let found = matches_for(&mut world.emu, &mut world.view.search_state, &snap);
        assert_eq!(
            found.iter().map(|m| m.row).collect::<Vec<_>>(),
            vec![row_of_line(&world.emu, &snap, 42)],
            "the re-run finds the text where it is now"
        );
    }

    /// What becomes of a corpus reply cut before a renumbering the pane has
    /// followed since.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum LateCorpus {
        Dropped,
        CarriedForward,
    }

    /// A hidden pane is followed but never drawn, so a corpus reply cut before
    /// the renumbering sits in its channel until the pane is shown again. Run
    /// the exchange around `renumber`: a request is made, the reply is cut,
    /// the renumbering is published and followed, then the stale reply arrives.
    fn stale_corpus_reply_after(renumber: impl FnOnce(&mut World), expected: LateCorpus) {
        use crate::gui::view_state::CorpusRequest;

        let mut world = world_with_a_search_match();
        world.emu.handle_incoming_data(b"more output\r\n");
        let snap = world.snapshot();
        let applied = world.view.applied_reflow;
        assert_eq!(
            world.view.search_state.step_corpus(
                None,
                snap.extent(),
                snap.output_generation,
                applied,
                11.0
            ),
            CorpusRequest::Send,
            "fixture: a request is in flight"
        );
        let stale = world.emu.internal.handler.search_corpus(0);
        let stale_extent = stale.extent;

        renumber(&mut world);
        let snap = world.snapshot();
        assert!(
            snap.reflow_latest > stale.reflow,
            "fixture: the renumbering was published"
        );
        assert_eq!(world.follow(&snap), ReflowFollow::Followed);
        let applied = world.view.applied_reflow;

        let first = world.view.search_state.step_corpus(
            Some(stale),
            snap.extent(),
            snap.output_generation,
            applied,
            11.01,
        );
        if expected == LateCorpus::CarriedForward {
            assert_eq!(
                world.view.search_state.last_known_extent,
                Some(stale_extent),
                "the splices followed lead on from the reply"
            );
            world.view.search_state.settle(applied);
            let line_42 = row_of_line(&world.emu, &snap, 42);
            assert_eq!(
                world
                    .view
                    .search_state
                    .matches
                    .iter()
                    .map(|m| m.row)
                    .collect::<Vec<_>>(),
                vec![line_42]
            );
            return;
        }
        assert_eq!(
            world.view.search_state.last_known_extent, None,
            "the reply predates the followed renumbering and is not accepted"
        );
        let request = match first {
            CorpusRequest::RetryAfter(_) => world.view.search_state.step_corpus(
                None,
                snap.extent(),
                snap.output_generation,
                applied,
                11.3,
            ),
            other => other,
        };
        assert_eq!(request, CorpusRequest::Send, "a fresh request goes out");

        let fresh = world.emu.internal.handler.search_corpus(0);
        let extent = fresh.extent;
        let _ = world.view.search_state.step_corpus(
            Some(fresh),
            snap.extent(),
            snap.output_generation,
            applied,
            11.31,
        );
        assert_eq!(world.view.search_state.last_known_extent, Some(extent));
    }

    #[test]
    fn a_corpus_cut_before_a_followed_resize_reflow_is_dropped() {
        stale_corpus_reply_after(|world| world.resize(20), LateCorpus::Dropped);
    }

    #[test]
    fn a_corpus_cut_before_a_followed_scroll_splice_is_carried_forward() {
        stale_corpus_reply_after(
            |world| world.emu.handle_incoming_data(b"\x1b[2+T"),
            LateCorpus::CarriedForward,
        );
    }

    /// With no reflow to follow the search is untouched.
    #[test]
    fn a_current_pane_keeps_its_search_matches() {
        let mut world = world_with_a_search_match();
        let snap = world.snapshot();

        assert_eq!(world.follow(&snap), ReflowFollow::Current);

        assert_eq!(world.view.search_state.matches.len(), 1);
        assert!(world.view.search_state.last_known_extent.is_some());
    }

    /// A pane that lost the log (no chain to translate through) drops its
    /// search matches too.
    #[test]
    fn a_lost_reflow_drops_search_matches() {
        let mut world = world_with_a_search_match();
        for i in 0..=MAX_REFLOW_LOG_ENTRIES {
            world.resize(20 + (i % 2) * 10);
        }
        let snap = world.snapshot();

        assert_eq!(world.follow(&snap), ReflowFollow::Lost);

        assert_eq!(world.view.search_state.matches, Vec::new());
    }

    /// Search matches are recomputed, not translated: a reflow changes the
    /// buffer extent, which makes the cached corpus stale, and the re-run
    /// numbers the matches from the reflowed buffer. This runs the same
    /// `SearchState` calls the widget makes, over corpora cut
    /// from a real emulator; the widget's request round trip is not driven.
    #[test]
    fn search_matches_are_recomputed_onto_the_reflowed_rows() {
        let mut emu = emulator_with_lines(40);
        let mut search = crate::gui::view_state::SearchState {
            is_open: true,
            query: "L042".to_owned(),
            ..crate::gui::view_state::SearchState::default()
        };
        let before = emu.build_snapshot();
        let first = matches_for(&mut emu, &mut search, &before);
        assert_eq!(
            first.iter().map(|m| m.row).collect::<Vec<_>>(),
            vec![row_of_line(&emu, &before, 42)],
            "fixture"
        );

        emu.handle_resize_event(20, 10, 8, 16);
        let after = emu.build_snapshot();
        assert!(
            search.corpus_is_stale(after.extent(), after.output_generation),
            "the reflow alone makes the cached corpus stale"
        );
        assert!(matches!(
            search.step_corpus(
                None,
                after.extent(),
                after.output_generation,
                ReflowGeneration::ZERO,
                10.0
            ),
            crate::gui::view_state::CorpusRequest::Send
        ));

        let second = matches_for(&mut emu, &mut search, &after);
        let line_42 = row_of_line(&emu, &after, 42);
        assert_eq!(
            second
                .iter()
                .map(|m| (m.row, m.col_start))
                .collect::<Vec<_>>(),
            vec![(line_42, 0)]
        );
        assert_ne!(second[0].row, first[0].row, "the match moved with its text");
        assert_eq!(
            emu.extract_selection_text(second[0].row, 0, second[0].row, 3, SelectionShape::Linear),
            "L042"
        );
    }

    /// The row whose first characters are `label`, or `None` if no row holds it.
    fn row_starting_with(
        emu: &TerminalEmulator,
        snap: &TerminalSnapshot,
        label: &str,
    ) -> Option<RowNumber> {
        let last = label.chars().count().saturating_sub(1);
        (0..snap.total_rows)
            .map(|index| snap.row_number_at(index))
            .find(|&row| {
                emu.extract_selection_text(row, 0, row, last, SelectionShape::Linear) == label
            })
    }

    /// Select the whole of `label`, which must start a row, as a linear
    /// selection.
    fn select_row_text(world: &mut World, label: &str) -> RowNumber {
        let snap = world.snapshot();
        let row = row_starting_with(&world.emu, &snap, label).expect("the text is on a row");
        world.view.selection = SelectionState {
            anchor: Some(LogicalCell { row, col: 0 }),
            end: Some(LogicalCell {
                row,
                col: label.chars().count().saturating_sub(1),
            }),
            is_selecting: false,
            shape: SelectionShape::Linear,
            unit: None,
            ..SelectionState::default()
        };
        row
    }

    /// The text the held selection names, or `None` if it has no two ends.
    fn selected_text(world: &World) -> Option<String> {
        let (anchor, end) = (world.view.selection.anchor?, world.view.selection.end?);
        Some(world.emu.extract_selection_text(
            anchor.row,
            anchor.col,
            end.row,
            end.col,
            SelectionShape::Linear,
        ))
    }

    /// A pane with a status line on the bottom row of a 10-row grid, a scroll
    /// region over the nine rows above it, and the cursor on the region's
    /// bottom row.
    fn world_with_a_status_line() -> World {
        let mut world = World::new(40);
        world
            .emu
            .handle_incoming_data(b"\x1b[10;1HSTATUS\x1b[1;9r\x1b[9;1H");
        let snap = world.snapshot();
        world.view.applied_reflow = snap.reflow_latest;
        world
    }

    #[test]
    fn a_selection_on_a_status_line_follows_line_feeds_at_the_region_bottom() {
        let mut world = world_with_a_status_line();
        let before = select_row_text(&mut world, "STATUS");

        world.emu.handle_incoming_data(b"\n\n\n");
        let snap = world.snapshot();
        assert_eq!(world.follow(&snap), ReflowFollow::Followed);

        let after = row_starting_with(&world.emu, &snap, "STATUS").expect("the status line");
        assert_ne!(after, before, "fixture: the line feeds renumbered the row");
        assert_eq!(
            world.view.selection.anchor.map(|cell| cell.row),
            Some(after)
        );
        assert_eq!(world.view.selection.end.map(|cell| cell.row), Some(after));
        assert_eq!(selected_text(&world).as_deref(), Some("STATUS"));
    }

    /// A pane whose last three screen rows (`L098`, `L099` and the blank row
    /// under it) an unscroll of three lines removes, holding a selection on
    /// the given fixture line.
    fn unscroll_three(world: &mut World, selected: &str) -> ReflowFollow {
        select_row_text(world, selected);
        world.emu.handle_incoming_data(b"\x1b[3+T");
        let snap = world.snapshot();
        world.follow(&snap)
    }

    #[test]
    fn a_selection_on_rows_removed_by_an_unscroll_is_dropped() {
        let mut world = World::new(40);

        assert_eq!(unscroll_three(&mut world, "L099"), ReflowFollow::Followed);

        assert_eq!(world.view.selection.anchor, None);
        assert_eq!(world.view.selection.end, None);
    }

    #[test]
    fn a_selection_on_scrollback_pulled_in_by_an_unscroll_is_kept() {
        let mut world = World::new(40);

        assert_eq!(unscroll_three(&mut world, "L089"), ReflowFollow::Followed);

        assert!(world.view.selection.has_selection());
        assert_eq!(selected_text(&world).as_deref(), Some("L089"));
    }

    /// Open the search on `query` in `world` and find its matches in a real
    /// corpus, with a corpus request just made at time 10.
    fn search_for(world: &mut World, query: &str) {
        world.view.search_state = crate::gui::view_state::SearchState {
            is_open: true,
            query: query.to_owned(),
            ..crate::gui::view_state::SearchState::default()
        };
        let snap = world.snapshot();
        let _ = matches_for(&mut world.emu, &mut world.view.search_state, &snap);
        world.view.search_state.last_corpus_request_at = Some(10.0);
    }

    /// The text each of `world`'s search matches names, in order.
    fn match_texts(world: &World) -> Vec<String> {
        world
            .view
            .search_state
            .matches
            .iter()
            .map(|m| {
                world.emu.extract_selection_text(
                    m.row,
                    m.col_start,
                    m.row,
                    m.col_end,
                    SelectionShape::Linear,
                )
            })
            .collect()
    }

    /// A pane with a match on the first row and one on a status line below a
    /// scroll region, the first row's text being scrolled off by line feeds.
    fn world_with_matches_around_a_region() -> World {
        let mut world = World::new(40);
        world
            .emu
            .handle_incoming_data(b"\x1b[1;1HSTATA\x1b[10;1HSTATUS\x1b[1;9r\x1b[9;1H");
        let snap = world.snapshot();
        world.view.applied_reflow = snap.reflow_latest;
        search_for(&mut world, "STAT");
        assert_eq!(match_texts(&world), vec!["STAT", "STAT"], "fixture");
        world
    }

    #[test]
    fn a_splice_only_follow_translates_search_matches_and_keeps_the_focus() {
        let mut world = world_with_matches_around_a_region();
        world.view.search_state.current_match = 1;
        let before = world.view.search_state.matches.clone();

        world.emu.handle_incoming_data(b"\n\n\n");
        let snap = world.snapshot();
        assert_eq!(world.follow(&snap), ReflowFollow::Followed);

        let search = &world.view.search_state;
        assert_eq!(search.matches.len(), 2, "no match lost");
        assert_ne!(
            search.matches[1].row, before[1].row,
            "fixture: the status line was renumbered"
        );
        assert_eq!(search.current_match, 1, "the focus did not move");
        let focused = search.current().expect("a focused match");
        assert_eq!(
            row_starting_with(&world.emu, &snap, "STATUS"),
            Some(focused.row),
            "the focused match is still on the status line"
        );
        assert_eq!(match_texts(&world), vec!["STAT", "STAT"]);
    }

    #[test]
    fn a_match_on_a_row_an_unscroll_removed_is_dropped() {
        let mut world = World::new(40);
        search_for(&mut world, "L09");
        let all = match_texts(&world);
        assert_eq!(all.len(), 10, "fixture: L090 to L099");
        // Focus L098, one of the bottom rows the unscroll removes.
        world.view.search_state.current_match = 8;

        world.emu.handle_incoming_data(b"\x1b[3+T");
        let snap = world.snapshot();
        assert_eq!(world.follow(&snap), ReflowFollow::Followed);

        let search = &world.view.search_state;
        assert_eq!(search.matches.len(), 8, "L098 and L099 are gone");
        assert!(
            search.matches.iter().all(|m| {
                row_starting_with(&world.emu, &snap, "L098") != Some(m.row)
                    && row_starting_with(&world.emu, &snap, "L099") != Some(m.row)
            }),
            "{:?}",
            search.matches
        );
        let focused = search.current().expect("a focused match");
        assert_eq!(
            row_starting_with(&world.emu, &snap, "L097"),
            Some(focused.row),
            "with no survivor after it, the focus lands on the last one"
        );
    }

    #[test]
    fn the_search_translation_budget_is_met_exactly_and_not_past() {
        assert!(within_search_budget(0, usize::MAX));
        assert!(within_search_budget(SEARCH_TRANSLATION_BUDGET, 1));
        assert!(!within_search_budget(SEARCH_TRANSLATION_BUDGET + 1, 1));
        assert!(within_search_budget(SEARCH_TRANSLATION_BUDGET / 4, 4));
        assert!(!within_search_budget(SEARCH_TRANSLATION_BUDGET / 4 + 1, 4));
        assert!(!within_search_budget(usize::MAX, usize::MAX));
    }

    #[test]
    fn a_splice_only_follow_past_the_search_budget_drops_the_matches_for_a_fresh_search() {
        let mut world = world_with_matches_around_a_region();
        // The status line's match, which the scroll renumbers.
        let span = world.view.search_state.matches[1];
        world.view.search_state.matches = vec![span; SEARCH_TRANSLATION_BUDGET + 1];

        world.emu.handle_incoming_data(b"\n\n\n");
        let snap = world.snapshot();
        assert_eq!(world.follow(&snap), ReflowFollow::Followed);

        let search = &mut world.view.search_state;
        assert_eq!(search.matches, Vec::new(), "too many to translate");
        assert!(!search.found_nothing());
        assert_eq!(
            search.last_corpus_request_at,
            Some(10.0),
            "the refresh throttle is kept"
        );
        assert_eq!(
            search.step_corpus(
                None,
                snap.extent(),
                snap.output_generation,
                snap.reflow_latest,
                10.3
            ),
            crate::gui::view_state::CorpusRequest::Send,
            "a fresh search follows"
        );
    }

    /// A full set of matches, half on each of the two real ones. The half on the
    /// status line is what scrolls of the region renumber.
    fn fill_matches_to_the_cap(world: &mut World) {
        let both = world.view.search_state.matches.clone();
        world.view.search_state.matches = both
            .iter()
            .flat_map(|&span| vec![span; MATCH_CAP / 2])
            .collect();
    }

    /// The reflow log entries published since the pane last followed, and the
    /// stages in them.
    fn missed(world: &World, snap: &TerminalSnapshot) -> (usize, usize) {
        let ReflowSince::Stages(stages) = snap.reflow_since(world.view.applied_reflow) else {
            panic!("fixture: the log reaches back to the pane");
        };
        (
            stages.len(),
            stages.iter().map(|stage| stage.stage_count()).sum(),
        )
    }

    /// A flood leaves a pane a full log to follow in one frame. Its scrolls
    /// make one stage between them, which is what translating the matches
    /// costs.
    #[test]
    fn many_published_scrolls_followed_at_once_keep_a_full_set_of_matches() {
        let mut world = world_with_matches_around_a_region();
        fill_matches_to_the_cap(&mut world);

        for _ in 0..MAX_REFLOW_LOG_ENTRIES + 4 {
            world.emu.handle_incoming_data(b"\n");
            let _ = world.snapshot();
        }
        let snap = world.snapshot();
        let (_, stages) = missed(&world, &snap);
        assert!(
            !within_search_budget(MATCH_CAP / 2, stages),
            "fixture: {stages} stages counted one by one are past the budget"
        );
        assert_eq!(world.follow(&snap), ReflowFollow::Followed);

        let matches = &world.view.search_state.matches;
        assert_eq!(matches.len(), MATCH_CAP, "none dropped");
        assert_eq!(
            row_starting_with(&world.emu, &snap, "STATA"),
            Some(matches[0].row)
        );
        assert_eq!(
            row_starting_with(&world.emu, &snap, "STATUS"),
            Some(matches[MATCH_CAP - 1].row)
        );
    }

    /// Scrolls and unscrolls in turn do not merge, so each is a step of its
    /// own for every match.
    #[test]
    fn stages_that_do_not_merge_past_the_search_budget_drop_the_matches() {
        let mut world = world_with_matches_around_a_region();
        fill_matches_to_the_cap(&mut world);

        for _ in 0..3 {
            world.emu.handle_incoming_data(b"\n");
            let _ = world.snapshot();
            world.emu.handle_incoming_data(b"\x1b[1+T");
            let _ = world.snapshot();
        }
        let snap = world.snapshot();
        let mut merged = ReflowRemap::default();
        let ReflowSince::Stages(stages) = snap.reflow_since(world.view.applied_reflow) else {
            panic!("fixture: the log reaches back to the pane");
        };
        for stage in stages {
            merged.chain(stage.clone());
        }
        assert!(
            !within_search_budget(MATCH_CAP / 2, merged.stage_count()),
            "fixture: {} stages after merging",
            merged.stage_count()
        );
        assert_eq!(world.follow(&snap), ReflowFollow::Followed);

        assert_eq!(world.view.search_state.matches, Vec::new());
    }

    /// The limit is on the work done. Matches in scrollback are not carried, so
    /// however many there are, they cost nothing and are kept, through stages
    /// that would be far past the limit if they counted.
    #[test]
    fn matches_above_the_splices_do_not_count_against_the_search_budget() {
        let mut world = World::new(40);
        // With the one on the status line, as many matches as a search keeps.
        let history = format!("{}\r\n", "z".repeat(40)).repeat(MATCH_CAP / 40 - 1);
        world.emu.handle_incoming_data(history.as_bytes());
        world.emu.handle_incoming_data("z".repeat(39).as_bytes());
        world.emu.handle_incoming_data("\r\n".repeat(20).as_bytes());
        world
            .emu
            .handle_incoming_data(b"\x1b[10;1Hz status\x1b[1;9r\x1b[9;1H");
        let snap = world.snapshot();
        world.view.applied_reflow = snap.reflow_latest;
        search_for(&mut world, "z");
        let before = world.view.search_state.matches.clone();
        assert_eq!(before.len(), MATCH_CAP, "fixture");
        world.view.search_state.current_match = MATCH_CAP - 1;

        // Scrolls and unscrolls in turn, which do not merge.
        for batch in [&b"\n"[..], b"\x1b[1+T", b"\n", b"\x1b[1+T", b"\n"] {
            world.emu.handle_incoming_data(batch);
            let _ = world.snapshot();
        }
        let snap = world.snapshot();
        let mut merged = ReflowRemap::default();
        let ReflowSince::Stages(stages) = snap.reflow_since(world.view.applied_reflow) else {
            panic!("fixture: the log reaches back to the pane");
        };
        for stage in stages {
            merged.chain(stage.clone());
        }
        assert!(
            !within_search_budget(MATCH_CAP, merged.stage_count()),
            "fixture: {} stages after merging",
            merged.stage_count()
        );
        assert_eq!(world.follow(&snap), ReflowFollow::Followed);

        let shown = world.view.search_state.matches.clone();
        assert_eq!(shown.len(), MATCH_CAP, "none dropped");
        assert_eq!(world.view.search_state.current_match, MATCH_CAP - 1);
        assert_ne!(
            shown[MATCH_CAP - 1].row,
            before[MATCH_CAP - 1].row,
            "fixture: the status line was renumbered"
        );
        // What a search of the buffer as it is now finds.
        search_for(&mut world, "z");
        assert_eq!(shown, world.view.search_state.matches);
    }

    #[test]
    fn a_splice_only_follow_within_the_search_budget_translates_the_matches() {
        let mut world = world_with_matches_around_a_region();
        let [above, below] = [0, 1].map(|i| world.view.search_state.matches[i]);
        // One scroll batch is one stage, so the matches it renumbers are the
        // budget met exactly. As many again above it are not counted.
        let mut matches = vec![above; SEARCH_TRANSLATION_BUDGET];
        matches.resize(2 * SEARCH_TRANSLATION_BUDGET, below);
        world.view.search_state.matches = matches;

        world.emu.handle_incoming_data(b"\n\n\n");
        let snap = world.snapshot();
        assert_eq!(world.follow(&snap), ReflowFollow::Followed);

        let matches = &world.view.search_state.matches;
        assert_eq!(matches.len(), 2 * SEARCH_TRANSLATION_BUDGET);
        assert_eq!(matches[0], above);
        assert_eq!(
            row_starting_with(&world.emu, &snap, "STATUS"),
            Some(matches[SEARCH_TRANSLATION_BUDGET].row)
        );
    }

    #[test]
    fn one_match_past_the_search_budget_is_dropped_whatever_is_above_it() {
        let mut world = world_with_matches_around_a_region();
        let [above, below] = [0, 1].map(|i| world.view.search_state.matches[i]);
        let mut matches = vec![above; SEARCH_TRANSLATION_BUDGET];
        matches.resize(2 * SEARCH_TRANSLATION_BUDGET + 1, below);
        world.view.search_state.matches = matches;

        world.emu.handle_incoming_data(b"\n\n\n");
        let snap = world.snapshot();
        assert_eq!(world.follow(&snap), ReflowFollow::Followed);

        assert_eq!(world.view.search_state.matches, Vec::new());
    }

    #[test]
    fn a_splice_only_follow_keeps_the_corpus_refresh_throttle() {
        let mut world = world_with_matches_around_a_region();

        world.emu.handle_incoming_data(b"\n\n\n");
        let snap = world.snapshot();
        assert_eq!(world.follow(&snap), ReflowFollow::Followed);

        let search = &mut world.view.search_state;
        assert_eq!(search.last_corpus_request_at, Some(10.0));
        assert!(
            matches!(
                search.step_corpus(
                    None,
                    snap.extent(),
                    snap.output_generation,
                    ReflowGeneration::ZERO,
                    10.01
                ),
                crate::gui::view_state::CorpusRequest::RetryAfter(_)
            ),
            "a request inside the throttle is held back"
        );
        assert!(matches!(
            search.step_corpus(
                None,
                snap.extent(),
                snap.output_generation,
                ReflowGeneration::ZERO,
                10.3
            ),
            crate::gui::view_state::CorpusRequest::Send
        ));
    }

    /// [`world_with_matches_around_a_region`] with a finished answer, holding a
    /// third match, numbered before a scroll the pane has not followed yet.
    fn world_with_an_answer_about_to_be_overtaken() -> World {
        let mut world = world_with_matches_around_a_region();
        world.emu.handle_incoming_data(b"\x1b[3;1HSTATB\x1b[9;1H\n");
        world.follow_and_acknowledge();

        let snap = world.snapshot();
        let corpus = world.emu.internal.handler.search_corpus(0);
        let applied = world.view.applied_reflow;
        let search = &mut world.view.search_state;
        let _ = search.step_corpus(
            Some(corpus),
            snap.extent(),
            snap.output_generation,
            applied,
            11.0,
        );
        let deadline = Instant::now() + Duration::from_secs(30);
        while search.waiting_answer.is_none() {
            assert!(Instant::now() < deadline, "no answer");
            // Behind the answer's generation, so that it is taken in and left.
            search.advance_search(ReflowGeneration::ZERO);
            std::thread::yield_now();
        }
        assert_eq!(search.matches.len(), 2, "the answer is not in yet");
        world
    }

    /// Scroll twice more, follow, and check the shown matches moved with their
    /// text.
    fn scroll_and_follow_the_shown_matches(world: &mut World) -> TerminalSnapshot {
        let before = world.view.search_state.matches.clone();
        world.emu.handle_incoming_data(b"\n\n");
        let snap = world.snapshot();
        assert_eq!(world.follow(&snap), ReflowFollow::Followed);
        assert_ne!(
            world.view.search_state.matches[1].row, before[1].row,
            "fixture: the status line was renumbered"
        );
        assert_eq!(match_texts(world), vec!["STAT", "STAT"]);
        snap
    }

    #[test]
    fn a_late_answer_is_brought_to_where_the_shown_matches_moved() {
        let mut world = world_with_an_answer_about_to_be_overtaken();
        let snap = scroll_and_follow_the_shown_matches(&mut world);
        let shown = world.view.search_state.matches.clone();

        world.view.search_state.advance_search(snap.reflow_latest);

        assert!(world.view.search_state.waiting_answer.is_none());
        assert_eq!(match_texts(&world), vec!["STAT", "STAT", "STAT"]);
        let matches = &world.view.search_state.matches;
        assert_eq!((matches[0], matches[2]), (shown[0], shown[1]));
    }

    /// Put `above` copies of the waiting answer's first match, in scrollback,
    /// ahead of `below` copies of its last, on the status line, in its place.
    fn resize_waiting_answer(world: &mut World, above: usize, below: usize) {
        let answer = world.view.search_state.waiting_answer.as_mut();
        let Some(Ok(results)) = answer.map(|answer| answer.outcome.as_mut()) else {
            panic!("fixture: an answer is waiting");
        };
        let last = results.matches[results.matches.len() - 1];
        let mut matches = vec![results.matches[0]; above];
        matches.resize(above + below, last);
        results.matches = matches;
    }

    /// Follow two more lines and take in the waiting answer, which is one
    /// stage behind, with `below` of its matches to carry. Returns the matches
    /// shown before and after it is taken in.
    fn take_in_an_overtaken_answer(below: usize) -> (Vec<MatchSpan>, Vec<MatchSpan>) {
        let mut world = world_with_an_answer_about_to_be_overtaken();
        resize_waiting_answer(&mut world, SEARCH_TRANSLATION_BUDGET, below);
        let snap = scroll_and_follow_the_shown_matches(&mut world);
        let shown = world.view.search_state.matches.clone();

        world.view.search_state.advance_search(snap.reflow_latest);

        assert!(world.view.search_state.waiting_answer.is_none());
        (shown, world.view.search_state.matches.clone())
    }

    #[test]
    fn an_answer_with_the_search_budget_of_matches_to_carry_is_taken_in() {
        let (shown, taken) = take_in_an_overtaken_answer(SEARCH_TRANSLATION_BUDGET);

        assert_eq!(taken.len(), 2 * SEARCH_TRANSLATION_BUDGET);
        assert_eq!(taken[0], shown[0]);
        assert_eq!(taken[SEARCH_TRANSLATION_BUDGET], shown[1]);
    }

    #[test]
    fn a_dropped_answer_leaves_the_shown_matches_moved() {
        let (shown, taken) = take_in_an_overtaken_answer(SEARCH_TRANSLATION_BUDGET + 1);

        assert_eq!(taken, shown);
    }

    #[test]
    fn a_resize_still_invalidates_the_search_and_resets_the_focus() {
        let mut world = world_with_matches_around_a_region();
        world.view.search_state.current_match = 1;

        world.resize(20);
        let snap = world.snapshot();
        assert_eq!(world.follow(&snap), ReflowFollow::Followed);

        let search = &mut world.view.search_state;
        assert_eq!(search.matches, Vec::new());
        assert_eq!(search.current_match, 0);
        assert_eq!(
            search.last_corpus_request_at,
            Some(10.0),
            "the cost spacing still counts from the last request"
        );
        assert_eq!(
            search.step_corpus(
                None,
                snap.extent(),
                snap.output_generation,
                ReflowGeneration::ZERO,
                10.01
            ),
            crate::gui::view_state::CorpusRequest::Send
        );
    }

    /// The output a flood publishes between two frames can be more snapshots
    /// than the reflow log has entries, so that it folds splices together. The
    /// generation of a corpus already cut must survive that, or a search never
    /// finishes while the flood lasts.
    fn a_corpus_survives_a_flood(batches_before_cut: usize) {
        let mut world = world_with_matches_around_a_region();
        world.follow_and_acknowledge();
        let applied = world.view.applied_reflow;
        // A frame has asked for a corpus; the PTY thread serves it after
        // `batches_before_cut` more batches of output.
        world.view.search_state.buffer_request_state =
            crate::gui::view_state::BufferRequestState::Pending;
        world.view.search_state.requested_reflow = applied;
        world.view.search_state.matches.clear();
        for _ in 0..batches_before_cut {
            world.emu.handle_incoming_data(b"\n");
            let _ = world.snapshot();
        }
        let corpus = world.emu.internal.handler.search_corpus(0);
        assert!(corpus.reflow >= applied);
        for _ in 0..MAX_REFLOW_LOG_ENTRIES + 2 {
            world.emu.handle_incoming_data(b"\n");
            let _ = world.snapshot();
        }

        let snap = world.snapshot();
        assert_eq!(world.follow(&snap), ReflowFollow::Followed);
        let applied = world.view.applied_reflow;
        let extent = corpus.extent;
        let _ = world.view.search_state.step_corpus(
            Some(corpus),
            snap.extent(),
            snap.output_generation,
            applied,
            11.01,
        );
        assert_eq!(
            world.view.search_state.last_known_extent,
            Some(extent),
            "the corpus cut before the flood is used"
        );
        // Owed even when the extent is that of the corpus already searched.
        world.view.search_state.searched_extent = None;
        world.view.search_state.settle(applied);
        assert_eq!(match_texts(&world), vec!["STAT", "STAT"]);
    }

    #[test]
    fn a_corpus_cut_as_the_pane_follows_survives_a_flood() {
        a_corpus_survives_a_flood(0);
    }

    #[test]
    fn a_corpus_cut_after_more_output_survives_a_flood() {
        a_corpus_survives_a_flood(1);
    }

    #[test]
    fn a_selection_survives_a_flood_of_published_batches_the_pane_did_not_follow() {
        let mut world = world_with_a_status_line();
        let before = select_row_text(&mut world, "STATUS");
        let applied = world.view.applied_reflow;

        // Twice the log's capacity in published batches, none followed.
        for _ in 0..2 * MAX_REFLOW_LOG_ENTRIES {
            world.emu.handle_incoming_data(b"\n");
            let _ = world.snapshot();
        }
        let snap = world.snapshot();
        assert!(
            matches!(snap.reflow_since(applied), ReflowSince::Stages(_)),
            "the pane's generation is the start of the oldest entry, so folding keeps a chain"
        );

        assert_eq!(world.follow(&snap), ReflowFollow::Followed);

        let after = row_starting_with(&world.emu, &snap, "STATUS").expect("the status line");
        assert_ne!(after, before, "fixture: the flood renumbered the row");
        assert_eq!(
            world.view.selection.anchor.map(|cell| cell.row),
            Some(after)
        );
        assert_eq!(selected_text(&world).as_deref(), Some("STATUS"));
    }

    #[test]
    fn a_full_screen_flood_records_nothing_and_leaves_a_selection_alone() {
        let mut world = World::new(40);
        world.hold_anchors(SelectionShape::Linear);
        let held = world.view.selection.clone();

        for n in 100..400 {
            world
                .emu
                .handle_incoming_data(format!("{}\r\n", fixture_line(n)).as_bytes());
            let _ = world.snapshot();
        }
        let snap = world.snapshot();

        assert_eq!(world.follow(&snap), ReflowFollow::Current);
        assert_eq!(world.view.selection.anchor, held.anchor);
        assert_eq!(world.view.selection.end, held.end);
        assert!(world.sent().is_empty(), "nothing is acknowledged");
    }
}
