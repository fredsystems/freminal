// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Tests of the whole model: the committed seeds, the committed regression
//! inputs and a deterministic run of noise, each through every oracle.

use std::path::{Path, PathBuf};

use freminal_buffer::cell::Cell;

use super::{
    driver::{HistoryJudgement, Session},
    ops::{AlternateEntry, Header, MAX_OPS, Op, decode_input},
    test_support::noise,
};

/// Every seed and the operation family it exists to reach.
const SEED_FAMILIES: &[(&str, &str)] = &[
    ("alternate_plain", "EnterAlternate"),
    ("alternate_saving", "EnterAlternate"),
    ("attach_to_block", "Text"),
    ("attribute_change_both_extents", "ChangeAttributes"),
    ("autowrap_off", "Autowrap"),
    ("block_cut_by_ich_and_reflowed", "Resize"),
    ("block_explicit_width", "Block"),
    ("block_general", "Block"),
    ("block_on_alternate", "LeaveAlternate"),
    ("block_refused_after_confined_wrap", "Block"),
    ("block_scrolled_into_history", "ScrollUp"),
    ("block_tall", "Block"),
    ("block_then_reflow", "Resize"),
    ("block_then_reflow_widen", "Resize"),
    ("block_vs15_halves", "Text"),
    ("block_vs16_widens", "Text"),
    ("carriage_return", "CarriageReturn"),
    ("compact_idle", "CompactIdle"),
    ("cursor_back_with_reverse_wrap", "CursorBack"),
    ("cursor_move", "CursorMove"),
    ("cursor_position", "CursorPosition"),
    ("decdwl_over_block", "LineWidth"),
    ("delete_chars", "DeleteChars"),
    ("delete_lines", "DeleteLines"),
    ("erase_below_wrap_of_tall_block", "EraseLine"),
    ("erase_chars", "EraseChars"),
    ("erase_display", "EraseDisplay"),
    ("erase_display_scrollback", "EraseDisplay"),
    ("erase_display_to_scrollback", "EraseDisplay"),
    ("erase_keeps_wrap_over_wide_gap", "EraseLine"),
    ("erase_line", "EraseLine"),
    ("erase_wrapped_line_after_unscroll", "EraseWrappedLine"),
    ("erase_wrapped_line_at_column_0", "EraseWrappedLine"),
    ("erase_wrapped_line_at_row_end", "EraseWrappedLine"),
    ("erase_wrapped_line_in_margins", "EraseWrappedLine"),
    ("erase_wrapped_line_on_a_made_wrap", "EraseWrappedLine"),
    ("erase_wrapped_line_over_wide_gap", "EraseWrappedLine"),
    ("erase_wrapped_line_past_column_0", "EraseWrappedLine"),
    ("full_reset", "FullReset"),
    ("insert_chars", "InsertChars"),
    ("insert_lines", "InsertLines"),
    ("insert_mode", "InsertMode"),
    ("insert_mode_text_over_tall_block", "Text"),
    ("left_right_margins", "LeftRightMargins"),
    ("line_feed", "LineFeed"),
    ("line_width", "LineWidth"),
    ("prompt_marks_follow_region_save_and_unscroll", "PromptMark"),
    ("reclaim_after_compress", "CompressIdle"),
    ("reclaim_alternate_screen", "LongClusters"),
    ("reclaim_block_text_superseded", "ReclaimClusters"),
    ("reflow_while_alternate", "EnterAlternate"),
    ("resize", "Resize"),
    ("reverse_index", "ReverseIndex"),
    ("save_restore_cursor", "RestoreCursor"),
    ("save_splice_placement_inside", "PlaceImage"),
    ("scroll_down", "ScrollDown"),
    ("scroll_region", "ScrollRegion"),
    ("scroll_up", "ScrollUp"),
    ("search_corpus_compacted", "SearchCorpus"),
    ("search_corpus_compressed", "SearchCorpus"),
    ("search_corpus_torn_block", "SearchCorpus"),
    ("splice_command_block", "CommandBlock"),
    ("splice_placement", "PlaceImage"),
    ("splice_placement_inside_clipped", "Unscroll"),
    ("straddle_edited_after_compress", "EraseChars"),
    ("straddle_edited_by_block_in_insert_mode", "Block"),
    ("straddle_edited_by_dch", "DeleteChars"),
    ("straddle_edited_by_decdwl", "LineWidth"),
    ("straddle_edited_by_ech", "EraseChars"),
    ("straddle_edited_by_ed_0", "EraseDisplay"),
    ("straddle_edited_by_ed_1", "EraseDisplay"),
    ("straddle_edited_by_ed_2", "EraseDisplay"),
    ("straddle_edited_by_ed_3", "EraseDisplay"),
    ("straddle_edited_by_ed_3_after_compress", "EraseDisplay"),
    ("straddle_edited_by_el_0", "EraseLine"),
    ("straddle_edited_by_el_1", "EraseLine"),
    ("straddle_edited_by_el_2", "EraseLine"),
    ("straddle_edited_by_ich", "InsertChars"),
    ("straddle_edited_by_restored_rows", "RestoreScreenRows"),
    ("straddle_edited_by_text_in_insert_mode", "Text"),
    ("straddle_edited_by_widened_pair", "Text"),
    ("straddle_edited_redrawn_identical_block", "Block"),
    ("straddle_edited_restore_whole_copy", "RestoreScreenRows"),
    ("straddle_torn_after_compress", "CompressIdle"),
    ("straddle_torn_by_delete_lines", "DeleteLines"),
    ("straddle_torn_by_insert_lines", "InsertLines"),
    ("straddle_torn_by_region_save_seam", "ScrollRegion"),
    ("straddle_torn_by_reverse_index", "ReverseIndex"),
    ("straddle_torn_by_scroll_down", "ScrollDown"),
    ("straddle_torn_by_unscroll_under_margins", "Unscroll"),
    ("tabs_and_tab_stops", "TabForward"),
    ("text", "Text"),
    ("unscroll_after_region_saves_to_scrollback", "Unscroll"),
];

