// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use conv2::ConvUtil;
use egui::Color32;
use freminal_common::colors::{CellRelativeColor, ColorSetting, ResolvedColors, TerminalColor};
use freminal_common::themes::ThemePalette;

/// Convert an `(r, g, b)` tuple to a `Color32`.
#[must_use]
pub const fn rgb_to_color32(rgb: (u8, u8, u8)) -> Color32 {
    Color32::from_rgb(rgb.0, rgb.1, rgb.2)
}

/// Convert an `(r, g, b)` tuple to `[f32; 4]` RGBA with alpha 1.0.
#[must_use]
pub(crate) const fn rgb_to_f32(rgb: (u8, u8, u8)) -> [f32; 4] {
    [
        rgb.0 as f32 / 255.0,
        rgb.1 as f32 / 255.0,
        rgb.2 as f32 / 255.0,
        1.0,
    ]
}

// ---------------------------------------------------------------------------
//  Theme-derived accessors used by renderer.rs
// ---------------------------------------------------------------------------

/// Selection background color as `[f32; 4]`, resolved from the pane's
/// [`ResolvedColors`] (theme value or OSC 17 override).
#[must_use]
pub const fn selection_bg_f(colors: &ResolvedColors) -> [f32; 4] {
    rgb_to_f32(
        colors
            .selection_background
            .resolve(colors.foreground, colors.background),
    )
}

/// Selection foreground color as `[f32; 4]`, resolved from the pane's
/// [`ResolvedColors`] (theme value or OSC 19 override).
#[must_use]
pub const fn selection_fg_f(colors: &ResolvedColors) -> [f32; 4] {
    rgb_to_f32(
        colors
            .selection_foreground
            .resolve(colors.foreground, colors.background),
    )
}

/// Cursor color as `[f32; 4]`: the explicit colour when the cursor is
/// [`ColorSetting::Fixed`], else the active theme's cursor colour.
///
/// A [`ColorSetting::Dynamic`] cursor takes its colour from the cell it is on,
/// which this function has no access to; it shows the theme colour here. The
/// main cursor does not go through this for `Dynamic`: it reads its cell
/// (`frame_dirty::main_cursor_color`).
#[must_use]
pub const fn cursor_f(theme: &ThemePalette, cursor: ColorSetting) -> [f32; 4] {
    match cursor {
        ColorSetting::Fixed(rgb) => rgb_to_f32(rgb),
        ColorSetting::Default | ColorSetting::Dynamic => rgb_to_f32(theme.cursor),
    }
}

/// Selection background for one cell.
///
/// `cell_foreground` and `cell_background` are the cell's effective colours,
/// SGR 7 and DECSCNM composed. An explicit selection colour wins; a
/// cell-relative one takes the cell's own foreground or background, which is
/// reverse video.
#[must_use]
pub const fn selection_bg_cell_f(
    colors: &ResolvedColors,
    cell_foreground: (u8, u8, u8),
    cell_background: (u8, u8, u8),
) -> [f32; 4] {
    rgb_to_f32(
        colors
            .selection_background
            .resolve(cell_foreground, cell_background),
    )
}

/// Text colour of a selected glyph: the explicit selection foreground, or the
/// glyph's own `cell_foreground` / the cell's background (`cell_background`,
/// evaluated only then) when the setting is cell-relative.
#[must_use]
pub fn selection_text_f(
    colors: &ResolvedColors,
    cell_foreground: [f32; 4],
    cell_background: impl FnOnce() -> [f32; 4],
) -> [f32; 4] {
    match colors.selection_foreground {
        CellRelativeColor::Fixed(rgb) => rgb_to_f32(rgb),
        CellRelativeColor::CellForeground => cell_foreground,
        CellRelativeColor::CellBackground => cell_background(),
    }
}

