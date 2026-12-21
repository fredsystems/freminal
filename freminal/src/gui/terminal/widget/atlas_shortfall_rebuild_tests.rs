// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use super::password_lock_damage_tests::damage_rects;
use super::*;
use crate::gui::atlas::GlyphAtlas;
use crate::gui::test_support::ShowHarness;
use conv2::ConvUtil;

/// Six rows of every printable ASCII glyph, more than a 64 px atlas holds.
fn busy_page() -> Vec<u8> {
    let mut page = b"\x1b[H\x1b[2J".to_vec();
    for row in 0..6_u8 {
        page.extend(b'!'..=b'~');
        if row < 5 {
            page.extend_from_slice(b"\r\n");
        }
    }
    page
}

/// Rows the atlas had no room for are recorded as never rendered and another
/// frame is requested; once the atlas can hold them, the next frame rebuilds
/// exactly those rows and the record is the snapshot's own again.
#[test]
fn rows_the_atlas_had_no_room_for_are_built_again_on_the_next_frame() {
    let mut harness = ShowHarness::new();
    harness.render_state.lock().unwrap().atlas = GlyphAtlas::new(64, 64);
    let snap = harness.feed(&busy_page());

    harness.show_frame(&snap, Vec::new());
    let recorded = harness.cache.last_rendered_row_epochs.clone().unwrap();
    assert!(
        recorded.contains(&RENDERED_NOTHING_EPOCH),
        "no row was marked for another build"
    );
    assert_ne!(
        harness.cache.take_pending_repaint_delay(),
        None,
        "no frame was requested"
    );

    harness.render_state.lock().unwrap().atlas = GlyphAtlas::new(1024, 4096);
    harness.show_frame(&snap, Vec::new());
    let settled = harness.cache.last_rendered_row_epochs.clone().unwrap();
    assert_eq!(*settled, *snap.row_epochs, "the rows were not rebuilt");
}

/// An atlas that can never hold the page stops asking for frames: the rows
/// are tried again while that helps, and once a retry does no better the pane
/// goes quiet instead of repainting for ever.
#[test]
fn a_page_that_can_never_fit_stops_requesting_frames() {
    let mut harness = ShowHarness::new();
    harness.render_state.lock().unwrap().atlas = GlyphAtlas::new(64, 64);
    let snap = harness.feed(&busy_page());

    let mut requested = Vec::new();
    for _ in 0..6 {
        harness.show_frame(&snap, Vec::new());
        requested.push(harness.cache.take_pending_repaint_delay());
    }
    assert_ne!(requested[0], None, "the first shortfall asked for no retry");
    assert_eq!(
        requested.last(),
        Some(&None),
        "still asking for frames: {requested:?}"
    );
}

/// A pane whose busy page does not start on the first row: a finished
/// command block above it (folded when `folded`), `filler` rows of history
/// before that, the view scrolled `offset` rows back.
fn shifted_pane(folded: bool, filler: usize, offset: usize) -> (ShowHarness, TerminalSnapshot) {
    use std::fmt::Write as _;

    let mut harness = ShowHarness::new();
    let mark = "freminal=1;fid=t1";
    let mut text = String::new();
    for line in 0..filler {
        let _ = write!(text, "history {line}\r\n");
    }
    let _ = write!(
        text,
        "\x1b]133;A;{mark}\x07$ ls\x1b]133;B;{mark}\x07\r\n\x1b]133;C;{mark}\x07a\r\nb\r\nc\r\n\x1b]133;D;0;{mark}\x07\r\n"
    );
    for row in 0..5_u8 {
        // Thirty glyphs a row, shifting along, so the rows fit on one line and
        // each brings glyphs the earlier rows lack.
        let first = b'!' + row * 10;
        text.extend((first..first + 30).map(char::from));
        if row < 4 {
            text.push_str("\r\n");
        }
    }
    let fed = harness.feed(text.as_bytes());
    let snap = if offset > 0 {
        harness.scroll_to(offset)
    } else {
        fed
    };
    if folded {
        harness.view_state.fold_all(snap.command_blocks.iter());
    }
    (harness, snap)
}

