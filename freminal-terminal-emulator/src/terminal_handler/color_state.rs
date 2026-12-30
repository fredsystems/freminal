// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! [`ColorState`]: every runtime colour input of a [`TerminalHandler`](super::TerminalHandler)
//! (the theme, the OSC 4 palette overrides and the dynamic-colour settings
//! of OSC 10/11/12/17/19 and kitty's OSC 21) plus a cached [`ResolvedColors`] derived from them.

use std::sync::Arc;

use super::color_stack::ColorStackEntry;
use freminal_common::{
    buffer_states::modes::decscnm::ScreenInversion,
    colors::{
        BackgroundTransparency, ColorPalette, ColorSetting, DynamicColorOverrides,
        DynamicColorSlot, DynamicContent, ResolvedColors, TransparentBackgroundColors,
        TransparentColorIndex, TransparentColorOverrides, TransparentColorSetting,
        default_palette_rgb,
    },
    themes::{SharedTheme, ThemePalette},
};

/// The colour inputs of one terminal and the resolved colours derived from them.
///
/// # Cache invalidation rules
///
/// [`resolved`](Self::resolved) hands out an `Arc<ResolvedColors>` that is
/// rebuilt only when the content colours actually change; the GUI compares
/// successive Arcs with `Arc::ptr_eq` to detect a change, so a spurious
/// rebuild would force a needless repaint. Therefore:
///
/// - A mutator invalidates the cache **only if the resolved content colours
///   change**. Settings are always stored or cleared, but setting a palette
///   or dynamic entry to what it already contributes (including the theme's
///   own value), resetting a setting that equals the theme default,
///   resetting an entry that is already unset, and `set_theme` with an
///   identical theme (same pointer or equal value) all leave the cached Arc
///   in place.
/// - Mutations of [`DynamicColorSlot::Cursor`], [`DynamicColorSlot::CursorText`]
///   and [`DynamicColorSlot::VisualBell`] **never** invalidate: they are not
///   part of [`ResolvedColors`] and travel separately.
/// - `reset_palette_all` invalidates only if some palette entry's effective
///   colour changes; `reset_dynamic_all` only if a content slot's
///   contribution changes. The other slots are still cleared by
///   `reset_dynamic_all`.
#[derive(Debug)]
pub(super) struct ColorState {
    /// Active colour theme for default palette lookups.
    theme: SharedTheme,
    /// Mutable 256-colour palette with optional per-index overrides (OSC 4).
    palette: ColorPalette,
    /// Dynamic colour settings (OSC 10/11/12/17/19, OSC 21).
    dynamic: DynamicColorOverrides,
    /// Cached resolution of the above; `None` means stale.
    resolved: Option<Arc<ResolvedColors>>,
    /// The screen-wide reverse-video (DECSCNM) state as of the OSC output
    /// being processed, used only to answer colour queries that depend on
    /// what is drawn. `TerminalState` owns the mode; this is a copy it
    /// refreshes before each OSC output, and it never affects
    /// [`ResolvedColors`].
    screen_inversion: ScreenInversion,
    /// What a program set the transparent background colours to (OSC 21).
    /// They never affect [`ResolvedColors`].
    transparent: TransparentColorOverrides,
    /// The colours the transparent slots take when a program has not changed
    /// them. Empty until a configuration supplies some.
    configured_transparent: TransparentBackgroundColors,
    /// The window background opacity last delivered to this pane, in
    /// `0.0..=1.0`. Host state: a terminal reset leaves it alone.
    window_background_opacity: f32,
}

impl ColorState {
    /// A state with `theme`, no palette overrides and no dynamic overrides.
    pub(super) fn new(theme: &'static ThemePalette) -> Self {
        Self {
            theme: SharedTheme::BuiltIn(theme),
            palette: ColorPalette::default(),
            dynamic: DynamicColorOverrides::default(),
            resolved: None,
            screen_inversion: ScreenInversion::Normal,
            transparent: TransparentColorOverrides::default(),
            configured_transparent: TransparentBackgroundColors::empty(),
            window_background_opacity: 1.0,
        }
    }

