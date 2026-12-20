// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Snapshots built while a chunked kitty graphics transfer is in progress are
//! held back from drawing (`skip_draw`), so a retransmitted image is never
//! drawn in the gap between its deletion at the first chunk and its
//! replacement at the last.
//!
//! Every case drives the emulator through the bytes a program would send and
//! reads the published snapshots. Time is moved with
//! `backdate_time_driven_clocks`, never by sleeping.

use std::time::Duration;

use crossbeam_channel::Receiver;
use freminal_common::pty_write::PtyWrite;
use freminal_terminal_emulator::interface::TerminalEmulator;
use freminal_terminal_emulator::snapshot::TerminalSnapshot;

/// Well past the hold limit.
const PAST_THE_LIMIT: Duration = Duration::from_millis(250);

/// The keys of a 4x3 RGBA image placed as image 1, placement 1.
const KEYS: &str = "a=T,f=32,s=4,v=3,i=1,p=1,c=2,r=1,q=2";

/// A 16-character piece of the base64 payload (twelve zero bytes). The whole
/// image is 48 bytes, so four pieces carry it with no padding.
const PIECE: &str = "AAAAAAAAAAAAAAAA";

fn emulator() -> (TerminalEmulator, Receiver<PtyWrite>) {
    let (mut emu, rx) = TerminalEmulator::new_headless(None);
    let _ = emu.set_win_size(20, 5, 8, 16);
    (emu, rx)
}

fn apc(keys: &str, payload: &str) -> Vec<u8> {
    format!("\x1b_G{keys};{payload}\x1b\\").into_bytes()
}

/// The whole image as one unchunked command.
fn whole_image() -> Vec<u8> {
    apc(KEYS, &PIECE.repeat(4))
}

/// The image as four chunks: the first carries the keys, the rest only `m`.
fn chunks() -> Vec<Vec<u8>> {
    vec![
        apc(&format!("{KEYS},m=1"), PIECE),
        apc("m=1", PIECE),
        apc("m=1", PIECE),
        apc("m=0", PIECE),
    ]
}

fn has_image(snap: &TerminalSnapshot) -> bool {
    snap.image_placements().iter().any(|p| p.image_id == 1)
}

/// An emulator that has already drawn image 1 once.
fn with_image_drawn() -> (TerminalEmulator, Receiver<PtyWrite>) {
    let (mut emu, rx) = emulator();
    emu.handle_incoming_data(&whole_image());
    let snap = emu.build_snapshot();
    assert!(!snap.skip_draw);
    assert!(has_image(&snap));
    (emu, rx)
}

fn drain(rx: &Receiver<PtyWrite>) -> Vec<u8> {
    let mut bytes = Vec::new();
    while let Ok(PtyWrite::Write(chunk)) = rx.try_recv() {
        bytes.extend_from_slice(&chunk);
    }
    bytes
}

#[test]
fn a_retransmission_fed_one_chunk_per_read_never_draws_without_the_image() {
    let (mut emu, _rx) = with_image_drawn();
    let chunks = chunks();
    let last = chunks.len() - 1;

    for (index, chunk) in chunks.iter().enumerate() {
        emu.handle_incoming_data(chunk);
        let snap = emu.build_snapshot();
        if !snap.skip_draw {
            assert!(
                has_image(&snap),
                "a drawn snapshot after chunk {index} shows image 1 missing"
            );
        }
        if index == last {
            assert!(!snap.skip_draw, "the completed transfer is drawn");
            assert!(has_image(&snap));
        } else {
            assert!(snap.skip_draw, "chunk {index} is mid-transfer");
        }
    }
}

#[test]
fn a_transfer_that_never_completes_is_presented_once_the_limit_passes_and_not_held_again() {
    let (mut emu, _rx) = with_image_drawn();
    emu.handle_incoming_data(&chunks()[0]);
    assert!(emu.build_snapshot().skip_draw);
    assert_eq!(emu.graphics_hold_expiries(), 0);

    emu.backdate_time_driven_clocks(PAST_THE_LIMIT);
    let snap = emu.build_snapshot();
    assert!(!snap.skip_draw, "the limit presents the snapshot");
    assert!(!has_image(&snap), "the protocol state is shown as it is");
    assert_eq!(emu.graphics_hold_expiries(), 1);
    assert_eq!(emu.time_until_graphics_hold_expires(), None);

    emu.handle_incoming_data(&chunks()[1]);
    let again = emu.build_snapshot();
    assert!(!again.skip_draw, "the same transfer is not held again");
    assert_eq!(emu.graphics_hold_expiries(), 1);

    // It still completes normally afterwards.
    emu.handle_incoming_data(&chunks()[2]);
    emu.handle_incoming_data(&chunks()[3]);
    let done = emu.build_snapshot();
    assert!(!done.skip_draw);
    assert!(has_image(&done));
}

