// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Pure coordinate-utility functions operating over snapshot fields.
//!
//! All functions in this module are stateless mathematical helpers with no
//! side effects.

use conv2::ConvUtil;
use egui::Pos2;
use freminal_common::buffer_states::{format_tag::FormatTag, tchar::TChar};
use freminal_terminal_emulator::snapshot::TerminalSnapshot;

/// Compute the buffer-absolute row index of the first visible row.
///
/// This is the inverse of screen-relative → buffer-absolute:
///   `buffer_row = visible_window_start + screen_row`
///   `screen_row = buffer_row - visible_window_start`
///
/// The formula mirrors `Buffer::visible_window_start`: the live bottom of the
/// buffer is at `total_rows - term_height`, and scrolling *back* subtracts
/// from that position.
pub(super) const fn visible_window_start(snap: &TerminalSnapshot) -> usize {
    visible_window_start_for(snap, snap.scroll_offset)
}

/// Compute the buffer-absolute index of the first visible row for an arbitrary
/// `scroll_offset` (not necessarily the snapshot's current one).
///
/// Used when computing the window start for a *prospective* scroll offset
/// (e.g. while handling a scroll input that has not yet been reflected in a
/// snapshot). `extra_rows` from command-block folding is intentionally NOT
/// included here: this returns the start of the *normal* visible window, which
/// is the reference point fold math is expressed against.
pub const fn visible_window_start_for(snap: &TerminalSnapshot, scroll_offset: usize) -> usize {
    snap.total_rows
        .saturating_sub(snap.term_height)
        .saturating_sub(scroll_offset)
}

/// Retained buffer index of the row the PTY cursor is on.
///
/// `snap.cursor_pos.y` is relative to the top of the *live* window (the one the
/// PTY thread operates on), not an index into the buffer, so it must be offset
/// by that window's start before it is compared with block rows (which resolve
/// to retained indices). With scrollback the two differ by
/// `total_rows - term_height`; comparing them directly selects the wrong block.
/// The live window is used regardless of the GUI's
/// `scroll_offset`, because the PTY cursor never leaves it.
pub(super) const fn cursor_buffer_row(snap: &TerminalSnapshot) -> usize {
    visible_window_start_for(snap, 0).saturating_add(snap.cursor_pos.y)
}

/// Buffer-absolute row at which a still-running command block's gutter color
/// should stop: the cursor's current row, i.e. the last line of
/// output the running command has produced so far.
///
/// A running block has no `end_row`; the gutter / duration-anchor helpers
/// substitute this value for the missing end.  Previously this was the bottom
/// row of the pane (`visible_window_start + term_height - 1`), which painted
/// the gutter all the way down even when the running command's output only
/// reached partway down the screen.  Anchoring on the cursor row stops the
/// coloring at the last output line, as the spec requires.
///
/// The cursor row is relative to the live window (`0..term_height`), so the
/// buffer-absolute row is resolved through [`cursor_buffer_row`], independent
/// of the GUI's `scroll_offset`.
pub(super) const fn running_block_extent(snap: &TerminalSnapshot) -> usize {
    cursor_buffer_row(snap)
}