fn family(op: &Op) -> String {
    format!("{op:?}")
        .split(|c: char| !c.is_alphanumeric())
        .next()
        .unwrap_or_default()
        .to_owned()
}

fn corpus_dir(kind: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(kind)
        .join("multicell_ops")
}

fn run_bytes(bytes: &[u8]) -> Result<(), String> {
    judge_bytes(bytes).map(drop)
}

/// Run an input as the fuzz target does.
fn judge_bytes(bytes: &[u8]) -> Result<HistoryJudgement, String> {
    let input = decode_input(bytes);
    let mut session = Session::new(input.header);
    session
        .run(&input.ops, input.header.snapshot_spacing)
        .map_err(|failure| format!("{failure:?}"))?;
    session
        .judge_history()
        .map_err(|failure| format!("{failure:?}"))
}

#[test]
fn a_committed_input_ending_with_packed_history_is_judged_again() {
    let bytes = crate::corpus_files::read(
        &corpus_dir("regressions").join("attribute_change_over_packed_scrollback"),
    );
    assert_eq!(judge_bytes(&bytes), Ok(HistoryJudgement::Judged));
}

#[test]
fn every_seed_is_listed_decodes_to_its_family_and_passes_every_oracle() {
    let dir = corpus_dir("seeds");
    let mut on_disk: Vec<String> = crate::corpus_files::entries(&dir)
        .into_iter()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    on_disk.sort();
    let listed: Vec<String> = SEED_FAMILIES
        .iter()
        .map(|(name, _)| (*name).to_owned())
        .collect();
    assert_eq!(on_disk, listed, "the seed directory and the table agree");
    for (name, wanted) in SEED_FAMILIES {
        let bytes = crate::corpus_files::read(&dir.join(name));
        let input = decode_input(&bytes);
        assert!(input.ops.len() < MAX_OPS, "{name} is cut at the cap");
        assert!(
            input.ops.iter().any(|op| family(op) == *wanted),
            "{name} has no {wanted} operation: {:?}",
            input.ops.iter().map(family).collect::<Vec<_>>()
        );
        assert_eq!(run_bytes(&bytes), Ok(()), "seed {name}");
    }
}

/// Each wrapped-line seed ends on an EL 0 that finds its wrap, and the oracle
/// counts it by the column it names.
#[test]
fn the_wrapped_line_seeds_erase_on_a_wrapped_line() {
    // (seed, the cursor's screen column and row at the erase)
    for (name, x, y) in [
        ("erase_wrapped_line_after_unscroll", 1, 1),
        ("erase_wrapped_line_at_column_0", 0, 1),
        ("erase_wrapped_line_at_row_end", 9, 0),
        ("erase_wrapped_line_in_margins", 1, 2),
        ("erase_wrapped_line_on_a_made_wrap", 1, 1),
        ("erase_wrapped_line_over_wide_gap", 9, 0),
        ("erase_wrapped_line_past_column_0", 1, 1),
    ] {
        let bytes = crate::corpus_files::read(&corpus_dir("seeds").join(name));
        let input = decode_input(&bytes);
        let (last, before) = input.ops.split_last().expect("the seed has operations");
        let mut session = Session::new(input.header);
        assert_eq!(session.run(before, 1), Ok(()), "{name}");
        let held = session.wrap_checks();
        assert_eq!(session.run(std::slice::from_ref(last), 1), Ok(()), "{name}");
        let buffer = session.buffer();
        let screen = buffer.cursor_screen_pos();
        assert_eq!((screen.x, screen.y), (x, y), "{name}");
        let checks = session.wrap_checks();
        assert_eq!(
            (
                checks.el_0_from_column_0 - held.el_0_from_column_0,
                checks.el_0_past_column_0 - held.el_0_past_column_0,
            ),
            // The continuation's own wrap decides what the rule counts.
            (usize::from(x == 0), usize::from(x != 0)),
            "{name}"
        );
    }
}

#[test]
fn the_unscroll_seed_packs_the_wrapped_line_and_brings_it_back() {
    let bytes =
        crate::corpus_files::read(&corpus_dir("seeds").join("erase_wrapped_line_after_unscroll"));
    let input = decode_input(&bytes);
    let unscroll = input
        .ops
        .iter()
        .position(|op| family(op) == "Unscroll")
        .expect("the seed unscrolls");
    let mut session = Session::new(input.header);
    assert_eq!(session.run(&input.ops[..unscroll], 1), Ok(()));
    assert!(compacted_rows(&session) + compressed_rows(&session) > 0);
}

#[test]
fn the_refused_block_seed_wraps_a_tall_block_inside_margins_above_a_double_width_row() {
    let bytes =
        crate::corpus_files::read(&corpus_dir("seeds").join("block_refused_after_confined_wrap"));
    let input = decode_input(&bytes);
    let families: Vec<String> = input.ops.iter().map(family).collect();
    assert_eq!(
        families,
        [
            "LeftRightMarginMode",
            "LeftRightMargins",
            "CursorPosition",
            "LineWidth",
            "CursorPosition",
            "Text",
            "Block"
        ]
    );
    assert_eq!(
        (input.header.columns, input.header.rows),
        (20, 5),
        "the double-width row is the one above the bottom row"
    );
}

