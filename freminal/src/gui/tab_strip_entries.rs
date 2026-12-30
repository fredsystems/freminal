// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What the tab strip draws, in order.
//!
//! The strip draws one entry for each group chip and each tab that is not
//! hidden in a collapsed group. A group's chip comes just before its first
//! tab, so a collapsed group is its chip alone.
//!
//! A window with no groups is the common case and costs nothing here: its
//! entries are exactly its tabs, and [`StripEntries::Plain`] answers every
//! question from the tab count. Only a window with groups builds a list, in
//! buffers it hands back after the frame so that the next frame reuses them.

use egui::Color32;
use freminal_common::themes::SharedTheme;

use super::chrome_damage::{TabActivity, TabBarSample, TabBellDot};
use super::colors::rgb_to_color32;
use super::program_status_badge::ProgramStatusBadge;
use super::program_status_watch::ProgramStatusLook;
use super::tab_groups::TabGroupId;
use super::tab_strip_layout::{
    CHIP_MIN_WIDTH, StripItem, TAB_MIN_WIDTH, TabStripLayout, layout_strip_items, layout_tab_strip,
};
use super::tabs::TabManager;
use freminal_common::tab_group::GroupCollapse;

/// The colours a group is drawn in, resolved against the active theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct GroupInk {
    /// The chip's fill and the colour line under the group's tabs.
    pub(super) fill: Color32,
    /// Text and icons drawn on `fill`.
    pub(super) on_fill: Color32,
}

/// The attention a collapsed group's chip shows for the tabs behind it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ChipAttention {
    /// A program-status badge: the most urgent one among the group's tabs.
    Badge(ProgramStatusBadge),
    /// No badge, but a tab of the group rang the bell.
    Bell,
    /// Nothing asks for attention.
    Quiet,
}

/// What a collapsed group's chip says about the tabs it hides.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct CollapsedSummary {
    /// How many tabs the group holds.
    pub(super) count: usize,
    /// The strongest attention mark among them.
    pub(super) attention: ChipAttention,
}

/// How strongly a collapsed chip shows `badge`; larger is stronger.
///
/// The chip's order is error, blocked, done, working: a finished or failed job
/// behind a collapsed group is news, while one still running is not, so a
/// finished tab outranks a working one here. This is not
/// [`ProgramStatusBadge::outranks`], which orders the badge on a single tab
/// (error, blocked, working, done) and which this does not replace.
const fn chip_rank(badge: ProgramStatusBadge) -> u8 {
    match badge {
        ProgramStatusBadge::Error => 4,
        ProgramStatusBadge::Blocked { .. } => 3,
        ProgramStatusBadge::Done => 2,
        ProgramStatusBadge::Working { .. } => 1,
    }
}

/// The badge a collapsed chip shows for `badges`: the highest in the chip's
/// order ([`chip_rank`]), the first of equals, or `None` for no badges.
fn strongest_badge(
    badges: impl IntoIterator<Item = ProgramStatusBadge>,
) -> Option<ProgramStatusBadge> {
    badges.into_iter().fold(None, |held, next| match held {
        Some(held) if chip_rank(next) <= chip_rank(held) => Some(held),
        _ => Some(next),
    })
}

impl ChipAttention {
    /// The attention for a group whose strongest badge is `badge` and which
    /// has a belled tab or not: any badge wins over the bell, which shows only
    /// when no tab has a badge.
    const fn of(badge: Option<ProgramStatusBadge>, bell: TabBellDot) -> Self {
        match (badge, bell) {
            (Some(badge), _) => Self::Badge(badge),
            (None, TabBellDot::Shown) => Self::Bell,
            (None, TabBellDot::Hidden) => Self::Quiet,
        }
    }
}

impl CollapsedSummary {
    /// The summary of group `group`'s tabs.
    ///
    /// A program-status badge wins over the bell, and among badges the
    /// strongest in the chip's order ([`chip_rank`]) wins; of equal badges the
    /// first tab's stays.
    fn of(tabs: &TabManager, group: TabGroupId, look: &ProgramStatusLook) -> Self {
        let active = tabs.active_index();
        let members = || {
            tabs.iter()
                .enumerate()
                .filter(move |(_, tab)| tab.group() == Some(group))
        };
        let badge = strongest_badge(
            members().filter_map(|(_, tab)| TabBarSample::program_status_of(tab, look)),
        );
        let belled = members().any(|(index, tab)| {
            let activity = if index == active {
                TabActivity::Active
            } else {
                TabActivity::Background
            };
            TabBellDot::of(tab, activity) == TabBellDot::Shown
        });
        let bell = if belled {
            TabBellDot::Shown
        } else {
            TabBellDot::Hidden
        };
        Self {
            count: members().count(),
            attention: ChipAttention::of(badge, bell),
        }
    }
}

