// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What a shell asks the terminal to do when the user clicks in its prompt.
//!
//! The request rides on an OSC 133 `A` or `N` marker. A shell asks in one of
//! two ways, and [`PromptClickRequest`] names the result.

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

/// What the shell that emitted a prompt marker wants a click in its prompt
/// to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptClickRequest {
    /// `cl=<value>` on the semantic-prompts proposal's `A` or `N` marker: the
    /// terminal turns the click into cursor-key presses. The proposal lets a
    /// terminal treat every value as `line`, so the value is not kept.
    CursorKeys,
    /// `click_events=1|2` (kitty's "Notes for shell developers"): the shell
    /// handles the click itself, and the terminal sends it a click event.
    ClickEvents(ClickEventRows),
}