#[test]
fn back_to_back_transfers_still_produce_a_drawn_snapshot_within_the_limit() {
    let (mut emu, _rx) = with_image_drawn();
    let chunks = chunks();

    emu.handle_incoming_data(&chunks[0]);
    assert!(emu.build_snapshot().skip_draw);
    emu.backdate_time_driven_clocks(Duration::from_millis(100));

    // The first transfer ends and the next begins in one read.
    let mut read = Vec::new();
    for chunk in &chunks[1..] {
        read.extend_from_slice(chunk);
    }
    read.extend_from_slice(&chunks[0]);
    emu.handle_incoming_data(&read);
    assert!(
        emu.build_snapshot().skip_draw,
        "the next transfer is held while the run is within the limit"
    );

    emu.backdate_time_driven_clocks(Duration::from_millis(150));
    let snap = emu.build_snapshot();
    assert!(
        !snap.skip_draw,
        "the limit is measured from the start of the run, not of each transfer"
    );
    assert_eq!(emu.graphics_hold_expiries(), 1);
}

#[test]
fn synchronized_updates_inside_a_transfer_hold_until_the_transfer_ends_first() {
    let (mut emu, _rx) = with_image_drawn();
    let chunks = chunks();
    emu.handle_incoming_data(&chunks[0]);
    emu.handle_incoming_data(b"\x1b[?2026h");
    assert!(emu.build_snapshot().skip_draw);

    for chunk in &chunks[1..] {
        emu.handle_incoming_data(chunk);
    }
    assert!(
        emu.build_snapshot().skip_draw,
        "the transfer is done but synchronized updates still hold"
    );

    emu.handle_incoming_data(b"\x1b[?2026l");
    let snap = emu.build_snapshot();
    assert!(!snap.skip_draw);
    assert!(has_image(&snap));
}

#[test]
fn synchronized_updates_inside_a_transfer_hold_until_the_updates_end_first() {
    let (mut emu, _rx) = with_image_drawn();
    let chunks = chunks();
    emu.handle_incoming_data(&chunks[0]);
    emu.handle_incoming_data(b"\x1b[?2026h");
    assert!(emu.build_snapshot().skip_draw);

    emu.handle_incoming_data(b"\x1b[?2026l");
    assert!(
        emu.build_snapshot().skip_draw,
        "the updates ended but the transfer still holds"
    );

    for chunk in &chunks[1..] {
        emu.handle_incoming_data(chunk);
    }
    let snap = emu.build_snapshot();
    assert!(!snap.skip_draw);
    assert!(has_image(&snap));
}

#[test]
fn a_transfer_inside_synchronized_updates_holds_until_the_transfer_ends_first() {
    let (mut emu, _rx) = with_image_drawn();
    let chunks = chunks();
    emu.handle_incoming_data(b"\x1b[?2026h");
    emu.handle_incoming_data(&chunks[0]);
    assert!(emu.build_snapshot().skip_draw);

    for chunk in &chunks[1..] {
        emu.handle_incoming_data(chunk);
    }
    assert!(
        emu.build_snapshot().skip_draw,
        "the transfer is done but synchronized updates still hold"
    );

    emu.handle_incoming_data(b"\x1b[?2026l");
    let snap = emu.build_snapshot();
    assert!(!snap.skip_draw);
    assert!(has_image(&snap));
}

#[test]
fn a_transfer_inside_synchronized_updates_holds_until_the_updates_end_first() {
    let (mut emu, _rx) = with_image_drawn();
    let chunks = chunks();
    emu.handle_incoming_data(b"\x1b[?2026h");
    emu.handle_incoming_data(&chunks[0]);
    assert!(emu.build_snapshot().skip_draw);

    emu.handle_incoming_data(b"\x1b[?2026l");
    assert!(
        emu.build_snapshot().skip_draw,
        "the updates ended but the transfer still holds"
    );

    for chunk in &chunks[1..] {
        emu.handle_incoming_data(chunk);
    }
    let snap = emu.build_snapshot();
    assert!(!snap.skip_draw);
    assert!(has_image(&snap));
}

