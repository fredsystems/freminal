// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Tests: what text, erases, line and character edits, scrolls, reflow and
//! quota eviction do to sixel and iTerm2 placements.
//!
//! Neither protocol has a delete command and neither stamps a cell. A write
//! or an erase over any cell a placement covers deletes the whole placement
//! and frees its image; IL and DL carry a placement that lies wholly inside
//! the shifted rows along and delete one they would tear; reflow keeps a
//! placement on the cell it was put on. A kitty placement is not touched by
//! any of those.

use std::sync::Arc;

use freminal_common::buffer_states::{
    cursor::StateColors, format_tag::FormatTag, kitty_graphics::ImageUsageHint,
    modes::declrmm::Declrmm, tchar::TChar,
};
use freminal_common::colors::TerminalColor;

use crate::buffer::images::native_size;
use crate::{
    buffer::{Buffer, ImagePlacementMode, PlaceImageRequest},
    image_store::{
        AnimationControl, ImagePixelFormat, ImageProtocol, InlineImage, next_image_id,
        next_placement_instance_id,
    },
    placement_store::PlacementAnchor,
};

fn image_of(bytes: usize) -> InlineImage {
    InlineImage {
        id: next_image_id(),
        pixels: Arc::new(vec![0u8; bytes]),
        pixel_format: ImagePixelFormat::Rgba8,
        width_px: 8,
        height_px: 16,
        frames: Vec::new(),
        root_gap_ms: 0,
        animation: AnimationControl::default(),
        usage_hint: ImageUsageHint::Persistent,
    }
}

/// Place a `cols` x `rows` image of `protocol` at the cursor, inline.
fn place(buf: &mut Buffer, protocol: ImageProtocol, cols: usize, rows: usize) -> u64 {
    let image = image_of(cols * rows * 4);
    let id = image.id;
    let _ = buf.place_image(
        image,
        0,
        PlaceImageRequest {
            protocol,
            image_number: None,
            placement_id: None,
            z_index: 0,
            source_crop: None,
            placement_instance: next_placement_instance_id(),
            subcell_offset: None,
            mode: ImagePlacementMode::Inline,
            size: native_size(cols, rows),
        },
    );
    id
}

/// Record a placement of `protocol` with its top-left cell at retained row
/// index `row` and column `col`, returning the image id. A kitty image gets a
/// client id, so the terminal cannot free it on its own.
fn put(
    buf: &mut Buffer,
    protocol: ImageProtocol,
    (row, col): (usize, usize),
    (cols, rows): (usize, usize),
) -> u64 {
    let mut image = image_of(cols * rows * 4);
    if protocol == ImageProtocol::Kitty {
        image.id = u64::try_from(buf.image_store().len() + 1).unwrap();
        while buf.image_store().contains(image.id) {
            image.id += 1;
        }
    }
    let id = image.id;
    buf.image_store_mut().insert(image);
    buf.place_image_at(
        id,
        row,
        col,
        native_size(cols, rows),
        protocol,
        None,
        None,
        0,
        None,
        next_placement_instance_id(),
        None,
    );
    id
}

fn alt_buf(width: usize, height: usize) -> Buffer {
    let mut buf = Buffer::new(width, height);
    buf.enter_fresh_alternate();
    buf
}

fn at(buf: &mut Buffer, x: usize, y: usize) {
    buf.cursor.pos.x = x;
    buf.cursor.pos.y = y;
}

fn is_placed(buf: &Buffer, id: u64) -> bool {
    buf.placements().iter().any(|p| p.key.image_id == id)
}

/// The retained row index and column of the placement of image `id`.
#[track_caller]
fn origin_of(buf: &Buffer, id: u64) -> (usize, u32) {
    let placement = buf
        .placements()
        .iter()
        .find(|p| p.key.image_id == id)
        .expect("the image has a placement");
    let PlacementAnchor::Absolute {
        origin_row,
        origin_col,
    } = placement.anchor
    else {
        panic!("an absolute anchor");
    };
    (
        buf.row_index_of(origin_row).expect("row retained"),
        origin_col,
    )
}

