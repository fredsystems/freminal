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
//! [`layout_tab_strip`] is the whole policy and is pure: it takes the width the
//! strip may use and the tab count, and says how wide each tab is and which of
//! them are shown. Drawing the tabs is left to the caller.

use std::ops::Range;

use conv2::ConvUtil;

/// Narrowest a tab is ever drawn, in egui points (the whole tab: margins, close
/// button and label). Points are chrome units, scaled with the display and
/// untouched by terminal zoom.
///
/// Chosen so the label area holds about 12 average characters. Measured with
/// the egui proportional face the chrome uses (egui's built-in Ubuntu-Light;
/// freminal only changes the monospace family), 13 pt: the pangram "The quick
/// brown fox jumps over the lazy dog" is 256.9 pt for 43 characters, an
/// average advance of 5.97 pt; file-path and prompt-like titles measure 5.86 to
/// 5.97 pt. Reserved beside the label, with no status icons: tab frame 18 pt
/// (8 pt margin plus a 1 pt stroke on each side), 8 pt item spacing and the
/// close button at 27.6 pt (its glyph plus 10 pt padding on each side), 53.6 pt
/// in the roomier of the two chrome profiles. `125 - 53.6 = 71.4` pt, which is
/// 11.96 characters.
pub(super) const TAB_MIN_WIDTH: f32 = 125.0;

/// Widest a tab is ever drawn, in egui points (the whole tab: margins, close
/// button and label). Scaled with the display, untouched by terminal zoom.
///
/// Chosen so the label area holds about 32 average characters, so a long title
/// cannot take more than this much of the bar. Measured as for
/// [`TAB_MIN_WIDTH`]: 5.97 pt per character and 53.6 pt reserved beside the
/// label, so `245 - 53.6 = 191.4` pt, which is 32.1 characters.
pub(super) const TAB_MAX_WIDTH: f32 = 245.0;

/// Widest the overflow menu is ever drawn, in egui points (the whole entry:
/// padding, bell icon, program-status badge icon and name). Scaled with the
/// display, untouched by terminal zoom.
///
/// The menu is as wide as its widest entry, between [`TAB_MAX_WIDTH`] and this,
/// and never wider than the window. Chosen so an entry holds about 64 average
/// characters of its font: twice what a tab shows, because the menu is where
/// a name that the strip cut is read in full, and it has no close button to
/// share the room with. Measured as for [`TAB_MIN_WIDTH`], on the entry the menu
/// lays out (a selectable button of the bell icon, the widest badge icon, the
/// name and the grow atom, in the menu popup's style) with the font of a menu
/// entry, which advances 5.97 pt per average character like the tab label: the
/// padding, the two icons and the gaps beside them take 31.25 pt, so
/// `412 - 31.25 = 380.75` pt, which is 63.7 characters. The guard test reads
/// both off a live button.
pub(super) const OVERFLOW_MENU_MAX_WIDTH: f32 = 412.0;

const _: () = assert!(
    OVERFLOW_MENU_MAX_WIDTH > TAB_MAX_WIDTH,
    "the overflow menu may grow past the width of a tab"
);

const _: () = assert!(
    TAB_MIN_WIDTH > 0.0 && TAB_MIN_WIDTH < TAB_MAX_WIDTH,
    "the tab width bounds must be positive and ordered"
);

/// How the tab strip is laid out: the width of every shown tab and which tabs
/// are shown.
///
/// The shown tabs are one contiguous run that always contains the active tab;
/// every other tab is overflowed and is reached through the overflow menu.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct TabStripLayout {
    tab_width: f32,
    visible: Range<usize>,
    tab_count: usize,
}

impl TabStripLayout {
    /// Width of each shown tab, in the units `available` was given in.
    pub(super) const fn tab_width(&self) -> f32 {
        self.tab_width
    }

    /// Indices of the shown tabs: a contiguous run.
    pub(super) fn visible(&self) -> Range<usize> {
        self.visible.clone()
    }

    /// Whether any tab is left out of the strip.
    pub(super) const fn has_overflow(&self) -> bool {
        self.visible.end - self.visible.start < self.tab_count
    }
}

