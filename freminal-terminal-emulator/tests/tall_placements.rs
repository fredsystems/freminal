// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Placements taller than the screen, driven the way a program drives them.
//!
//! A placement keeps its whole height (bounded by the placement cap), the
//! screen scrolls by all of it, and the rows it covers above the live window
//! are damaged by a delete, a move or a font change just as the live ones are.
//! Every case feeds kitty graphics bytes to the emulator and reads published
//! snapshots.

use freminal_terminal_emulator::interface::TerminalEmulator;
use freminal_terminal_emulator::snapshot::TerminalSnapshot;
use freminal_terminal_emulator::{MAX_PLACEMENT_EXTENT, RowClip};

const COLS: usize = 20;
const ROWS: usize = 5;
/// The cell the emulator is told about; images are sized in these.
const CELL: (usize, usize) = (8, 16);

/// `bytes` zero bytes, base64 encoded.
fn base64_zeros(bytes: usize) -> String {
    let tail = match bytes % 3 {
        0 => "",
        1 => "AA==",
        _ => "AAA=",
    };
    format!("{}{tail}", "AAAA".repeat(bytes / 3))
}

fn emulator_with(
    rows: usize,
    scrollback: Option<usize>,
) -> (
    TerminalEmulator,
    crossbeam_channel::Receiver<freminal_common::pty_write::PtyWrite>,
) {
    let (mut emu, rx) = TerminalEmulator::new_headless(scrollback);
    let _ = emu.set_win_size(COLS, rows, CELL.0, CELL.1);
    (emu, rx)
}

fn emulator() -> (
    TerminalEmulator,
    crossbeam_channel::Receiver<freminal_common::pty_write::PtyWrite>,
) {
    emulator_with(ROWS, None)
}

/// Display a native-size image `cols` x `rows` cells big (8 x 16 px cells) as
/// image `id`, with `keys` added.
fn put_native(emu: &mut TerminalEmulator, id: u32, (cols, rows): (usize, usize), keys: &str) {
    let (w, h) = (cols * CELL.0, rows * CELL.1);
    let payload = base64_zeros(w * h * 4);
    let bytes = format!("\x1b_Ga=T,f=32,s={w},v={h},i={id},q=2{keys};{payload}\x1b\\");
    emu.handle_incoming_data(bytes.as_bytes());
}

/// Display a 1x1 image with the explicit size `keys` (such as `c=1,r=20`).
fn put_sized(emu: &mut TerminalEmulator, id: u32, keys: &str) {
    let bytes = format!(
        "\x1b_Ga=T,f=32,s=1,v=1,i={id},q=2,{keys};{}\x1b\\",
        base64_zeros(4)
    );
    emu.handle_incoming_data(bytes.as_bytes());
}

fn goto(emu: &mut TerminalEmulator, row: usize, col: usize) {
    emu.handle_incoming_data(format!("\x1b[{};{}H", row + 1, col + 1).as_bytes());
}

fn first_extent(snap: &TerminalSnapshot) -> (u32, u32) {
    let placement = &snap.image_placements()[0];
    (placement.size.cols, placement.size.rows)
}

fn to_u64(n: usize) -> u64 {
    u64::try_from(n).unwrap_or_else(|e| panic!("a row count fits in u64: {e}"))
}

/// The number of the first row of the live window.
fn live_start(snap: &TerminalSnapshot) -> u64 {
    snap.row_base.get() + to_u64(snap.total_rows - snap.term_height)
}

/// The number of the first row of the window the snapshot flattened, which
/// `window_extra_rows` extends upward.
fn window_start(snap: &TerminalSnapshot) -> u64 {
    live_start(snap) - to_u64(snap.window_extra_rows)
}

/// Ask for a window starting at the row numbered `number` (which must be above
/// the live window).
fn window_from(emu: &mut TerminalEmulator, number: u64) -> TerminalSnapshot {
    let live = emu.build_snapshot();
    let extra = usize::try_from(live_start(&live) - number)
        .unwrap_or_else(|e| panic!("a row distance fits in usize: {e}"));
    emu.set_requested_scroll_window(0, extra);
    let snap = emu.build_snapshot();
    assert_eq!(window_start(&snap), number, "the window starts where asked");
    snap
}

/// The epoch of the row numbered `number` in `snap`'s window.
fn epoch_of(snap: &TerminalSnapshot, number: u64) -> u64 {
    let position = usize::try_from(number - window_start(snap))
        .unwrap_or_else(|e| panic!("a row distance fits in usize: {e}"));
    snap.row_epochs[position]
}

/// The numbers in `numbers` whose row epoch differs between two snapshots.
fn bumped(
    before: &TerminalSnapshot,
    after: &TerminalSnapshot,
    numbers: std::ops::RangeInclusive<u64>,
) -> Vec<u64> {
    numbers
        .filter(|&n| epoch_of(before, n) != epoch_of(after, n))
        .collect()
}

// ── the extent ──────────────────────────────────────────────────────────────

