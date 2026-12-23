// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Colour resolution for palette-indexed inline images.
//!
//! The kitty graphics protocol lets a client transmit an image as palette
//! indices (`f=8`: one index per pixel; `f=16`: an index then a straight
//! alpha byte) instead of colours. The indices are resolved against the
//! pane's *current* colours, so the image follows theme switches and the
//! OSC 4/10/11/12/17/19 overrides. The terminal stores and snapshots the
//! indices unchanged; this module turns them into the RGBA a GL texture
//! needs.
//!
//! The index table is the protocol's "Indexed color data" section:
//!
//! | Index   | Colour                                                  |
//! | ------- | ------------------------------------------------------- |
//! | 0-247   | the pane's 256-colour palette entry (OSC 4 applies)     |
//! | 248     | the default background                                  |
//! | 249     | the default foreground                                  |
//! | 250     | the selection background (see below)                    |
//! | 251     | the selection foreground (see below)                    |
//! | 252     | the cursor colour (see below)                           |
//! | 253     | the cursor text colour (see below)                      |
//! | 254     | ANSI blue, `palette[4]`                                 |
//! | 255     | the default foreground (reserved)                       |
//!
//! Index 254 is the colour the spec calls the URL hover highlight. Freminal
//! has no such colour, so it uses ANSI blue, the colour its chrome already
//! gives hyperlinks.
//!
//! Indices 250-253 are the colours of settings that may mean "take the colour
//! from the cell it is drawn over". An image has no such cell, and the spec
//! says what to use then: the default foreground for 250 and 252, the default
//! background for 251 and 253 (the pane's resolved ones, OSC 10 and 11
//! included). Otherwise each is the setting's explicit colour, or, unset, the
//! theme's cursor colour for 252 and the default background for 253:
//!
//! | Index | Explicit colour           | Cell-relative setting | Unset              |
//! | ----- | ------------------------- | --------------------- | ------------------ |
//! | 250   | selection background      | default foreground    | (never unset)      |
//! | 251   | selection foreground      | default background    | (never unset)      |
//! | 252   | cursor (OSC 12, 21)       | default foreground    | the theme's cursor |
//! | 253   | cursor text (OSC 21)      | default background    | default background |
//!
//! Index 253 is the default background whether the cursor text setting is
//! unset or dynamic. This is deliberate: an unset cursor text is not a single
//! colour (`OSC 21 cursor_text=?` answers empty), the cell-relative reading is
//! the default background, and an image has no cell, so the two settings
//! resolve alike. The theme's own cursor text colour is not used.
//!
//! The selection settings are never unset: an unset one is already resolved to
//! the theme's colour in [`ResolvedColors`].

use freminal_common::colors::{CellRelativeColor, ColorSetting, CursorColors, ResolvedColors};
use freminal_common::themes::ThemePalette;
use freminal_terminal_emulator::ImagePixelFormat;

/// Indices below this value select a palette entry directly.
const DIRECT_PALETTE_LEN: u8 = 248;
/// Index of the default background.
const INDEX_BACKGROUND: u8 = 248;
/// Index of the default foreground.
const INDEX_FOREGROUND: u8 = 249;
/// Index of the selection background.
const INDEX_SELECTION_BACKGROUND: u8 = 250;
/// Index of the selection foreground.
const INDEX_SELECTION_FOREGROUND: u8 = 251;
/// Index of the cursor colour.
const INDEX_CURSOR: u8 = 252;
/// Index of the cursor text colour.
const INDEX_CURSOR_TEXT: u8 = 253;
/// Index of the hyperlink highlight (ANSI blue).
const INDEX_LINK: u8 = 254;
/// Index reserved by the protocol; it resolves to the default foreground.
const INDEX_RESERVED: u8 = 255;
/// The palette entry index 254 resolves to: ANSI blue.
const LINK_PALETTE_ENTRY: usize = 4;

