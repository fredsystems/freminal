// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Tests: recording a splice touches only what the splice can reach.
//!
//! `record_splice_remap` runs on every line feed at the bottom of a region that
//! adjoins the scrollback, so it visits only the prompt marks, command blocks
//! and placements at or after the splice point. It must still leave the buffer
//! exactly as the full pass over every holder of a row number does
//! (`record_reflow_remap`), whatever the marks, blocks and placements look like
//! and wherever the band lies.

use std::sync::Arc;

use freminal_common::buffer_states::{
    command_block::CommandBlock, ftcs::MarkerKey, kitty_graphics::ImageUsageHint,
    row_number::RowNumber,
};

use crate::{
    buffer::{Buffer, images::native_size, reflow_remap::ReflowRemap},
    image_store::{AnimationControl, ImagePixelFormat, ImageProtocol, InlineImage, next_image_id},
    placement_store::PlacementAnchor,
};

const WIDTH: usize = 10;
const HEIGHT: usize = 5;
const LINES: usize = 120;

use super::test_support::ascii_text as text;

fn line(buf: &mut Buffer, s: &str) {
    buf.insert_text(&text(s));
    buf.handle_lf();
    buf.handle_cr();
}

fn image(id: u64) -> InlineImage {
    InlineImage {
        id,
        pixels: Arc::from(vec![0u8; 4]),
        pixel_format: ImagePixelFormat::Rgba8,
        width_px: 8,
        height_px: 16,
        frames: Vec::new(),
        root_gap_ms: 0,
        animation: AnimationControl::default(),
        usage_hint: ImageUsageHint::Persistent,
    }
}

/// Place an image `rows` tall with its origin on retained row `row`.
fn put(buf: &mut Buffer, instance: u64, row: usize, rows: usize) {
    let id = next_image_id();
    buf.insert_image(image(id));
    buf.place_image_at(
        id,
        row,
        0,
        native_size(1, rows),
        ImageProtocol::Kitty,
        None,
        None,
        0,
        None,
        instance,
        None,
    );
}

fn number(buf: &Buffer, index: usize) -> RowNumber {
    buf.rows.number_of(index)
}

/// A buffer with `LINES` lines of history and, spread over all of it: a prompt
/// mark on every row (the first one twice, and one past the last row), command
/// blocks that start above, on and below any band, some that end far below
/// their start, some that start above an older block, and placements of
/// several heights. A mark and a block name a row of the alternate screen's
/// numbers, which a primary splice must leave alone.
fn marked_buffer() -> Buffer {
    let mut buf = Buffer::new(WIDTH, HEIGHT).with_scrollback_limit(1000);
    for i in 0..LINES {
        line(&mut buf, &format!("line {i:03}"));
    }
    let rows = buf.rows().len();

    buf.prompt_rows.clear();
    buf.prompt_rows.push(number(&buf, 0));
    for i in 0..rows {
        buf.prompt_rows.push(number(&buf, i));
    }
    buf.prompt_rows.push(buf.rows.next_number().offset(3));
    buf.prompt_rows.push(RowNumber::ALTERNATE_BASE.offset(3));

    for i in 0..(rows / 3) {
        let start = number(&buf, 3 * i);
        let key = MarkerKey::freminal(format!("block{i}"));
        let mut block = CommandBlock::new_running(start, None, key);
        let at = |offset: usize| number(&buf, (3 * i + offset).min(rows - 1));
        // Every fifth block spans many rows; the one after a long block
        // starts above where the long one ends.
        let span = if i % 5 == 0 { 40 } else { 1 };
        block.command_start_row = Some(at(0));
        block.output_start_row = (i % 4 != 0).then(|| at(1));
        block.end_row = (i % 3 != 0).then(|| at(span));
        buf.command_blocks.push_back(block);
    }
    // A block that starts above the one before it, as after a cursor move up.
    let above = number(&buf, 5);
    buf.command_blocks.push_back(CommandBlock::new_running(
        above,
        None,
        MarkerKey::freminal("above"),
    ));
    // A block that names an alternate-screen row.
    let mut alt = CommandBlock::new_running(number(&buf, 2), None, MarkerKey::freminal("alt"));
    alt.end_row = Some(RowNumber::ALTERNATE_BASE.offset(1));
    buf.command_blocks.push_back(alt);

    for (instance, (row, height)) in [
        (1_u64, (0_usize, 1_usize)),
        (2, (7, 3)),
        (3, (40, 1)),
        (4, (41, 4)),
        (5, (rows - 9, 2)),
        (6, (rows - 4, 3)),
        (7, (rows - 1, 1)),
    ] {
        put(&mut buf, instance, row, height);
    }
    buf
}

