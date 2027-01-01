// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Keeping a shell's open prompt across a full reset.
//!
//! A full reset clears the screen and forgets the OSC 133 state, but the
//! shell's line editor still believes its prompt is on screen and positions
//! the cursor with moves relative to where it thinks the prompt is. This
//! module copies the prompt's rows out before the reset
//! ([`TerminalHandler::capture_prompt_for_reset`]) and writes them back at the
//! top of the cleared screen afterwards
//! ([`TerminalHandler::restore_prompt_after_reset`]), so the prompt, whatever
//! has been typed after it, and the cursor's place in it are where the shell
//! expects them. Nothing is sent to the child: the shell is never told.
//!
//! Only a prompt that has not reached `C` is restored. Without an open
//! prompt block (no shell integration, or a command running) the terminal
//! does not guess what is on screen, and the reset stays a plain reset.
//!
//! # The source of truth for the phase
//!
//! The phase comes from the innermost open command block, not from
//! [`FtcsState`]. `FtcsState` is one value for the whole terminal: a `D` for
//! a nested block, or a marker that names no open block, moves it while an
//! outer block is still open, and it carries no row. The block carries the
//! rows the restore has to translate, so the two cannot be allowed to
//! disagree about which prompt is being restored. After a restore the state
//! is set from the block that was re-opened, so they agree again.

use std::sync::Arc;

use freminal_buffer::{
    buffer::{CapturedRows, RestoreOutcome, WrapState},
    row::RowJoin,
};
use freminal_common::buffer_states::{
    buffer_type::BufferType,
    ftcs::{FtcsState, MarkerKey, MarkerOrigin, ShellIntegrationPresence},
    modes::declrmm::Declrmm,
};

use super::TerminalHandler;

/// How far the shell got with the prompt that was open at the reset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptPhase {
    /// `A` was seen and `B` was not: the prompt is being drawn
    /// ([`FtcsState::InPrompt`]).
    Prompt,
    /// `B` was seen and `C` was not: the user is typing the command
    /// ([`FtcsState::InCommand`]).
    Command,
}

/// The open prompt of a shell, copied out for [`TerminalHandler::restore_prompt_after_reset`].
///
/// Every position in it is relative to the prompt's first row, so it means the
/// same thing wherever the rows are put back.
#[derive(Debug, Clone)]
pub struct PromptRestore {
    /// The prompt's first row and everything the shell drew below it: through
    /// the furthest of the cursor's logical line, the row `B` was seen on, and
    /// the last row below the cursor that shows anything.
    rows: CapturedRows,
    /// The cursor's row, counted from the prompt's first row.
    cursor_row: usize,
    /// The cursor's column.
    cursor_column: usize,
    /// Whether the cursor held a pending wrap: a print had reached the last
    /// column and the next character wraps first.
    wrap_state: WrapState,
    /// The key of the block that was open.
    key: MarkerKey,
    /// How far the prompt had got.
    phase: PromptPhase,
    /// The row `B` was seen on, counted from the prompt's first row.
    command_start_row: Option<usize>,
    /// The working directory the block was opened with.
    cwd: Option<Arc<str>>,
}

impl PromptRestore {
    /// How far the shell got with the prompt that was captured.
    #[must_use]
    pub const fn phase(&self) -> PromptPhase {
        self.phase
    }

    /// The number of rows captured.
    #[must_use]
    pub const fn row_count(&self) -> usize {
        self.rows.row_count()
    }

    /// The cursor's `(row, column)`, the row counted from the prompt's first row.
    #[must_use]
    pub const fn cursor(&self) -> (usize, usize) {
        (self.cursor_row, self.cursor_column)
    }

    /// The marker key of the block that was open.
    #[must_use]
    pub const fn key(&self) -> &MarkerKey {
        &self.key
    }
}