/// The two colours of an indexed image's palette that the pane's resolved
/// colours do not carry: the cursor colour and the cursor text colour.
///
/// They are kept apart from [`ResolvedColors`] because the cursor colour
/// changes through the cursor-only render path (OSC 12), which must not be
/// forced onto the full-rebuild path unless an indexed image is on screen.
/// Both the colour bundle and the render cache's change baseline derive from
/// [`Self::of`], so they cannot disagree about what "the cursor colours" are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CursorImageColors {
    /// Index 252: the cursor's explicit colour, the default foreground when
    /// it is dynamic, else the theme's cursor colour.
    pub cursor: (u8, u8, u8),
    /// Index 253: the cursor text's explicit colour, else the default
    /// background (unset and dynamic alike).
    pub cursor_text: (u8, u8, u8),
}

impl CursorImageColors {
    /// The cursor colours a pane draws indexed images with.
    ///
    /// An explicit colour is used as is. An unset cursor is `theme`'s. A
    /// dynamic one (the cell's own colour, which an image has no cell for)
    /// is the default foreground for the cursor and the default background for
    /// the cursor text, as `resolved` has them. An unset cursor text is the
    /// default background too, exactly as a dynamic one is.
    #[must_use]
    pub const fn of(theme: &ThemePalette, resolved: &ResolvedColors, colors: CursorColors) -> Self {
        Self {
            cursor: match colors.cursor {
                ColorSetting::Fixed(rgb) => rgb,
                ColorSetting::Default => theme.cursor,
                ColorSetting::Dynamic => resolved.foreground,
            },
            cursor_text: match colors.text {
                ColorSetting::Fixed(rgb) => rgb,
                ColorSetting::Default | ColorSetting::Dynamic => resolved.background,
            },
        }
    }
}

/// Every colour an indexed image's indices resolve to, bundled so the
/// renderer takes one value rather than a positional parameter per colour.
///
/// Compared exactly (`PartialEq`): two values are equal only when every index
/// resolves to the same RGB. See [`ImagePalette`] for how a change is
/// tracked across frames, and the module documentation for the index table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImagePaletteColors {
    /// The pane's resolved palette, default and selection colours.
    resolved: ResolvedColors,
    /// Index 252 and 253.
    cursor: CursorImageColors,
}

impl ImagePaletteColors {
    /// Bundle the pane's `resolved` colours with its `cursor` colours.
    #[must_use]
    pub fn new(resolved: &ResolvedColors, cursor: CursorImageColors) -> Self {
        Self {
            resolved: resolved.clone(),
            cursor,
        }
    }

    /// The cursor colours this bundle was built with.
    #[must_use]
    pub const fn cursor_colors(&self) -> CursorImageColors {
        self.cursor
    }

    /// The RGB an index resolves to.
    #[must_use]
    pub fn rgb(&self, index: u8) -> (u8, u8, u8) {
        match index {
            0..DIRECT_PALETTE_LEN => self.resolved.palette[usize::from(index)],
            INDEX_BACKGROUND => self.resolved.background,
            INDEX_FOREGROUND | INDEX_RESERVED => self.resolved.foreground,
            INDEX_SELECTION_BACKGROUND => match self.resolved.selection_background {
                CellRelativeColor::Fixed(rgb) => rgb,
                CellRelativeColor::CellForeground | CellRelativeColor::CellBackground => {
                    self.resolved.foreground
                }
            },
            INDEX_SELECTION_FOREGROUND => match self.resolved.selection_foreground {
                CellRelativeColor::Fixed(rgb) => rgb,
                CellRelativeColor::CellForeground | CellRelativeColor::CellBackground => {
                    self.resolved.background
                }
            },
            INDEX_CURSOR => self.cursor.cursor,
            INDEX_CURSOR_TEXT => self.cursor.cursor_text,
            INDEX_LINK => self.resolved.palette[LINK_PALETTE_ENTRY],
        }
    }
}