/// How many glyph instances each screen row holds.
fn glyphs_per_row(harness: &ShowHarness) -> std::collections::BTreeMap<usize, usize> {
    let (_, cell_h) = harness.cell_size_f32();
    let mut counts = std::collections::BTreeMap::new();
    {
        let rs = harness.render_state.lock().unwrap();
        for instance in rs.fg_instances.as_chunks::<13>().0 {
            if let Ok(row) = (instance[1] / cell_h).floor().approx_as::<usize>() {
                *counts.entry(row).or_insert(0) += 1;
            }
        }
    }
    counts
}

/// After a build that left rows out, the retry's damage covers the screen
/// rows that were left out, wherever folds and the scroll offset put them.
fn retry_damages_the_dropped_screen_rows(folded: bool, filler: usize, offset: usize) {
    let (mut reference, reference_snap) = shifted_pane(folded, filler, offset);
    reference.show_frame(&reference_snap, Vec::new());
    let wanted = glyphs_per_row(&reference);

    let (mut harness, snap) = shifted_pane(folded, filler, offset);
    harness.render_state.lock().unwrap().atlas = GlyphAtlas::new(64, 64);
    harness.show_frame(&snap, Vec::new());
    let drawn = glyphs_per_row(&harness);
    let dropped: Vec<usize> = wanted
        .iter()
        .filter(|(row, count)| drawn.get(row).copied().unwrap_or(0) < **count)
        .map(|(row, _)| *row)
        .collect();
    assert!(
        !dropped.is_empty(),
        "the small atlas dropped no row (wanted {wanted:?}, drawn {drawn:?})"
    );

    harness.render_state.lock().unwrap().atlas = GlyphAtlas::new(1024, 4096);
    harness.show_frame(&snap, Vec::new());
    assert_eq!(
        glyphs_per_row(&harness),
        wanted,
        "the retry did not draw every row"
    );
    let damage = damage_rects(&harness).expect("the retry repainted the whole pane, not its rows");
    let (_, cell_h) = harness.cell_size_f32();
    let top = harness.cache.pointer_report_inputs.terminal_rect.min.y;
    for row in dropped {
        let row_top = cell_h.mul_add(row.approx_as::<f32>().unwrap_or(0.0), top);
        assert!(
            damage
                .iter()
                .any(|d| d.min.y <= row_top + 0.5 && d.max.y >= row_top + cell_h - 0.5),
            "screen row {row} was dropped but the damage {damage:?} misses it"
        );
    }
}

#[test]
fn the_retry_damages_the_dropped_rows_on_an_unshifted_page() {
    retry_damages_the_dropped_screen_rows(false, 0, 0);
}

#[test]
fn the_retry_damages_the_dropped_rows_under_a_fold() {
    retry_damages_the_dropped_screen_rows(true, 0, 0);
}

#[test]
fn the_retry_damages_the_dropped_rows_under_a_scroll_offset() {
    retry_damages_the_dropped_screen_rows(false, 30, 2);
}

#[test]
fn the_retry_damages_the_dropped_rows_under_a_fold_with_history_above() {
    retry_damages_the_dropped_screen_rows(true, 20, 0);
}

/// New content on a row that was marked for another try is a content change,
/// not the retry: the retry starts over rather than settling on the rows as
/// they are.
#[test]
fn new_content_on_a_marked_row_restarts_the_retry() {
    let (mut harness, snap) = shifted_pane(false, 0, 0);
    harness.render_state.lock().unwrap().atlas = GlyphAtlas::new(64, 64);
    harness.show_frame(&snap, Vec::new());
    let recorded = harness.cache.last_rendered_row_epochs.clone().unwrap();
    let marked = recorded.iter().position(|e| *e == RENDERED_NOTHING_EPOCH);
    assert!(marked.is_some(), "no row was marked");
    assert_ne!(harness.cache.take_pending_repaint_delay(), None);

    // Overwrite the last busy row, which the small atlas left out.
    let snap = harness.feed(b"\x1b[10;1HQWERTYQWERTY");
    harness.show_frame(&snap, Vec::new());
    assert_ne!(
        harness.cache.take_pending_repaint_delay(),
        None,
        "changed content on a marked row settled the retry"
    );
}