impl TerminalHandler {
    /// Copy out the open prompt, if there is one to keep across a reset.
    ///
    /// Returns `Some` only when all of these hold:
    ///
    /// - the primary screen is active (on the alternate screen a program owns
    ///   the display, not a shell prompt);
    /// - the scroll region is the whole screen and left/right margins are off
    ///   (inside a region the prompt's rows are not where its row numbers say);
    /// - the innermost open command block has not reached `C`;
    /// - the block's first row is on the visible screen and the cursor is at
    ///   or below it.
    ///
    /// The rows run from the block's first row through the furthest of: the
    /// last row of the logical line holding the cursor (wrapped continuation
    /// rows below the cursor included), the row `B` was seen on, and the last
    /// row below the cursor that holds anything but default blanks. The
    /// restored block's command-start row therefore lies inside the rows.
    /// Images and placements are not part of the copy.
    #[must_use]
    pub fn capture_prompt_for_reset(&self) -> Option<PromptRestore> {
        if self.buffer.kind() != BufferType::Primary {
            return None;
        }
        // Inside a scroll region the rows do not follow the scroll the way the
        // block's row numbers do, so which rows make up the prompt is a guess.
        let last_row = self.buffer.terminal_height().saturating_sub(1);
        if self.buffer.scroll_region() != (0, last_row)
            || self.buffer.is_declrmm_enabled() == Declrmm::Enabled
        {
            return None;
        }
        let block = self
            .buffer
            .command_blocks()
            .iter()
            .rev()
            .find(|block| block.is_open())?;
        if block.output_start_row.is_some() {
            return None;
        }
        // The phase follows the translated offset: a `B` that arrived above
        // the prompt's first row has no place in the restored rows, so the
        // prompt comes back without it.
        let command_start_row = block
            .command_start_row
            .and_then(|row| row.rows_after(block.prompt_start_row));
        let phase = if command_start_row.is_some() {
            PromptPhase::Command
        } else {
            PromptPhase::Prompt
        };

        let cursor_index = self.buffer.row_index_of(self.buffer.cursor_row_number())?;
        let prompt_index = self.buffer.row_index_of(block.prompt_start_row)?;
        let cursor_row = cursor_index.checked_sub(prompt_index)?;
        let cursor = self.buffer.cursor_screen_pos();
        // The prompt is on the visible screen when the rows between it and
        // the cursor fit above the cursor's screen row.
        let first = cursor.y.checked_sub(cursor_row)?;
        // The furthest of: the end of the cursor's logical line, the row `B`
        // was seen on, and the last row below the cursor that shows anything.
        // The shell redraws only the lines it thinks changed, so what it drew
        // below the cursor (the rest of a multi-line command, a completion
        // list) has to come back with the prompt.
        let mut last = self.last_row_of_logical_line(cursor.y);
        if let Some(offset) = command_start_row {
            last = last.max(first + offset);
        }
        if let Some(row) = self.buffer.last_non_blank_screen_row(cursor.y + 1) {
            last = last.max(row);
        }
        let rows = self.buffer.capture_visible_rows(first, last)?;

        Some(PromptRestore {
            rows,
            cursor_row,
            cursor_column: cursor.x,
            wrap_state: self.buffer.wrap_state(),
            key: block.key.clone(),
            phase,
            command_start_row,
            cwd: block.cwd.clone(),
        })
    }

    /// The last screen row of the logical line that screen row `row` is on:
    /// `row` itself, then every row below it that continues the line.
    fn last_row_of_logical_line(&self, row: usize) -> usize {
        let mut last = row;
        while let Some(index) = self.buffer.screen_row_index(last + 1)
            && self
                .buffer
                .rows()
                .get(index)
                .is_some_and(|next| next.join == RowJoin::ContinueLogicalLine)
        {
            last += 1;
        }
        last
    }

