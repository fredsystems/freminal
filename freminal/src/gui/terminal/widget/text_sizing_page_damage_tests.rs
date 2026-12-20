// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! A page of text sizing blocks that is cleared and replaced leaves nothing
//! of itself on screen.
//!
//! The scenario is a slide-style test script: a first page of emoji blocks,
//! a page clear (`CSI r`, `CSI ? 7 h`, `CSI H`, `CSI 2 J`) with some
//! intermediate content, then a later page of blocks of spaces. Two things
//! are checked over the pane damage the real `show` reports for each frame:
//! the damage since the first page covers every row it drew a block on, and
//! a surface that reports a truthful buffer age of two or three (so that its
//! back buffer is only repainted inside the buffer-age union of the damage)
//! shows exactly what a surface repainted in full each frame would.

use super::*;
use crate::gui::frame_damage::{PaneDamageInput, decide_frame_damage};
use crate::gui::renderer::PaneFrameDamage;
use crate::gui::test_support::ShowHarness;
use freminal_common::buffer_states::tchar::TChar;

const ROWS: usize = 12;

/// The first page: emoji blocks of `s=2` on rows 2-3 and 5-6, `w=2` emoji on
/// row 8, and a line of plain text.
const PAGE_ONE: &str = "\x1b[H\x1b[2J\
    \x1b[2;1H\x1b]66;s=2;\u{1F600}\x07\x1b]66;s=2;\u{1F680}\x07\x1b]66;s=2;\u{1F34E}\x07\
    \x1b[5;4H\x1b]66;s=2;\u{1F600}\x07\x1b]66;s=2;\u{1F680}\x07\
    \x1b[8;2H\x1b]66;w=2;\u{1F600}\x07\x1b]66;w=2;\u{1F680}\x07\
    \x1b[10;1Hplain text";

/// The page clear a slide runs between pages.
const PAGE_CLEAR: &str = "\x1b[r\x1b[?7h\x1b[H\x1b[2J";

/// Menu-like content shown between the pages.
const INTERMEDIATE: &str = "Pages\r\n 1 sizes\r\n 8 spaces\r\n\r\nPress a key";

/// A later page: `w=2` and `s=2` blocks of spaces.
const PAGE_EIGHT: &str = "\x1b[2;1H\x1b]66;w=2; \x07\x1b]66;s=2; \x07\x1b]66;w=2; \x07\
    \x1b[6;5H\x1b]66;s=2; \x07\x1b]66;s=2; \x07\x1b[9;1Hlast line";

/// What a screen row shows: its characters and the block slices on it.
pub(super) type RowSig = (Vec<TChar>, Vec<(usize, u8, u8, TChar)>);

/// What every screen row of `snap` shows.
pub(super) fn rows_of(snap: &TerminalSnapshot) -> Vec<RowSig> {
    let start = snap.total_rows.saturating_sub(snap.term_height);
    let mut rows: Vec<RowSig> = snap
        .visible_chars
        .split(|c| *c == TChar::NewLine)
        .take(ROWS)
        .map(|chars| (chars.to_vec(), Vec::new()))
        .collect();
    rows.resize(ROWS, (Vec::new(), Vec::new()));
    for span in snap.multicells() {
        let screen = span
            .row
            .rows_after(snap.row_base)
            .and_then(|index| index.checked_sub(start));
        if let Some(row) = screen.and_then(|screen| rows.get_mut(screen)) {
            row.1.push((span.col, span.columns, span.dy, span.text));
        }
    }
    rows
}

/// One frame the pane showed: what it displays and the damage it reported.
struct Shown {
    rows: Vec<RowSig>,
    damage: PaneFrameDamage,
}

fn show(harness: &mut ShowHarness, bytes: &str) -> Shown {
    let snap = harness.feed(bytes.as_bytes());
    harness.show_frame(&snap, Vec::new());
    Shown {
        rows: rows_of(&snap),
        damage: harness.cache.last_frame_cursor_damage.clone(),
    }
}

/// The whole slide sequence, one `Shown` per step; the first is page one.
fn run_pages() -> (ShowHarness, Vec<Shown>) {
    let mut harness = ShowHarness::new();
    let mut shown = Vec::new();
    for bytes in [PAGE_ONE, PAGE_CLEAR, INTERMEDIATE, PAGE_CLEAR, PAGE_EIGHT] {
        shown.push(show(&mut harness, bytes));
    }
    (harness, shown)
}

/// The full-width rect of screen row `row`.
fn row_rect(harness: &ShowHarness, row: usize) -> crate::gui::renderer::PaneDamageRect {
    let (_, cell_h) = harness.cell_size_f32();
    let terminal_rect = harness.cache.pointer_report_inputs.terminal_rect;
    let top = f32::from(u16::try_from(row).unwrap_or(0)) * cell_h;
    crate::gui::renderer::PaneDamageRect::from_cursor_cells(
        terminal_rect.min.x,
        terminal_rect.min.y,
        harness.framebuffer_height_px(),
        &[(0.0, top, terminal_rect.width(), cell_h)],
    )
    .expect("a row lies inside the framebuffer")
}