/// Convert a screen-relative `(row, col)` — where `col` is a **display
/// column** (a wide character occupies two columns) — to a flat index into
/// the `visible_chars` slice.
///
/// `visible_chars` is produced by `Buffer::flatten_row`, which skips
/// continuation cells.  A CJK character that occupies two display columns
/// produces only one `TChar` entry.  The simple fixed-stride formula
/// `row * (term_width + 1) + col` is therefore wrong whenever wide
/// characters are present.
///
/// When `row_offsets` is provided (one entry per visible row, giving the
/// flat index of that row's first `TChar`), the row-start lookup is O(1)
/// instead of `O(visible_chars)`.  The column scan within a single row is
/// still linear in the row width, but that is bounded by `term_width`.
///
/// `visible_widths` holds the column span of each `visible_chars` entry (the
/// snapshot's `visible_widths`); the scan reads it rather than recomputing a
/// width from the character. A slice shorter than `visible_chars` is a
/// caller bug (debug assertion); in release the missing entries count as one
/// column so the scan still terminates.
///
/// Returns `None` if `row`/`col` are out of range.
pub(super) fn flat_index_for_cell(
    visible_chars: &[TChar],
    visible_widths: &[u8],
    row: usize,
    col: usize,
    row_offsets: &[usize],
) -> Option<usize> {
    debug_assert_eq!(
        visible_chars.len(),
        visible_widths.len(),
        "visible_widths must be parallel to visible_chars"
    );

    // ── Row-start lookup ─────────────────────────────────────────────
    let idx = if row_offsets.is_empty() {
        // Fallback: linear scan (only reachable if the snapshot was built
        // without row_offsets, e.g. from `TerminalSnapshot::empty()`).
        let mut current_row: usize = 0;
        let mut i: usize = 0;
        while current_row < row {
            if i >= visible_chars.len() {
                return None;
            }
            if matches!(visible_chars[i], TChar::NewLine) {
                current_row += 1;
            }
            i += 1;
        }
        i
    } else {
        // O(1) path: use the precomputed row-offset table.
        *row_offsets.get(row)?
    };

    // ── Column scan within the target row ────────────────────────────
    let mut pos = idx;
    let mut display_col: usize = 0;
    while pos < visible_chars.len() {
        if matches!(visible_chars[pos], TChar::NewLine) {
            break; // past end of this row
        }
        let w = visible_widths.get(pos).copied().map_or(1, usize::from);
        if col < display_col + w {
            return Some(pos);
        }
        display_col += w;
        pos += 1;
    }

    None // col is beyond the row's content
}

/// Look up the URL (if any) at a given buffer-absolute cell coordinate.
///
/// Converts the buffer-absolute `(cell_row, cell_col)` to a screen-relative
/// position, computes the flat index into `visible_chars`, then searches
/// `visible_tags` for a tag covering that index whose `url` field is `Some`.
///
/// Returns the URL string if found, `None` otherwise.
pub(super) fn url_at_cell(
    cell_row: usize,
    cell_col: usize,
    visible_chars: &[TChar],
    visible_widths: &[u8],
    visible_tags: &[FormatTag],
    window_start: usize,
    row_offsets: &[usize],
) -> Option<String> {
    let screen_row = cell_row.checked_sub(window_start)?;
    let flat_idx = flat_index_for_cell(
        visible_chars,
        visible_widths,
        screen_row,
        cell_col,
        row_offsets,
    )?;
    visible_tags
        .iter()
        .find(|tag| tag.start <= flat_idx && flat_idx < tag.end)
        .and_then(|tag| tag.url.as_ref())
        .map(|u| u.url.clone())
}

/// Convert an egui pointer position to `(col, row)` terminal-grid coordinates.
///
/// Subtracts the terminal area `origin` so that coordinates are relative to
/// the top-left of the terminal grid, not the top-left of the window.
pub(super) fn encode_egui_mouse_pos_as_usize(
    pos: Pos2,
    character_size: (f32, f32),
    origin: Pos2,
) -> (usize, usize) {
    // Subtract the terminal area origin so that coordinates are relative to
    // the top-left of the terminal grid, not the top-left of the window.
    let rel_x = (pos.x - origin.x).max(0.0);
    let rel_y = (pos.y - origin.y).max(0.0);

    let x = ((rel_x / character_size.0).floor())
        .approx_as::<usize>()
        .unwrap_or_else(|_| {
            if rel_x > 0.0 {
                debug!("Mouse x ({}) out of range, clamping to 255", rel_x);
                255
            } else {
                debug!("Mouse x ({}) out of range, clamping to 0", rel_x);
                0
            }
        });
    let y = ((rel_y / character_size.1).floor())
        .approx_as::<usize>()
        .unwrap_or_else(|_| {
            if rel_y > 0.0 {
                debug!("Mouse y ({}) out of range, clamping to 255", rel_y);
                255
            } else {
                debug!("Mouse y ({}) out of range, clamping to 0", rel_y);
                0
            }
        });

    (x, y)
}

