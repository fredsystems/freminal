// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Transparent background colours.
//!
//! A program can ask the terminal to draw cells whose background is a given
//! colour with a chosen opacity, so that the window's wallpaper or desktop
//! shows through behind them. Up to seven such colours exist, numbered 1 to 7
//! (`transparent_background_color1` to `transparent_background_color7`), each
//! carrying its own opacity. An opacity of "window" means the cell follows the
//! window's own background opacity.
//!
//! Each slot holds a [`TransparentColorSetting`]: the configured colour, a
//! colour set by the program, or an explicit "empty". The settings a program
//! changed live in [`TransparentColorOverrides`]; folding them over the
//! configured colours gives the [`TransparentBackgroundColors`] the renderer
//! uses. When a cell's background matches more than one slot, the opacities
//! multiply.
//!
//! See <https://sw.kovidgoyal.net/kitty/color-stack/> for the protocol.

use conv2::ConvUtil;

/// How many transparent background colour slots exist.
pub const TRANSPARENT_COLOR_COUNT: usize = 7;

/// The number of a transparent background colour slot, from 1 to 7.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct TransparentColorIndex(u8);

impl TransparentColorIndex {
    /// The slot numbered `n`, or `None` unless `n` is in `1..=7`.
    #[must_use]
    pub const fn new(n: u8) -> Option<Self> {
        if n >= 1 && n <= 7 {
            Some(Self(n))
        } else {
            None
        }
    }

    /// The slot number, from 1 to 7.
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }

    /// The zero-based position of this slot, for indexing arrays.
    #[must_use]
    pub fn slot(self) -> usize {
        usize::from(self.0.saturating_sub(1))
    }
}

/// An opacity in `0.0..=1.0`: never NaN and never negative zero.
#[derive(Clone, Copy, Debug, PartialEq, PartialOrd)]
pub struct UnitOpacity(f32);

// The constructor excludes NaN, so equality is reflexive.
impl Eq for UnitOpacity {}

impl UnitOpacity {
    /// The opacity `value`, or `None` for a NaN or a value outside
    /// `0.0..=1.0`. Negative zero becomes positive zero.
    #[must_use]
    pub fn new(value: f32) -> Option<Self> {
        if (0.0..=1.0).contains(&value) {
            // `value + 0.0` turns -0.0 into +0.0 and leaves every other value alone.
            Some(Self(value + 0.0))
        } else {
            None
        }
    }

    /// The opacity as a number in `0.0..=1.0`.
    #[must_use]
    pub const fn get(self) -> f32 {
        self.0
    }
}

/// The opacity a transparent background colour is drawn with.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TransparentOpacity {
    /// Follow the window's background opacity.
    Window,
    /// A fixed opacity.
    Fixed(UnitOpacity),
}

impl TransparentOpacity {
    /// Build an opacity from a parsed number.
    ///
    /// The value is clamped to `-1.0..=1.0`. Any negative value means "follow
    /// the window"; everything else is a fixed opacity. Negative zero is not
    /// negative and gives a fixed opacity of zero. A NaN follows the window.
    #[must_use]
    pub fn from_clamped(value: f64) -> Self {
        if value.is_nan() {
            return Self::Window;
        }
        let value = value.clamp(-1.0, 1.0);
        if value < 0.0 {
            return Self::Window;
        }
        // Non-negative here, so a zero is positive or negative zero; `new`
        // folds negative zero into positive zero so a formatted opacity never
        // prints as `-0.0000`.
        UnitOpacity::new(value.approx_as::<f32>().unwrap_or(1.0)).map_or(Self::Window, Self::Fixed)
    }

    /// The opacity to draw with, given the window's background opacity.
    ///
    /// The window opacity is clamped to `0.0..=1.0` first.
    #[must_use]
    pub const fn resolve(self, window_opacity: f32) -> f32 {
        match self {
            Self::Window => {
                if window_opacity.is_nan() {
                    1.0
                } else {
                    window_opacity.clamp(0.0, 1.0)
                }
            }
            Self::Fixed(value) => value.get(),
        }
    }
}

/// A background colour drawn with its own opacity.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TransparentBackgroundColor {
    /// The colour a cell's background must have to be made transparent.
    pub rgb: (u8, u8, u8),
    /// The opacity those cells are drawn with.
    pub opacity: TransparentOpacity,
}

