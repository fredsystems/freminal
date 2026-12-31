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
//! decided**. A bar that stays and says or covers something else can only
//! change pixels inside its rectangle of the last frame and its rectangle of
//! this one, and [`PaneTitleBars`] holds both.
//!
//! A bar that appears or goes also moves its pane's content by a row, while the
//! pane's own rectangle and its snapshot may stay as they were, so nothing
//! else would present the content. The whole pane is damaged then. A bar that
//! goes with its pane, which the frame's layout no longer has, damages where
//! it was.
//!
//! All of this is reported as pane damage. It is not a
//! [`ChromeDamage`](freminal_windowing::ChromeDamage) signal, which can only
//! say that the chrome changed and so presents the whole window.
//!
//! The record holds each bar's pane and rectangle, the title as the pane gave
//! it and whether that names the pane, the folder's name and what of its path
//! it was found from, and as much of the title or the name as fits.
//! Everything else that changes how a bar looks presents the whole window:
//!
//! * which pane is focused (`active_pane_changed` forces the frame's damage to
//!   full);
//! * the theme, the chrome style and the user's font (the `style_changed`
//!   chrome signal);
//! * the display scale (`ppp_changed`);
//! * broadcast input (`broadcast_state_changed`);
//! * the window's focus (`focus_changed`).

use std::sync::Arc;

use arc_swap::Guard;
use freminal_common::geometry::Rect;
use freminal_terminal_emulator::snapshot::TerminalSnapshot;

use super::chrome_paint::pane_title_bar::{ELLIPSIS, most_characters};
use super::geometry_interop;
use super::pane_grid::{PaneBorders, PaneGridMetrics, pane_rects};
use super::panes::PaneId;
use super::program_status_badge::is_removed;
use super::tabs::Tab;

/// The title a pane has until a program or a layout gives it one, and what a
/// bar says when there is nothing better to say.
const UNNAMED_TITLE: &str = "Terminal";

/// How many characters of a title are looked at for each one its bar can show.
///
/// A program can make its title of characters that are never shown, and can
/// change it every frame, so what is looked at is bounded as well as what is
/// kept. The bar keeps up to five characters for each text size's width of
/// room, so two lets ten be looked at in that width. The densest ordinary text
/// is a run of subdivision flags, each seven characters and about one text size
/// wide, so a bar full of them is not cut; one looked at for each kept would
/// cut it.
const EXAMINED_PER_CHARACTER: usize = 2;

/// How much of the end of a folder's path its name is looked for in. The path
/// comes from the program and can be close to a megabyte, so no more of it than
/// this is compared, kept or searched. No file system names a folder with more
/// bytes than this.
const FOLDER_SEARCH_BYTES: usize = 4096;

/// `title`, unless it is [`UNNAMED_TITLE`].
///
/// Whether what is left names its pane is for [`clean_into`] to find, from as
/// much of it as the bar reads. A title it finds nothing visible in, an empty
/// one among them, names the pane no more than [`UNNAMED_TITLE`] does.
fn own_title(title: &str) -> Option<&str> {
    (title != UNNAMED_TITLE).then_some(title)
}

/// What of a folder's path its name is found from.
///
/// [`folder_name`] is given nothing else, so two paths that are equal here have
/// the same name: a bar finds the name again only when these change. That is
/// what keeps the work a program controls bounded, on a frame where the path is
/// the same and on one where it is not.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct PathEnds<'a> {
    /// The path's first byte when that is a whole character, which says what
    /// separates its names and what its root is. Otherwise nothing.
    head: &'a str,
    /// The last [`FOLDER_SEARCH_BYTES`] bytes of the path, or fewer so as to
    /// start between characters. Nothing only for an empty path.
    tail: &'a str,
}

impl<'a> PathEnds<'a> {
    fn of(path: &'a str) -> Self {
        let from = path.ceil_char_boundary(path.len().saturating_sub(FOLDER_SEARCH_BYTES));
        Self {
            head: path.get(..1).unwrap_or_default(),
            tail: path.get(from..).unwrap_or(path),
        }
    }
}

/// The last component of the absolute path with these ends, or what is searched
/// of it when it names a drive's root, or its first byte when that is nothing
/// but separators. `None` for an empty path, and for separators after a first
/// character longer than a byte.
///
/// A path that starts with `/` is separated by `/` alone, because a backslash
/// is an ordinary character of a file name there. Any other path is a Windows
/// drive path, which either character separates.
///
/// The searches are of bytes, not characters. `/`, `\` and `:` are ASCII, and
/// in UTF-8 every byte of a longer character is `0x80` or above, so a byte
/// equal to one of them is always that character itself, and a cut beside it
/// falls between characters.
fn folder_name(ends: PathEnds<'_>) -> Option<&str> {
    let PathEnds { head, tail } = ends;
    if tail.is_empty() {
        return None;
    }
    let backslash_separates = head != "/";
    let last_of_name = tail
        .bytes()
        .rposition(|byte| byte != b'/' && !(backslash_separates && byte == b'\\'));
    let Some(last_of_name) = last_of_name else {
        // Nothing but separators: the root, shown as one of them.
        return (!head.is_empty()).then_some(head);
    };
    // The byte after it, if any, is a separator, so this ends a character.
    let trimmed = tail.get(..=last_of_name)?;
    let backslash = backslash_separates.then(|| trimmed.rfind('\\')).flatten();
    match trimmed.rfind('/').max(backslash) {
        Some(separator) => trimmed.get(separator + 1..),
        // A drive's root.
        None if trimmed.ends_with(':') => Some(tail),
        None => Some(trimmed),
    }
}

