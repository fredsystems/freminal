// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The title bar of each pane of a split tab: what it says, and which of a
//! window's bars differ from the ones it drew last frame.
//!
//! # Damage
//!
//! Classification: **bounded, with both extents known when the damage is
//! decided**. A bar that changes can only change pixels inside its rectangle
//! of the last frame and its rectangle of this one, and [`PaneTitleBars`]
//! holds both. It is therefore reported as pane damage. It is not a
//! [`ChromeDamage`](freminal_windowing::ChromeDamage) signal, which can only
//! say that the chrome changed and so presents the whole window.
//!
//! The record holds each bar's pane, rectangle and text, the text as it came
//! and as it is shown, and nothing else.
//! Most of what else changes how a bar looks presents the whole window:
//!
//! * which pane is focused (`active_pane_changed` forces the frame's damage to
//!   full);
//! * the theme and chrome style (the `style_changed` chrome signal);
//! * the display scale (`ppp_changed`);
//! * broadcast input (`broadcast_state_changed`);
//! * the window's focus (`focus_changed`).
//!
//! The chrome font family is not among them. A new family, previewed or
//! applied, redraws the chrome's text in the new face without a signal of its
//! own, as it does for the menu bar and the tab labels, so a bar whose
//! rectangle and text stay the same is presented when something else next
//! damages it.

use freminal_common::geometry::Rect;

use super::geometry_interop;
use super::pane_grid::{PaneBorders, PaneGridMetrics, pane_rects};
use super::panes::PaneId;
use super::program_status_badge::sanitize_for_display;
use super::tabs::Tab;

/// The title a pane has until a program or a layout gives it one, and what a
/// bar says when there is nothing better to say.
const UNNAMED_TITLE: &str = "Terminal";

/// `title`, if it names its pane: it is neither empty nor [`UNNAMED_TITLE`].
///
/// A title of nothing but blanks is not empty: a program chose it, and it is
/// shown as it is.
fn own_title(title: &str) -> Option<&str> {
    (!title.is_empty() && title != UNNAMED_TITLE).then_some(title)
}

/// The text of a pane's title bar: the pane's [`own_title`], or else the name
/// of the folder `cwd`, or else [`UNNAMED_TITLE`].
///
/// `cwd` is not looked at for a pane its title names.
fn bar_text<'a>(title: &'a str, cwd: Option<&'a str>) -> &'a str {
    own_title(title).unwrap_or_else(|| cwd.and_then(folder_name).unwrap_or(UNNAMED_TITLE))
}

/// The last component of the absolute path `path`, or the path itself when it
/// names a root. `None` for an empty path.
///
/// A path that starts with `/` is separated by `/` alone, because a backslash
/// is an ordinary character of a file name there. Any other path is a Windows
/// drive path, which either character separates.
fn folder_name(path: &str) -> Option<&str> {
    if path.is_empty() {
        return None;
    }
    let separators: &[char] = if path.starts_with('/') {
        &['/']
    } else {
        &['/', '\\']
    };
    let trimmed = path.trim_end_matches(separators);
    if trimmed.is_empty() {
        // Nothing but separators: the root, shown as one of them.
        return path.get(..1);
    }
    if trimmed.ends_with(':') && !trimmed.contains(separators) {
        // A drive's root.
        return Some(path);
    }
    trimmed.rsplit(separators).next()
}

/// One title bar as a frame draws it.
#[derive(Debug)]
struct DrawnBar {
    /// The pane the bar belongs to.
    pane: PaneId,
    /// Where the bar is, in logical points.
    rect: egui::Rect,
    /// What it says, as the pane gave it: what the next frame's is compared
    /// with.
    text: String,
    /// What is painted: [`Self::text`] without its control and formatting
    /// characters, which a program in the pane can put in its title. Made when
    /// the text changes, not on every frame.
    shown: String,
}

/// The title bars one window drew, and the rectangles that changed with them
/// in the last [`Self::refresh`].
#[derive(Debug, Default)]
pub(super) struct PaneTitleBars {
    /// This frame's bars, in layout order.
    drawn: Vec<DrawnBar>,
    /// Where this frame's pixels differ from the last frame's, in logical
    /// points.
    damaged: Vec<egui::Rect>,
}