/// Convert an egui pointer position to zero-based, floored PHYSICAL PIXEL
/// coordinates relative to the terminal content area's top-left `origin`.
///
/// `MouseEncoding::SgrPixels` (`?1016`) reports sub-cell pixel
/// motion, which `encode_egui_mouse_pos_as_usize`'s cell-floor-division
/// discards before `mouse.rs` ever sees a position. `pixels_per_point`
/// converts the logical-point offset used everywhere else in this module
/// into physical pixels; the clamp/fallback discipline mirrors
/// `encode_egui_mouse_pos_as_usize` exactly. The `255` fallback is a
/// defensive sentinel for a practically-unreachable non-finite position
/// (NaN/infinite `pos` or `pixels_per_point`), not a real coordinate
/// limit — physical pixel offsets for any realistic window size convert
/// to `usize` without needing it.
pub(super) fn encode_egui_mouse_pos_as_pixels(
    pos: Pos2,
    origin: Pos2,
    pixels_per_point: f32,
) -> (usize, usize) {
    let rel_x = (pos.x - origin.x).max(0.0);
    let rel_y = (pos.y - origin.y).max(0.0);

    let px = (rel_x * pixels_per_point).floor();
    let py = (rel_y * pixels_per_point).floor();

    let x = px.approx_as::<usize>().unwrap_or_else(|_| {
        if px > 0.0 {
            debug!("Mouse pixel x ({px}) out of range, clamping to 255");
            255
        } else {
            debug!("Mouse pixel x ({px}) out of range, clamping to 0");
            0
        }
    });
    let y = py.approx_as::<usize>().unwrap_or_else(|_| {
        if py > 0.0 {
            debug!("Mouse pixel y ({py}) out of range, clamping to 255");
            255
        } else {
            debug!("Mouse pixel y ({py}) out of range, clamping to 0");
            0
        }
    });

    (x, y)
}

/// Convert an egui pointer position to a full
/// [`FreminalMousePosition`](crate::gui::mouse::FreminalMousePosition) —
/// both character-cell coordinates and physical-pixel coordinates,
/// relative to the terminal content area's top-left `origin`. Combines [`encode_egui_mouse_pos_as_usize`] and
/// [`encode_egui_mouse_pos_as_pixels`] rather than duplicating either.
pub(super) fn encode_egui_mouse_pos(
    pos: Pos2,
    character_size: (f32, f32),
    origin: Pos2,
    pixels_per_point: f32,
) -> crate::gui::mouse::FreminalMousePosition {
    let (col, row) = encode_egui_mouse_pos_as_usize(pos, character_size, origin);
    let (px, py) = encode_egui_mouse_pos_as_pixels(pos, origin, pixels_per_point);
    crate::gui::mouse::FreminalMousePosition::new_with_pixels(col, row, px, py)
}

#[cfg(test)]
mod visible_window_start_tests {
    use super::*;
    use freminal_terminal_emulator::snapshot::TerminalSnapshot;

    fn snap_with(total_rows: usize, term_height: usize, scroll_offset: usize) -> TerminalSnapshot {
        let mut s = TerminalSnapshot::empty();
        s.total_rows = total_rows;
        s.term_height = term_height;
        s.scroll_offset = scroll_offset;
        s
    }

    #[test]
    fn live_view_at_bottom() {
        // 100 total rows, 24 visible, scrolled to live bottom.
        let snap = snap_with(100, 24, 0);
        assert_eq!(visible_window_start(&snap), 76);
    }

    #[test]
    fn scrolled_back_fully() {
        // 100 total rows, 24 visible, scrolled back 76 rows (to very top).
        let snap = snap_with(100, 24, 76);
        assert_eq!(visible_window_start(&snap), 0);
    }

    #[test]
    fn scrolled_back_partially() {
        let snap = snap_with(100, 24, 10);
        assert_eq!(visible_window_start(&snap), 66);
    }

    #[test]
    fn no_scrollback() {
        // total_rows == term_height → no scrollback, always 0.
        let snap = snap_with(24, 24, 0);
        assert_eq!(visible_window_start(&snap), 0);
    }

    #[test]
    fn fewer_rows_than_height() {
        // Edge case: buffer has fewer rows than visible height.
        let snap = snap_with(10, 24, 0);
        assert_eq!(visible_window_start(&snap), 0);
    }

    // ── running_block_extent ────────────────────────────────────

    #[test]
    fn running_extent_is_cursor_row_not_pane_bottom() {
        // 100 total rows, 24 visible at the live bottom (window starts at 76).
        // A running command whose cursor sits on screen row 5 has output only
        // up to buffer row 81 — the gutter must stop there, NOT at the pane
        // bottom (buffer row 99).
        let mut snap = snap_with(100, 24, 0);
        snap.cursor_pos.y = 5;
        assert_eq!(running_block_extent(&snap), 81);
        // Regression guard: the old (buggy) formula would have produced the
        // pane bottom row.
        let pane_bottom = visible_window_start(&snap) + snap.term_height - 1;
        assert_eq!(pane_bottom, 99);
        assert_ne!(running_block_extent(&snap), pane_bottom);
    }

