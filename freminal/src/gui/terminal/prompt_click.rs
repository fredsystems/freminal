// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What a click in a shell's prompt sends to the shell.
//!
//! A shell asks for the click on its OSC 133 `A` or `N` marker, and the
//! snapshot carries what it asked for ([`TerminalSnapshot::prompt_click`]).
//! Two requests exist. `cl=` asks the terminal to turn the click into cursor
//! keys (the semantic-prompts proposal's "Cursor motion from mouse clicks");
//! `click_events=` asks for the click itself as an SGR mouse press (kitty's
//! "Notes for shell developers").
//!
//! [`prompt_click_input`] decides *what* to send, from a snapshot and the
//! clicked cell. [`PromptClickRelease`] decides *whether* the gesture was a
//! click that may send it (modifiers, click count, mouse reporting, the live
//! bottom, focus) and sends it.
//!
//! # Cursor keys
//!
//! The click acts only on the cursor's logical line (rows joined by soft
//! wraps) and counts glyphs along it: each cell that starts a glyph counts one,
//! so a wide character, a cluster or a text sizing block counts once. The
//! clicked position is clamped to the input: not before the cell the input
//! began at when that cell is on the line, and not after the later of the
//! cursor and the cell after the line's last non-blank glyph. A cursor holding
//! a pending wrap is after its cell. The difference is that many Left or Right
//! presses, encoded as the pane's own key encoder encodes them.

use std::cmp::Ordering;

use std::time::Instant;

use crossbeam_channel::Sender;
use egui::Modifiers;
use freminal_common::buffer_states::{
    buffer_type::BufferType,
    modes::mouse::MouseTrack,
    prompt_click::{ClickEventRows, CursorKeySet, PromptClickRequest, PromptClickTarget},
};
use freminal_common::config::ShellIntegrationConfig;
use freminal_common::send_or_log;
use freminal_terminal_emulator::{
    UnitText, WrapState,
    input::{EncodeModes, FunctionalKey, Introducer, KeyEvent, KeyEventType, KeyId, KeyModifiers},
    io::InputEvent,
    recording::{EventPayload, RecordingContext},
    snapshot::TerminalSnapshot,
};

use super::coords::{cursor_buffer_row, visible_window_start, visible_window_start_for};
use super::input::{PaneFocus, payload_bytes};
use crate::gui::panes::PaneLife;
use crate::gui::selection_unit::WindowUnit;
use crate::gui::view_state::{
    FocusGrace, LogicalCell, PromptClickPress, ViewState, collect_row_cells_at,
};

/// One Left press of the private move pair (`CSI 64976 u`), which freminal's
/// own shell integration scripts (bash, zsh and fish under `shell-integration/`)
/// bind to a move-only backward-char action.
///
/// U+FDD0 is a Unicode noncharacter, so no keyboard layout produces it and no
/// key encoding freminal has emits it, which keeps the pair from colliding
/// with a real key. It is sent as raw 7-bit bytes whatever DECCKM, the kitty
/// keyboard flags or S8C1T say, because the scripts bind these exact bytes.
const PRIVATE_MOVE_LEFT: &[u8] = b"\x1b[64976u";

/// One Right press of the private move pair (`CSI 64977 u`, U+FDD1); see
/// [`PRIVATE_MOVE_LEFT`].
const PRIVATE_MOVE_RIGHT: &[u8] = b"\x1b[64977u";

/// Whether a click in a prompt may send the shell anything (config
/// `[shell_integration] click_to_move_cursor`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PromptClickPolicy {
    /// A qualifying click sends its keys or report.
    Enabled,
    /// A click is only a click.
    Disabled,
}

impl PromptClickPolicy {
    /// The policy the `[shell_integration]` section chooses.
    pub(super) const fn from_config(config: &ShellIntegrationConfig) -> Self {
        if config.click_to_move_cursor {
            Self::Enabled
        } else {
            Self::Disabled
        }
    }
}

/// The release of a primary press in the terminal area, with what the click
/// logic needs to know about the pane and the gesture.
///
/// Built before the selection logic finalizes the release, while the
/// selection still holds the press and the cells it tracked: that is the
/// state that says whether the gesture was one click on one cell.
pub(super) struct PromptClickRelease<'a> {
    pub(super) snap: &'a TerminalSnapshot,
    pub(super) view_state: &'a ViewState,
    /// The modifiers held at the release.
    pub(super) release_modifiers: Modifiers,
    /// When the release happened.
    pub(super) now: Instant,
    pub(super) policy: PromptClickPolicy,
    pub(super) pane_focus: PaneFocus,
    pub(super) pane_life: PaneLife,
    /// The mouse tracking in force for the pane: `NoTracking` while scrolled
    /// back or held, as the rest of the input path sees it.
    pub(super) mouse_tracking: &'a MouseTrack,
    pub(super) input_tx: &'a Sender<InputEvent>,
    pub(super) recording_ctx: Option<&'a RecordingContext<'a>>,
}