    /// The setting of transparent background colour slot `index`.
    ///
    /// Only the tests read a bare setting; the handler reads the resolved
    /// colours, so the accessor is compiled for tests alone.
    #[cfg(test)]
    pub(super) fn transparent_setting(
        &self,
        index: TransparentColorIndex,
    ) -> TransparentColorSetting {
        self.transparent.get(index)
    }

    /// Store `setting` for transparent background colour slot `index`.
    /// Never invalidates the resolved colours.
    pub(super) fn set_transparent_setting(
        &mut self,
        index: TransparentColorIndex,
        setting: TransparentColorSetting,
    ) {
        self.transparent.set(index, setting);
    }

    /// Return transparent background colour slot `index` to its configured
    /// colour.
    pub(super) fn reset_transparent(&mut self, index: TransparentColorIndex) {
        self.transparent.reset(index);
    }

    /// Return every transparent background colour slot to its configured
    /// colour (RIS).
    pub(super) fn reset_transparent_all(&mut self) {
        self.transparent.reset_all();
    }

    /// The transparent background colours in effect: the program's settings
    /// folded over the configured colours.
    pub(super) fn transparent_background_colors(&self) -> TransparentBackgroundColors {
        self.transparent.resolve(&self.configured_transparent)
    }

    /// Record the host's background transparency settings: the window
    /// opacity, clamped to `0.0..=1.0` (a NaN is ignored and the previous
    /// value stays), and the configured transparent colours, which replace the
    /// previous ones. Never invalidates the resolved colours.
    pub(super) const fn set_background_transparency(
        &mut self,
        transparency: BackgroundTransparency,
    ) {
        if !transparency.window_opacity.is_nan() {
            self.window_background_opacity = transparency.window_opacity.clamp(0.0, 1.0);
        }
        self.configured_transparent = transparency.configured;
    }

    /// The window background opacity last delivered; `1.0` before any is.
    pub(super) const fn window_background_opacity(&self) -> f32 {
        self.window_background_opacity
    }

    /// The screen-wide reverse-video state last recorded for a colour query.
    pub(super) const fn screen_inversion(&self) -> ScreenInversion {
        self.screen_inversion
    }

    /// Record the screen-wide reverse-video state. Never invalidates the
    /// resolved colours.
    pub(super) const fn set_screen_inversion(&mut self, inversion: ScreenInversion) {
        self.screen_inversion = inversion;
    }

    /// The active theme.
    pub(super) const fn theme(&self) -> &SharedTheme {
        &self.theme
    }

    /// Switch to `theme`. An identical theme does not invalidate the cache.
    ///
    /// "Identical" is [`SharedTheme`] equality, which falls back to values: a
    /// `&'static` taken from a `const` theme does not have a stable address,
    /// so pointer equality alone would miss genuinely identical themes.
    pub(super) fn set_theme(&mut self, theme: SharedTheme) {
        let unchanged = self.theme == theme;
        self.theme = theme;
        if !unchanged {
            self.resolved = None;
        }
    }

    /// The OSC 4 palette overrides.
    pub(super) const fn palette(&self) -> &ColorPalette {
        &self.palette
    }

    /// The effective RGB value of palette entry `idx` (override or default).
    pub(super) fn palette_rgb(&self, idx: u8) -> (u8, u8, u8) {
        self.palette.rgb(idx, &self.theme)
    }

    /// Override palette entry `idx` (OSC 4).
    ///
    /// The override is always stored (it must survive a later theme change),
    /// but the cache is invalidated only if the *effective* colour changes.
    pub(super) fn set_palette(&mut self, idx: u8, (r, g, b): (u8, u8, u8)) {
        let effective_before = self.palette.rgb(idx, &self.theme);
        self.palette.set(idx, r, g, b);
        if effective_before != (r, g, b) {
            self.resolved = None;
        }
    }

    /// Clear the override of palette entry `idx` (OSC 104 with an index).
    ///
    /// Invalidates only if the effective colour changes.
    pub(super) fn reset_palette(&mut self, idx: u8) {
        let effective_before = self.palette.rgb(idx, &self.theme);
        self.palette.reset(idx);
        if self.palette.rgb(idx, &self.theme) != effective_before {
            self.resolved = None;
        }
    }

