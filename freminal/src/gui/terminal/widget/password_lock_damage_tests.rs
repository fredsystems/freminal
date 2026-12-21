// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! While echo is off the pane paints a lock where its cursor would be. The
//! renderer draws nothing for it, so the lock is only ever as correct as the
//! cursor machinery it is tied to: the same screen position (scroll and fold
//! resolved), the same visibility, and its pixels in the cursor's damage.
//!
//! These tests read where the pass actually painted the lock (the galley rect
//! egui laid out) and compare it with the ordinary cursor of an identical pane
//! and with the damage the pane reported.

use std::fmt::Write as _;

use super::*;
use crate::gui::renderer::{PaneDamageRect, PaneFrameDamage};
use crate::gui::terminal::cursor_appearance::EchoState;
use crate::gui::test_support::{HARNESS_PIXELS_PER_POINT, ShowHarness};

/// A pane with scrollback and the cursor on screen row 3 (0-based).
fn prompt_pane(echo: EchoState) -> (ShowHarness, TerminalSnapshot) {
    let mut harness = ShowHarness::new();
    harness.echo = echo;
    let mut text = String::new();
    for line in 0..30 {
        let _ = write!(text, "row {line}\r\n");
    }
    text.push_str("\x1b[4;1H");
    let snap = harness.feed(text.as_bytes());
    harness.show_frame(&snap, Vec::new());
    (harness, snap)
}

/// Scroll the pane's view `offset` rows back and show a frame.
fn scroll_to(harness: &mut ShowHarness, offset: usize) -> TerminalSnapshot {
    let snap = harness.scroll_to(offset);
    harness.show_frame(&snap, Vec::new());
    snap
}

/// The pane's damage as screen rects, top-left origin, or `None` for a full
/// repaint.
pub(super) fn damage_rects(harness: &ShowHarness) -> Option<Vec<egui::Rect>> {
    let fb_height = f32::from(u16::try_from(harness.framebuffer_height_px()).unwrap_or(0));
    let to_rect = |r: PaneDamageRect| -> egui::Rect {
        let (x, y, w, h) = (
            f32::from(u16::try_from(r.x).unwrap_or(0)),
            f32::from(u16::try_from(r.y).unwrap_or(0)),
            f32::from(u16::try_from(r.width).unwrap_or(0)),
            f32::from(u16::try_from(r.height).unwrap_or(0)),
        );
        egui::Rect::from_min_size(egui::pos2(x, fb_height - (y + h)), egui::vec2(w, h))
    };
    match &harness.cache.last_frame_cursor_damage {
        PaneFrameDamage::Full => None,
        PaneFrameDamage::Unchanged | PaneFrameDamage::CursorOnly(None) => Some(Vec::new()),
        PaneFrameDamage::CursorOnly(Some(rect)) => Some(vec![to_rect(*rect)]),
        PaneFrameDamage::Region(rects) => Some(rects.iter().map(|r| to_rect(*r)).collect()),
    }
}

/// Whether the pane's damage this frame covers `rect`.
fn covered(harness: &ShowHarness, rect: egui::Rect) -> bool {
    damage_rects(harness).is_none_or(|rects| rects.iter().any(|d| d.contains_rect(rect)))
}

/// The lock painted by the last pass, if any.
fn lock_of(harness: &ShowHarness) -> Option<egui::Rect> {
    harness.lock_paints.first().copied()
}

/// The top-left corner of the drawn cursor cell on screen, in pixels.
fn cursor_origin(harness: &ShowHarness) -> Option<egui::Pos2> {
    let quad = harness.cache.previous_cursor_quad?;
    let origin = harness.cache.pointer_report_inputs.terminal_rect.min;
    Some(egui::pos2(
        origin.x + quad.x / HARNESS_PIXELS_PER_POINT,
        origin.y + quad.y / HARNESS_PIXELS_PER_POINT,
    ))
}

/// Make each frame arrive one display refresh after the last, so a glide
/// advances by a fixed step.
fn one_refresh_later(harness: &mut ShowHarness) {
    harness.view_state.cursor_last_frame =
        std::time::Instant::now().checked_sub(std::time::Duration::from_millis(16));
}

#[test]
fn a_gliding_lock_leaves_none_of_its_earlier_positions_undamaged() {
    let (mut harness, _) = prompt_pane(EchoState::EchoOff);
    harness.widget.toggles.cursor_trail = true;
    harness.widget.cursor_trail_duration = std::time::Duration::from_millis(150);
    let settle = harness.feed(b"");
    for _ in 0..3 {
        harness.show_frame(&settle, Vec::new());
    }
    let snap = harness.feed(b"\x1b[10;1H");
    let mut previous = lock_of(&harness);
    let mut moved = 0;
    for step in 0..20 {
        one_refresh_later(&mut harness);
        harness.show_frame(&snap, Vec::new());
        let now = lock_of(&harness);
        assert!(now.is_some(), "step {step}: the lock is painted");
        if now != previous {
            moved += 1;
            for rect in [now, previous].into_iter().flatten() {
                assert!(
                    covered(&harness, rect),
                    "step {step}: the pane's damage {:?} misses the lock painted at {rect:?}",
                    harness.cache.last_frame_cursor_damage
                );
            }
        }
        previous = now;
    }
    assert!(moved > 3, "the lock glided through {moved} positions");
}

