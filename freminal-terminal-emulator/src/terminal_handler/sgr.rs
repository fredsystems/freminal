// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! SGR (Select Graphic Rendition) mapping for [`TerminalHandler`].
//!
//! This module contains all functions responsible for translating SGR escape
//! sequence parameters into [`FormatTag`] field mutations:
//!
//! - [`apply_sgr`] — pure function: maps a single [`SelectGraphicRendition`]
//!   variant onto a [`FormatTag`] in-place.
//! - [`apply_deccara_sgr`] — the same mapping for DECCARA, where SGR 0 keeps
//!   the cell's hyperlink.
//! - [`TerminalHandler::handle_sgr`] — applies the SGR via [`apply_sgr`] and
//!   propagates the format to the buffer (palette indices are kept, not
//!   resolved).
//! - [`TerminalHandler::build_sgr_response`] — serialises the current
//!   [`FormatTag`] state back to an SGR parameter string (used by DECRQSS).
//! - [`append_color_sgr`] / [`append_underline_color_sgr`] — helper free
//!   functions used by [`TerminalHandler::build_sgr_response`].

use freminal_common::{
    buffer_states::{
        cursor::ReverseVideo,
        fonts::{
            BlinkState, Concealment, FontDecorations, FontWeight, Framing, IdeogramOverline,
            IdeogramStress, IdeogramUnderline, Overline, Subscript, Superscript, UnderlineStyle,
        },
        format_tag::FormatTag,
    },
    colors::TerminalColor,
    sgr::SelectGraphicRendition,
};

use super::TerminalHandler;

impl TerminalHandler {
    /// Handle SGR (Select Graphic Rendition) — update `current_format` and propagate to buffer.
    pub fn handle_sgr(&mut self, sgr: &SelectGraphicRendition) {
        // `PaletteIndex` colours are stored as-is: the renderer resolves them
        // against the snapshot's `ResolvedColors`, so OSC 4 / theme changes
        // recolour existing cells and DECRQSS can report `38;5;n`.
        apply_sgr(&mut self.current_format, sgr);
        self.buffer.set_format(self.current_format.clone());
    }

    /// Build the SGR parameter string for the current format state.
    ///
    /// Returns a string like `0;1;4;38;2;255;0;0` representing the active SGR
    /// attributes.  The leading `0` (reset) is always included; individual
    /// attributes are appended only when they differ from the default.
    pub(super) fn build_sgr_response(&self) -> String {
        let fmt = self.current_format();
        let mut parts: Vec<String> = vec!["0".to_string()];

        // Font weight
        if fmt.attributes.font_weight() == FontWeight::Bold {
            parts.push("1".to_string());
        }

        // Font decorations, blink and strikethrough in ascending code order:
        // 2, 3, 4, 5/6, 9.
        let decorations = fmt.attributes.decorations();
        if decorations.contains(FontDecorations::Faint) {
            parts.push("2".to_string());
        }
        if decorations.contains(FontDecorations::Italic) {
            parts.push("3".to_string());
        }
        match decorations.underline_style() {
            UnderlineStyle::None => {}
            UnderlineStyle::Single => parts.push("4".to_string()),
            UnderlineStyle::Double => parts.push("4:2".to_string()),
            UnderlineStyle::Curly => parts.push("4:3".to_string()),
            UnderlineStyle::Dotted => parts.push("4:4".to_string()),
            UnderlineStyle::Dashed => parts.push("4:5".to_string()),
        }
        match fmt.attributes.blink() {
            BlinkState::None => {}
            BlinkState::Slow => parts.push("5".to_string()),
            BlinkState::Fast => parts.push("6".to_string()),
        }
        if decorations.contains(FontDecorations::Strikethrough) {
            parts.push("9".to_string());
        }

        // Reverse video
        if fmt.colors.reverse_video == ReverseVideo::On {
            parts.push("7".to_string());
        }

        // Conceal follows reverse video, as in xterm's DECRQSS reply.
        if fmt.attributes.concealment() == Concealment::Concealed {
            parts.push("8".to_string());
        }

        // SGR 51–75 attributes, ascending: 51/52, 53, 60/61, 62/63, 64, 73, 74.
        match decorations.framing() {
            Framing::None => {}
            Framing::Framed => parts.push("51".to_string()),
            Framing::Encircled => parts.push("52".to_string()),
        }
        if decorations.overline() == Overline::On {
            parts.push("53".to_string());
        }
        match decorations.ideogram_underline() {
            IdeogramUnderline::None => {}
            IdeogramUnderline::Single => parts.push("60".to_string()),
            IdeogramUnderline::Double => parts.push("61".to_string()),
        }
        match decorations.ideogram_overline() {
            IdeogramOverline::None => {}
            IdeogramOverline::Single => parts.push("62".to_string()),
            IdeogramOverline::Double => parts.push("63".to_string()),
        }
        if decorations.ideogram_stress() == IdeogramStress::Marked {
            parts.push("64".to_string());
        }
        if decorations.superscript() == Superscript::On {
            parts.push("73".to_string());
        }
        if decorations.subscript() == Subscript::On {
            parts.push("74".to_string());
        }

        // Foreground color
        Self::append_color_sgr(&mut parts, fmt.colors.color, true);

        // Background color
        Self::append_color_sgr(&mut parts, fmt.colors.background_color, false);

        // Underline color (SGR 58)
        if fmt.colors.underline_color != TerminalColor::DefaultUnderlineColor {
            Self::append_underline_color_sgr(&mut parts, fmt.colors.underline_color);
        }

        parts.join(";")
    }

    /// Append SGR parameters for a foreground (`is_fg = true`) or background color.
    fn append_color_sgr(parts: &mut Vec<String>, color: TerminalColor, is_fg: bool) {
        let (base, idx_code, rgb_code) = if is_fg { (30, 38, 38) } else { (40, 48, 48) };

        match color {
            TerminalColor::Black => parts.push(format!("{base}")),
            TerminalColor::Red => parts.push(format!("{}", base + 1)),
            TerminalColor::Green => parts.push(format!("{}", base + 2)),
            TerminalColor::Yellow => parts.push(format!("{}", base + 3)),
            TerminalColor::Blue => parts.push(format!("{}", base + 4)),
            TerminalColor::Magenta => parts.push(format!("{}", base + 5)),
            TerminalColor::Cyan => parts.push(format!("{}", base + 6)),
            TerminalColor::White => parts.push(format!("{}", base + 7)),
            TerminalColor::BrightBlack => parts.push(format!("{}", base + 60)),
            TerminalColor::BrightRed => parts.push(format!("{}", base + 61)),
            TerminalColor::BrightGreen => parts.push(format!("{}", base + 62)),
            TerminalColor::BrightYellow => parts.push(format!("{}", base + 63)),
            TerminalColor::BrightBlue => parts.push(format!("{}", base + 64)),
            TerminalColor::BrightMagenta => parts.push(format!("{}", base + 65)),
            TerminalColor::BrightCyan => parts.push(format!("{}", base + 66)),
            TerminalColor::BrightWhite => parts.push(format!("{}", base + 67)),
            TerminalColor::PaletteIndex(idx) => {
                parts.push(format!("{idx_code};5;{idx}"));
            }
            TerminalColor::Custom(r, g, b) => {
                parts.push(format!("{rgb_code};2;{r};{g};{b}"));
            }
            // Default, DefaultBackground, DefaultUnderlineColor, DefaultCursorColor — no SGR needed
            _ => {}
        }
    }