#[test]
fn the_refused_block_seed_is_compared_by_the_refused_block_rule_and_passes() {
    let bytes =
        crate::corpus_files::read(&corpus_dir("seeds").join("block_refused_after_confined_wrap"));
    let input = decode_input(&bytes);
    let mut session = Session::new(input.header);
    assert_eq!(
        session.run(&input.ops, input.header.snapshot_spacing),
        Ok(())
    );
    assert_eq!(
        session.refused_blocks_examined(),
        1,
        "the seed's block was refused and the rule compared the screen"
    );
}

/// An attribute change on a screen whose scrollback is packed into compressed
/// blocks: the comparison reads the screen's rows and leaves the packed ones
/// packed, instead of reading them.
#[test]
fn an_attribute_change_over_packed_scrollback_is_compared_without_reading_the_packed_rows() {
    let bytes = crate::corpus_files::read(
        &corpus_dir("regressions").join("attribute_change_over_packed_scrollback"),
    );
    let input = decode_input(&bytes);
    let families: Vec<String> = input.ops.iter().map(family).collect();
    assert_eq!(
        families.last().map(String::as_str),
        Some("ChangeAttributes")
    );
    assert!(families.iter().any(|name| name == "CompressIdle"));
    let mut session = Session::new(input.header);
    for op in &input.ops[..input.ops.len() - 1] {
        session.apply(op);
    }
    assert!(
        compressed_rows(&session) > 0,
        "the change meets packed scrollback rows"
    );
    assert_eq!(run_bytes(&bytes), Ok(()));
}

/// An EL over the screen row of a block whose top row is in packed scrollback
/// erases the block whole: the packed row is decompressed and erased too, so
/// no remnant is left for the unscroll that follows to restore.
#[test]
fn an_el_over_a_block_with_a_packed_top_row_erases_it_whole() {
    let bytes = crate::corpus_files::read(
        &corpus_dir("regressions").join("block_remnant_restored_from_packed_scrollback"),
    );
    let input = decode_input(&bytes);
    let families: Vec<String> = input.ops.iter().map(family).collect();
    assert_eq!(
        families,
        [
            "Block",
            "LineFeed",
            "LineFeed",
            "LineFeed",
            "LineFeed",
            "CompactIdle",
            "CompressIdle",
            "CursorPosition",
            "EraseLine",
            "Unscroll"
        ]
    );
    let mut session = Session::new(input.header);
    for op in &input.ops[..input.ops.len() - 2] {
        session.apply(op);
    }
    let packed_before = compressed_rows(&session);
    assert!(
        packed_before > 0,
        "the block's top row is packed before the erase"
    );
    session.apply(&input.ops[input.ops.len() - 2]);
    assert!(
        compressed_rows(&session) < packed_before,
        "the erase decompressed the block's packed row"
    );
    assert!(
        session
            .buffer()
            .rows()
            .iter()
            .filter(|row| !row.is_evicted())
            .all(|row| row.cells().iter().all(|cell| cell.multicell().is_none())),
        "no retained row holds a cell of the block after the erase"
    );
    assert_eq!(run_bytes(&bytes), Ok(()));
}

/// The retained rows of `session` that sit in a compressed block.
fn compressed_rows(session: &Session) -> usize {
    session
        .buffer()
        .rows()
        .iter()
        .filter(|row| row.is_evicted())
        .count()
}

/// The state the cut of the seed `name` meets: the run, with every oracle, of
/// the operations before it. The whole seed then passes.
fn before_the_cut(name: &str) -> Session {
    let bytes = crate::corpus_files::read(&corpus_dir("seeds").join(name));
    let input = decode_input(&bytes);
    let (last, before) = input.ops.split_last().expect("the seed has operations");
    assert_eq!(
        *last,
        Op::SearchCorpus,
        "{name}: the seed ends with the cut"
    );
    let mut session = Session::new(input.header);
    assert_eq!(
        session.run(before, input.header.snapshot_spacing),
        Ok(()),
        "{name}"
    );
    assert_eq!(run_bytes(&bytes), Ok(()), "{name}");
    session
}

/// Retained rows that are compacted and not packed into a block.
fn compacted_rows(session: &Session) -> usize {
    session
        .buffer()
        .rows()
        .iter()
        .filter(|row| row.is_compact() && !row.is_evicted())
        .count()
}

#[test]
fn the_compacted_search_seed_cuts_over_compacted_rows() {
    let session = before_the_cut("search_corpus_compacted");
    assert!(compacted_rows(&session) > 0);
    assert_eq!(compressed_rows(&session), 0);
}

#[test]
fn the_compressed_search_seed_cuts_over_compressed_rows() {
    let session = before_the_cut("search_corpus_compressed");
    assert!(compressed_rows(&session) > 0);
}

/// The block's top row has been evicted, and what is left of it is packed.
#[test]
fn the_torn_block_search_seed_cuts_over_a_block_without_its_top_row() {
    let bytes = crate::corpus_files::read(&corpus_dir("seeds").join("search_corpus_torn_block"));
    let input = decode_input(&bytes);
    let packing = input
        .ops
        .iter()
        .position(|op| family(op) == "CompactIdle")
        .expect("the seed compacts");
    let mut torn = Session::new(input.header);
    assert_eq!(torn.run(&input.ops[..packing], 1), Ok(()));
    let first_row_of_block = torn.buffer().rows()[0]
        .cells()
        .iter()
        .find_map(freminal_buffer::cell::Cell::multicell)
        .expect("the oldest retained row holds part of the block");
    assert!(first_row_of_block.dy() > 0, "it is not the block's top row");

    let session = before_the_cut("search_corpus_torn_block");
    assert!(
        session.buffer().rows()[0].is_evicted(),
        "that row is compressed at the cut"
    );
}

