// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Tests of the whole model: the committed seeds, the committed regression
//! inputs and a deterministic run of noise, each through every oracle.

use std::path::{Path, PathBuf};

use super::{
    driver::Session,
    ops::{Op, decode_input},
    oracles::WideGlyphRule,
    test_support::noise,
};

/// Every seed and the operation family it exists to reach.
const SEED_FAMILIES: &[(&str, &str)] = &[
    ("alternate_plain", "EnterAlternate"),
    ("alternate_saving", "EnterAlternate"),
    ("attach_to_block", "Text"),
    ("autowrap_off", "Autowrap"),
    ("block_cut_by_ich_and_reflowed", "Resize"),
    ("block_explicit_width", "Block"),
    ("block_general", "Block"),
    ("block_on_alternate", "LeaveAlternate"),
    ("block_scrolled_into_history", "ScrollUp"),
    ("block_tall", "Block"),
    ("block_then_reflow", "Resize"),
    ("block_then_reflow_widen", "Resize"),
    ("block_vs15_halves", "Text"),
    ("block_vs16_widens", "Text"),
    ("carriage_return", "CarriageReturn"),
    ("compact_idle", "CompactIdle"),
    ("cursor_move", "CursorMove"),
    ("cursor_position", "CursorPosition"),
    ("decdwl_over_block", "LineWidth"),
    ("delete_chars", "DeleteChars"),
    ("delete_lines", "DeleteLines"),
    ("erase_chars", "EraseChars"),
    ("erase_display", "EraseDisplay"),
    ("erase_display_scrollback", "EraseDisplay"),
    ("erase_display_to_scrollback", "EraseDisplay"),
    ("erase_line", "EraseLine"),
    ("full_reset", "FullReset"),
    ("insert_chars", "InsertChars"),
    ("insert_lines", "InsertLines"),
    ("insert_mode", "InsertMode"),
    ("left_right_margins", "LeftRightMargins"),
    ("line_feed", "LineFeed"),
    ("line_width", "LineWidth"),
    ("reflow_while_alternate", "EnterAlternate"),
    ("resize", "Resize"),
    ("reverse_index", "ReverseIndex"),
    ("save_restore_cursor", "RestoreCursor"),
    ("scroll_down", "ScrollDown"),
    ("scroll_region", "ScrollRegion"),
    ("scroll_up", "ScrollUp"),
    ("text", "Text"),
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
    let input = decode_input(bytes);
    Session::new(input.header)
        .run(&input.ops, input.header.snapshot_spacing)
        .map_err(|failure| format!("{failure:?}"))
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
        assert!(
            input.ops.iter().any(|op| family(op) == *wanted),
            "{name} has no {wanted} operation: {:?}",
            input.ops.iter().map(family).collect::<Vec<_>>()
        );
        assert_eq!(run_bytes(&bytes), Ok(()), "seed {name}");
    }
}

#[test]
fn the_seeds_reach_every_operation_family() {
    let mut seen = std::collections::BTreeSet::new();
    for (name, _) in SEED_FAMILIES {
        let bytes = crate::corpus_files::read(&corpus_dir("seeds").join(name));
        seen.extend(decode_input(&bytes).ops.iter().map(family));
    }
    // 29 families: `Block` is one of them whichever of its three tags makes it.
    assert_eq!(seen.len(), 29, "{seen:?}");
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
    for seed in 0..64 {
        let bytes = noise(seed * 7919 + 1, 600);
        assert_eq!(run_bytes(&bytes), Ok(()), "noise seed {seed}");
    }
}

#[test]
fn the_wide_glyph_rule_holds_after_dch_with_margins_on_a_wide_glyph() {
    let bytes =
        crate::corpus_files::read(&corpus_dir("regressions").join("dch_declrmm_orphan_filler"));
    let input = decode_input(&bytes);
    let families: Vec<String> = input.ops.iter().map(family).collect();
    assert_eq!(
        families,
        [
            "Text",
            "LeftRightMarginMode",
            "LeftRightMargins",
            "DeleteChars"
        ]
    );
    let result =
        Session::with_wide_glyph_rule(input.header, WideGlyphRule::Checked).run(&input.ops, 1);
    assert_eq!(result, Ok(()));
}

