// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What does the real tab bar cost per frame?
//!
//! `show_tab_bar` runs on every drawn frame whenever the bar is shown. It
//! plans the strip, measures tabs in hidden sizing passes, lays every tab out,
//! and draws the overflow menu button and the "+" button; mid-drag it also
//! draws the floating tab and slides its neighbours. The synthetic tab strip
//! in `chrome_cost_bench` and `render_loop_bench` is a row of buttons and
//! cannot answer what any of that costs.
//!
//! The group is built on `freminal::gui::tab_bar_bench::TabBarFixture`: a
//! real `PerWindowState` of PTY-less tabs and the real `show_tab_bar` inside
//! a top panel, as `App::update` builds it. The bar's action is dropped.
//!
//! One timed iteration is one frame the way the window's frame path runs it:
//! `ctx.run_ui` with the bar in it, then `ctx.tessellate` of the shapes. That
//! is the construct and the tessellate rows of `chrome_cost_bench` taken
//! together, because a tab bar's tessellation grows with the tabs it draws.
//! The context is warmed outside the timed region, so the first-frame font
//! work is not measured. The screen is 1280 pt wide at 1.0 pixels per point.
//!
//! * `few_tabs/4`: four tabs with short titles; no input.
//! * `overflow/40`: forty tabs, far more than the strip holds, so the bar
//!   shows a window of them and the overflow button; no input.
//! * `groups/12`: twelve tabs in three groups (tabs 1-3, 5-7 and 9-10), the
//!   second collapsed, so the strip draws three chips, a collapsed chip with
//!   its summary and the colour line under the tabs of the other two; no
//!   input. The screen is the same width as `few_tabs/4`'s.
//! * `overflow_groups/40`: forty tabs in three groups (tabs 1-9, 12-24 and
//!   30-37), the last collapsed, far more than the strip holds, so the bar
//!   shows a window of chips and tabs and the overflow button; the menu is
//!   closed, as in `overflow/40`; no input.
//! * `long_titles/8`: eight tabs with 200-character titles, which every tab
//!   has to truncate; no input.
//! * `mid_drag/8`: eight tabs and a drag in progress. Setup, outside the
//!   timing, presses on the first tab and moves past the drag threshold; each
//!   timed iteration is one frame in which the pointer moves one slot pitch,
//!   alternating between two positions in neighbouring slots. The floating
//!   tab's centre crosses a slot boundary on every frame, so the insertion gap
//!   changes slot each time and a neighbour slides into it.

use std::hint::black_box;
use std::time::Duration;

use criterion::{Criterion, criterion_group, criterion_main};
use freminal::gui::tab_bar_bench::{TabBarFixture, pointer_moved, pointer_pressed};

/// Width of the screen, in logical points.
const WIDTH: f32 = 1280.0;

/// Frames run before timing, so egui's first-frame work and the strip's
/// settling are outside the timed region.
const WARM_FRAMES: usize = 4;

fn configure() -> Criterion {
    Criterion::default()
        .sample_size(50)
        .warm_up_time(Duration::from_millis(300))
        .measurement_time(Duration::from_secs(2))
        .with_plots()
}

/// A fixture of `tab_count` tabs on the bench screen, plus a context warmed
/// with it.
fn warmed(tab_count: usize, title: impl Fn(usize) -> String) -> (TabBarFixture, egui::Context) {
    let Some(mut fixture) = TabBarFixture::new(tab_count, title, WIDTH) else {
        panic!("the {tab_count} tab window must build");
    };
    let ctx = egui::Context::default();
    for _ in 0..WARM_FRAMES {
        fixture.frame(&ctx, Vec::new());
    }
    (fixture, ctx)
}