#[test]
fn a_native_image_taller_than_the_screen_keeps_all_its_rows() {
    let (mut emu, _rx) = emulator();
    goto(&mut emu, 1, 0);

    put_native(&mut emu, 1, (1, 12), "");

    let snap = emu.build_snapshot();
    assert_eq!(first_extent(&snap), (1, 12), "12 rows on a 5-row screen");
    assert_eq!(
        snap.image_placements()[0].origin_row.get() - snap.row_base.get(),
        1,
        "on the second row"
    );
}

/// kitty's own case: an image four screens tall. The terminal scrolls by the
/// whole height and the cursor ends on the last row. (kitty ends the image on
/// the cursor's row; the spec's row below it, which freminal follows, takes one
/// more row of scrolling.)
#[test]
fn an_image_four_screens_tall_scrolls_the_whole_height() {
    let (mut emu, _rx) = emulator();
    goto(&mut emu, 1, 0);

    put_sized(&mut emu, 1, "c=1,r=20");

    let snap = emu.build_snapshot();
    assert_eq!(first_extent(&snap), (1, 20));
    // Rows 1..=20 are the image and row 21 is the cursor's.
    assert_eq!(snap.total_rows, 22);
    assert_eq!(snap.cursor_pos.y, ROWS - 1, "the last screen row");
    assert_eq!(snap.cursor_pos.x, 1, "right of the image");
}

// ── the cap ─────────────────────────────────────────────────────────────────

#[test]
fn a_given_height_is_cut_to_the_cap_and_the_put_completes() {
    for asked in [
        MAX_PLACEMENT_EXTENT - 1,
        MAX_PLACEMENT_EXTENT,
        MAX_PLACEMENT_EXTENT + 1,
        1 << 31,
        u32::MAX,
    ] {
        let (mut emu, _rx) = emulator();

        put_sized(&mut emu, 1, &format!("c=1,r={asked}"));

        let snap = emu.build_snapshot();
        assert_eq!(
            first_extent(&snap),
            (1, asked.min(MAX_PLACEMENT_EXTENT)),
            "r = {asked}"
        );
        assert!(
            snap.total_rows <= ROWS + 10_000 + 1,
            "r = {asked}: {} rows held",
            snap.total_rows
        );
        assert_eq!(snap.cursor_pos.y, ROWS - 1, "r = {asked}");
    }
}

#[test]
fn a_given_width_is_cut_to_the_cap() {
    for asked in [MAX_PLACEMENT_EXTENT, MAX_PLACEMENT_EXTENT + 1, u32::MAX] {
        let (mut emu, _rx) = emulator();

        put_sized(&mut emu, 1, &format!("c={asked},r=1"));

        let snap = emu.build_snapshot();
        assert_eq!(
            first_extent(&snap),
            (asked.min(MAX_PLACEMENT_EXTENT), 1),
            "c = {asked}"
        );
    }
}

// ── damage ──────────────────────────────────────────────────────────────────

/// A delete repaints every row the image covered, the ones above the live
/// window included.
#[test]
fn a_delete_damages_every_row_a_tall_image_covered() {
    let (mut emu, _rx) = emulator();
    goto(&mut emu, 1, 0);
    put_native(&mut emu, 1, (1, 12), "");
    // The window starts at the image's first row.
    let origin = emu.build_snapshot().image_placements()[0].origin_row.get();
    let before = window_from(&mut emu, origin);
    assert_eq!(first_extent(&before), (1, 12));

    emu.handle_incoming_data(b"\x1b_Ga=d,d=i,i=1,q=2\x1b\\");
    // New output ends a scrolled-back window: ask for the same one again.
    let after = window_from(&mut emu, origin);

    assert!(after.image_placements().is_empty(), "the placement is gone");
    assert_eq!(
        bumped(&before, &after, origin..=origin + 11),
        (origin..=origin + 11).collect::<Vec<_>>(),
        "all twelve rows, only five of which are on the live screen"
    );
}

/// Moving a placed image (a re-put of a named placement, `C=1`, so nothing
/// scrolls) repaints the rows of the old extent and of the new one.
#[test]
fn a_move_damages_the_old_and_the_new_rows_of_a_tall_image() {
    let (mut emu, _rx) = emulator();
    goto(&mut emu, 1, 0);
    put_native(&mut emu, 1, (1, 12), ",p=1");
    // The image covers twelve rows from `origin`; the live window is the last
    // five rows, `origin + 8 ..= origin + 12`.
    let origin = emu.build_snapshot().image_placements()[0].origin_row.get();
    let before = window_from(&mut emu, origin);
    assert_eq!(live_start(&before), origin + 8);

    goto(&mut emu, 0, 0);
    emu.handle_incoming_data(b"\x1b_Ga=p,i=1,p=1,C=1,q=2\x1b\\");
    let after = window_from(&mut emu, origin);

    // The placement's origin is now the first live row.
    assert_eq!(after.image_placements()[0].origin_row.get(), origin + 8);
    assert_eq!(
        bumped(&before, &after, origin..=origin + 12),
        (origin..=origin + 12).collect::<Vec<_>>(),
        "the eight rows above the live window lost it, the five live rows hold it at a new origin"
    );
}