/// Background color for non-current search matches as `[f32; 4]`.
///
/// Fixed to a bright yellow (#FFD700) with 70% opacity so the underlying
/// text remains visible regardless of the active theme.
#[must_use]
pub const fn search_match_bg_f() -> [f32; 4] {
    // #FFD700 at 70% opacity — visible on both light and dark backgrounds.
    [1.0, 0.843_137_26, 0.0, 0.7]
}

/// Background color for the *current* (focused) search match as `[f32; 4]`.
///
/// Fixed to a vivid orange (#FF8C00) at 85% opacity so the active match
/// is clearly distinguished from surrounding non-current matches.
#[must_use]
pub const fn search_current_bg_f() -> [f32; 4] {
    // #FF8C00 at 85% opacity.
    [1.0, 0.549_019_63, 0.0, 0.85]
}

/// Background tint for the OSC 133 command block currently under the
/// mouse cursor, as `[f32; 4]`.
///
/// A tint over whole rows has no single cell to take a cell-relative
/// selection colour from, so it resolves one against the pane's default
/// foreground and background.
///
/// Derived from the resolved selection color at reduced alpha (≈25%) so
/// the hover indicator is visually distinct from a real selection while
/// still using a color the user has implicitly approved. The lower
/// alpha also keeps the underlying text readable.
#[must_use]
pub const fn command_block_hover_bg_f(colors: &ResolvedColors) -> [f32; 4] {
    let [r, g, b, _] = rgb_to_f32(
        colors
            .selection_background
            .resolve(colors.foreground, colors.background),
    );
    [r, g, b, 0.25]
}

// ---------------------------------------------------------------------------
//  Color conversion functions
// ---------------------------------------------------------------------------

/// Map a `TerminalColor` to an egui `Color32`, applying faint dimming if requested.
///
/// Named colors are resolved from the active theme palette.
#[must_use]
pub fn internal_color_to_egui(
    color: TerminalColor,
    make_faint: bool,
    theme: &ThemePalette,
) -> Color32 {
    let color_before_faint = match color {
        TerminalColor::Default
        | TerminalColor::DefaultUnderlineColor
        | TerminalColor::DefaultCursorColor => rgb_to_color32(theme.foreground),

        TerminalColor::DefaultBackground => rgb_to_color32(theme.background),

        // Base palette 0-7
        TerminalColor::Black => rgb_to_color32(theme.ansi[0]),
        TerminalColor::Red => rgb_to_color32(theme.ansi[1]),
        TerminalColor::Green => rgb_to_color32(theme.ansi[2]),
        TerminalColor::Yellow => rgb_to_color32(theme.ansi[3]),
        TerminalColor::Blue => rgb_to_color32(theme.ansi[4]),
        TerminalColor::Magenta => rgb_to_color32(theme.ansi[5]),
        TerminalColor::Cyan => rgb_to_color32(theme.ansi[6]),
        TerminalColor::White => rgb_to_color32(theme.ansi[7]),

        // Bright palette 8-15
        TerminalColor::BrightBlack => rgb_to_color32(theme.ansi[8]),
        TerminalColor::BrightRed => rgb_to_color32(theme.ansi[9]),
        TerminalColor::BrightGreen => rgb_to_color32(theme.ansi[10]),
        TerminalColor::BrightYellow => rgb_to_color32(theme.ansi[11]),
        TerminalColor::BrightBlue => rgb_to_color32(theme.ansi[12]),
        TerminalColor::BrightMagenta => rgb_to_color32(theme.ansi[13]),
        TerminalColor::BrightCyan => rgb_to_color32(theme.ansi[14]),
        TerminalColor::BrightWhite => rgb_to_color32(theme.ansi[15]),

        TerminalColor::Custom(r, g, b) => Color32::from_rgb(r, g, b),

        // This egui path serves chrome only; terminal cells (which keep their
        // `PaletteIndex`) resolve through `ResolvedColors` in
        // `internal_color_to_gl`. For totality, resolve against the theme's
        // default palette (no OSC 4 overrides are visible here).
        TerminalColor::PaletteIndex(_idx) => {
            let resolved = color.resolve_palette_default(theme);
            return internal_color_to_egui(resolved, make_faint, theme);
        }
    };

    if make_faint {
        color_before_faint.gamma_multiply(0.5)
    } else {
        color_before_faint
    }
}

