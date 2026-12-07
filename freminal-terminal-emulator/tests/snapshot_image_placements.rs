// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The snapshot's `image_placements` list: which placements it carries, how it
//! is reused between snapshots, and how it feeds `images`.
//!
//! Every case drives the emulator through kitty graphics bytes, the way a
//! program would, and reads the published snapshot.

use std::sync::Arc;

use freminal_terminal_emulator::interface::TerminalEmulator;
use freminal_terminal_emulator::snapshot::TerminalSnapshot;

/// A headless 20x5 emulator and the PTY channel it replies on (kept alive so
/// the channel never disconnects).
fn emulator() -> (
    TerminalEmulator,
    crossbeam_channel::Receiver<freminal_common::pty_write::PtyWrite>,
) {
    let (mut emu, rx) = TerminalEmulator::new_headless(None);
    let _ = emu.set_win_size(20, 5, 8, 16);
    (emu, rx)
}

/// Transmit and display a 1x1 RGB image as image `id`, 1 cell wide and `rows`
/// rows tall, at the cursor.
fn put(emu: &mut TerminalEmulator, id: u32, rows: u32) {
    let bytes = format!("\x1b_Ga=T,f=24,s=1,v=1,c=1,r={rows},i={id},q=2;AAAA\x1b\\");
    emu.handle_incoming_data(bytes.as_bytes());
}

/// Feed `n` line feeds, scrolling content into the scrollback.
fn scroll(emu: &mut TerminalEmulator, n: usize) {
    emu.handle_incoming_data("\r\n".repeat(n).as_bytes());
}

fn listed_ids(snap: &TerminalSnapshot) -> Vec<u64> {
    snap.image_placements.iter().map(|p| p.image_id).collect()
}

fn image_map_ids(snap: &TerminalSnapshot) -> Vec<u64> {
    let mut ids: Vec<u64> = snap.images.keys().copied().collect();
    ids.sort_unstable();
    ids
}

fn cell_placement_count(snap: &TerminalSnapshot) -> usize {
    snap.visible_image_placements
        .iter()
        .filter(|p| p.is_some())
        .count()
}

/// The extra rows that pull `origin` into the window of `snap` (taken at the
/// live bottom).
fn extra_rows_to_reach(snap: &TerminalSnapshot, origin: u64) -> usize {
    let above_window = u64::try_from(snap.total_rows - snap.term_height)
        .unwrap_or_else(|error| panic!("a row count fits in u64: {error}"));
    let window_start = snap.row_base.get() + above_window;
    usize::try_from(window_start - origin)
        .unwrap_or_else(|error| panic!("a row distance fits in usize: {error}"))
}

#[test]
fn a_terminal_without_images_has_an_empty_list() {
    let (mut emu, _rx) = emulator();
    emu.handle_incoming_data(b"hello");
    let snap = emu.build_snapshot();
    assert!(snap.image_placements.is_empty());
    assert!(snap.images.is_empty());
}

#[test]
fn the_list_holds_a_visible_placement_and_its_image() {
    let (mut emu, _rx) = emulator();
    put(&mut emu, 7, 2);
    let snap = emu.build_snapshot();
    assert_eq!(listed_ids(&snap), vec![7]);
    assert_eq!(image_map_ids(&snap), vec![7]);
    assert_eq!(snap.image_placements[0].size.rows, 2);
}

#[test]
fn with_scrollback_the_list_holds_only_placements_in_the_window() {
    let (mut emu, _rx) = emulator();
    put(&mut emu, 1, 1);
    // Push image 1 well into the scrollback, then put image 2 in the window.
    scroll(&mut emu, 12);
    put(&mut emu, 2, 1);

    let snap = emu.build_snapshot();
    assert_eq!(
        listed_ids(&snap),
        vec![2],
        "image 1 lies wholly in scrollback, outside the window"
    );
    assert_eq!(
        image_map_ids(&snap),
        vec![2],
        "an image nothing in the window references is not in the map"
    );
}