    #[test]
    fn running_extent_cursor_at_top_of_window() {
        // Cursor on the first visible row → extent equals the window start.
        let mut snap = snap_with(100, 24, 0);
        snap.cursor_pos.y = 0;
        assert_eq!(running_block_extent(&snap), visible_window_start(&snap));
    }

    #[test]
    fn running_extent_accounts_for_scrollback() {
        // Scrolled back 10 rows: the GUI window starts at 66, but the cursor
        // lives in the live window (starts at 76), so screen row 3 is buffer
        // row 79 regardless of how far back the GUI has scrolled.
        let mut snap = snap_with(100, 24, 10);
        snap.cursor_pos.y = 3;
        assert_eq!(visible_window_start(&snap), 66);
        assert_eq!(running_block_extent(&snap), 79);
        snap.scroll_offset = 0;
        assert_eq!(
            running_block_extent(&snap),
            79,
            "independent of the scroll offset"
        );
    }
}

#[cfg(test)]
mod flat_index_for_cell_tests {
    use super::*;
    use crate::gui::test_support::natural_widths;
    use freminal_common::buffer_states::tchar::TChar;

    fn ascii(c: char) -> TChar {
        TChar::Ascii(c as u8)
    }

    /// Build a simple `visible_chars` vec: rows of ASCII chars separated by `NewLine`.
    /// Also returns the `row_offsets` vector (flat index of the first char of each row).
    fn make_visible(rows: &[&str]) -> (Vec<TChar>, Vec<usize>) {
        let mut chars = Vec::new();
        let mut offsets = Vec::new();
        for (i, row) in rows.iter().enumerate() {
            offsets.push(chars.len());
            for c in row.chars() {
                chars.push(ascii(c));
            }
            if i + 1 < rows.len() {
                chars.push(TChar::NewLine);
            }
        }
        (chars, offsets)
    }

    #[test]
    fn first_cell() {
        let (chars, offsets) = make_visible(&["abcde", "fghij"]);
        assert_eq!(
            flat_index_for_cell(&chars, &natural_widths(&chars), 0, 0, &offsets),
            Some(0)
        );
    }

    #[test]
    fn middle_of_first_row() {
        let (chars, offsets) = make_visible(&["abcde", "fghij"]);
        assert_eq!(
            flat_index_for_cell(&chars, &natural_widths(&chars), 0, 2, &offsets),
            Some(2)
        );
    }

    #[test]
    fn start_of_second_row() {
        let (chars, offsets) = make_visible(&["abcde", "fghij"]);
        // Row 0 = 5 chars + 1 NewLine = indices 0..5, NL at 5.
        // Row 1 starts at index 6.
        assert_eq!(
            flat_index_for_cell(&chars, &natural_widths(&chars), 1, 0, &offsets),
            Some(6)
        );
    }

    #[test]
    fn col_beyond_row() {
        let (chars, offsets) = make_visible(&["abc"]);
        // Row has 3 chars (cols 0, 1, 2). Col 5 is out of range.
        assert_eq!(
            flat_index_for_cell(&chars, &natural_widths(&chars), 0, 5, &offsets),
            None
        );
    }

    #[test]
    fn row_beyond_data() {
        let (chars, offsets) = make_visible(&["abc"]);
        assert_eq!(
            flat_index_for_cell(&chars, &natural_widths(&chars), 5, 0, &offsets),
            None
        );
    }

    #[test]
    fn wide_character_handling() {
        // Simulate a row with a wide character (stored width 2) followed by
        // a narrow character.  In the flat vec, the wide char is one TChar
        // entry but occupies 2 display columns.
        let wide = TChar::from('Ｗ'); // fullwidth W, width=2
        let chars = vec![wide, ascii('x')];
        let offsets = vec![0]; // single row

        // Display columns: 0-1 = 'Ｗ', 2 = 'x'
        assert_eq!(
            flat_index_for_cell(&chars, &natural_widths(&chars), 0, 0, &offsets),
            Some(0)
        ); // first col of wide char
        assert_eq!(
            flat_index_for_cell(&chars, &natural_widths(&chars), 0, 1, &offsets),
            Some(0)
        ); // second col of wide char
        assert_eq!(
            flat_index_for_cell(&chars, &natural_widths(&chars), 0, 2, &offsets),
            Some(1)
        ); // 'x'
        assert_eq!(
            flat_index_for_cell(&chars, &natural_widths(&chars), 0, 3, &offsets),
            None
        ); // beyond
    }

