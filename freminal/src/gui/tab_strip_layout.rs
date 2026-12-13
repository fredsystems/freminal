// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Width and overflow layout of the tab strip.
//!
//! A tab is as wide as its label, so one long title pushes every later tab, its
//! close button and the `+` button past the panel edge, where they are clipped
//! and cannot be reached. Bounding the width of each tab keeps the strip inside
//! the bar, and the tabs that do not fit even at the minimum width are listed in
//! an overflow menu instead of being clipped.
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

const _: () = assert!(
    TAB_MIN_WIDTH > 0.0 && TAB_MIN_WIDTH < TAB_MAX_WIDTH,
    "the tab width bounds must be positive and ordered"
);

/// How the tab strip is laid out: the width of every shown tab and which tabs
/// are shown.
///
/// The shown tabs are one contiguous run that always contains the active tab;
/// every other tab is overflowed and belongs in the overflow menu.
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

    /// Whether the tab at `index` is shown in the strip.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "read by the overflow menu, which is not drawn yet"
        )
    )]
    pub(super) fn is_visible(&self, index: usize) -> bool {
        self.visible.contains(&index)
    }

    /// Whether any tab is left out of the strip.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "read by the overflow menu, which is not drawn yet"
        )
    )]
    pub(super) const fn has_overflow(&self) -> bool {
        self.visible.end - self.visible.start < self.tab_count
    }

    /// Indices of the tabs left out of the strip, in tab order.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "read by the overflow menu, which is not drawn yet"
        )
    )]
    pub(super) fn overflowed(&self) -> impl Iterator<Item = usize> + use<> {
        let visible = self.visible.clone();
        (0..self.tab_count).filter(move |index| !visible.contains(index))
    }
}

/// Lay out a strip of `tab_count` tabs in `available` width.
///
/// Every shown tab gets an equal share of `available`, held between `min` and
/// `max`. When even the minimum width does not fit all the tabs, as many as fit
/// at the minimum are shown and the rest are overflowed. The run of shown tabs
/// always contains `active`, so the tab being used is never hidden: it is the
/// last shown tab when it lies past the first run, and otherwise the run starts
/// at the first tab. Only one tab is ever shown when `available` is narrower
/// than `min`, because the active tab must stay reachable.
///
/// A non-finite or negative `available` counts as zero, and an `active` past
/// the last tab counts as the last tab.
pub(super) fn layout_tab_strip(
    available: f32,
    tab_count: usize,
    active: usize,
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
    let fits = (available / min)
        .floor()
        .approx_as::<usize>()
        .unwrap_or(1)
        .clamp(1, tab_count);
    let visible = if active < fits {
        0..fits
    } else {
        (active + 1 - fits)..(active + 1)
    };
    let shown_f = fits.approx_as::<f32>().unwrap_or(f32::MAX);

    TabStripLayout {
        tab_width: (available / shown_f).clamp(min, max),
        visible,
        tab_count,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::chrome_style::apply_chrome_spacing;
    use crate::gui::fonts::{FontConfig, setup_font_files};
    use crate::gui::icons::ChromeIcon;
    use freminal_common::gui_theme::StyleProfile;

    const MIN: f32 = 100.0;
    const MAX: f32 = 300.0;

    fn layout(available: f32, tab_count: usize, active: usize) -> TabStripLayout {
        layout_tab_strip(available, tab_count, active, MIN, MAX)
    }

    #[test]
    fn share_is_equal_between_the_bounds() {
        let l = layout(600.0, 4, 0);
        assert!((l.tab_width() - 150.0).abs() < f32::EPSILON);
        assert_eq!(l.visible(), 0..4);
        assert!(!l.has_overflow());
        assert_eq!(l.overflowed().count(), 0);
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
        assert_eq!(l.overflowed().collect::<Vec<_>>(), vec![4]);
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
        assert!(l.is_visible(0));
    }

    #[test]
    fn active_tab_is_visible_in_the_middle() {
        let l = layout(350.0, 10, 5);
        assert_eq!(l.visible(), 3..6);
        assert!(l.is_visible(5));
        assert_eq!(
            l.overflowed().collect::<Vec<_>>(),
            vec![0, 1, 2, 6, 7, 8, 9]
        );
    }

    #[test]
    fn active_tab_is_visible_at_the_end() {
        let l = layout(350.0, 10, 9);
        assert_eq!(l.visible(), 7..10);
        assert!(l.is_visible(9));
    }

    #[test]
    fn active_tab_inside_the_first_run_keeps_the_run_at_the_start() {
        let l = layout(350.0, 10, 2);
        assert_eq!(l.visible(), 0..3);
    }

    #[test]
    fn every_active_tab_is_visible_and_the_split_is_a_partition() {
        for tab_count in 1..=12 {
            for available in [0.0, 90.0, 100.0, 199.0, 350.0, 799.0, 1200.0, 5000.0] {
                for active in 0..tab_count {
                    let l = layout(available, tab_count, active);
                    assert!(l.is_visible(active), "{tab_count} {available} {active}");
                    assert!(l.visible().end <= tab_count);

                    let mut all: Vec<usize> = l.visible().collect();
                    all.extend(l.overflowed());
                    all.sort_unstable();
                    assert_eq!(all, (0..tab_count).collect::<Vec<_>>());
                    assert_eq!(l.has_overflow(), l.overflowed().next().is_some());
                }
            }
        }
    }

    #[test]
    fn no_tabs_show_nothing() {
        let l = layout(800.0, 0, 0);
        assert_eq!(l.visible(), 0..0);
        assert!(!l.has_overflow());
        assert_eq!(l.overflowed().count(), 0);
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
        assert_eq!(l.overflowed().collect::<Vec<_>>(), vec![0, 1, 2, 4]);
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

    #[test]
    fn max_below_min_is_raised_to_min() {
        let l = layout_tab_strip(1000.0, 2, 0, 100.0, 50.0);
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