#[test]
fn an_image_only_in_the_extra_rows_reaches_the_snapshot() {
    let (mut emu, _rx) = emulator();
    put(&mut emu, 1, 1);
    let origin = emu.build_snapshot().image_placements[0].origin_row.get();
    scroll(&mut emu, 12);

    let plain = emu.build_snapshot();
    assert!(plain.image_placements.is_empty());
    assert!(plain.images.is_empty());
    assert_eq!(cell_placement_count(&plain), 0);

    let extra = extra_rows_to_reach(&plain, origin);
    emu.set_requested_scroll_window(0, extra);
    let snap = emu.build_snapshot();
    assert_eq!(snap.window_extra_rows, extra);
    assert_eq!(listed_ids(&snap), vec![1], "the list covers the extra rows");
    assert_eq!(
        image_map_ids(&snap),
        vec![1],
        "the image data is in the snapshot"
    );
    assert_eq!(
        cell_placement_count(&snap),
        1,
        "the per-cell vector covers the extra rows too"
    );
}

#[test]
fn each_screen_has_its_own_list() {
    let (mut emu, _rx) = emulator();
    put(&mut emu, 1, 1);
    assert_eq!(listed_ids(&emu.build_snapshot()), vec![1]);

    emu.handle_incoming_data(b"\x1b[?1049h");
    let alt = emu.build_snapshot();
    assert!(alt.is_alternate_screen);
    assert!(
        alt.image_placements.is_empty(),
        "the primary screen's placement is not on the alternate screen"
    );

    put(&mut emu, 2, 1);
    let alt = emu.build_snapshot();
    assert_eq!(listed_ids(&alt), vec![2]);
    assert!(alt.image_placements[0].origin_row.is_alternate());

    emu.handle_incoming_data(b"\x1b[?1049l");
    let primary = emu.build_snapshot();
    assert!(!primary.is_alternate_screen);
    assert_eq!(listed_ids(&primary), vec![1]);
    assert!(!primary.image_placements[0].origin_row.is_alternate());
}

#[test]
fn an_unchanged_terminal_reuses_the_list() {
    let (mut emu, _rx) = emulator();
    // Every screen row exists before the put, so later text creates no row and
    // the window keeps its size.
    scroll(&mut emu, 5);
    emu.handle_incoming_data(b"\x1b[H");
    put(&mut emu, 1, 1);
    let first = emu.build_snapshot();
    let second = emu.build_snapshot();
    assert!(
        Arc::ptr_eq(&first.image_placements, &second.image_placements),
        "no change in the placements or the window: the same allocation"
    );

    // Text elsewhere changes no placement.
    emu.handle_incoming_data(b"\x1b[5;1Hx");
    let third = emu.build_snapshot();
    assert!(Arc::ptr_eq(
        &first.image_placements,
        &third.image_placements
    ));
}

#[test]
fn an_empty_list_is_reused_too() {
    let (mut emu, _rx) = emulator();
    let first = emu.build_snapshot();
    let second = emu.build_snapshot();
    assert!(Arc::ptr_eq(
        &first.image_placements,
        &second.image_placements
    ));
}

#[test]
fn a_placement_change_gives_a_new_list() {
    let (mut emu, _rx) = emulator();
    put(&mut emu, 1, 1);
    let first = emu.build_snapshot();
    put(&mut emu, 2, 1);
    let second = emu.build_snapshot();
    assert!(!Arc::ptr_eq(
        &first.image_placements,
        &second.image_placements
    ));
    assert_eq!(listed_ids(&second), vec![1, 2]);
}

#[test]
fn a_window_change_gives_a_new_list() {
    let (mut emu, _rx) = emulator();
    put(&mut emu, 1, 1);
    scroll(&mut emu, 12);
    let live = emu.build_snapshot();
    emu.set_requested_scroll_window(0, extra_rows_to_reach(&live, 0));
    let extended = emu.build_snapshot();
    assert!(!Arc::ptr_eq(
        &live.image_placements,
        &extended.image_placements
    ));
}

#[test]
fn idle_snapshots_with_a_placement_keep_every_row_epoch() {
    let (mut emu, _rx) = emulator();
    put(&mut emu, 1, 2);
    let first = emu.build_snapshot();
    let second = emu.build_snapshot();
    assert_eq!(first.row_epochs, second.row_epochs);
}