/// One thing the strip draws.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum StripEntry {
    /// A group's chip.
    Chip {
        /// The group the chip stands for.
        group: TabGroupId,
        /// The group's colours.
        ink: GroupInk,
        /// What a collapsed group says about its hidden tabs; `None` while the
        /// group is expanded.
        summary: Option<CollapsedSummary>,
        /// The width the chip is drawn at, in points, once measured. Held
        /// between [`CHIP_MIN_WIDTH`] and [`TAB_MIN_WIDTH`].
        width: f32,
    },
    /// A tab that is shown.
    Tab {
        /// The tab's index in the whole tab list.
        index: usize,
        /// The colours of the group the tab is in, if it is in one.
        ink: Option<GroupInk>,
    },
}

/// The lists a grouped strip is built in, kept from one frame to the next so
/// that the strip allocates nothing once they have grown.
#[derive(Debug, Clone, Default)]
pub(super) struct StripBuffers {
    entries: Vec<StripEntry>,
    items: Vec<StripItem>,
}

/// The entries of a tab strip.
#[derive(Debug)]
pub(super) enum StripEntries {
    /// The window has no groups: entry `i` is tab `i`, and nothing is stored.
    Plain {
        /// How many tabs the window has.
        count: usize,
    },
    /// The window has groups: the entries are listed.
    Grouped(StripBuffers),
}

/// The width a chip is drawn at, given the width its content measures: held
/// between [`CHIP_MIN_WIDTH`] and [`TAB_MIN_WIDTH`]. A width that is not a
/// number counts as the minimum.
#[must_use]
pub(super) const fn chip_width(measured: f32) -> f32 {
    if measured.is_nan() {
        CHIP_MIN_WIDTH
    } else {
        measured.clamp(CHIP_MIN_WIDTH, TAB_MIN_WIDTH)
    }
}

impl StripEntries {
    /// The entries of `tabs`.
    ///
    /// `palette` is asked for, and `spare` taken, only when the window has
    /// groups. `look` is the frame's program-status proof, which a collapsed
    /// group's summary reads its badges through.
    pub(super) fn build(
        tabs: &TabManager,
        look: &ProgramStatusLook,
        palette: impl FnOnce() -> SharedTheme,
        spare: impl FnOnce() -> StripBuffers,
    ) -> Self {
        if tabs.groups().is_empty() {
            return Self::Plain {
                count: tabs.tab_count(),
            };
        }
        let palette = palette();
        let mut buffers = spare();
        buffers.entries.clear();
        buffers.items.clear();

        let mut previous = None;
        let mut ink = None;
        for (index, tab) in tabs.iter().enumerate() {
            let group = tab.group().and_then(|id| tabs.group(id));
            let id = group.map(|g| g.id);
            if id != previous {
                previous = id;
                ink = group.map(|g| {
                    let colors = palette.tab_group_colors(g.color);
                    GroupInk {
                        fill: rgb_to_color32(colors.fill),
                        on_fill: rgb_to_color32(colors.on_fill),
                    }
                });
                if let (Some(group), Some(ink)) = (group, ink) {
                    let summary = (group.collapse == GroupCollapse::Collapsed)
                        .then(|| CollapsedSummary::of(tabs, group.id, look));
                    buffers.entries.push(StripEntry::Chip {
                        group: group.id,
                        ink,
                        summary,
                        width: CHIP_MIN_WIDTH,
                    });
                }
            }
            if !tabs.is_hidden(index) {
                buffers.entries.push(StripEntry::Tab { index, ink });
            }
        }
        Self::Grouped(buffers)
    }

    /// The buffers to keep for the next frame, if this strip built any.
    pub(super) fn into_buffers(self) -> Option<StripBuffers> {
        match self {
            Self::Plain { .. } => None,
            Self::Grouped(buffers) => Some(buffers),
        }
    }