/// What a buffer holds under row numbers, comparable across two buffers.
type Held = (
    Vec<RowNumber>,
    Vec<(String, [Option<RowNumber>; 4])>,
    Vec<(u64, RowNumber, u32)>,
);

fn held(buf: &Buffer) -> Held {
    let blocks = buf
        .command_blocks()
        .iter()
        .map(|block| {
            (
                format!("{:?}", block.key),
                [
                    Some(block.prompt_start_row),
                    block.command_start_row,
                    block.output_start_row,
                    block.end_row,
                ],
            )
        })
        .collect();
    let placements = buf
        .placements()
        .iter()
        .filter_map(|placement| match placement.anchor {
            PlacementAnchor::Absolute {
                origin_row,
                origin_col,
            } => Some((placement.instance.get(), origin_row, origin_col)),
            _ => None,
        })
        .collect();
    (buf.prompt_rows().to_vec(), blocks, placements)
}

/// Assert two buffers that took the same splice hold the same marks and blocks
/// and translate row numbers the same, whatever they did with placements.
fn assert_same_marks_blocks_and_remap(
    bounded: &mut Buffer,
    full: &mut Buffer,
    old_end: RowNumber,
    context: &str,
) {
    let (a, b) = (held(bounded), held(full));
    assert_eq!(a.0, b.0, "prompt marks: {context}");
    assert_eq!(a.1, b.1, "command blocks: {context}");

    let (ra, rb) = (
        bounded.take_reflow_remap().expect("a remap was recorded"),
        full.take_reflow_remap().expect("a remap was recorded"),
    );
    for n in 0..(old_end.get() + 6) {
        let row = RowNumber::new(n);
        assert_eq!(ra.map_start(row), rb.map_start(row), "{context}, row {n}");
        assert_eq!(ra.map_end(row), rb.map_end(row), "{context}, row {n}");
        assert_eq!(
            ra.follow_cell(row, 2),
            rb.follow_cell(row, 2),
            "{context}, row {n}"
        );
    }
}

/// Splice `removed` rows out of and `inserted` rows into row `index` of two
/// identical buffers, one through the bounded path and one through the full
/// pass, and assert they hold the same and translate the same.
fn assert_equivalent(index: usize, removed: usize, inserted: usize) {
    let mut bounded = marked_buffer();
    let mut full = marked_buffer();
    let at = number(&bounded, index);
    let old_end = bounded.rows.next_number();
    let _ = (bounded.take_reflow_remap(), full.take_reflow_remap());

    bounded.record_splice_remap(at, removed, inserted, old_end);
    full.record_reflow_remap(ReflowRemap::splice(at, removed, inserted, old_end));

    let context = format!("splice at row index {index}, removed {removed}, inserted {inserted}");
    assert_eq!(held(&bounded).2, held(&full).2, "placements: {context}");
    assert_eq!(
        bounded.placements().len(),
        full.placements().len(),
        "placement count: {context}"
    );
    assert_same_marks_blocks_and_remap(&mut bounded, &mut full, old_end, &context);
}

/// Remove `removed` rows at, or insert `inserted` rows at, row `index` of two
/// identical buffers, one through the bounded path that moves placements by
/// the screen and one through the full pass, and assert the marks, blocks and
/// the remap handed to the GUI are the same. Placements are left out: this
/// path keeps a placement that straddles the region's edge on its screen rows
/// (see `unscroll_tests` and `region_scrollback_tests`), which the full pass,
/// following each placement's first shown row, does not.
fn assert_screen_equivalent(index: usize, removed: usize, inserted: usize) {
    let mut bounded = marked_buffer();
    let mut full = marked_buffer();
    let at = number(&bounded, index);
    let old_end = bounded.rows.next_number();
    let window = number(&bounded, bounded.rows().len() - HEIGHT);
    let _ = (bounded.take_reflow_remap(), full.take_reflow_remap());

    bounded.record_screen_splice_remap(at, removed, inserted, old_end, window);
    full.record_reflow_remap(ReflowRemap::splice(at, removed, inserted, old_end));

    let context = format!("splice at row index {index}, removed {removed}, inserted {inserted}");
    assert_same_marks_blocks_and_remap(&mut bounded, &mut full, old_end, &context);
}