/// A screen with a `kind` placement covering columns 2..=5 of rows 1..=3,
/// and a kitty placement over exactly the same cells.
fn screen_with(kind: ImageProtocol) -> (Buffer, u64, u64) {
    let mut buf = alt_buf(20, 8);
    let overwritable = put(&mut buf, kind, (1, 2), (4, 3));
    let kitty = put(&mut buf, ImageProtocol::Kitty, (1, 2), (4, 3));
    assert_eq!(buf.placements().len(), 2);
    (buf, overwritable, kitty)
}

/// Run `operation` with the cursor at `(x, y)`, then check that the
/// overwritable placement is `deleted` (with its image) and that the kitty
/// placement over the same cells is untouched either way.
#[track_caller]
fn check(
    kind: ImageProtocol,
    (x, y): (usize, usize),
    operation: impl FnOnce(&mut Buffer),
    deleted: bool,
) {
    let (mut buf, id, kitty) = screen_with(kind);
    at(&mut buf, x, y);

    operation(&mut buf);

    assert_eq!(is_placed(&buf, id), !deleted, "{kind:?} placement");
    assert_eq!(
        buf.image_store().contains(id),
        !deleted,
        "{kind:?} image data follows its placement"
    );
    assert!(is_placed(&buf, kitty), "the kitty placement is untouched");
    assert!(buf.image_store().contains(kitty));
    buf.debug_assert_invariants();
}

const BOTH: [ImageProtocol; 2] = [ImageProtocol::Sixel, ImageProtocol::ITerm2];

// ── Cells beneath an image ──────────────────────────────────────────────

fn blue_background() -> FormatTag {
    FormatTag {
        colors: StateColors::default().with_background_color(TerminalColor::Blue),
        ..FormatTag::default()
    }
}

#[test]
fn placing_a_sixel_or_iterm2_image_blanks_the_cells_it_covers_with_the_current_format() {
    for kind in BOTH {
        let mut buf = Buffer::new(20, 8);
        buf.insert_text(&[TChar::Ascii(b'x'), TChar::Ascii(b'y')]);
        buf.current_tag = blue_background();
        at(&mut buf, 0, 0);

        let _ = place(&mut buf, kind, 3, 2);

        for row in 0..2 {
            for col in 0..3 {
                let cell = buf.rows[row].resolve_cell(col);
                assert_eq!(*cell.tchar(), TChar::Space, "{kind:?} ({row},{col}) blank");
                assert_eq!(
                    cell.tag().colors.background_color,
                    TerminalColor::Blue,
                    "{kind:?} ({row},{col}) takes the current background"
                );
                assert!(!cell.has_image(), "no cell carries an image");
            }
        }
        // Cells outside the footprint are untouched.
        assert_eq!(buf.rows[0].resolve_cell(3).tag(), &FormatTag::default());
        assert_eq!(buf.image_cell_count, 0);
        buf.debug_assert_invariants();
    }
}

#[test]
fn placing_a_sixel_over_a_wide_character_cleans_it_up_whole() {
    let mut buf = Buffer::new(20, 8);
    buf.insert_text(&[TChar::from('あ')]);
    assert!(buf.rows[0].resolve_cell(0).is_head());
    // The image starts on the wide character's continuation cell.
    at(&mut buf, 1, 0);

    let _ = place(&mut buf, ImageProtocol::Sixel, 2, 1);

    let head = buf.rows[0].resolve_cell(0);
    assert!(
        !head.is_head() && !head.is_continuation(),
        "no dangling half of the wide character"
    );
    assert!(!buf.rows[0].resolve_cell(1).is_continuation());
    buf.debug_assert_invariants();
}

#[test]
fn a_kitty_put_leaves_the_cells_beneath_it_untouched() {
    let mut buf = Buffer::new(20, 8);
    buf.insert_text(&[TChar::Ascii(b'x'), TChar::Ascii(b'y')]);
    buf.current_tag = blue_background();
    at(&mut buf, 0, 0);

    let _ = place(&mut buf, ImageProtocol::Kitty, 3, 1);

    assert_eq!(*buf.rows[0].resolve_cell(0).tchar(), TChar::Ascii(b'x'));
    assert_eq!(*buf.rows[0].resolve_cell(1).tchar(), TChar::Ascii(b'y'));
    assert_eq!(buf.rows[0].resolve_cell(2).tag(), &FormatTag::default());
}