/// Whether a title, or a folder's name, has anything in it to name a pane by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TitleStanding {
    /// A character that was read is visible: not removed before display, and
    /// not whitespace.
    NamesPane,
    /// Every character that was read is removed before display or is
    /// whitespace, or there was none.
    NamesNothing,
}

/// Replace `shown` with what a bar that fits `most` characters says of
/// `text`: its first `most` characters that are not removed before display,
/// found among its first characters, [`EXAMINED_PER_CHARACTER`] of them for
/// each of the `most`, with an ellipsis after them if anything was left over.
/// Returns whether anything that was read is visible.
///
/// Nothing past what is read can make a text visible, since reading it is the
/// unbounded work the limit prevents. So a text with a long invisible start
/// can name its pane on a wide bar and not on a narrow one.
fn clean_into(shown: &mut String, text: &str, most: usize) -> TitleStanding {
    shown.clear();
    let mut standing = TitleStanding::NamesNothing;
    let mut chars = text.chars();
    let mut room = most;
    let mut left_over = false;
    let examined = most.saturating_mul(EXAMINED_PER_CHARACTER);
    for c in chars.by_ref().take(examined) {
        if is_removed(c) {
            continue;
        }
        if !c.is_whitespace() {
            standing = TitleStanding::NamesPane;
        }
        let Some(rest) = room.checked_sub(1) else {
            left_over = true;
            break;
        };
        room = rest;
        shown.push(c);
    }
    if (left_over || chars.next().is_some()) && !shown.ends_with(ELLIPSIS) {
        shown.push(ELLIPSIS);
    }
    standing
}

/// Replace `shown` with what a bar that fits `most` characters says of a pane
/// its title does not name: the name of its `folder`, or else
/// [`UNNAMED_TITLE`].
fn clean_folder_into(shown: &mut String, folder: &str, most: usize) {
    if clean_into(shown, folder, most) == TitleStanding::NamesNothing {
        // What this finds is of no interest: there is nothing to fall back to.
        let _ = clean_into(shown, UNNAMED_TITLE, most);
    }
}

/// Whether [`PaneTitleBars::record`] found the pane to have had a bar already.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Recorded {
    /// The pane had none last frame.
    Appeared,
    /// The pane had one, changed or not.
    Stayed,
}

/// One title bar as a frame draws it.
#[derive(Debug)]
struct DrawnBar {
    /// The pane the bar belongs to.
    pane: PaneId,
    /// Where the bar is, in logical points.
    rect: egui::Rect,
    /// The title as the pane gave it: what the next frame's is compared with.
    title: String,
    /// Whether [`Self::title`] names the pane on a bar of [`Self::rect`].
    standing: TitleStanding,
    /// The [`PathEnds::head`] of the folder's path [`Self::folder`] was found
    /// from: with [`Self::path_tail`], what the next frame's path is compared
    /// with. Both are kept up only while the title does not name the pane.
    path_head: String,
    /// The [`PathEnds::tail`] of that path.
    path_tail: String,
    /// The name of the pane's folder, or nothing when it has none.
    folder: String,
    /// What is painted: as much of the title, or of the folder's name, as the
    /// bar can show, without its control and formatting characters, which a
    /// program in the pane can put in either. Made when the text or the room
    /// for it changes, not on every frame.
    shown: String,
}