impl PromptClickRelease<'_> {
    /// Send what the click asks of the shell, if it qualifies and asks for
    /// anything.
    ///
    /// A click qualifies when it was one click on one cell (nothing dragged,
    /// no double or triple click, no selection dismissed or kept), neither
    /// the press nor the release held a modifier, and the press was not the
    /// click that focused the window, nor was the release within the same
    /// grace (the focus can arrive between the press and the release). The
    /// pane must be the active one with its child running, reporting no mouse
    /// events, at the live bottom, and the setting must be on. A click that
    /// does not qualify is left to the selection logic alone.
    ///
    /// Keys and the click report are never broadcast to other panes: the
    /// position and the shell's request mean nothing to them.
    pub(super) fn send(self) {
        let Some(cell) = self.clicked_cell() else {
            return;
        };
        // A held pane is not closed by a click, it simply receives nothing.
        if !self.pane_life.accepts_reports() {
            return;
        }
        let modes = EncodeModes::from_snapshot(self.snap);
        let (event, bytes) = match prompt_click_input(self.snap, cell, &modes) {
            Some(PromptClickInput::CursorKeys(bytes)) => (InputEvent::Key(bytes.clone()), bytes),
            Some(PromptClickInput::ClickReport(bytes)) => {
                (InputEvent::PointerInput(bytes.clone()), bytes)
            }
            None => return,
        };
        send_or_log!(
            self.input_tx,
            event,
            "Failed to send prompt click to PTY consumer"
        );
        // Recorded as the mouse reports are: bytes the terminal made, not a
        // key the user pressed, so the key has no name.
        if let Some(ctx) = self.recording_ctx {
            ctx.emit_input(EventPayload::KeyboardInput {
                window_id: ctx.window_id,
                pane_id: ctx.pane_id,
                key_name: String::new(),
                modifiers: 0,
                encoded: bytes,
            });
        }
    }

    /// The cell the gesture clicked, when every event-side condition for a
    /// prompt click holds.
    fn clicked_cell(&self) -> Option<LogicalCell> {
        let view = self.view_state;
        let selection = &view.selection;
        // One click that ended on the cell it began on and holds no selection
        // and no word or line unit. `finalize_selection_drag` clears exactly
        // this state afterwards, so it is read here, before that runs.
        let cell = match (selection.anchor, selection.end) {
            (Some(anchor), Some(end)) if anchor == end => end,
            _ => return None,
        };
        let one_click = view.click_count == 1
            && selection.unit.is_none()
            && selection.pending_unit.is_none()
            && !selection.has_selection();
        let qualifies = self.policy == PromptClickPolicy::Enabled
            && self.pane_focus == PaneFocus::Active
            && one_click
            && view.prompt_click_press == PromptClickPress::Eligible
            && view.focus_grace_at(self.now) == FocusGrace::Elapsed
            && self.release_modifiers.is_none()
            && *self.mouse_tracking == MouseTrack::NoTracking
            && view.scroll_offset == 0;
        qualifies.then_some(cell)
    }
}

/// The bytes a prompt click sends, and the kind of input event they travel as.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum PromptClickInput {
    /// Cursor keys, as one key input.
    CursorKeys(Vec<u8>),
    /// One SGR mouse press, as pointer input.
    ClickReport(Vec<u8>),
}

