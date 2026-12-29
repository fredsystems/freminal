// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Regression tests: the scrollback search corpus must place
//! exactly one row separator at the scrollback/visible seam.
//!
//! `visible_as_tchars_and_tags` and `scrollback_as_tchars_and_tags` each
//! flatten their own slice of rows and deliberately emit no trailing
//! separator after their own last row. Concatenating the two therefore fuses
//! the last scrollback row with the first visible row unless a separator is
//! inserted between them, which made every match from the visible window
//! onward report a row index one too low.

use freminal_common::buffer_states::tchar::TChar;
use freminal_terminal_emulator::interface::TerminalEmulator;
use freminal_terminal_emulator::io::SearchCorpus;
use freminal_terminal_emulator::snapshot::OutputGeneration;

/// Split a corpus into rows the same way `SearchText::extract` walks it.
fn corpus_rows(corpus: &SearchCorpus) -> Vec<String> {
    corpus
        .chars
        .split(|c| matches!(c, TChar::NewLine))
        .map(|r| {
            r.iter()
                .map(|c| c.display_with(&corpus.clusters).to_string())
                .collect::<String>()
                .trim_end()
                .to_owned()
        })
        .collect()
}

/// With scrollback present, corpus row `n` must be buffer row `n`.
#[test]
fn corpus_row_indices_match_buffer_rows_across_the_seam() {
    let (mut emu, _rx) = TerminalEmulator::new_headless(None);
    let _ = emu.set_win_size(10, 3, 8, 16);

    // Six distinct lines on a three-row screen leaves scrollback behind.
    for i in 0..6 {
        emu.handle_incoming_data(format!("row{i}\r\n").as_bytes());
    }

    let corpus = emu.internal.handler.search_corpus(0);
    let rows = corpus_rows(&corpus);
    let total_rows = emu.internal.handler.buffer().rows().len();

    assert_eq!(
        rows.len(),
        total_rows,
        "corpus row count must equal the buffer's row count; got {rows:?}"
    );
    for i in 0..6 {
        assert_eq!(
            rows[i],
            format!("row{i}"),
            "corpus row {i} must be buffer row {i}; got {rows:?}"
        );
    }
}

/// No two rows may be fused: the seam row must not contain the text of the
/// row that follows it.
#[test]
fn seam_does_not_fuse_last_scrollback_row_with_first_visible_row() {
    let (mut emu, _rx) = TerminalEmulator::new_headless(None);
    let _ = emu.set_win_size(10, 3, 8, 16);
    for i in 0..6 {
        emu.handle_incoming_data(format!("row{i}\r\n").as_bytes());
    }

    let rows = corpus_rows(&emu.internal.handler.search_corpus(0));
    assert!(
        !rows.iter().any(|r| r == "row3row4"),
        "the scrollback/visible seam fused two rows: {rows:?}"
    );
}

/// A completely blank scrollback row still occupies a row index. It flattens
/// to zero characters, so the separator decision must be driven by the row
/// count rather than by whether the scrollback produced any text.
#[test]
fn blank_scrollback_row_still_gets_a_separator() {
    let (mut emu, _rx) = TerminalEmulator::new_headless(None);
    let _ = emu.set_win_size(10, 3, 8, 16);

    // One empty line, then enough content to push it into scrollback.
    emu.handle_incoming_data(b"\r\n");
    for i in 0..3 {
        emu.handle_incoming_data(format!("row{i}\r\n").as_bytes());
    }

    let rows = corpus_rows(&emu.internal.handler.search_corpus(0));
    let total_rows = emu.internal.handler.buffer().rows().len();
    assert_eq!(
        rows.len(),
        total_rows,
        "a blank scrollback row must still be counted; got {rows:?}"
    );
    assert_eq!(rows[0], "", "row 0 is the blank scrollback line");
    assert_eq!(rows[1], "row0", "row 1 must not have been fused with row 0");
}

/// With no scrollback at all, no leading separator may be introduced --
/// that would shift every row the other way.
#[test]
fn no_scrollback_means_no_leading_separator() {
    let (mut emu, _rx) = TerminalEmulator::new_headless(None);
    let _ = emu.set_win_size(10, 5, 8, 16);
    emu.handle_incoming_data(b"alpha\r\nbeta");

    let rows = corpus_rows(&emu.internal.handler.search_corpus(0));
    assert_eq!(rows[0], "alpha", "row 0 must be the first visible row");
    assert_eq!(rows[1], "beta");
}