impl DrawnBar {
    /// The ends of the path [`Self::folder`] was found from.
    fn path_ends(&self) -> PathEnds<'_> {
        PathEnds {
            head: &self.path_head,
            tail: &self.path_tail,
        }
    }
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
    /// that moved or says something else, and the whole pane, from
    /// `pane_layout`, of a bar that appeared or went.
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
            let recorded = self.record(
                kept,
                pane_id,
                geometry_interop::rect_to_egui(bar),
                &pane.title,
                || pane.arc_swap.load(),
            );
            if recorded == Recorded::Appeared {
                self.damaged.push(pane_rect);
            }
            kept += 1;
        }
        self.damaged.extend(self.drawn.drain(kept..).map(|gone| {
            pane_layout
                .iter()
                .find(|(pane, _)| *pane == gone.pane)
                .map_or(gone.rect, |&(_, pane_rect)| pane_rect)
        }));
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

    /// Make the bar of `pane` the one at `index`, with `rect` and saying what
    /// `title` and its folder give, noting what that changes. The bars before
    /// `index` are this frame's; those from `index` on are still the last
    /// frame's.
    ///
    /// The folder is in the pane's snapshot, which `snapshot` loads. It is
    /// called only for a pane its title does not name.
    ///
    /// The damage of a bar that [`Recorded::Appeared`] is the caller's to add.
    fn record(
        &mut self,
        index: usize,
        pane: PaneId,
        rect: egui::Rect,
        title: &str,
        snapshot: impl FnOnce() -> Guard<Arc<TerminalSnapshot>>,
    ) -> Recorded {
        let mut recorded = Recorded::Stayed;
        // While the layout holds, the pane's bar is already at `index`.
        if self.drawn.get(index).is_none_or(|bar| bar.pane != pane) {
            if let Some(offset) = self
                .drawn
                .iter()
                .skip(index)
                .position(|bar| bar.pane == pane)
            {
                self.drawn.swap(index, index + offset);
            } else {
                recorded = Recorded::Appeared;
                self.drawn.insert(
                    index,
                    DrawnBar {
                        pane,
                        rect,
                        title: title.to_owned(),
                        standing: TitleStanding::NamesNothing,
                        path_head: String::new(),
                        path_tail: String::new(),
                        folder: String::new(),
                        shown: String::new(),
                    },
                );
            }
        }
        let Some(bar) = self.drawn.get_mut(index) else {
            return recorded;
        };
        let moved_from = (bar.rect != rect).then_some(bar.rect);
        let retitled = bar.title != title;
        if recorded == Recorded::Stayed
            && moved_from.is_none()
            && !retitled
            && bar.standing == TitleStanding::NamesPane
        {
            return recorded;
        }
        bar.rect = rect;
        if retitled {
            bar.title.clear();
            bar.title.push_str(title);
        }
        let most = most_characters(rect);
        // Whether what is shown, and what the title was found to be, are out
        // of date.
        let outdated = recorded == Recorded::Appeared
            || retitled
            || moved_from.is_some_and(|old| most_characters(old) != most);
        if outdated {
            bar.standing = own_title(&bar.title).map_or(TitleStanding::NamesNothing, |title| {
                clean_into(&mut bar.shown, title, most)
            });
        }
        let mut refoldered = false;
        if bar.standing == TitleStanding::NamesNothing {
            let snapshot = snapshot();
            let ends = snapshot
                .cwd
                .as_deref()
                .map_or_else(PathEnds::default, PathEnds::of);
            if ends != bar.path_ends() {
                bar.path_head.clear();
                bar.path_head.push_str(ends.head);
                bar.path_tail.clear();
                bar.path_tail.push_str(ends.tail);
                let folder = folder_name(ends).unwrap_or_default();
                if bar.folder != folder {
                    bar.folder.clear();
                    bar.folder.push_str(folder);
                    refoldered = true;
                }
            }
            if outdated || refoldered {
                clean_folder_into(&mut bar.shown, &bar.folder, most);
            }
        }
        if recorded == Recorded::Stayed && (moved_from.is_some() || retitled || refoldered) {
            self.damaged.extend(moved_from);
            self.damaged.push(rect);
        }
        recorded
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use freminal_common::config::PaneTitleBar;
    use freminal_terminal_emulator::snapshot::TerminalSnapshot;

    use super::PaneTitleBars;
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
            ("  ", Some("/home/u/src"), "src"),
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
            let (mut tab, _, right) = split_tab();
            set_title(&mut tab, right, title);
            if let Some(cwd) = cwd {
                set_cwd(&tab, right, cwd);
            }
            let mut bars = PaneTitleBars::default();
            refresh(&mut bars, &tab);
            assert_eq!(shown(&bars)[1], expected, "{title:?} in {cwd:?}");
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

    /// The two panes those bars are on: they meet half way.
    fn left_pane() -> egui::Rect {
        rect((0.0, 0.0), (400.0, 600.0))
    }

    fn right_pane() -> egui::Rect {
        rect((400.0, 0.0), (800.0, 600.0))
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

    fn titles(bars: &PaneTitleBars) -> Vec<&str> {
        bars.drawn.iter().map(|bar| bar.title.as_str()).collect()
    }

    /// A window that has drawn the bars of [`split_tab`] once.
    fn drawn() -> (PaneTitleBars, Tab, PaneId, PaneId) {
        let (tab, left, right) = split_tab();
        let mut bars = PaneTitleBars::default();
        assert_eq!(
            refresh(&mut bars, &tab),
            vec![left_pane(), right_pane()],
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
        assert_eq!(shown(&bars)[1], "htop");
        assert_eq!(refresh(&mut bars, &tab), Vec::new(), "the frame after");
    }

    #[test]
    fn a_new_folder_damages_only_a_bar_that_shows_the_folder() {
        let (mut bars, mut tab, left, right) = drawn();
        set_title(&mut tab, right, "Terminal");
        set_cwd(&tab, right, "/srv/one");
        assert_eq!(refresh(&mut bars, &tab), vec![right_bar()]);
        assert_eq!(shown(&bars)[1], "one");

        set_cwd(&tab, right, "/srv/two");
        set_cwd(&tab, left, "/srv/unseen");
        assert_eq!(refresh(&mut bars, &tab), vec![right_bar()]);
        assert_eq!(shown(&bars)[1], "two");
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
    fn a_bar_that_appears_or_goes_damages_its_whole_pane() {
        let (mut bars, mut tab, left, right) = drawn();
        let closed = tab
            .pane_tree
            .close(right)
            .expect("the pane closes")
            .closed_pane;
        // One pane has no border and so no bar: both bars go. The left pane
        // now fills the area; the right one is gone, so only where its bar was
        // is damaged.
        assert_eq!(refresh(&mut bars, &tab), vec![central(), right_bar()]);
        assert_eq!(titles(&bars), Vec::<&str>::new());

        tab.pane_tree
            .split_with_id(left, SplitDirection::Horizontal, closed)
            .expect("the split succeeds");
        assert_eq!(refresh(&mut bars, &tab), vec![left_pane(), right_pane()]);
    }

    #[test]
    fn a_pane_gone_from_the_middle_leaves_the_others_matched_to_their_own_bars() {
        let (mut tab, left, middle) = split_tab();
        let right = PaneIdGenerator::new(2).next_id();
        tab.pane_tree
            .split_with_id(middle, SplitDirection::Horizontal, detached_pane(right).0)
            .expect("the split succeeds");
        let mut bars = PaneTitleBars::default();
        // 0 to 400, 400 to 600 and 600 to 800.
        assert_eq!(
            refresh(&mut bars, &tab),
            vec![
                left_pane(),
                rect((400.0, 0.0), (600.0, 600.0)),
                rect((600.0, 0.0), (800.0, 600.0)),
            ]
        );
        let middle_bar = rect((400.5, 0.0), (599.5, 20.0));
        let last_bar = rect((600.5, 0.0), (800.0, 20.0));

        tab.pane_tree.close(middle).expect("the pane closes");
        // The left pane stays, the right one grows over the middle one.
        assert_eq!(
            refresh(&mut bars, &tab),
            vec![last_bar, right_bar(), middle_bar]
        );
        assert_eq!(
            titles(&bars),
            vec![format!("pane-{left}"), format!("pane-{right}")]
        );
    }

    #[test]
    fn turning_the_bars_off_damages_every_bar_once() {
        let (mut bars, tab, ..) = drawn();
        assert_eq!(
            refresh_in(&mut bars, &tab, central(), PaneTitleBar::Never),
            vec![left_pane(), right_pane()]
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
        // The zoomed pane fills the area and has no bar; the other is not in
        // the layout.
        assert_eq!(refresh(&mut bars, &tab), vec![central(), right_bar()]);
        assert_eq!(refresh(&mut bars, &tab), Vec::new());
        tab.zoomed_pane = None;
        assert_eq!(refresh(&mut bars, &tab), vec![left_pane(), right_pane()]);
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
        assert_eq!(titles(&bars)[1], title, "compared as the pane gave it");
        assert_eq!(refresh(&mut bars, &tab), Vec::new());

        set_title(&mut tab, right, "e\u{7}f");
        refresh(&mut bars, &tab);
        assert_eq!(shown(&bars)[1], "ef");
    }

    /// What the right pane's bar says when its title is `title` and its folder
    /// is `cwd`.
    fn said(title: &str, cwd: &str) -> String {
        let (mut bars, mut tab, _, right) = drawn();
        set_cwd(&tab, right, cwd);
        set_title(&mut tab, right, title);
        refresh(&mut bars, &tab);
        shown(&bars)[1].to_owned()
    }

    #[test]
    fn a_title_with_nothing_visible_does_not_name_its_pane() {
        // More soft hyphens than either bar reads: 200 on one 399.5 points
        // wide, which reads 350.
        let past_the_limit = "\u{ad}".repeat(1000);
        for title in [
            // A zero-width space and a right-to-left override.
            "\u{200b}\u{202e}",
            past_the_limit.as_str(),
            "   ",
            // An ideographic space and a line feed among them.
            " \u{200b}\u{3000}\n\u{ad} ",
        ] {
            assert_eq!(said(title, "/srv/data"), "data", "{title:?}");
        }
    }

    #[test]
    fn a_title_with_anything_visible_names_its_pane() {
        assert_eq!(said("…", "/srv/data"), "…");
        assert_eq!(said(" \u{200b}x ", "/srv/data"), " x ");
    }

    #[test]
    fn a_folder_with_nothing_visible_leaves_that_it_is_a_terminal() {
        assert_eq!(said("", "/srv/ \u{200b}"), "Terminal");
        assert_eq!(said("  ", ""), "Terminal");
    }

    #[test]
    fn a_title_turning_blank_or_visible_is_shown_at_once() {
        let (mut bars, mut tab, _, right) = drawn();
        set_cwd(&tab, right, "/srv/data");
        for (title, says) in [("vim", "vim"), ("  ", "data"), ("top", "top")] {
            set_title(&mut tab, right, title);
            assert_eq!(refresh(&mut bars, &tab), vec![right_bar()], "{title:?}");
            assert_eq!(shown(&bars)[1], says);
        }
    }

    #[test]
    fn a_folder_change_damages_only_a_bar_that_shows_it() {
        let (mut bars, mut tab, _, right) = drawn();
        set_title(&mut tab, right, "\u{200b}");
        set_cwd(&tab, right, "/srv/one");
        refresh(&mut bars, &tab);

        set_cwd(&tab, right, "/srv/two");
        assert_eq!(refresh(&mut bars, &tab), vec![right_bar()]);
        assert_eq!(shown(&bars)[1], "two");
        assert_eq!(refresh(&mut bars, &tab), Vec::new());

        set_title(&mut tab, right, "vim");
        refresh(&mut bars, &tab);
        set_cwd(&tab, right, "/srv/three");
        assert_eq!(refresh(&mut bars, &tab), Vec::new());
        assert_eq!(shown(&bars)[1], "vim");

        // The folder it fell back to before is not remembered as current.
        set_title(&mut tab, right, " ");
        refresh(&mut bars, &tab);
        assert_eq!(shown(&bars)[1], "three");
    }

    /// A frame on which nothing changed does not clean a blank title, or its
    /// folder's name, again.
    #[test]
    fn a_steady_blank_title_is_not_cleaned_again() {
        let (mut bars, mut tab, _, right) = drawn();
        set_title(&mut tab, right, "\u{200b}");
        set_cwd(&tab, right, "/srv/data");
        refresh(&mut bars, &tab);
        "kept".clone_into(&mut bars.drawn[1].shown);
        assert_eq!(refresh(&mut bars, &tab), Vec::new());
        assert_eq!(shown(&bars)[1], "kept");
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
        let lower = rect((0.0, 100.0), (800.0, 700.0));
        let damage = refresh_in(&mut bars, &tab, lower, PaneTitleBar::Split);
        assert_eq!(damage.len(), 4, "both bars moved");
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
        let title = bars.drawn[1].title.as_ptr();

        set_title(&mut tab, right, "short");
        refresh(&mut bars, &tab);
        refresh(&mut bars, &tab);

        assert_eq!(bars.drawn.as_ptr(), list);
        assert_eq!(bars.drawn[1].title.as_ptr(), title);
        assert_eq!(titles(&bars)[1], "short");
    }
}

#[cfg(test)]
mod bound_tests {
    //! A bar cleans only as much of its title as it can show.
    //!
    //! A bar 16 points high draws its text at 11.2 points, and reckons a
    //! character no narrower than 2.24. So 150 points wide, with 4 of padding
    //! either side, can show at most 63 characters (142 / 2.24) and has 126 of
    //! its title looked at; 600 wide, 264 and 528.

    use std::sync::Arc;

    use arc_swap::ArcSwap;
    use freminal_terminal_emulator::snapshot::TerminalSnapshot;

    use super::{PaneTitleBars, PathEnds, folder_name};
    use crate::gui::panes::{PaneId, PaneIdGenerator};
    use crate::gui::program_status_badge::sanitize_for_display;

    /// Removed before display, and two bytes long.
    const HIDDEN: &str = "\u{AD}";

    fn sized(width: f32, height: f32) -> egui::Rect {
        egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, height))
    }

    fn pane() -> PaneId {
        PaneIdGenerator::new(0).next_id()
    }

    /// How often a record loaded its pane's snapshot.
    #[derive(Debug, Default)]
    struct Loads(usize);

    /// Record `title` on a bar of `rect`, for a pane in the folder
    /// `/srv/folder`, counting in `loads` each load of its snapshot, and give
    /// what the bar shows.
    fn record_counting(
        bars: &mut PaneTitleBars,
        rect: egui::Rect,
        title: &str,
        loads: &mut Loads,
    ) -> String {
        let mut snapshot = TerminalSnapshot::empty();
        snapshot.cwd = Some("/srv/folder".to_owned());
        let snapshot = ArcSwap::new(Arc::new(snapshot));
        bars.damaged.clear();
        let _ = bars.record(0, pane(), rect, title, || {
            loads.0 += 1;
            snapshot.load()
        });
        bars.bars().map(|(_, _, shown)| shown.to_owned()).collect()
    }

    /// [`record_counting`] without the count.
    fn record(bars: &mut PaneTitleBars, rect: egui::Rect, title: &str) -> String {
        record_counting(bars, rect, title, &mut Loads::default())
    }

    fn shown(width: f32, title: &str) -> String {
        record(&mut PaneTitleBars::default(), sized(width, 16.0), title)
    }

    fn xs(count: usize) -> String {
        "x".repeat(count)
    }

    #[test]
    fn no_more_is_kept_than_the_bar_can_show() {
        assert_eq!(shown(150.0, &xs(4096)), format!("{}…", xs(63)));
        assert_eq!(shown(600.0, &xs(4096)), format!("{}…", xs(264)));
        assert_eq!(shown(150.0, &xs(64)), format!("{}…", xs(63)));
    }

    #[test]
    fn a_title_that_fits_is_shown_to_the_byte() {
        for title in ["vim ~/src".to_owned(), xs(63)] {
            assert_eq!(shown(150.0, &title), title);
        }
        // Nothing that would have been shown is left out.
        assert_eq!(shown(150.0, &format!("{}{HIDDEN}", xs(63))), xs(63));
    }

    #[test]
    fn no_more_of_a_title_is_looked_at_than_a_multiple_of_what_fits() {
        let removed = |count| HIDDEN.repeat(count);
        // The 126th character is looked at, the 127th is not.
        assert_eq!(shown(150.0, &format!("{}y", removed(125))), "y");
        assert_eq!(shown(150.0, &format!("{}y", removed(126))), "folder");
        assert_eq!(shown(150.0, &format!("{}yz", removed(125))), "y…");
        assert_eq!(shown(600.0, &format!("{}y", removed(527))), "y");
        assert_eq!(shown(600.0, &format!("{}y", removed(528))), "folder");
    }

    #[test]
    fn a_cut_title_has_one_ellipsis() {
        // Its own ellipsis is the last character that fits.
        let title = format!("{}…yyy", xs(62));
        assert_eq!(shown(150.0, &title), format!("{}…", xs(62)));
        // Its own ellipsis is the last thing looked at that shows.
        let title = format!("name…{}z", HIDDEN.repeat(300));
        assert_eq!(shown(150.0, &title), "name…");
    }

    #[test]
    fn a_title_of_wider_characters_is_cut_between_them() {
        let cut = format!("{}…", "é".repeat(63));
        assert_eq!(shown(150.0, &"é".repeat(100)), cut);
    }

    /// The flag of England: seven characters, six of them removed, so one
    /// black flag is shown.
    const ENGLAND: &str = "🏴\u{E0067}\u{E0062}\u{E0065}\u{E006E}\u{E0067}\u{E007F}";

    #[test]
    fn a_bar_full_of_subdivision_flags_is_not_cut() {
        // A flag is about as wide as the text is high, 11.2 points, so 13 of
        // them fill the 142 points of room. Their 91 characters are all looked
        // at.
        assert_eq!(shown(150.0, &ENGLAND.repeat(13)), "🏴".repeat(13));
    }

    #[test]
    fn emoji_and_flags_within_the_limit_are_not_cut_short() {
        // A family keeps its people and loses its joiners, as any displayed
        // program text does.
        let families = "👨\u{200D}👩\u{200D}👧".repeat(12);
        assert_eq!(shown(150.0, &families), "👨👩👧".repeat(12));
        let flags = "🇬🇧".repeat(31);
        assert_eq!(shown(150.0, &flags), flags);
        // Only 18 subdivision flags are looked at, which is still more than
        // the bar has room for.
        assert_eq!(shown(150.0, &ENGLAND.repeat(18)), "🏴".repeat(18));
        assert_eq!(
            shown(150.0, &ENGLAND.repeat(19)),
            format!("{}…", "🏴".repeat(18))
        );
        assert_eq!(shown(150.0, &families), sanitize_for_display(&families));
    }

    #[test]
    fn a_bar_that_changes_size_cleans_its_title_again() {
        let mut bars = PaneTitleBars::default();
        let title = xs(1000);
        // Wider shows more. Taller draws larger text, so it shows less.
        for (width, height, fit) in [
            (150.0, 16.0, 63),
            (600.0, 16.0, 264),
            (600.0, 32.0, 132),
            (600.0, 8.0, 529),
            (150.0, 16.0, 63),
        ] {
            let got = record(&mut bars, sized(width, height), &title);
            assert_eq!(got, format!("{}…", xs(fit)), "{width} by {height}");
        }
    }

    /// A narrow bar reads less of a title than a wide one, so one that starts
    /// with more than the narrow bar reads names its pane only on the wide one.
    #[test]
    fn a_long_invisible_start_names_the_pane_on_a_wide_bar_alone() {
        let mut bars = PaneTitleBars::default();
        let title = format!("{}tail", HIDDEN.repeat(300));
        for (width, says) in [(150.0, "folder"), (600.0, "tail"), (150.0, "folder")] {
            let rect = sized(width, 16.0);
            assert_eq!(record(&mut bars, rect, &title), says, "{width}");
        }
        assert_eq!(bars.damaged().len(), 2, "where it was and where it is");
    }

    /// Blanks fill the bar before what follows them is reached: one past the
    /// last that fits is still read, and one further on is not.
    #[test]
    fn blanks_are_read_only_until_the_bar_is_full() {
        let blanks = |count| " ".repeat(count);
        let title = format!("{}y", blanks(63));
        assert_eq!(shown(150.0, &title), format!("{}…", blanks(63)));
        let title = format!("{}y", blanks(64));
        assert_eq!(shown(150.0, &title), "folder");
    }

    /// Record a pane that shows its folder, at `path`, and give what the bar
    /// says.
    fn in_folder(bars: &mut PaneTitleBars, path: Option<&str>) -> String {
        let mut snapshot = TerminalSnapshot::empty();
        snapshot.cwd = path.map(str::to_owned);
        let snapshot = ArcSwap::new(Arc::new(snapshot));
        bars.damaged.clear();
        let _ = bars.record(0, pane(), sized(150.0, 16.0), "", || snapshot.load());
        bars.bars().map(|(_, _, shown)| shown.to_owned()).collect()
    }

    /// Paths whose names differ though much of them is the same.
    #[test]
    fn a_path_that_changes_what_its_name_is_found_from_is_named_again() {
        // The same 4,096 bytes searched, after a different first byte: only
        // under `/` is the backslash part of the name.
        let end = format!("{}\\b", "a".repeat(4094));
        let posix = format!("/pad{end}");
        let drive = format!("Cpad{end}");
        // They differ in the first byte that is searched.
        let first = format!("/a{}", "x".repeat(4095));
        let second = format!("/b{}", "x".repeat(4095));
        let many = |c: &str| format!("{}…", c.repeat(63));
        for (from, to, says) in [(&posix, &drive, ["a", "b"]), (&drive, &posix, ["b", "a"])] {
            let mut bars = PaneTitleBars::default();
            let before = in_folder(&mut bars, Some(from));
            let after = in_folder(&mut bars, Some(to));
            let expected = |name| {
                if name == "a" {
                    many("a")
                } else {
                    "b".to_owned()
                }
            };
            assert_eq!([before, after], says.map(expected));
        }
        let mut bars = PaneTitleBars::default();
        assert_eq!(
            in_folder(&mut bars, Some(&first)),
            format!("a{}", many("x").replacen('x', "", 1))
        );
        assert_eq!(
            in_folder(&mut bars, Some(&second)),
            format!("b{}", many("x").replacen('x', "", 1))
        );
        assert_eq!(bars.damaged().len(), 1);
    }

    /// What the name is found from is what is compared, so a change elsewhere
    /// in the path, or none, does not find the name again. A name put in the
    /// bar's record stays there until it is.
    #[test]
    fn a_name_is_found_again_only_when_what_it_is_found_from_changes() {
        let end = "d".repeat(4096);
        let long = format!("/{}/{end}", "p".repeat(1_000_000));
        let elsewhere = format!("/q/{end}");
        let mut bars = PaneTitleBars::default();
        in_folder(&mut bars, Some(&long));
        "planted".clone_into(&mut bars.drawn[0].folder);
        for path in [&long, &long, &elsewhere] {
            in_folder(&mut bars, Some(path));
            assert_eq!(bars.drawn[0].folder, "planted");
            assert_eq!(bars.damaged(), []);
        }
        in_folder(&mut bars, Some("/srv/real"));
        assert_eq!(bars.drawn[0].folder, "real");
    }

    #[test]
    fn no_more_of_a_path_is_kept_than_its_name_is_found_from() {
        let path = format!("/{}", "p".repeat(1_000_000));
        let mut bars = PaneTitleBars::default();
        in_folder(&mut bars, Some(&path));
        assert_eq!(bars.drawn[0].path_head, "/");
        assert_eq!(bars.drawn[0].path_tail.len(), 4096);
    }

    #[test]
    fn a_folder_that_changes_is_redrawn_only_when_its_name_does() {
        let mut bars = PaneTitleBars::default();
        for (path, says, damaged) in [
            (None, "Terminal", 0),
            (Some("/a/src"), "src", 1),
            (Some("/b/src"), "src", 0),
            (Some("/a/lib"), "lib", 1),
            // Only the last byte differs.
            (Some("/a/lic"), "lic", 1),
            (None, "Terminal", 1),
            // Neither names a folder.
            (Some(""), "Terminal", 0),
        ] {
            assert_eq!(in_folder(&mut bars, path), says, "{path:?}");
            assert_eq!(bars.damaged().len(), damaged, "{path:?}");
        }
    }

    #[test]
    fn a_snapshot_is_loaded_only_for_a_pane_its_title_does_not_name() {
        let mut bars = PaneTitleBars::default();
        let mut loads = Loads::default();
        let mut after = |title: &str, width: f32| {
            record_counting(&mut bars, sized(width, 16.0), title, &mut loads);
            loads.0
        };
        // Appearing, unchanged, retitled and resized, all with a visible title.
        assert_eq!(after("vim", 150.0), 0);
        assert_eq!(after("vim", 150.0), 0);
        assert_eq!(after("top", 150.0), 0);
        assert_eq!(after("top", 600.0), 0);
        // A blank one loads it on every frame, to see the folder change.
        assert_eq!(after("  ", 600.0), 1);
        assert_eq!(after("  ", 600.0), 2);
    }

    #[test]
    fn a_change_past_what_is_shown_still_damages_the_bar() {
        let mut bars = PaneTitleBars::default();
        let rect = sized(150.0, 16.0);
        let first = record(&mut bars, rect, &format!("{}a", xs(200)));
        let second = record(&mut bars, rect, &format!("{}b", xs(200)));
        assert_eq!(first, second);
        assert_eq!(bars.damaged(), [rect]);
        let _ = record(&mut bars, rect, &format!("{}b", xs(200)));
        assert_eq!(bars.damaged(), []);
    }

    fn name_of(path: &str) -> Option<&str> {
        folder_name(PathEnds::of(path))
    }

    #[test]
    fn a_folders_name_is_the_last_of_its_path() {
        let cases: [(&str, Option<&str>); 30] = [
            ("", None),
            ("/", Some("/")),
            ("//", Some("/")),
            ("/a", Some("a")),
            ("/a//b///", Some("b")),
            ("/é", Some("é")),
            ("/é/", Some("é")),
            ("/日本/語/", Some("語")),
            // A backslash and a colon are parts of a name under `/`.
            ("/日本/語é\\x", Some("語é\\x")),
            ("/tmp/a\\", Some("a\\")),
            ("/c:", Some("c:")),
            ("/:", Some(":")),
            ("C:", Some("C:")),
            ("C:\\", Some("C:\\")),
            ("C:/", Some("C:/")),
            ("C:\\\\\\", Some("C:\\\\\\")),
            (":", Some(":")),
            ("a:b", Some("a:b")),
            ("C:/Users/fred", Some("fred")),
            ("C:\\Users\\fred\\", Some("fred")),
            ("D:\\é\\ü/", Some("ü")),
            ("C:/a\\b/c\\", Some("c")),
            ("C:\\a/b", Some("b")),
            ("C:\\x:", Some("x:")),
            ("\\\\srv\\share", Some("share")),
            ("\\\\", Some("\\")),
            ("\\é", Some("é")),
            ("é", Some("é")),
            ("é\\", Some("é")),
            ("é/a", Some("a")),
        ];
        for (path, name) in cases {
            assert_eq!(name_of(path), name, "{path:?}");
        }
    }

    #[test]
    fn a_folder_is_looked_for_in_the_last_bytes_of_its_path() {
        // 4,096 bytes, all of them searched.
        let path = format!("/{}", "x".repeat(4095));
        assert_eq!(name_of(&path), Some("x".repeat(4095).as_str()));
        let path = format!("/{}", "x".repeat(4096));
        assert_eq!(name_of(&path), Some("x".repeat(4096).as_str()));
        // The cut falls inside the two bytes of the é, and just before them.
        let path = format!("/é{}", "x".repeat(4095));
        assert_eq!(name_of(&path), Some("x".repeat(4095).as_str()));
        let path = format!("/é{}", "x".repeat(4094));
        let name = format!("é{}", "x".repeat(4094));
        assert_eq!(name_of(&path), Some(name.as_str()));
        // Nothing but separators is searched: the path's first byte, when
        // that is a whole character.
        let path = format!("C:{}", "\\".repeat(4096));
        assert_eq!(name_of(&path), Some("C"));
        let path = format!("é{}", "\\".repeat(4096));
        assert_eq!(name_of(&path), None);
    }

    #[test]
    fn only_the_end_of_a_very_long_folder_path_is_searched() {
        // 4,096 bytes from the end: here all of them the folder's name.
        let path = format!("/{}", "d".repeat(5000));
        assert_eq!(name_of(&path), Some("d".repeat(4096).as_str()));
        // The cut falls between characters.
        let path = format!("/{}b", "é".repeat(3000));
        let name = format!("{}b", "é".repeat(2047));
        assert_eq!(name_of(&path), Some(name.as_str()));
        // A name before 4,096 separators is not reached.
        let path = format!("/a{}", "/".repeat(4096));
        assert_eq!(name_of(&path), Some("/"));
        let path = format!("/a{}", "/".repeat(4095));
        assert_eq!(name_of(&path), Some("a"));
    }
}
