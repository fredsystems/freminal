// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Width and overflow layout of the tab strip.
//!
//! Without a bound, a tab was as wide as its label, so one long title pushed
//! every later tab, its close button and the `+` button past the panel edge,
//! where they were clipped and could not be reached. Bounding the width of each
//! tab keeps the strip inside the bar, and the tabs that do not fit even at the
//! minimum width are listed in an overflow menu instead of being clipped.
//!
//! [`layout_strip_items`] is the whole policy and is pure: it takes the width
//! the strip may use and the chips and tabs in it, and says how wide each tab is
//! and which items are shown. [`layout_tab_strip`] is the same for a strip of
//! tabs alone. Drawing the items is left to the caller.

use std::ops::Range;

use conv2::ConvUtil;
use freminal_common::gui_theme::UiFont;

/// Narrowest a tab is ever drawn with proportional chrome text, in egui points
/// (the whole tab: margins, close button and label). [`TabWidths`] has the
/// bounds for monospace text. Points are chrome units, scaled with the display and
/// untouched by terminal zoom.
///
/// Chosen so the label area holds about 12 average characters. Measured with
/// the proportional face the chrome uses (the bundled IBM Plex Sans), 13 pt:
/// the pangram "The quick brown fox jumps over the lazy dog" is 257.75 pt for
/// 43 characters, an average advance of 5.99 pt. Reserved beside the label, with
/// no status icons: tab frame 18 pt (8 pt margin plus a 1 pt stroke on each
/// side), 8 pt item spacing and the close button at 27.6 pt (its glyph plus
/// 10 pt padding on each side), 53.6 pt in the roomier of the two chrome
/// profiles. `125 - 53.6 = 71.4` pt, which is 11.9 characters.
pub(super) const TAB_MIN_WIDTH: f32 = 125.0;

/// Widest a tab is ever drawn with proportional chrome text, in egui points (the
/// whole tab: margins, close button and label). Scaled with the display, untouched by terminal zoom.
///
/// Chosen so the label area holds about 32 average characters, so a long title
/// cannot take more than this much of the bar. Measured as for
/// [`TAB_MIN_WIDTH`]: 5.99 pt per character and 53.6 pt reserved beside the
/// label, so `245 - 53.6 = 191.4` pt, which is 31.9 characters.
pub(super) const TAB_MAX_WIDTH: f32 = 245.0;

/// Widest the overflow menu is ever drawn with proportional chrome text, in egui
/// points (the whole entry: padding, bell icon, program-status badge icon and name). Scaled with the
/// display, untouched by terminal zoom.
///
/// The menu is as wide as its widest entry, between [`TAB_MAX_WIDTH`] and this,
/// and never wider than the window. Chosen so an entry holds about 64 average
/// characters of its font: twice what a tab shows, because the menu is where
/// a name that the strip cut is read in full, and it has no close button to
/// share the room with. Measured as for [`TAB_MIN_WIDTH`], on the entry the menu
/// lays out (a selectable button of the bell icon, the widest badge icon, the
/// name and the grow atom, in the menu popup's style) with the font of a menu
/// entry, which advances 5.99 pt per average character like the tab label: the
/// padding, the two icons and the gaps beside them take 31.25 pt, so
/// `412 - 31.25 = 380.75` pt, which is 63.5 characters. The guard test reads
/// both off a live button.
pub(super) const OVERFLOW_MENU_MAX_WIDTH: f32 = 412.0;

/// The bounds on how wide a tab and the overflow menu are drawn, in egui
/// points, for one kind of chrome typeface.
///
/// A monospace character is wider than the average proportional one, so the
/// bounds are wider with it: both hold the same number of characters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct TabWidths {
    /// Narrowest a tab is ever drawn; room for about 12 characters.
    pub(super) min: f32,
    /// Widest a tab is ever drawn; room for about 32 characters.
    pub(super) max: f32,
    /// Widest the overflow menu is ever drawn; room for about 64 characters.
    pub(super) overflow_menu_max: f32,
}

impl TabWidths {
    /// The bounds in proportional text.
    const PROPORTIONAL: Self = Self {
        min: TAB_MIN_WIDTH,
        max: TAB_MAX_WIDTH,
        overflow_menu_max: OVERFLOW_MENU_MAX_WIDTH,
    };

    /// The bounds in monospace text, measured the same way with the bundled
    /// `CaskaydiaCove` at 13 pt, which advances 7.62 pt per character. Only the
    /// name's room grows: what is reserved beside it is the same, so
    /// `142 - 53.6 = 88.4` pt is 11.6 characters, `295 - 53.6 = 241.4` pt is
    /// 31.7, and `518 - 31.25 = 486.75` pt is 63.9, in the roomier of the two
    /// chrome profiles.
    const MONOSPACE: Self = Self {
        min: 142.0,
        max: 295.0,
        overflow_menu_max: 518.0,
    };

    /// The bounds for chrome text in `font`.
    pub(super) const fn of(font: UiFont) -> Self {
        match font {
            UiFont::Proportional => Self::PROPORTIONAL,
            UiFont::Monospace => Self::MONOSPACE,
        }
    }

