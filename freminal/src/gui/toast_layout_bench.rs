// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! A narrow, hidden seam that exists only so a benchmark can run
//! `ToastStack::layout_positioned`, the toast layout the frame runs through
//! `ToastStack::show` every frame a toast is on screen, and the push that puts
//! a toast on the stack.
//!
//! `ToastStack` and its layout types are private to the `toast` module, so a
//! benchmark cannot name them. [`ToastLayoutFixture`] builds a full stack of
//! toasts and their measured layout inputs from plain numbers, with no font
//! manager and no GL context, and [`ToastLayoutFixture::run`] is the one
//! layout call. [`ToastPushFixture`] holds a full stack and pushes onto it.
//!
//! The window ids are the caller's: `WindowId::for_test` exists only with the
//! windowing crate's `test-utils` feature, which a benchmark build enables and
//! a library build does not.
//!
//! Not part of the supported API: the module is `#[doc(hidden)]` and its
//! contents may change whenever a benchmark needs them to.

use freminal_windowing::WindowId;

use super::panes::PaneId;
use super::renderer::ToastTextMetrics;
use super::toast::{ToastAnim, ToastKind, ToastLayoutInput, ToastPlacement, ToastStack};

/// Width of the content rect, in logical points.
const CONTENT_WIDTH: f32 = 1280.0;
/// Height of the content rect, in logical points.
const CONTENT_HEIGHT: f32 = 800.0;

/// Which five-toast stack a [`ToastLayoutFixture`] lays out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastLayoutCase {
    /// Every toast is drawn by the window: a mix of top-right, window-centred
    /// and pane-centred placements.
    EveryWindow,
    /// The same five, but two of them belong to another window's pane and
    /// are left out of this window.
    Mixed,
}

/// One toast's kind, title and optional detail.
type ToastSpec = (ToastKind, &'static str, Option<&'static str>);

/// The five toast texts, shared by both cases.
const SPECS: [ToastSpec; 5] = [
    (
        ToastKind::Error,
        "Failed to spawn shell",
        Some("No such file or directory: /usr/bin/zsh"),
    ),
    (ToastKind::Warning, "Paste blocked", None),
    (ToastKind::Info, "Copied to clipboard", None),
    (
        ToastKind::Info,
        "Layout loaded",
        Some("dev-workspace: 3 tabs, 7 panes"),
    ),
    (ToastKind::Info, "Recording started", None),
];

/// The placement of toast `index` for `case`. Toasts 2 and 4 are the ones a
/// case may hand to another window.
const fn placement(
    case: ToastLayoutCase,
    index: usize,
    this_window: WindowId,
    other_window: WindowId,
) -> ToastPlacement {
    let pane = PaneId::first();
    match (case, index) {
        (_, 0 | 1) => ToastPlacement::TOP_RIGHT,
        (_, 3) => ToastPlacement::WINDOW_CENTERED,
        (ToastLayoutCase::Mixed, 2 | 4) => foreign_pane_toast(other_window, pane),
        _ => ToastPlacement::pane_centered(this_window, pane),
    }
}

/// A pane-centred placement that this window leaves out, because it belongs
/// to `other_window`'s pane. The only place the fixture depends on how a
/// toast is kept out of the other windows.
const fn foreign_pane_toast(other_window: WindowId, pane: PaneId) -> ToastPlacement {
    ToastPlacement::pane_centered_in_origin_window(other_window, pane)
}

/// A settled toast's measured layout input, from plain numbers.
fn measured_input(id: u64, kind: ToastKind, title: &str, detail: Option<&str>) -> ToastLayoutInput {
    let label_text = format!("Info: {title}");
    ToastLayoutInput {
        id,
        kind,
        icon_glyph: kind.icon(),
        label_text,
        label_size_px: 16.0,
        label: ToastTextMetrics {
            width: 180.0,
            height: 20.0,
            ascent: 15.0,
        },
        detail_lines: detail.map(str::to_owned).into_iter().collect(),
        detail_size_px: 13.0,
        detail: ToastTextMetrics {
            width: if detail.is_some() { 240.0 } else { 0.0 },
            height: if detail.is_some() { 16.0 } else { 0.0 },
            ascent: 12.0,
        },
        icon_size_px: 16.0,
        icon: ToastTextMetrics {
            width: 16.0,
            height: 16.0,
            ascent: 12.0,
        },
        close_size_px: 16.0,
        close: ToastTextMetrics {
            width: 16.0,
            height: 16.0,
            ascent: 12.0,
        },
        anim: ToastAnim {
            opacity: 1.0,
            slide_x: 0.0,
            scale: 1.0,
        },
        buttons: Vec::new(),
    }
}

/// A full toast stack and its measured inputs, built once and laid out
/// repeatedly.
pub struct ToastLayoutFixture {
    stack: ToastStack,
    inputs: Vec<ToastLayoutInput>,
    this_window: WindowId,
    content_rect: egui::Rect,
    pane_rect: egui::Rect,
    visuals: egui::Visuals,
}