#[test]
fn a_fixed_origin_sixel_blanks_the_cells_it_covers_with_the_current_format() {
    let mut buf = Buffer::new(20, 4);
    buf.current_tag = blue_background();
    let image = image_of(2 * 2 * 4);
    let _ = buf.place_image(
        image,
        0,
        PlaceImageRequest {
            protocol: ImageProtocol::Sixel,
            image_number: None,
            placement_id: None,
            z_index: 0,
            source_crop: None,
            placement_instance: next_placement_instance_id(),
            subcell_offset: None,
            mode: ImagePlacementMode::FixedOrigin,
            size: native_size(2, 2),
        },
    );

    for row in 0..2 {
        for col in 0..2 {
            assert_eq!(
                buf.rows[row]
                    .resolve_cell(col)
                    .tag()
                    .colors
                    .background_color,
                TerminalColor::Blue
            );
        }
    }
    assert_eq!(
        buf.rows[0].resolve_cell(2).tag().colors.background_color,
        TerminalColor::DefaultBackground
    );
}

#[test]
fn the_cell_owned_count_follows_placements_through_the_buffer() {
    let mut buf = alt_buf(20, 8);
    let _ = put(&mut buf, ImageProtocol::Kitty, (0, 0), (2, 2));
    assert_eq!(buf.placements().cell_owned_len(), 0, "kitty is not counted");

    let sixel = put(&mut buf, ImageProtocol::Sixel, (4, 0), (2, 2));
    let _ = put(&mut buf, ImageProtocol::ITerm2, (6, 10), (2, 1));
    assert_eq!(buf.placements().cell_owned_len(), 2);

    at(&mut buf, 0, 4);
    buf.insert_text(&[TChar::Ascii(b'x')]);
    assert!(!is_placed(&buf, sixel));
    assert_eq!(buf.placements().cell_owned_len(), 1, "text deleted one");

    buf.erase_display();
    assert_eq!(
        buf.placements().cell_owned_len(),
        0,
        "ED 2 removed the rest"
    );
    assert!(buf.placements().is_empty());
}

// ── Text ────────────────────────────────────────────────────────────────

#[test]
fn text_over_one_cell_of_a_placement_deletes_it_whole_and_frees_its_data() {
    for kind in BOTH {
        // Row 2, column 4 is one cell in the middle of the footprint.
        check(
            kind,
            (4, 2),
            |buf| buf.insert_text(&[TChar::Ascii(b'x')]),
            true,
        );
    }
}

#[test]
fn text_beside_a_placement_leaves_it() {
    for kind in BOTH {
        check(
            kind,
            (6, 2),
            |buf| buf.insert_text(&[TChar::Ascii(b'x')]),
            false,
        );
        // The row below the footprint.
        check(
            kind,
            (3, 4),
            |buf| buf.insert_text(&[TChar::Ascii(b'x')]),
            false,
        );
    }
}

#[test]
fn text_that_wraps_onto_a_placement_deletes_it() {
    for kind in BOTH {
        // Row 0, column 18: two cells fit, the third wraps to row 1, whose
        // columns 0..1 are left of the footprint; five more reach column 4.
        check(
            kind,
            (18, 0),
            |buf| {
                let text: Vec<TChar> = "abcdefghij".bytes().map(TChar::Ascii).collect();
                buf.insert_text(&text);
            },
            true,
        );
    }
}

// ── Erases ──────────────────────────────────────────────────────────────

#[test]
fn ed_0_deletes_a_placement_with_a_cell_in_range() {
    for kind in BOTH {
        // First row from column 6: right of the footprint on row 1, but rows
        // 2.. are erased whole.
        check(kind, (6, 1), Buffer::erase_to_end_of_display, true);
        // The first row from column 0 reaches the footprint itself.
        check(kind, (0, 3), Buffer::erase_to_end_of_display, true);
    }
}

#[test]
fn ed_0_right_of_a_placements_last_row_leaves_it() {
    for kind in BOTH {
        check(kind, (6, 3), Buffer::erase_to_end_of_display, false);
    }
}

#[test]
fn ed_1_deletes_a_placement_with_a_row_in_range() {
    for kind in BOTH {
        // Every row up to and including the cursor row counts whole.
        check(kind, (0, 1), Buffer::erase_to_beginning_of_display, true);
        check(kind, (19, 5), Buffer::erase_to_beginning_of_display, true);
    }
}

