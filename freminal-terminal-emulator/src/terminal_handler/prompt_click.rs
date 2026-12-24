// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The prompt a click may land in, kept up to date from OSC 133 markers.
//!
//! The handler holds one [`PromptClickTarget`]: the request the newest acting
//! `A` or `N` carried, the row it arrived on, and where the input began (the
//! `B` marker). The snapshot publishes a copy, and the GUI turns a click into
//! cursor movement from it.
//!
//! The target holds logical row numbers, which scrolling and scrollback
//! eviction leave alone, so only a resize or a splice renumbers them. Those
//! go through [`TerminalHandler::remap_prompt_click`].
//!
//! The input start's column may equal the width of its row: the prompt filled
//! the row and the input begins after the last cell, on the next row.
//! [`ReflowRemap::map_cell`] translates a cell by its offset in the logical
//! line, so a column one past the last cell maps to the cell that follows it
//! (the start of the next piece), or, at the end of the line's text, to the
//! column just past the last piece's cells. Both keep the meaning, so no
//! adjustment is needed.

use freminal_buffer::buffer::{ReflowRemap, WrapState};
use freminal_common::buffer_states::{
    ftcs::PromptKind,
    prompt_click::{PromptCell, PromptClickRequest, PromptClickTarget},
};

use super::TerminalHandler;

impl TerminalHandler {
    /// The prompt a click may land in, if the shell asked for one.
    #[must_use]
    pub const fn prompt_click(&self) -> Option<PromptClickTarget> {
        self.prompt_click
    }

    /// An `A` or `N` arrived: replace the target with its request and the
    /// cursor's row, or clear it when the marker asks for nothing.
    ///
    /// The right-aligned kind (`k=r`) annotates the prompt already described
    /// and leaves the target alone.
    pub(super) fn note_prompt_request(
        &mut self,
        kind: PromptKind,
        click: Option<PromptClickRequest>,
    ) {
        if kind == PromptKind::Right {
            return;
        }
        let prompt_row = self.buffer.cursor_row_number();
        self.prompt_click = click.map(|request| PromptClickTarget {
            request,
            prompt_row,
            input_start: None,
        });
    }

    /// A `B` or `I` arrived: the input begins at the cursor's cell, or just
    /// after it when the cursor holds a pending wrap (the prompt filled the
    /// row, so the input starts one column past it).
    pub(super) fn note_prompt_input_start(&mut self) {
        let row = self.buffer.cursor_row_number();
        let x = self.buffer.cursor_screen_pos().x;
        let col = match self.buffer.wrap_state() {
            WrapState::Settled => x,
            WrapState::Pending => x.saturating_add(1),
        };
        if let Some(target) = self.prompt_click.as_mut() {
            target.input_start = Some(PromptCell { row, col });
        }
    }

    /// Forget the target: the prompt it described is over, or belongs to an
    /// emitter whose markers no longer act.
    pub(super) const fn clear_prompt_click(&mut self) {
        self.prompt_click = None;
    }

    /// Carry the target's rows through a row translation.
    ///
    /// A prompt row that is gone takes the whole target with it; an input
    /// start that is gone only loses itself.
    pub(super) fn remap_prompt_click(&mut self, remap: &ReflowRemap) {
        let Some(target) = self.prompt_click.as_mut() else {
            return;
        };
        let Some(prompt_row) = remap.map_start(target.prompt_row) else {
            self.prompt_click = None;
            return;
        };
        target.prompt_row = prompt_row;
        target.input_start = target
            .input_start
            .and_then(|cell| remap.map_cell(cell.row, cell.col))
            .map(|(row, col)| PromptCell { row, col });
    }
}
