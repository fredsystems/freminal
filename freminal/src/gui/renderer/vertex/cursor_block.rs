// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Where the main cursor sits in a text sizing block.
//!
//! The cursor addresses one cell, but a block is `columns` cells wide and
//! `scale` rows tall, and its cells are not separate characters. When the
//! cursor is on any cell of a block it is drawn large, over the block: a block
//! cursor covers every cell of it, a bar runs down the block's first column on
//! every row, an underline lies under the block's last row across its full
//! width, and a hollow cursor outlines the whole block. [`CursorBlockExtent`] is
//! the block's rectangle relative to the cursor's own cell, so the cursor's
//! glide between cells moves the large cursor with it.
//!
//! Only part of a block may be on screen (its top row scrolled out, or folded
//! away). The extent is the whole block regardless; what falls outside the pane
//! is clipped by the viewport, and damage is clamped to the pane by its
//! consumers.

use freminal_common::buffer_states::multicell_span::MulticellSpan;
use freminal_common::buffer_states::row_number::RowNumber;
use freminal_terminal_emulator::snapshot::TerminalSnapshot;

use crate::gui::terminal::coords::visible_window_start_for;

/// A block's rectangle in cells, relative to the cell the cursor is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CursorBlockExtent {
    /// How many columns the block begins left of the cursor's column.
    pub cells_left: usize,
    /// How many rows the block begins above the cursor's row.
    pub rows_above: usize,
    /// The block's width in columns.
    pub columns: usize,
    /// The block's height in rows.
    pub rows: usize,
}

/// The block containing the cell at `col` of the row numbered `row`, or `None`
/// when that cell is ordinary text.
///
/// `spans` is a snapshot's block slices: ascending by row, then by column, one
/// per row a block covers. A cursor holding a pending wrap sits on the last
/// column it wrote, so it is on that cell's block, if it has one.
#[must_use]
pub fn cursor_block_extent(
    spans: &[MulticellSpan],
    row: RowNumber,
    col: usize,
) -> Option<CursorBlockExtent> {
    let start = spans.partition_point(|span| span.row < row);
    spans
        .get(start..)
        .unwrap_or_default()
        .iter()
        .take_while(|span| span.row == row)
        .find(|span| col >= span.col && col - span.col < usize::from(span.columns))
        .map(|span| CursorBlockExtent {
            cells_left: col - span.col,
            rows_above: usize::from(span.dy),
            columns: usize::from(span.columns),
            rows: usize::from(span.sizing.scale.get()),
        })
}