/// The screen rows a frame's damage covers whole.
fn rows_covered(harness: &ShowHarness, damage: &freminal_windowing::FrameDamage) -> Vec<usize> {
    use freminal_windowing::FrameDamage;
    let rects = match damage {
        FrameDamage::None => return Vec::new(),
        FrameDamage::Full => return (0..ROWS).collect(),
        FrameDamage::Partial(rects) => rects,
    };
    (0..ROWS)
        .filter(|&row| {
            let wanted = row_rect(harness, row);
            // Damage is full-width runs of rows, so the vertical extent of the
            // rects that reach across the row is what covers it.
            let mut spans: Vec<(i32, i32)> = rects
                .iter()
                .filter(|r| r.x <= wanted.x && r.x + r.width >= wanted.x + wanted.width)
                .map(|r| (r.y, r.y + r.height))
                .collect();
            spans.sort_unstable();
            let mut reach = wanted.y;
            for (low, high) in spans {
                if low <= reach {
                    reach = reach.max(high);
                }
            }
            reach >= wanted.y + wanted.height
        })
        .collect()
}

fn frame_damage_of(shown: &Shown) -> freminal_windowing::FrameDamage {
    decide_frame_damage(
        false,
        false,
        &[PaneDamageInput {
            bell_active: false,
            cursor_damage: shown.damage.clone(),
            search_overlay_rects: Vec::new(),
        }],
    )
}

#[test]
fn the_damage_since_the_first_page_covers_every_row_it_drew_a_block_on() {
    let (harness, shown) = run_pages();
    let block_rows: Vec<usize> = (0..ROWS)
        .filter(|&row| !shown[0].rows[row].1.is_empty())
        .collect();
    assert!(
        block_rows.len() >= 4,
        "premise: the first page drew blocks on several rows: {block_rows:?}"
    );

    let mut covered = std::collections::BTreeSet::new();
    for step in &shown[1..] {
        covered.extend(rows_covered(&harness, &frame_damage_of(step)));
    }
    for row in block_rows {
        assert!(
            covered.contains(&row),
            "row {row} drew a block on the first page and was never repainted: {covered:?}"
        );
    }
}

/// A back buffer that is `age` presents old, repainted only inside the union
/// of the damage of the last `age` presented frames, must equal the frame.
fn assert_truthful_age_matches_full(age: usize) {
    let (harness, shown) = run_pages();
    // What each of the `age` buffers holds, row by row; `None` is unknown.
    let mut buffers: Vec<Vec<Option<RowSig>>> = vec![vec![None; ROWS]; age];
    let mut presented: Vec<Vec<usize>> = Vec::new();
    for (index, step) in shown.iter().enumerate() {
        let damage = frame_damage_of(step);
        if matches!(damage, freminal_windowing::FrameDamage::None) {
            // Nothing is presented, so neither the buffer index nor the
            // history moves; but a frame that reports nothing must really
            // have nothing to show: what is on screen is the buffer presented
            // last, and it must already equal a full repaint of this step.
            let on_screen = presented
                .len()
                .checked_sub(1)
                .map(|last| &buffers[last % age]);
            for row in 0..ROWS {
                assert_eq!(
                    on_screen.and_then(|buffer| buffer[row].as_ref()),
                    Some(&step.rows[row]),
                    "age {age}: step {index} reported no damage but row {row} differs from a full repaint"
                );
            }
            continue;
        }
        let this = rows_covered(&harness, &damage);
        presented.push(this);
        let k = presented.len() - 1;
        // A buffer that has not held `age - 1` earlier frames has no history
        // to rebuild from, so the surface presents it in full.
        let redraw: Vec<usize> = if k < age {
            (0..ROWS).collect()
        } else {
            presented[k + 1 - age..=k]
                .iter()
                .flatten()
                .copied()
                .collect()
        };
        let buffer = &mut buffers[k % age];
        for row in redraw {
            buffer[row] = Some(step.rows[row].clone());
        }
        for row in 0..ROWS {
            assert_eq!(
                buffer[row].as_ref(),
                Some(&step.rows[row]),
                "age {age}: step {index}, row {row} differs from a full repaint"
            );
        }
    }
}

#[test]
fn a_buffer_age_of_two_leaves_nothing_a_full_repaint_would_change() {
    assert_truthful_age_matches_full(2);
}

#[test]
fn a_buffer_age_of_three_leaves_nothing_a_full_repaint_would_change() {
    assert_truthful_age_matches_full(3);
}