/// What a click on `click` sends to the prompt `snap` describes, or `None`
/// when the click does nothing.
///
/// Acts only when the primary screen is showing, the cursor is shown, the
/// pane has a prompt target whose prompt row is still retained, and the click
/// is inside the visible window.
pub(super) fn prompt_click_input(
    snap: &TerminalSnapshot,
    click: LogicalCell,
    modes: &EncodeModes,
) -> Option<PromptClickInput> {
    if snap.active_screen != BufferType::Primary || !snap.show_cursor {
        return None;
    }
    let target = snap.prompt_click?;
    let prompt_index = snap.retained_index_of(target.prompt_row)?;
    // A click below the last row a young terminal has created is still a
    // click on its window, so the row need not be retained.
    let click_index = click.row.rows_after(snap.row_base)?;
    // The shell's screen is the live window, whatever the snapshot's scroll
    // offset says: a snapshot that still shows a scrolled view (the view was
    // scrolled back after the click's frame began) describes rows the shell
    // does not have at those positions.
    if snap.scroll_offset != 0 {
        return None;
    }
    let screen_row = click_index
        .checked_sub(visible_window_start_for(snap, 0))
        .filter(|&row| row < snap.term_height)?;
    match target.request {
        PromptClickRequest::ClickEvents(rows) => {
            let below_prompt = click_index.checked_sub(prompt_index)?;
            let row = match rows {
                ClickEventRows::Absolute => screen_row,
                ClickEventRows::PromptRelative => below_prompt,
            };
            let col = click.col.min(snap.term_width.saturating_sub(1));
            let body = format!("<0;{};{}M", col.saturating_add(1), row.saturating_add(1));
            Some(PromptClickInput::ClickReport(
                Introducer::Csi.frame(modes.s8c1t, body.as_bytes()),
            ))
        }
        PromptClickRequest::CursorKeys(set) => cursor_keys(snap, target, click, click_index)
            .map(|(direction, count)| {
                let bytes = match set {
                    CursorKeySet::Arrows => {
                        let key = match direction {
                            MoveDirection::Left => FunctionalKey::Left,
                            MoveDirection::Right => FunctionalKey::Right,
                        };
                        let press = KeyEvent {
                            key: KeyId::Functional(key),
                            mods: KeyModifiers::NONE,
                            event: KeyEventType::Press,
                            text: None,
                        };
                        payload_bytes(press.encode(modes))
                    }
                    CursorKeySet::FreminalPrivate => match direction {
                        MoveDirection::Left => PRIVATE_MOVE_LEFT.to_vec(),
                        MoveDirection::Right => PRIVATE_MOVE_RIGHT.to_vec(),
                    },
                };
                (bytes, count)
            })
            .filter(|(bytes, _)| !bytes.is_empty())
            .map(|(bytes, count)| PromptClickInput::CursorKeys(bytes.repeat(count))),
    }
}

/// Which way a click moves the cursor along the input line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MoveDirection {
    Left,
    Right,
}

/// The direction, and how many moves of it, that take the cursor to the click,
/// if any.
fn cursor_keys(
    snap: &TerminalSnapshot,
    target: PromptClickTarget,
    click: LogicalCell,
    click_index: usize,
) -> Option<(MoveDirection, usize)> {
    let top = visible_window_start(snap);
    let flat_start = top.saturating_sub(snap.window_extra_rows);
    let cursor_index = cursor_buffer_row(snap);
    cursor_index
        .checked_sub(top)
        .filter(|&row| row < snap.term_height)?;
    let flat = |index: usize| index.checked_sub(flat_start);
    let cursor_flat = flat(cursor_index)?;
    let click_flat = flat(click_index)?;

    let line = WindowUnit::line_around(snap, cursor_flat);
    if line.reach().reaches_past() {
        return None;
    }
    let (first, last_text) = line.cells(snap, flat_start);
    let first_of = |row: usize| {
        WindowUnit::line_around(snap, row)
            .cells(snap, flat_start)
            .0
            .row
    };
    if first_of(click_flat) != first.row {
        return None;
    }
    let first_flat = flat(snap.retained_index_of(first.row)?)?;
    let end_flat = flat(snap.retained_index_of(last_text.row)?)?;
    let input_start = target.input_start.and_then(|start| {
        let row = flat(snap.retained_index_of(start.row)?)?;
        (row < snap.row_joins.len() && first_of(row) == first.row).then_some((row, start.col))
    });

    let last_flat = [
        click_flat,
        cursor_flat,
        end_flat,
        input_start.map_or(0, |(row, _)| row),
    ]
    .into_iter()
    .max()?;
    // For each row of the line, the column each glyph ends at. A text sizing
    // block is one glyph, counted on its top row: the blank entry the flatten
    // keeps on each of its lower rows is not a glyph.
    let rows: Vec<Vec<usize>> = (first_flat..=last_flat)
        .map(|row| {
            let number = snap.row_number_at(flat_start.saturating_add(row));
            collect_row_cells_at(
                &snap.visible_chars,
                &snap.visible_widths,
                &snap.row_offsets,
                row,
            )
            .into_iter()
            .filter(|&(start, _, _)| {
                !snap
                    .multicells()
                    .iter()
                    .any(|span| span.row == number && span.col == start && span.dy != 0)
            })
            .map(|(start, width, _)| start.saturating_add(width))
            .collect()
        })
        .collect();
    // How many glyphs lie before `col` of window row `row`, along the line.
    let position = |row: usize, col: usize| -> Option<usize> {
        let at = row.checked_sub(first_flat)?;
        let before: usize = rows.get(..at)?.iter().map(Vec::len).sum();
        let within = rows.get(at)?.iter().filter(|&&end| end <= col).count();
        Some(before.saturating_add(within))
    };

    let cursor_col = match snap.cursor_wrap {
        WrapState::Pending => snap.cursor_pos.x.saturating_add(1),
        WrapState::Settled => snap.cursor_pos.x,
    };
    let cursor_position = position(cursor_flat, cursor_col)?;
    let after_text = match line.unit(snap, flat_start).text {
        UnitText::Blank => 0,
        UnitText::Present => position(end_flat, last_text.col.saturating_add(1))?,
    };
    let lowest = match input_start {
        Some((row, col)) => position(row, col)?,
        None => 0,
    };
    let highest = cursor_position.max(after_text).max(lowest);
    let wanted = position(click_flat, click.col)?.max(lowest).min(highest);

    let (direction, count) = match wanted.cmp(&cursor_position) {
        Ordering::Equal => return None,
        Ordering::Less => (MoveDirection::Left, cursor_position - wanted),
        Ordering::Greater => (MoveDirection::Right, wanted - cursor_position),
    };
    Some((direction, count))
}

