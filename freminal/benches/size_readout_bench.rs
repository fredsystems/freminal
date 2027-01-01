// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What does the size readout cost per frame?
//!
//! While the window is being resized, every frame draws the terminal's new
//! size in the middle of it, and the readout then lingers and fades. The group
//! draws the real readout through
//! `freminal::gui::size_readout_bench::SizeReadoutFixture`, alone on a
//! 1280 x 800 pt screen at 1.0 pixels per point, in the Modern style. One
//! timed iteration is one frame: the egui pass, then tessellation.
//!
//! * `empty`: the same frame without the readout. Subtract it from the others
//!   to get what the readout itself costs.
//! * `dragging`: a size that changes on every frame, so its text is laid out
//!   anew each time.
//! * `steady`: one size, opaque: the frames drawn while the readout lingers.
//! * `fading`: one size at an opacity that changes on every frame.

use std::hint::black_box;
use std::time::Duration;

use criterion::{Criterion, criterion_group, criterion_main};
use freminal::gui::size_readout_bench::SizeReadoutFixture;
use freminal_common::gui_theme::StyleProfile;

fn configure() -> Criterion {
    Criterion::default()
        .sample_size(100)
        .warm_up_time(Duration::from_millis(500))
        .measurement_time(Duration::from_secs(3))
}

fn bench_size_readout(c: &mut Criterion) {
    const SIZE: (usize, usize) = (124, 31);
    const OPACITIES: [f32; 8] = [0.9, 0.8, 0.7, 0.6, 0.5, 0.4, 0.3, 0.2];

    let mut group = c.benchmark_group("size_readout");
    let fixture = SizeReadoutFixture::new(StyleProfile::Modern);
    // The first frames rasterize every digit, outside the timing.
    for cols in 100..200 {
        black_box(fixture.frame(Some(((cols, 31), 1.0))));
    }

    group.bench_function("empty", |b| b.iter(|| black_box(fixture.frame(None))));

    let mut cols = 100;
    group.bench_function("dragging", |b| {
        b.iter(|| {
            cols = if cols == 199 { 100 } else { cols + 1 };
            black_box(fixture.frame(Some(((cols, 31), 1.0))))
        });
    });

    group.bench_function("steady", |b| {
        b.iter(|| black_box(fixture.frame(Some((SIZE, 1.0)))));
    });

    let mut opacities = OPACITIES.iter().cycle();
    group.bench_function("fading", |b| {
        b.iter(|| {
            let opacity = opacities.next().copied().unwrap_or(1.0);
            black_box(fixture.frame(Some((SIZE, opacity))))
        });
    });

    group.finish();
}

criterion_group!(
    name = benches;
    config = configure();
    targets = bench_size_readout,
);
criterion_main!(benches);