    /// Clear every palette override (OSC 104 without an index, RIS, DECSTR).
    pub(super) fn reset_palette_all(&mut self) {
        let effective_change = (0..=u8::MAX)
            .any(|idx| self.palette.rgb(idx, &self.theme) != default_palette_rgb(idx, &self.theme));
        self.palette.reset_all();
        if effective_change {
            self.resolved = None;
        }
    }

    /// The explicit colour of `slot`, or `None` if it is unset or dynamic.
    #[cfg(test)]
    pub(super) const fn dynamic(&self, slot: DynamicColorSlot) -> Option<(u8, u8, u8)> {
        self.dynamic.fixed(slot)
    }

    /// The colour `slot` currently shows: its explicit colour, else the
    /// theme's value for an unset slot. `None` when the slot is dynamic, or
    /// unset with no single default colour.
    pub(super) fn effective_dynamic(&self, slot: DynamicColorSlot) -> Option<(u8, u8, u8)> {
        match self.dynamic.get(slot) {
            ColorSetting::Fixed(rgb) => Some(rgb),
            ColorSetting::Default => self.theme_dynamic(slot),
            ColorSetting::Dynamic => None,
        }
    }

    /// The theme's own value for `slot`, ignoring any setting.
    ///
    /// `None` for the slots whose default is not one fixed colour: the text
    /// under the cursor keeps its own colour, and the visual bell uses the
    /// automatic flash.
    pub(super) fn theme_dynamic(&self, slot: DynamicColorSlot) -> Option<(u8, u8, u8)> {
        match slot {
            DynamicColorSlot::Foreground => Some(self.theme.foreground),
            DynamicColorSlot::Background => Some(self.theme.background),
            DynamicColorSlot::Cursor => Some(self.theme.cursor),
            DynamicColorSlot::SelectionBackground => Some(self.theme.selection_bg),
            DynamicColorSlot::SelectionForeground => Some(self.theme.selection_fg),
            DynamicColorSlot::CursorText | DynamicColorSlot::VisualBell => None,
        }
    }

    /// Whether `slot` contributes to [`ResolvedColors`].
    const fn is_content_slot(slot: DynamicColorSlot) -> bool {
        matches!(
            slot,
            DynamicColorSlot::Foreground
                | DynamicColorSlot::Background
                | DynamicColorSlot::SelectionBackground
                | DynamicColorSlot::SelectionForeground
        )
    }

    /// Store `rgb` as the explicit colour of `slot` (OSC 10/11/12/17/19).
    ///
    /// The setting is always stored; the cache is invalidated only if the
    /// resolved content colours change.
    pub(super) fn set_dynamic(&mut self, slot: DynamicColorSlot, rgb: (u8, u8, u8)) {
        self.set_setting(slot, ColorSetting::Fixed(rgb));
    }

    /// The current setting of `slot`.
    pub(super) const fn setting(&self, slot: DynamicColorSlot) -> ColorSetting {
        self.dynamic.get(slot)
    }

    /// Store `setting` for `slot` (OSC 21 accepts all three states).
    ///
    /// The setting is always stored; the cache is invalidated only if the
    /// resolved content colours change, and never for the cursor, cursor-text
    /// and visual-bell slots.
    pub(super) fn set_setting(&mut self, slot: DynamicColorSlot, setting: ColorSetting) {
        self.apply_dynamic(slot, |dynamic| dynamic.set(slot, setting));
    }

    /// Return `slot` to its default (OSC 110/111/112/117/119).
    ///
    /// Invalidates only if the resolved content colours change.
    pub(super) fn reset_dynamic(&mut self, slot: DynamicColorSlot) {
        self.apply_dynamic(slot, |dynamic| dynamic.reset(slot));
    }

    /// Return every slot to its default, the cursor colour included.
    ///
    /// Invalidates only if the resolved content colours change.
    pub(super) fn reset_dynamic_all(&mut self) {
        self.apply_dynamic_to_all(DynamicColorOverrides::reset_all);
    }

    /// A copy of every override, for the colour stack to save.
    ///
    /// The theme and the screen-wide reverse-video state are not overrides and
    /// are not part of the copy.
    pub(super) fn snapshot_overrides(&self) -> ColorStackEntry {
        ColorStackEntry {
            palette: self.palette.clone(),
            dynamic: self.dynamic,
            transparent: self.transparent,
        }
    }