#[test]
fn the_lock_is_painted_exactly_where_the_ordinary_cursor_is_not_hidden() {
    // The snapshot hides the cursor for any scrolled view, and the lock
    // follows it: it is painted at the live bottom on the cursor's cell and at
    // no scroll offset above it.
    for offset in [0, 1, 2, 5, 11] {
        let (mut locked, _) = prompt_pane(EchoState::EchoOff);
        let (mut plain, _) = prompt_pane(EchoState::Normal);
        scroll_to(&mut locked, offset);
        scroll_to(&mut plain, offset);
        assert_eq!(
            lock_of(&locked).map(|r| r.min),
            cursor_origin(&plain),
            "offset {offset}: the lock is painted on the cursor's cell, or not at all"
        );
        assert_eq!(
            cursor_origin(&plain).is_some(),
            offset == 0,
            "offset {offset}"
        );
    }
}

#[test]
fn no_lock_is_painted_when_the_cursor_row_is_scrolled_out_of_view() {
    let (mut locked, _) = prompt_pane(EchoState::EchoOff);
    let (mut plain, _) = prompt_pane(EchoState::Normal);
    let shown = lock_of(&locked);
    assert!(shown.is_some(), "the lock shows at the live bottom");
    scroll_to(&mut locked, 3);
    scroll_to(&mut plain, 3);
    assert_eq!(
        cursor_origin(&plain),
        None,
        "the ordinary cursor is off screen"
    );
    assert_eq!(lock_of(&locked), None, "so the lock is not painted");
    assert!(
        covered(&locked, shown.unwrap_or(egui::Rect::NOTHING)),
        "and the pixels it had are damaged: {:?}",
        locked.cache.last_frame_cursor_damage
    );
}

#[test]
fn scrolling_with_the_lock_showing_damages_the_old_lock() {
    let (mut harness, _) = prompt_pane(EchoState::EchoOff);
    let mut previous = lock_of(&harness);
    for offset in [1, 2, 3, 2, 1, 0, 4, 11, 0] {
        scroll_to(&mut harness, offset);
        let now = lock_of(&harness);
        if now != previous {
            for rect in [now, previous].into_iter().flatten() {
                assert!(
                    covered(&harness, rect),
                    "offset {offset}: damage {:?} misses the lock at {rect:?}",
                    harness.cache.last_frame_cursor_damage
                );
            }
        }
        previous = now;
    }
}

#[test]
fn the_lock_follows_the_cursor_below_a_folded_block() {
    let build = |echo: EchoState| {
        let mut harness = ShowHarness::new();
        harness.echo = echo;
        let mut text = String::new();
        text.push_str("\x1b]133;A;freminal=1;fid=t1\x07$ ls\x1b]133;B;freminal=1;fid=t1\x07\r\n\x1b]133;C;freminal=1;fid=t1\x07");
        for line in 0..5 {
            let _ = write!(text, "out {line}\r\n");
        }
        text.push_str("\x1b]133;D;0;freminal=1;fid=t1\x07\r\n\x1b]133;A;freminal=1;fid=t1\x07$ \x1b]133;B;freminal=1;fid=t1\x07");
        let snap = harness.feed(text.as_bytes());
        harness.show_frame(&snap, Vec::new());
        let before = lock_of(&harness);
        let blocks = snap.command_blocks.clone();
        harness.view_state.fold_all(blocks.iter());
        harness.show_frame(&snap, Vec::new());
        (harness, before)
    };
    let (locked, before) = build(EchoState::EchoOff);
    let (plain, _) = build(EchoState::Normal);
    let cursor = cursor_origin(&plain);
    assert!(cursor.is_some(), "the cursor is on screen after the fold");
    assert_eq!(lock_of(&locked).map(|r| r.min), cursor);
    assert_ne!(
        lock_of(&locked),
        before,
        "the fold moved the cursor, so the lock moved with it"
    );
    for rect in [lock_of(&locked), before].into_iter().flatten() {
        assert!(covered(&locked, rect), "the fold's damage covers {rect:?}");
    }
}