#[test]
fn ed_1_above_a_placement_leaves_it() {
    for kind in BOTH {
        check(kind, (19, 0), Buffer::erase_to_beginning_of_display, false);
    }
}

#[test]
fn el_deletes_a_placement_on_the_row() {
    for kind in BOTH {
        check(kind, (3, 2), Buffer::erase_line_to_end, true);
        check(kind, (0, 2), Buffer::erase_line_to_end, true);
        check(kind, (3, 2), Buffer::erase_line_to_beginning, true);
        check(kind, (3, 2), Buffer::erase_line, true);
    }
}

#[test]
fn el_0_right_of_a_placement_leaves_it() {
    for kind in BOTH {
        check(kind, (6, 2), Buffer::erase_line_to_end, false);
        // A different row.
        check(kind, (3, 5), Buffer::erase_line, false);
    }
}

#[test]
fn ech_over_one_cell_of_a_placement_deletes_it_whole() {
    for kind in BOTH {
        check(kind, (5, 2), |buf| buf.erase_chars(1), true);
        // A run that starts left of the footprint and reaches into it.
        check(kind, (0, 2), |buf| buf.erase_chars(3), true);
    }
}

#[test]
fn ech_beside_a_placement_leaves_it() {
    for kind in BOTH {
        check(kind, (6, 2), |buf| buf.erase_chars(2), false);
        check(kind, (0, 2), |buf| buf.erase_chars(2), false);
    }
}

#[test]
fn ich_deletes_a_placement_in_the_shifted_range() {
    for kind in BOTH {
        // The range runs from the cursor to the right edge.
        check(kind, (0, 2), |buf| buf.insert_spaces(1), true);
        check(kind, (5, 2), |buf| buf.insert_spaces(1), true);
    }
}

#[test]
fn ich_right_of_a_placement_leaves_it() {
    for kind in BOTH {
        check(kind, (6, 2), |buf| buf.insert_spaces(2), false);
    }
}

#[test]
fn ich_stops_at_the_right_margin() {
    for kind in BOTH {
        let (mut buf, id, _) = screen_with(kind);
        buf.set_declrmm(Declrmm::Enabled);
        // 1-based 8..=12 is columns 7..=11: the footprint is left of it.
        buf.set_left_right_margins(8, 12);
        at(&mut buf, 7, 2);

        buf.insert_spaces(1);

        assert!(is_placed(&buf, id), "{kind:?} is outside the margins");
    }
}

#[test]
fn dch_deletes_a_placement_in_the_deleted_range() {
    for kind in BOTH {
        check(kind, (5, 2), |buf| buf.delete_chars(1), true);
        check(kind, (1, 2), |buf| buf.delete_chars(2), true);
    }
}

#[test]
fn dch_beside_a_placement_leaves_it() {
    for kind in BOTH {
        check(kind, (6, 2), |buf| buf.delete_chars(2), false);
        check(kind, (0, 2), |buf| buf.delete_chars(2), false);
    }
}

#[test]
fn decaln_deletes_a_placement_on_the_screen_and_leaves_a_kitty_one() {
    for kind in BOTH {
        check(kind, (0, 0), Buffer::screen_alignment_test, true);
    }
}

// ── IL and DL ───────────────────────────────────────────────────────────

#[test]
fn il_moves_a_sixel_wholly_inside_the_shifted_rows_with_the_text() {
    for kind in BOTH {
        let mut buf = alt_buf(20, 10);
        let id = put(&mut buf, kind, (4, 3), (2, 2));
        let kitty = put(&mut buf, ImageProtocol::Kitty, (4, 3), (2, 2));
        at(&mut buf, 0, 2);

        buf.insert_lines(2);

        assert_eq!(origin_of(&buf, id), (6, 3), "moved down by two rows");
        assert_eq!(origin_of(&buf, kitty), (4, 3), "kitty does not move");
        buf.debug_assert_invariants();
    }
}

