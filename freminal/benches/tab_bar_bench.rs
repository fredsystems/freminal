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
//! * `long_titles/8`: eight tabs with 200-character titles, which every tab
//!   has to truncate; no input.
//! * `mid_drag/8`: eight tabs and a drag in progress. Setup, outside the
//!   timing, presses on the first tab and moves past the drag threshold; each
//!   timed iteration is one frame in which the pointer moves a few points,
//!   alternating between two positions so the drag stays live.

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

    let (mut long, ctx) = warmed(8, long_title);
    group.bench_function("long_titles/8", |b| {
        b.iter(|| black_box(long.frame(&ctx, Vec::new())));
    });

    // Press on the first tab and move past the drag threshold. Each timed
    // frame then moves the pointer a few points, one way and back, so the
    // drag stays live and the floating tab changes position.
    let (mut dragged, ctx) = warmed(8, short_title);
    let y = dragged.bar_middle();
    let press_x = 40.0;
    dragged.frame(&ctx, vec![pointer_moved(press_x, y)]);
    dragged.frame(&ctx, vec![pointer_pressed(press_x, y)]);
    dragged.frame(&ctx, vec![pointer_moved(press_x + 30.0, y)]);
    assert!(dragged.is_dragging(), "the setup must leave a drag live");
    let mut nudge = false;
    group.bench_function("mid_drag/8", |b| {
        b.iter(|| {
            nudge = !nudge;
            let x = if nudge {
                press_x + 50.0
            } else {
                press_x + 30.0
            };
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