#[cfg(test)]
mod tests {
    use super::*;

    use freminal_terminal_emulator::interface::TerminalEmulator;

    const LEFT: &[u8] = b"\x1b[D";
    const RIGHT: &[u8] = b"\x1b[C";

    /// A headless emulator of the given size, fed `chunks` in order, and its
    /// snapshot.
    fn snapshot_of(
        cols: usize,
        rows: usize,
        scrollback: Option<usize>,
        chunks: &[&str],
    ) -> TerminalSnapshot {
        let (mut emu, _rx) = TerminalEmulator::new_headless(scrollback);
        assert!(emu.set_win_size(cols, rows, 8, 16).is_ok());
        for chunk in chunks {
            emu.handle_incoming_data(chunk.as_bytes());
        }
        emu.build_snapshot()
    }

    /// A 20x6 terminal whose prompt `$ ` was asked for by `A;<options>`, then
    /// `input`, then `after`.
    fn prompt(options: &str, input: &str, after: &str) -> TerminalSnapshot {
        snapshot_of(
            20,
            6,
            None,
            &[
                &format!("\x1b]133;A;{options}\x1b\\"),
                "$ ",
                "\x1b]133;B\x1b\\",
                input,
                after,
            ],
        )
    }

    fn keys_prompt(input: &str, after: &str) -> TerminalSnapshot {
        prompt("cl=line", input, after)
    }

    /// The cell at screen row `row`, column `col` of `snap`.
    fn at(snap: &TerminalSnapshot, row: usize, col: usize) -> LogicalCell {
        LogicalCell {
            col,
            row: snap.row_number_at(visible_window_start(snap) + row),
        }
    }

    fn click(snap: &TerminalSnapshot, row: usize, col: usize) -> Option<PromptClickInput> {
        prompt_click_input(snap, at(snap, row, col), &EncodeModes::from_snapshot(snap))
    }

    fn keys(bytes: &[u8], count: usize) -> PromptClickInput {
        PromptClickInput::CursorKeys(bytes.repeat(count))
    }

    #[test]
    fn a_click_on_rows_the_screen_outgrew_waits_for_them_to_be_wrapped() {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        assert!(emu.set_win_size(40, 6, 8, 16).is_ok());
        emu.handle_incoming_data(b"\x1b[?40h\x1b]133;A;cl=line\x1b\\$ \x1b]133;B\x1b\\");
        // 60 characters of input, wrapped after the 38th, on rows widened to
        // 132 columns by the return from the alternate screen.
        emu.handle_incoming_data(&[b'i'; 60]);
        emu.handle_incoming_data(b"\x1b[?1049h\x1b[?3h\x1b[?1049l");

        let snap = emu.build_snapshot();
        assert_eq!(snap.term_width, 132, "setup");
        assert_eq!(click(&snap, 0, 0), None, "the rows may be cut");

        let _ = emu.wrap_pending_history();
        let snap = emu.build_snapshot();
        assert_eq!(click(&snap, 0, 0), Some(keys(b"\x1b[D", 60)));
    }

    #[test]
    fn a_click_counts_input_wrapped_again_at_a_narrower_width() {
        // 120 characters of input on one 132 column row, wrapped after the
        // 78th at 80 columns.
        let mut chunks = vec!["\x1b[?40h\x1b[?3h".to_owned()];
        chunks.push("\x1b]133;A;cl=line\x1b\\$ \x1b]133;B\x1b\\".to_owned());
        chunks.push("i".repeat(120));
        chunks.push("\x1b[?1049h\x1b[?3l\x1b[?1049l".to_owned());
        let chunks: Vec<&str> = chunks.iter().map(String::as_str).collect();
        let snap = snapshot_of(80, 6, None, &chunks);
        assert_eq!(snap.term_width, 80, "setup");

        assert_eq!(click(&snap, 0, 0), Some(keys(b"\x1b[D", 120)));
        assert_eq!(click(&snap, 1, 32), Some(keys(b"\x1b[D", 10)));
    }