    /// Replace every override with the saved `entry`.
    ///
    /// The cache is dropped only if a resolved content colour really changes:
    /// the content contribution differs, or some palette index shows a
    /// different colour. An entry whose overrides differ only in settings that
    /// do not show (the cursor slots, or an override equal to the theme's own
    /// value) keeps the cached Arc.
    pub(super) fn restore_overrides(&mut self, entry: &ColorStackEntry) {
        let palette_differs = self.palette != entry.palette;
        // Only compare the 256 effective colours when the overrides differ.
        let palette_shows_change = palette_differs
            && (0..=u8::MAX).any(|idx| {
                self.palette.rgb(idx, &self.theme) != entry.palette.rgb(idx, &self.theme)
            });
        let content_before = self.content_contribution();
        if palette_differs {
            self.palette.clone_from(&entry.palette);
        }
        self.dynamic = entry.dynamic;
        self.transparent = entry.transparent;
        if palette_shows_change || self.content_contribution() != content_before {
            self.resolved = None;
        }
    }

    /// The fully resolved content colours, rebuilt only if stale.
    pub(super) fn resolved(&mut self) -> Arc<ResolvedColors> {
        if let Some(cached) = &self.resolved {
            return Arc::clone(cached);
        }
        let fresh = Arc::new(ResolvedColors::resolve(
            &self.theme,
            &self.palette,
            &self.dynamic,
        ));
        self.resolved = Some(Arc::clone(&fresh));
        fresh
    }

    /// Apply `mutate` to the settings, dropping the cache only when `slot`
    /// is a content slot and the resolved colours really change.
    fn apply_dynamic(
        &mut self,
        slot: DynamicColorSlot,
        mutate: impl FnOnce(&mut DynamicColorOverrides),
    ) {
        if Self::is_content_slot(slot) {
            self.apply_dynamic_to_all(mutate);
        } else {
            mutate(&mut self.dynamic);
        }
    }

    /// The four colours the dynamic settings contribute to
    /// [`ResolvedColors`], computed without touching the palette.
    fn content_contribution(&self) -> DynamicContent {
        DynamicContent::resolve(&self.theme, &self.dynamic)
    }