    /// Whether the bounds are positive and in order.
    const fn are_ordered(self) -> bool {
        self.min > 0.0 && self.min < self.max && self.max < self.overflow_menu_max
    }
}

const _: () = assert!(
    TabWidths::PROPORTIONAL.are_ordered() && TabWidths::MONOSPACE.are_ordered(),
    "a tab's bounds are positive and ordered, and the overflow menu may grow past a tab"
);

/// Narrowest a group chip is ever drawn, in egui points. Scaled with the
/// display, untouched by terminal zoom.
///
/// A chip is fixed at the width the caller measures from its text, and the
/// caller holds that width at or above this, so an empty or one-letter group
/// name still leaves a chip that can be clicked. It sits below
/// [`TAB_MIN_WIDTH`] because a chip carries a name and no close button. The
/// layout itself accepts any width.
pub(super) const CHIP_MIN_WIDTH: f32 = 24.0;

const _: () = assert!(
    CHIP_MIN_WIDTH > 0.0 && CHIP_MIN_WIDTH < TAB_MIN_WIDTH,
    "a chip is narrower than a tab"
);

/// One item of the tab strip, in strip order.
///
/// A chip is a group's label: a fixed width that the caller measures from its
/// text. A tab has no width of its own and takes the share the layout works
/// out for every shown tab.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum StripItem {
    /// A group chip of a fixed width, in the units `available` is given in.
    Chip { width: f32 },
    /// A tab, which takes the shared tab width.
    Tab,
}

/// How the tab strip is laid out: the width of every shown tab and which items
/// are shown.
///
/// The shown items are one contiguous run that always contains the active
/// item; every other item is overflowed and is reached through the overflow
/// menu.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct TabStripLayout {
    tab_width: f32,
    visible: Range<usize>,
    item_count: usize,
}

impl TabStripLayout {
    /// Width of each shown tab, in the units `available` was given in.
    pub(super) const fn tab_width(&self) -> f32 {
        self.tab_width
    }

    /// Indices of the shown items: a contiguous run.
    pub(super) fn visible(&self) -> Range<usize> {
        self.visible.clone()
    }

    /// Whether any item is left out of the strip.
    pub(super) const fn has_overflow(&self) -> bool {
        self.visible.end - self.visible.start < self.item_count
    }
}

/// What a run of items costs at the minimum tab width: the chips' widths and
/// the number of tabs, each of which is charged `min`.
#[derive(Debug, Clone, Copy)]
struct RunCost {
    chips: f32,
    tabs: usize,
}

impl RunCost {
    const EMPTY: Self = Self {
        chips: 0.0,
        tabs: 0,
    };

    /// This cost with `item` added.
    fn with(self, item: StripItem) -> Self {
        match item {
            StripItem::Chip { width } => Self {
                chips: self.chips + sane_width(width),
                tabs: self.tabs,
            },
            StripItem::Tab => Self {
                chips: self.chips,
                tabs: self.tabs + 1,
            },
        }
    }

    /// Whether the run fits in `available` with every tab at `min`.
    fn fits(self, available: f32, min: f32) -> bool {
        tab_count_f32(self.tabs).mul_add(min, self.chips) <= available
    }
}

/// A width the layout can use: non-finite and negative widths count as zero.
const fn sane_width(width: f32) -> f32 {
    if width.is_finite() {
        width.max(0.0)
    } else {
        0.0
    }
}

fn tab_count_f32(count: usize) -> f32 {
    count.approx_as::<f32>().unwrap_or(f32::MAX)
}

/// Lay out a strip of `tab_count` tabs in `available` width.
///
/// This is [`layout_strip_items`] for a strip with no chips; see it for the
/// rules. Here every shown tab gets an equal share of `available`, held between
/// `min` and `max`.
pub(super) fn layout_tab_strip(
    available: f32,
    tab_count: usize,
    active: usize,
    start_hint: usize,
    min: f32,
    max: f32,
) -> TabStripLayout {
    layout_by(
        available,
        tab_count,
        |_| StripItem::Tab,
        active,
        start_hint,
        min,
        max,
    )
}

/// Lay out a strip of `items` in `available` width.
///
/// Every shown tab gets an equal share of the room left after the shown chips,
/// held between `min` and `max`. When the chips and every tab at `min` fit,
/// everything is shown. Otherwise the shown items are one contiguous run that
/// holds `active_item`, so the item being used is never hidden, and the rest are
/// overflowed. The run always has at least one item, so only one is shown when
/// `available` is narrower than it, and never has all of them when there is
/// more than one.
///
/// The run is sticky. `start_hint` is where the run began last time. The run is
/// filled rightward from there for as long as the next item fits. While that
/// run still holds `active_item` it stays where it is, so choosing another
/// shown item never moves the strip under the pointer. Otherwise the run moves
/// by the least that brings `active_item` in: it starts at `active_item` when
/// that lies before the hint, and ends at it when it lies past the run. A run
/// that reaches the last item then slides left for as long as more items fit,
/// which also follows items being closed. A hint of 0 starts at the first item.
/// Feeding a layout's start back as the hint gives the same layout.
///
/// A non-finite or negative `available` counts as zero, as does any such chip
/// width, and an `active_item` past the last item counts as the last item.
pub(super) fn layout_strip_items(
    available: f32,
    items: &[StripItem],
    active_item: usize,
    start_hint: usize,
    min: f32,
    max: f32,
) -> TabStripLayout {
    layout_by(
        available,
        items.len(),
        |index| items.get(index).copied().unwrap_or(StripItem::Tab),
        active_item,
        start_hint,
        min,
        max,
    )
}