    #[test]
    fn a_click_left_of_the_cursor_sends_left_presses() {
        let snap = keys_prompt("hello", "");
        // `$ hello`: the cursor is at column 7; column 4 is the second `l`.
        assert_eq!(click(&snap, 0, 4), Some(keys(LEFT, 3)));
    }

    #[test]
    fn a_click_right_of_the_cursor_sends_right_presses() {
        let snap = keys_prompt("hello", "\x1b[3D");
        // The cursor is on column 4; column 6 is the `o`.
        assert_eq!(click(&snap, 0, 6), Some(keys(RIGHT, 2)));
    }

    #[test]
    fn a_click_on_the_cursor_sends_nothing() {
        let snap = keys_prompt("hello", "");
        assert_eq!(click(&snap, 0, 7), None);
        let snap = keys_prompt("hello", "\x1b[3D");
        assert_eq!(click(&snap, 0, 4), None);
    }

    #[test]
    fn a_click_in_the_prompt_goes_to_the_start_of_the_input() {
        let snap = keys_prompt("hello", "");
        // The input began at column 2: five presses reach it, no more.
        assert_eq!(click(&snap, 0, 0), Some(keys(LEFT, 5)));
        assert_eq!(click(&snap, 0, 1), Some(keys(LEFT, 5)));
    }

    #[test]
    fn a_click_past_the_input_goes_to_the_end_of_the_input() {
        let snap = keys_prompt("hello", "\x1b[3D");
        assert_eq!(click(&snap, 0, 15), Some(keys(RIGHT, 3)));
        let snap = keys_prompt("hello", "");
        assert_eq!(click(&snap, 0, 15), None);
    }

    #[test]
    fn a_prompt_without_an_input_start_clamps_to_the_line_start() {
        let snap = snapshot_of(20, 6, None, &["\x1b]133;A;cl=line\x1b\\", "$ hi"]);
        assert_eq!(click(&snap, 0, 0), Some(keys(LEFT, 4)));
    }

    #[test]
    fn a_click_on_another_logical_line_sends_no_keys() {
        let snap = keys_prompt("hello", "\r\nnext");
        assert_eq!(click(&snap, 0, 4), None);
        let snap = keys_prompt("hello", "\r\n\r\nout");
        assert_eq!(click(&snap, 1, 1), None);
    }

    #[test]
    fn soft_wrapped_input_counts_across_rows() {
        // Width 10: `$ abcdefgh` then `ijkl`, joined by a wrap.
        let snap = snapshot_of(
            10,
            6,
            None,
            &[
                "\x1b]133;A;cl=line\x1b\\",
                "$ ",
                "\x1b]133;B\x1b\\",
                "abcdefghijkl",
            ],
        );
        // The cursor is the 15th cell of the line (index 14); the click is on
        // the `b` (index 3) of the first row.
        assert_eq!(click(&snap, 0, 3), Some(keys(LEFT, 11)));
        // And from the first row's start the clamp stops at the input start.
        assert_eq!(click(&snap, 0, 0), Some(keys(LEFT, 12)));
        // A click on the second row, left of the cursor.
        assert_eq!(click(&snap, 1, 1), Some(keys(LEFT, 3)));
    }

    #[test]
    fn a_wide_character_counts_once() {
        let snap = keys_prompt("\u{4e2d}a", "");
        // `$ ` then a two-column glyph and `a`; the cursor is on column 5.
        assert_eq!(click(&snap, 0, 2), Some(keys(LEFT, 2)));
        // The glyph's right half is still the glyph.
        assert_eq!(click(&snap, 0, 3), Some(keys(LEFT, 2)));
    }

    #[test]
    fn a_cluster_counts_once() {
        let snap = keys_prompt("e\u{301}x", "");
        // The `e` with its combining accent is one glyph: two presses reach
        // its start from after the `x`.
        assert_eq!(click(&snap, 0, 2), Some(keys(LEFT, 2)));
    }

    #[test]
    fn the_private_pair_counts_a_cluster_once() {
        // The `e` with its combining accent is one glyph, so two presses reach
        // its start from after the `x`, as they do with arrows.
        let snap = private_prompt("e\u{301}x", "");
        assert_eq!(click(&snap, 0, 2), Some(keys(b"\x1b[64976u", 2)));
    }