#[test]
fn the_bounded_remap_equals_the_full_pass_for_inserted_bands() {
    let rows = marked_buffer().rows().len();
    for index in [0, 1, 6, 8, 40, 42, rows / 2, rows - 9, rows - 4, rows - 1] {
        for inserted in [1, 3] {
            assert_screen_equivalent(index, 0, inserted);
        }
    }
}

#[test]
fn the_bounded_remap_equals_the_full_pass_for_removed_bands() {
    let rows = marked_buffer().rows().len();
    for index in [0, 1, 6, 8, 40, 42, rows / 2, rows - 9, rows - 4, rows - 2] {
        for removed in [1, 2, 4] {
            assert_screen_equivalent(index, removed, 0);
        }
    }
}

#[test]
fn the_bounded_remap_equals_the_full_pass_for_replaced_bands() {
    let rows = marked_buffer().rows().len();
    for index in [0, 7, 41, rows / 2, rows - 5] {
        assert_equivalent(index, 2, 2);
        assert_equivalent(index, 3, 1);
        assert_equivalent(index, 1, 3);
    }
}

#[test]
fn a_splice_below_every_mark_block_and_placement_changes_nothing_and_keeps_the_log_generation() {
    let mut buf = marked_buffer();
    // Drop the holders that name the alternate namespace or rows past the
    // last, which every splice sees.
    buf.prompt_rows.truncate(buf.prompt_rows.len() - 2);
    buf.command_blocks
        .retain_mut(|block| block.end_row.is_none_or(|row| !row.is_alternate()));
    let kept = held(&buf);
    let generation = buf.command_blocks.generation();
    let placements = buf.placements.generation();

    // A pure insertion after the last row: nothing is at or after it.
    let at = buf.rows.next_number();
    buf.record_splice_remap(at, 0, 2, at);

    assert_eq!(held(&buf), kept);
    assert_eq!(
        buf.command_blocks.generation(),
        generation,
        "no block changed, so the snapshot's copy of the blocks stays valid"
    );
    assert_eq!(buf.placements.generation(), placements);
}

#[test]
fn a_splice_that_moves_a_block_row_advances_the_log_generation() {
    let mut buf = marked_buffer();
    let generation = buf.command_blocks.generation();
    let at = number(&buf, 0);
    let old_end = buf.rows.next_number();

    buf.record_splice_remap(at, 0, 1, old_end);

    assert_ne!(buf.command_blocks.generation(), generation);
}

#[test]
fn prompt_marks_stay_ascending_through_splices() {
    let mut buf = marked_buffer();
    for index in [50, 20, 90, 3] {
        let at = number(&buf, index);
        let old_end = buf.rows.next_number();
        buf.record_splice_remap(at, 2, 0, old_end);
        assert!(
            buf.prompt_rows().is_sorted(),
            "after a splice at row index {index}"
        );
    }
}

#[test]
fn the_running_maximum_of_block_rows_bounds_every_block_before_it() {
    let mut buf = marked_buffer();
    let at = number(&buf, 10);
    let old_end = buf.rows.next_number();
    buf.record_splice_remap(at, 3, 0, old_end);
    let blocks = &buf.command_blocks;
    assert_eq!(blocks.reach_len(), blocks.len());
    let mut running: Option<RowNumber> = None;
    for (index, block) in blocks.iter().enumerate() {
        let top = [
            block.command_start_row,
            block.output_start_row,
            block.end_row,
        ]
        .into_iter()
        .flatten()
        .fold(block.prompt_start_row, RowNumber::max);
        running = Some(running.map_or(top, |r| r.max(top)));
        assert!(
            blocks.reach_at(index) >= running.unwrap_or(top),
            "block {index} is covered by its reach"
        );
    }
}

#[test]
fn consecutive_line_feeds_in_a_region_chain_into_one_stage() {
    let mut buf = Buffer::new(WIDTH, HEIGHT).with_scrollback_limit(1000);
    for i in 0..12 {
        line(&mut buf, &format!("line {i:02}"));
    }
    buf.set_cursor_pos(Some(0), Some(HEIGHT - 1));
    buf.insert_text(&text("STATUS"));
    // The region is every row but the status line.
    buf.set_scroll_region(1, HEIGHT - 1);
    buf.set_cursor_pos(Some(0), Some(HEIGHT - 2));
    let _ = buf.take_reflow_remap();

    for _ in 0..200 {
        buf.handle_lf();
    }

    let remap = buf.take_reflow_remap().expect("the splices were recorded");
    assert!(remap.is_splice_only());
    assert_eq!(
        format!("{remap:?}").matches("Splice(").count(),
        1,
        "a batch of line feeds in one region is one stage, not one per line feed"
    );
}