    /// Whether the window has groups, so that chips are among the entries.
    pub(super) const fn has_groups(&self) -> bool {
        matches!(self, Self::Grouped(_))
    }

    /// The entry at `item`.
    pub(super) fn entry(&self, item: usize) -> Option<StripEntry> {
        match self {
            Self::Plain { count } => (item < *count).then_some(StripEntry::Tab {
                index: item,
                ink: None,
            }),
            Self::Grouped(buffers) => buffers.entries.get(item).copied(),
        }
    }

    /// The colours group `group` is drawn in, from its chip: `None` for a
    /// strip without that group, which includes every strip without groups.
    pub(super) fn ink_of(&self, group: TabGroupId) -> Option<GroupInk> {
        let Self::Grouped(buffers) = self else {
            return None;
        };
        buffers.entries.iter().find_map(|entry| match entry {
            StripEntry::Chip { group: id, ink, .. } if *id == group => Some(*ink),
            StripEntry::Chip { .. } | StripEntry::Tab { .. } => None,
        })
    }

    /// The entry that is tab `tab`, if it is one: `None` for a tab hidden in a
    /// collapsed group.
    pub(super) fn item_of_tab(&self, tab: usize) -> Option<usize> {
        match self {
            Self::Plain { count } => (tab < *count).then_some(tab),
            Self::Grouped(buffers) => buffers
                .entries
                .iter()
                .position(|entry| matches!(entry, StripEntry::Tab { index, .. } if *index == tab)),
        }
    }

    /// Whether tab `tab` is drawn when the entries in `visible` are.
    pub(super) fn is_drawn(&self, tab: usize, visible: &std::ops::Range<usize>) -> bool {
        self.item_of_tab(tab)
            .is_some_and(|item| visible.contains(&item))
    }

    /// Measure the chips: `measure` gives the width a chip's content takes, and
    /// each chip is fixed at that width held between the chip bounds. `gap` is
    /// what separates an entry from the next; the layout is given each chip
    /// with it, as it is given each tab's bounds with it.
    ///
    /// Does nothing for a strip with no chips.
    pub(super) fn measure_chips(&mut self, gap: f32, mut measure: impl FnMut(&StripEntry) -> f32) {
        let Self::Grouped(buffers) = self else {
            return;
        };
        buffers.items.clear();
        for entry in &mut buffers.entries {
            match *entry {
                StripEntry::Chip {
                    group,
                    ink,
                    summary,
                    ..
                } => {
                    let measured = measure(entry);
                    let width = chip_width(measured);
                    *entry = StripEntry::Chip {
                        group,
                        ink,
                        summary,
                        width,
                    };
                    buffers.items.push(StripItem::Chip { width: width + gap });
                }
                StripEntry::Tab { .. } => buffers.items.push(StripItem::Tab),
            }
        }
    }