/// The block under the snapshot's main cursor, or `None` when the cursor is on
/// an ordinary cell.
///
/// The cursor's row is relative to the top of the live window, the one the PTY
/// operates on, whatever the GUI has scrolled to and however many extra rows a
/// fold put above the window: it is the buffer row numbered
/// `row_number_at(total_rows - term_height + cursor y)`.
#[must_use]
pub fn snapshot_cursor_block(snap: &TerminalSnapshot) -> Option<CursorBlockExtent> {
    let live_start = visible_window_start_for(snap, 0);
    cursor_block_extent(
        snap.multicells(),
        snap.row_number_at(live_start.saturating_add(snap.cursor_pos.y)),
        snap.cursor_pos.x,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use freminal_common::buffer_states::tchar::TChar;
    use freminal_common::buffer_states::text_sizing::{TextScale, TextSizing};

    fn span(row: u64, col: usize, dy: u8, scale: u8, columns: u8) -> MulticellSpan {
        MulticellSpan {
            row: RowNumber::new(row),
            col,
            columns,
            dy,
            sizing: TextSizing {
                scale: TextScale::clamped(u32::from(scale)),
                ..TextSizing::default()
            },
            text: TChar::Ascii(b'x'),
        }
    }

    #[test]
    fn a_cell_of_a_block_is_found_with_its_offsets() {
        let spans = [span(4, 3, 0, 2, 4), span(5, 3, 1, 2, 4)];
        let found = cursor_block_extent(&spans, RowNumber::new(5), 5).unwrap();
        assert_eq!(
            found,
            CursorBlockExtent {
                cells_left: 2,
                rows_above: 1,
                columns: 4,
                rows: 2
            }
        );
    }

    /// A snapshot of `total_rows` buffer rows (row numbers start at `base`),
    /// a window of `term_height`, the cursor at `(x, y)` of the live window,
    /// and `spans` as its blocks.
    fn snapshot(
        (total_rows, term_height, base): (usize, usize, u64),
        cursor: (usize, usize),
        spans: Vec<MulticellSpan>,
    ) -> TerminalSnapshot {
        use freminal_common::buffer_states::cursor::CursorPos;
        let mut snap = TerminalSnapshot::empty();
        snap.total_rows = total_rows;
        snap.term_height = term_height;
        snap.row_base = RowNumber::new(base);
        snap.cursor_pos = CursorPos {
            x: cursor.0,
            y: cursor.1,
        };
        snap.multicells = Some(spans.into());
        snap
    }

    #[test]
    fn the_cursors_row_is_a_logical_row_in_the_live_window() {
        // 100 rows from row number 1000, a 10-row window: the live window
        // starts at index 90, row number 1090; the cursor is on its row 5.
        let mut snap = snapshot((100, 10, 1000), (5, 5), vec![span(1095, 4, 1, 2, 3)]);
        let found = snapshot_cursor_block(&snap).unwrap();
        assert_eq!((found.cells_left, found.rows_above), (1, 1));
        // The same cursor one column past the block is on no block.
        snap.cursor_pos.x = 7;
        assert_eq!(snapshot_cursor_block(&snap), None);
        // And so is one on a row the block does not cover.
        snap.cursor_pos = freminal_common::buffer_states::cursor::CursorPos { x: 5, y: 4 };
        assert_eq!(snapshot_cursor_block(&snap), None);
    }

    #[test]
    fn a_fold_above_the_window_and_a_scrolled_view_do_not_move_the_cursors_block() {
        // The block is under the cursor, on live row 5 (row number 1095).
        let on_block = |extra_rows: usize, scroll_offset: usize| {
            let mut snap = snapshot((100, 10, 1000), (5, 5), vec![span(1095, 4, 1, 2, 3)]);
            snap.window_extra_rows = extra_rows;
            snap.scroll_offset = scroll_offset;
            snapshot_cursor_block(&snap).map(|b| (b.cells_left, b.rows_above))
        };
        // A fold collapsing rows above puts extra rows into the window.
        assert_eq!(on_block(0, 0), Some((1, 1)));
        assert_eq!(on_block(3, 0), Some((1, 1)), "a fold above");
        // The cursor stays in the live window while the view is scrolled back.
        assert_eq!(on_block(0, 4), Some((1, 1)), "scrolled back");
        assert_eq!(on_block(3, 4), Some((1, 1)), "both");
    }

    #[test]
    fn a_cell_outside_every_block_is_none() {
        let spans = [span(4, 3, 0, 2, 4)];
        assert_eq!(cursor_block_extent(&spans, RowNumber::new(4), 2), None);
        assert_eq!(cursor_block_extent(&spans, RowNumber::new(4), 7), None);
        assert_eq!(cursor_block_extent(&spans, RowNumber::new(3), 3), None);
        assert_eq!(cursor_block_extent(&spans, RowNumber::new(9), 3), None);
        assert_eq!(cursor_block_extent(&[], RowNumber::new(4), 3), None);
    }

    #[test]
    fn the_right_block_is_chosen_among_several_on_a_row() {
        let spans = [span(1, 0, 0, 2, 2), span(1, 6, 0, 3, 3)];
        let second = cursor_block_extent(&spans, RowNumber::new(1), 8).unwrap();
        assert_eq!((second.cells_left, second.columns, second.rows), (2, 3, 3));
        let first = cursor_block_extent(&spans, RowNumber::new(1), 1).unwrap();
        assert_eq!((first.cells_left, first.columns, first.rows), (1, 2, 2));
    }

    mod drawn {
        use super::super::super::{
            CURSOR_QUAD_FLOATS, CursorBlinkPhase, CursorDrawParams, DECO_VERTEX_FLOATS,
            ExtraCursorDraw, build_cursor_verts_only,
        };
        use super::super::CursorBlockExtent;
        use crate::gui::terminal::cursor_appearance::CursorAppearance;
        use freminal_common::cursor::CursorVisualStyle;

        const CELL: (u32, u32) = (8, 16);

        /// A block four columns wide and two rows tall, whose top-left cell is
        /// column 4 of row 6; `at` is the cursor's cell within it as
        /// `(columns from the left, rows from the top)`.
        fn on_block(appearance: CursorAppearance, at: (usize, usize)) -> CursorDrawParams {
            CursorDrawParams {
                appearance,
                col: f32::from(u8::try_from(4 + at.0).unwrap()),
                row: f32::from(u8::try_from(6 + at.1).unwrap()),
                color: [0.1, 0.2, 0.3, 1.0],
                x_scale: 1.0,
                blink_on: CursorBlinkPhase::On,
                block: Some(CursorBlockExtent {
                    cells_left: at.0,
                    rows_above: at.1,
                    columns: 4,
                    rows: 2,
                }),
                extras: Vec::new(),
            }
        }

        /// The block's rectangle: x 32 to 64, y 96 to 128.
        const BLOCK: (f32, f32, f32, f32) = (32.0, 96.0, 64.0, 128.0);

        /// `(x0, y0, x1, y1)` of every quad of `verts`.
        fn rects(verts: &[f32]) -> Vec<(f32, f32, f32, f32)> {
            verts
                .as_chunks::<CURSOR_QUAD_FLOATS>()
                .0
                .iter()
                .map(|q| {
                    (
                        q[0],
                        q[1],
                        q[DECO_VERTEX_FLOATS],
                        q[4 * DECO_VERTEX_FLOATS + 1],
                    )
                })
                .collect()
        }

        fn solid(style: CursorVisualStyle) -> CursorAppearance {
            CursorAppearance::Solid(style)
        }

        fn quads(params: &CursorDrawParams) -> Vec<(f32, f32, f32, f32)> {
            rects(&build_cursor_verts_only(CELL.0, CELL.1, params))
        }

        #[test]
        fn a_block_cursor_covers_every_cell_of_the_block_wherever_it_sits() {
            for at in [(0, 0), (3, 0), (0, 1), (2, 1), (3, 1)] {
                let params = on_block(solid(CursorVisualStyle::BlockCursorSteady), at);
                assert_eq!(quads(&params), vec![BLOCK], "cursor at {at:?}");
            }
        }

        #[test]
        fn a_bar_runs_down_the_first_column_of_every_row() {
            for at in [(0, 0), (2, 1)] {
                let params = on_block(solid(CursorVisualStyle::VerticalLineCursorSteady), at);
                // One cell's bar width (a tenth of 8, at least 1), the block's height.
                assert_eq!(quads(&params), vec![(32.0, 96.0, 33.0, 128.0)], "{at:?}");
            }
        }

        #[test]
        fn an_underline_lies_under_the_last_row_across_the_full_width() {
            for at in [(0, 0), (1, 1)] {
                let params = on_block(solid(CursorVisualStyle::UnderlineCursorSteady), at);
                // One cell's underline thickness (a tenth of 16, at least 2).
                assert_eq!(quads(&params), vec![(32.0, 126.0, 64.0, 128.0)], "{at:?}");
            }
        }

        #[test]
        fn a_hollow_cursor_outlines_the_whole_block() {
            let params = on_block(CursorAppearance::Hollow, (2, 1));
            let r = quads(&params);
            assert_eq!(r.len(), 4);
            // One cell's border thickness, here one pixel.
            assert_eq!(r[0], (32.0, 96.0, 64.0, 97.0), "top");
            assert_eq!(r[1], (32.0, 127.0, 64.0, 128.0), "bottom");
            assert_eq!(r[2], (32.0, 97.0, 33.0, 127.0), "left");
            assert_eq!(r[3], (63.0, 97.0, 64.0, 127.0), "right");
        }

        #[test]
        fn hidden_and_blinked_off_cursors_draw_nothing_on_a_block() {
            let hidden = on_block(CursorAppearance::Hidden, (1, 1));
            assert_eq!(quads(&hidden), Vec::new());
            let mut blink = on_block(solid(CursorVisualStyle::BlockCursorBlink), (1, 1));
            blink.blink_on = CursorBlinkPhase::Off;
            assert_eq!(quads(&blink), Vec::new());
            blink.blink_on = CursorBlinkPhase::On;
            assert_eq!(quads(&blink), vec![BLOCK], "the on phase draws the block");
        }

        #[test]
        fn a_hollow_cursor_ignores_the_blink_phase_on_a_block() {
            let mut params = on_block(CursorAppearance::Hollow, (0, 0));
            params.blink_on = CursorBlinkPhase::Off;
            assert_eq!(quads(&params).len(), 4);
        }

        #[test]
        fn the_large_cursor_glides_with_the_cursor() {
            let mut params = on_block(solid(CursorVisualStyle::BlockCursorSteady), (1, 0));
            params.col += 0.5;
            params.row += 0.25;
            assert_eq!(quads(&params), vec![(36.0, 100.0, 68.0, 132.0)]);
        }

        #[test]
        fn a_block_partly_above_the_pane_is_drawn_from_where_it_begins() {
            // The cursor is on the block's lower row of the pane's first row:
            // the block's top row is off screen, above row zero.
            let mut params = on_block(solid(CursorVisualStyle::BlockCursorSteady), (0, 1));
            params.row = 0.0;
            assert_eq!(quads(&params), vec![(32.0, -16.0, 64.0, 16.0)]);
        }

        #[test]
        fn extra_cursors_stay_on_single_cells_inside_a_block() {
            let mut params = on_block(solid(CursorVisualStyle::BlockCursorSteady), (0, 0));
            params.extras.push(ExtraCursorDraw {
                appearance: solid(CursorVisualStyle::BlockCursorSteady),
                row: 7.0,
                col: 5.0,
                cells: 1,
                color: [1.0; 4],
                x_scale: 1.0,
                blink_on: CursorBlinkPhase::On,
            });
            assert_eq!(
                quads(&params),
                vec![BLOCK, (40.0, 112.0, 48.0, 128.0)],
                "the main cursor covers the block; the extra is one cell"
            );
        }

        #[test]
        fn an_ordinary_cell_is_drawn_as_one_cell() {
            let mut params = on_block(solid(CursorVisualStyle::BlockCursorSteady), (0, 0));
            params.block = None;
            assert_eq!(quads(&params), vec![(32.0, 96.0, 40.0, 112.0)]);
        }

        #[test]
        fn the_drawn_rect_is_the_one_the_quads_cover() {
            for at in [(0, 0), (3, 1)] {
                let params = on_block(solid(CursorVisualStyle::BlockCursorSteady), at);
                let (x, y, w, h) = params.drawn_rect(CELL.0, CELL.1);
                assert_eq!((x, y, x + w, y + h), BLOCK);
            }
        }
    }
}