    /// Apply `mutate` to the settings, dropping the cache only if the
    /// content contribution really changes.
    fn apply_dynamic_to_all(&mut self, mutate: impl FnOnce(&mut DynamicColorOverrides)) {
        let before = self.content_contribution();
        mutate(&mut self.dynamic);
        if self.content_contribution() != before {
            self.resolved = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use freminal_common::colors::CellRelativeColor;
    use freminal_common::themes::{CATPPUCCIN_MOCHA, DRACULA};

    fn state() -> ColorState {
        ColorState::new(&CATPPUCCIN_MOCHA)
    }

    /// Run `mutate`, then assert whether it produced a new Arc.
    fn changed_by(state: &mut ColorState, mutate: impl FnOnce(&mut ColorState)) -> bool {
        let before = state.resolved();
        mutate(state);
        let after = state.resolved();
        !Arc::ptr_eq(&before, &after)
    }

    #[test]
    fn repeated_resolved_shares_the_arc() {
        let mut s = state();
        let a = s.resolved();
        let b = s.resolved();
        assert!(Arc::ptr_eq(&a, &b));
    }

    #[test]
    fn set_palette_new_value_builds_new_arc() {
        let mut s = state();
        let before = s.resolved();
        s.set_palette(1, (1, 2, 3));
        let after = s.resolved();
        assert!(!Arc::ptr_eq(&before, &after));
        assert_eq!(after.palette[1], (1, 2, 3));
    }

    #[test]
    fn set_palette_same_value_keeps_arc() {
        let mut s = state();
        s.set_palette(1, (1, 2, 3));
        assert!(!changed_by(&mut s, |s| s.set_palette(1, (1, 2, 3))));
    }

    #[test]
    fn reset_palette_of_set_entry_builds_new_arc() {
        let mut s = state();
        s.set_palette(1, (1, 2, 3));
        let before = s.resolved();
        s.reset_palette(1);
        let after = s.resolved();
        assert!(!Arc::ptr_eq(&before, &after));
        assert_eq!(after.palette[1], CATPPUCCIN_MOCHA.ansi[1]);
    }

    #[test]
    fn reset_palette_of_unset_entry_keeps_arc() {
        let mut s = state();
        assert!(!changed_by(&mut s, |s| s.reset_palette(1)));
    }

    #[test]
    fn reset_palette_all_with_override_builds_new_arc() {
        let mut s = state();
        s.set_palette(200, (9, 9, 9));
        let before = s.resolved();
        s.reset_palette_all();
        let after = s.resolved();
        assert!(!Arc::ptr_eq(&before, &after));
        assert_ne!(after.palette[200], (9, 9, 9));
    }

    #[test]
    fn reset_palette_all_with_nothing_set_keeps_arc() {
        let mut s = state();
        assert!(!changed_by(&mut s, ColorState::reset_palette_all));
    }

    #[test]
    fn set_dynamic_content_slots_build_new_arc() {
        for slot in [
            DynamicColorSlot::Foreground,
            DynamicColorSlot::Background,
            DynamicColorSlot::SelectionBackground,
            DynamicColorSlot::SelectionForeground,
        ] {
            let mut s = state();
            let before = s.resolved();
            s.set_dynamic(slot, (7, 8, 9));
            let after = s.resolved();
            assert!(!Arc::ptr_eq(&before, &after), "{slot:?}");
            let got = match slot {
                DynamicColorSlot::Foreground => CellRelativeColor::Fixed(after.foreground),
                DynamicColorSlot::Background => CellRelativeColor::Fixed(after.background),
                DynamicColorSlot::SelectionBackground => after.selection_background,
                DynamicColorSlot::SelectionForeground => after.selection_foreground,
                DynamicColorSlot::Cursor
                | DynamicColorSlot::CursorText
                | DynamicColorSlot::VisualBell => {
                    unreachable!("not a content slot")
                }
            };
            assert_eq!(got, CellRelativeColor::Fixed((7, 8, 9)), "{slot:?}");
        }
    }

    #[test]
    fn set_dynamic_same_value_keeps_arc() {
        let mut s = state();
        s.set_dynamic(DynamicColorSlot::Foreground, (7, 8, 9));
        assert!(!changed_by(&mut s, |s| {
            s.set_dynamic(DynamicColorSlot::Foreground, (7, 8, 9));
        }));
    }

    #[test]
    fn reset_dynamic_of_set_slot_builds_new_arc() {
        let mut s = state();
        s.set_dynamic(DynamicColorSlot::Background, (7, 8, 9));
        let before = s.resolved();
        s.reset_dynamic(DynamicColorSlot::Background);
        let after = s.resolved();
        assert!(!Arc::ptr_eq(&before, &after));
        assert_eq!(after.background, CATPPUCCIN_MOCHA.background);
    }

    #[test]
    fn reset_dynamic_of_unset_slot_keeps_arc() {
        let mut s = state();
        assert!(!changed_by(&mut s, |s| {
            s.reset_dynamic(DynamicColorSlot::Foreground);
        }));
    }

    #[test]
    fn reset_dynamic_all_with_foreground_set_builds_new_arc() {
        let mut s = state();
        s.set_dynamic(DynamicColorSlot::Foreground, (7, 8, 9));
        let before = s.resolved();
        s.reset_dynamic_all();
        let after = s.resolved();
        assert!(!Arc::ptr_eq(&before, &after));
        assert_eq!(after.foreground, CATPPUCCIN_MOCHA.foreground);
    }

    #[test]
    fn set_dynamic_to_exact_theme_value_from_unset_keeps_arc() {
        let mut s = state();
        assert!(!changed_by(&mut s, |s| {
            s.set_dynamic(DynamicColorSlot::Background, CATPPUCCIN_MOCHA.background);
        }));
        // The override is still stored.
        assert_eq!(
            s.dynamic(DynamicColorSlot::Background),
            Some(CATPPUCCIN_MOCHA.background)
        );
    }

    #[test]
    fn reset_dynamic_of_override_equal_to_theme_keeps_arc() {
        let mut s = state();
        s.set_dynamic(DynamicColorSlot::Foreground, CATPPUCCIN_MOCHA.foreground);
        assert!(!changed_by(&mut s, |s| {
            s.reset_dynamic(DynamicColorSlot::Foreground);
        }));
        assert_eq!(s.dynamic(DynamicColorSlot::Foreground), None);
    }

    #[test]
    fn set_dynamic_real_change_from_theme_override_builds_new_arc() {
        let mut s = state();
        s.set_dynamic(DynamicColorSlot::Foreground, CATPPUCCIN_MOCHA.foreground);
        assert!(changed_by(&mut s, |s| {
            s.set_dynamic(DynamicColorSlot::Foreground, (1, 2, 3));
        }));
    }

    #[test]
    fn reset_dynamic_all_with_only_theme_equal_overrides_keeps_arc() {
        let mut s = state();
        s.set_dynamic(DynamicColorSlot::Foreground, CATPPUCCIN_MOCHA.foreground);
        s.set_dynamic(DynamicColorSlot::Background, CATPPUCCIN_MOCHA.background);
        assert!(!changed_by(&mut s, ColorState::reset_dynamic_all));
        assert_eq!(s.dynamic(DynamicColorSlot::Foreground), None);
        assert_eq!(s.dynamic(DynamicColorSlot::Background), None);
    }

    #[test]
    fn reset_palette_all_with_only_default_equal_overrides_keeps_arc() {
        let mut s = state();
        s.set_palette(1, CATPPUCCIN_MOCHA.ansi[1]);
        s.set_palette(200, default_palette_rgb(200, &CATPPUCCIN_MOCHA));
        assert!(!changed_by(&mut s, ColorState::reset_palette_all));
        assert_eq!(*s.palette(), ColorPalette::default());
    }

    #[test]
    fn reset_dynamic_all_with_nothing_set_keeps_arc() {
        let mut s = state();
        assert!(!changed_by(&mut s, ColorState::reset_dynamic_all));
    }

    #[test]
    fn cursor_slot_mutations_never_invalidate() {
        let mut s = state();
        assert!(!changed_by(&mut s, |s| {
            s.set_dynamic(DynamicColorSlot::Cursor, (1, 2, 3));
        }));
        assert_eq!(s.dynamic(DynamicColorSlot::Cursor), Some((1, 2, 3)));
        assert!(!changed_by(&mut s, |s| {
            s.reset_dynamic(DynamicColorSlot::Cursor);
        }));
        assert_eq!(s.dynamic(DynamicColorSlot::Cursor), None);
    }

    #[test]
    fn reset_dynamic_all_with_only_cursor_set_keeps_arc_but_clears_cursor() {
        let mut s = state();
        s.set_dynamic(DynamicColorSlot::Cursor, (1, 2, 3));
        assert!(!changed_by(&mut s, ColorState::reset_dynamic_all));
        assert_eq!(s.dynamic(DynamicColorSlot::Cursor), None);
    }

    #[test]
    fn set_theme_different_builds_new_arc() {
        let mut s = state();
        let before = s.resolved();
        s.set_theme((&DRACULA).into());
        let after = s.resolved();
        assert!(!Arc::ptr_eq(&before, &after));
        assert_eq!(after.foreground, DRACULA.foreground);
        assert!(std::ptr::eq(&raw const **s.theme(), &DRACULA));
    }

    #[test]
    fn set_theme_same_keeps_arc() {
        let mut s = state();
        assert!(!changed_by(&mut s, |s| s.set_theme((&CATPPUCCIN_MOCHA).into())));
    }

    #[test]
    fn effective_dynamic_prefers_override_then_theme() {
        let mut s = state();
        assert_eq!(
            s.effective_dynamic(DynamicColorSlot::Cursor),
            Some(CATPPUCCIN_MOCHA.cursor)
        );
        assert_eq!(
            s.effective_dynamic(DynamicColorSlot::SelectionBackground),
            Some(CATPPUCCIN_MOCHA.selection_bg)
        );
        s.set_dynamic(DynamicColorSlot::Cursor, (1, 2, 3));
        assert_eq!(
            s.effective_dynamic(DynamicColorSlot::Cursor),
            Some((1, 2, 3))
        );
    }

    #[test]
    fn effective_dynamic_of_unset_cursor_text_and_visual_bell_is_none() {
        let s = state();
        assert_eq!(s.effective_dynamic(DynamicColorSlot::CursorText), None);
        assert_eq!(s.effective_dynamic(DynamicColorSlot::VisualBell), None);
    }

    #[test]
    fn cursor_text_and_visual_bell_mutations_never_invalidate() {
        for slot in [DynamicColorSlot::CursorText, DynamicColorSlot::VisualBell] {
            let mut s = state();
            assert!(
                !changed_by(&mut s, |s| s.set_dynamic(slot, (1, 2, 3))),
                "{slot:?}"
            );
            assert_eq!(s.dynamic(slot), Some((1, 2, 3)));
            assert_eq!(s.effective_dynamic(slot), Some((1, 2, 3)));
            assert!(!changed_by(&mut s, |s| s.reset_dynamic(slot)), "{slot:?}");
            assert_eq!(s.dynamic(slot), None);
            assert_eq!(s.effective_dynamic(slot), None);
        }
    }

    #[test]
    fn reset_dynamic_all_clears_cursor_text_and_visual_bell_without_invalidating() {
        let mut s = state();
        s.set_dynamic(DynamicColorSlot::CursorText, (1, 2, 3));
        s.set_dynamic(DynamicColorSlot::VisualBell, (4, 5, 6));
        assert!(!changed_by(&mut s, ColorState::reset_dynamic_all));
        assert_eq!(s.dynamic(DynamicColorSlot::CursorText), None);
        assert_eq!(s.dynamic(DynamicColorSlot::VisualBell), None);
    }

    #[test]
    fn set_setting_dynamic_on_content_slots_changes_the_resolved_colours() {
        let mut s = state();
        s.set_dynamic(DynamicColorSlot::SelectionBackground, (1, 2, 3));
        assert!(changed_by(&mut s, |s| {
            s.set_setting(DynamicColorSlot::SelectionBackground, ColorSetting::Dynamic);
        }));
        assert_eq!(
            s.setting(DynamicColorSlot::SelectionBackground),
            ColorSetting::Dynamic
        );
        assert_eq!(
            s.effective_dynamic(DynamicColorSlot::SelectionBackground),
            None
        );
        assert_eq!(
            s.theme_dynamic(DynamicColorSlot::SelectionBackground),
            Some(CATPPUCCIN_MOCHA.selection_bg)
        );
    }

    #[test]
    fn set_setting_same_setting_keeps_the_arc() {
        let mut s = state();
        s.set_setting(DynamicColorSlot::SelectionForeground, ColorSetting::Dynamic);
        assert!(!changed_by(&mut s, |s| {
            s.set_setting(DynamicColorSlot::SelectionForeground, ColorSetting::Dynamic);
        }));
    }

    #[test]
    fn set_setting_never_invalidates_for_non_content_slots() {
        for slot in [
            DynamicColorSlot::Cursor,
            DynamicColorSlot::CursorText,
            DynamicColorSlot::VisualBell,
        ] {
            let mut s = state();
            for setting in [
                ColorSetting::Dynamic,
                ColorSetting::Fixed((1, 2, 3)),
                ColorSetting::Default,
            ] {
                assert!(
                    !changed_by(&mut s, |s| s.set_setting(slot, setting)),
                    "{slot:?} {setting:?}"
                );
                assert_eq!(s.setting(slot), setting);
            }
        }
    }

    #[test]
    fn screen_inversion_is_recorded_without_invalidating() {
        let mut s = state();
        assert_eq!(s.screen_inversion(), ScreenInversion::Normal);
        assert!(!changed_by(&mut s, |s| {
            s.set_screen_inversion(ScreenInversion::Reversed);
        }));
        assert_eq!(s.screen_inversion(), ScreenInversion::Reversed);
    }

    #[test]
    fn restore_of_overrides_equal_to_the_theme_keeps_the_arc() {
        let mut s = state();
        let saved = {
            s.set_palette(1, CATPPUCCIN_MOCHA.ansi[1]);
            s.set_dynamic(DynamicColorSlot::Foreground, CATPPUCCIN_MOCHA.foreground);
            s.snapshot_overrides()
        };
        s.reset_palette_all();
        s.reset_dynamic_all();
        assert!(!changed_by(&mut s, |s| s.restore_overrides(&saved)));
        // The override itself is back, though it shows nothing new.
        assert_eq!(
            s.dynamic(DynamicColorSlot::Foreground),
            Some(CATPPUCCIN_MOCHA.foreground)
        );
        assert_eq!(*s.palette(), saved.palette);
    }

    #[test]
    fn restore_of_a_different_palette_or_foreground_builds_a_new_arc() {
        let mut s = state();
        let defaults = s.snapshot_overrides();
        s.set_palette(1, (1, 2, 3));
        assert!(changed_by(&mut s, |s| s.restore_overrides(&defaults)));
        s.set_dynamic(DynamicColorSlot::Foreground, (1, 2, 3));
        assert!(changed_by(&mut s, |s| s.restore_overrides(&defaults)));
    }

    fn slot(n: u8) -> TransparentColorIndex {
        TransparentColorIndex::new(n).expect("slot in 1..=7")
    }

    #[test]
    fn transparent_settings_are_stored_resolved_and_reset_without_touching_the_cache() {
        use freminal_common::colors::{TransparentBackgroundColor, TransparentOpacity};

        let mut s = state();
        let color = TransparentBackgroundColor {
            rgb: (1, 2, 3),
            opacity: TransparentOpacity::Window,
        };
        assert_eq!(
            s.transparent_setting(slot(2)),
            TransparentColorSetting::Default
        );
        assert!(s.transparent_background_colors().is_empty());

        assert!(!changed_by(&mut s, |s| {
            s.set_transparent_setting(slot(2), TransparentColorSetting::Fixed(color));
        }));
        assert_eq!(s.transparent_background_colors().get(slot(2)), Some(color));

        s.set_transparent_setting(slot(2), TransparentColorSetting::Unset);
        assert!(s.transparent_background_colors().is_empty());

        s.set_transparent_setting(slot(5), TransparentColorSetting::Fixed(color));
        s.reset_transparent_all();
        assert_eq!(
            s.transparent_setting(slot(5)),
            TransparentColorSetting::Default
        );
    }

    #[test]
    fn restore_overrides_brings_back_the_saved_transparent_settings() {
        let mut s = state();
        let saved = s.snapshot_overrides();
        s.set_transparent_setting(slot(1), TransparentColorSetting::Unset);
        s.restore_overrides(&saved);
        assert_eq!(
            s.transparent_setting(slot(1)),
            TransparentColorSetting::Default
        );
    }

    #[test]
    fn window_background_opacity_defaults_to_opaque_clamps_and_ignores_nan() {
        let mut s = state();
        assert!((s.window_background_opacity() - 1.0).abs() < f32::EPSILON);
        let with = |window_opacity: f32| BackgroundTransparency {
            window_opacity,
            configured: TransparentBackgroundColors::empty(),
        };
        s.set_background_transparency(with(0.3));
        s.set_background_transparency(with(f32::NAN));
        assert!((s.window_background_opacity() - 0.3).abs() < f32::EPSILON);
        s.set_background_transparency(with(-1.0));
        assert!(s.window_background_opacity().abs() < f32::EPSILON);
        s.set_background_transparency(with(2.0));
        assert!((s.window_background_opacity() - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn delivered_configured_colours_replace_the_previous_list_and_survive_a_nan_opacity() {
        use freminal_common::colors::{TransparentBackgroundColor, TransparentOpacity};

        let mut s = state();
        let color = TransparentBackgroundColor {
            rgb: (9, 8, 7),
            opacity: TransparentOpacity::Window,
        };
        s.set_background_transparency(BackgroundTransparency {
            window_opacity: f32::NAN,
            configured: TransparentBackgroundColors::empty().with(slot(3), Some(color)),
        });
        assert_eq!(s.transparent_background_colors().get(slot(3)), Some(color));
        assert!((s.window_background_opacity() - 1.0).abs() < f32::EPSILON);

        s.set_background_transparency(BackgroundTransparency::default());
        assert!(s.transparent_background_colors().is_empty());
    }

    #[test]
    fn palette_accessors_reflect_overrides() {
        let mut s = state();
        assert_eq!(s.palette_rgb(5), CATPPUCCIN_MOCHA.ansi[5]);
        s.set_palette(5, (10, 20, 30));
        assert_eq!(s.palette_rgb(5), (10, 20, 30));
        assert_eq!(s.palette().rgb(5, s.theme()), (10, 20, 30));
    }
}
