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
//! This module only decides *what* to send, from a snapshot and the clicked
//! cell. Whether a click qualifies (modifiers, click count, mouse reporting,
//! the live bottom, focus) is the caller's business.
//!
//! # Cursor keys
//!
//! The click acts only on the cursor's logical line (rows joined by soft
//! wraps) and counts glyphs along it: each cell that starts a glyph counts one,
//! so a wide character or a cluster counts once. The clicked position is
//! clamped to the input: not before the cell the input began at when that cell
//! is on the line, and not after the later of the cursor and the cell after the
//! line's last non-blank glyph. A cursor holding a pending wrap is after its
//! cell. The difference is that many Left or Right presses, encoded as the
//! pane's own key encoder encodes them.

use std::cmp::Ordering;

use freminal_common::buffer_states::{
    buffer_type::BufferType,
    prompt_click::{ClickEventRows, PromptClickRequest, PromptClickTarget},
};
use freminal_terminal_emulator::{
    UnitText, WrapState,
    input::{EncodeModes, FunctionalKey, Introducer, KeyEvent, KeyEventType, KeyId, KeyModifiers},
    snapshot::TerminalSnapshot,
};

use super::coords::{cursor_buffer_row, visible_window_start};
use super::input::payload_bytes;
use crate::gui::selection_unit::WindowUnit;
use crate::gui::view_state::{LogicalCell, collect_row_cells_at};

/// The bytes a prompt click sends, and the kind of input event they travel as.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "the input path calls it once wired")
)]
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
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "the input path calls it once wired")
)]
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
    let screen_row = click_index
        .checked_sub(visible_window_start(snap))
        .filter(|&row| row < snap.term_height)?;
    match target.request {
        PromptClickRequest::ClickEvents(rows) => {
            let below_prompt = click_index.checked_sub(prompt_index)?;
            let row = match rows {
                ClickEventRows::Absolute => screen_row,
                ClickEventRows::PromptRelative => below_prompt,
            };
            let body = format!(
                "<0;{};{}M",
                click.col.saturating_add(1),
                row.saturating_add(1)
            );
            Some(PromptClickInput::ClickReport(
                Introducer::Csi.frame(modes.s8c1t, body.as_bytes()),
            ))
        }
        PromptClickRequest::CursorKeys => {
            cursor_keys(snap, target, click, click_index, modes).map(PromptClickInput::CursorKeys)
        }
    }
}

/// The key presses that move the cursor to the click, if any.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "the input path calls it once wired")
)]
fn cursor_keys(
    snap: &TerminalSnapshot,
    target: PromptClickTarget,
    click: LogicalCell,
    click_index: usize,
    modes: &EncodeModes,
) -> Option<Vec<u8>> {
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
    // For each row of the line, the column each glyph ends at.
    let rows: Vec<Vec<usize>> = (first_flat..=last_flat)
        .map(|row| {
            collect_row_cells_at(
                &snap.visible_chars,
                &snap.visible_widths,
                &snap.row_offsets,
                row,
            )
            .into_iter()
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

    let (key, count) = match wanted.cmp(&cursor_position) {
        Ordering::Equal => return None,
        Ordering::Less => (FunctionalKey::Left, cursor_position - wanted),
        Ordering::Greater => (FunctionalKey::Right, wanted - cursor_position),
    };
    let press = KeyEvent {
        key: KeyId::Functional(key),
        mods: KeyModifiers::NONE,
        event: KeyEventType::Press,
        text: None,
    };
    let bytes = payload_bytes(press.encode(modes));
    (!bytes.is_empty()).then(|| bytes.repeat(count))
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
}