impl PaneTitleBars {
    /// Record the bars `tab` shows this frame, and work out which rectangles
    /// differ from the last frame's: the old and the new rectangle of a bar
    /// that moved or says something else, the old one of a bar that went
    /// away and the new one of a bar that appeared.
    ///
    /// Call once per frame, with the layout and metrics the panes are drawn
    /// from. A frame in which no bar changed allocates nothing.
    pub(super) fn refresh(
        &mut self,
        tab: &Tab,
        pane_layout: &[(PaneId, egui::Rect)],
        central_rect: Rect,
        borders: PaneBorders,
        metrics: &PaneGridMetrics,
    ) {
        self.damaged.clear();
        let mut kept = 0;
        for &(pane_id, pane_rect) in pane_layout {
            let rects = pane_rects(
                geometry_interop::rect_from_egui(pane_rect),
                central_rect,
                borders,
                metrics,
            );
            let Some(bar) = rects.title_bar else {
                continue;
            };
            // A pane closed after the layout was taken is not drawn.
            let Some(pane) = tab.pane_tree.find(pane_id) else {
                continue;
            };
            // The folder is in the snapshot, which is loaded only for a
            // pane that needs it.
            let snapshot = own_title(&pane.title)
                .is_none()
                .then(|| pane.arc_swap.load());
            let cwd = snapshot
                .as_ref()
                .and_then(|snapshot| snapshot.cwd.as_deref());
            self.record(
                kept,
                pane_id,
                geometry_interop::rect_to_egui(bar),
                bar_text(&pane.title, cwd),
            );
            kept += 1;
        }
        self.damaged
            .extend(self.drawn.drain(kept..).map(|gone| gone.rect));
    }

    /// The rectangles, in logical points, whose pixels the last
    /// [`Self::refresh`] found to have changed.
    pub(super) fn damaged(&self) -> &[egui::Rect] {
        &self.damaged
    }

    /// The bars of this frame, in layout order: each one's pane, where it is,
    /// and the text to paint on it.
    pub(super) fn bars(&self) -> impl Iterator<Item = (PaneId, egui::Rect, &str)> {
        self.drawn
            .iter()
            .map(|bar| (bar.pane, bar.rect, bar.shown.as_str()))
    }

    /// Where the bar of `pane` is this frame, or `None` when it has none.
    pub(super) fn rect_of(&self, pane: PaneId) -> Option<egui::Rect> {
        self.drawn
            .iter()
            .find(|bar| bar.pane == pane)
            .map(|bar| bar.rect)
    }