#[test]
fn a_device_attributes_query_between_chunks_is_answered_before_the_final_chunk() {
    let (mut emu, rx) = with_image_drawn();
    let chunks = chunks();
    emu.handle_incoming_data(&chunks[0]);
    assert!(emu.build_snapshot().skip_draw);
    let _ = drain(&rx);

    emu.handle_incoming_data(b"\x1b[c");
    let reply = drain(&rx);
    assert!(
        reply.starts_with(b"\x1b[?"),
        "DA1 is answered while the transfer is open, got {reply:?}"
    );

    for chunk in &chunks[1..] {
        emu.handle_incoming_data(chunk);
    }
    assert!(!emu.build_snapshot().skip_draw);
}

#[test]
fn a_chunked_query_does_not_hold() {
    let (mut emu, _rx) = emulator();
    emu.handle_incoming_data(&apc("a=q,i=31,f=32,s=4,v=3,m=1", PIECE));
    let snap = emu.build_snapshot();
    assert!(!snap.skip_draw);
    assert_eq!(emu.time_until_graphics_hold_expires(), None);
}

#[test]
fn the_tail_of_an_abandoned_transfer_does_not_hold() {
    let (mut emu, _rx) = with_image_drawn();
    emu.handle_incoming_data(&chunks()[0]);
    assert!(emu.build_snapshot().skip_draw);

    // A continuation that names both an id and an image number is an error
    // that abandons the transfer; its remaining chunks are swallowed.
    emu.handle_incoming_data(&apc("m=1,i=1,I=2", PIECE));
    assert!(
        !emu.build_snapshot().skip_draw,
        "nothing more is coming, so nothing is held"
    );
    emu.handle_incoming_data(&apc("m=1", PIECE));
    assert!(!emu.build_snapshot().skip_draw);
    emu.handle_incoming_data(&apc("m=0", PIECE));
    assert!(!emu.build_snapshot().skip_draw);
}

#[test]
fn a_hard_reset_in_the_middle_of_a_transfer_ends_the_hold() {
    let (mut emu, _rx) = with_image_drawn();
    emu.handle_incoming_data(&chunks()[0]);
    assert!(emu.build_snapshot().skip_draw);

    emu.handle_incoming_data(b"\x1bc");
    assert!(!emu.build_snapshot().skip_draw);
}

#[test]
fn another_command_in_the_middle_of_a_transfer_ends_the_hold() {
    let (mut emu, _rx) = with_image_drawn();
    emu.handle_incoming_data(&chunks()[0]);
    assert!(emu.build_snapshot().skip_draw);

    emu.handle_incoming_data(&apc("a=d,d=i,i=99", ""));
    assert!(!emu.build_snapshot().skip_draw);
}

#[test]
fn a_soft_reset_in_the_middle_of_a_transfer_leaves_the_hold_in_place() {
    let (mut emu, _rx) = with_image_drawn();
    let chunks = chunks();
    emu.handle_incoming_data(&chunks[0]);
    assert!(emu.build_snapshot().skip_draw);

    emu.handle_incoming_data(b"\x1b[!p");
    assert!(emu.build_snapshot().skip_draw, "DECSTR keeps the transfer");

    for chunk in &chunks[1..] {
        emu.handle_incoming_data(chunk);
    }
    let snap = emu.build_snapshot();
    assert!(!snap.skip_draw);
    assert!(has_image(&snap));
}

#[test]
fn the_remaining_time_is_reported_only_while_a_transfer_is_held() {
    let (mut emu, _rx) = with_image_drawn();
    assert_eq!(emu.time_until_graphics_hold_expires(), None);

    emu.handle_incoming_data(&chunks()[0]);
    assert_eq!(
        emu.time_until_graphics_hold_expires(),
        None,
        "the clock starts in the first held snapshot, not before"
    );
    assert!(emu.build_snapshot().skip_draw);
    let remaining = emu
        .time_until_graphics_hold_expires()
        .expect("a held transfer has a deadline");
    assert!(remaining <= Duration::from_millis(200));

    emu.backdate_time_driven_clocks(PAST_THE_LIMIT);
    assert_eq!(
        emu.time_until_graphics_hold_expires(),
        Some(Duration::ZERO),
        "due but not yet applied"
    );

    let _ = emu.build_snapshot();
    assert_eq!(emu.time_until_graphics_hold_expires(), None);
}