    #[test]
    fn a_pending_wrap_cursor_is_after_its_cell() {
        // Ten glyphs fill a ten-column row; the cursor holds a pending wrap.
        let snap = snapshot_of(
            10,
            6,
            None,
            &["\x1b]133;A;cl=line\x1b\\", "\x1b]133;B\x1b\\", "abcdefghij"],
        );
        assert_eq!(snap.cursor_wrap, WrapState::Pending);
        assert_eq!(click(&snap, 0, 5), Some(keys(LEFT, 5)));
        assert_eq!(click(&snap, 0, 9), Some(keys(LEFT, 1)));
    }

    #[test]
    fn application_cursor_keys_use_ss3() {
        let snap = keys_prompt("hello", "\x1b[?1h");
        assert_eq!(click(&snap, 0, 5), Some(keys(b"\x1bOD", 2)));
    }

    #[test]
    fn eight_bit_controls_use_the_single_byte_introducers() {
        let snap = keys_prompt("hello", "\x1b G");
        assert_eq!(click(&snap, 0, 5), Some(keys(b"\x9bD", 2)));
        let snap = prompt("click_events=1", "hello", "\x1b G");
        assert_eq!(
            click(&snap, 0, 5),
            Some(PromptClickInput::ClickReport(b"\x9b<0;6;1M".to_vec()))
        );
    }

    #[test]
    fn the_kitty_keyboard_flags_decide_the_key_bytes() {
        for flags in ["\x1b[>1u", "\x1b[>8u", "\x1b[>11u"] {
            let snap = keys_prompt("hello", flags);
            let modes = EncodeModes::from_snapshot(&snap);
            assert_ne!(modes.kitty_keyboard_flags, 0, "{flags:?}");
            let one = payload_bytes(
                KeyEvent {
                    key: KeyId::Functional(FunctionalKey::Left),
                    mods: KeyModifiers::NONE,
                    event: KeyEventType::Press,
                    text: None,
                }
                .encode(&modes),
            );
            assert_eq!(
                prompt_click_input(&snap, at(&snap, 0, 5), &modes),
                Some(keys(&one, 2)),
                "{flags:?}"
            );
        }
    }

    /// A freminal-marked prompt that asked for the private key set.
    fn private_prompt(input: &str, after: &str) -> TerminalSnapshot {
        prompt("aid=freminal-1;cl=line;freminal_move_keys=1", input, after)
    }

    #[test]
    fn a_private_prompt_sends_the_private_pair() {
        let snap = private_prompt("hello", "");
        assert_eq!(
            click(&snap, 0, 4),
            Some(keys(b"\x1b[64976u", 3)),
            "Left of the cursor"
        );
        let snap = private_prompt("hello", "\x1b[3D");
        assert_eq!(
            click(&snap, 0, 6),
            Some(keys(b"\x1b[64977u", 2)),
            "right of the cursor"
        );
    }

    #[test]
    fn the_private_pair_ignores_decckm_kitty_flags_and_s8c1t() {
        for after in [
            "\x1b[?1h",
            "\x1b[>1u",
            "\x1b[>11u",
            "\x1b G",
            "\x1b[?1h\x1b G",
        ] {
            let snap = private_prompt("hello", after);
            assert_eq!(
                click(&snap, 0, 5),
                Some(keys(b"\x1b[64976u", 2)),
                "{after:?}"
            );
        }
    }

    #[test]
    fn a_foreign_cl_prompt_still_sends_arrows() {
        let snap = prompt("aid=other;cl=line;freminal_move_keys=1", "hello", "");
        assert_eq!(click(&snap, 0, 4), Some(keys(LEFT, 3)));
        let snap = prompt("aid=other;cl=line", "hello", "\x1b[?1h");
        assert_eq!(click(&snap, 0, 5), Some(keys(b"\x1bOD", 2)));
    }

    #[test]
    fn a_private_prompt_with_no_difference_sends_nothing() {
        let snap = private_prompt("hello", "");
        assert_eq!(click(&snap, 0, 7), None);
    }

    #[test]
    fn click_events_report_the_absolute_row() {
        let snap = prompt("click_events=1", "hi", "\r\nout\r\nmore");
        assert_eq!(
            click(&snap, 3, 4),
            Some(PromptClickInput::ClickReport(b"\x1b[<0;5;4M".to_vec()))
        );
        // A click on the prompt's own row.
        assert_eq!(
            click(&snap, 0, 0),
            Some(PromptClickInput::ClickReport(b"\x1b[<0;1;1M".to_vec()))
        );
    }

