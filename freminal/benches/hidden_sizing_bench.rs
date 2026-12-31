// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What does keeping hidden tabs' panes at their real size cost?
//!
//! Every frame runs `HiddenSizing::frame`: it computes the grid each hidden
//! pane would have if its tab were shown now, compares that with the last set
//! it handed the scheduler, and polls the scheduler. A drag of the window
//! edge runs it with a changing size, then, once the size settles, reflows
//! each hidden pane once, a few at a time.
//!
//! The group is built on `WindowFixture`'s sibling,
//! `freminal::gui::window_bench::HiddenSizingFixture`: a real `TabManager`
//! of PTY-less panes and the real `HiddenSizing`, with an injected clock. The
//! PTY threads are replaced by storing a snapshot at the grid each dispatched
//! resize asks for.
//!
//! IDs are `<operation>/<tabs>x<panes per tab>`, except `active_grid`, whose
//! ID is the pane count of the single tab it lays out.
//!
//! * `steady/1x1`: one frame with nothing changed and no hidden pane, the
//!   fixed cost of the call.
//! * `steady/16x4`: the same frame with 60 hidden panes: the cost every frame
//!   pays whenever more than one tab is open.
//! * `follow_reflows/steady/16x4`: the per-frame reflow-anchor pass over the
//!   same 64 panes with nothing reflowed: one snapshot load and generation
//!   comparison per pane, hidden tabs included.
//! * `drag/16x4`: a whole drag (120 frames at different widths, the settle
//!   wait, then every hidden pane resized once and answered) over 60 hidden
//!   panes. The batch size is the machine's (half the cores, 1 to 8), so the
//!   number of frames the settle phase takes depends on the machine.
//! * `active_grid/4`: the active tab's grid computation for four panes,
//!   which the shared grid functions put in every frame's active pane loop.
//!
//! A second group, `pane_frame`, is built on
//! `freminal::gui::window_bench::WindowFixture`: one tab of four panes in a
//! 1200x800 window. IDs are `<case>/<pane count>`. The bench asserts what each
//! case decides before timing it.
//!
//! * `steady/4`: one frame's pane geometry and damage decisions (layout, each
//!   pane's content rectangle and grid, chrome staging, frame damage) with
//!   nothing changed. Nothing needs presenting.
//! * `inactive_title_change/4`: the same after the title of a pane that is not
//!   active changed. That pane's title bar, and nothing else, is presented.
//! * `long_titles_change/4`: the same after all four panes' titles changed,
//!   each between two titles of 4,096 bytes of printable ASCII. The active
//!   pane's title is the tab's, so the whole window is presented.
//! * `long_invisible_titles_change/4`: the same with titles made only of
//!   characters that are removed before display.
//! * `steady_blank_titles/4`: a frame with nothing changed where all four
//!   panes have such a title, so every bar shows its pane's folder.
//! * `steady_folders/4`: a frame with nothing changed where every pane is
//!   titled `Terminal`, so every bar shows its pane's folder.
//! * `steady_long_folders/4`: the same with folder names of 4,095 characters.
//! * `long_folder_change/4`: a frame after all four such folders changed.
//! * `long_folder_change_dearest/4`: the same with the dearest paths found.

use std::hint::black_box;
use std::time::Duration;

use criterion::{Criterion, criterion_group, criterion_main};
use freminal::gui::window_bench::{
    FolderPath, HiddenSizingFixture, HiddenSizingShape, LongTitle, WindowFixture, WindowShape,
};
use freminal_windowing::{DamageRect, FrameDamage};

fn configure() -> Criterion {
    Criterion::default()
        .sample_size(20)
        .warm_up_time(Duration::from_millis(300))
        .measurement_time(Duration::from_secs(2))
        .with_plots()
}

/// A fixture of `tabs` tabs of `panes_per_tab` panes, settled.
fn fixture(tabs: usize, panes_per_tab: usize) -> HiddenSizingFixture {
    let Some(fixture) = HiddenSizingFixture::new(HiddenSizingShape {
        tabs,
        panes_per_tab,
    }) else {
        panic!("the {tabs}x{panes_per_tab} window must build");
    };
    fixture
}

