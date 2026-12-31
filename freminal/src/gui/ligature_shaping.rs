// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Ligature shaping policy: the named mode and the OpenType feature lists
//! freminal shapes text with.

use freminal_common::config::FontConfig;
use freminal_common::preset::Preset;

/// Named ligature-shaping mode: the single source of truth for the OpenType
/// feature set freminal shapes with.
///
/// Each variant selects one full, fixed feature list (`features`), and
/// the variant itself is part of the font manager's shape-plan cache key
/// (`PlanKey`). Because the plan cache is keyed on this value rather than on a
/// caller-supplied feature slice, the key fully determines the inputs the
/// cached `ShapePlan` is compiled from: two callers can never share a plan
/// compiled for a different feature set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LigatureShaping {
    /// `liga`/`clig`/`calt` enabled.
    Enabled,
    /// `liga`/`clig`/`calt` explicitly disabled.
    Disabled,
}

/// Feature list for [`LigatureShaping::Enabled`].
const FEATURES_LIGATURES_ENABLED: [harfrust::Feature; 5] = ligature_features(1);

/// Feature list for [`LigatureShaping::Disabled`].
const FEATURES_LIGATURES_DISABLED: [harfrust::Feature; 5] = ligature_features(0);

/// Build the feature list with `liga`/`clig`/`calt` set to `lig_value`.
///
/// Struct literals (not `Feature::new`) so this can be `const`; `start = 0`
/// and `end = u32::MAX` are exactly what `Feature::new(tag, value, ..)`
/// produces for an unbounded range, i.e. a global feature.
const fn ligature_features(lig_value: u32) -> [harfrust::Feature; 5] {
    [
        // Enable kerning.
        harfrust::Feature {
            tag: harfrust::Tag::new(b"kern"),
            value: 1,
            start: 0,
            end: u32::MAX,
        },
        // Standard ligatures — controlled by config.
        harfrust::Feature {
            tag: harfrust::Tag::new(b"liga"),
            value: lig_value,
            start: 0,
            end: u32::MAX,
        },
        // Contextual ligatures — controlled by config. harfrust turns this
        // back on for Khmer, whose spelling needs it.
        harfrust::Feature {
            tag: harfrust::Tag::new(b"clig"),
            value: lig_value,
            start: 0,
            end: u32::MAX,
        },
        // Contextual alternates — controlled by config.
        harfrust::Feature {
            tag: harfrust::Tag::new(b"calt"),
            value: lig_value,
            start: 0,
            end: u32::MAX,
        },
        // Discretionary ligatures — always disabled (too aggressive for
        // terminal use; can be revisited later).
        harfrust::Feature {
            tag: harfrust::Tag::new(b"dlig"),
            value: 0,
            start: 0,
            end: u32::MAX,
        },
    ]
}

impl LigatureShaping {
    /// Classify the TOML `font.ligatures` toggle into the domain enum.
    ///
    /// This and [`Self::from_preset`] are the only places a config bool is
    /// turned into a [`LigatureShaping`]; everything downstream of config
    /// loading carries the enum, never the bool.
    #[must_use]
    pub const fn from_config(font: &FontConfig) -> Self {
        if font.ligatures {
            Self::Enabled
        } else {
            Self::Disabled
        }
    }

    /// The mode `preset`'s `ligatures` key asks for, `None` when the preset
    /// leaves it unset.
    #[must_use]
    pub const fn from_preset(preset: &Preset) -> Option<Self> {
        match preset.ligatures {
            Some(true) => Some(Self::Enabled),
            Some(false) => Some(Self::Disabled),
            None => None,
        }
    }

    /// The OpenType features to shape with in this mode.
    ///
    /// `kern` is always enabled. `liga`, `clig` and `calt` are enabled for
    /// [`Self::Enabled`] and explicitly disabled (value 0) for
    /// [`Self::Disabled`], to prevent ligature formation even in fonts that
    /// enable them by default. `dlig` is always disabled.
    #[must_use]
    pub(crate) const fn features(self) -> &'static [harfrust::Feature] {
        match self {
            Self::Enabled => &FEATURES_LIGATURES_ENABLED,
            Self::Disabled => &FEATURES_LIGATURES_DISABLED,
        }
    }
}

#[cfg(test)]
mod tests {
    use freminal_common::config::Config;

    use super::LigatureShaping;
    use crate::gui::font_manager::{FontManager, GlyphStyle};

    /// A bundled face whose `GSUB` table ligates through `liga`.
    const PLEX_SANS: &[u8] = include_bytes!("../../../res/IBMPlexSans-Regular.ttf");

    /// Big-endian `u16` at `at`.
    fn read_u16(data: &[u8], at: usize) -> usize {
        usize::from(u16::from_be_bytes([data[at], data[at + 1]]))
    }

    /// Big-endian `u32` at `at`.
    fn read_u32(data: &[u8], at: usize) -> usize {
        let bytes = [data[at], data[at + 1], data[at + 2], data[at + 3]];
        usize::try_from(u32::from_be_bytes(bytes)).unwrap()
    }