/// Run the operations of the seed `name` up to and including the `nth`
/// (zero-based) operation of the family `wanted`, and return the session.
fn run_through(name: &str, wanted: &str, nth: usize) -> Session {
    let bytes = crate::corpus_files::read(&corpus_dir("seeds").join(name));
    let input = decode_input(&bytes);
    let at = input
        .ops
        .iter()
        .enumerate()
        .filter(|(_, op)| family(op) == wanted)
        .map(|(index, _)| index)
        .nth(nth)
        .unwrap_or_else(|| panic!("{name} has no {wanted} number {nth}"));
    let mut session = Session::new(input.header);
    assert_eq!(
        session.run(&input.ops[..=at], input.header.snapshot_spacing),
        Ok(())
    );
    session
}

#[test]
fn the_compress_seed_really_packs_scrollback_into_blocks_before_its_first_sweep() {
    let session = run_through("reclaim_after_compress", "CompressIdle", 0);
    assert!(
        compressed_rows(&session) > 0,
        "the seed's compression found nothing to compress"
    );
    // The sweep runs on those blocks, and still frees the superseded text.
    let before = run_through("reclaim_after_compress", "ReclaimClusters", 0);
    let compressed_at_sweep = compressed_rows(&before);
    assert!(compressed_at_sweep > 0, "the sweep ran with blocks present");
    let bytes = crate::corpus_files::read(&corpus_dir("seeds").join("reclaim_after_compress"));
    let input = decode_input(&bytes);
    let sweep = input
        .ops
        .iter()
        .position(|op| family(op) == "ReclaimClusters")
        .expect("a sweep");
    let mut unswept = Session::new(input.header);
    for op in &input.ops[..sweep] {
        unswept.apply(op);
    }
    assert!(
        before.buffer().clusters().len() < unswept.buffer().clusters().len(),
        "the first sweep frees entries: {} then {}",
        unswept.buffer().clusters().len(),
        before.buffer().clusters().len()
    );
}

#[test]
fn the_block_text_seed_frees_superseded_block_text_at_each_sweep() {
    let bytes =
        crate::corpus_files::read(&corpus_dir("seeds").join("reclaim_block_text_superseded"));
    let input = decode_input(&bytes);
    let mut session = Session::new(input.header);
    let mut after_sweeps = Vec::new();
    for op in &input.ops {
        session.apply(op);
        if family(op) == "ReclaimClusters" {
            after_sweeps.push(session.buffer().clusters().len());
        }
    }
    assert!(after_sweeps.len() >= 5, "{after_sweeps:?}");
    assert!(
        after_sweeps.iter().all(|live| *live <= 1),
        "only the block now on screen stays interned: {after_sweeps:?}"
    );
}

#[test]
fn the_alternate_seed_sweeps_with_clusters_on_the_screen_that_is_not_showing() {
    let bytes = crate::corpus_files::read(&corpus_dir("seeds").join("reclaim_alternate_screen"));
    let input = decode_input(&bytes);
    let mut session = Session::new(input.header);
    let mut parked_sweeps = 0;
    for op in &input.ops {
        session.apply(op);
        if family(op) == "ReclaimClusters" && session.buffer().is_alternate_screen() {
            parked_sweeps += 1;
        }
    }
    assert!(
        parked_sweeps >= 1,
        "a sweep while the alternate screen is up"
    );
}

#[test]
fn the_seeds_reach_every_operation_family() {
    let mut seen = std::collections::BTreeSet::new();
    for (name, _) in SEED_FAMILIES {
        let bytes = crate::corpus_files::read(&corpus_dir("seeds").join(name));
        seen.extend(decode_input(&bytes).ops.iter().map(family));
    }
    // 51 families: `Block` is one of them whichever of its three tags makes it.
    assert_eq!(seen.len(), 51, "{seen:?}");
}

/// The scrollback limit drops the top row of a block whose lower rows are
/// packed, and an unscroll then brings them back below a blank row. The block
/// is partial by eviction, which the rows never showed while they could be
/// read.
#[test]
fn a_block_whose_packed_top_row_is_evicted_stays_excused_when_unscrolled() {
    use freminal_common::buffer_states::text_sizing::{
        ExplicitWidth, TextScale, TextSizing, VerticalAlign,
    };

    let block = |scale, width, text: &str| Op::Block {
        sizing: TextSizing {
            scale: TextScale::clamped(scale),
            width: ExplicitWidth::clamped(width),
            vertical: VerticalAlign::Centre,
            ..TextSizing::default()
        },
        text: text.to_owned(),
    };
    let header = Header {
        columns: 10,
        rows: 5,
        scrollback_limit: 4,
        snapshot_spacing: 2,
    };
    let ops = [
        block(4, 0, "\u{e33}Z"),
        Op::Text("mmmmmmmmmmmmmmmmmmmmmmmmmmmmmm ".to_owned()),
        Op::LineFeed,
        Op::LineFeed,
        Op::CompactIdle(300),
        Op::CompressIdle(300),
        Op::CursorPosition { x: 0, y: 0 },
        Op::LongClusters(
            "a\u{308}\u{309}\u{30a}\u{30b}\u{30c}\u{30d}\u{30e}\
             b\u{309}\u{30a}\u{30b}\u{30c}\u{30d}\u{30e}\u{30f}\u{300}"
                .to_owned(),
        ),
        block(5, 2, " \u{6587}\u{4e2d}"),
        Op::Unscroll(8),
    ];
    let mut session = Session::new(header);
    assert_eq!(session.run(&ops, header.snapshot_spacing), Ok(()));
    let buffer = session.buffer();
    let top = buffer.rows()[1].cells().iter().find_map(Cell::multicell);
    assert!(
        top.is_some_and(|cell| cell.dy() > 0),
        "a lower row of the evicted block came back below a blank row"
    );
}

