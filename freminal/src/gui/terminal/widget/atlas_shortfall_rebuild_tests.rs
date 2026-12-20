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

/// Show frames until the pane stops asking for another, as a pane whose
/// retries have settled does. Returns how many frames that took.
fn show_until_settled(harness: &mut ShowHarness, snap: &TerminalSnapshot) -> usize {
    for frame in 1..=12 {
        harness.show_frame(snap, Vec::new());
        if harness.cache.take_pending_repaint_delay().is_none() {
            return frame;
        }
    }
    panic!("the pane never stopped requesting frames");
}

/// What changes between the settle and the build that draws the rows left out.
#[derive(Clone, Copy)]
enum UnrelatedChange {
    /// A fully drawn row is overwritten by new output, which snaps a scrolled
    /// view to the bottom.
    Output,
    /// A selection is made on a fully drawn row and the same snapshot is shown
    /// again, so the view stays where it was.
    Selection,
}

/// Rows a settled shortfall left out are drawn by a later build once the atlas
/// has room, and that build's damage names them, wherever folds and the scroll
/// offset put them: the build is for an unrelated change, which alone would
/// leave the newly drawn glyphs unpresented.
///
/// Answers the screen rows among the left-out ones that hold a fold's
/// placeholder line.
fn settled_rows_are_presented_when_drawn(
    make_pane: impl Fn() -> (ShowHarness, TerminalSnapshot),
    change: UnrelatedChange,
) -> Vec<usize> {
    let (mut reference, reference_snap) = make_pane();
    reference.show_frame(&reference_snap, Vec::new());
    let wanted = glyphs_per_row(&reference);

    let (mut harness, snap) = make_pane();
    let offset = snap.scroll_offset;
    harness.render_state.lock().unwrap().atlas = GlyphAtlas::new(64, 64);
    let frames = show_until_settled(&mut harness, &snap);
    assert!(frames > 1, "the shortfall never retried");
    let drawn = glyphs_per_row(&harness);
    let dropped: Vec<usize> = wanted
        .iter()
        .filter(|(row, count)| drawn.get(row).copied().unwrap_or(0) < **count)
        .map(|(row, _)| *row)
        .collect();
    assert!(
        !dropped.is_empty(),
        "the settled atlas left no row out (wanted {wanted:?}, drawn {drawn:?})"
    );

    // Room appears; something unrelated changes (the cursor is put back, so
    // its own quads do not stand in for the rows under test).
    harness.render_state.lock().unwrap().atlas = GlyphAtlas::new(1024, 4096);
    let snap = match change {
        UnrelatedChange::Output => {
            let after = harness.feed(b"\x1b7\x1b[1;1H$ sl\x1b8");
            assert_eq!(after.scroll_offset, snap.scroll_offset, "the view moved");
            after
        }
        UnrelatedChange::Selection => {
            let layout = FoldLayout::new(&snap, &harness.view_state.folded_blocks);
            let row = (0..snap.term_height)
                .filter(|screen| !dropped.contains(screen))
                .find_map(|screen| match layout.left_out_row(&snap, screen) {
                    Some(LeftOutRow::Row(row)) => Some(row),
                    _ => None,
                })
                .expect("every row was left out or folded");
            let cell = |col| crate::gui::view_state::LogicalCell { col, row };
            harness.view_state.selection.anchor = Some(cell(0));
            harness.view_state.selection.end = Some(cell(2));
            harness.view_state.selection.is_selecting = false;
            snap
        }
    };
    harness.show_frame(&snap, Vec::new());
    assert_eq!(snap.scroll_offset, offset, "the view is not where it was");

    let layout = FoldLayout::new(&snap, &harness.view_state.folded_blocks);
    let folds: Vec<usize> = dropped
        .iter()
        .copied()
        .filter(|&row| matches!(layout.left_out_row(&snap, row), Some(LeftOutRow::Fold(_))))
        .collect();

    let now = glyphs_per_row(&harness);
    for row in &dropped {
        assert_eq!(
            now.get(row),
            wanted.get(row),
            "screen row {row} was not drawn once there was room"
        );
    }
    assert!(
        matches!(
            harness.cache.last_frame_cursor_damage,
            crate::gui::renderer::PaneFrameDamage::Region(_)
        ),
        "the build was not a bounded rebuild: {:?}",
        harness.cache.last_frame_cursor_damage
    );
    let damage = damage_rects(&harness).expect("the build repainted the whole pane, not its rows");
    assert!(!damage.is_empty(), "the build reported no damage");
    let (_, cell_h) = harness.cell_size_f32();
    let top = harness.cache.pointer_report_inputs.terminal_rect.min.y;
    for &row in &dropped {
        let row_top = cell_h.mul_add(row.approx_as::<f32>().unwrap_or(0.0), top);
        assert!(
            damage
                .iter()
                .any(|d| d.min.y <= row_top + 0.5 && d.max.y >= row_top + cell_h - 0.5),
            "screen row {row} was left out, then drawn, but the damage {damage:?} misses it"
        );
    }
    folds
}