#[test]
fn il_deletes_a_placement_crossing_the_top_of_the_shifted_rows() {
    for kind in BOTH {
        let mut buf = alt_buf(20, 10);
        let id = put(&mut buf, kind, (1, 3), (2, 3));
        let kitty = put(&mut buf, ImageProtocol::Kitty, (1, 3), (2, 3));
        // Rows 1..=3; the shifted rows start at row 2, in the middle of it.
        at(&mut buf, 0, 2);

        buf.insert_lines(1);

        assert!(!is_placed(&buf, id), "a placement cannot be torn");
        assert!(!buf.image_store().contains(id));
        assert_eq!(origin_of(&buf, kitty), (1, 3));
        buf.debug_assert_invariants();
    }
}

#[test]
fn il_deletes_a_placement_the_shift_pushes_out_of_the_region() {
    for kind in BOTH {
        let mut buf = alt_buf(20, 10);
        let id = put(&mut buf, kind, (8, 3), (2, 1));
        at(&mut buf, 0, 2);

        buf.insert_lines(3);

        assert!(!is_placed(&buf, id));
        assert!(!buf.image_store().contains(id));
        buf.debug_assert_invariants();
    }
}

#[test]
fn il_leaves_a_placement_above_the_cursor() {
    for kind in BOTH {
        let mut buf = alt_buf(20, 10);
        let id = put(&mut buf, kind, (0, 3), (2, 2));
        at(&mut buf, 0, 2);

        buf.insert_lines(2);

        assert_eq!(origin_of(&buf, id), (0, 3));
    }
}

#[test]
fn il_inside_a_scroll_region_does_not_move_placements_outside_it() {
    for kind in BOTH {
        let mut buf = alt_buf(20, 10);
        let inside = put(&mut buf, kind, (3, 0), (2, 1));
        let below = put(&mut buf, kind, (8, 0), (2, 1));
        buf.set_scroll_region(3, 6); // rows 2..=5
        at(&mut buf, 0, 3);

        buf.insert_lines(1);

        assert_eq!(origin_of(&buf, inside), (4, 0), "inside the region: moved");
        assert_eq!(origin_of(&buf, below), (8, 0), "below the region: not");
    }
}

#[test]
fn dl_moves_a_placement_wholly_inside_the_shifted_rows_with_the_text() {
    for kind in BOTH {
        let mut buf = alt_buf(20, 10);
        let id = put(&mut buf, kind, (6, 3), (2, 2));
        let kitty = put(&mut buf, ImageProtocol::Kitty, (6, 3), (2, 2));
        at(&mut buf, 0, 2);

        buf.delete_lines(2);

        assert_eq!(origin_of(&buf, id), (4, 3), "moved up by two rows");
        assert_eq!(origin_of(&buf, kitty), (6, 3), "kitty does not move");
        buf.debug_assert_invariants();
    }
}

#[test]
fn dl_deletes_a_placement_the_deletion_pushes_above_the_cursor() {
    for kind in BOTH {
        let mut buf = alt_buf(20, 10);
        let id = put(&mut buf, kind, (3, 3), (2, 1));
        at(&mut buf, 0, 2);

        buf.delete_lines(2);

        assert!(!is_placed(&buf, id), "it was among the rows deleted");
        assert!(!buf.image_store().contains(id));
        buf.debug_assert_invariants();
    }
}

#[test]
fn dl_deletes_a_placement_crossing_the_bottom_of_the_region() {
    for kind in BOTH {
        let mut buf = alt_buf(20, 10);
        let id = put(&mut buf, kind, (4, 3), (2, 4));
        buf.set_scroll_region(1, 6); // rows 0..=5; the placement runs 4..=7
        at(&mut buf, 0, 2);

        buf.delete_lines(1);

        assert!(!is_placed(&buf, id));
        buf.debug_assert_invariants();
    }
}

#[test]
fn il_on_the_primary_screen_moves_a_sixel_too() {
    let mut buf = Buffer::new(20, 10);
    for _ in 0..9 {
        buf.handle_lf();
    }
    at(&mut buf, 3, 4);
    let id = place(&mut buf, ImageProtocol::Sixel, 2, 1);
    at(&mut buf, 0, 2);

    buf.insert_lines(2);

    assert_eq!(origin_of(&buf, id), (6, 3));
    buf.debug_assert_invariants();
}

