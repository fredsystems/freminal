// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Overlays the pane paints through the plain egui painter (the OSC 9;4
//! progress bar and the command-block gutter strip) sit outside the vertex
//! buffers, so nothing but the pane's recorded damage makes a change to them
//! reach the screen. These tests compare what the pass painted before and
//! after a change: every rectangle that appeared, vanished or changed colour
//! must lie inside the damage the pane reported for that frame.

use std::fmt::Write as _;

use super::password_lock_damage_tests::damage_rects;
use super::*;
use crate::gui::renderer::PaneFrameDamage;
use crate::gui::test_support::ShowHarness;

type Paint = (egui::Rect, egui::Color32);

/// The rectangles in exactly one of the two paints.
fn changed(before: &[Paint], after: &[Paint]) -> Vec<egui::Rect> {
    before
        .iter()
        .filter(|p| !after.contains(p))
        .chain(after.iter().filter(|p| !before.contains(p)))
        .map(|(rect, _)| *rect)
        .collect()
}

/// Assert every rect in `changed` lies inside the frame's damage.
fn assert_damaged(harness: &ShowHarness, changed: &[egui::Rect], what: &str) {
    assert!(!changed.is_empty(), "{what}: nothing changed on screen");
    let Some(damage) = damage_rects(harness) else {
        return; // A full repaint covers everything.
    };
    for rect in changed {
        assert!(
            damage.iter().any(|d| d.expand(0.5).contains_rect(*rect)),
            "{what}: the changed paint {rect:?} is outside the damage {damage:?}"
        );
    }
}

fn shown(harness: &mut ShowHarness, bytes: &[u8]) -> Vec<Paint> {
    let snap = harness.feed(bytes);
    harness.show_frame(&snap, Vec::new());
    harness.rect_paints.clone()
}

#[test]
fn a_progress_bar_that_appears_moves_and_goes_is_always_damaged() {
    let mut harness = ShowHarness::new();
    let mut before = shown(&mut harness, b"hello");
    // Idle frame: no damage needed, and no paint change.
    for (what, bytes) in [
        ("the bar appears", &b"\x1b]9;4;1;40\x07"[..]),
        ("the bar fills further", b"\x1b]9;4;1;70\x07"),
        ("the bar turns to error", b"\x1b]9;4;2;70\x07"),
        ("the bar goes away", b"\x1b]9;4;0\x07"),
    ] {
        let after = shown(&mut harness, bytes);
        assert_damaged(&harness, &changed(&before, &after), what);
        before = after;
    }
}

/// The gutter strips are painted from the command blocks every frame: a block
/// that finishes changes a strip's colour without changing any cell.
#[test]
fn a_gutter_strip_that_changes_without_any_cell_changing_is_damaged() {
    let mut harness = ShowHarness::new();
    harness.gutter_inset = 12.0;
    let mark = "freminal=1;fid=t1";
    let start =
        format!("$ ls\x1b]133;A;{mark}\x07\x1b]133;B;{mark}\x07\r\n\x1b]133;C;{mark}\x07out\r\n");
    shown(&mut harness, start.as_bytes());
    // Let the running block settle: a second frame with nothing new.
    let before = shown(&mut harness, b"");
    let finish = format!("\x1b]133;D;0;{mark}\x07");
    let after = shown(&mut harness, finish.as_bytes());
    assert_damaged(&harness, &changed(&before, &after), "the block finishes");
}