    /// Make the bar of `pane` the one at `index`, with `rect` and `text`,
    /// noting what that changes. The bars before `index` are this frame's;
    /// those from `index` on are still the last frame's.
    fn record(&mut self, index: usize, pane: PaneId, rect: egui::Rect, text: &str) {
        // While the layout holds, the pane's bar is already at `index`.
        if self.drawn.get(index).is_none_or(|bar| bar.pane != pane) {
            let Some(offset) = self
                .drawn
                .iter()
                .skip(index)
                .position(|bar| bar.pane == pane)
            else {
                self.drawn.insert(
                    index,
                    DrawnBar {
                        pane,
                        rect,
                        text: text.to_owned(),
                        shown: sanitize_for_display(text),
                    },
                );
                self.damaged.push(rect);
                return;
            };
            self.drawn.swap(index, index + offset);
        }
        let Some(bar) = self.drawn.get_mut(index) else {
            return;
        };
        if bar.rect == rect && bar.text == text {
            return;
        }
        if bar.rect != rect {
            self.damaged.push(bar.rect);
            bar.rect = rect;
        }
        self.damaged.push(rect);
        if bar.text != text {
            bar.text.clear();
            bar.text.push_str(text);
            bar.shown.clear();
            bar.shown.push_str(&sanitize_for_display(text));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use freminal_common::config::PaneTitleBar;
    use freminal_terminal_emulator::snapshot::TerminalSnapshot;

    use super::{PaneTitleBars, bar_text};
    use crate::gui::app_impl::window_bench::detached_pane;
    use crate::gui::geometry_interop;
    use crate::gui::pane_grid::{PaneGridMetrics, tab_pane_layout};
    use crate::gui::panes::{PaneId, PaneIdGenerator, SplitDirection};
    use crate::gui::tabs::{Tab, TabId};

    #[test]
    fn the_bar_says_the_title_else_the_folder_else_that_it_is_a_terminal() {
        let cases: [(&str, Option<&str>, &str); 19] = [
            ("vim", Some("/home/u/src"), "vim"),
            ("vim", None, "vim"),
            ("", Some("/home/u/src"), "src"),
            ("Terminal", Some("/home/u/src"), "src"),
            // Only that exact word stands for "no title".
            ("terminal", Some("/home/u/src"), "terminal"),
            ("Terminal 2", Some("/home/u/src"), "Terminal 2"),
            ("  ", Some("/home/u/src"), "  "),
            ("", None, "Terminal"),
            ("Terminal", None, "Terminal"),
            ("", Some(""), "Terminal"),
            ("", Some("/"), "/"),
            ("", Some("//"), "/"),
            ("", Some("/home/u/src/"), "src"),
            ("", Some("/home/u/café"), "café"),
            // A backslash is part of a name under `/`.
            ("", Some("/tmp/a\\b"), "a\\b"),
            ("", Some("C:/Users/fred"), "fred"),
            ("", Some("C:\\Users\\fred\\"), "fred"),
            ("", Some("C:\\"), "C:\\"),
            ("", Some("C:/"), "C:/"),
        ];
        for (title, cwd, expected) in cases {
            assert_eq!(bar_text(title, cwd), expected, "{title:?} in {cwd:?}");
        }
    }

    /// The central area the panes are laid out in.
    fn central() -> egui::Rect {
        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(800.0, 600.0))
    }

    fn rect(min: (f32, f32), max: (f32, f32)) -> egui::Rect {
        egui::Rect::from_min_max(egui::pos2(min.0, min.1), egui::pos2(max.0, max.1))
    }

    /// The bars of two panes side by side in [`central`], with 20 point rows:
    /// the border is 1 point wide, so each pane gives half a point to it.
    fn left_bar() -> egui::Rect {
        rect((0.0, 0.0), (399.5, 20.0))
    }

    fn right_bar() -> egui::Rect {
        rect((400.5, 0.0), (800.0, 20.0))
    }

    /// A tab of two panes side by side, titled `pane-<id>`, the left active.
    fn split_tab() -> (Tab, PaneId, PaneId) {
        let mut ids = PaneIdGenerator::new(0);
        let left = ids.next_id();
        let right = ids.next_id();
        let mut tab = Tab::new(TabId::first(), detached_pane(left).0);
        tab.pane_tree
            .split_with_id(left, SplitDirection::Horizontal, detached_pane(right).0)
            .expect("the split succeeds");
        (tab, left, right)
    }

    /// Refresh `bars` as a frame of `tab` in `area` would, and return the
    /// damage.
    fn refresh_in(
        bars: &mut PaneTitleBars,
        tab: &Tab,
        area: egui::Rect,
        setting: PaneTitleBar,
    ) -> Vec<egui::Rect> {
        let central_rect = geometry_interop::rect_from_egui(area);
        let layout = tab_pane_layout(tab, central_rect);
        let pane_layout: Vec<(PaneId, egui::Rect)> = layout
            .panes
            .iter()
            .map(|&(id, r)| (id, geometry_interop::rect_to_egui(r)))
            .collect();
        bars.refresh(
            tab,
            &pane_layout,
            central_rect,
            layout.borders,
            &PaneGridMetrics {
                logical_char_w: 10.0,
                logical_char_h: 20.0,
                gutter_inset_logical: 0.0,
                pane_title_bar: setting,
            },
        );
        bars.damaged().to_vec()
    }

    fn refresh(bars: &mut PaneTitleBars, tab: &Tab) -> Vec<egui::Rect> {
        refresh_in(bars, tab, central(), PaneTitleBar::Split)
    }

    fn set_title(tab: &mut Tab, id: PaneId, title: &str) {
        title.clone_into(&mut tab.pane_tree.find_mut(id).expect("the pane exists").title);
    }

    fn set_cwd(tab: &Tab, id: PaneId, cwd: &str) {
        let mut snapshot = TerminalSnapshot::empty();
        snapshot.cwd = Some(cwd.to_owned());
        tab.pane_tree
            .find(id)
            .expect("the pane exists")
            .arc_swap
            .store(Arc::new(snapshot));
    }

    fn texts(bars: &PaneTitleBars) -> Vec<&str> {
        bars.drawn.iter().map(|bar| bar.text.as_str()).collect()
    }

    /// A window that has drawn the bars of [`split_tab`] once.
    fn drawn() -> (PaneTitleBars, Tab, PaneId, PaneId) {
        let (tab, left, right) = split_tab();
        let mut bars = PaneTitleBars::default();
        assert_eq!(
            refresh(&mut bars, &tab),
            vec![left_bar(), right_bar()],
            "both bars appear"
        );
        (bars, tab, left, right)
    }

    #[test]
    fn a_frame_in_which_nothing_changed_damages_nothing() {
        let (mut bars, tab, ..) = drawn();
        for _ in 0..3 {
            assert_eq!(refresh(&mut bars, &tab), Vec::new());
        }
    }

    #[test]
    fn a_new_title_damages_its_bar_once_and_only_once() {
        let (mut bars, mut tab, _, right) = drawn();
        set_title(&mut tab, right, "htop");
        assert_eq!(refresh(&mut bars, &tab), vec![right_bar()]);
        assert_eq!(texts(&bars)[1], "htop");
        assert_eq!(refresh(&mut bars, &tab), Vec::new(), "the frame after");
    }

    #[test]
    fn a_new_folder_damages_only_a_bar_that_shows_the_folder() {
        let (mut bars, mut tab, left, right) = drawn();
        set_title(&mut tab, right, "Terminal");
        set_cwd(&tab, right, "/srv/one");
        assert_eq!(refresh(&mut bars, &tab), vec![right_bar()]);
        assert_eq!(texts(&bars)[1], "one");

        set_cwd(&tab, right, "/srv/two");
        set_cwd(&tab, left, "/srv/unseen");
        assert_eq!(refresh(&mut bars, &tab), vec![right_bar()]);
        assert_eq!(texts(&bars)[1], "two");
    }

    #[test]
    fn two_bars_changing_in_one_frame_are_both_damaged() {
        let (mut bars, mut tab, left, right) = drawn();
        set_title(&mut tab, left, "a");
        set_title(&mut tab, right, "b");
        assert_eq!(refresh(&mut bars, &tab), vec![left_bar(), right_bar()]);
    }

    #[test]
    fn a_moved_bar_damages_where_it_was_and_where_it_is() {
        let (mut bars, tab, ..) = drawn();
        // 600 wide: the panes meet at 300.
        let narrow = rect((0.0, 0.0), (600.0, 600.0));
        assert_eq!(
            refresh_in(&mut bars, &tab, narrow, PaneTitleBar::Split),
            vec![
                left_bar(),
                rect((0.0, 0.0), (299.5, 20.0)),
                right_bar(),
                rect((300.5, 0.0), (600.0, 20.0)),
            ]
        );
    }

    #[test]
    fn a_pane_that_closes_or_opens_damages_its_bar() {
        let (mut bars, mut tab, left, right) = drawn();
        let closed = tab
            .pane_tree
            .close(right)
            .expect("the pane closes")
            .closed_pane;
        // One pane has no border and so no bar: both bars go.
        assert_eq!(refresh(&mut bars, &tab), vec![left_bar(), right_bar()]);
        assert_eq!(texts(&bars), Vec::<&str>::new());

        tab.pane_tree
            .split_with_id(left, SplitDirection::Horizontal, closed)
            .expect("the split succeeds");
        assert_eq!(refresh(&mut bars, &tab), vec![left_bar(), right_bar()]);
    }

    #[test]
    fn a_pane_gone_from_the_middle_leaves_the_others_matched_to_their_own_bars() {
        let (mut tab, left, middle) = split_tab();
        let right = PaneIdGenerator::new(2).next_id();
        tab.pane_tree
            .split_with_id(middle, SplitDirection::Horizontal, detached_pane(right).0)
            .expect("the split succeeds");
        let mut bars = PaneTitleBars::default();
        let three = refresh(&mut bars, &tab);
        // 0 to 400, 400 to 600 and 600 to 800.
        assert_eq!(three[1], rect((400.5, 0.0), (599.5, 20.0)));
        assert_eq!(three[2], rect((600.5, 0.0), (800.0, 20.0)));

        tab.pane_tree.close(middle).expect("the pane closes");
        // The left pane stays, the right one grows over the middle one.
        assert_eq!(
            refresh(&mut bars, &tab),
            vec![three[2], right_bar(), three[1]]
        );
        assert_eq!(
            texts(&bars),
            vec![format!("pane-{left}"), format!("pane-{right}")]
        );
    }

    #[test]
    fn turning_the_bars_off_damages_every_bar_once() {
        let (mut bars, tab, ..) = drawn();
        assert_eq!(
            refresh_in(&mut bars, &tab, central(), PaneTitleBar::Never),
            vec![left_bar(), right_bar()]
        );
        assert_eq!(
            refresh_in(&mut bars, &tab, central(), PaneTitleBar::Never),
            Vec::new()
        );
    }

    #[test]
    fn zooming_a_pane_damages_every_bar_and_unzooming_brings_them_back() {
        let (mut bars, mut tab, left, _) = drawn();
        tab.zoomed_pane = Some(left);
        assert_eq!(refresh(&mut bars, &tab), vec![left_bar(), right_bar()]);
        assert_eq!(refresh(&mut bars, &tab), Vec::new());
        tab.zoomed_pane = None;
        assert_eq!(refresh(&mut bars, &tab), vec![left_bar(), right_bar()]);
    }

    fn shown(bars: &PaneTitleBars) -> Vec<&str> {
        bars.bars().map(|(_, _, text)| text).collect()
    }

    #[test]
    fn what_is_painted_has_no_control_or_formatting_characters() {
        let (mut bars, mut tab, left, right) = drawn();
        // An escape, a right-to-left override, a zero-width space, a newline.
        let title = "a\u{1b}[31mb\u{202e}c\u{200b}d\n";
        set_title(&mut tab, right, title);
        refresh(&mut bars, &tab);
        assert_eq!(
            shown(&bars),
            vec![format!("pane-{left}"), "a[31mbcd".to_owned()]
        );
        assert_eq!(texts(&bars)[1], title, "compared as the pane gave it");
        assert_eq!(refresh(&mut bars, &tab), Vec::new());

        set_title(&mut tab, right, "e\u{7}f");
        refresh(&mut bars, &tab);
        assert_eq!(shown(&bars)[1], "ef");
    }

    #[test]
    fn a_bar_that_appears_is_already_clear_of_control_characters() {
        let (mut tab, _, right) = split_tab();
        set_title(&mut tab, right, "x\u{1b}y");
        let mut bars = PaneTitleBars::default();
        refresh(&mut bars, &tab);
        assert_eq!(shown(&bars)[1], "xy");
    }

    #[test]
    fn a_bar_that_only_moves_is_not_cleaned_again() {
        let (mut bars, tab, ..) = drawn();
        "kept".clone_into(&mut bars.drawn[1].shown);
        let narrow = rect((0.0, 0.0), (600.0, 600.0));
        refresh_in(&mut bars, &tab, narrow, PaneTitleBar::Split);
        assert_eq!(shown(&bars)[1], "kept");
    }

    #[test]
    fn each_pane_finds_its_own_bar() {
        let (bars, _, left, right) = drawn();
        let drawn: Vec<_> = bars.bars().map(|(pane, rect, _)| (pane, rect)).collect();
        assert_eq!(drawn, vec![(left, left_bar()), (right, right_bar())]);
        assert_eq!(bars.rect_of(left), Some(left_bar()));
        assert_eq!(bars.rect_of(right), Some(right_bar()));
        assert_eq!(bars.rect_of(PaneIdGenerator::new(9).next_id()), None);
    }

    #[test]
    fn a_steady_frame_and_a_changed_title_keep_the_same_buffers() {
        let (mut bars, mut tab, _, right) = drawn();
        set_title(&mut tab, right, "a longer title than any that follows");
        refresh(&mut bars, &tab);
        let list = bars.drawn.as_ptr();
        let text = bars.drawn[1].text.as_ptr();

        set_title(&mut tab, right, "short");
        refresh(&mut bars, &tab);
        refresh(&mut bars, &tab);

        assert_eq!(bars.drawn.as_ptr(), list);
        assert_eq!(bars.drawn[1].text.as_ptr(), text);
        assert_eq!(texts(&bars)[1], "short");
    }
}