/// With a scrollback shorter than the image, the origin row is evicted and
/// the placement stays for the rows that are left; a delete damages them.
#[test]
fn an_evicted_origin_leaves_the_placement_and_its_rows_are_damaged() {
    let (mut emu, _rx) = emulator_with(ROWS, Some(8));
    goto(&mut emu, 1, 0);

    put_native(&mut emu, 1, (1, 40), "");

    let snap = emu.build_snapshot();
    assert_eq!(snap.total_rows, ROWS + 8, "held to the scrollback limit");
    let list = snap.image_placements();
    assert_eq!(list.len(), 1, "the placement survives its evicted top");
    assert!(list[0].origin_row < snap.row_base, "its origin was evicted");
    // The image ends on the row above the cursor's, the last row.
    let last_image_row = snap.row_base.get() + to_u64(snap.total_rows) - 2;

    let before = window_from(&mut emu, snap.row_base.get());
    emu.handle_incoming_data(b"\x1b_Ga=d,d=i,i=1,q=2\x1b\\");
    let after = window_from(&mut emu, snap.row_base.get());

    let covered = snap.row_base.get()..=last_image_row;
    assert_eq!(
        bumped(&before, &after, covered.clone()),
        covered.collect::<Vec<_>>(),
        "every retained row the image covered"
    );
}

// ── a change of the cell size ───────────────────────────────────────────────

#[test]
fn a_font_change_grows_and_shrinks_a_tall_images_rows() {
    let (mut emu, _rx) = emulator();
    goto(&mut emu, 1, 0);
    // 8 x 192 px: 12 rows of 16 px cells.
    put_native(&mut emu, 1, (1, 12), "");
    let origin = emu.build_snapshot().image_placements()[0].origin_row.get();
    // A window that reaches the image whatever its height.
    let extent = |emu: &mut TerminalEmulator| first_extent(&window_from(emu, origin));
    assert_eq!(extent(&mut emu), (1, 12));

    // 8 px high cells: 24 rows, more than four screens.
    let _ = emu.set_win_size(COLS, ROWS, 8, 8);
    assert_eq!(extent(&mut emu), (1, 24));

    // 32 px high cells: 6 rows, still taller than the screen.
    let _ = emu.set_win_size(COLS, ROWS, 8, 32);
    assert_eq!(extent(&mut emu), (1, 6));
}

// ── margins ─────────────────────────────────────────────────────────────────

/// A 10-row terminal with `history` rows of scrollback and the scroll region on
/// rows 3 to 6 (1-based), the cursor on the region's second row.
fn region_after(history: usize) -> TerminalEmulator {
    let (mut emu, rx) = emulator_with(10, None);
    // The reply channel must outlive the test body.
    std::mem::forget(rx);
    emu.handle_incoming_data("\r\n".repeat(history + 9).as_bytes());
    emu.handle_incoming_data(b"\x1b[3;6r\x1b[4;1H");
    emu
}

#[test]
fn a_tall_image_in_a_region_is_aligned_to_the_bottom_and_clipped_above_it() {
    let mut emu = region_after(5);

    put_sized(&mut emu, 1, "c=1,r=6");

    let snap = emu.build_snapshot();
    let placement = snap.image_placements()[0];
    assert_eq!(placement.size.rows, 6, "the whole height is stored");
    // Three rows fit between the margins above the cursor's row: the other
    // three are cut from the top.
    assert_eq!(placement.clip, RowClip { top: 3, bottom: 0 });
    let region_top = live_start(&snap) + 2;
    assert_eq!(
        placement.origin_row.get() + 3,
        region_top,
        "the first row shown is the region's top row"
    );
    assert_eq!(snap.cursor_pos.y, 5, "the cursor is on the bottom margin");

    // A later scroll of the region moves the image and clips it further.
    emu.handle_incoming_data(b"\x1b[S");
    let snap = emu.build_snapshot();
    assert_eq!(
        snap.image_placements()[0].clip,
        RowClip { top: 4, bottom: 0 }
    );
}

#[test]
fn a_tall_image_in_a_region_with_no_room_to_number_its_top_is_cut_at_the_bottom() {
    // With no scrollback the region's top row is number 3 (the terminal's first
    // row is numbered 1), so a top row seven above it cannot be numbered.
    let mut emu = region_after(0);

    put_sized(&mut emu, 1, "c=1,r=10");

    let snap = emu.build_snapshot();
    let placement = snap.image_placements()[0];
    assert_eq!(placement.size.rows, 10);
    assert_eq!(placement.clip, RowClip { top: 0, bottom: 7 });
    assert_eq!(
        placement.origin_row.get(),
        live_start(&snap) + 2,
        "placed at the region's top row"
    );
    assert_eq!(snap.cursor_pos.y, 5);
}