/// [`warmed`] with the tabs of each range of `runs` in a group of their own,
/// the run `collapsed` names collapsed.
fn warmed_grouped(
    tab_count: usize,
    runs: &[std::ops::Range<usize>],
    collapsed: Option<usize>,
) -> (TabBarFixture, egui::Context) {
    let Some(fixture) = TabBarFixture::new(tab_count, short_title, WIDTH) else {
        panic!("the {tab_count} tab window must build");
    };
    let Some(mut fixture) = fixture.with_groups(runs, collapsed) else {
        panic!("the groups {runs:?} must build");
    };
    let ctx = egui::Context::default();
    for _ in 0..WARM_FRAMES {
        fixture.frame(&ctx, Vec::new());
    }
    (fixture, ctx)
}

fn short_title(index: usize) -> String {
    format!("tab {index}")
}

/// A title of exactly 200 characters, with no place to break it.
fn long_title(index: usize) -> String {
    format!("{index}{}", "/home/user/projects/".repeat(10))
        .chars()
        .take(200)
        .collect()
}

fn bench_tab_bar(c: &mut Criterion) {
    let mut group = c.benchmark_group("tab_bar");

    let (mut few, ctx) = warmed(4, short_title);
    group.bench_function("few_tabs/4", |b| {
        b.iter(|| black_box(few.frame(&ctx, Vec::new())));
    });

    let (mut many, ctx) = warmed(40, short_title);
    group.bench_function("overflow/40", |b| {
        b.iter(|| black_box(many.frame(&ctx, Vec::new())));
    });

    let (mut grouped, ctx) = warmed_grouped(12, &[1..4, 5..8, 9..11], Some(1));
    group.bench_function("groups/12", |b| {
        b.iter(|| black_box(grouped.frame(&ctx, Vec::new())));
    });

    let (mut grouped_many, ctx) = warmed_grouped(40, &[1..10, 12..25, 30..38], Some(2));
    group.bench_function("overflow_groups/40", |b| {
        b.iter(|| black_box(grouped_many.frame(&ctx, Vec::new())));
    });

    let (mut long, ctx) = warmed(8, long_title);
    group.bench_function("long_titles/8", |b| {
        b.iter(|| black_box(long.frame(&ctx, Vec::new())));
    });

    // Press on the first tab and move past the drag threshold. Each timed
    // frame then moves the pointer one slot pitch, one way and back, so the
    // drag stays live and the insertion gap changes slot on every frame.
    let (mut dragged, ctx) = warmed(8, short_title);
    let y = dragged.bar_middle();
    let press_x = 40.0;
    dragged.frame(&ctx, vec![pointer_moved(press_x, y)]);
    dragged.frame(&ctx, vec![pointer_pressed(press_x, y)]);
    dragged.frame(&ctx, vec![pointer_moved(press_x + 30.0, y)]);
    assert!(dragged.is_dragging(), "the setup must leave a drag live");
    // The two positions are a slot pitch apart, taken from the drag itself.
    let near_x = press_x + 30.0;
    let Some(pitch) = dragged.drag_slot_pitch() else {
        panic!("the drag is live, so it has a slot pitch");
    };
    let far_x = near_x + pitch;
    dragged.frame(&ctx, vec![pointer_moved(near_x, y)]);
    let near_gap = dragged.drag_gap_slot();
    dragged.frame(&ctx, vec![pointer_moved(far_x, y)]);
    let far_gap = dragged.drag_gap_slot();
    assert!(
        near_gap.is_some() && far_gap.is_some() && near_gap != far_gap,
        "the two positions must put the gap in different slots: {near_gap:?}, {far_gap:?}"
    );
    dragged.frame(&ctx, vec![pointer_moved(near_x, y)]);
    assert_eq!(dragged.drag_gap_slot(), near_gap, "and the gap comes back");
    let mut nudge = false;
    group.bench_function("mid_drag/8", |b| {
        b.iter(|| {
            nudge = !nudge;
            let x = if nudge { far_x } else { near_x };
            black_box(dragged.frame(&ctx, vec![pointer_moved(x, y)]))
        });
    });

    group.finish();
}

criterion_group!(
    name = benches;
    config = configure();
    targets = bench_tab_bar,
);
criterion_main!(benches);