/// Map a `TerminalColor` to an egui `Color32` with an explicit alpha channel.
///
/// The base RGB values come from [`internal_color_to_egui`]; `alpha` (`0.0`–`1.0`)
/// is applied on top of the result.  This is used to make panel/window fills
/// semi-transparent when `background_opacity < 1.0`.
#[must_use]
pub fn internal_color_to_egui_with_alpha(
    color: TerminalColor,
    make_faint: bool,
    theme: &ThemePalette,
    alpha: f32,
) -> Color32 {
    let base = internal_color_to_egui(color, make_faint, theme);
    let [r, g, b, _] = base.to_array();
    let a = (alpha.clamp(0.0, 1.0) * 255.0)
        .approx_as::<u8>()
        .unwrap_or(0);
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

/// Map a `TerminalColor` to an `[f32; 4]` RGBA value for GL vertex attributes.
///
/// The colour is resolved through the pane's [`ResolvedColors`], so OSC 4
/// palette overrides and OSC 10/11/17/19 dynamic overrides are honoured.
///
/// Faint dimming is applied by halving the alpha channel (`base[3] * 0.5`).
/// This differs from the egui path ([`internal_color_to_egui`]), which uses
/// `Color32::gamma_multiply(0.5)` and therefore dims the RGB channels instead.
///
/// This stays an out-of-line function on purpose: the decoration and foreground
/// builders call it, and inlining it into them bloats their per-style loops.
/// The background builder, which converts a colour per run, calls
/// `internal_color_to_gl_core` instead so the conversion inlines there.
#[inline(never)]
#[must_use]
pub fn internal_color_to_gl(
    color: TerminalColor,
    make_faint: bool,
    colors: &ResolvedColors,
) -> [f32; 4] {
    internal_color_to_gl_core(color, make_faint, colors)
}

/// The conversion behind [`internal_color_to_gl`], marked `#[inline]` so a
/// caller that wants it inlined can opt in by calling this directly. Output is
/// identical to [`internal_color_to_gl`].
#[inline]
#[must_use]
pub(super) fn internal_color_to_gl_core(
    color: TerminalColor,
    make_faint: bool,
    colors: &ResolvedColors,
) -> [f32; 4] {
    let base = rgb_to_f32(colors.rgb(color));

    if make_faint {
        [base[0], base[1], base[2], base[3] * 0.5]
    } else {
        base
    }
}

// ---------------------------------------------------------------------------
//  Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use freminal_common::colors::{
        ColorPalette, ColorSetting, DynamicColorOverrides, DynamicColorSlot,
    };
    use freminal_common::themes;

    const THEME: &ThemePalette = &themes::CATPPUCCIN_MOCHA;

    /// `ResolvedColors` for the test theme with no OSC 4 / dynamic overrides.
    fn resolved() -> ResolvedColors {
        ResolvedColors::resolve(
            THEME,
            &ColorPalette::default(),
            &DynamicColorOverrides::default(),
        )
    }

    /// Helper: `Color32` from a theme (r,g,b) tuple.
    fn c32(rgb: (u8, u8, u8)) -> Color32 {
        Color32::from_rgb(rgb.0, rgb.1, rgb.2)
    }

    /// Helper: `[f32; 4]` from a theme (r,g,b) tuple.
    fn f4(rgb: (u8, u8, u8)) -> [f32; 4] {
        [
            f32::from(rgb.0) / 255.0,
            f32::from(rgb.1) / 255.0,
            f32::from(rgb.2) / 255.0,
            1.0,
        ]
    }

    /// Verify that `internal_color_to_egui` reads theme values correctly.
    #[test]
    fn internal_color_to_egui_reads_theme() {
        assert_eq!(
            internal_color_to_egui(TerminalColor::Default, false, THEME),
            c32(THEME.foreground)
        );
        assert_eq!(
            internal_color_to_egui(TerminalColor::DefaultBackground, false, THEME),
            c32(THEME.background)
        );
        assert_eq!(
            internal_color_to_egui(TerminalColor::Red, false, THEME),
            c32(THEME.ansi[1])
        );
        assert_eq!(
            internal_color_to_egui(TerminalColor::BrightCyan, false, THEME),
            c32(THEME.ansi[14])
        );
    }

    /// Verify that `internal_color_to_gl` reads theme values correctly.
    #[test]
    fn internal_color_to_gl_reads_theme() {
        fn assert_gl_eq(actual: [f32; 4], expected: [f32; 4], label: &str) {
            assert!(
                actual
                    .iter()
                    .zip(expected.iter())
                    .all(|(a, e)| (a - e).abs() < f32::EPSILON),
                "{label}: expected {expected:?}, got {actual:?}"
            );
        }
        assert_gl_eq(
            internal_color_to_gl(TerminalColor::Default, false, &resolved()),
            f4(THEME.foreground),
            "Default",
        );
        assert_gl_eq(
            internal_color_to_gl(TerminalColor::DefaultBackground, false, &resolved()),
            f4(THEME.background),
            "DefaultBackground",
        );
        assert_gl_eq(
            internal_color_to_gl(TerminalColor::Red, false, &resolved()),
            f4(THEME.ansi[1]),
            "Red",
        );
    }

    /// Faint dimming halves the alpha in the GL path.
    #[test]
    fn faint_dims_alpha_gl() {
        let normal = internal_color_to_gl(TerminalColor::Red, false, &resolved());
        let faint = internal_color_to_gl(TerminalColor::Red, true, &resolved());
        assert!(normal[3].mul_add(-0.5, faint[3]).abs() < f32::EPSILON);
        // RGB channels unchanged.
        assert!((faint[0] - normal[0]).abs() < f32::EPSILON);
        assert!((faint[1] - normal[1]).abs() < f32::EPSILON);
        assert!((faint[2] - normal[2]).abs() < f32::EPSILON);
    }

    /// Custom colors pass through correctly.
    #[test]
    fn custom_color_passthrough() {
        let c = internal_color_to_egui(TerminalColor::Custom(0xAB, 0xCD, 0xEF), false, THEME);
        assert_eq!(c, Color32::from_rgb(0xAB, 0xCD, 0xEF));

        let gl_val =
            internal_color_to_gl(TerminalColor::Custom(0xAB, 0xCD, 0xEF), false, &resolved());
        let tolerance = 1.0 / 255.0 + f32::EPSILON;
        assert!((gl_val[0] - f32::from(0xAB_u8) / 255.0).abs() < tolerance);
        assert!((gl_val[1] - f32::from(0xCD_u8) / 255.0).abs() < tolerance);
        assert!((gl_val[2] - f32::from(0xEF_u8) / 255.0).abs() < tolerance);
        assert!((gl_val[3] - 1.0).abs() < f32::EPSILON);
    }

    /// `PaletteIndex` resolves recursively in both paths.
    #[test]
    fn palette_index_resolves() {
        // Index 1 = Red in the Catppuccin Mocha palette.
        let c = internal_color_to_egui(TerminalColor::PaletteIndex(1), false, THEME);
        assert_eq!(c, c32(THEME.ansi[1]));

        let gl_val = internal_color_to_gl(TerminalColor::PaletteIndex(1), false, &resolved());
        let expected = f4(THEME.ansi[1]);
        assert!(
            gl_val
                .iter()
                .zip(expected.iter())
                .all(|(a, e)| (a - e).abs() < f32::EPSILON),
            "PaletteIndex(1) GL should match theme.ansi[1]"
        );
    }

    /// `f32` and `Color32` paths agree for the same theme color.
    #[test]
    fn f32_matches_color32_for_theme() {
        let check = |label: &str, color: TerminalColor| {
            let c32 = internal_color_to_egui(color, false, THEME);
            let gl = internal_color_to_gl(color, false, &resolved());
            let rgba = c32.to_array();
            let tolerance = 1.0 / 255.0 + f32::EPSILON;
            assert!(
                (gl[0] - f32::from(rgba[0]) / 255.0).abs() < tolerance,
                "{label} R mismatch"
            );
            assert!(
                (gl[1] - f32::from(rgba[1]) / 255.0).abs() < tolerance,
                "{label} G mismatch"
            );
            assert!(
                (gl[2] - f32::from(rgba[2]) / 255.0).abs() < tolerance,
                "{label} B mismatch"
            );
        };

        check("Default", TerminalColor::Default);
        check("DefaultBackground", TerminalColor::DefaultBackground);
        check("Black", TerminalColor::Black);
        check("Red", TerminalColor::Red);
        check("Green", TerminalColor::Green);
        check("Yellow", TerminalColor::Yellow);
        check("Blue", TerminalColor::Blue);
        check("Magenta", TerminalColor::Magenta);
        check("Cyan", TerminalColor::Cyan);
        check("White", TerminalColor::White);
        check("BrightBlack", TerminalColor::BrightBlack);
        check("BrightRed", TerminalColor::BrightRed);
        check("BrightGreen", TerminalColor::BrightGreen);
        check("BrightYellow", TerminalColor::BrightYellow);
        check("BrightBlue", TerminalColor::BrightBlue);
        check("BrightMagenta", TerminalColor::BrightMagenta);
        check("BrightCyan", TerminalColor::BrightCyan);
        check("BrightWhite", TerminalColor::BrightWhite);
    }

    /// Theme-derived accessors produce correct values.
    #[test]
    fn theme_accessor_fns() {
        let sel_bg = selection_bg_f(&resolved());
        let expected = f4(THEME.selection_bg);
        assert!(
            sel_bg
                .iter()
                .zip(expected.iter())
                .all(|(a, e)| (a - e).abs() < f32::EPSILON),
            "selection_bg_f mismatch"
        );

        let sel_fg_color = selection_fg_f(&resolved());
        let expected = f4(THEME.selection_fg);
        assert!(
            sel_fg_color
                .iter()
                .zip(expected.iter())
                .all(|(a, e)| (a - e).abs() < f32::EPSILON),
            "selection_fg_f mismatch"
        );

        let cur = cursor_f(THEME, ColorSetting::Default);
        let expected = f4(THEME.cursor);
        assert!(
            cur.iter()
                .zip(expected.iter())
                .all(|(a, e)| (a - e).abs() < f32::EPSILON),
            "cursor_f mismatch"
        );
    }

    /// `internal_color_to_egui_with_alpha` with `alpha = 1.0` produces the
    /// same RGB as `internal_color_to_egui` (regression guard).
    #[test]
    fn with_alpha_1_matches_base() {
        let base = internal_color_to_egui(TerminalColor::DefaultBackground, false, THEME);
        let with_alpha =
            internal_color_to_egui_with_alpha(TerminalColor::DefaultBackground, false, THEME, 1.0);
        assert_eq!(base.r(), with_alpha.r());
        assert_eq!(base.g(), with_alpha.g());
        assert_eq!(base.b(), with_alpha.b());
        assert_eq!(with_alpha.a(), 255);
    }

    /// `internal_color_to_egui_with_alpha` applies the alpha channel correctly.
    #[test]
    fn with_alpha_half() {
        let with_alpha =
            internal_color_to_egui_with_alpha(TerminalColor::DefaultBackground, false, THEME, 0.5);
        // 0.5 * 255 = 127.5 → truncated to 127
        assert_eq!(with_alpha.a(), 127);
    }

    /// `internal_color_to_egui_with_alpha` clamps alpha to [0.0, 1.0].
    #[test]
    fn with_alpha_clamps() {
        let zero =
            internal_color_to_egui_with_alpha(TerminalColor::DefaultBackground, false, THEME, 0.0);
        assert_eq!(zero.a(), 0);

        let over =
            internal_color_to_egui_with_alpha(TerminalColor::DefaultBackground, false, THEME, 2.0);
        assert_eq!(over.a(), 255);

        let under =
            internal_color_to_egui_with_alpha(TerminalColor::DefaultBackground, false, THEME, -1.0);
        assert_eq!(under.a(), 0);
    }

    fn assert_gl_eq(actual: [f32; 4], expected: [f32; 4], label: &str) {
        assert!(
            actual
                .iter()
                .zip(expected.iter())
                .all(|(a, e)| (a - e).abs() < f32::EPSILON),
            "{label}: expected {expected:?}, got {actual:?}"
        );
    }

    /// An OSC 4 override of palette[1] recolours both `Red` and `PaletteIndex(1)`.
    #[test]
    fn gl_follows_palette_override() {
        let mut palette = ColorPalette::default();
        palette.set(1, 10, 20, 30);
        let colors = ResolvedColors::resolve(THEME, &palette, &DynamicColorOverrides::default());
        let expected = f4((10, 20, 30));
        assert_gl_eq(
            internal_color_to_gl(TerminalColor::Red, false, &colors),
            expected,
            "Red",
        );
        assert_gl_eq(
            internal_color_to_gl(TerminalColor::PaletteIndex(1), false, &colors),
            expected,
            "PaletteIndex(1)",
        );
    }

    /// Dynamic fg/bg overrides recolour the `Default*` variants in the GL path.
    #[test]
    fn gl_follows_dynamic_fg_bg_override() {
        let mut dynamic = DynamicColorOverrides::default();
        dynamic.set(DynamicColorSlot::Foreground, ColorSetting::Fixed((1, 2, 3)));
        dynamic.set(DynamicColorSlot::Background, ColorSetting::Fixed((4, 5, 6)));
        let colors = ResolvedColors::resolve(THEME, &ColorPalette::default(), &dynamic);
        assert_gl_eq(
            internal_color_to_gl(TerminalColor::Default, false, &colors),
            f4((1, 2, 3)),
            "Default",
        );
        assert_gl_eq(
            internal_color_to_gl(TerminalColor::DefaultUnderlineColor, false, &colors),
            f4((1, 2, 3)),
            "DefaultUnderlineColor",
        );
        assert_gl_eq(
            internal_color_to_gl(TerminalColor::DefaultBackground, false, &colors),
            f4((4, 5, 6)),
            "DefaultBackground",
        );
    }

    /// Selection and hover accessors follow the dynamic selection overrides.
    #[test]
    fn selection_accessors_follow_dynamic_overrides() {
        let mut dynamic = DynamicColorOverrides::default();
        dynamic.set(
            DynamicColorSlot::SelectionBackground,
            ColorSetting::Fixed((7, 8, 9)),
        );
        dynamic.set(
            DynamicColorSlot::SelectionForeground,
            ColorSetting::Fixed((10, 11, 12)),
        );
        let colors = ResolvedColors::resolve(THEME, &ColorPalette::default(), &dynamic);
        assert_gl_eq(selection_bg_f(&colors), f4((7, 8, 9)), "selection_bg_f");
        assert_gl_eq(selection_fg_f(&colors), f4((10, 11, 12)), "selection_fg_f");
        let hover = command_block_hover_bg_f(&colors);
        let base = f4((7, 8, 9));
        assert_gl_eq(
            hover,
            [base[0], base[1], base[2], 0.25],
            "command_block_hover_bg_f",
        );
    }
}