    #[test]
    fn empty_visible_chars() {
        let chars: Vec<TChar> = Vec::new();
        assert_eq!(
            flat_index_for_cell(&chars, &natural_widths(&chars), 0, 0, &[]),
            None
        );
    }

    #[test]
    fn multiple_wide_chars() {
        let w1 = TChar::from('Ｗ'); // width 2
        let w2 = TChar::from('Ｘ'); // width 2
        let chars = vec![w1, w2, ascii('z')];
        let offsets = vec![0]; // single row

        // Display layout: cols 0-1 = Ｗ, cols 2-3 = Ｘ, col 4 = z
        assert_eq!(
            flat_index_for_cell(&chars, &natural_widths(&chars), 0, 0, &offsets),
            Some(0)
        );
        assert_eq!(
            flat_index_for_cell(&chars, &natural_widths(&chars), 0, 1, &offsets),
            Some(0)
        );
        assert_eq!(
            flat_index_for_cell(&chars, &natural_widths(&chars), 0, 2, &offsets),
            Some(1)
        );
        assert_eq!(
            flat_index_for_cell(&chars, &natural_widths(&chars), 0, 3, &offsets),
            Some(1)
        );
        assert_eq!(
            flat_index_for_cell(&chars, &natural_widths(&chars), 0, 4, &offsets),
            Some(2)
        );
        assert_eq!(
            flat_index_for_cell(&chars, &natural_widths(&chars), 0, 5, &offsets),
            None
        );
    }

    #[test]
    fn stored_width_not_character_width_drives_columns() {
        // Both entries are narrow ASCII, but the first carries a stored span
        // of 2: the scan must follow the stored widths, so 'y' starts at
        // column 2 rather than column 1.
        let chars = vec![ascii('x'), ascii('y')];
        let widths: Vec<u8> = vec![2, 1];
        let offsets = vec![0];
        assert_eq!(
            flat_index_for_cell(&chars, &widths, 0, 0, &offsets),
            Some(0)
        );
        assert_eq!(
            flat_index_for_cell(&chars, &widths, 0, 1, &offsets),
            Some(0)
        );
        assert_eq!(
            flat_index_for_cell(&chars, &widths, 0, 2, &offsets),
            Some(1)
        );
        assert_eq!(flat_index_for_cell(&chars, &widths, 0, 3, &offsets), None);
        // The linear fallback reads the same widths.
        assert_eq!(flat_index_for_cell(&chars, &widths, 0, 2, &[]), Some(1));
    }

    #[test]
    fn stored_width_applies_after_a_newline() {
        let chars = vec![ascii('a'), TChar::NewLine, ascii('x'), ascii('y')];
        let widths: Vec<u8> = vec![1, 0, 2, 1];
        let offsets = vec![0, 2];
        assert_eq!(
            flat_index_for_cell(&chars, &widths, 1, 2, &offsets),
            Some(3)
        );
    }

    #[test]
    fn fallback_linear_scan_with_empty_offsets() {
        // Verify the linear-scan fallback works when row_offsets is empty.
        let chars = vec![ascii('a'), ascii('b'), TChar::NewLine, ascii('c')];
        assert_eq!(
            flat_index_for_cell(&chars, &natural_widths(&chars), 0, 0, &[]),
            Some(0)
        );
        assert_eq!(
            flat_index_for_cell(&chars, &natural_widths(&chars), 0, 1, &[]),
            Some(1)
        );
        assert_eq!(
            flat_index_for_cell(&chars, &natural_widths(&chars), 1, 0, &[]),
            Some(3)
        );
    }
}

#[cfg(test)]
mod url_at_cell_tests {
    use super::*;
    use crate::gui::test_support::natural_widths;
    use freminal_common::buffer_states::{format_tag::FormatTag, tchar::TChar, url::Url};
    use std::sync::Arc;