    /// Append SGR 58 (underline color) parameters.
    fn append_underline_color_sgr(parts: &mut Vec<String>, color: TerminalColor) {
        match color {
            TerminalColor::PaletteIndex(idx) => {
                parts.push(format!("58;5;{idx}"));
            }
            TerminalColor::Custom(r, g, b) => {
                parts.push(format!("58;2;{r};{g};{b}"));
            }
            // Named colors as underline color: encode as palette index 0-15
            TerminalColor::Black => parts.push("58;5;0".to_string()),
            TerminalColor::Red => parts.push("58;5;1".to_string()),
            TerminalColor::Green => parts.push("58;5;2".to_string()),
            TerminalColor::Yellow => parts.push("58;5;3".to_string()),
            TerminalColor::Blue => parts.push("58;5;4".to_string()),
            TerminalColor::Magenta => parts.push("58;5;5".to_string()),
            TerminalColor::Cyan => parts.push("58;5;6".to_string()),
            TerminalColor::White => parts.push("58;5;7".to_string()),
            TerminalColor::BrightBlack => parts.push("58;5;8".to_string()),
            TerminalColor::BrightRed => parts.push("58;5;9".to_string()),
            TerminalColor::BrightGreen => parts.push("58;5;10".to_string()),
            TerminalColor::BrightYellow => parts.push("58;5;11".to_string()),
            TerminalColor::BrightBlue => parts.push("58;5;12".to_string()),
            TerminalColor::BrightMagenta => parts.push("58;5;13".to_string()),
            TerminalColor::BrightCyan => parts.push("58;5;14".to_string()),
            TerminalColor::BrightWhite => parts.push("58;5;15".to_string()),
            _ => {}
        }
    }
}

/// Apply one SGR value to a cell's tag for DECCARA.
///
/// The same as [`apply_sgr`] except for `Reset`: that resets every
/// SGR-controlled field to its default but keeps the tag's OSC 8 hyperlink and
/// its `start` / `end` span. A hyperlink is not part of the rendition SGR 0
/// controls, so xterm and kitty both leave it on the cells; `CSI m` never has
/// to care because it acts on the tag of text not yet written.
pub(super) fn apply_deccara_sgr(tag: &mut FormatTag, sgr: &SelectGraphicRendition) {
    if matches!(sgr, SelectGraphicRendition::Reset) {
        *tag = FormatTag {
            start: tag.start,
            end: tag.end,
            url: tag.url.take(),
            ..FormatTag::default()
        };
    } else {
        apply_sgr(tag, sgr);
    }
}