/// The primary screen reflows while a block on the parked alternate screen is
/// partial. The alternate screen never reflows, so its block stays excused.
#[test]
fn a_primary_reflow_keeps_the_alternate_screens_partial_blocks() {
    use freminal_common::buffer_states::text_sizing::{TextScale, TextSizing};

    let header = Header {
        columns: 4,
        rows: 40,
        scrollback_limit: 1,
        snapshot_spacing: 1,
    };
    let enter = || Op::EnterAlternate(AlternateEntry::Plain);
    let resize = |columns, rows| Op::Resize { columns, rows };
    let ops = [
        resize(10, 5),
        enter(),
        Op::Block {
            sizing: TextSizing {
                scale: TextScale::clamped(4),
                ..TextSizing::default()
            },
            text: "\u{1f1f8}\u{200d}\u{1f600}".to_owned(),
        },
        Op::ScrollDown(4),
        Op::LeaveAlternate,
        resize(132, 4),
        enter(),
    ];
    assert_eq!(Session::new(header).run(&ops, 1), Ok(()));
}

/// A scroll region starting at the top row saves lines to history and
/// renumbers the rows below it, so one long write moves the oldest row number
/// past a partial block that has stayed on the screen. It is still partial.
#[test]
fn a_partial_block_stays_excused_when_a_region_scroll_renumbers_past_it() {
    use freminal_common::buffer_states::text_sizing::{TextScale, TextSizing};

    let header = Header {
        columns: 4,
        rows: 6,
        scrollback_limit: 1,
        snapshot_spacing: 1,
    };
    let ops = [
        Op::Block {
            sizing: TextSizing {
                scale: TextScale::clamped(2),
                ..TextSizing::default()
            },
            text: "a".to_owned(),
        },
        Op::CursorPosition { x: 0, y: 5 },
        Op::LineFeed,
        Op::LineFeed,
        Op::Unscroll(1),
        Op::CursorPosition { x: 0, y: 0 },
        Op::InsertLines(3),
        Op::ScrollRegion { top: 1, bottom: 2 },
        Op::CursorPosition { x: 0, y: 1 },
        Op::Text("m".repeat(30)),
    ];
    assert_eq!(Session::new(header).run(&ops, 1), Ok(()));
}

/// Saved rows that hold only the lower half of a block, below blank rows, do
/// not put that half back: the screen it is restored to was cleared, so
/// nothing is left of the block to excuse it.
#[test]
fn restoring_rows_does_not_bring_back_the_lower_half_of_a_block() {
    use freminal_common::buffer_states::text_sizing::{TextScale, TextSizing};

    use super::ops::EraseDisplay;

    let header = Header {
        columns: 4,
        rows: 6,
        scrollback_limit: 1,
        snapshot_spacing: 1,
    };
    let ops = [
        Op::Block {
            sizing: TextSizing {
                scale: TextScale::clamped(2),
                ..TextSizing::default()
            },
            text: "a".to_owned(),
        },
        Op::CursorPosition { x: 0, y: 5 },
        Op::LineFeed,
        Op::LineFeed,
        Op::Unscroll(1),
        Op::CursorPosition { x: 0, y: 0 },
        Op::InsertLines(3),
        Op::SaveScreenRows { first: 0, last: 5 },
        Op::EraseDisplay(EraseDisplay::All),
        Op::RestoreScreenRows,
    ];
    assert_eq!(Session::new(header).run(&ops, 1), Ok(()));
}

/// What every committed input decodes to, one line each. A change to how
/// bytes become operations that alters one of these moves the meaning of a
/// saved input, and the corpus kept outside the repository with it: add
/// operations by giving them bytes no existing tag uses, never by changing
/// what a byte decodes to.
#[test]
fn every_committed_input_decodes_to_what_it_always_did() {
    use std::fmt::Write as _;

    let mut actual = String::new();
    for (kind, dir) in [("seeds", "seeds"), ("regressions", "regressions")] {
        let mut names: Vec<_> = std::fs::read_dir(corpus_dir(kind))
            .expect("the corpus directory exists")
            .map(|entry| entry.expect("an entry").file_name())
            .collect();
        names.sort();
        for name in names {
            let bytes = std::fs::read(corpus_dir(kind).join(&name)).expect("a readable input");
            writeln!(
                actual,
                "{dir}/multicell_ops/{} {:?}",
                name.to_string_lossy(),
                decode_input(&bytes)
            )
            .expect("writing to a string");
        }
    }
    let golden = include_str!("decoded_corpus.golden");
    for (got, want) in actual.lines().zip(golden.lines()) {
        assert_eq!(got, want);
    }
    assert_eq!(actual.lines().count(), golden.lines().count());
}