    #[test]
    fn click_events_report_the_row_relative_to_the_prompt() {
        let snap = snapshot_of(
            20,
            6,
            None,
            &[
                "out\r\n",
                "\x1b]133;A;click_events=2\x1b\\",
                "$ \r\nmore\r\nmore",
            ],
        );
        // The prompt is on screen row 1: row 3 is two below it.
        assert_eq!(
            click(&snap, 3, 4),
            Some(PromptClickInput::ClickReport(b"\x1b[<0;5;3M".to_vec()))
        );
        assert_eq!(
            click(&snap, 1, 0),
            Some(PromptClickInput::ClickReport(b"\x1b[<0;1;1M".to_vec()))
        );
    }

    #[test]
    fn click_events_ignore_a_click_above_the_prompt() {
        let snap = snapshot_of(
            20,
            6,
            None,
            &["out\r\n", "\x1b]133;A;click_events=1\x1b\\", "$ "],
        );
        assert_eq!(click(&snap, 0, 1), None);
    }

    #[test]
    fn the_alternate_screen_sends_nothing() {
        let snap = keys_prompt("hello", "\x1b[?1049h");
        assert_eq!(snap.active_screen, BufferType::Alternate);
        assert_eq!(click(&snap, 0, 4), None);
    }

    #[test]
    fn a_target_numbered_in_the_alternate_namespace_sends_nothing() {
        for options in ["cl=line", "click_events=1"] {
            let marker = format!("\x1b]133;A;{options}\x1b\\");
            let snap = snapshot_of(
                20,
                6,
                None,
                &[
                    &marker,
                    "$ hello",
                    "\x1b[?1049h",
                    &marker,
                    "alt text",
                    "\x1b[?1049l",
                ],
            );
            assert_eq!(snap.active_screen, BufferType::Primary, "{options}");
            let target = snap.prompt_click.expect("the alternate prompt's target");
            assert!(target.prompt_row.is_alternate(), "{options}");
            assert_eq!(click(&snap, 0, 4), None, "{options}");
        }
    }

    #[test]
    fn a_hidden_cursor_sends_nothing() {
        let snap = keys_prompt("hello", "\x1b[?25l");
        assert_eq!(click(&snap, 0, 4), None);
        let snap = prompt("click_events=1", "hello", "\x1b[?25l");
        assert_eq!(click(&snap, 0, 4), None);
    }

    #[test]
    fn a_pane_with_no_target_sends_nothing() {
        let snap = snapshot_of(20, 6, None, &["$ hello"]);
        assert_eq!(click(&snap, 0, 4), None);
        let snap = prompt("aid=freminal-1", "hello", "");
        assert_eq!(snap.prompt_click, None);
        assert_eq!(click(&snap, 0, 4), None);
    }

    #[test]
    fn an_evicted_prompt_row_sends_nothing() {
        let lines = "line\r\n".repeat(40);
        let snap = snapshot_of(20, 4, Some(4), &["\x1b]133;A;cl=line\x1b\\", "$ ", &lines]);
        let target = snap.prompt_click.expect("the target is kept");
        assert!(snap.retained_index_of(target.prompt_row).is_none());
        assert_eq!(click(&snap, 3, 1), None);
        let snap = snapshot_of(
            20,
            4,
            Some(4),
            &["\x1b]133;A;click_events=1\x1b\\", "$ ", &lines],
        );
        assert_eq!(click(&snap, 3, 1), None);
    }

    #[test]
    fn a_click_outside_the_window_sends_nothing() {
        let snap = keys_prompt("hello", "");
        let below = LogicalCell {
            col: 2,
            row: snap.row_number_at(snap.total_rows + 50),
        };
        let modes = EncodeModes::from_snapshot(&snap);
        assert_eq!(prompt_click_input(&snap, below, &modes), None);
    }

    #[test]
    fn a_scrolled_back_view_that_hides_the_cursor_sends_no_keys() {
        let lines = "line\r\n".repeat(12);
        let mut snap = snapshot_of(
            20,
            4,
            None,
            &[
                "\x1b]133;A;cl=line\x1b\\",
                "$ ",
                "\x1b]133;B\x1b\\",
                "hi",
                &lines,
                "\x1b]133;A;cl=line\x1b\\",
                "$ x",
            ],
        );
        let cell = at(&snap, 3, 1);
        let modes = EncodeModes::from_snapshot(&snap);
        assert!(prompt_click_input(&snap, cell, &modes).is_some());
        snap.scroll_offset = 3;
        assert_eq!(prompt_click_input(&snap, at(&snap, 3, 1), &modes), None);
    }

