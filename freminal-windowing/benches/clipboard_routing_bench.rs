// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Per-frame clipboard command routing benchmarks.
//!
//! `route_clipboard_commands` runs on the platform output of every drawn
//! frame, before egui-winit sees it, so its cost is paid on the steady-frame
//! path where there is nothing to route.
//!
//! - `empty`: no commands at all, the steady-frame case.
//! - `typical`: one `CopyText` among several non-clipboard commands.
//!
//! The command list is built in the batch setup and dropped by the harness
//! after the timed section (`iter_batched_ref`), so only the routing is timed.
//!
//! `ClipboardHost::dispatch` is deliberately not measured: the arboard backend
//! opens the real OS clipboard when it is constructed and the Wayland guest
//! needs a live display, so neither can run hermetically.

use std::hint::black_box;
use std::time::Duration;

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use freminal_windowing::clipboard_bench::route_clipboard_commands;

fn configure() -> Criterion {
    Criterion::default()
        .sample_size(50)
        .warm_up_time(Duration::from_millis(300))
        .measurement_time(Duration::from_secs(2))
        .with_plots()
}

fn open_url(url: &str) -> egui::OutputCommand {
    egui::OutputCommand::OpenUrl(egui::OpenUrl::same_tab(url))
}

fn bench_clipboard_routing(c: &mut Criterion) {
    let mut group = c.benchmark_group("clipboard_routing");

    group.bench_function("empty", |b| {
        b.iter_batched_ref(
            Vec::new,
            |commands| black_box(route_clipboard_commands(commands)),
            BatchSize::SmallInput,
        );
    });

    group.bench_function("typical", |b| {
        b.iter_batched_ref(
            || {
                vec![
                    open_url("https://example.com/a"),
                    open_url("https://example.com/b"),
                    egui::OutputCommand::CopyText("selected text".to_owned()),
                    open_url("https://example.com/c"),
                ]
            },
            |commands| black_box(route_clipboard_commands(commands)),
            BatchSize::SmallInput,
        );
    });

    group.finish();
}

criterion_group! {
    name = benches;
    config = configure();
    targets = bench_clipboard_routing
}
criterion_main!(benches);