#[test]
fn declrmm_confined_il_deletes_a_sixel_in_the_band_and_leaves_one_outside() {
    for kind in BOTH {
        let mut buf = alt_buf(20, 10);
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_left_right_margins(1, 8); // columns 0..=7
        let in_band = put(&mut buf, kind, (4, 3), (2, 1));
        let outside = put(&mut buf, kind, (4, 12), (2, 1));
        at(&mut buf, 0, 2);

        buf.insert_lines(1);

        assert!(!is_placed(&buf, in_band), "{kind:?} in the band is deleted");
        assert!(!buf.image_store().contains(in_band));
        assert_eq!(
            origin_of(&buf, outside),
            (4, 12),
            "outside the band nothing moved"
        );
        buf.debug_assert_invariants();
    }
}

#[test]
fn declrmm_confined_dl_deletes_a_sixel_in_the_band() {
    let mut buf = alt_buf(20, 10);
    buf.set_declrmm(Declrmm::Enabled);
    buf.set_left_right_margins(1, 8);
    let in_band = put(&mut buf, ImageProtocol::Sixel, (5, 6), (2, 1));
    at(&mut buf, 0, 2);

    buf.delete_lines(1);

    assert!(!is_placed(&buf, in_band));
    assert!(!buf.image_store().contains(in_band));
}

// ── Index scrolls ───────────────────────────────────────────────────────

#[test]
fn su_moves_a_sixel_up_with_the_text_on_the_alternate_screen() {
    let mut buf = alt_buf(20, 10);
    let id = put(&mut buf, ImageProtocol::Sixel, (4, 3), (2, 2));

    buf.scroll_region_up_n(1);

    assert_eq!(origin_of(&buf, id), (3, 3));
    buf.debug_assert_invariants();
}

#[test]
fn sd_inside_a_region_moves_a_sixel_inside_it_and_deletes_one_pushed_out() {
    let mut buf = alt_buf(20, 10);
    let inside = put(&mut buf, ImageProtocol::ITerm2, (3, 0), (2, 1));
    let at_bottom = put(&mut buf, ImageProtocol::Sixel, (5, 0), (2, 1));
    buf.set_scroll_region(3, 6); // rows 2..=5

    buf.scroll_region_down_n(1);

    assert_eq!(origin_of(&buf, inside), (4, 0));
    assert!(!is_placed(&buf, at_bottom), "pushed out of the region");
    assert!(!buf.image_store().contains(at_bottom));
}

// ── Cursor ──────────────────────────────────────────────────────────────

#[test]
fn an_inline_sixel_or_iterm2_image_parks_the_cursor_below_it_at_column_zero() {
    for kind in BOTH {
        let mut buf = Buffer::new(20, 10);
        at(&mut buf, 4, 0);

        let id = place(&mut buf, kind, 3, 2);

        assert_eq!((buf.cursor.pos.x, buf.cursor.pos.y), (0, 2), "{kind:?}");
        assert_eq!(origin_of(&buf, id), (0, 4));
        assert_eq!(buf.image_cell_count, 0, "no cell carries an image");
        // Text at the cursor is below the image: the placement survives it.
        buf.insert_text(&[TChar::Ascii(b'x')]);
        assert!(is_placed(&buf, id));
    }
}

// ── Reflow ──────────────────────────────────────────────────────────────

fn write_line(buf: &mut Buffer, text: &str) {
    let text: Vec<TChar> = text.bytes().map(TChar::Ascii).collect();
    buf.insert_text(&text);
}

#[test]
fn narrowing_keeps_a_placement_on_its_origin_cell() {
    let mut buf = Buffer::new(20, 10);
    write_line(&mut buf, "ABCDEFGHIJKLMNOPQRST");
    buf.handle_lf();
    at(&mut buf, 3, 1);
    let id = place(&mut buf, ImageProtocol::Sixel, 2, 2);
    assert_eq!(origin_of(&buf, id), (1, 3));

    buf.reflow_to_width(8);

    // The 20-cell line is now rows 0..=2, so the image's line starts at row 3.
    assert_eq!(
        buf.rows.len(),
        6,
        "three text rows, two image rows, one blank"
    );
    assert_eq!(origin_of(&buf, id), (3, 3));
    assert!(buf.image_store().contains(id));
    buf.debug_assert_invariants();
}