/// What one transparent colour slot is set to.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum TransparentColorSetting {
    /// The configured colour for the slot; empty when none is configured.
    #[default]
    Default,
    /// A colour set by the program.
    Fixed(TransparentBackgroundColor),
    /// Explicitly empty, hiding any configured colour.
    Unset,
}

/// The resolved transparent background colours: each slot has a colour or is
/// empty.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct TransparentBackgroundColors {
    slots: [Option<TransparentBackgroundColor>; TRANSPARENT_COLOR_COUNT],
}

impl TransparentBackgroundColors {
    /// A list with every slot empty.
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            slots: [None; TRANSPARENT_COLOR_COUNT],
        }
    }

    /// The colour in `index`, if the slot is set.
    #[must_use]
    pub fn get(&self, index: TransparentColorIndex) -> Option<TransparentBackgroundColor> {
        self.slots.get(index.slot()).copied().flatten()
    }

    /// Return the list with `index` replaced by `color`.
    #[must_use]
    pub fn with(
        mut self,
        index: TransparentColorIndex,
        color: Option<TransparentBackgroundColor>,
    ) -> Self {
        if let Some(slot) = self.slots.get_mut(index.slot()) {
            *slot = color;
        }
        self
    }

    /// Whether no slot is set.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.slots.iter().all(Option::is_none)
    }

    /// The set slots, in slot order.
    pub fn iter(&self) -> impl Iterator<Item = TransparentBackgroundColor> + '_ {
        self.slots.iter().copied().flatten()
    }

    /// The opacity a cell with background `rgb` is drawn with.
    ///
    /// `None` when no set slot has this colour. Otherwise the product of every
    /// matching slot's resolved opacity, so a colour listed twice is
    /// multiplied.
    #[must_use]
    pub fn alpha_for(&self, rgb: (u8, u8, u8), window_opacity: f32) -> Option<f32> {
        self.iter()
            .filter(|color| color.rgb == rgb)
            .map(|color| color.opacity.resolve(window_opacity))
            .reduce(|acc, alpha| acc * alpha)
    }
}

/// The host's background transparency settings a pane needs for `OSC 21`.
///
/// They are the window `background_opacity` and the configured transparent
/// background colours, which are the layer a bare-key reset returns to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BackgroundTransparency {
    /// The window background opacity, in `0.0..=1.0`. A transparent colour
    /// whose opacity follows the window reports this.
    pub window_opacity: f32,
    /// The configured transparent background colours.
    pub configured: TransparentBackgroundColors,
}

impl Default for BackgroundTransparency {
    /// An opaque window and no configured colours.
    fn default() -> Self {
        Self {
            window_opacity: 1.0,
            configured: TransparentBackgroundColors::empty(),
        }
    }
}

/// The transparent colour changes a program made, per slot.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct TransparentColorOverrides {
    settings: [TransparentColorSetting; TRANSPARENT_COLOR_COUNT],
}

impl TransparentColorOverrides {
    /// The setting of `index`.
    #[must_use]
    pub fn get(&self, index: TransparentColorIndex) -> TransparentColorSetting {
        self.settings.get(index.slot()).copied().unwrap_or_default()
    }

    /// Change the setting of `index`.
    pub fn set(&mut self, index: TransparentColorIndex, setting: TransparentColorSetting) {
        if let Some(slot) = self.settings.get_mut(index.slot()) {
            *slot = setting;
        }
    }

    /// Return `index` to the configured colour.
    pub fn reset(&mut self, index: TransparentColorIndex) {
        self.set(index, TransparentColorSetting::Default);
    }

    /// Return every slot to the configured colours.
    pub fn reset_all(&mut self) {
        *self = Self::default();
    }

