// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! A change of the cell pixel size reaches the snapshot: the placement list
//! carries the extent re-derived for the new cells, and the rows the old and
//! the new extent cover are marked changed.
//!
//! Every case drives the emulator the way the GUI and a program do: kitty
//! graphics bytes in, `set_win_size` for the font change, a published snapshot
//! out.

use std::sync::Arc;

use freminal_terminal_emulator::interface::TerminalEmulator;
use freminal_terminal_emulator::snapshot::TerminalSnapshot;

const COLS: usize = 20;
const ROWS: usize = 5;
/// 800 zero bytes (a 10x20 RGBA image), base64.
fn zero_payload_800() -> String {
    format!("{}AAA=", "AAAA".repeat(266))
}

fn emulator() -> (
    TerminalEmulator,
    crossbeam_channel::Receiver<freminal_common::pty_write::PtyWrite>,
) {
    let (mut emu, rx) = TerminalEmulator::new_headless(None);
    let _ = emu.set_win_size(COLS, ROWS, 8, 16);
    (emu, rx)
}

/// Display image `id`, 10x20 pixels, at the cursor with `keys` added.
fn put(emu: &mut TerminalEmulator, id: u32, keys: &str) {
    let bytes = format!(
        "\x1b_Ga=T,f=32,s=10,v=20,i={id},q=2{keys};{}\x1b\\",
        zero_payload_800()
    );
    emu.handle_incoming_data(bytes.as_bytes());
}

fn extent(snap: &TerminalSnapshot) -> (u32, u32) {
    let placement = &snap.image_placements()[0];
    (placement.size.cols, placement.size.rows)
}

fn same_list(a: &TerminalSnapshot, b: &TerminalSnapshot) -> bool {
    match (&a.image_placements, &b.image_placements) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    }
}

fn bumped_rows(before: &TerminalSnapshot, after: &TerminalSnapshot) -> Vec<usize> {
    (0..before.row_epochs.len())
        .filter(|&row| before.row_epochs[row] != after.row_epochs[row])
        .collect()
}

#[test]
fn a_native_image_covers_the_cells_of_the_new_cell_size() {
    let (mut emu, _rx) = emulator();
    put(&mut emu, 1, "");
    let before = emu.build_snapshot();
    // 10x20 px on 8x16 cells.
    assert_eq!(extent(&before), (2, 2));

    // Same grid, smaller cells: 10x20 px on 4x8 cells.
    let _ = emu.set_win_size(COLS, ROWS, 4, 8);
    let shrunk = emu.build_snapshot();
    assert_eq!(extent(&shrunk), (3, 3));
    assert!(!same_list(&before, &shrunk), "a new list is published");

    // Larger cells: 10x20 px on 20x40 cells.
    let _ = emu.set_win_size(COLS, ROWS, 20, 40);
    let grown = emu.build_snapshot();
    assert_eq!(extent(&grown), (1, 1));
}

#[test]
fn an_image_with_both_c_and_r_keeps_its_cells() {
    let (mut emu, _rx) = emulator();
    put(&mut emu, 1, ",c=4,r=3");
    let before = emu.build_snapshot();
    assert_eq!(extent(&before), (4, 3));

    let _ = emu.set_win_size(COLS, ROWS, 4, 8);
    let after = emu.build_snapshot();

    assert_eq!(extent(&after), (4, 3));
    assert!(
        same_list(&before, &after),
        "nothing changed, so nothing new"
    );
}

#[test]
fn an_image_with_only_r_derives_its_columns_from_the_new_cells() {
    let (mut emu, _rx) = emulator();
    put(&mut emu, 1, ",r=2");
    let before = emu.build_snapshot();
    // 2 rows of 16 px = 32 px tall, 16 px wide: 2 columns of 8 px.
    assert_eq!(extent(&before), (2, 2));

    // Cells 4x16: still 32 px tall and 16 px wide: 4 columns.
    let _ = emu.set_win_size(COLS, ROWS, 4, 16);
    let after = emu.build_snapshot();

    assert_eq!(extent(&after), (4, 2));
}

#[test]
fn a_new_grid_with_the_same_cell_size_does_not_touch_the_placements() {
    let (mut emu, _rx) = emulator();
    put(&mut emu, 1, "");
    let before = emu.build_snapshot();

    let _ = emu.set_win_size(COLS - 2, ROWS, 8, 16);
    let after = emu.build_snapshot();

    assert_eq!(extent(&after), extent(&before));
}

#[test]
fn the_rows_of_the_old_and_the_new_extent_are_marked_changed() {
    let (mut emu, _rx) = emulator();
    emu.handle_incoming_data(b"\x1b[2;1H");
    put(&mut emu, 1, "");
    // The cursor sits below the image now; the image covers rows 1 and 2.
    let before = emu.build_snapshot();
    assert_eq!(extent(&before), (2, 2));

    let _ = emu.set_win_size(COLS, ROWS, 4, 8);
    let after = emu.build_snapshot();

    assert_eq!(extent(&after), (3, 3));
    let bumped = bumped_rows(&before, &after);
    for row in [1, 2, 3] {
        assert!(
            bumped.contains(&row),
            "row {row} is covered by the old or the new extent: {bumped:?}"
        );
    }
    assert!(
        !bumped.contains(&0),
        "a row the image never covered: {bumped:?}"
    );
    assert!(
        !bumped.contains(&4),
        "a row the image never covered: {bumped:?}"
    );
}

#[test]
fn a_shrinking_extent_marks_the_rows_it_left() {
    let (mut emu, _rx) = emulator();
    emu.handle_incoming_data(b"\x1b[2;1H");
    put(&mut emu, 1, "");
    let _ = emu.set_win_size(COLS, ROWS, 4, 8);
    let wide = emu.build_snapshot();
    assert_eq!(extent(&wide), (3, 3));

    let _ = emu.set_win_size(COLS, ROWS, 8, 16);
    let narrow = emu.build_snapshot();

    assert_eq!(extent(&narrow), (2, 2));
    let bumped = bumped_rows(&wide, &narrow);
    assert!(
        bumped.contains(&3),
        "row 3 was covered before and is not now: {bumped:?}"
    );
}

#[test]
fn a_parked_alternate_screen_is_rescaled() {
    let (mut emu, _rx) = emulator();
    // ?47 switches screens without clearing either.
    emu.handle_incoming_data(b"\x1b[?47h");
    put(&mut emu, 1, "");
    emu.handle_incoming_data(b"\x1b[?47l");

    let _ = emu.set_win_size(COLS, ROWS, 4, 8);
    emu.handle_incoming_data(b"\x1b[?47h");
    let alt = emu.build_snapshot();

    assert_eq!(alt.image_placements().len(), 1);
    assert_eq!(extent(&alt), (3, 3));
}

#[test]
fn a_parked_primary_screen_is_rescaled() {
    let (mut emu, _rx) = emulator();
    put(&mut emu, 1, "");
    emu.handle_incoming_data(b"\x1b[?47h");

    let _ = emu.set_win_size(COLS, ROWS, 4, 8);
    emu.handle_incoming_data(b"\x1b[?47l");
    let primary = emu.build_snapshot();

    assert_eq!(extent(&primary), (3, 3));
}