/// Identifies one version of a pane's [`ImagePaletteColors`]: it changes
/// exactly when the colours change, and is never reused.
///
/// A texture records the generation it was resolved under, and is stale
/// exactly when the renderer's generation has moved on. It is a plain
/// counter, so identity is exact: unlike a hash it cannot collide. It
/// saturates instead of wrapping so a value could never be reused; reaching
/// `u64::MAX` would take longer than the lifetime of the process (one bump
/// per full rebuild at a thousand rebuilds a second is half a billion years).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ImagePaletteGeneration(u64);

impl ImagePaletteGeneration {
    /// The generation after this one.
    #[must_use]
    pub const fn next(self) -> Self {
        Self(self.0.saturating_add(1))
    }
}

/// A pane's current [`ImagePaletteColors`] together with their
/// [`ImagePaletteGeneration`]: the one bundle the renderer takes next to
/// [`super::PaneBackground`].
///
/// The generation advances only inside [`Self::replace_if_changed`], and only
/// when the new colours are not exactly the current ones, so a rebuild that
/// leaves every colour alone leaves every indexed texture current.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ImagePalette {
    /// The colours indexed images resolve through.
    colors: ImagePaletteColors,
    /// Which version of `colors` this is.
    generation: ImagePaletteGeneration,
}

impl ImagePalette {
    /// Make `colors` current. If they differ from the current colours in any
    /// way they replace them and the generation advances; if they are equal
    /// nothing changes. Returns the generation now current.
    pub fn replace_if_changed(&mut self, colors: ImagePaletteColors) -> ImagePaletteGeneration {
        if self.colors != colors {
            self.colors = colors;
            self.generation = self.generation.next();
        }
        self.generation
    }

    /// The current colours.
    #[must_use]
    pub const fn colors(&self) -> &ImagePaletteColors {
        &self.colors
    }

    /// The generation of the current colours.
    #[must_use]
    pub const fn generation(&self) -> ImagePaletteGeneration {
        self.generation
    }
}

impl Default for ImagePaletteColors {
    /// All-black colours: a placeholder for a renderer that draws no indexed
    /// image (the headless harness), never a meaningful palette.
    fn default() -> Self {
        let black = (0, 0, 0);
        Self::new(
            &ResolvedColors {
                palette: [black; 256],
                foreground: black,
                background: black,
                selection_background: CellRelativeColor::Fixed(black),
                selection_foreground: CellRelativeColor::Fixed(black),
            },
            CursorImageColors::default(),
        )
    }
}