#[test]
fn every_regression_input_passes_every_oracle() {
    let mut seen = 0;
    for entry in crate::corpus_files::entries(&corpus_dir("regressions")) {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let bytes = crate::corpus_files::read(&entry.path());
        assert_eq!(run_bytes(&bytes), Ok(()), "regression {name}");
        seen += 1;
    }
    assert!(seen > 0, "the regression directory holds an input");
}

#[test]
fn the_reflow_reproducer_is_two_blocks_whose_rows_the_reflow_joins() {
    let bytes = crate::corpus_files::read(&corpus_dir("regressions").join("reflow_torn_block"));
    let input = decode_input(&bytes);
    let families: Vec<String> = input.ops.iter().map(family).collect();
    assert_eq!(families, ["CursorPosition", "Block", "Resize"]);
    assert_eq!(run_bytes(&bytes), Ok(()));
}

#[test]
fn deterministic_noise_passes_every_oracle() {
    for seed in 0..400 {
        let bytes = noise(seed * 7919 + 1, 600);
        assert_eq!(run_bytes(&bytes), Ok(()), "noise seed {seed}");
    }
}

/// Regression inputs that reproduce a wide-glyph split, and the operations
/// each decodes to. The inputs also run under every oracle in
/// `every_regression_input_passes_every_oracle`; this pins what they exercise.
const WIDE_GLYPH_REGRESSIONS: &[(&str, &[&str])] = &[
    (
        "dch_declrmm_orphan_filler",
        &[
            "Text",
            "LeftRightMarginMode",
            "LeftRightMargins",
            "DeleteChars",
        ],
    ),
    (
        "insert_mode_wide_pair_continuation",
        &["InsertMode", "Text"],
    ),
    (
        "wide_write_over_second_column_head",
        &["Text", "CursorMove", "Text"],
    ),
    (
        "el_1_through_wide_head",
        &["Text", "CursorPosition", "EraseLine"],
    ),
    (
        "el_0_from_wide_continuation",
        &["Text", "CursorPosition", "EraseLine"],
    ),
    (
        "ech_from_wide_continuation",
        &["Text", "CursorPosition", "EraseChars"],
    ),
    (
        "ich_on_wide_continuation",
        &["Text", "CursorPosition", "InsertChars"],
    ),
    (
        "ich_pushes_wide_head_to_last_column",
        &["Text", "Text", "Text", "CursorPosition", "InsertChars"],
    ),
    // Pins the DCH-on-a-head path under the structural oracle (coverage only;
    // the column count is pinned by the unit tests).
    (
        "dch_on_wide_head",
        &["Text", "CursorPosition", "DeleteChars"],
    ),
    (
        "margin_su_through_left_straddler",
        &[
            "Text",
            "LeftRightMarginMode",
            "LeftRightMargins",
            "ScrollUp",
        ],
    ),
    (
        "margin_ri_through_right_straddler",
        &[
            "Text",
            "Text",
            "CursorPosition",
            "Text",
            "Text",
            "LeftRightMarginMode",
            "LeftRightMargins",
            "ReverseIndex",
        ],
    ),
];

#[test]
fn the_wide_glyph_regressions_decode_to_the_operations_they_reproduce() {
    for (name, expected) in WIDE_GLYPH_REGRESSIONS {
        let bytes = crate::corpus_files::read(&corpus_dir("regressions").join(name));
        let families: Vec<String> = decode_input(&bytes).ops.iter().map(family).collect();
        assert_eq!(&families, expected, "regression {name}");
        assert_eq!(run_bytes(&bytes), Ok(()), "regression {name}");
    }
}

#[test]
fn the_placement_straddling_the_regions_bottom_stays_on_its_screen_rows_through_an_unscroll() {
    let bytes = crate::corpus_files::read(
        &corpus_dir("regressions").join("placement_first_row_removed_by_splice"),
    );
    let input = decode_input(&bytes);
    let families: Vec<String> = input.ops.iter().map(family).collect();
    assert_eq!(
        &families[families.len() - 3..],
        ["CursorPosition", "PlaceImage", "Unscroll"]
    );
    let (unscroll, before) = input.ops.split_last().expect("the input has operations");
    let mut session = Session::new(input.header);
    for op in before {
        session.apply(op);
    }
    let screen_rows = |session: &Session| {
        let buffer = session.buffer();
        let placement = buffer
            .placements()
            .iter()
            .next()
            .expect("the placement is still there");
        let freminal_buffer::placement_store::PlacementAnchor::Absolute { origin_row, .. } =
            placement.anchor
        else {
            panic!("an absolutely anchored placement");
        };
        let window = buffer.rows().len().saturating_sub(buffer.terminal_height());
        (
            buffer.row_index_of(origin_row).map(|index| index - window),
            placement.size.rows,
        )
    };
    let (rows_before, height) = screen_rows(&session);
    session.apply(unscroll);
    assert_eq!(
        screen_rows(&session),
        (rows_before, height),
        "the unscroll leaves the placement on its screen rows"
    );
    assert_eq!(rows_before, Some(3), "it starts on the region's last row");
    assert_eq!(run_bytes(&bytes), Ok(()));
}

/// Apply the committed seed `name` and report, after each of its final
/// `watch` operations, how many placements there are and how many rows the
/// first one still shows.
fn placement_trace(name: &str, watch: usize) -> Vec<(usize, u32)> {
    let bytes = crate::corpus_files::read(&corpus_dir("seeds").join(name));
    let input = decode_input(&bytes);
    let mut session = Session::new(input.header);
    let mut trace = Vec::new();
    let first_watched = input.ops.len() - watch;
    for (index, op) in input.ops.iter().enumerate() {
        session.apply(op);
        if index >= first_watched {
            let placements = session.buffer().placements();
            let shown = placements.iter().next().map_or(0, |placement| {
                placement
                    .size
                    .rows
                    .saturating_sub(placement.clip.top + placement.clip.bottom)
            });
            trace.push((placements.iter().count(), shown));
        }
    }
    trace
}