fn bench_hidden_sizing(c: &mut Criterion) {
    let mut group = c.benchmark_group("hidden_sizing");

    let mut single = fixture(1, 1);
    assert!(single.steady_frame().is_none());
    group.bench_function("steady/1x1", |b| {
        b.iter(|| black_box(single.steady_frame()));
    });

    let mut many = fixture(16, 4);
    assert!(many.steady_frame().is_none());
    group.bench_function("steady/16x4", |b| {
        b.iter(|| black_box(many.steady_frame()));
    });

    // The reflow-anchor pass every frame runs over every pane of every tab,
    // here with nothing reflowed: a snapshot load and one generation compare
    // per pane.
    group.bench_function("follow_reflows/steady/16x4", |b| {
        b.iter(|| black_box(many.follow_reflows_frame()));
    });

    // Each drag goes the other way from the last, so every iteration reflows
    // all 60 hidden panes; a drag that did no work would be reported as the
    // outcome below, and the assertion would stop the run.
    group.bench_function("drag/16x4", |b| {
        b.iter(|| {
            let Some(outcome) = many.drag() else {
                panic!("the resize queue must drain");
            };
            assert_eq!(outcome.resizes, 60, "one resize per hidden pane");
            black_box(outcome)
        });
    });

    let active = fixture(1, 4);
    assert!(active.active_grid_cells() > 0);
    group.bench_function("active_grid/4", |b| {
        b.iter(|| black_box(active.active_grid_cells()));
    });

    group.finish();
}

/// One tab of four panes in a 1200x800 window.
fn four_panes() -> WindowFixture {
    let Some(window) = WindowFixture::new(WindowShape {
        tabs: 1,
        panes_in_active_tab: 4,
        width: 1200.0,
        height: 800.0,
    }) else {
        panic!("the four-pane window must build");
    };
    window
}

fn bench_pane_frame(c: &mut Criterion) {
    let mut group = c.benchmark_group("pane_frame");

    let mut window = four_panes();

    assert!(matches!(window.decide_pane_frame(), FrameDamage::None));
    group.bench_function("steady/4", |b| {
        b.iter(|| black_box(window.decide_pane_frame()));
    });

    // The last of the four panes starts at 1050 points (the last pane is halved
    // at each split: 600, 300, 150, 150) and gives half a point to the border
    // on its left. Its bar is one 16 point row under the 30 point tab bar:
    // 1050.5..1200 by 30..46. Whole pixels and one of pad make 1049..1201 by
    // 29..47, which is 800 - 47 = 753 from the bottom.
    let bar = DamageRect {
        x: 1049,
        y: 753,
        width: 152,
        height: 18,
    };
    window.swap_inactive_pane_title();
    assert!(matches!(
        window.decide_pane_frame(),
        FrameDamage::Partial(rects) if rects == [bar]
    ));
    group.bench_function("inactive_title_change/4", |b| {
        b.iter(|| {
            window.swap_inactive_pane_title();
            black_box(window.decide_pane_frame())
        });
    });

    for (id, kind) in [
        ("long_titles_change/4", LongTitle::Printable),
        ("long_invisible_titles_change/4", LongTitle::Invisible),
    ] {
        let mut window = four_panes();
        window.give_long_titles(kind);
        let _ = window.decide_pane_frame();
        assert!(matches!(window.decide_pane_frame(), FrameDamage::None));
        window.swap_long_titles();
        assert!(matches!(window.decide_pane_frame(), FrameDamage::Full));
        group.bench_function(id, |b| {
            b.iter(|| {
                window.swap_long_titles();
                black_box(window.decide_pane_frame())
            });
        });
    }

    let mut window = four_panes();
    window.give_blank_titles_and_folders();
    let _ = window.decide_pane_frame();
    assert!(matches!(window.decide_pane_frame(), FrameDamage::None));
    group.bench_function("steady_blank_titles/4", |b| {
        b.iter(|| black_box(window.decide_pane_frame()));
    });

    for (id, kind) in [
        ("steady_folders/4", FolderPath::Short),
        ("steady_long_folders/4", FolderPath::Long),
    ] {
        let mut window = four_panes();
        window.give_folders(kind);
        let _ = window.decide_pane_frame();
        assert!(matches!(window.decide_pane_frame(), FrameDamage::None));
        group.bench_function(id, |b| {
            b.iter(|| black_box(window.decide_pane_frame()));
        });
    }

    for (id, kind) in [
        ("long_folder_change/4", FolderPath::Long),
        ("long_folder_change_dearest/4", FolderPath::Dearest),
    ] {
        let mut window = four_panes();
        window.give_folders(kind);
        let _ = window.decide_pane_frame();
        assert!(matches!(window.decide_pane_frame(), FrameDamage::None));
        window.swap_folders();
        assert!(matches!(
            window.decide_pane_frame(),
            FrameDamage::Partial(rects) if rects.len() == 4
        ));
        group.bench_function(id, |b| {
            b.iter(|| {
                window.swap_folders();
                black_box(window.decide_pane_frame())
            });
        });
    }

    group.finish();
}

criterion_group!(
    name = benches;
    config = configure();
    targets = bench_hidden_sizing, bench_pane_frame,
);
criterion_main!(benches);
