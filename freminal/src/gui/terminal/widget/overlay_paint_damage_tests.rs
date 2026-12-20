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

use super::password_lock_damage_tests::damage_rects;
use super::*;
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
