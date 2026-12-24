// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What a shell asks the terminal to do when the user clicks in its prompt.
//!
//! The request rides on an OSC 133 `A` or `N` marker. A shell asks in one of
//! two ways, and [`PromptClickRequest`] names the result.

use super::row_number::RowNumber;

/// How the row of a click event is numbered.
///
/// Follows the `click_events=` option in the "Notes for shell developers" of
/// kitty's shell-integration documentation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClickEventRows {
    /// `click_events=1` — the row is the pointer's absolute screen row.
    Absolute,
    /// `click_events=2` — the row is relative to the top line of the prompt
    /// the click landed in.
    PromptRelative,
}

/// Which key presses a `cl=` click is turned into.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorKeySet {
    /// The pane's ordinary Left and Right keys, as its key encoder writes
    /// them. What the semantic-prompts proposal specifies.
    Arrows,
    /// `freminal_move_keys=1`: a private Left/Right pair that freminal's own
    /// shell integration binds to move-only cursor actions, so a click never
    /// runs the user's own arrow-key bindings. Honoured only on a marker from
    /// freminal's own shell integration.
    FreminalPrivate,
}

/// What the shell that emitted a prompt marker wants a click in its prompt
/// to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptClickRequest {
    /// `cl=<value>` on the semantic-prompts proposal's `A` or `N` marker: the
    /// terminal turns the click into cursor-key presses. The proposal lets a
    /// terminal treat every value as `line`, so the value is not kept.
    CursorKeys(CursorKeySet),
    /// `click_events=1|2` (kitty's "Notes for shell developers"): the shell
    /// handles the click itself, and the terminal sends it a click event.
    ClickEvents(ClickEventRows),
}

/// A cell of the primary screen, named by its logical row number and its
/// column, so it keeps meaning the same cell as rows scroll and reflow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PromptCell {
    /// The cell's row.
    pub row: RowNumber,
    /// The cell's 0-indexed column. A column equal to the width of the row
    /// means "after the last cell of that row": the cell the next print
    /// would take, which is on the next row.
    pub col: usize,
}

/// Where the prompt a click may land in is, and what its shell asked for.
///
/// The handler keeps one for the emitter whose markers act in the pane, and
/// the snapshot publishes a copy. Its rows follow the buffer through every
/// resize, so a consumer resolves them against the snapshot it holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PromptClickTarget {
    /// What the prompt's `A` or `N` asked a click to do.
    pub request: PromptClickRequest,
    /// The row the cursor was on when the prompt's marker arrived.
    pub prompt_row: RowNumber,
    /// The cell the cursor was on when the input began (the `B` marker), if
    /// that marker has arrived since the prompt started. When the prompt had
    /// filled its row (the cursor held a pending wrap), the column is the
    /// row's width: the input starts after the row's last cell.
    pub input_start: Option<PromptCell>,
}