#[test]
fn a_put_bumps_only_the_rows_it_covers() {
    let (mut emu, _rx) = emulator();
    scroll(&mut emu, 5);
    emu.handle_incoming_data(b"\x1b[2;1H");
    let before = emu.build_snapshot();
    put(&mut emu, 1, 2);
    let after = emu.build_snapshot();
    let bumped: Vec<usize> = (0..before.row_epochs.len())
        .filter(|&row| before.row_epochs[row] != after.row_epochs[row])
        .collect();
    assert_eq!(bumped, vec![1, 2], "rows 2 and 3 (0-based 1 and 2)");
}

// ---- Relative placements follow their parent -----------------------------

/// Store image `id` (a 1x1 RGB image) without displaying it.
fn transmit(emu: &mut TerminalEmulator, id: u32) {
    let bytes = format!("\x1b_Ga=t,f=24,s=1,v=1,i={id},q=2;AAAA\x1b\\");
    emu.handle_incoming_data(bytes.as_bytes());
}

/// Put the stored image `id` at the cursor, one cell large, with `keys`
/// (extra control keys, comma-separated, may be empty).
fn put_stored(emu: &mut TerminalEmulator, id: u32, keys: &str) {
    let bytes = format!("\x1b_Ga=p,i={id},c=1,r=1,q=2{keys}\x1b\\");
    emu.handle_incoming_data(bytes.as_bytes());
}

/// `(row, column)` of the listed placement of image `id`.
fn listed_origin(snap: &TerminalSnapshot, id: u64) -> (u64, i64) {
    let placement = snap
        .image_placements
        .iter()
        .find(|p| p.image_id == id)
        .unwrap_or_else(|| panic!("image {id} is not in the list"));
    (placement.origin_row.get(), placement.origin_col)
}

fn listed_instance(snap: &TerminalSnapshot, id: u64) -> u64 {
    snap.image_placements
        .iter()
        .find(|p| p.image_id == id)
        .unwrap_or_else(|| panic!("image {id} is not in the list"))
        .instance
        .get()
}

/// Image 1 as a named parent at screen `(row, col)` (1-based, as CUP takes
/// them) and image 2 as its named child at offset `(h, v)`, on a screen whose
/// rows all exist already.
fn parent_and_child(emu: &mut TerminalEmulator, (row, col): (u32, u32), (h, v): (i32, i32)) {
    scroll(emu, 5);
    transmit(emu, 1);
    transmit(emu, 2);
    emu.handle_incoming_data(format!("\x1b[{row};{col}H").as_bytes());
    put_stored(emu, 1, ",p=1");
    put_stored(emu, 2, &format!(",p=1,P=1,Q=1,H={h},V={v}"));
}

#[test]
fn a_child_follows_its_parent_when_the_parent_is_re_put_elsewhere() {
    let (mut emu, _rx) = emulator();
    parent_and_child(&mut emu, (2, 3), (2, 1));
    let before = emu.build_snapshot();
    let (parent_row, parent_col) = listed_origin(&before, 1);
    assert_eq!(listed_origin(&before, 2), (parent_row + 1, parent_col + 2));
    let child_instance = listed_instance(&before, 2);
    let parent_instance = listed_instance(&before, 1);

    emu.handle_incoming_data(b"\x1b[4;6H");
    put_stored(&mut emu, 1, ",p=1");
    let after = emu.build_snapshot();

    let (new_row, new_col) = listed_origin(&after, 1);
    assert_ne!((new_row, new_col), (parent_row, parent_col), "it moved");
    assert_eq!(listed_instance(&after, 1), parent_instance, "same identity");
    assert_eq!(
        listed_origin(&after, 2),
        (new_row + 1, new_col + 2),
        "the child's list entry moved with the parent"
    );
    assert_eq!(listed_instance(&after, 2), child_instance);
}