    fn ascii(c: char) -> TChar {
        TChar::Ascii(c as u8)
    }

    /// Build a simple `visible_chars` vec: rows of ASCII chars separated by `NewLine`.
    fn make_visible(rows: &[&str]) -> Vec<TChar> {
        let mut chars = Vec::new();
        for (i, row) in rows.iter().enumerate() {
            for c in row.chars() {
                chars.push(ascii(c));
            }
            if i + 1 < rows.len() {
                chars.push(TChar::NewLine);
            }
        }
        chars
    }

    /// URL hover and the context menu over history rows a column switch has
    /// left wider than the pane: both read the snapshot, which is cut at the
    /// pane's edge, and row numbers, which the switch leaves alone.
    #[test]
    fn a_pending_history_row_answers_for_the_pane_columns_only() {
        use freminal_terminal_emulator::interface::TerminalEmulator;

        let (mut emulator, replies) = TerminalEmulator::new_headless(None);
        drop(replies);
        emulator.handle_resize_event(100, 4, 8, 16);
        // A command whose output is a link 95 columns long, then enough lines
        // to put it in the history.
        emulator.handle_incoming_data(
            format!(
                "\x1b]133;A\x07$ \x1b]133;B\x07c\r\n\x1b]133;C\x07\
                 \x1b]8;;http://example.com/t\x07{}\x1b]8;;\x07\r\n\x1b]133;D;0\x07",
                "l".repeat(95)
            )
            .as_bytes(),
        );
        emulator.handle_incoming_data(&b"after\r\n".repeat(8));
        emulator.handle_incoming_data(b"\x1b[?3l");
        assert!(emulator.internal.handler.history_wrap_due(), "setup");
        emulator.set_requested_scroll_offset(usize::MAX);
        let snap = emulator.build_snapshot();

        let url = |row, col| {
            url_at_cell(
                row,
                col,
                &snap.visible_chars,
                &snap.visible_widths,
                &snap.visible_tags,
                visible_window_start(&snap),
                &snap.row_offsets,
            )
        };
        assert_eq!(url(1, 79).as_deref(), Some("http://example.com/t"));
        assert_eq!(url(1, 80), None, "past the pane");
        assert_eq!(url(2, 0), None, "the next row");
        let block = crate::gui::terminal::input::find_block_containing_row(&snap, 1);
        assert!(block.is_some(), "the block's rows are where they were");
    }

    #[test]
    fn url_lookup_follows_stored_widths() {
        // 'x' is narrow but stored as two columns, so column 2 is 'y' (the
        // URL cell) and column 1 is still 'x' (no URL).
        let chars = make_visible(&["xy"]);
        let widths: Vec<u8> = vec![2, 1];
        let tags = vec![plain_tag(0, 1), url_tag(1, 2, "https://example.com")];
        assert_eq!(
            url_at_cell(0, 2, &chars, &widths, &tags, 0, &[]),
            Some("https://example.com".to_string())
        );
        assert_eq!(url_at_cell(0, 1, &chars, &widths, &tags, 0, &[]), None);
    }

    fn url_tag(start: usize, end: usize, url: &str) -> FormatTag {
        FormatTag {
            start,
            end,
            url: Some(Arc::new(Url::new(None, url.to_string()))),
            ..FormatTag::default()
        }
    }

    fn plain_tag(start: usize, end: usize) -> FormatTag {
        FormatTag {
            start,
            end,
            ..FormatTag::default()
        }
    }

    #[test]
    fn cell_inside_url_returns_url() {
        // Row 0: "hello" (indices 0..5)
        // Row 1: "world" (indices 6..11, NL at 5)
        // URL covers indices 1..4 ("ell" in "hello").
        let chars = make_visible(&["hello", "world"]);
        let tags = vec![
            plain_tag(0, 1),
            url_tag(1, 4, "https://example.com"),
            plain_tag(4, 11),
        ];
        let window_start = 0;

        // Cell (row=0, col=2) → flat_idx=2, inside the URL tag [1,4).
        assert_eq!(
            url_at_cell(
                0,
                2,
                &chars,
                &natural_widths(&chars),
                &tags,
                window_start,
                &[]
            ),
            Some("https://example.com".to_string())
        );
    }