#[test]
fn the_wide_glyph_rule_holds_after_insert_mode_writes_two_wide_glyphs() {
    let bytes = crate::corpus_files::read(
        &corpus_dir("regressions").join("insert_mode_wide_pair_continuation"),
    );
    let input = decode_input(&bytes);
    let families: Vec<String> = input.ops.iter().map(family).collect();
    assert_eq!(families, ["InsertMode", "Text"]);
    let result =
        Session::with_wide_glyph_rule(input.header, WideGlyphRule::Checked).run(&input.ops, 1);
    assert_eq!(result, Ok(()));
}

#[test]
fn the_wide_glyph_rule_holds_after_a_wide_write_lands_on_another_glyphs_head() {
    let bytes = crate::corpus_files::read(
        &corpus_dir("regressions").join("wide_write_over_second_column_head"),
    );
    let input = decode_input(&bytes);
    let families: Vec<String> = input.ops.iter().map(family).collect();
    assert_eq!(families, ["Text", "CursorMove", "Text"]);
    let result =
        Session::with_wide_glyph_rule(input.header, WideGlyphRule::Checked).run(&input.ops, 1);
    assert_eq!(result, Ok(()));
}

/// Run the regression input `name` with the wide-glyph rule checked and
/// confirm it decodes to the operations in `expected`.
fn run_checked_regression(name: &str, expected: &[&str]) -> Result<(), String> {
    let bytes = crate::corpus_files::read(&corpus_dir("regressions").join(name));
    let input = decode_input(&bytes);
    let families: Vec<String> = input.ops.iter().map(family).collect();
    assert_eq!(families, expected);
    Session::with_wide_glyph_rule(input.header, WideGlyphRule::Checked)
        .run(&input.ops, 1)
        .map_err(|failure| format!("{failure:?}"))
}

#[test]
fn the_wide_glyph_rule_holds_after_el_1_ends_on_a_head() {
    let result = run_checked_regression(
        "el_1_through_wide_head",
        &["Text", "CursorPosition", "EraseLine"],
    );
    assert_eq!(result, Ok(()));
}

#[test]
fn the_wide_glyph_rule_holds_after_ech_starts_on_a_continuation() {
    let result = run_checked_regression(
        "ech_from_wide_continuation",
        &["Text", "CursorPosition", "EraseChars"],
    );
    assert_eq!(result, Ok(()));
}

#[test]
fn the_wide_glyph_rule_holds_after_ich_on_a_continuation() {
    let result = run_checked_regression(
        "ich_on_wide_continuation",
        &["Text", "CursorPosition", "InsertChars"],
    );
    assert_eq!(result, Ok(()));
}

#[test]
fn the_wide_glyph_rule_holds_after_ich_pushes_a_head_into_the_last_column() {
    let result = run_checked_regression(
        "ich_pushes_wide_head_to_last_column",
        &["Text", "Text", "Text", "CursorPosition", "InsertChars"],
    );
    assert_eq!(result, Ok(()));
}

#[test]
fn the_wide_glyph_rule_holds_after_dch_on_a_head() {
    let result = run_checked_regression(
        "dch_on_wide_head",
        &["Text", "CursorPosition", "DeleteChars"],
    );
    assert_eq!(result, Ok(()));
}

#[test]
fn the_wide_glyph_rule_holds_after_su_with_a_glyph_on_the_left_margin() {
    let result = run_checked_regression(
        "margin_su_through_left_straddler",
        &[
            "Text",
            "LeftRightMarginMode",
            "LeftRightMargins",
            "ScrollUp",
        ],
    );
    assert_eq!(result, Ok(()));
}

#[test]
fn the_wide_glyph_rule_holds_after_ri_with_a_glyph_on_the_right_margin() {
    let result = run_checked_regression(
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
    );
    assert_eq!(result, Ok(()));
}
