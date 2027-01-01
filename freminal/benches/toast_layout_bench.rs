// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What does the toast layout cost per frame, and a push per toast?
//!
//! `ToastStack::show` lays the stack out with `layout_positioned` on every
//! frame a toast is on screen: it resolves each toast's anchor in the window
//! being drawn, groups the toasts that share an anchor, and lays each group
//! out. The text is already measured, so the call needs no font manager and
//! no GL context.
//!
//! The group is built on
//! `freminal::gui::toast_layout_bench::ToastLayoutFixture`: a stack of five
//! toasts (the stack's maximum) with their measured inputs, a 1280 x 800 pt
//! content rect at 1.0 pixels per point, and the dark visuals. One timed
//! iteration is one `layout_positioned` call for one window.
//!
//! * `every_window/5`: five toasts every window draws: two top-right, one
//!   window-centred and two pane-centred in a pane of this window.
//! * `mixed/5`: the same five, but the two pane-centred toasts belong to
//!   another window's pane and are left out here, so the call lays out three.
//!
//! The `toast_push` group times one push onto a full stack of five:
//!
//! * `distinct`: a toast unlike any on the stack, so the oldest is evicted.
//! * `repeated`: the same toast every time.

use std::hint::black_box;
use std::time::Duration;

use criterion::{Criterion, criterion_group, criterion_main};
use freminal::gui::toast_layout_bench::{
    ToastLayoutCase, ToastLayoutFixture, ToastPushCase, ToastPushFixture,
};
use freminal_windowing::WindowId;

fn configure() -> Criterion {
    Criterion::default()
        .sample_size(50)
        .warm_up_time(Duration::from_millis(300))
        .measurement_time(Duration::from_secs(2))
        .with_plots()
}

fn bench_toast_layout(c: &mut Criterion) {
    let mut group = c.benchmark_group("toast_layout");
    let this_window = WindowId::for_test(1);
    let other_window = WindowId::for_test(2);

    let every_window =
        ToastLayoutFixture::new(ToastLayoutCase::EveryWindow, this_window, other_window);
    group.bench_function("every_window/5", |b| {
        b.iter(|| black_box(every_window.run()));
    });

    let mixed = ToastLayoutFixture::new(ToastLayoutCase::Mixed, this_window, other_window);
    group.bench_function("mixed/5", |b| {
        b.iter(|| black_box(mixed.run()));
    });

    group.finish();
}

fn bench_toast_push(c: &mut Criterion) {
    let mut group = c.benchmark_group("toast_push");
    for (name, case) in [
        ("distinct", ToastPushCase::Distinct),
        ("repeated", ToastPushCase::Repeated),
    ] {
        let mut fixture = ToastPushFixture::new(case);
        group.bench_function(name, |b| b.iter(|| black_box(&mut fixture).run()));
    }
    group.finish();
}

criterion_group!(
    name = benches;
    config = configure();
    targets = bench_toast_layout, bench_toast_push,
);
criterion_main!(benches);