/// The corpus is tagged with the rows it was cut from, and that
/// tag keeps pace with the buffer at scrollback capacity, where the row
/// count freezes but the base advances.
#[test]
fn corpus_extent_matches_the_snapshot_and_advances_at_capacity() {
    let (mut emu, _rx) = TerminalEmulator::new_headless(Some(10));
    let _ = emu.set_win_size(10, 3, 8, 16);
    for i in 0..4 {
        emu.handle_incoming_data(format!("row{i}\r\n").as_bytes());
    }

    let corpus = emu.internal.handler.search_corpus(0);
    let snap = emu.build_snapshot();
    assert_eq!(corpus.extent, snap.extent(), "corpus and snapshot agree");
    assert_eq!(
        corpus_rows(&corpus).len(),
        corpus.extent.total_rows,
        "corpus row count is the extent's row count"
    );

    // Fill to capacity, then keep going: total_rows freezes, row_base moves.
    for i in 0..200 {
        emu.handle_incoming_data(format!("fill{i}\r\n").as_bytes());
    }
    let at_capacity = emu.internal.handler.search_corpus(0);
    assert!(
        at_capacity.extent.row_base > corpus.extent.row_base,
        "the corpus base must advance with eviction"
    );
    let frozen_total = at_capacity.extent.total_rows;
    emu.handle_incoming_data(b"one more\r\n");
    let next = emu.internal.handler.search_corpus(0);
    assert_eq!(next.extent.total_rows, frozen_total, "total_rows is frozen");
    assert_ne!(
        next.extent, at_capacity.extent,
        "yet the extent still differs, so a staleness check can see it"
    );

    // Corpus row i is buffer row `row_base + i`: the last row holds the cursor
    // line, and the one above it the final written line.
    let rows = corpus_rows(&next);
    assert_eq!(rows[rows.len() - 2], "one more");
}

/// A 20x5 terminal that has been fed `output`.
fn fed(output: &[u8]) -> TerminalEmulator {
    let (mut emu, _rx) = TerminalEmulator::new_headless(None);
    emu.handle_resize_event(20, 5, 8, 16);
    emu.handle_incoming_data(output);
    emu
}

/// The generation a corpus cut now carries, which the snapshot built now
/// carries too.
fn generation(emu: &mut TerminalEmulator) -> OutputGeneration {
    let cut = emu.internal.handler.search_corpus(0).output_generation;
    assert_eq!(emu.build_snapshot().output_generation, cut);
    cut
}

#[test]
fn each_batch_of_output_advances_the_generation_once() {
    let mut emu = fed(b"needle");
    let before = generation(&mut emu);

    emu.handle_incoming_data(b"\rthread\r\nand more\x1b[1;1H");
    assert_eq!(generation(&mut emu), before.next());
    let extent = emu.build_snapshot().extent();
    emu.handle_incoming_data(b"\x1b[1;1Hneedle");
    assert_eq!(generation(&mut emu), before.next().next());
    assert_eq!(
        emu.build_snapshot().extent(),
        extent,
        "the extent says nothing of an overwrite"
    );
}

/// The extent does not notice: the alternate screen is clipped.
#[test]
fn narrowing_the_alternate_screen_advances_the_generation() {
    let mut emu = fed(b"\x1b[?1049habcdefghijklmnop");
    let before = generation(&mut emu);
    let snap = emu.build_snapshot();

    emu.handle_resize_event(10, 5, 8, 16);

    assert!(generation(&mut emu) > before);
    let after = emu.build_snapshot();
    assert_eq!(after.extent(), snap.extent(), "fixture");
    assert_eq!(
        corpus_rows(&emu.internal.handler.search_corpus(0))[0],
        "abcdefghij",
        "fixture: text was lost"
    );
}

#[test]
fn a_height_shrink_that_blanks_a_tall_block_advances_the_generation() {
    let mut emu = fed(b"\x1b]66;s=3;Z\x07");
    let before = generation(&mut emu);
    assert_eq!(corpus_rows(&emu.internal.handler.search_corpus(0))[0], "Z");

    emu.handle_resize_event(20, 2, 8, 16);

    assert_eq!(
        corpus_rows(&emu.internal.handler.search_corpus(0))[0],
        "",
        "fixture: the block is gone"
    );
    assert!(generation(&mut emu) > before);
}

#[test]
fn a_resize_to_the_same_size_leaves_the_generation() {
    let mut emu = fed(b"text");
    let before = generation(&mut emu);
    emu.handle_resize_event(20, 5, 8, 16);
    let _ = emu.set_win_size(20, 5, 8, 16);
    assert_eq!(generation(&mut emu), before);
    let _ = emu.set_win_size(21, 5, 8, 16);
    assert!(generation(&mut emu) > before);
}

#[test]
fn clearing_an_empty_scrollback_advances_the_generation() {
    let mut emu = fed(b"text");
    let before = generation(&mut emu);
    emu.clear_scrollback();
    assert!(generation(&mut emu) > before);
}

/// The prompt is written after the reset's own batch has ended.
#[test]
fn restoring_the_prompt_after_a_reset_advances_the_generation() {
    let mut emu = fed(b"\x1b]133;A\x07$ \x1b]133;B\x07needle");
    let restore = emu.capture_prompt_for_reset().expect("an open prompt");
    emu.handle_incoming_data(b"\x1bc");
    let reset = generation(&mut emu);

    emu.restore_prompt_after_reset(restore);

    assert!(generation(&mut emu) > reset);
}

#[test]
fn a_corpus_says_how_long_it_took_to_cut() {
    let mut emu = fed(&b"a line of text\r\n".repeat(2000));
    let cut = emu.internal.handler.search_corpus(0).cut_cost;
    assert!(cut > std::time::Duration::ZERO);
}

/// Rows renumbered after a corpus was cut are a new reflow generation, even
/// with no snapshot between the cut and the batch.
#[test]
fn a_batch_after_a_corpus_cut_starts_a_new_reflow_generation() {
    let mut emu = fed(b"\x1b[5;1Hpinned\x1b[1;4r\x1b[4;1H\n");
    let corpus = emu.internal.handler.search_corpus(0);

    emu.handle_incoming_data(b"\n");

    assert!(emu.build_snapshot().reflow_latest > corpus.reflow);
}