#[test]
fn widening_keeps_a_placement_on_its_origin_cell() {
    let mut buf = Buffer::new(10, 10);
    write_line(&mut buf, "ABCDEFGHIJKLMNO");
    buf.handle_lf();
    at(&mut buf, 4, 2);
    let id = place(&mut buf, ImageProtocol::ITerm2, 3, 1);
    assert_eq!(origin_of(&buf, id), (2, 4));

    buf.reflow_to_width(20);

    // The 15-cell line now fits one row, so the image's line moves up to row 1.
    assert_eq!(origin_of(&buf, id), (1, 4));
    buf.debug_assert_invariants();
}

#[test]
fn text_beside_an_image_rewraps_with_its_line() {
    let mut buf = Buffer::new(20, 10);
    let id = place(&mut buf, ImageProtocol::Sixel, 3, 2);
    // Text on the image's first row, to the right of it.
    at(&mut buf, 5, 0);
    write_line(&mut buf, "ABCDEFGHIJKLMNO");
    assert!(is_placed(&buf, id), "the text is beside the image");
    let rows_before = buf.rows.len();

    buf.reflow_to_width(8);

    assert!(
        buf.rows.len() > rows_before,
        "the line the image starts on is re-wrapped like any other"
    );
    assert_eq!(origin_of(&buf, id), (0, 0), "the image stays on its cell");
    assert!(buf.image_store().contains(id));
    buf.debug_assert_invariants();
}

#[test]
fn narrowing_below_a_placements_origin_column_deletes_it() {
    let mut buf = alt_buf(20, 10);
    let id = put(&mut buf, ImageProtocol::Sixel, (2, 12), (2, 1));

    let _ = buf.set_size(10, 10, 0);

    assert!(!is_placed(&buf, id));
    assert!(!buf.image_store().contains(id));
}

// ── Quota eviction ──────────────────────────────────────────────────────

/// Bytes per image: three of them exceed the 320 MB base quota, two do not.
const BIG: usize = 130 * 1024 * 1024;

#[test]
fn quota_eviction_prefers_an_unplaced_image_over_a_placed_one_even_if_newer() {
    let mut buf = Buffer::new(20, 10);
    // A is the oldest, and a placement shows it.
    let a = image_of(BIG);
    let a_id = a.id;
    buf.insert_image(a);
    buf.place_image_at(
        a_id,
        0,
        0,
        native_size(1, 1),
        ImageProtocol::Sixel,
        None,
        None,
        0,
        None,
        next_placement_instance_id(),
        None,
    );
    // B is newer and nothing shows it.
    let b = image_of(BIG);
    let b_id = b.id;
    buf.insert_image(b);
    // C pushes the store past the quota and is itself protected.
    let c = image_of(BIG);
    let c_id = c.id;
    buf.insert_image(c);

    assert!(buf.image_store().contains(a_id), "the placed image is kept");
    assert!(!buf.image_store().contains(b_id), "the unplaced one goes");
    assert!(buf.image_store().contains(c_id), "the new one is protected");
}

#[test]
fn quota_eviction_sees_a_placement_removed_since_the_last_insert() {
    let mut buf = alt_buf(20, 10);
    // A has a placement that is then removed; B has one that stays.
    let a = image_of(BIG);
    let a_id = 7;
    let a = InlineImage { id: a_id, ..a };
    buf.insert_image(a);
    buf.place_image_at(
        a_id,
        0,
        0,
        native_size(1, 1),
        ImageProtocol::Kitty,
        None,
        None,
        0,
        None,
        next_placement_instance_id(),
        None,
    );
    let b = image_of(BIG);
    let b_id = b.id;
    buf.insert_image(b);
    buf.place_image_at(
        b_id,
        2,
        0,
        native_size(1, 1),
        ImageProtocol::Sixel,
        None,
        None,
        0,
        None,
        next_placement_instance_id(),
        None,
    );
    let _ = buf.remove_placements_matching(
        crate::placement_store::PlacementSelector::Image(a_id),
        crate::placement_store::VirtualPolicy::Keep,
    );
    assert!(buf.image_store().contains(a_id), "kitty data outlives it");

    let c = image_of(BIG);
    let c_id = c.id;
    buf.insert_image(c);

    assert!(
        !buf.image_store().contains(a_id),
        "A is oldest, and no placement shows it any more"
    );
    assert!(buf.image_store().contains(b_id));
    assert!(buf.image_store().contains(c_id));
}