    /// A 20x6 terminal with a finished command whose output is folded above a
    /// prompt `$ hello` that asked with `options`; the snapshot's window
    /// carries the extra rows the fold frees.
    fn folded_prompt(options: &str) -> TerminalSnapshot {
        use crate::gui::terminal::input::scroll_event;
        use std::collections::HashSet;

        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        assert!(emu.set_win_size(20, 6, 8, 16).is_ok());
        emu.handle_incoming_data(b"\x1b]133;A\x1b\\$ \x1b]133;B\x1b\\ls\x1b]133;C\x1b\\\r\n");
        emu.handle_incoming_data("out\r\n".repeat(10).as_bytes());
        emu.handle_incoming_data(b"\x1b]133;D;0\x1b\\");
        emu.handle_incoming_data(format!("\x1b]133;A;{options}\x1b\\$ ").as_bytes());
        emu.handle_incoming_data(b"\x1b]133;B\x1b\\hello");
        let snap = emu.build_snapshot();
        // The second prompt's block is still open: only the first is folded.
        let folded: HashSet<_> = snap
            .command_blocks
            .iter()
            .take(1)
            .map(|block| block.id)
            .collect();
        assert_eq!(folded.len(), 1, "fixture: one finished block");
        let InputEvent::ScrollView { extra_rows, .. } = scroll_event(&snap, &folded, 0) else {
            panic!("a scroll window is a ScrollView");
        };
        emu.set_requested_scroll_window(0, extra_rows);
        let snap = emu.build_snapshot();
        assert!(snap.window_extra_rows > 0, "fixture: a fold in view");
        snap
    }

    #[test]
    fn a_fold_above_the_prompt_leaves_the_key_count_alone() {
        let snap = folded_prompt("cl=line");
        // The prompt is on the last live row; its cursor is on column 7.
        assert_eq!(click(&snap, 5, 4), Some(keys(LEFT, 3)));
        assert_eq!(click(&snap, 5, 0), Some(keys(LEFT, 5)));
    }

    #[test]
    fn a_fold_above_the_prompt_leaves_the_reported_row_alone() {
        // The shell's screen is the live window: the fold hides rows from the
        // user's view but not from the shell's.
        let snap = folded_prompt("click_events=1");
        assert_eq!(
            click(&snap, 5, 4),
            Some(PromptClickInput::ClickReport(b"\x1b[<0;5;6M".to_vec()))
        );
        let snap = folded_prompt("click_events=2");
        assert_eq!(
            click(&snap, 5, 4),
            Some(PromptClickInput::ClickReport(b"\x1b[<0;5;1M".to_vec()))
        );
    }

    #[test]
    fn click_events_in_a_scrolled_back_snapshot_send_nothing() {
        let lines = "line\r\n".repeat(12);
        for options in ["click_events=1", "click_events=2"] {
            let mut snap = snapshot_of(
                20,
                4,
                None,
                &[
                    &format!("\x1b]133;A;{options}\x1b\\"),
                    "$ ",
                    &lines,
                    &format!("\x1b]133;A;{options}\x1b\\"),
                    "$ x",
                ],
            );
            let modes = EncodeModes::from_snapshot(&snap);
            assert!(
                prompt_click_input(&snap, at(&snap, 3, 1), &modes).is_some(),
                "{options}: fixture"
            );
            snap.scroll_offset = 3;
            assert_eq!(
                prompt_click_input(&snap, at(&snap, 3, 1), &modes),
                None,
                "{options}"
            );
        }
    }

    #[test]
    fn a_reported_column_stays_inside_the_grid() {
        let snap = prompt("click_events=1", "hi", "");
        let past = LogicalCell {
            col: 500,
            row: snap.row_number_at(visible_window_start(&snap)),
        };
        let modes = EncodeModes::from_snapshot(&snap);
        assert_eq!(
            prompt_click_input(&snap, past, &modes),
            Some(PromptClickInput::ClickReport(b"\x1b[<0;20;1M".to_vec()))
        );
    }

    #[test]
    fn a_text_sizing_block_counts_once_across_its_rows() {
        // Width 10: a two-by-two block after seven letters wraps onto the
        // second row, and text that follows it wraps onto the third, where
        // the block's lower row keeps a blank entry on the same logical line.
        let snap = snapshot_of(
            10,
            6,
            None,
            &[
                "\x1b]133;A;cl=line\x1b\\",
                "\x1b]133;B\x1b\\",
                "abcdefg\x1b]66;s=2:w=2;x\x07mnopqrs",
            ],
        );
        assert!(
            snap.multicells().iter().any(|span| span.dy != 0),
            "fixture: a block with a lower row in the window"
        );
        assert_eq!(
            snap.cursor_pos.y, 2,
            "fixture: the cursor is on the lower row"
        );
        // Seven letters, the block, six letters on its row and one after the
        // wrap: fifteen glyphs, not sixteen.
        assert_eq!(click(&snap, 0, 0), Some(keys(LEFT, 15)));
    }
}