/// Resolve `pixels`, laid out as `format`, to straight RGBA bytes under
/// `colors`.
///
/// - [`ImagePixelFormat::Indexed8`]: each byte is an index; the pixel is
///   fully opaque.
/// - [`ImagePixelFormat::IndexedAlpha16`]: each byte pair is an index then a
///   straight alpha, and the alpha is kept (index 248 is not forced opaque).
/// - [`ImagePixelFormat::Rgba8`]: already colours; returned unchanged. The
///   renderer uploads such buffers directly and never calls this.
///
/// The result is four bytes per pixel. A trailing odd byte of an
/// `IndexedAlpha16` buffer is not a whole pixel and is dropped; the store
/// never produces one.
#[must_use]
pub fn resolve_indexed(
    pixels: &[u8],
    format: ImagePixelFormat,
    colors: &ImagePaletteColors,
) -> Vec<u8> {
    match format {
        ImagePixelFormat::Rgba8 => pixels.to_vec(),
        ImagePixelFormat::Indexed8 => {
            let mut out = Vec::with_capacity(pixels.len().saturating_mul(4));
            for &index in pixels {
                let (r, g, b) = colors.rgb(index);
                out.extend_from_slice(&[r, g, b, u8::MAX]);
            }
            out
        }
        ImagePixelFormat::IndexedAlpha16 => {
            let mut out = Vec::with_capacity(pixels.len().saturating_mul(2));
            let (pairs, _trailing_half_pixel) = pixels.as_chunks::<2>();
            for &[index, alpha] in pairs {
                let (r, g, b) = colors.rgb(index);
                out.extend_from_slice(&[r, g, b, alpha]);
            }
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use freminal_common::themes::CATPPUCCIN_MOCHA;

    /// Distinct, recognisable colours: palette entry `i` is
    /// `(i, 255 - i, 7)`, and every special colour is a unique marker that
    /// no palette entry uses.
    fn marker_colors() -> ResolvedColors {
        let mut palette = [(0, 0, 0); 256];
        for (index, entry) in (0..=u8::MAX).zip(palette.iter_mut()) {
            *entry = (index, u8::MAX - index, 7);
        }
        ResolvedColors {
            palette,
            foreground: (201, 1, 1),
            background: (202, 2, 2),
            selection_background: CellRelativeColor::Fixed((203, 3, 3)),
            selection_foreground: CellRelativeColor::Fixed((204, 4, 4)),
        }
    }

    const CURSOR: (u8, u8, u8) = (205, 5, 5);
    const CURSOR_TEXT: (u8, u8, u8) = (206, 6, 6);

    fn colors() -> ImagePaletteColors {
        ImagePaletteColors::new(
            &marker_colors(),
            CursorImageColors {
                cursor: CURSOR,
                cursor_text: CURSOR_TEXT,
            },
        )
    }

    /// The colour the protocol assigns to `index`, written out as a table
    /// rather than derived from the production match.
    fn expected_rgb(index: u8) -> (u8, u8, u8) {
        match index {
            0..=247 => (index, u8::MAX - index, 7),
            248 => (202, 2, 2),
            249 | 255 => (201, 1, 1),
            250 => (203, 3, 3),
            251 => (204, 4, 4),
            252 => CURSOR,
            253 => CURSOR_TEXT,
            254 => (4, 251, 7),
        }
    }

    #[test]
    fn every_index_of_an_indexed8_image_resolves_to_its_opaque_colour() {
        let pixels: Vec<u8> = (0..=u8::MAX).collect();
        let rgba = resolve_indexed(&pixels, ImagePixelFormat::Indexed8, &colors());
        assert_eq!(rgba.len(), 256 * 4);
        for index in 0..=u8::MAX {
            let (r, g, b) = expected_rgb(index);
            let at = usize::from(index) * 4;
            assert_eq!(
                rgba[at..at + 4],
                [r, g, b, 255],
                "index {index} must resolve to its colour with alpha 255"
            );
        }
    }

    #[test]
    fn every_index_of_an_indexed_alpha16_image_keeps_its_own_alpha() {
        // Pair every index with an alpha that differs from the index and
        // from 255, so neither a swapped pair nor a forced-opaque alpha
        // could pass.
        let mut pixels = Vec::new();
        for index in 0..=u8::MAX {
            pixels.push(index);
            pixels.push(index.wrapping_mul(3).wrapping_add(1) & 0xfe);
        }
        let rgba = resolve_indexed(&pixels, ImagePixelFormat::IndexedAlpha16, &colors());
        assert_eq!(rgba.len(), 256 * 4);
        for index in 0..=u8::MAX {
            let (r, g, b) = expected_rgb(index);
            let alpha = index.wrapping_mul(3).wrapping_add(1) & 0xfe;
            let at = usize::from(index) * 4;
            assert_eq!(
                rgba[at..at + 4],
                [r, g, b, alpha],
                "index {index} must resolve to its colour with the stored alpha"
            );
        }
    }

    #[test]
    fn the_background_index_is_opaque_in_indexed8_and_alpha_blended_in_indexed_alpha16() {
        let c = colors();
        assert_eq!(
            resolve_indexed(&[248], ImagePixelFormat::Indexed8, &c),
            [202, 2, 2, 255]
        );
        assert_eq!(
            resolve_indexed(&[248, 0], ImagePixelFormat::IndexedAlpha16, &c),
            [202, 2, 2, 0]
        );
    }

    #[test]
    fn index_254_follows_ansi_blue_and_nothing_else() {
        let mut resolved = marker_colors();
        let before = ImagePaletteColors::new(&resolved, CursorImageColors::default());
        assert_eq!(before.rgb(254), (4, 251, 7));

        resolved.palette[4] = (9, 8, 7);
        let after = ImagePaletteColors::new(&resolved, CursorImageColors::default());
        assert_eq!(after.rgb(254), (9, 8, 7), "254 tracks palette[4]");
        assert_eq!(after.rgb(4), (9, 8, 7));
        assert_eq!(after.rgb(12), before.rgb(12), "other entries unchanged");
    }

    fn fixed_cursor(rgb: (u8, u8, u8)) -> CursorColors {
        CursorColors {
            cursor: ColorSetting::Fixed(rgb),
            text: ColorSetting::Default,
        }
    }

    #[test]
    fn indices_252_and_253_come_from_the_cursor_colours() {
        let theme = &CATPPUCCIN_MOCHA;
        let resolved = marker_colors();
        let of = |colors: CursorColors| {
            ImagePaletteColors::new(&resolved, CursorImageColors::of(theme, &resolved, colors))
        };

        let themed = of(CursorColors::default());
        assert_eq!(themed.rgb(252), theme.cursor);
        assert_eq!(themed.rgb(253), resolved.background);

        let overridden = of(fixed_cursor((11, 22, 33)));
        assert_eq!(overridden.rgb(252), (11, 22, 33), "OSC 12 wins for 252");
        assert_eq!(
            overridden.rgb(253),
            resolved.background,
            "the override does not touch the cursor text colour"
        );
    }

    /// Under the default cursor text, index 253 is the resolved default
    /// background (as for a dynamic setting), and follows an OSC 11 override.
    /// The matching `OSC 21 cursor_text=?` reply is empty under the default;
    /// the emulator's own tests pin that.
    #[test]
    fn index_253_under_the_default_cursor_text_is_the_resolved_background() {
        let theme = &CATPPUCCIN_MOCHA;
        let mut resolved = marker_colors();
        let default = CursorColors::default();
        assert_eq!(default.text, ColorSetting::Default);
        let rgb_253 = |resolved: &ResolvedColors| {
            let colors = CursorImageColors::of(theme, resolved, default);
            ImagePaletteColors::new(resolved, colors).rgb(253)
        };
        assert_eq!(rgb_253(&resolved), resolved.background);
        assert_ne!(rgb_253(&resolved), theme.cursor_text);

        resolved.background = (9, 9, 9);
        assert_eq!(rgb_253(&resolved), (9, 9, 9), "follows an OSC 11 override");

        let dynamic = CursorImageColors::of(
            theme,
            &resolved,
            CursorColors {
                cursor: ColorSetting::Default,
                text: ColorSetting::Dynamic,
            },
        );
        assert_eq!(dynamic.cursor_text, rgb_253(&resolved));
    }

    /// Every setting of the cursor and its text: an explicit colour is used,
    /// an unset cursor is the theme's, an unset cursor text is the default
    /// background, and a cell-relative one is the default foreground (252) or
    /// background (253), OSC 10 and 11 included.
    #[test]
    fn indices_252_and_253_follow_every_setting() {
        let theme = &CATPPUCCIN_MOCHA;
        let resolved = marker_colors();
        let at = |cursor: ColorSetting, text: ColorSetting| {
            let colors = CursorImageColors::of(theme, &resolved, CursorColors { cursor, text });
            ImagePaletteColors::new(&resolved, colors)
        };
        let fixed = ColorSetting::Fixed((7, 8, 9));

        let image = at(ColorSetting::Default, ColorSetting::Default);
        assert_eq!(image.rgb(252), theme.cursor);
        assert_eq!(image.rgb(253), resolved.background);

        let image = at(fixed, fixed);
        assert_eq!(image.rgb(252), (7, 8, 9));
        assert_eq!(image.rgb(253), (7, 8, 9));

        let image = at(ColorSetting::Dynamic, ColorSetting::Dynamic);
        assert_eq!(image.rgb(252), resolved.foreground, "dynamic cursor");
        assert_eq!(image.rgb(253), resolved.background, "dynamic text");
        assert_ne!(resolved.foreground, theme.cursor);
        assert_ne!(resolved.background, theme.cursor_text);
    }

    /// Indices 250 and 251 for every selection setting: an explicit colour,
    /// else the default foreground (250) or default background (251).
    #[test]
    fn indices_250_and_251_follow_every_setting() {
        let mut resolved = marker_colors();
        let colors = |resolved: &ResolvedColors| {
            ImagePaletteColors::new(
                resolved,
                CursorImageColors::of(&CATPPUCCIN_MOCHA, resolved, CursorColors::default()),
            )
        };

        resolved.selection_background = CellRelativeColor::Fixed((1, 2, 3));
        resolved.selection_foreground = CellRelativeColor::Fixed((4, 5, 6));
        let image = colors(&resolved);
        assert_eq!(image.rgb(250), (1, 2, 3));
        assert_eq!(image.rgb(251), (4, 5, 6));

        for relative in [
            CellRelativeColor::CellForeground,
            CellRelativeColor::CellBackground,
        ] {
            resolved.selection_background = relative;
            resolved.selection_foreground = relative;
            let image = colors(&resolved);
            assert_eq!(image.rgb(250), resolved.foreground, "{relative:?}");
            assert_eq!(image.rgb(251), resolved.background, "{relative:?}");
        }
    }

    #[test]
    fn cursor_image_colors_of_matches_the_drawn_cursor_choice() {
        let theme = &CATPPUCCIN_MOCHA;
        let resolved = marker_colors();
        assert_eq!(
            CursorImageColors::of(theme, &resolved, CursorColors::default()),
            CursorImageColors {
                cursor: theme.cursor,
                cursor_text: resolved.background,
            }
        );
        assert_eq!(
            CursorImageColors::of(theme, &resolved, fixed_cursor((1, 2, 3))).cursor,
            (1, 2, 3)
        );
    }

    #[test]
    fn empty_buffers_resolve_to_nothing_and_rgba_is_returned_unchanged() {
        let c = colors();
        assert_eq!(
            resolve_indexed(&[], ImagePixelFormat::Indexed8, &c),
            Vec::<u8>::new()
        );
        assert_eq!(
            resolve_indexed(&[], ImagePixelFormat::IndexedAlpha16, &c),
            Vec::<u8>::new()
        );
        let rgba = [1, 2, 3, 4, 5, 6, 7, 8];
        assert_eq!(
            resolve_indexed(&rgba, ImagePixelFormat::Rgba8, &c),
            rgba.to_vec()
        );
    }

    #[test]
    fn a_trailing_half_pixel_of_an_indexed_alpha16_buffer_is_dropped() {
        let rgba = resolve_indexed(&[0, 255, 1], ImagePixelFormat::IndexedAlpha16, &colors());
        assert_eq!(rgba, [0, 255, 7, 255]);
    }

    #[test]
    fn identical_colours_are_equal_and_every_colour_an_index_reads_breaks_equality() {
        let cursor = CursorImageColors {
            cursor: CURSOR,
            cursor_text: CURSOR_TEXT,
        };
        assert_eq!(colors(), colors());

        let mut differing: Vec<(&str, ImagePaletteColors)> = Vec::new();
        let mut variant = |name: &'static str, edit: &dyn Fn(&mut ResolvedColors)| {
            let mut resolved = marker_colors();
            edit(&mut resolved);
            differing.push((name, ImagePaletteColors::new(&resolved, cursor)));
        };
        variant("palette[0]", &|r| r.palette[0] = (0, 0, 0));
        variant("palette[4]", &|r| r.palette[4] = (0, 0, 0));
        variant("palette[247]", &|r| r.palette[247] = (0, 0, 0));
        variant("foreground", &|r| r.foreground = (0, 0, 0));
        variant("background", &|r| r.background = (0, 0, 0));
        variant("selection_background", &|r| {
            r.selection_background = CellRelativeColor::Fixed((0, 0, 0));
        });
        variant("selection_foreground", &|r| {
            r.selection_foreground = CellRelativeColor::Fixed((0, 0, 0));
        });
        for (name, changed) in differing {
            assert_ne!(changed, colors(), "{name} must break equality");
        }

        let moved_cursor = ImagePaletteColors::new(
            &marker_colors(),
            CursorImageColors {
                cursor: (0, 0, 0),
                ..cursor
            },
        );
        assert_ne!(moved_cursor, colors(), "cursor colour");
        let moved_text = ImagePaletteColors::new(
            &marker_colors(),
            CursorImageColors {
                cursor_text: (0, 0, 0),
                ..cursor
            },
        );
        assert_ne!(moved_text, colors(), "cursor text colour");
    }

    #[test]
    fn replacing_with_equal_colours_keeps_the_generation() {
        let mut palette = ImagePalette::default();
        let first = palette.replace_if_changed(colors());
        assert_ne!(
            first,
            ImagePaletteGeneration::default(),
            "colours differ from black"
        );

        let again = palette.replace_if_changed(colors());
        assert_eq!(again, first, "equal colours must not bump the generation");
        assert_eq!(palette.generation(), first);
        assert_eq!(palette.colors(), &colors());
    }

    #[test]
    fn any_colour_change_bumps_the_generation_exactly_once() {
        let mut palette = ImagePalette::default();
        let g1 = palette.replace_if_changed(colors());

        let mut resolved = marker_colors();
        resolved.palette[17] = (9, 9, 9);
        let g2 = palette.replace_if_changed(ImagePaletteColors::new(
            &resolved,
            CursorImageColors {
                cursor: CURSOR,
                cursor_text: CURSOR_TEXT,
            },
        ));
        assert_ne!(g2, g1);
        assert_eq!(palette.colors().rgb(17), (9, 9, 9));

        let g3 = palette.replace_if_changed(ImagePaletteColors::new(
            &resolved,
            CursorImageColors {
                cursor: (1, 1, 1),
                cursor_text: CURSOR_TEXT,
            },
        ));
        assert_ne!(g3, g2, "a cursor colour change is a change");
        assert_ne!(g3, g1);
    }

    #[test]
    fn a_generation_is_never_reused_after_returning_to_old_colours() {
        let mut palette = ImagePalette::default();
        let a = palette.replace_if_changed(colors());
        let b = palette.replace_if_changed(ImagePaletteColors::default());
        let c = palette.replace_if_changed(colors());
        assert_ne!(a, b);
        assert_ne!(b, c);
        assert_ne!(
            a, c,
            "the same colours later are a new version, not the old one"
        );
    }

    #[test]
    fn the_generation_saturates_instead_of_wrapping() {
        let max = ImagePaletteGeneration(u64::MAX);
        assert_eq!(max.next(), max);
        assert_ne!(
            ImagePaletteGeneration::default().next(),
            ImagePaletteGeneration::default()
        );
    }

    #[test]
    fn the_default_bundle_is_all_black() {
        let c = ImagePaletteColors::default();
        for index in 0..=u8::MAX {
            assert_eq!(c.rgb(index), (0, 0, 0), "index {index}");
        }
    }
}