    /// Fold these settings over the `configured` colours.
    #[must_use]
    pub fn resolve(&self, configured: &TransparentBackgroundColors) -> TransparentBackgroundColors {
        let mut resolved = TransparentBackgroundColors::empty();
        for (slot, (setting, base)) in resolved
            .slots
            .iter_mut()
            .zip(self.settings.iter().zip(configured.slots.iter()))
        {
            *slot = match setting {
                TransparentColorSetting::Default => *base,
                TransparentColorSetting::Fixed(color) => Some(*color),
                TransparentColorSetting::Unset => None,
            };
        }
        resolved
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixed(value: f32) -> TransparentOpacity {
        TransparentOpacity::Fixed(UnitOpacity::new(value).expect("opacity in 0.0..=1.0"))
    }

    fn idx(n: u8) -> TransparentColorIndex {
        TransparentColorIndex::new(n).unwrap()
    }

    fn color(rgb: (u8, u8, u8), opacity: TransparentOpacity) -> TransparentBackgroundColor {
        TransparentBackgroundColor { rgb, opacity }
    }

    const RED: (u8, u8, u8) = (255, 0, 0);
    const BLUE: (u8, u8, u8) = (0, 0, 255);

    #[test]
    fn index_accepts_only_one_to_seven() {
        assert!(TransparentColorIndex::new(0).is_none());
        assert!(TransparentColorIndex::new(8).is_none());
        assert!(TransparentColorIndex::new(255).is_none());
        assert_eq!(TransparentColorIndex::new(1).unwrap().get(), 1);
        assert_eq!(TransparentColorIndex::new(7).unwrap().get(), 7);
    }

    #[test]
    fn index_slot_is_zero_based() {
        assert_eq!(idx(1).slot(), 0);
        assert_eq!(idx(7).slot(), 6);
    }

    #[test]
    fn from_clamped_negative_values_follow_the_window() {
        assert_eq!(
            TransparentOpacity::from_clamped(-5.0),
            TransparentOpacity::Window
        );
        assert_eq!(
            TransparentOpacity::from_clamped(-1.0),
            TransparentOpacity::Window
        );
        assert_eq!(
            TransparentOpacity::from_clamped(f64::NAN),
            TransparentOpacity::Window
        );
    }

    #[test]
    fn from_clamped_negative_zero_is_a_fixed_zero() {
        // -0.0 is not less than 0.0, so it is not "negative".
        assert_eq!(TransparentOpacity::from_clamped(-0.0), fixed(0.0));
        // The stored zero must be positive so it formats as `0.0000`.
        let TransparentOpacity::Fixed(stored) = TransparentOpacity::from_clamped(-0.0) else {
            panic!("negative zero must be a fixed opacity");
        };
        assert!(stored.get().is_sign_positive());
    }

    #[test]
    fn unit_opacity_rejects_nan_and_out_of_range_values() {
        assert!(UnitOpacity::new(f32::NAN).is_none());
        assert!(UnitOpacity::new(-0.1).is_none());
        assert!(UnitOpacity::new(1.1).is_none());
        assert!(UnitOpacity::new(f32::INFINITY).is_none());
    }

    #[test]
    fn unit_opacity_accepts_the_range_and_folds_negative_zero() {
        assert!((UnitOpacity::new(0.5).unwrap().get() - 0.5).abs() < f32::EPSILON);
        assert!((UnitOpacity::new(1.0).unwrap().get() - 1.0).abs() < f32::EPSILON);
        let zero = UnitOpacity::new(-0.0).unwrap().get();
        assert!(zero.abs() < f32::EPSILON);
        assert!(zero.is_sign_positive());
    }

    #[test]
    fn from_clamped_keeps_and_clamps_non_negative_values() {
        assert_eq!(TransparentOpacity::from_clamped(0.0), fixed(0.0));
        assert_eq!(TransparentOpacity::from_clamped(0.25), fixed(0.25));
        assert_eq!(TransparentOpacity::from_clamped(1.0), fixed(1.0));
        assert_eq!(TransparentOpacity::from_clamped(2.0), fixed(1.0));
    }

    #[test]
    fn resolve_window_uses_the_clamped_window_opacity() {
        assert!((TransparentOpacity::Window.resolve(0.3) - 0.3).abs() < f32::EPSILON);
        assert!((TransparentOpacity::Window.resolve(1.7) - 1.0).abs() < f32::EPSILON);
        assert!(TransparentOpacity::Window.resolve(-0.2).abs() < f32::EPSILON);
    }

    #[test]
    fn resolve_fixed_ignores_the_window_opacity() {
        assert!((fixed(0.5).resolve(0.1) - 0.5).abs() < f32::EPSILON);
    }

    #[test]
    fn alpha_for_without_a_match_is_none() {
        let colors =
            TransparentBackgroundColors::empty().with(idx(1), Some(color(RED, fixed(0.5))));
        assert_eq!(colors.alpha_for(BLUE, 1.0), None);
        assert_eq!(
            TransparentBackgroundColors::empty().alpha_for(RED, 1.0),
            None
        );
    }

    #[test]
    fn alpha_for_one_fixed_match_returns_its_opacity() {
        let colors =
            TransparentBackgroundColors::empty().with(idx(3), Some(color(RED, fixed(0.5))));
        assert_eq!(colors.alpha_for(RED, 0.9), Some(0.5));
    }

    #[test]
    fn alpha_for_window_match_uses_the_window_opacity() {
        let colors = TransparentBackgroundColors::empty()
            .with(idx(2), Some(color(RED, TransparentOpacity::Window)));
        assert_eq!(colors.alpha_for(RED, 0.25), Some(0.25));
    }

    #[test]
    fn alpha_for_a_colour_listed_twice_multiplies() {
        let colors = TransparentBackgroundColors::empty()
            .with(idx(1), Some(color(RED, fixed(0.5))))
            .with(idx(5), Some(color(RED, fixed(0.5))));
        assert_eq!(colors.alpha_for(RED, 1.0), Some(0.25));
    }

    #[test]
    fn alpha_for_ignores_unset_slots() {
        let colors = TransparentBackgroundColors::empty()
            .with(idx(1), Some(color(RED, fixed(0.5))))
            .with(idx(1), None);
        assert!(colors.is_empty());
        assert_eq!(colors.alpha_for(RED, 1.0), None);
    }

    #[test]
    fn colors_iter_yields_set_slots_in_order() {
        let a = color(RED, TransparentOpacity::Window);
        let b = color(BLUE, fixed(0.1));
        let colors = TransparentBackgroundColors::empty()
            .with(idx(6), Some(b))
            .with(idx(2), Some(a));
        assert_eq!(colors.iter().collect::<Vec<_>>(), vec![a, b]);
        assert_eq!(colors.get(idx(2)), Some(a));
        assert_eq!(colors.get(idx(3)), None);
    }

    #[test]
    fn overrides_default_follows_the_configured_colour() {
        let configured_color = color(RED, fixed(0.5));
        let configured = TransparentBackgroundColors::empty().with(idx(1), Some(configured_color));
        let overrides = TransparentColorOverrides::default();
        assert_eq!(
            overrides.resolve(&configured).get(idx(1)),
            Some(configured_color)
        );
        assert!(
            overrides
                .resolve(&TransparentBackgroundColors::empty())
                .is_empty()
        );
    }

    #[test]
    fn overrides_fixed_replaces_the_configured_colour() {
        let configured = TransparentBackgroundColors::empty()
            .with(idx(1), Some(color(RED, TransparentOpacity::Window)));
        let set = color(BLUE, fixed(0.2));
        let mut overrides = TransparentColorOverrides::default();
        overrides.set(idx(1), TransparentColorSetting::Fixed(set));
        overrides.set(idx(4), TransparentColorSetting::Fixed(set));
        let resolved = overrides.resolve(&configured);
        assert_eq!(resolved.get(idx(1)), Some(set));
        assert_eq!(resolved.get(idx(4)), Some(set));
    }

    #[test]
    fn overrides_unset_hides_the_configured_colour() {
        let configured = TransparentBackgroundColors::empty()
            .with(idx(1), Some(color(RED, TransparentOpacity::Window)));
        let mut overrides = TransparentColorOverrides::default();
        overrides.set(idx(1), TransparentColorSetting::Unset);
        assert!(overrides.resolve(&configured).is_empty());
    }

    #[test]
    fn overrides_reset_and_reset_all_return_to_default() {
        let set = color(BLUE, TransparentOpacity::Window);
        let mut overrides = TransparentColorOverrides::default();
        overrides.set(idx(1), TransparentColorSetting::Fixed(set));
        overrides.set(idx(2), TransparentColorSetting::Unset);
        overrides.reset(idx(1));
        assert_eq!(overrides.get(idx(1)), TransparentColorSetting::Default);
        assert_eq!(overrides.get(idx(2)), TransparentColorSetting::Unset);
        overrides.reset_all();
        assert_eq!(overrides, TransparentColorOverrides::default());
    }
}