#[test]
fn a_child_follows_its_parent_through_a_margin_scroll() {
    let (mut emu, _rx) = emulator();
    // Parent in screen row 3 (1-based), its child one row below.
    parent_and_child(&mut emu, (3, 1), (1, 1));
    let before = emu.build_snapshot();
    let (parent_row, parent_col) = listed_origin(&before, 1);

    // Margins on rows 2..=4; a line feed at the bottom margin scrolls the
    // region up and carries the parent (wholly inside it) up one row.
    emu.handle_incoming_data(b"\x1b[2;4r\x1b[4;1H\n");
    let after = emu.build_snapshot();

    assert_eq!(
        listed_origin(&after, 1),
        (parent_row - 1, parent_col),
        "the parent scrolled up"
    );
    assert_eq!(
        listed_origin(&after, 2),
        (parent_row, parent_col + 1),
        "the child is one row and one column from the parent's new origin"
    );
}

#[test]
fn a_child_follows_its_parent_through_a_reflow() {
    let (mut emu, _rx) = emulator();
    // A line that wraps differently at the new width, above the parent.
    emu.handle_incoming_data("x".repeat(25).as_bytes());
    emu.handle_incoming_data(b"\r\n");
    transmit(&mut emu, 1);
    transmit(&mut emu, 2);
    put_stored(&mut emu, 1, ",p=1");
    put_stored(&mut emu, 2, ",p=1,P=1,Q=1,H=1,V=0");
    let before = emu.build_snapshot();
    let parent_before = listed_origin(&before, 1);

    let _ = emu.set_win_size(10, 5, 8, 16);
    let after = emu.build_snapshot();

    let (parent_row, parent_col) = listed_origin(&after, 1);
    assert_ne!(
        (parent_row, parent_col),
        parent_before,
        "the reflow moved the parent"
    );
    assert_eq!(
        listed_origin(&after, 2),
        (parent_row, parent_col + 1),
        "the child is still one column right of its parent"
    );
}

#[test]
fn deleting_a_parent_removes_its_child_whatever_the_case_of_the_delete() {
    for delete in ["a=d,d=i,i=1,q=2", "a=d,d=I,i=1,q=2"] {
        let (mut emu, _rx) = emulator();
        parent_and_child(&mut emu, (2, 1), (1, 1));
        let before = emu.build_snapshot();
        assert_eq!(listed_ids(&before), vec![1, 2], "setup");
        assert_eq!(cell_placement_count(&before), 2, "setup: both stamped");

        emu.handle_incoming_data(format!("\x1b_G{delete}\x1b\\").as_bytes());
        let after = emu.build_snapshot();

        assert!(
            after.image_placements.is_empty(),
            "{delete}: the parent and its child are gone from the list"
        );
        assert_eq!(
            cell_placement_count(&after),
            0,
            "{delete}: the child's cells are cleared too"
        );
    }
}

/// A 4x4 virtual placement of image 42 and the foreground colour that names
/// it. Placeholders written after it resolve through the placement.
const VIRTUAL_42: &[u8] = b"\x1b_Ga=T,f=24,s=1,v=1,c=4,r=4,i=42,U=1,q=2;AAAA\x1b\\\x1b[38;5;42m";

/// `(origin row, origin col, len, tile row, tile col)` of each run, the row
/// counted from the snapshot's first retained row.
fn run_shapes(snap: &TerminalSnapshot) -> Vec<(u64, u32, u32, u32, u32)> {
    snap.image_placeholder_runs
        .iter()
        .map(|run| {
            (
                run.origin_row.get() - snap.row_base.get(),
                run.origin_col,
                run.len,
                run.tile_row,
                run.tile_col,
            )
        })
        .collect()
}

#[test]
fn placeholders_written_as_bytes_are_text_and_make_runs() {
    let (mut emu, _rx) = emulator();
    // Image 42, a 2x1 virtual placement of it, then two placeholder cells in
    // its foreground colour; the second names nothing and continues.
    emu.handle_incoming_data(b"\x1b_Ga=T,f=24,s=1,v=1,c=2,r=1,i=42,U=1,q=2;AAAA\x1b\\");
    emu.handle_incoming_data(
        "\x1b[2;1H\x1b[38;5;42m\u{10EEEE}\u{0305}\u{10EEEE}\x1b[39m".as_bytes(),
    );

    let snap = emu.build_snapshot();

    assert_eq!(
        run_shapes(&snap),
        vec![(1, 0, 2, 0, 0)],
        "the two cells are one run of the image's first tile row"
    );
    assert_eq!(
        cell_placement_count(&snap),
        2,
        "the per-cell vector draws them"
    );
    assert_eq!(image_map_ids(&snap), vec![42]);
}