    /// Put a captured prompt back after a full reset.
    ///
    /// Call it straight after [`Self::full_reset`], while the primary screen
    /// is active. The rows go to the top of the screen, the cursor goes to its
    /// place in them, and the command block is opened again at the first row
    /// with the key and phase it had, as the `A` (and `B`) markers would have
    /// opened it there. When the width is not the one the rows were captured
    /// at, nothing is restored and nothing is re-opened.
    ///
    /// Nothing is announced: no command event, no notification, and nothing is
    /// written to the child. A prompt that was freminal's own latches the pane
    /// as a received `A` would; one from another emitter leaves the latch as
    /// the reset left it.
    ///
    /// The re-opened block's start time is the time of the restore, not of the
    /// original prompt. Nothing reads it before `C` (a running command is
    /// timed from `C`), so it is not carried over.
    ///
    /// A cursor that held a pending wrap (a print had reached the last column)
    /// comes back on the last column with the wrap still pending, so the next
    /// character the shell prints wraps as it would have. The wrap state comes
    /// back as it was, but the auto-wrap mode is the reset's (on): a prompt
    /// captured with auto-wrap off wraps where it would have overwritten the
    /// last column.
    pub fn restore_prompt_after_reset(&mut self, restore: PromptRestore) {
        if self.buffer.kind() != BufferType::Primary {
            return;
        }
        if self.buffer.restore_rows_at_top(&restore.rows) == RestoreOutcome::WidthChanged {
            return;
        }

        // The block records the row the cursor is on, so the cursor goes to
        // each marker's row in turn.
        self.buffer.set_cursor_pos(Some(0), Some(0));
        self.buffer.mark_prompt_row();
        let _id = self
            .buffer
            .start_command_block(restore.cwd, restore.key.clone());
        self.ftcs_state = FtcsState::InPrompt;
        if restore.phase == PromptPhase::Command {
            if let Some(row) = restore.command_start_row {
                self.buffer.set_cursor_pos(Some(0), Some(row));
                self.buffer.mark_command_start_row(&restore.key);
            }
            self.ftcs_state = FtcsState::InCommand;
        }
        if restore.key.origin == MarkerOrigin::Freminal {
            self.shell_integration_presence = ShellIntegrationPresence::Active;
        }
        self.buffer
            .set_cursor_pos(Some(restore.cursor_column), Some(restore.cursor_row));
        // Placing the cursor settled any pending wrap; put back the one it had.
        self.buffer.set_wrap_state(restore.wrap_state);
    }
}

#[cfg(test)]
mod tests {
    use freminal_common::{
        buffer_states::{
            command_block::CommandStatus,
            ftcs::{FtcsState, MarkerKey, ShellIntegrationPresence, parse_ftcs_params},
            mode::Mode,
            modes::{declrmm::Declrmm, xtextscrn::XtExtscrn},
            osc::AnsiOscType,
            terminal_output::TerminalOutput,
        },
        pty_write::PtyWrite,
    };

    use super::{PromptPhase, PromptRestore};
    use crate::terminal_handler::TerminalHandler;
    use freminal_buffer::{
        buffer::WrapState,
        row::{LineWidth, RowJoin},
    };

    const KEY: &str = "freminal-100";

    fn marker(handler: &mut TerminalHandler, body: &[u8]) {
        let marker = parse_ftcs_params(body).expect("a marker parses");
        handler.handle_osc(&AnsiOscType::Ftcs(marker));
    }

    fn newline(handler: &mut TerminalHandler) {
        handler.process_outputs(&[TerminalOutput::CarriageReturn, TerminalOutput::Newline]);
    }

    fn row_text(handler: &TerminalHandler, screen_row: usize) -> String {
        let buffer = handler.buffer();
        let Some(index) = buffer.screen_row_index(screen_row) else {
            return String::new();
        };
        let text: String = buffer.rows()[index]
            .cells()
            .iter()
            .filter(|cell| !cell.is_continuation())
            .map(|cell| cell.into_utf8(buffer.clusters()))
            .collect();
        text.trim_end().to_string()
    }

    /// A shell prompt `$ ` on the next free row, freminal's markers, then
    /// `typed` as the user's input.
    fn prompt_with_input(handler: &mut TerminalHandler, typed: &str) {
        marker(handler, format!("A;aid={KEY}").as_bytes());
        handler.handle_data(b"$ ");
        marker(handler, format!("B;aid={KEY}").as_bytes());
        handler.handle_data(typed.as_bytes());
    }

    /// A handler with two lines of earlier output and a prompt with `typed`
    /// after it.
    fn handler_at_a_prompt(typed: &str) -> TerminalHandler {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_data(b"first");
        newline(&mut handler);
        handler.handle_data(b"second");
        newline(&mut handler);
        prompt_with_input(&mut handler, typed);
        handler
    }