#[test]
fn echo_turning_on_and_off_damages_what_the_cursor_or_lock_covered() {
    let (mut harness, snap) = prompt_pane(EchoState::Normal);
    let cursor =
        cursor_origin(&harness).map(|p| egui::Rect::from_min_size(p, egui::vec2(1.0, 1.0)));
    harness.echo = EchoState::EchoOff;
    harness.show_frame(&snap, Vec::new());
    let lock = lock_of(&harness);
    assert!(lock.is_some(), "the lock appears");
    for rect in [lock, cursor].into_iter().flatten() {
        assert!(covered(&harness, rect), "turning echo off covers {rect:?}");
    }
    harness.echo = EchoState::Normal;
    harness.show_frame(&snap, Vec::new());
    assert_eq!(lock_of(&harness), None, "the lock goes");
    assert!(
        covered(&harness, lock.unwrap_or(egui::Rect::NOTHING)),
        "turning echo on damages the lock's pixels: {:?}",
        harness.cache.last_frame_cursor_damage
    );
}

/// The quad the pane recorded for the lock contains every pixel egui painted
/// for it, ink that overhangs the glyph's advance box included.
#[test]
fn the_recorded_lock_quad_contains_all_the_ink_painted() {
    let (harness, _) = prompt_pane(EchoState::EchoOff);
    let quad = harness
        .cache
        .previous_cursor_quad
        .expect("the lock has a recorded quad");
    let terminal = harness.cache.pointer_report_inputs.terminal_rect.min;
    let quad_rect = egui::Rect::from_min_size(
        egui::pos2(terminal.x + quad.x, terminal.y + quad.y),
        egui::vec2(quad.width, quad.height),
    );
    let ink = *harness.lock_inks.first().expect("the lock was painted");
    assert!(
        quad_rect.contains_rect(ink),
        "quad {quad_rect:?} must contain the ink {ink:?}"
    );
}

/// `lock_extent` covers the lock's ink at the scale factors a display can have.
#[test]
fn the_lock_extent_covers_the_ink_at_every_scale() {
    for ppp in [1.0_f32, 2.0] {
        let ctx = egui::Context::default();
        let config = freminal_common::config::Config::default();
        let widget = FreminalTerminalWidget::new_for_tests(
            &ctx,
            &config,
            crate::gui::font_fallback_index::FallbackIndexHandle::empty(),
        )
        .expect("terminal widget");
        ctx.set_pixels_per_point(ppp);
        let (cell_w, cell_h) = widget.cell_size();
        let cell = (
            f32::from(u16::try_from(cell_w).unwrap_or(1)),
            f32::from(u16::try_from(cell_h).unwrap_or(1)),
        );
        let logical_cell_h = cell.1 / ppp;
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let painter = ui.painter();
            let extent = password_lock::lock_extent(painter, logical_cell_h, cell, ppp);
            let galley = painter.layout_no_wrap(
                crate::gui::icons::ChromeIcon::Lock.glyph(),
                egui::FontId::monospace(logical_cell_h),
                egui::Color32::WHITE,
            );
            let ink = galley.rect.union(galley.mesh_bounds);
            let n = |v: usize| f32::from(u16::try_from(v).unwrap_or(0));
            let covered = egui::Rect::from_min_max(
                egui::pos2(-n(extent.cells_left) * cell.0, -n(extent.rows_above) * cell.1),
                egui::pos2(
                    (n(extent.columns) - n(extent.cells_left)) * cell.0,
                    (n(extent.rows) - n(extent.rows_above)) * cell.1,
                ),
            );
            let physical = egui::Rect::from_min_max(ink.min * ppp, ink.max * ppp);
            assert!(
                covered.contains_rect(physical),
                "ppp {ppp}: the extent {covered:?} must contain the ink {physical:?} (extent {extent:?})"
            );
        });
        output.drop_without_applying_deltas();
    }
}

/// The lock's glyph is painted at the top-left of the cursor's own cell, which
/// is where its extent is measured from, whatever the extent reaches past: at
/// column 0 no clamped rectangle shifts it.
#[test]
fn the_lock_is_painted_at_the_cursors_own_cell_in_column_zero() {
    let (harness, _) = prompt_pane(EchoState::EchoOff);
    let (cell_w, cell_h) = harness.cell_size_f32();
    let terminal = harness.cache.pointer_report_inputs.terminal_rect.min;
    let lock = lock_of(&harness).expect("the lock was painted");
    assert_eq!(
        lock.min,
        egui::pos2(terminal.x, 3.0_f32.mul_add(cell_h, terminal.y)),
        "cell width {cell_w}"
    );
}

/// On a double-width row the cursor's cell starts at twice the column's x; the
/// lock is painted there, not at the unscaled column.
#[test]
fn the_lock_is_painted_at_the_scaled_origin_on_a_double_width_row() {
    let mut harness = ShowHarness::new();
    harness.echo = EchoState::EchoOff;
    let snap = harness.feed(b"\x1b[2;1H\x1b#6\x1b[2;4H");
    harness.show_frame(&snap, Vec::new());
    let (cell_w, cell_h) = harness.cell_size_f32();
    let terminal = harness.cache.pointer_report_inputs.terminal_rect.min;
    let lock = lock_of(&harness).expect("the lock was painted");
    assert_eq!(
        lock.min,
        egui::pos2((3.0 * cell_w).mul_add(2.0, terminal.x), terminal.y + cell_h)
    );
}
