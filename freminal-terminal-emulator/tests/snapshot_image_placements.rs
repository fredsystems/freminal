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