    #[test]
    fn no_markers_captures_nothing() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_data(b"$ abc");
        assert!(handler.capture_prompt_for_reset().is_none());
    }

    #[test]
    fn a_running_command_captures_nothing() {
        let mut handler = handler_at_a_prompt("abc");
        marker(&mut handler, format!("C;aid={KEY}").as_bytes());
        assert!(handler.capture_prompt_for_reset().is_none());
    }

    #[test]
    fn a_finished_command_captures_nothing() {
        let mut handler = handler_at_a_prompt("abc");
        marker(&mut handler, format!("C;aid={KEY}").as_bytes());
        marker(&mut handler, format!("D;0;aid={KEY}").as_bytes());
        assert!(handler.capture_prompt_for_reset().is_none());
    }

    #[test]
    fn the_alternate_screen_captures_nothing() {
        let mut handler = handler_at_a_prompt("abc");
        handler.process_outputs(&[TerminalOutput::Mode(Mode::XtExtscrn(XtExtscrn::Alternate))]);
        assert!(handler.buffer().is_alternate_screen());
        assert!(handler.capture_prompt_for_reset().is_none());
    }

    #[test]
    fn a_prompt_with_typed_text_is_captured_in_the_command_phase() {
        let handler = handler_at_a_prompt("abc");
        let restore = handler.capture_prompt_for_reset().expect("an open prompt");

        assert_eq!(restore.phase(), PromptPhase::Command);
        assert_eq!(restore.row_count(), 1);
        assert_eq!(restore.cursor(), (0, 5));
        assert_eq!(restore.key(), &MarkerKey::freminal(KEY));
    }

    #[test]
    fn a_prompt_with_no_command_start_is_captured_in_the_prompt_phase() {
        let mut handler = TerminalHandler::new(80, 24);
        marker(&mut handler, format!("A;aid={KEY}").as_bytes());
        handler.handle_data(b"$ ");
        let restore = handler.capture_prompt_for_reset().expect("an open prompt");

        assert_eq!(restore.phase(), PromptPhase::Prompt);
        assert_eq!(restore.cursor(), (0, 2));
    }

    #[test]
    fn a_multi_line_prompt_is_captured_whole() {
        let mut handler = TerminalHandler::new(80, 24);
        marker(&mut handler, format!("A;aid={KEY}").as_bytes());
        handler.handle_data(b"~/src");
        newline(&mut handler);
        handler.handle_data(b"$ ");
        marker(&mut handler, format!("B;aid={KEY}").as_bytes());
        handler.handle_data(b"ls");
        let restore = handler.capture_prompt_for_reset().expect("an open prompt");

        assert_eq!(restore.row_count(), 2);
        assert_eq!(restore.cursor(), (1, 4));
        assert_eq!(restore.command_start_row, Some(1));
    }

    #[test]
    fn a_prompt_that_scrolled_into_scrollback_captures_nothing() {
        let mut handler = TerminalHandler::new(80, 4);
        prompt_with_input(&mut handler, "abc");
        for _ in 0..6 {
            newline(&mut handler);
        }
        assert!(handler.capture_prompt_for_reset().is_none());
    }

    #[test]
    fn a_wrapped_input_line_is_captured_below_the_cursor_too() {
        let mut handler = TerminalHandler::new(20, 5);
        prompt_with_input(&mut handler, &"x".repeat(30));
        // CUP is one-based: row 1, column 5.
        handler.handle_cursor_pos(Some(5), Some(1));

        let restore = handler.capture_prompt_for_reset().expect("an open prompt");
        assert_eq!(restore.cursor(), (0, 4));
        assert_eq!(restore.row_count(), 2);
    }

    /// Everything a round trip must put back, checked on the same handler.
    fn round_trip(mut handler: TerminalHandler) -> (TerminalHandler, PromptRestore) {
        let restore = handler.capture_prompt_for_reset().expect("an open prompt");
        handler.full_reset();
        handler.restore_prompt_after_reset(restore.clone());
        (handler, restore)
    }

    #[test]
    fn the_prompt_and_the_cursor_come_back_at_the_top() {
        let (handler, _) = round_trip(handler_at_a_prompt("abc"));

        assert_eq!(row_text(&handler, 0), "$ abc");
        assert_eq!(row_text(&handler, 1), "");
        let cursor = handler.buffer().cursor_screen_pos();
        assert_eq!((cursor.x, cursor.y), (5, 0));
        assert_eq!(handler.ftcs_state(), FtcsState::InCommand);
    }

    #[test]
    fn a_prompt_phase_restore_leaves_the_state_in_prompt() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_data(b"output");
        newline(&mut handler);
        marker(&mut handler, format!("A;aid={KEY}").as_bytes());
        handler.handle_data(b"$ ");
        let (handler, _) = round_trip(handler);

        assert_eq!(handler.ftcs_state(), FtcsState::InPrompt);
        let block = &handler.buffer().command_blocks()[0];
        assert_eq!(block.command_start_row, None);
    }

    #[test]
    fn a_wrapped_line_comes_back_with_its_cursor_where_it_was() {
        let mut handler = TerminalHandler::new(20, 5);
        prompt_with_input(&mut handler, &"x".repeat(30));
        handler.handle_cursor_pos(Some(5), Some(1));
        let (handler, _) = round_trip(handler);

        assert_eq!(row_text(&handler, 0), format!("$ {}", "x".repeat(18)));
        assert_eq!(row_text(&handler, 1), "x".repeat(12));
        let cursor = handler.buffer().cursor_screen_pos();
        assert_eq!((cursor.x, cursor.y), (4, 0));
    }

    #[test]
    fn the_reopened_block_closes_with_its_status() {
        // More lines than the screen holds, so the prompt is captured from a
        // buffer that has scrollback.
        let mut handler = TerminalHandler::new(80, 4);
        for _ in 0..10 {
            handler.handle_data(b"output");
            newline(&mut handler);
        }
        prompt_with_input(&mut handler, "abc");
        assert!(
            handler
                .buffer()
                .screen_row_index(0)
                .is_some_and(|top| top > 0),
            "setup: scrollback exists"
        );
        let (mut handler, _) = round_trip(handler);
        let top = handler
            .buffer()
            .screen_row_index(0)
            .expect("screen row 0 exists");
        let row0 = handler.buffer().row_number_at(top);
        let block = handler
            .buffer()
            .open_command_block(&MarkerKey::freminal(KEY))
            .expect("the block is open again");
        assert_eq!(block.prompt_start_row, row0);
        assert_eq!(block.command_start_row, Some(row0));
        assert_eq!(block.status(), CommandStatus::Running);

        newline(&mut handler);
        marker(&mut handler, format!("C;aid={KEY}").as_bytes());
        handler.handle_data(b"output");
        newline(&mut handler);
        marker(&mut handler, format!("D;3;aid={KEY}").as_bytes());

        let events = handler.drain_command_events();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].exit_code, Some(3));
        assert_eq!(events[0].prompt_start_row, row0);
        assert_eq!(handler.buffer().command_blocks().len(), 1);
    }

    #[test]
    fn the_reopened_block_keeps_its_working_directory() {
        let mut handler = TerminalHandler::new(80, 24);
        // A local directory looks different in a `file://` URI per platform.
        let uri = if cfg!(windows) {
            "file://localhost/C:/Users/user"
        } else {
            "file://localhost/tmp"
        };
        handler.handle_osc(&AnsiOscType::RemoteHost(uri.to_string()));
        let before = handler.current_working_directory().map(str::to_owned);
        assert!(before.is_some(), "setup: the directory was reported");
        prompt_with_input(&mut handler, "abc");
        let (handler, _) = round_trip(handler);

        assert_eq!(
            handler.buffer().command_blocks()[0].cwd.as_deref(),
            before.as_deref()
        );
    }

    #[test]
    fn a_freminal_prompt_latches_the_pane_again() {
        let (mut handler, _) = round_trip(handler_at_a_prompt("abc"));
        assert_eq!(
            handler.shell_integration_presence(),
            ShellIntegrationPresence::Active
        );

        // Another emitter's markers are ignored once the latch is on.
        marker(&mut handler, b"C;aid=other");
        marker(&mut handler, b"A;aid=other");
        assert_eq!(handler.ftcs_state(), FtcsState::InCommand);
        assert_eq!(handler.buffer().command_blocks().len(), 1);
    }

    #[test]
    fn a_foreign_prompt_does_not_latch_the_pane() {
        let mut handler = TerminalHandler::new(80, 24);
        marker(&mut handler, b"A;aid=other");
        handler.handle_data(b"$ ");
        marker(&mut handler, b"B;aid=other");
        handler.handle_data(b"abc");
        let (mut handler, _) = round_trip(handler);

        assert_eq!(
            handler.shell_integration_presence(),
            ShellIntegrationPresence::NotSeen
        );
        // Foreign markers still act: this `C` moves the restored block on.
        marker(&mut handler, b"C;aid=other");
        assert_eq!(handler.ftcs_state(), FtcsState::InOutput);
    }

    #[test]
    fn the_restore_announces_nothing_and_writes_nothing() {
        let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
        let mut handler = handler_at_a_prompt("abc");
        handler.set_write_tx(tx);
        let _ = handler.drain_command_events();
        let _ = handler.take_window_commands();
        let (mut handler, _) = round_trip(handler);

        assert!(handler.drain_command_events().is_empty());
        let window_commands = handler.take_window_commands();
        assert!(
            matches!(window_commands.as_slice(), []),
            "no window command was queued"
        );
        assert!(rx.try_recv().is_err(), "nothing was written to the child");
    }

    #[test]
    fn a_width_that_changed_restores_nothing_and_opens_no_block() {
        let mut handler = handler_at_a_prompt("abc");
        let restore = handler.capture_prompt_for_reset().expect("an open prompt");
        handler.full_reset();
        handler.buffer_mut().set_column_mode(100);
        handler.restore_prompt_after_reset(restore);

        assert_eq!(row_text(&handler, 0), "");
        assert!(handler.buffer().command_blocks().is_empty());
        assert_eq!(handler.ftcs_state(), FtcsState::None);
        assert_eq!(
            handler.shell_integration_presence(),
            ShellIntegrationPresence::NotSeen
        );
        let cursor = handler.buffer().cursor_screen_pos();
        assert_eq!((cursor.x, cursor.y), (0, 0));
    }

    #[test]
    fn a_restore_without_a_capture_is_the_plain_reset() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_data(b"text");
        assert!(handler.capture_prompt_for_reset().is_none());
        handler.full_reset();

        assert_eq!(row_text(&handler, 0), "");
        assert!(handler.buffer().command_blocks().is_empty());
    }

    #[test]
    fn a_scroll_region_captures_nothing() {
        let mut handler = TerminalHandler::new(10, 10);
        handler.process_outputs(&[
            TerminalOutput::SetTopAndBottomMargins {
                top_margin: 1,
                bottom_margin: 5,
            },
            TerminalOutput::SetCursorPos {
                x: Some(1),
                y: Some(5),
            },
        ]);
        prompt_with_input(&mut handler, "abcdefghijklmn");
        assert!(handler.capture_prompt_for_reset().is_none());
    }

    #[test]
    fn left_right_margin_mode_captures_nothing() {
        let mut handler = handler_at_a_prompt("abc");
        assert!(handler.capture_prompt_for_reset().is_some(), "setup");
        handler.process_outputs(&[TerminalOutput::Mode(Mode::Declrmm(Declrmm::Enabled))]);
        assert!(handler.capture_prompt_for_reset().is_none());
    }

    #[test]
    fn a_command_start_above_the_prompt_comes_back_as_a_prompt() {
        let mut handler = TerminalHandler::new(80, 24);
        newline(&mut handler);
        newline(&mut handler);
        marker(&mut handler, format!("A;aid={KEY}").as_bytes());
        handler.handle_data(b"$ ");
        // The `B` arrives with the cursor on a row above the prompt's first.
        handler.process_outputs(&[TerminalOutput::SetCursorPos {
            x: Some(1),
            y: Some(1),
        }]);
        marker(&mut handler, format!("B;aid={KEY}").as_bytes());
        handler.process_outputs(&[TerminalOutput::SetCursorPos {
            x: Some(3),
            y: Some(3),
        }]);

        let restore = handler.capture_prompt_for_reset().expect("an open prompt");
        assert_eq!(restore.phase(), PromptPhase::Prompt);
        assert_eq!(restore.command_start_row, None);
        handler.full_reset();
        handler.restore_prompt_after_reset(restore);

        assert_eq!(handler.ftcs_state(), FtcsState::InPrompt);
        assert_eq!(handler.buffer().command_blocks()[0].command_start_row, None);
    }

    #[test]
    fn a_cursor_above_the_prompt_captures_nothing() {
        let mut handler = handler_at_a_prompt("abc");
        handler.process_outputs(&[TerminalOutput::SetCursorPos {
            x: Some(1),
            y: Some(1),
        }]);
        assert!(handler.capture_prompt_for_reset().is_none());
    }

    #[test]
    fn a_double_width_row_comes_back_double_width() {
        let mut handler = TerminalHandler::new(40, 10);
        marker(&mut handler, format!("A;aid={KEY}").as_bytes());
        handler.process_outputs(&[TerminalOutput::DoubleWidthLine]);
        handler.handle_data(b"$ ");
        marker(&mut handler, format!("B;aid={KEY}").as_bytes());
        handler.handle_data(b"ab");
        let widths = |h: &TerminalHandler| h.buffer().rows()[0].line_width;
        let before = widths(&handler);
        assert_ne!(before, LineWidth::Normal, "setup: the row is double width");

        let (handler, _) = round_trip(handler);

        assert_eq!(widths(&handler), before);
        assert_eq!(row_text(&handler, 0), "$ ab");
    }

    /// A prompt `P> ` on row 0 with `B` after it, then `lines` on the rows
    /// below; the cursor is left wherever the last line ended.
    fn multi_line_command(lines: &[&str]) -> TerminalHandler {
        let mut handler = TerminalHandler::new(40, 10);
        marker(&mut handler, format!("A;aid={KEY}").as_bytes());
        handler.handle_data(b"P> ");
        marker(&mut handler, format!("B;aid={KEY}").as_bytes());
        for (i, line) in lines.iter().enumerate() {
            if i > 0 {
                newline(&mut handler);
            }
            handler.handle_data(line.as_bytes());
        }
        handler
    }

    #[test]
    fn a_multi_line_command_with_the_cursor_back_on_its_first_line_comes_back_whole() {
        let mut handler = multi_line_command(&["for x in 1 2", "do echo $x", "done"]);
        // CUP is one-based: row 1, column 5.
        handler.handle_cursor_pos(Some(5), Some(1));

        let (handler, restore) = round_trip(handler);

        assert_eq!(restore.row_count(), 3);
        assert_eq!(row_text(&handler, 0), "P> for x in 1 2");
        assert_eq!(row_text(&handler, 1), "do echo $x");
        assert_eq!(row_text(&handler, 2), "done");
        let cursor = handler.buffer().cursor_screen_pos();
        assert_eq!((cursor.x, cursor.y), (4, 0));
        let start = restore.command_start_row.expect("B was seen");
        assert!(start < restore.row_count(), "B is inside the restored rows");
        assert_eq!(
            handler.buffer().command_blocks()[0]
                .command_start_row
                .and_then(
                    |row| row.rows_after(handler.buffer().command_blocks()[0].prompt_start_row)
                ),
            Some(start)
        );
    }

    #[test]
    fn the_command_start_row_below_the_cursor_is_restored() {
        let mut handler = TerminalHandler::new(40, 10);
        marker(&mut handler, format!("A;aid={KEY}").as_bytes());
        handler.handle_data(b"P>");
        newline(&mut handler);
        // `B` with nothing typed after it: its row stays blank, so only the
        // `B` row itself can bring it back.
        marker(&mut handler, format!("B;aid={KEY}").as_bytes());
        handler.handle_cursor_pos(Some(1), Some(1));

        let (handler, restore) = round_trip(handler);

        assert_eq!(restore.row_count(), 2);
        assert_eq!(restore.command_start_row, Some(1));
        assert_eq!(row_text(&handler, 1), "");
        let block = &handler.buffer().command_blocks()[0];
        assert_eq!(
            block
                .command_start_row
                .and_then(|row| row.rows_after(block.prompt_start_row)),
            Some(1)
        );
        let cursor = handler.buffer().cursor_screen_pos();
        assert_eq!((cursor.x, cursor.y), (0, 0));
    }

    #[test]
    fn rows_the_shell_drew_below_the_cursor_come_back_up_to_the_last_one() {
        let mut handler = multi_line_command(&["ls"]);
        // A blank row, then two rows of a completion list.
        newline(&mut handler);
        newline(&mut handler);
        handler.handle_data(b"item one");
        newline(&mut handler);
        handler.handle_data(b"item two");
        handler.handle_cursor_pos(Some(6), Some(1));

        let (handler, restore) = round_trip(handler);

        assert_eq!(restore.row_count(), 4);
        assert_eq!(row_text(&handler, 1), "");
        assert_eq!(row_text(&handler, 2), "item one");
        assert_eq!(row_text(&handler, 3), "item two");
        let cursor = handler.buffer().cursor_screen_pos();
        assert_eq!((cursor.x, cursor.y), (5, 0));
    }

    #[test]
    fn blank_rows_below_the_last_one_with_content_are_not_captured() {
        let mut handler = multi_line_command(&["ls"]);
        newline(&mut handler);
        handler.handle_data(b"list");
        // Rows the shell cleared or never used: written, but only blanks.
        for _ in 0..3 {
            newline(&mut handler);
            handler.handle_data(b"   ");
        }
        handler.handle_cursor_pos(Some(6), Some(1));

        let restore = handler.capture_prompt_for_reset().expect("an open prompt");

        assert_eq!(restore.row_count(), 2);
    }

    #[test]
    fn a_pending_wrap_comes_back_pending_on_the_last_column() {
        let mut handler = TerminalHandler::new(10, 5);
        // `$ ` and eight more characters fill the row exactly.
        prompt_with_input(&mut handler, "abcdefgh");
        assert_eq!(handler.buffer().wrap_state(), WrapState::Pending);
        let cursor = handler.buffer().cursor_screen_pos();
        assert_eq!((cursor.x, cursor.y), (9, 0), "setup: on the last column");

        let (mut handler, _) = round_trip(handler);

        assert_eq!(row_text(&handler, 0), "$ abcdefgh");
        assert_eq!(handler.buffer().wrap_state(), WrapState::Pending);
        let cursor = handler.buffer().cursor_screen_pos();
        assert_eq!((cursor.x, cursor.y), (9, 0));

        // The next character wraps first, as it would have without the reset.
        handler.handle_data(b"i");
        assert_eq!(row_text(&handler, 0), "$ abcdefgh");
        assert_eq!(row_text(&handler, 1), "i");
        let cursor = handler.buffer().cursor_screen_pos();
        assert_eq!(cursor.y, 1);
        let row = |screen_row| handler.buffer().screen_row_index(screen_row).unwrap();
        assert_eq!(
            handler.buffer().rows()[row(1)].join,
            RowJoin::ContinueLogicalLine,
            "the wrap is a soft wrap of the same logical line"
        );
    }

    #[test]
    fn a_pending_wrap_on_a_double_width_row_comes_back_pending() {
        let mut handler = TerminalHandler::new(10, 5);
        marker(&mut handler, format!("A;aid={KEY}").as_bytes());
        handler.process_outputs(&[TerminalOutput::DoubleWidthLine]);
        handler.handle_data(b"$ ");
        marker(&mut handler, format!("B;aid={KEY}").as_bytes());
        // A double-width line is five columns wide: `$ ` and three more fill it.
        handler.handle_data(b"abc");
        assert_eq!(handler.buffer().wrap_state(), WrapState::Pending);
        let cursor = handler.buffer().cursor_screen_pos();
        assert_eq!(
            (cursor.x, cursor.y),
            (4, 0),
            "setup: on the line's last column"
        );

        let (mut handler, _) = round_trip(handler);

        assert_eq!(row_text(&handler, 0), "$ abc");
        assert_eq!(handler.buffer().wrap_state(), WrapState::Pending);
        let cursor = handler.buffer().cursor_screen_pos();
        assert_eq!((cursor.x, cursor.y), (4, 0));

        handler.handle_data(b"d");
        assert_eq!(row_text(&handler, 0), "$ abc");
        assert_eq!(row_text(&handler, 1), "d");
        let cursor = handler.buffer().cursor_screen_pos();
        assert_eq!(cursor.y, 1);
    }

    #[test]
    fn a_line_that_is_not_full_comes_back_settled() {
        let (handler, _) = round_trip(handler_at_a_prompt("abc"));

        assert_eq!(handler.buffer().wrap_state(), WrapState::Settled);
    }
}