    #[test]
    fn cell_outside_url_returns_none() {
        let chars = make_visible(&["hello", "world"]);
        let tags = vec![
            plain_tag(0, 1),
            url_tag(1, 4, "https://example.com"),
            plain_tag(4, 11),
        ];
        let window_start = 0;

        // Cell (row=0, col=0) → flat_idx=0, inside plain tag [0,1).
        assert_eq!(
            url_at_cell(
                0,
                0,
                &chars,
                &natural_widths(&chars),
                &tags,
                window_start,
                &[]
            ),
            None
        );
    }

    #[test]
    fn cell_on_second_row_with_url() {
        // Row 0: "hello" (indices 0..5), NL at 5
        // Row 1: "world" (indices 6..11)
        // URL covers all of row 1: [6, 11).
        let chars = make_visible(&["hello", "world"]);
        let tags = vec![plain_tag(0, 6), url_tag(6, 11, "https://row2.example.com")];
        let window_start = 0;

        // Cell (row=1, col=3) → screen_row=1, flat_idx=9, inside URL tag.
        assert_eq!(
            url_at_cell(
                1,
                3,
                &chars,
                &natural_widths(&chars),
                &tags,
                window_start,
                &[]
            ),
            Some("https://row2.example.com".to_string())
        );
    }

    #[test]
    fn cell_with_nonzero_window_start() {
        // Simulates scrollback: window_start = 10, so buffer row 10 maps
        // to screen row 0.
        let chars = make_visible(&["hello"]);
        let tags = vec![url_tag(0, 5, "https://scroll.example.com")];
        let window_start = 10;

        // Buffer row 10, col 2 → screen_row = 0, flat_idx = 2.
        assert_eq!(
            url_at_cell(
                10,
                2,
                &chars,
                &natural_widths(&chars),
                &tags,
                window_start,
                &[]
            ),
            Some("https://scroll.example.com".to_string())
        );
    }

    #[test]
    fn cell_row_before_window_returns_none() {
        // Buffer row 5 is before window_start=10 → checked_sub underflows.
        let chars = make_visible(&["hello"]);
        let tags = vec![url_tag(0, 5, "https://example.com")];
        let window_start = 10;

        assert_eq!(
            url_at_cell(
                5,
                0,
                &chars,
                &natural_widths(&chars),
                &tags,
                window_start,
                &[]
            ),
            None
        );
    }

    #[test]
    fn cell_col_beyond_row_returns_none() {
        let chars = make_visible(&["abc"]);
        let tags = vec![url_tag(0, 3, "https://example.com")];
        let window_start = 0;

        // Col 10 is way past the 3-char row.
        assert_eq!(
            url_at_cell(
                0,
                10,
                &chars,
                &natural_widths(&chars),
                &tags,
                window_start,
                &[]
            ),
            None
        );
    }

    #[test]
    fn empty_tags_returns_none() {
        let chars = make_visible(&["hello"]);
        let tags: Vec<FormatTag> = Vec::new();
        let window_start = 0;

        assert_eq!(
            url_at_cell(
                0,
                2,
                &chars,
                &natural_widths(&chars),
                &tags,
                window_start,
                &[]
            ),
            None
        );
    }

    #[test]
    fn tag_at_boundary_start_is_inclusive() {
        // URL tag covers [2, 5). Cell at col 2 should match.
        let chars = make_visible(&["abcde"]);
        let tags = vec![
            plain_tag(0, 2),
            url_tag(2, 5, "https://boundary.example.com"),
        ];
        let window_start = 0;

        assert_eq!(
            url_at_cell(
                0,
                2,
                &chars,
                &natural_widths(&chars),
                &tags,
                window_start,
                &[]
            ),
            Some("https://boundary.example.com".to_string())
        );
    }

    #[test]
    fn tag_at_boundary_end_is_exclusive() {
        // URL tag covers [2, 5). Cell at col 5 (flat_idx=5) should NOT match
        // the URL tag — it's at the exclusive boundary.
        let chars = make_visible(&["abcdefgh"]);
        let tags = vec![
            plain_tag(0, 2),
            url_tag(2, 5, "https://boundary.example.com"),
            plain_tag(5, 8),
        ];
        let window_start = 0;

        // Col 4 → flat_idx 4, inside [2,5) → match.
        assert_eq!(
            url_at_cell(
                0,
                4,
                &chars,
                &natural_widths(&chars),
                &tags,
                window_start,
                &[]
            ),
            Some("https://boundary.example.com".to_string())
        );
        // Col 5 → flat_idx 5, NOT inside [2,5) → no match.
        assert_eq!(
            url_at_cell(
                0,
                5,
                &chars,
                &natural_widths(&chars),
                &tags,
                window_start,
                &[]
            ),
            None
        );
    }