/// The layout of `item_count` items, the item at each index given by `item`.
fn layout_by(
    available: f32,
    item_count: usize,
    item: impl Fn(usize) -> StripItem,
    active: usize,
    start_hint: usize,
    min: f32,
    max: f32,
) -> TabStripLayout {
    let min = sane_width(min);
    let max = if max.is_finite() { max.max(min) } else { min };

    if item_count == 0 {
        return TabStripLayout {
            tab_width: max,
            visible: 0..0,
            item_count,
        };
    }

    let available = sane_width(available);
    let active = active.min(item_count - 1);

    let all = (0..item_count).fold(RunCost::EMPTY, |cost, index| cost.with(item(index)));
    if all.fits(available, min) {
        return TabStripLayout {
            tab_width: shared_width(available, all, min, max),
            visible: 0..item_count,
            item_count,
        };
    }

    // Past this point something does not fit. The run is held below every item
    // so that the overflow this branch is for never contradicts itself when
    // float rounding makes the last item look as if it fits. (With a single
    // item the one shown item is the whole strip.)
    let cap = (item_count - 1).max(1);
    let fill = Fill {
        item: &item,
        item_count,
        available,
        min,
        cap,
    };

    let mut start = start_hint.min(item_count - 1);
    if active < start {
        start = active;
    }
    let (mut end, mut cost) = fill.right(start, start + 1, RunCost::EMPTY.with(item(start)));

    if active >= end {
        // The run does not reach the active item: end it there, as full as it
        // can be, then fill rightward again with whatever room is left.
        (start, cost) = fill.left(active, active + 1, RunCost::EMPTY.with(item(active)));
        (end, cost) = fill.right(start, active + 1, cost);
    }

    if end == item_count {
        (start, cost) = fill.left(start, end, cost);
    }

    TabStripLayout {
        tab_width: shared_width(available, cost, min, max),
        visible: start..end,
        item_count,
    }
}

/// The width each tab of a run costing `cost` takes: the room left after the
/// chips, shared equally, between `min` and `max`.
fn shared_width(available: f32, cost: RunCost, min: f32, max: f32) -> f32 {
    if cost.tabs == 0 {
        return max;
    }
    ((available - cost.chips) / tab_count_f32(cost.tabs)).clamp(min, max)
}

/// The room and rules for growing a run of items.
struct Fill<'a, F: Fn(usize) -> StripItem> {
    item: &'a F,
    item_count: usize,
    available: f32,
    min: f32,
    /// Most items a run may hold.
    cap: usize,
}