#[test]
fn the_unscroll_seed_clips_a_placement_inside_the_region_and_then_deletes_it() {
    assert_eq!(
        placement_trace("splice_placement_inside_clipped", 2),
        [(1, 1), (0, 0)]
    );
}

#[test]
fn the_save_seed_clips_a_placement_inside_the_region_at_the_top_and_then_deletes_it() {
    assert_eq!(
        placement_trace("save_splice_placement_inside", 2),
        [(1, 1), (0, 0)]
    );
}

/// The seed wraps a row ending in a tall block and erases the block from its
/// lower row, which keeps that wrap.
#[test]
fn the_tall_block_wrap_seed_holds_the_wrap_above_the_erased_block() {
    let bytes =
        crate::corpus_files::read(&corpus_dir("seeds").join("erase_below_wrap_of_tall_block"));
    let input = decode_input(&bytes);
    let mut session = Session::new(input.header);
    assert_eq!(
        session.run(&input.ops, input.header.snapshot_spacing),
        Ok(())
    );
    assert_eq!(session.wrap_checks().held, 1);
}

/// The seed clears the one column a wide glyph did not fit in, after the glyph
/// has wrapped past it. It was written to reach that case of the erased-wrap
/// oracle and comes from no crash.
#[test]
fn the_wide_gap_wrap_seed_reaches_the_rule_for_an_el_0_past_column_0() {
    let bytes =
        crate::corpus_files::read(&corpus_dir("seeds").join("erase_keeps_wrap_over_wide_gap"));
    let input = decode_input(&bytes);
    let mut session = Session::new(input.header);
    assert_eq!(
        session.run(&input.ops, input.header.snapshot_spacing),
        Ok(())
    );
    assert_eq!(session.wrap_checks().el_0_past_column_0, 1);
}

/// The seed wraps a row ending in a tall block, then types on the block's
/// lower row in insert mode.
#[test]
fn the_insert_mode_seed_tears_a_tall_block_and_keeps_the_wrap() {
    let bytes =
        crate::corpus_files::read(&corpus_dir("seeds").join("insert_mode_text_over_tall_block"));
    let input = decode_input(&bytes);
    let mut session = Session::new(input.header);
    assert_eq!(
        session.run(&input.ops, input.header.snapshot_spacing),
        Ok(())
    );
    assert_eq!(session.wrap_checks().kept_by_write, 1);
    assert!(!holds_tall_block_cell(&session), "the block was torn");
}

/// Whether the buffer holds a block whose top row is in the scrollback and
/// whose last row is on the screen.
fn has_straddling_block(session: &Session) -> bool {
    let buffer = session.buffer();
    let window = buffer.rows().len().saturating_sub(buffer.terminal_height());
    let block_rows: Vec<usize> = buffer
        .rows()
        .iter()
        .enumerate()
        .filter(|(_, row)| {
            !row.is_evicted() && row.cells().iter().any(|cell| cell.multicell().is_some())
        })
        .map(|(index, _)| index)
        .collect();
    block_rows.first().is_some_and(|top| *top < window)
        && block_rows.last().is_some_and(|last| *last >= window)
}

/// Whether any readable retained row holds a cell of a block more than one row
/// tall.
fn holds_tall_block_cell(session: &Session) -> bool {
    session
        .buffer()
        .rows()
        .iter()
        .filter(|row| !row.is_evicted())
        .any(|row| {
            row.cells()
                .iter()
                .any(|cell| cell.multicell().is_some_and(|geometry| geometry.rows() > 1))
        })
}

/// Whether any readable retained row holds a block cell.
fn holds_block_cell(session: &Session) -> bool {
    session
        .buffer()
        .rows()
        .iter()
        .filter(|row| !row.is_evicted())
        .any(|row| row.cells().iter().any(|cell| cell.multicell().is_some()))
}

/// Each straddle seed builds a block that reaches into the scrollback and ends
/// with the one operation that tears it.
#[test]
fn the_straddle_seeds_tear_a_block_reaching_into_the_scrollback_with_their_last_operation() {
    let seeds = [
        ("straddle_torn_after_compress", "ScrollDown"),
        ("straddle_torn_by_delete_lines", "DeleteLines"),
        ("straddle_torn_by_insert_lines", "InsertLines"),
        ("straddle_torn_by_region_save_seam", "LineFeed"),
        ("straddle_torn_by_reverse_index", "ReverseIndex"),
        ("straddle_torn_by_scroll_down", "ScrollDown"),
        ("straddle_torn_by_unscroll_under_margins", "Unscroll"),
    ];
    for (name, tearing) in seeds {
        let bytes = crate::corpus_files::read(&corpus_dir("seeds").join(name));
        let input = decode_input(&bytes);
        let (last, before) = input.ops.split_last().expect("the seed has operations");
        assert_eq!(family(last), tearing, "{name}: the last operation tears");
        // The block is read before compaction packs its top row.
        let packing = before
            .iter()
            .position(|op| family(op) == "CompactIdle")
            .unwrap_or(before.len());
        let mut session = Session::new(input.header);
        assert_eq!(
            session.run(&before[..packing], input.header.snapshot_spacing),
            Ok(()),
            "{name}"
        );
        assert!(
            has_straddling_block(&session),
            "{name}: the block reaches into the scrollback before the tear"
        );
        assert_eq!(
            session.run(&before[packing..], input.header.snapshot_spacing),
            Ok(()),
            "{name}"
        );
        if name == "straddle_torn_after_compress" {
            assert!(
                compressed_rows(&session) > 0,
                "{name}: the scrollback is packed"
            );
            // The block's one scrollback row is the last row above the window.
            let buffer = session.buffer();
            let window = buffer.rows().len() - buffer.terminal_height();
            assert!(
                buffer.rows()[window - 1].is_evicted(),
                "{name}: the block's top row is packed before the tear"
            );
        }
        let followed_before = session.straddling_blocks_followed();
        assert_eq!(
            session.run(std::slice::from_ref(last), input.header.snapshot_spacing),
            Ok(()),
            "{name}"
        );
        assert!(
            session.straddling_blocks_followed() > followed_before,
            "{name}: the oracle followed the block through the tear"
        );
        assert!(
            !holds_block_cell(&session),
            "{name}: the block is erased on every row"
        );
    }
}