    /// Lay the entries out in `available` width, tabs between `min` and `max`
    /// wide. See [`layout_strip_items`]; with no groups this is
    /// [`layout_tab_strip`].
    ///
    /// The chips must have been measured.
    pub(super) fn layout(
        &self,
        available: f32,
        active_item: usize,
        start_hint: usize,
        min: f32,
        max: f32,
    ) -> TabStripLayout {
        match self {
            Self::Plain { count } => {
                layout_tab_strip(available, *count, active_item, start_hint, min, max)
            }
            Self::Grouped(buffers) => {
                layout_strip_items(available, &buffers.items, active_item, start_hint, min, max)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::program_status_watch::refresh_program_status;
    use crate::gui::tab_groups::test_support::{force_collapse, manager_with};
    use freminal_common::themes;

    fn entries_of(layout: &[Option<u64>], collapsed: &[u64]) -> (TabManager, StripEntries) {
        let mut tabs = manager_with(layout);
        for raw in collapsed {
            force_collapse(&mut tabs, *raw);
        }
        let look = refresh_program_status(&mut tabs);
        let entries = StripEntries::build(
            &tabs,
            &look,
            || (&themes::CATPPUCCIN_MOCHA).into(),
            StripBuffers::default,
        );
        (tabs, entries)
    }

    /// Every entry, in order.
    fn all(entries: &StripEntries) -> Vec<StripEntry> {
        (0..).map_while(|i| entries.entry(i)).collect()
    }

    /// The entries as short words: `c<id>` for a chip, `t<index>` for a tab.
    fn shape(entries: &StripEntries) -> Vec<String> {
        all(entries)
            .into_iter()
            .map(|entry| match entry {
                StripEntry::Chip { group, .. } => format!("c{}", group.raw()),
                StripEntry::Tab { index, .. } => format!("t{index}"),
            })
            .collect()
    }

    #[test]
    fn a_window_without_groups_is_the_tabs_and_stores_nothing() {
        let (_tabs, entries) = entries_of(&[None, None, None], &[]);
        assert!(matches!(entries, StripEntries::Plain { count: 3 }));
        assert!(!entries.has_groups());
        assert_eq!(all(&entries).len(), 3);
        for tab in 0..3 {
            assert_eq!(entries.item_of_tab(tab), Some(tab));
            assert_eq!(
                entries.entry(tab),
                Some(StripEntry::Tab {
                    index: tab,
                    ink: None
                })
            );
        }
        assert_eq!(entries.entry(3), None);
        assert_eq!(entries.item_of_tab(3), None);
        assert!(entries.is_drawn(1, &(1..2)));
        assert!(!entries.is_drawn(0, &(1..2)));
        assert!(entries.into_buffers().is_none());
    }

    #[test]
    fn a_chip_comes_before_the_first_tab_of_its_group() {
        let (_tabs, entries) = entries_of(&[None, Some(0), Some(0), None, Some(1)], &[]);
        assert_eq!(shape(&entries), ["t0", "c0", "t1", "t2", "t3", "c1", "t4"]);
        assert!(entries.has_groups());
    }

    #[test]
    fn a_collapsed_group_is_its_chip_alone() {
        let (_tabs, entries) = entries_of(&[None, Some(0), Some(0), None], &[0]);
        assert_eq!(shape(&entries), ["t0", "c0", "t3"]);
        assert_eq!(entries.item_of_tab(1), None);
        assert_eq!(entries.item_of_tab(2), None);
        assert_eq!(entries.item_of_tab(3), Some(2));
        assert!(!entries.is_drawn(1, &(0..3)));
        assert!(entries.is_drawn(3, &(0..3)));
    }

    #[test]
    fn tab_indices_are_positions_in_the_whole_list_not_in_the_strip() {
        let (_tabs, entries) = entries_of(&[Some(0), Some(0), None], &[0]);
        assert_eq!(shape(&entries), ["c0", "t2"]);
        assert_eq!(entries.item_of_tab(2), Some(1));
    }

    /// One badge of each kind, `Blocked` and `Working` with representative
    /// data, from lowest to highest in the chip's order.
    fn badges_lowest_first() -> [ProgramStatusBadge; 4] {
        [
            ProgramStatusBadge::Working {
                progress: freminal_common::buffer_states::program_status::Progress::Percent(40),
            },
            ProgramStatusBadge::Done,
            ProgramStatusBadge::Blocked {
                kind: Some(freminal_common::buffer_states::program_status::BlockedKind::Question),
            },
            ProgramStatusBadge::Error,
        ]
    }

    #[test]
    fn a_chip_shows_the_higher_of_any_two_badges_whichever_tab_comes_first() {
        let ranked = badges_lowest_first();
        for (low, lower) in ranked.iter().enumerate() {
            for higher in &ranked[low + 1..] {
                assert_eq!(strongest_badge([*lower, *higher]), Some(*higher));
                assert_eq!(strongest_badge([*higher, *lower]), Some(*higher));
            }
        }
    }

    #[test]
    fn a_finished_tab_outranks_a_working_one_on_a_chip_though_not_on_a_tab() {
        let [working, done, ..] = badges_lowest_first();
        assert_eq!(strongest_badge([working, done]), Some(done));
        assert!(working.outranks(done), "the per-tab order is unchanged");
    }

    #[test]
    fn equal_badges_keep_the_first_and_no_badges_give_none() {
        let slow = ProgramStatusBadge::Working {
            progress: freminal_common::buffer_states::program_status::Progress::Percent(10),
        };
        let fast = ProgramStatusBadge::Working {
            progress: freminal_common::buffer_states::program_status::Progress::Percent(90),
        };
        assert_eq!(strongest_badge([slow, fast]), Some(slow));
        assert_eq!(strongest_badge([]), None);
    }

    #[test]
    fn any_badge_wins_over_the_bell_even_the_lowest_ranked() {
        for badge in badges_lowest_first() {
            assert_eq!(
                ChipAttention::of(Some(badge), TabBellDot::Shown),
                ChipAttention::Badge(badge)
            );
            assert_eq!(
                ChipAttention::of(Some(badge), TabBellDot::Hidden),
                ChipAttention::Badge(badge)
            );
        }
    }

    #[test]
    fn only_belled_tabs_show_the_bell_and_neither_shows_nothing() {
        assert_eq!(
            ChipAttention::of(None, TabBellDot::Shown),
            ChipAttention::Bell
        );
        assert_eq!(
            ChipAttention::of(None, TabBellDot::Hidden),
            ChipAttention::Quiet
        );
    }

    /// The attention of group 1's chip in `layout`, with the tabs at `belled`
    /// ringing the bell.
    fn chip_attention(layout: &[Option<u64>], belled: &[usize]) -> ChipAttention {
        chip_attention_with(layout, belled, Vec::new())
    }

    /// As [`chip_attention`], with the tabs in `reported` publishing a
    /// program-status record in the given state.
    fn chip_attention_with(
        layout: &[Option<u64>],
        belled: &[usize],
        reported: Vec<(
            usize,
            freminal_common::buffer_states::program_status::ReportedState,
        )>,
    ) -> ChipAttention {
        let mut tabs = manager_with(layout);
        for (index, state) in reported {
            let pane = tabs
                .iter()
                .nth(index)
                .and_then(|tab| tab.active_pane())
                .expect("a pane");
            crate::gui::test_support::publish_program_status(
                pane,
                vec![crate::gui::test_support::status_entry(state, 1)],
            );
        }
        force_collapse(&mut tabs, 1);
        for index in belled {
            tabs.iter_mut()
                .nth(*index)
                .and_then(|tab| tab.active_pane_mut())
                .expect("a pane")
                .bell_active = true;
        }
        let look = refresh_program_status(&mut tabs);
        let entries = StripEntries::build(
            &tabs,
            &look,
            || (&themes::CATPPUCCIN_MOCHA).into(),
            StripBuffers::default,
        );
        all(&entries)
            .into_iter()
            .find_map(|entry| match entry {
                StripEntry::Chip {
                    summary: Some(summary),
                    ..
                } => Some(summary.attention),
                _ => None,
            })
            .expect("the collapsed chip")
    }

    #[test]
    fn a_real_collapsed_group_ranks_real_records_in_the_chips_order_and_over_the_bell() {
        use freminal_common::buffer_states::program_status::{Progress, ReportedState};
        let working = || ReportedState::Working {
            progress: Progress::Indeterminate,
        };
        // Tab 0 is the active one, outside the group; tabs 1 and 2 are hidden.
        let layout = [None, Some(1), Some(1)];
        let done_first = vec![(1, ReportedState::Done), (2, working())];
        let working_first = vec![(1, working()), (2, ReportedState::Done)];
        for reported in [done_first, working_first] {
            assert_eq!(
                chip_attention_with(&layout, &[], reported),
                ChipAttention::Badge(ProgramStatusBadge::Done)
            );
        }
        // A belled tab and a working tab: the badge wins, in either order.
        for (belled, working_tab) in [(1, 2), (2, 1)] {
            assert_eq!(
                chip_attention_with(&layout, &[belled], vec![(working_tab, working())]),
                ChipAttention::Badge(ProgramStatusBadge::Working {
                    progress: Progress::Indeterminate
                })
            );
        }
    }

    #[test]
    fn a_real_collapsed_group_shows_the_bell_of_a_hidden_tab_or_nothing() {
        // Tab 0 is the active one, outside the group; tabs 1 and 2 are hidden.
        let layout = [None, Some(1), Some(1)];
        assert_eq!(chip_attention(&layout, &[2]), ChipAttention::Bell);
        assert_eq!(chip_attention(&layout, &[1, 2]), ChipAttention::Bell);
        assert_eq!(chip_attention(&layout, &[]), ChipAttention::Quiet);
    }

    #[test]
    fn only_a_collapsed_chip_carries_a_summary() {
        let (_tabs, entries) = entries_of(&[None, Some(0), Some(0), Some(1), None], &[1]);
        let summaries: Vec<Option<usize>> = all(&entries)
            .into_iter()
            .filter_map(|entry| match entry {
                StripEntry::Chip { summary, .. } => Some(summary.map(|s| s.count)),
                StripEntry::Tab { .. } => None,
            })
            .collect();
        assert_eq!(summaries, [None, Some(1)]);
    }

    #[test]
    fn a_group_tab_carries_its_groups_colours_and_an_ungrouped_one_does_not() {
        let (_tabs, entries) = entries_of(&[None, Some(0)], &[]);
        let Some(StripEntry::Tab { ink: first, .. }) = entries.entry(0) else {
            panic!("tab 0 is the first entry");
        };
        assert_eq!(first, None);
        let Some(StripEntry::Chip { ink: chip, .. }) = entries.entry(1) else {
            panic!("the chip follows tab 0");
        };
        let Some(StripEntry::Tab { ink: tab, .. }) = entries.entry(2) else {
            panic!("tab 1 follows the chip");
        };
        assert_eq!(tab, Some(chip));
    }

    #[test]
    fn a_groups_ink_is_its_chips_even_when_collapsed_and_absent_for_other_groups() {
        let (tabs, entries) = entries_of(&[None, Some(0), Some(1)], &[0]);
        for (raw, at) in [(0, 1), (1, 2)] {
            let Some(StripEntry::Chip { group, ink, .. }) = entries.entry(at) else {
                panic!("chip {raw} is at item {at}");
            };
            assert_eq!(group.raw(), raw);
            assert_eq!(entries.ink_of(group), Some(ink));
        }
        let missing = TabGroupId::from_raw(9);
        assert_eq!(entries.ink_of(missing), None);

        let (_tabs, plain) = entries_of(&[None, None], &[]);
        let any = tabs.groups().first().expect("a group").id;
        assert_eq!(plain.ink_of(any), None);
    }

    #[test]
    fn a_chip_is_held_between_the_chip_bounds() {
        assert!((chip_width(0.0) - CHIP_MIN_WIDTH).abs() < f32::EPSILON);
        assert!((chip_width(f32::NAN) - CHIP_MIN_WIDTH).abs() < f32::EPSILON);
        assert!((chip_width(50.0) - 50.0).abs() < f32::EPSILON);
        assert!((chip_width(1000.0) - TAB_MIN_WIDTH).abs() < f32::EPSILON);
    }

    #[test]
    fn measured_chips_reach_the_layout_with_the_gap_added() {
        let (_tabs, mut entries) = entries_of(&[None, Some(0)], &[]);
        entries.measure_chips(10.0, |_| 60.0);
        // One chip of 60 + 10 and two tabs at the minimum of 100 each: 270
        // fits everything, and the tabs share what the chip leaves.
        let layout = entries.layout(300.0, 0, 0, 100.0, 200.0);
        assert_eq!(layout.visible(), 0..3);
        assert!((layout.tab_width() - 115.0).abs() < 0.001);
        // Too narrow for all of it: something is left out.
        assert!(entries.layout(150.0, 0, 0, 100.0, 200.0).has_overflow());
    }

    #[test]
    fn a_plain_strip_lays_out_as_the_tab_layout_does() {
        let (_tabs, mut entries) = entries_of(&[None, None, None, None], &[]);
        entries.measure_chips(10.0, |_| panic!("a plain strip has no chips"));
        for width in [100.0, 350.0, 600.0, 1200.0] {
            assert_eq!(
                entries.layout(width, 2, 0, 100.0, 300.0),
                layout_tab_strip(width, 4, 2, 0, 100.0, 300.0)
            );
        }
    }

    #[test]
    fn the_buffers_are_handed_back_and_reused() {
        let (tabs, entries) = entries_of(&[Some(0), None], &[]);
        let buffers = entries.into_buffers().expect("a grouped strip has buffers");
        let capacity = buffers.entries.capacity();
        assert!(capacity > 0);
        let look = refresh_program_status(&mut manager_with(&[None]));
        let again = StripEntries::build(
            &tabs,
            &look,
            || (&themes::CATPPUCCIN_MOCHA).into(),
            || buffers,
        );
        let buffers = again.into_buffers().expect("still grouped");
        assert_eq!(buffers.entries.capacity(), capacity);
    }
}