impl<F: Fn(usize) -> StripItem> Fill<'_, F> {
    /// Grow the run `start..end`, which costs `cost`, rightward while the next
    /// item fits.
    fn right(&self, start: usize, mut end: usize, mut cost: RunCost) -> (usize, RunCost) {
        while end < self.item_count && end - start < self.cap {
            let next = cost.with((self.item)(end));
            if !next.fits(self.available, self.min) {
                break;
            }
            cost = next;
            end += 1;
        }
        (end, cost)
    }

    /// Grow the run `start..end`, which costs `cost`, leftward while the
    /// previous item fits. Returns the new start.
    fn left(&self, mut start: usize, end: usize, mut cost: RunCost) -> (usize, RunCost) {
        while start > 0 && end - start < self.cap {
            let next = cost.with((self.item)(start - 1));
            if !next.fits(self.available, self.min) {
                break;
            }
            cost = next;
            start -= 1;
        }
        (start, cost)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::chrome_style::apply_chrome_spacing;
    use crate::gui::fonts::{FontConfig, setup_font_files};
    use crate::gui::icons::ChromeIcon;
    use crate::gui::program_status_badge::ProgramStatusBadge;
    use freminal_common::buffer_states::program_status::{BlockedKind, Progress};
    use freminal_common::gui_theme::StyleProfile;

    const MIN: f32 = 100.0;
    const MAX: f32 = 300.0;

    fn layout(available: f32, tab_count: usize, active: usize) -> TabStripLayout {
        layout_tab_strip(available, tab_count, active, 0, MIN, MAX)
    }

    #[test]
    fn share_is_equal_between_the_bounds() {
        let l = layout(600.0, 4, 0);
        assert!((l.tab_width() - 150.0).abs() < f32::EPSILON);
        assert_eq!(l.visible(), 0..4);
        assert!(!l.has_overflow());
    }

    #[test]
    fn width_is_clamped_at_max_with_few_tabs() {
        let l = layout(1000.0, 2, 1);
        assert!((l.tab_width() - MAX).abs() < f32::EPSILON);
        assert_eq!(l.visible(), 0..2);
        assert!(!l.has_overflow());
    }

    #[test]
    fn share_exactly_at_a_bound_is_not_clamped_away() {
        assert!((layout(MAX * 3.0, 3, 0).tab_width() - MAX).abs() < f32::EPSILON);
        assert!((layout(MIN * 3.0, 3, 0).tab_width() - MIN).abs() < f32::EPSILON);
    }

    #[test]
    fn overflow_starts_exactly_when_count_times_min_exceeds_available() {
        let at_limit = layout(500.0, 5, 0);
        assert!(!at_limit.has_overflow(), "n * min == available fits");
        assert_eq!(at_limit.visible(), 0..5);
        assert!((at_limit.tab_width() - MIN).abs() < f32::EPSILON);

        let just_over = layout(499.9, 5, 0);
        assert!(just_over.has_overflow(), "n * min > available overflows");
        assert_eq!(just_over.visible(), 0..4);

        let just_under = layout(500.1, 5, 0);
        assert!(!just_under.has_overflow());
    }

    #[test]
    fn overflow_shows_as_many_tabs_as_fit_and_fills_the_strip() {
        let l = layout(450.0, 5, 0);
        assert_eq!(l.visible(), 0..4);
        assert!((l.tab_width() - 112.5).abs() < f32::EPSILON);
        assert!(l.has_overflow(), "tab 4 is left out");
    }

    #[test]
    fn overflowing_tabs_are_never_narrower_than_min() {
        for available in [0.0, 1.0, 99.9, 100.0, 250.0, 299.9, 450.0, 899.0] {
            let l = layout(available, 9, 4);
            assert!(l.tab_width() >= MIN, "available {available}");
        }
    }

    #[test]
    fn active_tab_is_visible_at_the_start() {
        let l = layout(350.0, 10, 0);
        assert_eq!(l.visible(), 0..3);
        assert!(l.visible().contains(&0));
    }

    #[test]
    fn active_tab_is_visible_in_the_middle() {
        let l = layout(350.0, 10, 5);
        assert_eq!(l.visible(), 3..6);
        assert!(l.visible().contains(&5));
        assert!(l.has_overflow(), "tabs on both sides are left out");
    }

    #[test]
    fn active_tab_is_visible_at_the_end() {
        let l = layout(350.0, 10, 9);
        assert_eq!(l.visible(), 7..10);
        assert!(l.visible().contains(&9));
    }

    #[test]
    fn active_tab_inside_the_first_run_keeps_the_run_at_the_start() {
        let l = layout(350.0, 10, 2);
        assert_eq!(l.visible(), 0..3);
    }

    #[test]
    fn every_active_tab_is_visible_and_the_shown_run_is_consistent_with_overflow() {
        for tab_count in 1..=12 {
            for available in [0.0, 90.0, 100.0, 199.0, 350.0, 799.0, 1200.0, 5000.0] {
                for active in 0..tab_count {
                    let l = layout(available, tab_count, active);
                    let case = format!("{tab_count} tabs, {available} wide, active {active}");
                    let run = l.visible();
                    assert!(run.contains(&active), "the active tab is shown: {case}");
                    assert!(
                        run.start < run.end && run.end <= tab_count,
                        "a non-empty run inside the tabs: {case}"
                    );
                    assert_eq!(
                        l.has_overflow(),
                        run.len() < tab_count,
                        "overflow exactly when the run leaves tabs out: {case}"
                    );
                }
            }
        }
    }

    #[test]
    fn no_tabs_show_nothing() {
        let l = layout(800.0, 0, 0);
        assert_eq!(l.visible(), 0..0);
        assert!(!l.has_overflow());
        assert!((l.tab_width() - MAX).abs() < f32::EPSILON);
    }

    #[test]
    fn one_tab_is_never_overflowed() {
        let wide = layout(800.0, 1, 0);
        assert_eq!(wide.visible(), 0..1);
        assert!((wide.tab_width() - MAX).abs() < f32::EPSILON);

        let narrow = layout(10.0, 1, 0);
        assert_eq!(narrow.visible(), 0..1);
        assert!(!narrow.has_overflow());
        assert!((narrow.tab_width() - MIN).abs() < f32::EPSILON);
    }

    #[test]
    fn width_smaller_than_one_minimum_tab_shows_only_the_active_tab() {
        let l = layout(40.0, 5, 3);
        assert_eq!(l.visible(), 3..4);
        assert!((l.tab_width() - MIN).abs() < f32::EPSILON);
        assert!(l.has_overflow(), "the other four tabs are left out");
    }

    #[test]
    fn unusable_available_width_counts_as_zero() {
        for available in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -50.0, 0.0] {
            let l = layout(available, 4, 2);
            assert_eq!(l.visible(), 2..3, "available {available}");
            assert!((l.tab_width() - MIN).abs() < f32::EPSILON);
        }
    }

    #[test]
    fn active_past_the_last_tab_counts_as_the_last_tab() {
        let l = layout(350.0, 10, 99);
        assert_eq!(l.visible(), 7..10);
    }

    fn sticky(available: f32, tab_count: usize, active: usize, hint: usize) -> TabStripLayout {
        layout_tab_strip(available, tab_count, active, hint, MIN, MAX)
    }

    #[test]
    fn a_run_that_still_holds_the_active_tab_stays_where_it_was() {
        // Three tabs fit. The run 4..7 holds every active tab from 4 to 6, so
        // none of them moves it.
        for active in 4..7 {
            assert_eq!(sticky(350.0, 10, active, 4).visible(), 4..7, "{active}");
        }
    }

    #[test]
    fn a_fresh_hint_of_zero_matches_the_first_run_or_the_run_ending_at_active() {
        assert_eq!(sticky(350.0, 10, 1, 0).visible(), 0..3);
        assert_eq!(sticky(350.0, 10, 5, 0).visible(), 3..6);
        assert_eq!(sticky(350.0, 10, 9, 0).visible(), 7..10);
    }

    #[test]
    fn the_run_scrolls_by_the_least_to_the_left() {
        // Run 4..7; the active tab is before it, so the run starts there.
        assert_eq!(sticky(350.0, 10, 3, 4).visible(), 3..6);
        assert_eq!(sticky(350.0, 10, 0, 4).visible(), 0..3);
    }

    #[test]
    fn the_run_scrolls_by_the_least_to_the_right() {
        // Run 4..7; the active tab is past it, so the run ends there.
        assert_eq!(sticky(350.0, 10, 7, 4).visible(), 5..8);
        assert_eq!(sticky(350.0, 10, 9, 4).visible(), 7..10);
    }

    #[test]
    fn a_run_past_the_end_after_tabs_are_closed_slides_back() {
        // The hint was 7 with ten tabs; now there are five, and tab 4 is active.
        assert_eq!(sticky(350.0, 5, 4, 7).visible(), 2..5);
        // The active tab is still inside the old run's start, but the run
        // cannot run past the last tab.
        assert_eq!(sticky(350.0, 6, 5, 5).visible(), 3..6);
        // A hint far past every tab is harmless.
        assert_eq!(sticky(350.0, 5, 1, usize::MAX).visible(), 1..4);
    }

    #[test]
    fn a_sticky_run_always_holds_the_active_tab_and_stays_inside_the_tabs() {
        for tab_count in 1..=10 {
            for available in [0.0, 150.0, 350.0, 799.0] {
                for active in 0..tab_count {
                    for hint in 0..=tab_count + 1 {
                        let run = sticky(available, tab_count, active, hint).visible();
                        let case = format!("{tab_count} tabs, {available}, {active}, hint {hint}");
                        assert!(run.contains(&active), "holds the active tab: {case}");
                        assert!(run.end <= tab_count, "inside the tabs: {case}");
                    }
                }
            }
        }
    }

    /// `available` values a hair under `count * min`, where `available / min`
    /// rounds up to `count`.
    fn hairline_widths(count: usize, min: f32) -> Vec<f32> {
        let count_f = f32::from(u16::try_from(count).expect("a small count"));
        let full = count_f * min;
        let mut widths = Vec::new();
        let mut bits = full.to_bits();
        for _ in 0..64 {
            bits -= 1;
            let available = f32::from_bits(bits);
            if available < full && (available / min).floor() >= count_f {
                widths.push(available);
            }
        }
        widths
    }

    #[test]
    fn a_width_a_hair_under_count_times_min_still_overflows() {
        let mut found = 0;
        for count in 2..=12 {
            for min in [MIN, 125.0, 0.1, 33.3] {
                for available in hairline_widths(count, min) {
                    found += 1;
                    let l = layout_tab_strip(available, count, 0, 0, min, MAX);
                    assert!(
                        l.has_overflow() && l.visible().len() == count - 1,
                        "{count} tabs of at least {min} in {available}: shown {:?}",
                        l.visible()
                    );
                }
            }
        }
        assert!(found > 0, "the division did round up for some width");
    }

    #[test]
    fn max_below_min_is_raised_to_min() {
        let l = layout_tab_strip(1000.0, 2, 0, 0, 100.0, 50.0);
        assert!((l.tab_width() - 100.0).abs() < f32::EPSILON);
    }

    const CHIP_WIDTHS: [f32; 3] = [0.0, CHIP_MIN_WIDTH, 400.0];

    fn strip(available: f32, items: &[StripItem], active: usize, hint: usize) -> TabStripLayout {
        layout_strip_items(available, items, active, hint, MIN, MAX)
    }

    /// The strip whose items are the digits of `code` in base 4 (`count` of
    /// them): 0 is a tab, 1 to 3 are chips of the widths in `CHIP_WIDTHS`.
    fn items_from(mut code: usize, count: usize) -> Vec<StripItem> {
        let mut items = Vec::new();
        for _ in 0..count {
            items.push(match code % 4 {
                0 => StripItem::Tab,
                digit => StripItem::Chip {
                    width: CHIP_WIDTHS[digit - 1],
                },
            });
            code /= 4;
        }
        items
    }

    fn for_each_strip(mut check: impl FnMut(&[StripItem], f32, &str)) {
        for count in 0..=5_usize {
            for code in 0..4_usize.pow(u32::try_from(count).unwrap_or(0)) {
                let items = items_from(code, count);
                for available in [0.0, 30.0, 99.0, 180.0, 350.0, 520.0, 900.0, 5000.0] {
                    check(&items, available, &format!("{items:?} in {available}"));
                }
            }
        }
    }

    fn run_cost(items: &[StripItem], run: Range<usize>, tab_width: f32) -> f32 {
        items[run]
            .iter()
            .map(|item| match item {
                StripItem::Chip { width } => *width,
                StripItem::Tab => tab_width,
            })
            .sum()
    }

    #[test]
    fn a_chip_and_three_tabs_that_all_fit_share_the_rest() {
        let items = [
            StripItem::Chip { width: 50.0 },
            StripItem::Tab,
            StripItem::Tab,
            StripItem::Tab,
        ];
        let l = strip(650.0, &items, 2, 0);
        assert_eq!(l.visible(), 0..4);
        assert!(!l.has_overflow());
        assert!((l.tab_width() - 200.0).abs() < f32::EPSILON);
    }

    #[test]
    fn a_collapsed_group_is_a_chip_that_takes_no_tab_share() {
        // Chip, a collapsed group's chip, then two tabs: 40 + 30 + 2 * 100.
        let items = [
            StripItem::Chip { width: 40.0 },
            StripItem::Chip { width: 30.0 },
            StripItem::Tab,
            StripItem::Tab,
        ];
        let l = strip(270.0, &items, 3, 0);
        assert_eq!(l.visible(), 0..4);
        assert!((l.tab_width() - 100.0).abs() < f32::EPSILON);

        // One short of fitting: the run holds the active tab, ends there, and
        // takes as much as fits to its left.
        let l = strip(269.0, &items, 3, 0);
        assert_eq!(l.visible(), 1..4);
        assert!(l.has_overflow());
    }

    /// The earlier all-tabs layout, kept as an oracle so that generalising the
    /// layout to chips cannot change any all-tabs result. Returns the tab width
    /// and the shown run.
    fn reference_layout(
        available: f32,
        tab_count: usize,
        active: usize,
        start_hint: usize,
        min: f32,
        max: f32,
    ) -> (f32, Range<usize>) {
        let min = if min.is_finite() { min.max(0.0) } else { 0.0 };
        let max = if max.is_finite() { max.max(min) } else { min };

        if tab_count == 0 {
            return (max, 0..0);
        }

        let available = if available.is_finite() {
            available.max(0.0)
        } else {
            0.0
        };
        let active = active.min(tab_count - 1);
        let count_f = tab_count.approx_as::<f32>().unwrap_or(f32::MAX);

        if count_f * min <= available {
            return ((available / count_f).clamp(min, max), 0..tab_count);
        }

        let fits = (available / min)
            .floor()
            .approx_as::<usize>()
            .unwrap_or(1)
            .min(tab_count - 1)
            .max(1);
        let start = reference_run_start(start_hint, fits, active, tab_count);
        let shown_f = fits.approx_as::<f32>().unwrap_or(f32::MAX);

        ((available / shown_f).clamp(min, max), start..(start + fits))
    }

    fn reference_run_start(hint: usize, fits: usize, active: usize, tab_count: usize) -> usize {
        let start = if active < hint {
            active
        } else if active >= hint.saturating_add(fits) {
            active + 1 - fits
        } else {
            hint
        };
        start.min(tab_count - fits)
    }

    #[test]
    fn strip_of_tabs_alone_matches_the_reference_layout() {
        let mut widths = vec![
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
            -5.0,
            0.0,
            1.0,
            MIN - 0.5,
            MIN,
            f32::MAX,
            1.0e9,
        ];
        for multiple in [1.0_f32, 2.0, 3.0, 7.0, 12.0, 40.0, 41.0] {
            let exact = multiple * MIN;
            widths.extend([
                exact,
                f32::from_bits(exact.to_bits() - 1),
                f32::from_bits(exact.to_bits() + 1),
                0.5_f32.mul_add(MIN, exact),
            ]);
        }
        for count in 0..=40_usize {
            for &available in &widths {
                for active in 0..=count.max(1) {
                    for hint in 0..=count + 2 {
                        let (width, run) =
                            reference_layout(available, count, active, hint, MIN, MAX);
                        let got = layout_tab_strip(available, count, active, hint, MIN, MAX);
                        let case = format!("{count} tabs, {available}, {active}, hint {hint}");
                        assert_eq!(got.visible(), run, "{case}");
                        assert!(
                            got.tab_width().to_bits() == width.to_bits(),
                            "{case}: {} against {width}",
                            got.tab_width()
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn the_active_item_is_always_shown_and_the_run_is_never_empty_nor_everything() {
        for_each_strip(|items, available, case| {
            for active in 0..items.len() {
                let l = strip(available, items, active, 0);
                let run = l.visible();
                assert!(run.contains(&active), "active {active} shown: {case}");
                assert!(run.start < run.end && run.end <= items.len(), "{case}");
                assert_eq!(l.has_overflow(), run.len() < items.len(), "{case}");
                if items.len() > 1 && l.has_overflow() {
                    assert!(
                        run.len() < items.len(),
                        "never all when overflowing: {case}"
                    );
                }
            }
        });
    }

    #[test]
    fn a_shown_run_fits_and_everything_shows_when_everything_fits_at_min() {
        for_each_strip(|items, available, case| {
            let chips: f32 = items
                .iter()
                .map(|item| match item {
                    StripItem::Chip { width } => *width,
                    StripItem::Tab => 0.0,
                })
                .sum();
            let tabs = items.iter().filter(|i| **i == StripItem::Tab).count();
            let fits_at_min =
                tabs.approx_as::<f32>().unwrap_or(0.0).mul_add(MIN, chips) <= available;
            for active in 0..items.len() {
                let l = strip(available, items, active, 0);
                if fits_at_min {
                    assert_eq!(l.visible(), 0..items.len(), "{case}");
                } else if l.visible().len() > 1 {
                    let used = run_cost(items, l.visible(), l.tab_width());
                    assert!(used <= available + 0.01, "{used} fits: {case}");
                }
            }
        });
    }

    #[test]
    fn the_tab_width_stays_between_the_bounds() {
        for_each_strip(|items, available, case| {
            for active in 0..items.len() {
                let width = strip(available, items, active, 0).tab_width();
                assert!((MIN..=MAX).contains(&width), "{width}: {case}");
            }
        });
    }

    #[test]
    fn feeding_the_start_back_gives_the_same_layout() {
        for_each_strip(|items, available, case| {
            for active in 0..items.len() {
                for hint in 0..=items.len() {
                    let first = strip(available, items, active, hint);
                    let again = strip(available, items, active, first.visible().start);
                    assert_eq!(first, again, "active {active}, hint {hint}: {case}");
                }
            }
        });
    }

    #[test]
    fn moving_the_active_item_by_one_moves_the_run_by_the_least() {
        for_each_strip(|items, available, case| {
            for active in 0..items.len() {
                for hint in 0..items.len() {
                    let old = strip(available, items, active, hint);
                    let run = old.visible();
                    if active + 1 < items.len() {
                        let new = strip(available, items, active + 1, run.start);
                        if run.contains(&(active + 1)) {
                            assert_eq!(new.visible(), run, "stays: {case}");
                        } else {
                            assert!(new.visible().start >= run.start, "only right: {case}");
                        }
                    }
                    if active > 0 {
                        let new = strip(available, items, active - 1, run.start);
                        if run.contains(&(active - 1)) {
                            assert_eq!(new.visible(), run, "stays: {case}");
                        } else {
                            assert_eq!(new.visible().start, active - 1, "starts there: {case}");
                        }
                    }
                }
            }
        });
    }

    #[test]
    fn unusable_widths_never_panic_and_still_show_the_active_item() {
        let bad = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -5.0, f32::MAX];
        for width in bad {
            let items = [
                StripItem::Chip { width },
                StripItem::Tab,
                StripItem::Chip { width },
                StripItem::Tab,
            ];
            for available in [width, 0.0, 300.0] {
                for active in 0..items.len() {
                    let l = strip(available, &items, active, 0);
                    assert!(l.visible().contains(&active), "{width} in {available}");
                    assert!(l.tab_width().is_finite());
                }
            }
        }
    }

    #[test]
    fn no_items_show_nothing() {
        let l = strip(800.0, &[], 0, 0);
        assert_eq!(l.visible(), 0..0);
        assert!(!l.has_overflow());
    }

    /// Width of `text` at 13 pt in the chrome font of the live style, in points.
    fn label_width(ui: &egui::Ui, text: &str) -> f32 {
        let family = egui::TextStyle::Button.resolve(ui.style()).family;
        ui.painter()
            .layout_no_wrap(
                text.to_owned(),
                egui::FontId::new(13.0, family),
                egui::Color32::WHITE,
            )
            .size()
            .x
    }

    /// Width the tab reserves beside its label, in the chrome profile `profile`:
    /// the frame (8 pt margin and the stroke, each side), the item spacing and
    /// the close button, measured as the tab draws them.
    fn reserved_width(profile: StyleProfile) -> f32 {
        let theme = profile.defaults();
        let ctx = egui::Context::default();
        let _ = setup_font_files(
            &ctx,
            &FontConfig {
                user_font: None,
                enable_emoji_fallback: false,
                enable_system_last_resort: false,
            },
        );
        ctx.global_style_mut(|style| apply_chrome_spacing(style, &theme));

        let mut close_width = 0.0;
        let mut item_spacing = 0.0;
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            ui.horizontal(|ui| {
                close_width = ui.small_button(ChromeIcon::Close.rich_text()).rect.width();
                item_spacing = ui.spacing().item_spacing.x;
            });
        });
        output.drop_without_applying_deltas();

        let frame = 2.0 * (8.0 + theme.stroke_width.max(1.0));
        frame + item_spacing + close_width
    }

    /// Average advance of the 13 pt chrome font of `profile` over mixed-case
    /// English text, in points per character.
    fn average_advance(profile: StyleProfile) -> f32 {
        const TEXT: &str = "The quick brown fox jumps over the lazy dog";
        let ctx = egui::Context::default();
        let _ = setup_font_files(
            &ctx,
            &FontConfig {
                user_font: None,
                enable_emoji_fallback: false,
                enable_system_last_resort: false,
            },
        );
        ctx.global_style_mut(|style| apply_chrome_spacing(style, &profile.defaults()));
        let mut width = 0.0;
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            width = label_width(ui, TEXT);
        });
        output.drop_without_applying_deltas();
        width / TEXT.chars().count().approx_as::<f32>().unwrap_or(1.0)
    }

    /// Width a menu entry reserves beside its name, and the average advance of
    /// the font it draws the name in, under the chrome profile `profile`.
    /// Measured on the entry the menu lays out: a selectable button with the
    /// bell icon, the widest program-status badge icon the menu can draw and
    /// the name, the widest entry, in the menu popup's style.
    fn menu_entry_metrics(profile: StyleProfile) -> (f32, f32) {
        const TEXT: &str = "The quick brown fox jumps over the lazy dog";
        let theme = profile.defaults();
        let ctx = egui::Context::default();
        let _ = setup_font_files(
            &ctx,
            &FontConfig {
                user_font: None,
                enable_emoji_fallback: false,
                enable_system_last_resort: false,
            },
        );
        // The style the menu's entries are drawn in: the chrome spacing under
        // the menu popup's own style.
        ctx.global_style_mut(|style| {
            apply_chrome_spacing(style, &theme);
            egui::containers::menu::menu_style(style);
        });

        let mut result = (0.0, 1.0);
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            // The entry the menu draws: a selectable button of the bell icon,
            // a badge icon, the name and the grow atom, one probe per badge
            // icon so the widest counts, laid out in a sizing pass with room
            // for a name wider than the maximum so it is never cut.
            let room = egui::Rect::from_min_size(
                ui.next_widget_position(),
                egui::vec2(
                    2.0 * TabWidths::of(theme.ui_font).overflow_menu_max,
                    ui.spacing().interact_size.y,
                ),
            );
            let builder = egui::UiBuilder::new()
                .id_salt("menu_entry_guard_probe")
                .max_rect(room)
                .layout(egui::Layout::left_to_right(egui::Align::Center))
                .sizing_pass()
                .invisible();
            let mut probe = ui.new_child(builder);
            let mut entry = 0.0_f32;
            for badge_icon in [
                ProgramStatusBadge::Working {
                    progress: Progress::Indeterminate,
                },
                ProgramStatusBadge::Blocked { kind: None },
                ProgramStatusBadge::Blocked {
                    kind: Some(BlockedKind::Question),
                },
                ProgramStatusBadge::Blocked {
                    kind: Some(BlockedKind::Permission),
                },
                ProgramStatusBadge::Blocked {
                    kind: Some(BlockedKind::Auth),
                },
                ProgramStatusBadge::Done,
                ProgramStatusBadge::Error,
            ]
            .map(ProgramStatusBadge::icon)
            {
                let mut atoms = egui::Atoms::default();
                atoms.push_right(ChromeIcon::Bell.rich_text());
                atoms.push_right(badge_icon.rich_text());
                atoms.push_right(TEXT);
                atoms.push_right(egui::Atom::grow());
                let button =
                    egui::Button::selectable(false, atoms).wrap_mode(egui::TextWrapMode::Extend);
                entry = entry.max(probe.add(button).rect.width());
            }
            let name = egui::WidgetText::from(TEXT)
                .into_galley(
                    ui,
                    Some(egui::TextWrapMode::Extend),
                    f32::INFINITY,
                    egui::TextStyle::Button,
                )
                .size()
                .x;
            let advance = name / TEXT.chars().count().approx_as::<f32>().unwrap_or(1.0);
            result = (entry - name, advance);
        });
        output.drop_without_applying_deltas();
        result
    }

    /// The menu maximum is written in points but chosen in characters, like
    /// the tab bounds: a font or padding change that moves it off target must
    /// fail here.
    #[test]
    fn menu_maximum_holds_the_intended_number_of_characters_of_the_menu_font() {
        for profile in [StyleProfile::Modern, StyleProfile::Retro] {
            let (reserved, advance) = menu_entry_metrics(profile);
            let widths = TabWidths::of(profile.defaults().ui_font);
            let chars = (widths.overflow_menu_max - reserved) / advance;
            assert!(
                (62.0..=66.0).contains(&chars),
                "{profile:?}: the menu maximum holds {chars} characters \
                 (reserved {reserved}, advance {advance})"
            );
        }
    }

    /// The bounds are written in points but chosen in characters. A font or
    /// chrome-geometry change that moves them off target must fail here, not
    /// silently leave tabs that show half the title they were meant to.
    #[test]
    fn bounds_hold_the_intended_number_of_characters_of_the_chrome_font() {
        for profile in [StyleProfile::Modern, StyleProfile::Retro] {
            let advance = average_advance(profile);
            let widths = TabWidths::of(profile.defaults().ui_font);
            let label_area = |width: f32| width - reserved_width(profile);
            let min_chars = label_area(widths.min) / advance;
            let max_chars = label_area(widths.max) / advance;
            assert!(
                (11.0..=13.0).contains(&min_chars),
                "{profile:?}: minimum holds {min_chars} characters"
            );
            assert!(
                (30.0..=34.0).contains(&max_chars),
                "{profile:?}: maximum holds {max_chars} characters"
            );
        }
    }
}