#[test]
fn settled_rows_are_presented_when_drawn_on_an_unshifted_page() {
    let _ = settled_rows_are_presented_when_drawn(
        || shifted_pane(false, 0, 0),
        UnrelatedChange::Output,
    );
}

#[test]
fn settled_rows_are_presented_when_drawn_under_a_fold() {
    let _ =
        settled_rows_are_presented_when_drawn(|| shifted_pane(true, 0, 0), UnrelatedChange::Output);
}

#[test]
fn settled_rows_are_presented_when_drawn_under_a_fold_with_history_above() {
    let _ = settled_rows_are_presented_when_drawn(
        || shifted_pane(true, 20, 0),
        UnrelatedChange::Output,
    );
}

#[test]
fn settled_rows_are_presented_when_drawn_under_a_scroll_offset() {
    let _ = settled_rows_are_presented_when_drawn(
        || shifted_pane(false, 30, 2),
        UnrelatedChange::Selection,
    );
}

#[test]
fn settled_rows_are_presented_when_drawn_under_a_fold_and_a_scroll_offset() {
    let _ = settled_rows_are_presented_when_drawn(
        || shifted_pane(true, 30, 2),
        UnrelatedChange::Selection,
    );
}

/// A pane whose shortfall settled asks for no frame and reports no damage
/// while nothing changes: an idle screen does not rebuild.
#[test]
fn an_idle_settled_pane_requests_no_frame_and_reports_no_damage() {
    let (mut harness, snap) = shifted_pane(false, 0, 0);
    harness.render_state.lock().unwrap().atlas = GlyphAtlas::new(64, 64);
    show_until_settled(&mut harness, &snap);
    for _ in 0..4 {
        harness.show_frame(&snap, Vec::new());
        assert_eq!(harness.cache.take_pending_repaint_delay(), None);
        assert_eq!(
            damage_rects(&harness),
            Some(Vec::new()),
            "an idle frame reported damage"
        );
    }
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

/// A row left out is named by its logical row number or its fold, so a view
/// scrolled further back, or a fold above it, puts it on another screen row
/// without making it another row.
#[test]
fn a_left_out_row_keeps_its_identity_under_a_fold_and_a_scroll_offset() {
    use crate::gui::folding::{FoldRange, RowMap};
    use freminal_common::buffer_states::command_block::CommandBlockId;

    let (_harness, snap) = shifted_pane(false, 0, 0);
    let fold = FoldRange {
        command_block_id: CommandBlockId(3),
        start_row: 3,
        end_row: 5,
        block_total_rows: 3,
    };
    let at = |row: usize| LeftOutRow::Row(snap.row_number_at(row));

    // Unshifted: screen row N is snapshot row N.
    let plain = FoldLayout::from_parts(4, RowMap::new(10, &[]), 0);
    assert_eq!(plain.left_out_row(&snap, 2), Some(at(6)));

    // Scrolled so two rendered rows are above the screen: the same row sits
    // two screen rows higher.
    let scrolled = FoldLayout::from_parts(4, RowMap::new(10, &[]), 2);
    assert_eq!(scrolled.left_out_row(&snap, 0), Some(at(6)));

    // Folded: the placeholder is named by its block, and rows past it by
    // their own numbers, not by their screen rows.
    let folded = FoldLayout::from_parts(4, RowMap::new(10, &[fold]), 0);
    assert_eq!(
        folded.left_out_row(&snap, 3),
        Some(LeftOutRow::Fold(fold.command_block_id))
    );
    assert_eq!(folded.left_out_row(&snap, 4), Some(at(10)));
    assert_eq!(folded.left_out_row(&snap, 8), None);
}

/// Five busy rows, then a finished command block folded below them: the small
/// atlas is spent before the placeholder line is reached, so the placeholder
/// is among the rows left out.
fn busy_then_folded_pane() -> (ShowHarness, TerminalSnapshot) {
    use std::fmt::Write as _;

    let mut harness = ShowHarness::new();
    let mark = "freminal=1;fid=t1";
    let mut text = String::new();
    for row in 0..5_u8 {
        let first = b'!' + row * 10;
        text.extend((first..first + 30).map(char::from));
        text.push_str("\r\n");
    }
    let _ = write!(
        text,
        "\x1b]133;A;{mark}\x07$ ls\x1b]133;B;{mark}\x07\r\n\x1b]133;C;{mark}\x07a\r\nb\r\nc\r\n\x1b]133;D;0;{mark}\x07\r\n"
    );
    let snap = harness.feed(text.as_bytes());
    harness.view_state.fold_all(snap.command_blocks.iter());
    (harness, snap)
}

/// A fold's placeholder line that the settled atlas left out is remembered by
/// its block, and presented when a later build draws it.
#[test]
fn a_settled_fold_placeholder_is_presented_when_drawn() {
    let folds =
        settled_rows_are_presented_when_drawn(busy_then_folded_pane, UnrelatedChange::Selection);
    assert!(
        !folds.is_empty(),
        "the small atlas left no fold placeholder out"
    );
}

/// The atlas gains some room, not enough for everything: the build that
/// finds it draws and presents some of the remembered rows, leaves the rest
/// out, and the pane then retries and settles again instead of repainting for
/// ever.
#[test]
fn partial_room_presents_the_rows_it_draws_and_the_pane_settles_again() {
    let (mut reference, reference_snap) = shifted_pane(false, 0, 0);
    reference.show_frame(&reference_snap, Vec::new());
    let wanted = glyphs_per_row(&reference);

    let (mut harness, snap) = shifted_pane(false, 0, 0);
    harness.render_state.lock().unwrap().atlas = GlyphAtlas::new(64, 64);
    show_until_settled(&mut harness, &snap);
    let short = |harness: &ShowHarness| -> Vec<usize> {
        let drawn = glyphs_per_row(harness);
        wanted
            .iter()
            .filter(|(row, count)| drawn.get(row).copied().unwrap_or(0) < **count)
            .map(|(row, _)| *row)
            .collect()
    };
    let before = short(&harness);

    harness.render_state.lock().unwrap().atlas = GlyphAtlas::new(PARTIAL_ATLAS, PARTIAL_ATLAS);
    // A selection on a row that is fully drawn changes nothing else.
    let row = (0..snap.term_height)
        .find(|screen| !before.contains(screen))
        .expect("every row was left out");
    let layout = FoldLayout::new(&snap, &harness.view_state.folded_blocks);
    let Some(LeftOutRow::Row(row)) = layout.left_out_row(&snap, row) else {
        panic!("the row is not a buffer row");
    };
    let cell = |col| crate::gui::view_state::LogicalCell { col, row };
    harness.view_state.selection.anchor = Some(cell(0));
    harness.view_state.selection.end = Some(cell(2));
    harness.view_state.selection.is_selecting = false;
    harness.show_frame(&snap, Vec::new());

    let after = short(&harness);
    let drawn_now: Vec<usize> = before
        .iter()
        .copied()
        .filter(|row| !after.contains(row))
        .collect();
    assert!(
        !drawn_now.is_empty() && !after.is_empty(),
        "the atlas gave no partial room (short before {before:?}, after {after:?})"
    );
    let damage = damage_rects(&harness).expect("the build repainted the whole pane, not its rows");
    let (_, cell_h) = harness.cell_size_f32();
    let top = harness.cache.pointer_report_inputs.terminal_rect.min.y;
    for row in drawn_now {
        let row_top = cell_h.mul_add(row.approx_as::<f32>().unwrap_or(0.0), top);
        assert!(
            damage
                .iter()
                .any(|d| d.min.y <= row_top + 0.5 && d.max.y >= row_top + cell_h - 0.5),
            "screen row {row} was drawn with the room that appeared, but the damage {damage:?} misses it"
        );
    }
    // Still short: the pane asks for another frame, and the retries end.
    assert_ne!(harness.cache.take_pending_repaint_delay(), None);
    show_until_settled(&mut harness, &snap);
}

/// An atlas edge, in pixels, that holds some of the rows 64 pixels could not
/// and not all of them.
const PARTIAL_ATLAS: u32 = 96;

/// A settled state over `rows`, numbered as `snap` numbers them.
fn settled_over(rows: Vec<LeftOutRow>, snap: &TerminalSnapshot) -> AtlasShortfall {
    AtlasShortfall::Settled(LeftOutRows {
        rows: rows.into(),
        reflow: snap.reflow_latest,
    })
}

/// A resize that re-wraps the rows above a left-out row renumbers it; the
/// remembered number follows the text, and a fold is untouched.
#[test]
fn a_remembered_row_follows_its_text_through_a_reflow() {
    let mut harness = ShowHarness::new();
    let before = harness.feed(b"alpha\r\nbravo\r\ncharlie\r\n");
    let bravo = harness.row_starting_with(&before, "bravo");
    let fold = LeftOutRow::Fold(freminal_common::buffer_states::command_block::CommandBlockId(9));
    let state = settled_over(vec![LeftOutRow::Row(bravo), fold], &before);

    let after = harness.resize_to_cols(4);
    assert!(after.reflow_latest > before.reflow_latest, "no reflow");
    let moved = harness.row_starting_with(&after, "brav");
    assert_ne!(moved, bravo, "the re-wrap did not move the row");
    assert_eq!(
        *state.left_out(&after),
        [LeftOutRow::Row(moved), fold],
        "the row did not follow its text"
    );
}

/// A remembered row the reflow no longer has is forgotten, not renamed.
#[test]
fn a_remembered_row_a_reflow_drops_is_forgotten() {
    let mut harness = ShowHarness::new();
    let before = harness.feed(b"alpha\r\nbravo\r\n");
    let past_the_end = before.row_number_at(before.total_rows + 50);
    let state = settled_over(vec![LeftOutRow::Row(past_the_end)], &before);

    let after = harness.resize_to_cols(4);
    assert!(after.reflow_latest > before.reflow_latest, "no reflow");
    assert!(state.left_out(&after).is_empty());
}

/// With no reflow since the settled build the rows are returned as they are.
#[test]
fn remembered_rows_are_unchanged_without_a_reflow() {
    let mut harness = ShowHarness::new();
    let snap = harness.feed(b"alpha\r\nbravo\r\n");
    let row = LeftOutRow::Row(harness.row_starting_with(&snap, "bravo"));
    let state = settled_over(vec![row], &snap);
    assert_eq!(*state.left_out(&snap), [row]);
}