/// The duration labels are plain-painter text over the cells: one appears when
/// a command finishes and goes when its block folds away or scrolls out of
/// view, none of which changes a cell under it.
#[test]
fn a_duration_label_that_appears_and_goes_is_damaged() {
    let mut harness = ShowHarness::new();
    harness.gutter_inset = 12.0;
    harness.command_blocks.show_duration = true;
    harness.command_blocks.duration_threshold_secs = 0.0;
    let mark = "freminal=1;fid=t1";
    let start =
        format!("\x1b]133;A;{mark}\x07$ ls\x1b]133;B;{mark}\x07\r\n\x1b]133;C;{mark}\x07out\r\n");
    shown(&mut harness, start.as_bytes());
    let texts = |harness: &ShowHarness| -> Vec<Paint> {
        harness
            .text_paints
            .iter()
            .map(|(rect, _, color)| (*rect, *color))
            .collect()
    };
    let before = texts(&harness);
    assert!(before.is_empty(), "a running block has no label");
    let finish = format!("\x1b]133;D;0;{mark}\x07");
    shown(&mut harness, finish.as_bytes());
    let appeared = texts(&harness);
    assert_damaged(&harness, &changed(&before, &appeared), "the label appears");
    // Scrolled out of view: the label's block is no longer visible.
    let mut filler = String::new();
    for line in 0..30 {
        let _ = write!(filler, "row {line}\r\n");
    }
    shown(&mut harness, filler.as_bytes());
    let gone = texts(&harness);
    assert_damaged(
        &harness,
        &changed(&appeared, &gone),
        "the label scrolls away",
    );
}

/// A label whose text is the same but whose colour changes (the pane's
/// foreground was recoloured) is repainted, so it is damaged.
#[test]
fn a_duration_label_that_only_changes_colour_is_damaged() {
    let mut harness = ShowHarness::new();
    harness.gutter_inset = 12.0;
    harness.command_blocks.show_duration = true;
    harness.command_blocks.duration_threshold_secs = 0.0;
    let mark = "freminal=1;fid=t1";
    let script = format!(
        "\x1b]133;A;{mark}\x07$ ls\x1b]133;B;{mark}\x07\r\n\x1b]133;C;{mark}\x07out\r\n\x1b]133;D;0;{mark}\x07"
    );
    shown(&mut harness, script.as_bytes());
    let texts = |harness: &ShowHarness| -> Vec<Paint> {
        harness
            .text_paints
            .iter()
            .map(|(rect, _, color)| (*rect, *color))
            .collect()
    };
    let before = texts(&harness);
    assert!(!before.is_empty(), "premise: a label is showing");
    shown(&mut harness, b"\x1b]10;#ff0000\x07");
    let after = texts(&harness);
    assert_ne!(before, after, "premise: the label's colour changed");
    assert_damaged(
        &harness,
        &changed(&before, &after),
        "the label's colour changes",
    );
}

/// Turning the gutter off damages the pane's own rectangle, not the whole
/// surface: a zero-width strip has no rectangle to name and must not turn the
/// frame into a full repaint.
#[test]
fn turning_the_gutter_off_is_a_region_not_a_full_repaint() {
    let mut harness = ShowHarness::new();
    harness.gutter_inset = 12.0;
    let mark = "freminal=1;fid=t1";
    let script =
        format!("\x1b]133;A;{mark}\x07$ ls\x1b]133;B;{mark}\x07\r\n\x1b]133;C;{mark}\x07out\r\n");
    shown(&mut harness, script.as_bytes());
    let strips: Vec<egui::Rect> = harness.rect_paints.iter().map(|(rect, _)| *rect).collect();
    assert!(!strips.is_empty(), "premise: strips showing");
    harness.gutter_inset = 0.0;
    shown(&mut harness, b"");
    assert!(
        matches!(
            harness.cache.last_frame_cursor_damage,
            PaneFrameDamage::Region(_)
        ),
        "the gutter going away must be a Region, got {:?}",
        harness.cache.last_frame_cursor_damage
    );
    let Some(damage) = damage_rects(&harness) else {
        panic!("a Region converts to rects");
    };
    for strip in &strips {
        assert!(
            damage.iter().any(|d| d.expand(0.5).contains_rect(*strip)),
            "the strip {strip:?} painted before the change is outside the damage {damage:?}"
        );
    }
}