    /// `font` with every `liga` entry of the `GSUB` `FeatureList` renamed to
    /// `clig`: a face whose ligatures only the contextual-ligature feature
    /// reaches. Layout is per the OpenType table directory and `GSUB` header.
    fn with_liga_renamed_to_clig(font: &[u8]) -> Vec<u8> {
        let mut font = font.to_vec();
        let gsub = (0..read_u16(&font, 4))
            .map(|table| 12 + table * 16)
            .find(|&record| &font[record..record + 4] == b"GSUB")
            .map(|record| read_u32(&font, record + 8))
            .expect("the face must have a GSUB table");
        let feature_list = gsub + read_u16(&font, gsub + 6);
        let mut renamed = 0;
        for feature in 0..read_u16(&font, feature_list) {
            let tag = feature_list + 2 + feature * 6;
            if &font[tag..tag + 4] == b"liga" {
                font[tag..tag + 4].copy_from_slice(b"clig");
                renamed += 1;
            }
        }
        assert!(renamed > 0, "the face must have a `liga` feature to rename");
        font
    }

    /// Glyph ids of `text` shaped from `font` through the production path.
    fn glyph_ids(font: &'static [u8], text: &str, mode: LigatureShaping) -> Vec<u32> {
        let mut manager = FontManager::new_for_tests(&Config::default(), 1.0).unwrap();
        let face = manager
            .register_test_face(font, &[], GlyphStyle::new(false, false))
            .unwrap();
        manager
            .shape_cached(face, mode, text)
            .unwrap()
            .glyph_infos()
            .iter()
            .map(|glyph| glyph.glyph_id)
            .collect()
    }

    /// Glyph ids of `text` shaped from `font` with `script` forced on the
    /// buffer, which is what selects harfrust's script shaper.
    fn glyph_ids_as_script(
        font: &[u8],
        text: &str,
        mode: LigatureShaping,
        script: harfrust::Script,
    ) -> Vec<u32> {
        let font = harfrust::Font::new(font.to_vec(), 0).unwrap();
        let mut buffer = harfrust::Buffer::new();
        buffer.push_str(text);
        buffer.guess_segment_properties();
        buffer.set_script(Some(script));
        harfrust::shape(
            &harfrust::ShaperFont::new(&font),
            &mut buffer,
            harfrust::ShapeOptions::new().features(mode.features()),
        )
        .unwrap();
        buffer
            .glyph_infos()
            .iter()
            .map(|glyph| glyph.glyph_id)
            .collect()
    }

    /// Khmer spelling needs `clig`, so the setting must not turn it off there.
    /// harfrust enables it again after applying the caller's features; this
    /// pins that behaviour. Latin text stands in for Khmer because the
    /// repository has no Khmer font with `clig`.
    #[test]
    fn disabling_ligatures_keeps_khmer_contextual_ligatures() {
        let renamed = with_liga_renamed_to_clig(PLEX_SANS);
        let disabled = LigatureShaping::Disabled;

        let latin = glyph_ids_as_script(&renamed, "fi", disabled, harfrust::Script::LATIN);
        assert_eq!(latin.len(), 2, "Latin text must not take a `clig` ligature");

        let khmer = glyph_ids_as_script(&renamed, "fi", disabled, harfrust::Script::KHMER);
        assert_eq!(khmer.len(), 1, "Khmer text must keep its `clig` ligature");
    }

    /// Proves that freminal sets `clig` according to the setting, using a face
    /// whose `liga` feature was renamed. It does not show that any real font's
    /// rendering changes.
    #[test]
    fn disabling_ligatures_also_disables_contextual_ligatures() {
        let renamed: &'static [u8] = with_liga_renamed_to_clig(PLEX_SANS).leak();

        // Control: the text really ligates, and the setting controls `liga`.
        let liga_on = glyph_ids(PLEX_SANS, "fi", LigatureShaping::Enabled);
        let liga_off = glyph_ids(PLEX_SANS, "fi", LigatureShaping::Disabled);
        assert_eq!(liga_on.len(), 1, "`fi` must ligate in the unmodified face");
        assert_eq!(liga_off.len(), 2, "`fi` must not ligate when disabled");

        assert_eq!(
            glyph_ids(renamed, "fi", LigatureShaping::Enabled),
            liga_on,
            "a `clig` ligature must form when ligatures are enabled"
        );
        assert_eq!(
            glyph_ids(renamed, "fi", LigatureShaping::Disabled),
            liga_off,
            "a `clig` ligature must not form when ligatures are disabled"
        );
    }

    #[test]
    fn ligature_mode_feature_lists_are_pinned() {
        let tuples = |mode: LigatureShaping| {
            mode.features()
                .iter()
                .map(|f| (f.tag, f.value, f.start, f.end))
                .collect::<Vec<_>>()
        };
        let tag = |t: &[u8; 4]| harfrust::Tag::new(t);

        assert_eq!(
            tuples(LigatureShaping::Enabled),
            [
                (tag(b"kern"), 1, 0, u32::MAX),
                (tag(b"liga"), 1, 0, u32::MAX),
                (tag(b"clig"), 1, 0, u32::MAX),
                (tag(b"calt"), 1, 0, u32::MAX),
                (tag(b"dlig"), 0, 0, u32::MAX),
            ]
        );
        assert_eq!(
            tuples(LigatureShaping::Disabled),
            [
                (tag(b"kern"), 1, 0, u32::MAX),
                (tag(b"liga"), 0, 0, u32::MAX),
                (tag(b"clig"), 0, 0, u32::MAX),
                (tag(b"calt"), 0, 0, u32::MAX),
                (tag(b"dlig"), 0, 0, u32::MAX),
            ]
        );
    }
}