#[test]
fn a_bare_placeholder_after_cr_lf_or_cup_does_not_continue_from_another_row() {
    let (mut emu, _rx) = emulator();
    emu.handle_incoming_data(VIRTUAL_42);
    // Tile (1, 1), a line break, a bare placeholder; then a CUP to an
    // unrelated cell and another bare placeholder.
    emu.handle_incoming_data("\u{10EEEE}\u{030D}\u{030D}\r\n\u{10EEEE}".as_bytes());
    emu.handle_incoming_data("\x1b[4;10H\u{10EEEE}".as_bytes());

    let snap = emu.build_snapshot();

    assert_eq!(
        run_shapes(&snap),
        vec![(0, 0, 1, 1, 1), (1, 0, 1, 0, 0), (3, 9, 1, 0, 0)],
        "the bare cells start at the image's origin: nothing is to their left"
    );
}

#[test]
fn retransmitting_an_image_leaves_placeholder_text_and_a_new_virtual_placement_shows_it() {
    let (mut emu, _rx) = emulator();
    emu.handle_incoming_data(VIRTUAL_42);
    emu.handle_incoming_data("\u{10EEEE}\u{0305}\u{0305}\u{10EEEE}".as_bytes());
    let before = emu.build_snapshot();
    assert_eq!(run_shapes(&before), vec![(0, 0, 2, 0, 0)]);

    // Transmitting the id again replaces the image and its virtual
    // placements; the cells keep their text.
    emu.handle_incoming_data(b"\x1b_Ga=t,f=24,s=1,v=1,i=42,q=2;AAAA\x1b\\");
    let after = emu.build_snapshot();
    assert!(after.image_placeholder_runs.is_empty());
    assert_eq!(after.visible_chars, before.visible_chars, "the text stays");

    // A new virtual placement of the same image brings the cells back.
    emu.handle_incoming_data(b"\x1b_Ga=p,i=42,U=1,c=4,r=4,q=2\x1b\\");
    let shown = emu.build_snapshot();
    assert_eq!(run_shapes(&shown), vec![(0, 0, 2, 0, 0)]);
    assert_eq!(shown.visible_chars, before.visible_chars);
}

#[test]
fn deleting_by_z_index_leaves_placeholder_text_and_runs() {
    let (mut emu, _rx) = emulator();
    emu.handle_incoming_data(VIRTUAL_42);
    emu.handle_incoming_data("\u{10EEEE}\u{0305}\u{0305}\u{10EEEE}".as_bytes());
    let before = emu.build_snapshot();

    emu.handle_incoming_data(b"\x1b_Ga=d,d=z,z=0\x1b\\");
    let after = emu.build_snapshot();

    assert_eq!(after.visible_chars, before.visible_chars);
    assert_eq!(run_shapes(&after), run_shapes(&before));
}

#[test]
fn a_placeholder_written_before_its_virtual_placement_shows_once_it_exists() {
    let (mut emu, _rx) = emulator();
    emu.handle_incoming_data("\x1b[38;5;42m\u{10EEEE}\u{0305}\u{0305}\u{10EEEE}".as_bytes());
    let before = emu.build_snapshot();
    assert!(before.image_placeholder_runs.is_empty());
    assert_eq!(cell_placement_count(&before), 0);

    emu.handle_incoming_data(b"\x1b_Ga=T,f=24,s=1,v=1,c=4,r=4,i=42,U=1,q=2;AAAA\x1b\\");
    let after = emu.build_snapshot();

    assert_eq!(run_shapes(&after), vec![(0, 0, 2, 0, 0)]);
    assert_eq!(cell_placement_count(&after), 2);
    assert_eq!(after.visible_chars, before.visible_chars);
    assert_ne!(
        after.row_epochs[0], before.row_epochs[0],
        "the row is redrawn when the placement appears"
    );
}