/// The edit seeds that end with a whole block of the followed block's size,
/// text and column on the screen: drawn again by the operation, or restored
/// from a copy of rows saved earlier. It is not a stub of the followed block.
const WHOLE_COPY_SEEDS: [&str; 2] = [
    "straddle_edited_redrawn_identical_block",
    "straddle_edited_restore_whole_copy",
];

/// Each edit seed builds a block that reaches into the scrollback, then edits
/// the cells of its screen row with one control.
#[test]
fn the_edit_seeds_erase_a_block_reaching_into_the_scrollback_whole() {
    let mut tested = 0;
    for (name, _) in SEED_FAMILIES.iter().filter(|(name, _)| {
        name.starts_with("straddle_edited_") && !WHOLE_COPY_SEEDS.contains(name)
    }) {
        let bytes = crate::corpus_files::read(&corpus_dir("seeds").join(name));
        let input = decode_input(&bytes);
        // The setup ends at the last line feed, or at the compression after it.
        let setup = input
            .ops
            .iter()
            .rposition(|op| matches!(family(op).as_str(), "LineFeed" | "CompressIdle"))
            .map(|at| at + 1)
            .expect("the seed sets up a straddling block");
        // The block is read before compaction packs its top row.
        let packing = input.ops[..setup]
            .iter()
            .position(|op| family(op) == "CompactIdle")
            .unwrap_or(setup);
        let mut session = Session::new(input.header);
        assert_eq!(
            session.run(&input.ops[..packing], input.header.snapshot_spacing),
            Ok(()),
            "{name}"
        );
        assert!(
            has_straddling_block(&session),
            "{name}: the block reaches into the scrollback before the edit"
        );
        assert_eq!(
            session.run(&input.ops[packing..setup], input.header.snapshot_spacing),
            Ok(()),
            "{name}"
        );
        if name.ends_with("after_compress") {
            let buffer = session.buffer();
            let window = buffer.rows().len() - buffer.terminal_height();
            assert!(
                buffer.rows()[window - 1].is_evicted(),
                "{name}: the block's top row is packed before the edit"
            );
        }
        let followed_before = session.straddling_blocks_followed();
        assert_eq!(
            session.run(&input.ops[setup..], input.header.snapshot_spacing),
            Ok(()),
            "{name}"
        );
        assert!(
            session.straddling_blocks_followed() > followed_before,
            "{name}: the oracle followed the block through the edit"
        );
        assert!(
            !holds_tall_block_cell(&session),
            "{name}: the block is erased on every row"
        );
        tested += 1;
    }
    assert_eq!(tested, 17);
}

/// A block the operation draws or restores whole, with the size, text and
/// column of the block it erased, is not a stub of it.
#[test]
fn a_whole_copy_of_an_erased_block_is_not_taken_for_its_stub() {
    for name in WHOLE_COPY_SEEDS {
        let bytes = crate::corpus_files::read(&corpus_dir("seeds").join(name));
        let input = decode_input(&bytes);
        let mut session = Session::new(input.header);
        assert_eq!(
            session.run(&input.ops, input.header.snapshot_spacing),
            Ok(()),
            "{name}"
        );
        assert!(
            session.straddling_blocks_followed() > 0,
            "{name}: the oracle followed the block"
        );
        assert!(
            holds_tall_block_cell(&session),
            "{name}: a whole block of the same shape is on the screen"
        );
    }
}

/// Each input holds one EL 0 past column 0 on a wrapping row, over a gap, old
/// text or a block's lower row, and the wrap stays.
#[test]
fn the_el_0_inputs_reach_the_rule_that_keeps_a_wrap() {
    for name in [
        "el_0_over_old_text_in_a_gap_at_a_left_margin",
        "el_0_over_old_text_in_a_gap_with_text_left_of_the_margin",
        "el_0_over_a_double_width_row_with_older_text_right_of_it",
        "el_0_over_a_blocks_lower_row_at_the_end_of_a_row",
        "el_0_over_a_gap_with_a_blocks_lower_row_before_the_wide_glyph",
    ] {
        let bytes = crate::corpus_files::read(&corpus_dir("regressions").join(name));
        let input = decode_input(&bytes);
        let mut session = Session::new(input.header);
        assert_eq!(
            session.run(&input.ops, input.header.snapshot_spacing),
            Ok(()),
            "{name}"
        );
        assert_eq!(session.wrap_checks().el_0_past_column_0, 1, "{name}");
    }
}