/// Lay out a strip of `tab_count` tabs in `available` width.
///
/// Every shown tab gets an equal share of `available`, held between `min` and
/// `max`. When even the minimum width does not fit all the tabs, as many as fit
/// at the minimum are shown and the rest are overflowed. The run of shown tabs
/// always contains `active`, so the tab being used is never hidden. Only one
/// tab is ever shown when `available` is narrower than `min`, because the
/// active tab must stay reachable.
///
/// The run is sticky. `start_hint` is where the run began last time. While the
/// run from there still holds `active` it stays where it is, so choosing
/// another shown tab never moves the strip under the pointer. Otherwise the
/// run moves by the least that brings `active` in: it starts at `active` when
/// `active` lies before it, and ends at `active` when `active` lies past it.
/// The run is then slid back inside the tabs, which also follows tabs being
/// closed. A hint of 0 starts at the first tab.
///
/// A non-finite or negative `available` counts as zero, and an `active` past
/// the last tab counts as the last tab.
pub(super) fn layout_tab_strip(
    available: f32,
    tab_count: usize,
    active: usize,
    start_hint: usize,
    min: f32,
    max: f32,
) -> TabStripLayout {
    let min = if min.is_finite() { min.max(0.0) } else { 0.0 };
    let max = if max.is_finite() { max.max(min) } else { min };

    if tab_count == 0 {
        return TabStripLayout {
            tab_width: max,
            visible: 0..0,
            tab_count,
        };
    }

    let available = if available.is_finite() {
        available.max(0.0)
    } else {
        0.0
    };
    let active = active.min(tab_count - 1);
    let count_f = tab_count.approx_as::<f32>().unwrap_or(f32::MAX);

    if count_f * min <= available {
        return TabStripLayout {
            tab_width: (available / count_f).clamp(min, max),
            visible: 0..tab_count,
            tab_count,
        };
    }

    // Past this point `count * min > available >= 0`, so `min` is positive. At
    // least one tab is shown even when `available` is narrower than `min`.
    //
    // The division can round up to `tab_count` when `available` is a hair
    // short of `tab_count * min`, so the count is held below `tab_count`:
    // everything fitting would contradict the overflow this branch is for.
    // (With a single tab the one shown tab is the whole strip.)
    let fits = (available / min)
        .floor()
        .approx_as::<usize>()
        .unwrap_or(1)
        .min(tab_count - 1)
        .max(1);
    let start = sticky_run_start(start_hint, fits, active, tab_count);
    let visible = start..(start + fits);
    let shown_f = fits.approx_as::<f32>().unwrap_or(f32::MAX);

    TabStripLayout {
        tab_width: (available / shown_f).clamp(min, max),
        visible,
        tab_count,
    }
}

/// Where a run of `fits` tabs starts: at `hint` while the run holds `active`,
/// else moved by the least that brings `active` in, and always inside
/// `0..tab_count`. `fits` is at least 1 and at most `tab_count`, and `active`
/// is below `tab_count`.
fn sticky_run_start(hint: usize, fits: usize, active: usize, tab_count: usize) -> usize {
    let start = if active < hint {
        active
    } else if active >= hint.saturating_add(fits) {
        active + 1 - fits
    } else {
        hint
    };
    start.min(tab_count - fits)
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

    /// Width of `text` in the 13 pt proportional chrome font, in points.
    fn label_width(ui: &egui::Ui, text: &str) -> f32 {
        ui.painter()
            .layout_no_wrap(
                text.to_owned(),
                egui::FontId::proportional(13.0),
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

    /// Average advance of the 13 pt proportional chrome font over mixed-case
    /// English text, in points per character.
    fn average_advance() -> f32 {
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
                egui::vec2(2.0 * OVERFLOW_MENU_MAX_WIDTH, ui.spacing().interact_size.y),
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
            let chars = (OVERFLOW_MENU_MAX_WIDTH - reserved) / advance;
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
        let advance = average_advance();
        for profile in [StyleProfile::Modern, StyleProfile::Retro] {
            let label_area = |width: f32| width - reserved_width(profile);
            let min_chars = label_area(TAB_MIN_WIDTH) / advance;
            let max_chars = label_area(TAB_MAX_WIDTH) / advance;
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