/// Apply a single `SelectGraphicRendition` value to a `FormatTag`, mutating it in-place.
///
/// This is the central mapping between the parser's SGR enum and the buffer's format
/// representation.  It is a pure function — it has no side effects beyond mutating `tag`.
// Inherently large: exhaustive match over all SGR variants mapping to `FormatTag` fields.
// Splitting would scatter a single coherent mapping.
#[allow(clippy::too_many_lines)]
pub(super) fn apply_sgr(tag: &mut FormatTag, sgr: &SelectGraphicRendition) {
    match sgr {
        // Reset: restore every field to its default value
        SelectGraphicRendition::Reset => {
            *tag = FormatTag::default();
        }

        // Font weight
        SelectGraphicRendition::Bold => {
            tag.attributes.set_font_weight(FontWeight::Bold);
        }
        SelectGraphicRendition::ResetBold => {
            tag.attributes.set_font_weight(FontWeight::Normal);
        }
        SelectGraphicRendition::ResetFaint => {
            tag.attributes
                .modify_decorations(|d| d.remove(FontDecorations::Faint));
        }
        // NormalIntensity resets both bold AND faint
        SelectGraphicRendition::NormalIntensity => {
            tag.attributes.set_font_weight(FontWeight::Normal);
            tag.attributes
                .modify_decorations(|d| d.remove(FontDecorations::Faint));
        }

        // Italic
        SelectGraphicRendition::Italic => {
            tag.attributes
                .modify_decorations(|d| d.insert(FontDecorations::Italic));
        }
        SelectGraphicRendition::NotItalic => {
            tag.attributes
                .modify_decorations(|d| d.remove(FontDecorations::Italic));
        }

        // Faint
        SelectGraphicRendition::Faint => {
            tag.attributes
                .modify_decorations(|d| d.insert(FontDecorations::Faint));
        }

        // Underline
        SelectGraphicRendition::Underline => {
            tag.attributes
                .modify_decorations(|d| d.insert(FontDecorations::Underline));
        }
        SelectGraphicRendition::UnderlineWithStyle(style) => {
            tag.attributes
                .modify_decorations(|d| d.set_underline_style(*style));
        }
        SelectGraphicRendition::NotUnderlined => {
            tag.attributes
                .modify_decorations(|d| d.remove(FontDecorations::Underline));
        }

        // Strikethrough
        SelectGraphicRendition::Strikethrough => {
            tag.attributes
                .modify_decorations(|d| d.insert(FontDecorations::Strikethrough));
        }
        SelectGraphicRendition::NotStrikethrough => {
            tag.attributes
                .modify_decorations(|d| d.remove(FontDecorations::Strikethrough));
        }

        // Reverse video
        SelectGraphicRendition::ReverseVideo => {
            tag.colors.set_reverse_video(ReverseVideo::On);
        }
        SelectGraphicRendition::ResetReverseVideo => {
            tag.colors.set_reverse_video(ReverseVideo::Off);
        }

        // Colors
        SelectGraphicRendition::Foreground(color) => {
            tag.colors.set_color(*color);
        }
        SelectGraphicRendition::Background(color) => {
            tag.colors.set_background_color(*color);
        }
        SelectGraphicRendition::UnderlineColor(color) => {
            tag.colors.set_underline_color(*color);
        }

        // Blink
        SelectGraphicRendition::SlowBlink => {
            tag.attributes.set_blink(BlinkState::Slow);
        }
        SelectGraphicRendition::FastBlink => {
            tag.attributes.set_blink(BlinkState::Fast);
        }
        SelectGraphicRendition::NotBlinking => {
            tag.attributes.set_blink(BlinkState::None);
        }

        // Conceal
        SelectGraphicRendition::Conceal => {
            tag.attributes.set_concealment(Concealment::Concealed);
        }
        SelectGraphicRendition::Revealed => {
            tag.attributes.set_concealment(Concealment::Visible);
        }

        // Intentionally ignored attributes and unknown codes — these have no FormatTag
        // equivalent.  Silently ignore for forward compatibility.
        SelectGraphicRendition::NoOp
        | SelectGraphicRendition::PrimaryFont
        | SelectGraphicRendition::AlternativeFont1
        | SelectGraphicRendition::AlternativeFont2
        | SelectGraphicRendition::AlternativeFont3
        | SelectGraphicRendition::AlternativeFont4
        | SelectGraphicRendition::AlternativeFont5
        | SelectGraphicRendition::AlternativeFont6
        | SelectGraphicRendition::AlternativeFont7
        | SelectGraphicRendition::AlternativeFont8
        | SelectGraphicRendition::AlternativeFont9
        | SelectGraphicRendition::FontFranktur
        | SelectGraphicRendition::ProportionalSpacing
        | SelectGraphicRendition::DisableProportionalSpacing
        | SelectGraphicRendition::Unknown(_) => {}

        // Framing: framed and encircled are one state, the last one wins.
        SelectGraphicRendition::Framed => {
            tag.attributes
                .modify_decorations(|d| d.set_framing(Framing::Framed));
        }
        SelectGraphicRendition::Encircled => {
            tag.attributes
                .modify_decorations(|d| d.set_framing(Framing::Encircled));
        }
        SelectGraphicRendition::NotFramedOrEncircled => {
            tag.attributes
                .modify_decorations(|d| d.set_framing(Framing::None));
        }

        // Overline
        SelectGraphicRendition::Overlined => {
            tag.attributes
                .modify_decorations(|d| d.set_overline(Overline::On));
        }
        SelectGraphicRendition::NotOverlined => {
            tag.attributes
                .modify_decorations(|d| d.set_overline(Overline::Off));
        }

        // Ideogram attributes: under, over and stress are three independent
        // parts; within a part the last code wins.
        SelectGraphicRendition::IdeogramUnderline => {
            tag.attributes
                .modify_decorations(|d| d.set_ideogram_underline(IdeogramUnderline::Single));
        }
        SelectGraphicRendition::IdeogramDoubleUnderline => {
            tag.attributes
                .modify_decorations(|d| d.set_ideogram_underline(IdeogramUnderline::Double));
        }
        SelectGraphicRendition::IdeogramOverline => {
            tag.attributes
                .modify_decorations(|d| d.set_ideogram_overline(IdeogramOverline::Single));
        }
        SelectGraphicRendition::IdeogramDoubleOverline => {
            tag.attributes
                .modify_decorations(|d| d.set_ideogram_overline(IdeogramOverline::Double));
        }
        SelectGraphicRendition::IdeogramStress => {
            tag.attributes
                .modify_decorations(|d| d.set_ideogram_stress(IdeogramStress::Marked));
        }
        SelectGraphicRendition::IdeogramAttributes => {
            tag.attributes.modify_decorations(|d| {
                d.set_ideogram_underline(IdeogramUnderline::None);
                d.set_ideogram_overline(IdeogramOverline::None);
                d.set_ideogram_stress(IdeogramStress::Off);
            });
        }

        // Superscript and subscript are independent flags; 75 clears both.
        SelectGraphicRendition::Superscript => {
            tag.attributes
                .modify_decorations(|d| d.set_superscript(Superscript::On));
        }
        SelectGraphicRendition::Subscript => {
            tag.attributes
                .modify_decorations(|d| d.set_subscript(Subscript::On));
        }
        SelectGraphicRendition::NeitherSuperscriptNorSubscript => {
            tag.attributes.modify_decorations(|d| {
                d.set_superscript(Superscript::Off);
                d.set_subscript(Subscript::Off);
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use freminal_common::{
        buffer_states::{
            cursor::ReverseVideo,
            fonts::{BlinkState, FontDecorations, FontWeight},
            format_tag::FormatTag,
            osc::AnsiOscType,
        },
        colors::TerminalColor,
        sgr::SelectGraphicRendition,
    };

    use super::*;
    use freminal_common::buffer_states::osc_color::{ColorRequest, PaletteColorOp};
    use freminal_common::buffer_states::osc_terminator::OscTerminator;

    /// OSC 4 set of one palette entry.
    fn set_palette_osc(index: u8, r: u8, g: u8, b: u8) -> AnsiOscType {
        AnsiOscType::PaletteColors(
            vec![PaletteColorOp {
                index,
                request: ColorRequest::Set((r, g, b)),
            }],
            OscTerminator::St,
        )
    }

    // ------------------------------------------------------------------
    // apply_sgr unit tests (pure function, no buffer involved)
    // ------------------------------------------------------------------

    fn linked_tag() -> FormatTag {
        let mut tag = FormatTag {
            start: 3,
            end: 9,
            url: Some(std::sync::Arc::new(
                freminal_common::buffer_states::url::Url {
                    id: None,
                    url: "https://example.com".to_string(),
                },
            )),
            ..FormatTag::default()
        };
        apply_sgr(&mut tag, &SelectGraphicRendition::Bold);
        apply_sgr(&mut tag, &SelectGraphicRendition::Italic);
        apply_sgr(&mut tag, &SelectGraphicRendition::SlowBlink);
        apply_sgr(&mut tag, &SelectGraphicRendition::ReverseVideo);
        apply_sgr(
            &mut tag,
            &SelectGraphicRendition::Foreground(TerminalColor::Red),
        );
        apply_sgr(
            &mut tag,
            &SelectGraphicRendition::Background(TerminalColor::Blue),
        );
        tag
    }

    #[test]
    fn deccara_sgr_reset_clears_the_rendition_and_keeps_the_hyperlink_and_span() {
        let mut tag = linked_tag();
        let url = tag.url.clone();

        apply_deccara_sgr(&mut tag, &SelectGraphicRendition::Reset);

        assert_eq!(
            tag,
            FormatTag {
                start: 3,
                end: 9,
                url,
                ..FormatTag::default()
            }
        );
    }

    #[test]
    fn deccara_sgr_matches_apply_sgr_for_everything_but_reset() {
        for sgr in [
            SelectGraphicRendition::Bold,
            SelectGraphicRendition::NormalIntensity,
            SelectGraphicRendition::Underline,
            SelectGraphicRendition::NotBlinking,
            SelectGraphicRendition::Foreground(TerminalColor::Custom(1, 2, 3)),
            SelectGraphicRendition::UnderlineColor(TerminalColor::PaletteIndex(9)),
            SelectGraphicRendition::Conceal,
            SelectGraphicRendition::Framed,
            SelectGraphicRendition::Encircled,
            SelectGraphicRendition::Overlined,
            SelectGraphicRendition::IdeogramDoubleOverline,
            SelectGraphicRendition::IdeogramStress,
            SelectGraphicRendition::IdeogramAttributes,
            SelectGraphicRendition::Superscript,
            SelectGraphicRendition::Subscript,
            SelectGraphicRendition::NeitherSuperscriptNorSubscript,
        ] {
            let mut expected = linked_tag();
            let mut actual = linked_tag();
            apply_sgr(&mut expected, &sgr);
            apply_deccara_sgr(&mut actual, &sgr);
            assert_eq!(actual, expected, "{sgr:?}");
        }
    }

    #[test]
    fn sgr_bold_sets_font_weight() {
        let mut tag = FormatTag::default();
        apply_sgr(&mut tag, &SelectGraphicRendition::Bold);
        assert_eq!(tag.attributes.font_weight(), FontWeight::Bold);
    }

    #[test]
    fn sgr_reset_bold_clears_font_weight() {
        let mut tag = FormatTag::default();
        apply_sgr(&mut tag, &SelectGraphicRendition::Bold);
        apply_sgr(&mut tag, &SelectGraphicRendition::ResetBold);
        assert_eq!(tag.attributes.font_weight(), FontWeight::Normal);
    }

    #[test]
    fn sgr_normal_intensity_clears_bold_and_faint() {
        let mut tag = FormatTag::default();
        apply_sgr(&mut tag, &SelectGraphicRendition::Bold);
        apply_sgr(&mut tag, &SelectGraphicRendition::Faint);
        apply_sgr(&mut tag, &SelectGraphicRendition::NormalIntensity);
        assert_eq!(tag.attributes.font_weight(), FontWeight::Normal);
        assert!(
            !tag.attributes
                .decorations()
                .contains(FontDecorations::Faint)
        );
    }

    /// Apply the SGR a bare `CSI <n> m` produces.
    fn apply_number(tag: &mut FormatTag, n: usize) {
        apply_sgr(tag, &SelectGraphicRendition::from_usize(n));
    }

    #[test]
    fn sgr_21_sets_double_underline_and_leaves_bold_alone() {
        let mut tag = FormatTag::default();
        apply_number(&mut tag, 1);
        apply_number(&mut tag, 21);
        assert_eq!(tag.attributes.font_weight(), FontWeight::Bold);
        assert!(
            tag.attributes
                .decorations()
                .contains(FontDecorations::Underline)
        );
        assert_eq!(
            tag.attributes.decorations().underline_style(),
            UnderlineStyle::Double
        );
    }

    #[test]
    fn sgr_24_after_21_clears_double_underline() {
        let mut tag = FormatTag::default();
        apply_number(&mut tag, 21);
        apply_number(&mut tag, 24);
        assert!(
            !tag.attributes
                .decorations()
                .contains(FontDecorations::Underline)
        );
        assert_eq!(
            tag.attributes.decorations().underline_style(),
            UnderlineStyle::None
        );
    }

    #[test]
    fn sgr_221_clears_bold_and_keeps_faint() {
        let mut tag = FormatTag::default();
        apply_number(&mut tag, 1);
        apply_number(&mut tag, 2);
        apply_number(&mut tag, 221);
        assert_eq!(tag.attributes.font_weight(), FontWeight::Normal);
        assert!(
            tag.attributes
                .decorations()
                .contains(FontDecorations::Faint)
        );
    }

    #[test]
    fn sgr_222_clears_faint_and_keeps_bold() {
        let mut tag = FormatTag::default();
        apply_number(&mut tag, 1);
        apply_number(&mut tag, 2);
        apply_number(&mut tag, 222);
        assert_eq!(tag.attributes.font_weight(), FontWeight::Bold);
        assert!(
            !tag.attributes
                .decorations()
                .contains(FontDecorations::Faint)
        );
    }

    #[test]
    fn sgr_italic_toggle() {
        let mut tag = FormatTag::default();
        apply_sgr(&mut tag, &SelectGraphicRendition::Italic);
        assert!(
            tag.attributes
                .decorations()
                .contains(FontDecorations::Italic)
        );
        apply_sgr(&mut tag, &SelectGraphicRendition::NotItalic);
        assert!(
            !tag.attributes
                .decorations()
                .contains(FontDecorations::Italic)
        );
    }

    #[test]
    fn sgr_italic_not_duplicated() {
        let mut tag = FormatTag::default();
        apply_sgr(&mut tag, &SelectGraphicRendition::Italic);
        apply_sgr(&mut tag, &SelectGraphicRendition::Italic);
        assert_eq!(
            tag.attributes
                .decorations()
                .iter()
                .filter(|d| *d == FontDecorations::Italic)
                .count(),
            1
        );
    }

    #[test]
    fn sgr_underline_toggle() {
        let mut tag = FormatTag::default();
        apply_sgr(&mut tag, &SelectGraphicRendition::Underline);
        assert!(
            tag.attributes
                .decorations()
                .contains(FontDecorations::Underline)
        );
        apply_sgr(&mut tag, &SelectGraphicRendition::NotUnderlined);
        assert!(
            !tag.attributes
                .decorations()
                .contains(FontDecorations::Underline)
        );
    }

    #[test]
    fn sgr_strikethrough_toggle() {
        let mut tag = FormatTag::default();
        apply_sgr(&mut tag, &SelectGraphicRendition::Strikethrough);
        assert!(
            tag.attributes
                .decorations()
                .contains(FontDecorations::Strikethrough)
        );
        apply_sgr(&mut tag, &SelectGraphicRendition::NotStrikethrough);
        assert!(
            !tag.attributes
                .decorations()
                .contains(FontDecorations::Strikethrough)
        );
    }

    #[test]
    fn sgr_faint_adds_decoration() {
        let mut tag = FormatTag::default();
        apply_sgr(&mut tag, &SelectGraphicRendition::Faint);
        assert!(
            tag.attributes
                .decorations()
                .contains(FontDecorations::Faint)
        );
    }

    #[test]
    fn sgr_fg_color() {
        let mut tag = FormatTag::default();
        apply_sgr(
            &mut tag,
            &SelectGraphicRendition::Foreground(TerminalColor::Red),
        );
        assert_eq!(tag.colors.color, TerminalColor::Red);
    }

    #[test]
    fn sgr_bg_color() {
        let mut tag = FormatTag::default();
        apply_sgr(
            &mut tag,
            &SelectGraphicRendition::Background(TerminalColor::Blue),
        );
        assert_eq!(tag.colors.background_color, TerminalColor::Blue);
    }

    #[test]
    fn sgr_custom_rgb_fg() {
        let mut tag = FormatTag::default();
        apply_sgr(
            &mut tag,
            &SelectGraphicRendition::Foreground(TerminalColor::Custom(255, 128, 0)),
        );
        assert_eq!(tag.colors.color, TerminalColor::Custom(255, 128, 0));
    }

    #[test]
    fn sgr_underline_color() {
        let mut tag = FormatTag::default();
        apply_sgr(
            &mut tag,
            &SelectGraphicRendition::UnderlineColor(TerminalColor::Green),
        );
        assert_eq!(tag.colors.underline_color, TerminalColor::Green);
    }

    #[test]
    fn sgr_reverse_video_on_off() {
        let mut tag = FormatTag::default();
        apply_sgr(&mut tag, &SelectGraphicRendition::ReverseVideo);
        assert_eq!(tag.colors.reverse_video, ReverseVideo::On);
        apply_sgr(&mut tag, &SelectGraphicRendition::ResetReverseVideo);
        assert_eq!(tag.colors.reverse_video, ReverseVideo::Off);
    }

    #[test]
    fn sgr_reset_clears_all() {
        let mut tag = FormatTag::default();
        apply_sgr(&mut tag, &SelectGraphicRendition::Bold);
        apply_sgr(
            &mut tag,
            &SelectGraphicRendition::Foreground(TerminalColor::Red),
        );
        apply_sgr(&mut tag, &SelectGraphicRendition::Italic);
        apply_sgr(&mut tag, &SelectGraphicRendition::Reset);
        assert_eq!(tag, FormatTag::default());
    }

    #[test]
    fn sgr_multiple_accumulate() {
        let mut tag = FormatTag::default();
        apply_sgr(&mut tag, &SelectGraphicRendition::Bold);
        apply_sgr(&mut tag, &SelectGraphicRendition::Underline);
        apply_sgr(
            &mut tag,
            &SelectGraphicRendition::Foreground(TerminalColor::Red),
        );
        assert_eq!(tag.attributes.font_weight(), FontWeight::Bold);
        assert!(
            tag.attributes
                .decorations()
                .contains(FontDecorations::Underline)
        );
        assert_eq!(tag.colors.color, TerminalColor::Red);
    }

    #[test]
    fn sgr_noop_does_nothing() {
        let mut tag = FormatTag::default();
        apply_sgr(&mut tag, &SelectGraphicRendition::NoOp);
        assert_eq!(tag, FormatTag::default());
    }

    #[test]
    fn sgr_slow_blink_sets_blink_state() {
        let mut tag = FormatTag::default();
        apply_sgr(&mut tag, &SelectGraphicRendition::SlowBlink);
        assert_eq!(tag.attributes.blink(), BlinkState::Slow);
    }

    #[test]
    fn sgr_fast_blink_sets_blink_state() {
        let mut tag = FormatTag::default();
        apply_sgr(&mut tag, &SelectGraphicRendition::FastBlink);
        assert_eq!(tag.attributes.blink(), BlinkState::Fast);
    }

    #[test]
    fn sgr_not_blinking_clears_blink_state() {
        let mut tag = FormatTag::default();
        apply_sgr(&mut tag, &SelectGraphicRendition::SlowBlink);
        assert_eq!(tag.attributes.blink(), BlinkState::Slow);
        apply_sgr(&mut tag, &SelectGraphicRendition::NotBlinking);
        assert_eq!(tag.attributes.blink(), BlinkState::None);
    }

    #[test]
    fn sgr_reset_clears_blink_state() {
        let mut tag = FormatTag::default();
        apply_sgr(&mut tag, &SelectGraphicRendition::FastBlink);
        assert_eq!(tag.attributes.blink(), BlinkState::Fast);
        apply_sgr(&mut tag, &SelectGraphicRendition::Reset);
        assert_eq!(tag.attributes.blink(), BlinkState::None);
    }

    #[test]
    fn sgr_8_conceals_and_28_reveals() {
        let mut tag = FormatTag::default();
        assert_eq!(tag.attributes.concealment(), Concealment::Visible);
        apply_sgr(&mut tag, &SelectGraphicRendition::Conceal);
        assert_eq!(tag.attributes.concealment(), Concealment::Concealed);
        apply_sgr(&mut tag, &SelectGraphicRendition::Revealed);
        assert_eq!(tag.attributes.concealment(), Concealment::Visible);
    }

    #[test]
    fn sgr_0_clears_conceal_and_the_other_attributes_survive_it() {
        let mut tag = FormatTag::default();
        apply_sgr(&mut tag, &SelectGraphicRendition::Conceal);
        apply_sgr(&mut tag, &SelectGraphicRendition::Reset);
        assert_eq!(tag, FormatTag::default());

        // 7;8 keeps both, and 28 does not undo the reverse video.
        apply_sgr(&mut tag, &SelectGraphicRendition::ReverseVideo);
        apply_sgr(&mut tag, &SelectGraphicRendition::Conceal);
        assert_eq!(tag.colors.reverse_video, ReverseVideo::On);
        assert_eq!(tag.attributes.concealment(), Concealment::Concealed);
        apply_sgr(&mut tag, &SelectGraphicRendition::Revealed);
        assert_eq!(tag.colors.reverse_video, ReverseVideo::On);
    }

    #[test]
    fn deccara_conceals_and_reveals_through_the_same_mapping() {
        let mut tag = FormatTag::default();
        apply_deccara_sgr(&mut tag, &SelectGraphicRendition::Conceal);
        assert_eq!(tag.attributes.concealment(), Concealment::Concealed);
        apply_deccara_sgr(&mut tag, &SelectGraphicRendition::Revealed);
        assert_eq!(tag.attributes.concealment(), Concealment::Visible);
    }

    #[test]
    fn sgr_bold_and_blink_accumulate() {
        let mut tag = FormatTag::default();
        apply_sgr(&mut tag, &SelectGraphicRendition::Bold);
        apply_sgr(&mut tag, &SelectGraphicRendition::SlowBlink);
        assert_eq!(tag.attributes.font_weight(), FontWeight::Bold);
        assert_eq!(tag.attributes.blink(), BlinkState::Slow);
    }

    // ------------------------------------------------------------------
    // handle_sgr integration tests (via TerminalHandler)
    // ------------------------------------------------------------------

    #[test]
    fn handle_sgr_bold_propagates_to_buffer_format() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_sgr(&SelectGraphicRendition::Bold);
        assert_eq!(
            handler.current_format.attributes.font_weight(),
            FontWeight::Bold
        );
    }

    #[test]
    fn handle_sgr_reset_propagates_to_buffer_format() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_sgr(&SelectGraphicRendition::Bold);
        handler.handle_sgr(&SelectGraphicRendition::Reset);
        assert_eq!(handler.current_format, FormatTag::default());
    }

    #[test]
    fn handle_sgr_slow_blink_propagates_to_current_format() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_sgr(&SelectGraphicRendition::SlowBlink);
        assert_eq!(handler.current_format.attributes.blink(), BlinkState::Slow);
    }

    #[test]
    fn handle_sgr_fast_blink_propagates_to_current_format() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_sgr(&SelectGraphicRendition::FastBlink);
        assert_eq!(handler.current_format.attributes.blink(), BlinkState::Fast);
    }

    #[test]
    fn handle_sgr_palette_index_is_stored_unresolved() {
        let mut handler = TerminalHandler::new(80, 24);

        // An OSC 4 override must not leak into the stored cell colour.
        handler.handle_osc(&set_palette_osc(42, 0xDE, 0xAD, 0x00));

        handler.handle_sgr(&SelectGraphicRendition::Foreground(
            TerminalColor::PaletteIndex(42),
        ));

        assert_eq!(
            handler.current_format().colors.color,
            TerminalColor::PaletteIndex(42),
            "PaletteIndex must be kept so the renderer resolves it"
        );
    }

    #[test]
    fn handle_sgr_palette_index_background_and_underline() {
        let mut handler = TerminalHandler::new(80, 24);

        handler.handle_osc(&set_palette_osc(200, 0xAA, 0xBB, 0xCC));

        handler.handle_sgr(&SelectGraphicRendition::Background(
            TerminalColor::PaletteIndex(200),
        ));
        assert_eq!(
            handler.current_format().colors.background_color,
            TerminalColor::PaletteIndex(200),
        );

        handler.handle_sgr(&SelectGraphicRendition::UnderlineColor(
            TerminalColor::PaletteIndex(200),
        ));
        assert_eq!(
            handler.current_format().colors.underline_color,
            TerminalColor::PaletteIndex(200),
        );
    }

    #[test]
    fn handle_sgr_palette_index_without_override_is_stored_unresolved() {
        let mut handler = TerminalHandler::new(80, 24);

        handler.handle_sgr(&SelectGraphicRendition::Foreground(
            TerminalColor::PaletteIndex(1),
        ));

        assert_eq!(
            handler.current_format().colors.color,
            TerminalColor::PaletteIndex(1),
        );
    }

    // ------------------------------------------------------------------
    // apply_sgr: UnderlineWithStyle and NotUnderlined
    // ------------------------------------------------------------------

    #[test]
    fn sgr_underline_with_style_curly_sets_curly_underline() {
        use freminal_common::buffer_states::fonts::UnderlineStyle;

        let mut tag = FormatTag::default();
        apply_sgr(
            &mut tag,
            &SelectGraphicRendition::UnderlineWithStyle(UnderlineStyle::Curly),
        );
        assert!(
            tag.attributes
                .decorations()
                .contains(FontDecorations::Underline)
        );
        assert_eq!(
            tag.attributes.decorations().underline_style(),
            UnderlineStyle::Curly
        );
    }

    #[test]
    fn sgr_underline_with_style_double_sets_double_underline() {
        use freminal_common::buffer_states::fonts::UnderlineStyle;

        let mut tag = FormatTag::default();
        apply_sgr(
            &mut tag,
            &SelectGraphicRendition::UnderlineWithStyle(UnderlineStyle::Double),
        );
        assert_eq!(
            tag.attributes.decorations().underline_style(),
            UnderlineStyle::Double
        );
    }

    #[test]
    fn sgr_not_underlined_removes_underline() {
        use freminal_common::buffer_states::fonts::UnderlineStyle;

        let mut tag = FormatTag::default();
        apply_sgr(
            &mut tag,
            &SelectGraphicRendition::UnderlineWithStyle(UnderlineStyle::Curly),
        );
        assert!(
            tag.attributes
                .decorations()
                .contains(FontDecorations::Underline)
        );

        apply_sgr(&mut tag, &SelectGraphicRendition::NotUnderlined);
        assert!(
            !tag.attributes
                .decorations()
                .contains(FontDecorations::Underline)
        );
        assert_eq!(
            tag.attributes.decorations().underline_style(),
            UnderlineStyle::None
        );
    }

    // ------------------------------------------------------------------
    // build_sgr_response: exercises append_color_sgr and
    // append_underline_color_sgr via the TerminalHandler interface
    // ------------------------------------------------------------------

    #[test]
    fn build_sgr_response_default_format_returns_only_reset() {
        let handler = TerminalHandler::new(80, 24);
        let response = handler.build_sgr_response();
        // Default format → only "0" (reset)
        assert_eq!(response, "0");
    }

    #[test]
    fn build_sgr_response_bold_includes_1() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_sgr(&SelectGraphicRendition::Bold);
        let response = handler.build_sgr_response();
        assert!(
            response.contains('1'),
            "bold response should contain '1': {response}"
        );
    }

    #[test]
    fn build_sgr_response_italic_includes_3() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_sgr(&SelectGraphicRendition::Italic);
        let response = handler.build_sgr_response();
        assert!(
            response.contains('3'),
            "italic response should contain '3': {response}"
        );
    }

    #[test]
    fn build_sgr_response_underline_single_includes_4() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_sgr(&SelectGraphicRendition::Underline);
        let response = handler.build_sgr_response();
        // Single underline is "4" (not "4:2", "4:3", etc.)
        assert!(
            response.split(';').any(|p| p == "4"),
            "single underline response should contain bare '4': {response}"
        );
    }

    #[test]
    fn build_sgr_response_curly_underline_includes_4_3() {
        use freminal_common::buffer_states::fonts::UnderlineStyle;

        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_sgr(&SelectGraphicRendition::UnderlineWithStyle(
            UnderlineStyle::Curly,
        ));
        let response = handler.build_sgr_response();
        assert!(
            response.contains("4:3"),
            "curly underline response should contain '4:3': {response}"
        );
    }

    #[test]
    fn build_sgr_response_double_underline_includes_4_2() {
        use freminal_common::buffer_states::fonts::UnderlineStyle;

        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_sgr(&SelectGraphicRendition::UnderlineWithStyle(
            UnderlineStyle::Double,
        ));
        let response = handler.build_sgr_response();
        assert!(
            response.contains("4:2"),
            "double underline response should contain '4:2': {response}"
        );
    }

    #[test]
    fn build_sgr_response_after_sgr_21_reports_4_2() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_sgr(&SelectGraphicRendition::from_usize(21));
        let response = handler.build_sgr_response();
        assert!(
            response.split(';').any(|p| p == "4:2"),
            "SGR 21 response should contain '4:2': {response}"
        );
        assert!(
            !response.split(';').any(|p| p == "1"),
            "SGR 21 must not set bold: {response}"
        );
    }

    #[test]
    fn build_sgr_response_truecolor_fg_includes_rgb_params() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_sgr(&SelectGraphicRendition::Foreground(TerminalColor::Custom(
            255, 128, 0,
        )));
        let response = handler.build_sgr_response();
        // Truecolor fg: "38;2;255;128;0"
        assert!(
            response.contains("38;2;255;128;0"),
            "truecolor fg should be '38;2;R;G;B': {response}"
        );
    }

    #[test]
    fn build_sgr_response_truecolor_bg_includes_rgb_params() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_sgr(&SelectGraphicRendition::Background(TerminalColor::Custom(
            0, 200, 100,
        )));
        let response = handler.build_sgr_response();
        // Truecolor bg: "48;2;0;200;100"
        assert!(
            response.contains("48;2;0;200;100"),
            "truecolor bg should be '48;2;R;G;B': {response}"
        );
    }

    #[test]
    fn build_sgr_response_named_fg_color_black_is_30() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_sgr(&SelectGraphicRendition::Foreground(TerminalColor::Black));
        let response = handler.build_sgr_response();
        assert!(
            response.split(';').any(|p| p == "30"),
            "Black fg should be '30': {response}"
        );
    }

    #[test]
    fn build_sgr_response_named_bg_color_red_is_41() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_sgr(&SelectGraphicRendition::Background(TerminalColor::Red));
        let response = handler.build_sgr_response();
        assert!(
            response.split(';').any(|p| p == "41"),
            "Red bg should be '41': {response}"
        );
    }

    #[test]
    fn build_sgr_response_named_fg_bright_colors() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_sgr(&SelectGraphicRendition::Foreground(
            TerminalColor::BrightGreen,
        ));
        let response = handler.build_sgr_response();
        // BrightGreen fg = 30 + 62 = 92
        assert!(
            response.split(';').any(|p| p == "92"),
            "BrightGreen fg should be '92': {response}"
        );
    }

    #[test]
    fn build_sgr_response_custom_fg_is_38_2_rgb() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_sgr(&SelectGraphicRendition::Foreground(TerminalColor::Custom(
            10, 20, 30,
        )));
        let response = handler.build_sgr_response();
        assert!(
            response.contains("38;2;10;20;30"),
            "custom fg should include RGB params: {response}"
        );
    }

    #[test]
    fn build_sgr_response_palette_index_fg_is_38_5_n() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_sgr(&SelectGraphicRendition::Foreground(
            TerminalColor::PaletteIndex(196),
        ));
        let response = handler.build_sgr_response();
        assert!(
            response.contains("38;5;196"),
            "palette fg should report 38;5;n: {response}"
        );
    }

    #[test]
    fn build_sgr_response_palette_index_bg_is_48_5_n() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_sgr(&SelectGraphicRendition::Background(
            TerminalColor::PaletteIndex(21),
        ));
        let response = handler.build_sgr_response();
        assert!(
            response.contains("48;5;21"),
            "palette bg should report 48;5;n: {response}"
        );
    }

    #[test]
    fn build_sgr_response_palette_index_underline_is_58_5_n() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_sgr(&SelectGraphicRendition::UnderlineColor(
            TerminalColor::PaletteIndex(7),
        ));
        let response = handler.build_sgr_response();
        assert!(
            response.contains("58;5;7"),
            "palette underline should report 58;5;n: {response}"
        );
    }

    #[test]
    fn build_sgr_response_underline_color_truecolor() {
        use freminal_common::buffer_states::fonts::UnderlineStyle;

        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_sgr(&SelectGraphicRendition::UnderlineWithStyle(
            UnderlineStyle::Single,
        ));
        handler.handle_sgr(&SelectGraphicRendition::UnderlineColor(
            TerminalColor::Custom(100, 150, 200),
        ));
        let response = handler.build_sgr_response();
        // Underline color truecolor: "58;2;100;150;200"
        assert!(
            response.contains("58;2;100;150;200"),
            "truecolor underline color should be '58;2;R;G;B': {response}"
        );
    }

    #[test]
    fn build_sgr_response_underline_color_named_black() {
        use freminal_common::buffer_states::fonts::UnderlineStyle;

        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_sgr(&SelectGraphicRendition::UnderlineWithStyle(
            UnderlineStyle::Single,
        ));
        handler.handle_sgr(&SelectGraphicRendition::UnderlineColor(
            TerminalColor::Black,
        ));
        let response = handler.build_sgr_response();
        // Named underline color Black → "58;5;0"
        assert!(
            response.contains("58;5;0"),
            "Black underline color should be '58;5;0': {response}"
        );
    }

    #[test]
    fn build_sgr_response_underline_color_named_bright_white() {
        use freminal_common::buffer_states::fonts::UnderlineStyle;

        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_sgr(&SelectGraphicRendition::UnderlineWithStyle(
            UnderlineStyle::Single,
        ));
        handler.handle_sgr(&SelectGraphicRendition::UnderlineColor(
            TerminalColor::BrightWhite,
        ));
        let response = handler.build_sgr_response();
        // BrightWhite underline color → "58;5;15"
        assert!(
            response.contains("58;5;15"),
            "BrightWhite underline color should be '58;5;15': {response}"
        );
    }

    #[test]
    fn build_sgr_response_reverse_video_includes_7() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_sgr(&SelectGraphicRendition::ReverseVideo);
        let response = handler.build_sgr_response();
        assert!(
            response.split(';').any(|p| p == "7"),
            "reverse video should include '7': {response}"
        );
    }

    #[test]
    fn build_sgr_response_faint_includes_2() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_sgr(&SelectGraphicRendition::Faint);
        let response = handler.build_sgr_response();
        assert!(
            response.split(';').any(|p| p == "2"),
            "faint should include '2': {response}"
        );
    }

    #[test]
    fn build_sgr_response_strikethrough_includes_9() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_sgr(&SelectGraphicRendition::Strikethrough);
        let response = handler.build_sgr_response();
        assert!(
            response.split(';').any(|p| p == "9"),
            "strikethrough should include '9': {response}"
        );
    }

    #[test]
    fn build_sgr_response_underline_color_all_named_colors() {
        use freminal_common::buffer_states::fonts::UnderlineStyle;

        // Named colors mapped to palette indices 0-15 for underline color (SGR 58)
        let named_color_cases: &[(TerminalColor, &str)] = &[
            (TerminalColor::Black, "58;5;0"),
            (TerminalColor::Red, "58;5;1"),
            (TerminalColor::Green, "58;5;2"),
            (TerminalColor::Yellow, "58;5;3"),
            (TerminalColor::Blue, "58;5;4"),
            (TerminalColor::Magenta, "58;5;5"),
            (TerminalColor::Cyan, "58;5;6"),
            (TerminalColor::White, "58;5;7"),
            (TerminalColor::BrightBlack, "58;5;8"),
            (TerminalColor::BrightRed, "58;5;9"),
            (TerminalColor::BrightGreen, "58;5;10"),
            (TerminalColor::BrightYellow, "58;5;11"),
            (TerminalColor::BrightBlue, "58;5;12"),
            (TerminalColor::BrightMagenta, "58;5;13"),
            (TerminalColor::BrightCyan, "58;5;14"),
            (TerminalColor::BrightWhite, "58;5;15"),
        ];

        for (color, expected) in named_color_cases {
            let mut handler = TerminalHandler::new(80, 24);
            handler.handle_sgr(&SelectGraphicRendition::UnderlineWithStyle(
                UnderlineStyle::Single,
            ));
            handler.handle_sgr(&SelectGraphicRendition::UnderlineColor(*color));
            let response = handler.build_sgr_response();
            assert!(
                response.contains(expected),
                "named underline color {color:?} should produce '{expected}', got: {response}"
            );
        }
    }

    #[test]
    fn build_sgr_response_all_named_fg_colors() {
        // Verify that all 16 named fg colors produce the expected SGR codes
        let fg_cases: &[(TerminalColor, u8)] = &[
            (TerminalColor::Black, 30),
            (TerminalColor::Red, 31),
            (TerminalColor::Green, 32),
            (TerminalColor::Yellow, 33),
            (TerminalColor::Blue, 34),
            (TerminalColor::Magenta, 35),
            (TerminalColor::Cyan, 36),
            (TerminalColor::White, 37),
            (TerminalColor::BrightBlack, 90),
            (TerminalColor::BrightRed, 91),
            (TerminalColor::BrightGreen, 92),
            (TerminalColor::BrightYellow, 93),
            (TerminalColor::BrightBlue, 94),
            (TerminalColor::BrightMagenta, 95),
            (TerminalColor::BrightCyan, 96),
            (TerminalColor::BrightWhite, 97),
        ];
        for (color, expected_code) in fg_cases {
            let mut handler = TerminalHandler::new(80, 24);
            handler.handle_sgr(&SelectGraphicRendition::Foreground(*color));
            let response = handler.build_sgr_response();
            let code_str = expected_code.to_string();
            assert!(
                response.split(';').any(|p| p == code_str),
                "fg color {color:?} should produce '{code_str}', got: {response}"
            );
        }
    }

    // ------------------------------------------------------------------
    // SGR 51-55, 60-65, 73-75
    // ------------------------------------------------------------------

    /// Apply each number in turn, as `CSI n1;n2;... m` would.
    fn tag_after(numbers: &[usize]) -> FormatTag {
        let mut tag = FormatTag::default();
        for n in numbers {
            apply_number(&mut tag, *n);
        }
        tag
    }

    /// The seven new fields, as a comparable tuple.
    fn new_fields(
        tag: &FormatTag,
    ) -> (
        Framing,
        Overline,
        IdeogramUnderline,
        IdeogramOverline,
        IdeogramStress,
        Superscript,
        Subscript,
    ) {
        let d = tag.attributes.decorations();
        (
            d.framing(),
            d.overline(),
            d.ideogram_underline(),
            d.ideogram_overline(),
            d.ideogram_stress(),
            d.superscript(),
            d.subscript(),
        )
    }

    const NONE_SET: (
        Framing,
        Overline,
        IdeogramUnderline,
        IdeogramOverline,
        IdeogramStress,
        Superscript,
        Subscript,
    ) = (
        Framing::None,
        Overline::Off,
        IdeogramUnderline::None,
        IdeogramOverline::None,
        IdeogramStress::Off,
        Superscript::Off,
        Subscript::Off,
    );

    #[test]
    fn sgr_51_to_55_framing_and_overline() {
        assert_eq!(
            tag_after(&[51]).attributes.decorations().framing(),
            Framing::Framed
        );
        assert_eq!(
            tag_after(&[52]).attributes.decorations().framing(),
            Framing::Encircled
        );
        assert_eq!(
            tag_after(&[53]).attributes.decorations().overline(),
            Overline::On
        );
        assert_eq!(
            tag_after(&[53, 55]).attributes.decorations().overline(),
            Overline::Off
        );
        // 51 and 52 are one state: the last wins.
        assert_eq!(
            tag_after(&[51, 52]).attributes.decorations().framing(),
            Framing::Encircled
        );
        assert_eq!(
            tag_after(&[52, 51]).attributes.decorations().framing(),
            Framing::Framed
        );
        assert_eq!(
            tag_after(&[52, 54]).attributes.decorations().framing(),
            Framing::None
        );
        assert_eq!(
            tag_after(&[51, 54]).attributes.decorations().framing(),
            Framing::None
        );
        // Framing and overline do not touch each other.
        let tag = tag_after(&[51, 53, 54]);
        assert_eq!(tag.attributes.decorations().overline(), Overline::On);
        let tag = tag_after(&[52, 53, 55]);
        assert_eq!(tag.attributes.decorations().framing(), Framing::Encircled);
    }

    #[test]
    fn sgr_60_to_65_ideogram_parts_are_independent() {
        let d = |n: &[usize]| tag_after(n).attributes.decorations();
        assert_eq!(d(&[60]).ideogram_underline(), IdeogramUnderline::Single);
        assert_eq!(d(&[61]).ideogram_underline(), IdeogramUnderline::Double);
        assert_eq!(d(&[62]).ideogram_overline(), IdeogramOverline::Single);
        assert_eq!(d(&[63]).ideogram_overline(), IdeogramOverline::Double);
        assert_eq!(d(&[64]).ideogram_stress(), IdeogramStress::Marked);
        // Within a part the last code wins.
        assert_eq!(d(&[60, 61]).ideogram_underline(), IdeogramUnderline::Double);
        assert_eq!(d(&[61, 60]).ideogram_underline(), IdeogramUnderline::Single);
        assert_eq!(d(&[62, 63]).ideogram_overline(), IdeogramOverline::Double);
        assert_eq!(d(&[63, 62]).ideogram_overline(), IdeogramOverline::Single);
        // Different parts do not touch each other.
        let flags = d(&[62, 60]);
        assert_eq!(flags.ideogram_underline(), IdeogramUnderline::Single);
        assert_eq!(flags.ideogram_overline(), IdeogramOverline::Single);
        let flags = d(&[60, 62, 64]);
        assert_eq!(flags.ideogram_underline(), IdeogramUnderline::Single);
        assert_eq!(flags.ideogram_overline(), IdeogramOverline::Single);
        assert_eq!(flags.ideogram_stress(), IdeogramStress::Marked);
        // 65 clears all three.
        assert_eq!(new_fields(&tag_after(&[60, 63, 64, 65])), NONE_SET);
        assert_eq!(new_fields(&tag_after(&[65])), NONE_SET);
    }

    #[test]
    fn sgr_73_74_75_are_independent_flags() {
        let d = |n: &[usize]| tag_after(n).attributes.decorations();
        assert_eq!(d(&[73]).superscript(), Superscript::On);
        assert_eq!(d(&[73]).subscript(), Subscript::Off);
        assert_eq!(d(&[74]).subscript(), Subscript::On);
        assert_eq!(d(&[74]).superscript(), Superscript::Off);
        // Both set is valid state.
        let both = d(&[73, 74]);
        assert_eq!(both.superscript(), Superscript::On);
        assert_eq!(both.subscript(), Subscript::On);
        let both = d(&[74, 73]);
        assert_eq!(both.superscript(), Superscript::On);
        assert_eq!(both.subscript(), Subscript::On);
        // 75 clears both.
        assert_eq!(new_fields(&tag_after(&[73, 74, 75])), NONE_SET);
        assert_eq!(new_fields(&tag_after(&[75])), NONE_SET);
    }

    #[test]
    fn sgr_unrelated_codes_leave_the_new_attributes_alone() {
        // 4;60;24: the ideogram underline survives SGR 24.
        let flags = tag_after(&[4, 60, 24]).attributes.decorations();
        assert_eq!(flags.ideogram_underline(), IdeogramUnderline::Single);
        assert_eq!(flags.underline_style(), UnderlineStyle::None);
        // 21 and 4 do not touch the ideogram underline either.
        let flags = tag_after(&[61, 21, 4]).attributes.decorations();
        assert_eq!(flags.ideogram_underline(), IdeogramUnderline::Double);
        // 53;62;55: the ideogram overline survives SGR 55.
        let flags = tag_after(&[53, 62, 55]).attributes.decorations();
        assert_eq!(flags.overline(), Overline::Off);
        assert_eq!(flags.ideogram_overline(), IdeogramOverline::Single);
        // 53;64;65: the overline survives SGR 65.
        let flags = tag_after(&[53, 64, 65]).attributes.decorations();
        assert_eq!(flags.overline(), Overline::On);
        assert_eq!(flags.ideogram_stress(), IdeogramStress::Off);
        // Existing attributes and the new ones coexist.
        let flags = tag_after(&[3, 9, 2, 53, 73]).attributes.decorations();
        assert!(flags.contains(FontDecorations::Italic));
        assert!(flags.contains(FontDecorations::Strikethrough));
        assert!(flags.contains(FontDecorations::Faint));
        assert_eq!(flags.overline(), Overline::On);
        assert_eq!(flags.superscript(), Superscript::On);
        // SGR 50 stays a no-op.
        let before = tag_after(&[53, 73]);
        let after = tag_after(&[53, 73, 50]);
        assert_eq!(before, after);
    }

    #[test]
    fn sgr_reset_clears_the_new_attributes() {
        let tag = tag_after(&[51, 53, 61, 62, 64, 73, 74]);
        assert_ne!(new_fields(&tag), NONE_SET);
        assert_eq!(
            new_fields(&tag_after(&[51, 53, 61, 62, 64, 73, 74, 0])),
            NONE_SET
        );
        assert_eq!(
            tag_after(&[51, 53, 61, 62, 64, 73, 74, 0]),
            FormatTag::default()
        );
    }

    fn response_after(numbers: &[usize]) -> String {
        let mut handler = TerminalHandler::new(80, 24);
        for n in numbers {
            handler.handle_sgr(&SelectGraphicRendition::from_usize(*n));
        }
        handler.build_sgr_response()
    }

    #[test]
    fn build_sgr_response_reports_each_new_attribute() {
        assert_eq!(response_after(&[51]), "0;51");
        assert_eq!(response_after(&[52]), "0;52");
        assert_eq!(response_after(&[51, 52]), "0;52");
        assert_eq!(response_after(&[53]), "0;53");
        assert_eq!(response_after(&[60]), "0;60");
        assert_eq!(response_after(&[61]), "0;61");
        assert_eq!(response_after(&[62]), "0;62");
        assert_eq!(response_after(&[63]), "0;63");
        assert_eq!(response_after(&[64]), "0;64");
        assert_eq!(response_after(&[73]), "0;73");
        assert_eq!(response_after(&[74]), "0;74");
        assert_eq!(response_after(&[73, 74]), "0;73;74");
        assert_eq!(response_after(&[53, 55]), "0");
        assert_eq!(response_after(&[60, 61, 62, 63, 64, 65]), "0");
        assert_eq!(response_after(&[73, 74, 75]), "0");
    }

    #[test]
    fn build_sgr_response_reports_conceal_after_reverse_video() {
        assert_eq!(response_after(&[8]), "0;8");
        assert_eq!(response_after(&[8, 28]), "0");
        assert_eq!(response_after(&[8, 0]), "0");
        assert_eq!(response_after(&[8, 7]), "0;7;8");
        assert_eq!(response_after(&[8, 7, 9, 5, 1, 31]), "0;1;5;9;7;8;31");
        // 28 reveals; it is not what the report names.
        assert_eq!(response_after(&[7, 8, 28]), "0;7");
    }

    #[test]
    fn build_sgr_response_reports_blink() {
        assert_eq!(response_after(&[5]), "0;5");
        assert_eq!(response_after(&[6]), "0;6");
        assert_eq!(response_after(&[5, 6]), "0;6");
        assert_eq!(response_after(&[5, 25]), "0");
    }

    #[test]
    fn build_sgr_response_orders_codes_deterministically() {
        // Weight, faint, italic, underline, blink, strikethrough, reverse,
        // the 51-75 attributes ascending, then colours.
        let all = response_after(&[
            74, 73, 64, 60, 61, 62, 63, 53, 51, 52, 31, 41, 7, 9, 6, 4, 3, 2, 1,
        ]);
        assert_eq!(all, "0;1;2;3;4;6;9;7;52;53;61;63;64;73;74;31;41");
    }

    // ------------------------------------------------------------------

    #[test]
    fn build_sgr_response_all_named_bg_colors() {
        let bg_cases: &[(TerminalColor, u8)] = &[
            (TerminalColor::Black, 40),
            (TerminalColor::Red, 41),
            (TerminalColor::Green, 42),
            (TerminalColor::Yellow, 43),
            (TerminalColor::Blue, 44),
            (TerminalColor::Magenta, 45),
            (TerminalColor::Cyan, 46),
            (TerminalColor::White, 47),
            (TerminalColor::BrightBlack, 100),
            (TerminalColor::BrightRed, 101),
            (TerminalColor::BrightGreen, 102),
            (TerminalColor::BrightYellow, 103),
            (TerminalColor::BrightBlue, 104),
            (TerminalColor::BrightMagenta, 105),
            (TerminalColor::BrightCyan, 106),
            (TerminalColor::BrightWhite, 107),
        ];
        for (color, expected_code) in bg_cases {
            let mut handler = TerminalHandler::new(80, 24);
            handler.handle_sgr(&SelectGraphicRendition::Background(*color));
            let response = handler.build_sgr_response();
            let code_str = expected_code.to_string();
            assert!(
                response.split(';').any(|p| p == code_str),
                "bg color {color:?} should produce '{code_str}', got: {response}"
            );
        }
    }
}