impl ToastLayoutFixture {
    /// Build the stack of `case`, drawn in `this_window`; `other_window` is
    /// the window the foreign toasts of [`ToastLayoutCase::Mixed`] belong to.
    #[must_use]
    pub fn new(case: ToastLayoutCase, this_window: WindowId, other_window: WindowId) -> Self {
        let mut stack = ToastStack::default();
        for (index, (kind, title, detail)) in SPECS.iter().enumerate() {
            stack.push_positioned(
                *kind,
                *title,
                detail.map(str::to_owned),
                placement(case, index, this_window, other_window),
            );
        }
        let inputs = SPECS
            .iter()
            .zip(0_u64..)
            .map(|((kind, title, detail), id)| measured_input(id, *kind, title, *detail))
            .collect();
        Self {
            stack,
            inputs,
            this_window,
            content_rect: egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(CONTENT_WIDTH, CONTENT_HEIGHT),
            ),
            pane_rect: egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(CONTENT_WIDTH / 2.0, CONTENT_HEIGHT),
            ),
            visuals: egui::Visuals::dark(),
        }
    }

    /// Lay the stack out for this window at 1.0 pixels per point and return
    /// how many toasts it drew, so the call cannot be optimised away.
    #[must_use]
    pub fn run(&self) -> usize {
        let pane_rect = self.pane_rect;
        self.stack
            .layout_positioned(
                &self.inputs,
                self.this_window,
                self.content_rect,
                &|pane| (pane == PaneId::first()).then_some(pane_rect),
                &self.visuals,
                1.0,
            )
            .len()
    }
}

/// What a [`ToastPushFixture`] pushes each time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastPushCase {
    /// A toast that says something no toast on the stack says.
    Distinct,
    /// The same toast every time.
    Repeated,
}

/// More titles than the stack holds, so that cycling through them always
/// pushes one that is no longer on the stack. They differ only at the end,
/// which is the longest comparison two of them can cost.
const PUSH_TITLES: [&str; 8] = [
    "An application said 1",
    "An application said 2",
    "An application said 3",
    "An application said 4",
    "An application said 5",
    "An application said 6",
    "An application said 7",
    "An application said 8",
];

/// A full toast stack that one toast after another is pushed onto.
pub struct ToastPushFixture {
    stack: ToastStack,
    case: ToastPushCase,
    titles: std::iter::Cycle<std::slice::Iter<'static, &'static str>>,
}

impl ToastPushFixture {
    /// Fill the stack with distinct toasts, ready to push what `case` says.
    #[must_use]
    pub fn new(case: ToastPushCase) -> Self {
        let mut fixture = Self {
            stack: ToastStack::default(),
            case: ToastPushCase::Distinct,
            titles: PUSH_TITLES.iter().cycle(),
        };
        for _ in &SPECS {
            fixture.run();
        }
        fixture.case = case;
        fixture
    }

    /// Push one toast.
    pub fn run(&mut self) {
        let title = match self.case {
            ToastPushCase::Distinct => self.titles.next().copied().unwrap_or_default(),
            ToastPushCase::Repeated => PUSH_TITLES[0],
        };
        self.stack.push_positioned(
            ToastKind::Info,
            title,
            Some("An application copied 11 bytes to the clipboard.".to_owned()),
            ToastPlacement::WINDOW_CENTERED,
        );
    }
}

#[cfg(test)]
mod tests {
    //! The two cases of each fixture must differ, in what this window draws or
    //! in what a push does to the stack, or the benchmark would time the same
    //! work twice.
    use super::*;

    fn drawn(case: ToastLayoutCase) -> usize {
        ToastLayoutFixture::new(case, WindowId::for_test(1), WindowId::for_test(2)).run()
    }

    #[test]
    fn every_window_draws_all_five_and_mixed_leaves_two_out() {
        assert_eq!(drawn(ToastLayoutCase::EveryWindow), 5);
        assert_eq!(drawn(ToastLayoutCase::Mixed), 3);
    }

    /// Enough pushes for the titles to come round again.
    const PUSHES: usize = PUSH_TITLES.len() * 2;

    #[test]
    fn a_distinct_push_adds_an_absent_title_and_evicts_the_oldest() {
        let mut fixture = ToastPushFixture::new(ToastPushCase::Distinct);
        for push in 0..PUSHES {
            let before = fixture.stack.titles();
            assert_eq!(before.len(), 5, "full before push {push}");

            fixture.run();

            let after = fixture.stack.titles();
            let (pushed, kept) = after.split_last().unwrap();
            assert!(!before.contains(pushed), "{pushed} was on the stack");
            assert_eq!(kept, &before[1..], "only the oldest made way");
        }
    }

    #[test]
    fn a_repeated_push_refreshes_a_toast_and_keeps_all_five() {
        let mut fixture = ToastPushFixture::new(ToastPushCase::Repeated);
        let mut all = fixture.stack.titles();
        all.sort();
        assert_eq!(all.len(), 5);

        // One push proves nothing: the toast it repeats is the oldest, so
        // evicting that and adding it again would leave the same titles.
        for push in 0..PUSHES {
            fixture.run();

            let mut after = fixture.stack.titles();
            assert!(all.contains(after.last().unwrap()), "it was showing");
            after.sort();
            assert_eq!(after, all, "push {push} added or evicted a toast");
        }
    }
}
