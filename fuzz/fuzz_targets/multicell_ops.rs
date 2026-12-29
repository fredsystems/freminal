//! Fuzz text sizing blocks against the buffer's editing, scrolling and reflow.
//!
//! The input is decoded into operations (`freminal_fuzz::multicell_ops`):
//! OSC 66 blocks of any sizing (scale, explicit or natural width, fraction,
//! alignment, over text with combining marks, variation selectors and wide
//! characters), ordinary text that joins the cell before the cursor, ICH, DCH,
//! ECH, EL, ED (0, 1, 2, 3 and 22), IL, DL, SU, SD, LF, RI, CR, CUP and
//! relative moves, DECSC and DECRC, DECSTBM, DECLRMM and DECSLRM, DECAWM, IRM,
//! DECDWL and DECDHL, resizes (which reflow), both alternate-screen entries
//! and the exit, idle compaction, RIS, and an EL 0 on a soft-wrapped line on
//! the screen, written first if there is none. Each operation is applied
//! straight to a `Buffer` of a small grid with a shallow scrollback, so
//! eviction happens within a few operations; there is no parser and no
//! emulator, which keeps an execution cheap and makes long, specific histories
//! a few bytes.
//!
//! Invariants asserted after every operation: every cell of a text sizing
//! block exists with the block's fields and its own offset, inside the row,
//! with the same text on every row (except a block whose top rows were
//! evicted, or that crosses the boundary between scrollback and screen, where
//! edits are documented to tear it); a row's block mark covers its cells; the
//! cursor is on a row and at most one column past the edge; compaction changes
//! no row. After every snapshot (as often as every operation): the block spans
//! the flatten carries equal the ones rebuilt from the visible rows, there is
//! one epoch per visible row and a row that renders differently has a new one,
//! and the incremental flatten equals the full merge. The buffer's own debug
//! checks run throughout. After the last operation the block and row rules are
//! run over the primary screen once more, its compressed history unpacked, if
//! any of it is packed or the input ends on the alternate screen. A failure
//! prints the kind of oracle failure and the operation index. The target
//! touches no files.

#![no_main]

use freminal_fuzz::multicell_ops::{Session, decode_input};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let input = decode_input(data);
    let mut session = Session::new(input.header);
    assert_eq!(
        session.run(&input.ops, input.header.snapshot_spacing),
        Ok(())
    );
    assert_eq!(session.judge_history().err(), None);
});