    #[test]
    fn multiple_urls_returns_correct_one() {
        // Two URLs on the same row.
        // Row: "abc_xyz_end" (11 chars, indices 0..11)
        // URL 1 covers [0,3): "abc" → https://first.example.com
        // URL 2 covers [4,7): "xyz" → https://second.example.com
        let chars = make_visible(&["abc_xyz_end"]);
        let tags = vec![
            url_tag(0, 3, "https://first.example.com"),
            plain_tag(3, 4),
            url_tag(4, 7, "https://second.example.com"),
            plain_tag(7, 11),
        ];
        let window_start = 0;

        assert_eq!(
            url_at_cell(
                0,
                1,
                &chars,
                &natural_widths(&chars),
                &tags,
                window_start,
                &[]
            ),
            Some("https://first.example.com".to_string())
        );
        assert_eq!(
            url_at_cell(
                0,
                5,
                &chars,
                &natural_widths(&chars),
                &tags,
                window_start,
                &[]
            ),
            Some("https://second.example.com".to_string())
        );
        // Col 3 is the underscore between URLs — plain tag.
        assert_eq!(
            url_at_cell(
                0,
                3,
                &chars,
                &natural_widths(&chars),
                &tags,
                window_start,
                &[]
            ),
            None
        );
    }
}

#[cfg(test)]
mod encode_egui_mouse_pos_tests {
    //! `encode_egui_mouse_pos_as_pixels` / `encode_egui_mouse_pos`.

    use super::*;

    #[test]
    fn pixels_are_floored_and_relative_to_origin() {
        let origin = Pos2::new(10.0, 20.0);
        let pos = Pos2::new(15.5, 23.9);
        // rel = (5.5, 3.9); at ppp=2.0 -> (11.0, 7.8) -> floored (11, 7).
        assert_eq!(encode_egui_mouse_pos_as_pixels(pos, origin, 2.0), (11, 7));
    }

    #[test]
    fn pixels_at_unity_scale_equal_the_logical_offset_floored() {
        let origin = Pos2::new(0.0, 0.0);
        let pos = Pos2::new(42.9, 7.1);
        assert_eq!(encode_egui_mouse_pos_as_pixels(pos, origin, 1.0), (42, 7));
    }

    #[test]
    fn pixels_clamp_to_zero_left_or_above_origin() {
        let origin = Pos2::new(50.0, 50.0);
        let pos = Pos2::new(10.0, 10.0);
        assert_eq!(encode_egui_mouse_pos_as_pixels(pos, origin, 1.0), (0, 0));
    }

    #[test]
    fn two_positions_within_one_cell_produce_distinct_pixels() {
        // Cell size 10x10 logical points, ppp=1.0 -- both positions floor
        // to the same cell but must remain pixel-distinguishable.
        let origin = Pos2::new(0.0, 0.0);
        let a = Pos2::new(21.0, 21.0);
        let b = Pos2::new(22.0, 21.0);
        assert_eq!(
            encode_egui_mouse_pos_as_usize(a, (10.0, 10.0), origin),
            encode_egui_mouse_pos_as_usize(b, (10.0, 10.0), origin),
            "both positions must floor to the same cell"
        );
        assert_ne!(
            encode_egui_mouse_pos_as_pixels(a, origin, 1.0),
            encode_egui_mouse_pos_as_pixels(b, origin, 1.0),
            "pixel coordinates must still distinguish them"
        );
    }

    #[test]
    fn encode_egui_mouse_pos_combines_cell_and_pixel_coordinates() {
        let origin = Pos2::new(0.0, 0.0);
        let pos = Pos2::new(25.0, 15.0);
        let position = encode_egui_mouse_pos(pos, (10.0, 10.0), origin, 2.0);
        assert_eq!(position.x_as_character_column, 2);
        assert_eq!(position.y_as_character_row, 1);
        assert_eq!(position.x_as_physical_pixel, 50);
        assert_eq!(position.y_as_physical_pixel, 30);
    }
}
