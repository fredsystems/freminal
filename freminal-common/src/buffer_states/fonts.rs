// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use core::fmt;

use crate::buffer_states::text_sizing::VerticalAlign;

#[derive(Debug, Clone, Copy, Eq, PartialEq, Default, Hash)]
pub enum FontWeight {
    #[default]
    Normal,
    Bold,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum FontDecorations {
    Italic,
    Underline,
    Faint,
    Strikethrough,
}

/// Underline style variants as specified by SGR 4:N subparameters.
///
/// - `None`   — no underline (SGR 4:0 or SGR 24).
/// - `Single` — plain underline (SGR 4 or SGR 4:1).
/// - `Double` — double underline (SGR 4:2).
/// - `Curly`  — wavy/curly underline (SGR 4:3).
/// - `Dotted` — dotted underline (SGR 4:4).
/// - `Dashed` — dashed underline (SGR 4:5).
#[derive(Debug, Clone, Copy, Eq, PartialEq, Default, Hash)]
pub enum UnderlineStyle {
    #[default]
    None,
    Single,
    Double,
    Curly,
    Dotted,
    Dashed,
}

impl UnderlineStyle {
    /// Convert from the SGR 4:N subparameter value.
    ///
    /// Values outside 0–5 map to `None`.
    #[must_use]
    pub const fn from_sgr_param(n: usize) -> Self {
        match n {
            1 => Self::Single,
            2 => Self::Double,
            3 => Self::Curly,
            4 => Self::Dotted,
            5 => Self::Dashed,
            _ => Self::None,
        }
    }

    /// Encode as a 3-bit value for storage in [`FontDecorationFlags`].
    const fn to_bits(self) -> u16 {
        match self {
            Self::None => 0,
            Self::Single => 1,
            Self::Double => 2,
            Self::Curly => 3,
            Self::Dotted => 4,
            Self::Dashed => 5,
        }
    }

    /// Decode from a 3-bit value stored in [`FontDecorationFlags`].
    const fn from_bits(bits: u16) -> Self {
        match bits {
            1 => Self::Single,
            2 => Self::Double,
            3 => Self::Curly,
            4 => Self::Dotted,
            5 => Self::Dashed,
            _ => Self::None,
        }
    }

    /// Returns `true` if this is any active underline style (not `None`).
    #[must_use]
    pub const fn is_active(self) -> bool {
        !matches!(self, Self::None)
    }
}

/// Overline (SGR 53 on, SGR 55 off).
#[derive(Debug, Clone, Copy, Eq, PartialEq, Default, Hash)]
pub enum Overline {
    #[default]
    Off,
    On,
}

/// Framed or encircled (SGR 51 / 52 on, SGR 54 off). The two are one state:
/// the last one set wins.
#[derive(Debug, Clone, Copy, Eq, PartialEq, Default, Hash)]
pub enum Framing {
    #[default]
    None,
    Framed,
    Encircled,
}

impl Framing {
    const fn to_bits(self) -> u16 {
        match self {
            Self::None => 0,
            Self::Framed => 1,
            Self::Encircled => 2,
        }
    }

    const fn from_bits(bits: u16) -> Self {
        match bits {
            1 => Self::Framed,
            2 => Self::Encircled,
            _ => Self::None,
        }
    }
}

/// Ideogram underline or right-side line (SGR 60 single, SGR 61 double).
#[derive(Debug, Clone, Copy, Eq, PartialEq, Default, Hash)]
pub enum IdeogramUnderline {
    #[default]
    None,
    Single,
    Double,
}

impl IdeogramUnderline {
    const fn to_bits(self) -> u16 {
        match self {
            Self::None => 0,
            Self::Single => 1,
            Self::Double => 2,
        }
    }

    const fn from_bits(bits: u16) -> Self {
        match bits {
            1 => Self::Single,
            2 => Self::Double,
            _ => Self::None,
        }
    }
}

/// Ideogram overline or left-side line (SGR 62 single, SGR 63 double).
#[derive(Debug, Clone, Copy, Eq, PartialEq, Default, Hash)]
pub enum IdeogramOverline {
    #[default]
    None,
    Single,
    Double,
}

impl IdeogramOverline {
    const fn to_bits(self) -> u16 {
        match self {
            Self::None => 0,
            Self::Single => 1,
            Self::Double => 2,
        }
    }

    const fn from_bits(bits: u16) -> Self {
        match bits {
            1 => Self::Single,
            2 => Self::Double,
            _ => Self::None,
        }
    }
}

/// Ideogram stress marking (SGR 64).
#[derive(Debug, Clone, Copy, Eq, PartialEq, Default, Hash)]
pub enum IdeogramStress {
    #[default]
    Off,
    Marked,
}

/// Superscript (SGR 73). Independent of [`Subscript`].
#[derive(Debug, Clone, Copy, Eq, PartialEq, Default, Hash)]
pub enum Superscript {
    #[default]
    Off,
    On,
}

/// Subscript (SGR 74). Independent of [`Superscript`].
#[derive(Debug, Clone, Copy, Eq, PartialEq, Default, Hash)]
pub enum Subscript {
    #[default]
    Off,
    On,
}

/// A compact bitfield representing active font decorations.
///
/// ## Bit layout
///
/// ```text
/// Bit 0:     Italic
/// Bits 1–3:  Underline style (3-bit field, 0=none, 1–5=styles)
/// Bit 4:     Faint
/// Bit 5:     Strikethrough
/// Bit 6:     Overline
/// Bits 7–8:  Framing (0=none, 1=framed, 2=encircled)
/// Bits 9–10: Ideogram underline (0=none, 1=single, 2=double)
/// Bits 11–12: Ideogram overline (0=none, 1=single, 2=double)
/// Bit 13:    Ideogram stress
/// Bit 14:    Superscript
/// Bit 15:    Subscript
/// ```
///
/// Underline styles are mutually exclusive (only one can be active), so they
/// share a 3-bit field rather than separate bits. The two-bit fields decode
/// the unused value 3 as "none".
#[derive(Clone, Copy, Eq, PartialEq, Default, Hash)]
pub struct FontDecorationFlags(u16);

impl FontDecorationFlags {
    const ITALIC: u16 = 0b0000_0001;
    const UNDERLINE_MASK: u16 = 0b0000_1110;
    const UNDERLINE_SHIFT: u16 = 1;
    const FAINT: u16 = 0b0001_0000;
    const STRIKETHROUGH: u16 = 0b0010_0000;
    const OVERLINE: u16 = 1 << 6;
    const FRAMING_SHIFT: u16 = 7;
    const FRAMING_MASK: u16 = 0b11 << Self::FRAMING_SHIFT;
    const IDEOGRAM_UNDERLINE_SHIFT: u16 = 9;
    const IDEOGRAM_UNDERLINE_MASK: u16 = 0b11 << Self::IDEOGRAM_UNDERLINE_SHIFT;
    const IDEOGRAM_OVERLINE_SHIFT: u16 = 11;
    const IDEOGRAM_OVERLINE_MASK: u16 = 0b11 << Self::IDEOGRAM_OVERLINE_SHIFT;
    const IDEOGRAM_STRESS: u16 = 1 << 13;
    const SUPERSCRIPT: u16 = 1 << 14;
    const SUBSCRIPT: u16 = 1 << 15;

    /// The raw 16-bit representation, used to pack the flags into
    /// [`TextAttributes`](crate::buffer_states::text_attributes::TextAttributes).
    #[inline]
    pub(crate) const fn bits(self) -> u16 {
        self.0
    }

    /// Rebuild from the raw 16-bit representation produced by [`bits`](Self::bits).
    #[inline]
    pub(crate) const fn from_raw_bits(bits: u16) -> Self {
        Self(bits)
    }

    /// An empty decoration set (no decorations active).
    #[inline]
    #[must_use]
    pub const fn empty() -> Self {
        Self(0)
    }

    /// Returns `true` if no decorations are active.
    #[inline]
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Returns `true` if the given decoration is active.
    ///
    /// For `FontDecorations::Underline`, returns `true` if *any* underline
    /// style is set (single, double, curly, dotted, or dashed).
    #[inline]
    #[must_use]
    pub const fn contains(self, dec: FontDecorations) -> bool {
        match dec {
            FontDecorations::Underline => (self.0 & Self::UNDERLINE_MASK) != 0,
            _ => (self.0 & Self::simple_bit(dec)) != 0,
        }
    }

    /// Returns `true` if any decoration drawn into the decoration stream is
    /// active: an underline style, strikethrough, overline, an ideogram
    /// underline or overline, framing, or stress marking.
    ///
    /// One mask test, so the renderer can gate its decoration pass on it
    /// without adding per-cell cost to undecorated runs.
    #[inline]
    #[must_use]
    pub const fn has_line_decorations(self) -> bool {
        const LINES: u16 = FontDecorationFlags::UNDERLINE_MASK
            | FontDecorationFlags::STRIKETHROUGH
            | FontDecorationFlags::OVERLINE
            | FontDecorationFlags::IDEOGRAM_UNDERLINE_MASK
            | FontDecorationFlags::IDEOGRAM_OVERLINE_MASK
            | FontDecorationFlags::FRAMING_MASK
            | FontDecorationFlags::IDEOGRAM_STRESS;
        (self.0 & LINES) != 0
    }

    /// Returns `true` if the text carries ideogram stress marking (SGR 64).
    #[inline]
    #[must_use]
    pub const fn has_stress_marking(self) -> bool {
        (self.0 & Self::IDEOGRAM_STRESS) != 0
    }

    /// Returns `true` if the text is framed or encircled.
    #[inline]
    #[must_use]
    pub const fn has_framing(self) -> bool {
        (self.0 & Self::FRAMING_MASK) != 0
    }

    /// Returns `true` if an overline or an ideogram underline or overline is
    /// active.
    ///
    /// One mask test, so a run with only an SGR 4 underline or strikethrough
    /// skips the overline and ideogram geometry entirely.
    #[inline]
    #[must_use]
    pub const fn has_overline_or_ideogram_lines(self) -> bool {
        const LINES: u16 = FontDecorationFlags::OVERLINE
            | FontDecorationFlags::IDEOGRAM_UNDERLINE_MASK
            | FontDecorationFlags::IDEOGRAM_OVERLINE_MASK;
        (self.0 & LINES) != 0
    }

    /// Add a decoration to the set (idempotent).
    ///
    /// For `FontDecorations::Underline`, sets the style to `Single`.
    /// To set a specific underline style, use [`set_underline_style`](Self::set_underline_style).
    #[inline]
    pub const fn insert(&mut self, dec: FontDecorations) {
        match dec {
            FontDecorations::Underline => {
                self.set_underline_style(UnderlineStyle::Single);
            }
            _ => {
                self.0 |= Self::simple_bit(dec);
            }
        }
    }

    /// Remove a decoration from the set (idempotent).
    ///
    /// For `FontDecorations::Underline`, clears all underline styles.
    #[inline]
    pub const fn remove(&mut self, dec: FontDecorations) {
        match dec {
            FontDecorations::Underline => {
                self.0 &= !Self::UNDERLINE_MASK;
            }
            _ => {
                self.0 &= !Self::simple_bit(dec);
            }
        }
    }

    /// Bit mask for non-underline decorations.
    #[inline]
    const fn simple_bit(dec: FontDecorations) -> u16 {
        match dec {
            FontDecorations::Italic => Self::ITALIC,
            FontDecorations::Faint => Self::FAINT,
            FontDecorations::Strikethrough => Self::STRIKETHROUGH,
            // Underline is handled via the 3-bit field; this arm is unreachable
            // from callers that route Underline to the UNDERLINE_MASK path, but
            // we need an exhaustive match.
            FontDecorations::Underline => Self::UNDERLINE_MASK,
        }
    }

    /// Set the underline style.
    ///
    /// `UnderlineStyle::None` clears the underline; any other value activates
    /// the corresponding style.
    #[inline]
    pub const fn set_underline_style(&mut self, style: UnderlineStyle) {
        self.0 = (self.0 & !Self::UNDERLINE_MASK) | (style.to_bits() << Self::UNDERLINE_SHIFT);
    }

    /// Return the current underline style.
    #[inline]
    #[must_use]
    pub const fn underline_style(self) -> UnderlineStyle {
        UnderlineStyle::from_bits((self.0 & Self::UNDERLINE_MASK) >> Self::UNDERLINE_SHIFT)
    }

    /// Return the overline state.
    #[inline]
    #[must_use]
    pub const fn overline(self) -> Overline {
        if self.0 & Self::OVERLINE != 0 {
            Overline::On
        } else {
            Overline::Off
        }
    }

    /// Set the overline state.
    #[inline]
    pub const fn set_overline(&mut self, overline: Overline) {
        match overline {
            Overline::On => self.0 |= Self::OVERLINE,
            Overline::Off => self.0 &= !Self::OVERLINE,
        }
    }

    /// Return the framing state.
    #[inline]
    #[must_use]
    pub const fn framing(self) -> Framing {
        Framing::from_bits((self.0 & Self::FRAMING_MASK) >> Self::FRAMING_SHIFT)
    }

    /// Set the framing state.
    #[inline]
    pub const fn set_framing(&mut self, framing: Framing) {
        self.0 = (self.0 & !Self::FRAMING_MASK) | (framing.to_bits() << Self::FRAMING_SHIFT);
    }

    /// Return the ideogram underline state.
    #[inline]
    #[must_use]
    pub const fn ideogram_underline(self) -> IdeogramUnderline {
        IdeogramUnderline::from_bits(
            (self.0 & Self::IDEOGRAM_UNDERLINE_MASK) >> Self::IDEOGRAM_UNDERLINE_SHIFT,
        )
    }

    /// Set the ideogram underline state.
    #[inline]
    pub const fn set_ideogram_underline(&mut self, value: IdeogramUnderline) {
        self.0 = (self.0 & !Self::IDEOGRAM_UNDERLINE_MASK)
            | (value.to_bits() << Self::IDEOGRAM_UNDERLINE_SHIFT);
    }

    /// Return the ideogram overline state.
    #[inline]
    #[must_use]
    pub const fn ideogram_overline(self) -> IdeogramOverline {
        IdeogramOverline::from_bits(
            (self.0 & Self::IDEOGRAM_OVERLINE_MASK) >> Self::IDEOGRAM_OVERLINE_SHIFT,
        )
    }

    /// Set the ideogram overline state.
    #[inline]
    pub const fn set_ideogram_overline(&mut self, value: IdeogramOverline) {
        self.0 = (self.0 & !Self::IDEOGRAM_OVERLINE_MASK)
            | (value.to_bits() << Self::IDEOGRAM_OVERLINE_SHIFT);
    }

    /// Return the ideogram stress state.
    #[inline]
    #[must_use]
    pub const fn ideogram_stress(self) -> IdeogramStress {
        if self.0 & Self::IDEOGRAM_STRESS != 0 {
            IdeogramStress::Marked
        } else {
            IdeogramStress::Off
        }
    }

    /// Set the ideogram stress state.
    #[inline]
    pub const fn set_ideogram_stress(&mut self, value: IdeogramStress) {
        match value {
            IdeogramStress::Marked => self.0 |= Self::IDEOGRAM_STRESS,
            IdeogramStress::Off => self.0 &= !Self::IDEOGRAM_STRESS,
        }
    }

    /// Whether superscript or subscript is set: one mask test, for callers
    /// that only need to know a run is drawn at reduced size.
    #[inline]
    #[must_use]
    pub const fn has_vertical_scaling(self) -> bool {
        self.0 & (Self::SUPERSCRIPT | Self::SUBSCRIPT) != 0
    }

    /// Where the half-size glyphs of superscript and subscript sit in their
    /// cell: the top half for superscript alone, the bottom half for subscript
    /// alone, the middle for both set, and `None` when neither is.
    #[inline]
    #[must_use]
    pub const fn script_alignment(self) -> Option<VerticalAlign> {
        match (self.superscript(), self.subscript()) {
            (Superscript::On, Subscript::Off) => Some(VerticalAlign::Top),
            (Superscript::Off, Subscript::On) => Some(VerticalAlign::Bottom),
            (Superscript::On, Subscript::On) => Some(VerticalAlign::Centre),
            (Superscript::Off, Subscript::Off) => None,
        }
    }

    /// Return the superscript state.
    #[inline]
    #[must_use]
    pub const fn superscript(self) -> Superscript {
        if self.0 & Self::SUPERSCRIPT != 0 {
            Superscript::On
        } else {
            Superscript::Off
        }
    }

    /// Set the superscript state.
    #[inline]
    pub const fn set_superscript(&mut self, value: Superscript) {
        match value {
            Superscript::On => self.0 |= Self::SUPERSCRIPT,
            Superscript::Off => self.0 &= !Self::SUPERSCRIPT,
        }
    }

    /// Return the subscript state.
    #[inline]
    #[must_use]
    pub const fn subscript(self) -> Subscript {
        if self.0 & Self::SUBSCRIPT != 0 {
            Subscript::On
        } else {
            Subscript::Off
        }
    }

    /// Set the subscript state.
    #[inline]
    pub const fn set_subscript(&mut self, value: Subscript) {
        match value {
            Subscript::On => self.0 |= Self::SUBSCRIPT,
            Subscript::Off => self.0 &= !Self::SUBSCRIPT,
        }
    }

    /// Iterate over all active decorations.
    ///
    /// Covers the four original decorations only; the SGR 51–75 attributes
    /// are read through their own accessors.
    #[inline]
    #[must_use]
    pub const fn iter(self) -> FontDecorationFlagsIter {
        FontDecorationFlagsIter {
            flags: self,
            index: 0,
        }
    }
}

impl fmt::Debug for FontDecorationFlags {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut list = f.debug_set();
        for dec in self.iter() {
            list.entry(&dec);
        }
        let style = self.underline_style();
        if style.is_active() && style != UnderlineStyle::Single {
            list.entry(&style);
        }
        if self.overline() != Overline::Off {
            list.entry(&format_args!("Overline"));
        }
        if self.framing() != Framing::None {
            list.entry(&self.framing());
        }
        if self.ideogram_underline() != IdeogramUnderline::None {
            list.entry(&format_args!(
                "IdeogramUnderline({:?})",
                self.ideogram_underline()
            ));
        }
        if self.ideogram_overline() != IdeogramOverline::None {
            list.entry(&format_args!(
                "IdeogramOverline({:?})",
                self.ideogram_overline()
            ));
        }
        if self.ideogram_stress() != IdeogramStress::Off {
            list.entry(&format_args!("IdeogramStress"));
        }
        if self.superscript() != Superscript::Off {
            list.entry(&format_args!("Superscript"));
        }
        if self.subscript() != Subscript::Off {
            list.entry(&format_args!("Subscript"));
        }
        list.finish()
    }
}

/// Iterator over the active decorations in a [`FontDecorationFlags`] bitfield.
pub struct FontDecorationFlagsIter {
    flags: FontDecorationFlags,
    index: u8,
}

const ALL_DECORATIONS: [FontDecorations; 4] = [
    FontDecorations::Italic,
    FontDecorations::Underline,
    FontDecorations::Faint,
    FontDecorations::Strikethrough,
];

impl Iterator for FontDecorationFlagsIter {
    type Item = FontDecorations;

    fn next(&mut self) -> Option<Self::Item> {
        while usize::from(self.index) < ALL_DECORATIONS.len() {
            let dec = ALL_DECORATIONS[usize::from(self.index)];
            self.index += 1;
            if self.flags.contains(dec) {
                return Some(dec);
            }
        }
        None
    }
}

/// Blink state for text rendered with SGR 5 (slow blink) or SGR 6 (fast blink).
///
/// - `None` — no blink (default).
/// - `Slow` — SGR 5: ~1 Hz (500 ms on, 500 ms off).
/// - `Fast` — SGR 6: ~3 Hz (~167 ms on, ~167 ms off).
#[derive(Debug, Clone, Copy, Eq, PartialEq, Default, Hash)]
pub enum BlinkState {
    #[default]
    None,
    Slow,
    Fast,
}

/// Whether text is hidden, set by SGR 8 and cleared by SGR 28.
///
/// Concealed text keeps its cell and its background: the renderer draws
/// neither a glyph nor a decoration for it. The text stays in the buffer, so
/// selecting and copying it yields the characters.
#[derive(Debug, Clone, Copy, Eq, PartialEq, Default, Hash)]
pub enum Concealment {
    /// SGR 28 (default): the text is drawn.
    #[default]
    Visible,
    /// SGR 8: the text is not drawn.
    Concealed,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_flags_is_empty() {
        let flags = FontDecorationFlags::empty();
        assert!(flags.is_empty());
        assert!(!flags.contains(FontDecorations::Italic));
        assert!(!flags.contains(FontDecorations::Underline));
        assert!(!flags.contains(FontDecorations::Faint));
        assert!(!flags.contains(FontDecorations::Strikethrough));
    }

    #[test]
    fn insert_and_contains() {
        let mut flags = FontDecorationFlags::empty();
        flags.insert(FontDecorations::Italic);
        assert!(flags.contains(FontDecorations::Italic));
        assert!(!flags.contains(FontDecorations::Underline));
        assert!(!flags.is_empty());
    }

    #[test]
    fn insert_is_idempotent() {
        let mut flags = FontDecorationFlags::empty();
        flags.insert(FontDecorations::Faint);
        flags.insert(FontDecorations::Faint);
        assert!(flags.contains(FontDecorations::Faint));
        assert_eq!(flags.iter().count(), 1);
    }

    #[test]
    fn remove_clears_flag() {
        let mut flags = FontDecorationFlags::empty();
        flags.insert(FontDecorations::Underline);
        flags.insert(FontDecorations::Strikethrough);
        flags.remove(FontDecorations::Underline);
        assert!(!flags.contains(FontDecorations::Underline));
        assert!(flags.contains(FontDecorations::Strikethrough));
    }

    #[test]
    fn iter_yields_all_set_flags() {
        let mut flags = FontDecorationFlags::empty();
        flags.insert(FontDecorations::Italic);
        flags.insert(FontDecorations::Faint);
        flags.insert(FontDecorations::Strikethrough);
        let collected: Vec<_> = flags.iter().collect();
        assert_eq!(
            collected,
            vec![
                FontDecorations::Italic,
                FontDecorations::Faint,
                FontDecorations::Strikethrough,
            ]
        );
    }

    #[test]
    fn default_is_empty() {
        let flags = FontDecorationFlags::default();
        assert!(flags.is_empty());
    }

    #[test]
    fn equality_check() {
        let mut a = FontDecorationFlags::empty();
        let mut b = FontDecorationFlags::empty();
        a.insert(FontDecorations::Italic);
        a.insert(FontDecorations::Underline);
        b.insert(FontDecorations::Underline);
        b.insert(FontDecorations::Italic);
        assert_eq!(a, b);
    }

    // --- UnderlineStyle tests ---

    #[test]
    fn insert_underline_defaults_to_single() {
        let mut flags = FontDecorationFlags::empty();
        flags.insert(FontDecorations::Underline);
        assert!(flags.contains(FontDecorations::Underline));
        assert_eq!(flags.underline_style(), UnderlineStyle::Single);
    }

    #[test]
    fn set_underline_style_curly() {
        let mut flags = FontDecorationFlags::empty();
        flags.set_underline_style(UnderlineStyle::Curly);
        assert!(flags.contains(FontDecorations::Underline));
        assert_eq!(flags.underline_style(), UnderlineStyle::Curly);
    }

    #[test]
    fn set_underline_style_none_clears_underline() {
        let mut flags = FontDecorationFlags::empty();
        flags.set_underline_style(UnderlineStyle::Double);
        assert!(flags.contains(FontDecorations::Underline));
        flags.set_underline_style(UnderlineStyle::None);
        assert!(!flags.contains(FontDecorations::Underline));
        assert_eq!(flags.underline_style(), UnderlineStyle::None);
    }

    #[test]
    fn remove_underline_clears_all_styles() {
        let mut flags = FontDecorationFlags::empty();
        flags.set_underline_style(UnderlineStyle::Dashed);
        flags.remove(FontDecorations::Underline);
        assert!(!flags.contains(FontDecorations::Underline));
        assert_eq!(flags.underline_style(), UnderlineStyle::None);
    }

    #[test]
    fn underline_styles_do_not_interfere_with_other_decorations() {
        let mut flags = FontDecorationFlags::empty();
        flags.insert(FontDecorations::Italic);
        flags.insert(FontDecorations::Faint);
        flags.insert(FontDecorations::Strikethrough);
        flags.set_underline_style(UnderlineStyle::Dotted);

        assert!(flags.contains(FontDecorations::Italic));
        assert!(flags.contains(FontDecorations::Faint));
        assert!(flags.contains(FontDecorations::Strikethrough));
        assert_eq!(flags.underline_style(), UnderlineStyle::Dotted);
    }

    #[test]
    fn script_alignment_maps_the_two_flags_to_a_half_of_the_cell() {
        let with = |sup: Superscript, sub: Subscript| {
            let mut flags = FontDecorationFlags::empty();
            flags.set_superscript(sup);
            flags.set_subscript(sub);
            (flags.script_alignment(), flags.has_vertical_scaling())
        };
        assert_eq!(with(Superscript::Off, Subscript::Off), (None, false));
        assert_eq!(
            with(Superscript::On, Subscript::Off),
            (Some(VerticalAlign::Top), true)
        );
        assert_eq!(
            with(Superscript::Off, Subscript::On),
            (Some(VerticalAlign::Bottom), true)
        );
        assert_eq!(
            with(Superscript::On, Subscript::On),
            (Some(VerticalAlign::Centre), true)
        );

        // No other attribute reads as scaling.
        let mut other = FontDecorationFlags::empty();
        other.insert(FontDecorations::Italic);
        other.set_ideogram_stress(IdeogramStress::Marked);
        assert!(!other.has_vertical_scaling());
        assert_eq!(other.script_alignment(), None);
    }

    #[test]
    fn has_line_decorations_covers_exactly_the_line_attributes() {
        assert!(!FontDecorationFlags::empty().has_line_decorations());

        // Attributes that draw no line do not open the gate.
        let mut flags = FontDecorationFlags::empty();
        flags.insert(FontDecorations::Italic);
        flags.insert(FontDecorations::Faint);
        flags.set_superscript(Superscript::On);
        assert!(!flags.has_line_decorations());
        assert!(!flags.has_framing());

        let with = |f: fn(&mut FontDecorationFlags)| {
            let mut flags = FontDecorationFlags::empty();
            f(&mut flags);
            flags.has_line_decorations()
        };
        assert!(with(|f| f.set_underline_style(UnderlineStyle::Dashed)));
        assert!(with(|f| f.insert(FontDecorations::Strikethrough)));
        assert!(with(|f| f.set_overline(Overline::On)));
        assert!(with(|f| f.set_ideogram_underline(IdeogramUnderline::Single)));
        assert!(with(|f| f.set_ideogram_underline(IdeogramUnderline::Double)));
        assert!(with(|f| f.set_ideogram_overline(IdeogramOverline::Single)));
        assert!(with(|f| f.set_ideogram_overline(IdeogramOverline::Double)));
        assert!(with(|f| f.set_framing(Framing::Framed)));
        assert!(with(|f| f.set_ideogram_stress(IdeogramStress::Marked)));
        assert!(with(|f| f.set_framing(Framing::Encircled)));
    }

    #[test]
    fn has_overline_or_ideogram_lines_excludes_underline_and_strikethrough() {
        assert!(!FontDecorationFlags::empty().has_overline_or_ideogram_lines());

        let with = |f: fn(&mut FontDecorationFlags)| {
            let mut flags = FontDecorationFlags::empty();
            f(&mut flags);
            flags.has_overline_or_ideogram_lines()
        };
        assert!(!with(|f| f.set_underline_style(UnderlineStyle::Curly)));
        assert!(!with(|f| f.insert(FontDecorations::Strikethrough)));
        assert!(!with(|f| f.set_ideogram_stress(IdeogramStress::Marked)));
        assert!(!with(|f| f.set_framing(Framing::Framed)));
        assert!(with(|f| f.set_overline(Overline::On)));
        assert!(with(|f| f.set_ideogram_underline(IdeogramUnderline::Single)));
        assert!(with(|f| f.set_ideogram_underline(IdeogramUnderline::Double)));
        assert!(with(|f| f.set_ideogram_overline(IdeogramOverline::Single)));
        assert!(with(|f| f.set_ideogram_overline(IdeogramOverline::Double)));
    }

    #[test]
    fn has_stress_marking_is_exactly_the_stress_bit() {
        assert!(!FontDecorationFlags::empty().has_stress_marking());
        let mut flags = FontDecorationFlags::empty();
        flags.set_underline_style(UnderlineStyle::Single);
        flags.set_overline(Overline::On);
        flags.set_framing(Framing::Encircled);
        flags.set_ideogram_underline(IdeogramUnderline::Double);
        flags.set_ideogram_overline(IdeogramOverline::Double);
        flags.set_superscript(Superscript::On);
        flags.insert(FontDecorations::Strikethrough);
        assert!(!flags.has_stress_marking());
        flags.set_ideogram_stress(IdeogramStress::Marked);
        assert!(flags.has_stress_marking());
        flags.set_ideogram_stress(IdeogramStress::Off);
        assert!(!flags.has_stress_marking());
    }

    #[test]
    fn has_framing_is_exactly_the_framing_field() {
        assert!(!FontDecorationFlags::empty().has_framing());
        let mut flags = FontDecorationFlags::empty();
        flags.set_underline_style(UnderlineStyle::Single);
        flags.set_overline(Overline::On);
        flags.set_ideogram_underline(IdeogramUnderline::Double);
        flags.set_ideogram_overline(IdeogramOverline::Double);
        flags.insert(FontDecorations::Strikethrough);
        assert!(!flags.has_framing());
        flags.set_framing(Framing::Framed);
        assert!(flags.has_framing());
        flags.set_framing(Framing::Encircled);
        assert!(flags.has_framing());
        flags.set_framing(Framing::None);
        assert!(!flags.has_framing());
    }

    #[test]
    fn all_underline_styles_round_trip() {
        let styles = [
            UnderlineStyle::None,
            UnderlineStyle::Single,
            UnderlineStyle::Double,
            UnderlineStyle::Curly,
            UnderlineStyle::Dotted,
            UnderlineStyle::Dashed,
        ];
        for style in styles {
            let mut flags = FontDecorationFlags::empty();
            flags.set_underline_style(style);
            assert_eq!(flags.underline_style(), style);
        }
    }

    #[test]
    fn underline_style_from_sgr_param() {
        assert_eq!(UnderlineStyle::from_sgr_param(0), UnderlineStyle::None);
        assert_eq!(UnderlineStyle::from_sgr_param(1), UnderlineStyle::Single);
        assert_eq!(UnderlineStyle::from_sgr_param(2), UnderlineStyle::Double);
        assert_eq!(UnderlineStyle::from_sgr_param(3), UnderlineStyle::Curly);
        assert_eq!(UnderlineStyle::from_sgr_param(4), UnderlineStyle::Dotted);
        assert_eq!(UnderlineStyle::from_sgr_param(5), UnderlineStyle::Dashed);
        assert_eq!(UnderlineStyle::from_sgr_param(6), UnderlineStyle::None);
        assert_eq!(UnderlineStyle::from_sgr_param(255), UnderlineStyle::None);
    }

    #[test]
    fn switching_underline_style_preserves_other_flags() {
        let mut flags = FontDecorationFlags::empty();
        flags.insert(FontDecorations::Italic);
        flags.insert(FontDecorations::Strikethrough);
        flags.set_underline_style(UnderlineStyle::Single);

        // Switch style
        flags.set_underline_style(UnderlineStyle::Curly);
        assert_eq!(flags.underline_style(), UnderlineStyle::Curly);
        assert!(flags.contains(FontDecorations::Italic));
        assert!(flags.contains(FontDecorations::Strikethrough));
    }

    // --- Debug impl coverage ---

    #[test]
    fn debug_includes_non_single_underline_style() {
        // When style is active and != Single, fmt::Debug must emit the style entry.
        // This exercises the `style.is_active() && style != Single` branch (lines 209-211).
        let mut flags = FontDecorationFlags::empty();
        flags.set_underline_style(UnderlineStyle::Double);
        let dbg = format!("{flags:?}");
        // The debug output must mention "Double" (the non-Single active style).
        assert!(
            dbg.contains("Double"),
            "debug should contain Double, got: {dbg}"
        );
    }

    #[test]
    fn debug_does_not_include_single_underline_style() {
        // Single style is NOT separately emitted (it is implied by Underline in the iterator).
        let mut flags = FontDecorationFlags::empty();
        flags.insert(FontDecorations::Underline); // sets Single
        let dbg = format!("{flags:?}");
        // "Underline" appears via the iterator; "Single" must not be additionally emitted.
        assert!(
            !dbg.contains("Single"),
            "Single should not appear separately: {dbg}"
        );
    }

    #[test]
    fn debug_empty_flags() {
        // Empty flags → empty iterator → no underline style entry.
        let flags = FontDecorationFlags::empty();
        let dbg = format!("{flags:?}");
        // Should be "{}" or equivalent empty set notation.
        assert!(dbg.contains("{}") || dbg == "{}", "empty debug: {dbg}");
    }

    #[test]
    fn iter_empty_flags_yields_nothing() {
        let flags = FontDecorationFlags::empty();
        assert_eq!(flags.iter().count(), 0);
    }

    // --- SGR 51-75 attribute fields ---

    type FieldSet = fn(&mut FontDecorationFlags, usize);
    type FieldGet = fn(FontDecorationFlags) -> usize;

    fn on_off(flags: &mut FontDecorationFlags, dec: FontDecorations, value: usize) {
        if value == 0 {
            flags.remove(dec);
        } else {
            flags.insert(dec);
        }
    }

    /// Every field of the bitfield as `(name, value count, set, get)`, with
    /// values addressed by index so one loop can cross every pair of fields.
    fn all_fields() -> Vec<(&'static str, usize, FieldSet, FieldGet)> {
        let mut fields = original_fields();
        fields.extend(added_fields());
        fields
    }

    /// Italic, underline style, faint and strikethrough.
    fn original_fields() -> Vec<(&'static str, usize, FieldSet, FieldGet)> {
        const UNDERLINES: [UnderlineStyle; 6] = [
            UnderlineStyle::None,
            UnderlineStyle::Single,
            UnderlineStyle::Double,
            UnderlineStyle::Curly,
            UnderlineStyle::Dotted,
            UnderlineStyle::Dashed,
        ];
        vec![
            (
                "italic",
                2,
                (|f, v| on_off(f, FontDecorations::Italic, v)) as FieldSet,
                (|f| usize::from(f.contains(FontDecorations::Italic))) as FieldGet,
            ),
            (
                "underline",
                6,
                |f, v| f.set_underline_style(UNDERLINES[v]),
                |f| {
                    UNDERLINES
                        .iter()
                        .position(|s| *s == f.underline_style())
                        .unwrap_or(usize::MAX)
                },
            ),
            (
                "faint",
                2,
                |f, v| on_off(f, FontDecorations::Faint, v),
                |f| usize::from(f.contains(FontDecorations::Faint)),
            ),
            (
                "strikethrough",
                2,
                |f, v| on_off(f, FontDecorations::Strikethrough, v),
                |f| usize::from(f.contains(FontDecorations::Strikethrough)),
            ),
        ]
    }

    /// The SGR 51-75 fields, in the same shape as `original_fields`.
    fn added_fields() -> Vec<(&'static str, usize, FieldSet, FieldGet)> {
        const FRAMINGS: [Framing; 3] = [Framing::None, Framing::Framed, Framing::Encircled];
        const IUS: [IdeogramUnderline; 3] = [
            IdeogramUnderline::None,
            IdeogramUnderline::Single,
            IdeogramUnderline::Double,
        ];
        const IOS: [IdeogramOverline; 3] = [
            IdeogramOverline::None,
            IdeogramOverline::Single,
            IdeogramOverline::Double,
        ];
        vec![
            (
                "overline",
                2,
                (|f, v| {
                    f.set_overline(if v == 0 { Overline::Off } else { Overline::On });
                }) as FieldSet,
                (|f| usize::from(f.overline() == Overline::On)) as FieldGet,
            ),
            (
                "framing",
                3,
                |f, v| f.set_framing(FRAMINGS[v]),
                |f| {
                    FRAMINGS
                        .iter()
                        .position(|s| *s == f.framing())
                        .unwrap_or(usize::MAX)
                },
            ),
            (
                "ideogram underline",
                3,
                |f, v| f.set_ideogram_underline(IUS[v]),
                |f| {
                    IUS.iter()
                        .position(|s| *s == f.ideogram_underline())
                        .unwrap_or(usize::MAX)
                },
            ),
            (
                "ideogram overline",
                3,
                |f, v| f.set_ideogram_overline(IOS[v]),
                |f| {
                    IOS.iter()
                        .position(|s| *s == f.ideogram_overline())
                        .unwrap_or(usize::MAX)
                },
            ),
            (
                "ideogram stress",
                2,
                |f, v| {
                    f.set_ideogram_stress(if v == 0 {
                        IdeogramStress::Off
                    } else {
                        IdeogramStress::Marked
                    });
                },
                |f| usize::from(f.ideogram_stress() == IdeogramStress::Marked),
            ),
            (
                "superscript",
                2,
                |f, v| {
                    f.set_superscript(if v == 0 {
                        Superscript::Off
                    } else {
                        Superscript::On
                    });
                },
                |f| usize::from(f.superscript() == Superscript::On),
            ),
            (
                "subscript",
                2,
                |f, v| {
                    f.set_subscript(if v == 0 {
                        Subscript::Off
                    } else {
                        Subscript::On
                    });
                },
                |f| usize::from(f.subscript() == Subscript::On),
            ),
        ]
    }

    #[test]
    fn every_field_value_reads_back_with_no_bleed_into_other_fields() {
        let fields = all_fields();
        for (fi, (fname, fcount, fset, _)) in fields.iter().enumerate() {
            for (gi, (gname, gcount, gset, _)) in fields.iter().enumerate() {
                if fi == gi {
                    continue;
                }
                for fv in 0..*fcount {
                    for gv in 0..*gcount {
                        // Every other field holds a distinguishing value too.
                        let mut flags = FontDecorationFlags::empty();
                        for (oi, (_, ocount, oset, _)) in fields.iter().enumerate() {
                            if oi != fi && oi != gi {
                                oset(&mut flags, ocount - 1);
                            }
                        }
                        gset(&mut flags, gv);
                        fset(&mut flags, fv);
                        for (oi, (oname, ocount, _, oget)) in fields.iter().enumerate() {
                            let expected = if oi == fi {
                                fv
                            } else if oi == gi {
                                gv
                            } else {
                                ocount - 1
                            };
                            assert_eq!(
                                oget(flags),
                                expected,
                                "{oname} after setting {fname}={fv}, {gname}={gv}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn every_field_value_reads_back_alone() {
        for (name, count, set, get) in all_fields() {
            for v in 0..count {
                let mut flags = FontDecorationFlags::empty();
                set(&mut flags, v);
                assert_eq!(get(flags), v, "{name}={v}");
                assert_eq!(flags.is_empty(), v == 0, "{name}={v} emptiness");
            }
        }
    }

    #[test]
    fn new_fields_use_the_documented_bits() {
        let mut flags = FontDecorationFlags::empty();
        flags.set_overline(Overline::On);
        assert_eq!(flags.bits(), 1 << 6);
        let mut flags = FontDecorationFlags::empty();
        flags.set_framing(Framing::Encircled);
        assert_eq!(flags.bits(), 2 << 7);
        let mut flags = FontDecorationFlags::empty();
        flags.set_ideogram_underline(IdeogramUnderline::Double);
        assert_eq!(flags.bits(), 2 << 9);
        let mut flags = FontDecorationFlags::empty();
        flags.set_ideogram_overline(IdeogramOverline::Double);
        assert_eq!(flags.bits(), 2 << 11);
        let mut flags = FontDecorationFlags::empty();
        flags.set_ideogram_stress(IdeogramStress::Marked);
        assert_eq!(flags.bits(), 1 << 13);
        let mut flags = FontDecorationFlags::empty();
        flags.set_superscript(Superscript::On);
        assert_eq!(flags.bits(), 1 << 14);
        let mut flags = FontDecorationFlags::empty();
        flags.set_subscript(Subscript::On);
        assert_eq!(flags.bits(), 1 << 15);
    }

    #[test]
    fn every_raw_16_bit_value_round_trips_and_decodes_totally() {
        for raw in 0..=u16::MAX {
            let flags = FontDecorationFlags::from_raw_bits(raw);
            assert_eq!(flags.bits(), raw);
            // The unused 2-bit value 3 decodes to none, never panics.
            let _ = (
                flags.framing(),
                flags.ideogram_underline(),
                flags.ideogram_overline(),
            );
        }
        let three = FontDecorationFlags::from_raw_bits(3 << 7);
        assert_eq!(three.framing(), Framing::None);
        assert_eq!(
            FontDecorationFlags::from_raw_bits(3 << 9).ideogram_underline(),
            IdeogramUnderline::None
        );
        assert_eq!(
            FontDecorationFlags::from_raw_bits(3 << 11).ideogram_overline(),
            IdeogramOverline::None
        );
    }

    #[test]
    fn debug_shows_the_new_attributes() {
        let mut flags = FontDecorationFlags::empty();
        flags.set_overline(Overline::On);
        flags.set_framing(Framing::Encircled);
        flags.set_ideogram_underline(IdeogramUnderline::Double);
        flags.set_ideogram_overline(IdeogramOverline::Single);
        flags.set_ideogram_stress(IdeogramStress::Marked);
        flags.set_superscript(Superscript::On);
        flags.set_subscript(Subscript::On);
        let dbg = format!("{flags:?}");
        for needle in [
            "Overline",
            "Encircled",
            "IdeogramUnderline(Double)",
            "IdeogramOverline(Single)",
            "IdeogramStress",
            "Superscript",
            "Subscript",
        ] {
            assert!(dbg.contains(needle), "{needle} missing from {dbg}");
        }
    }

    #[test]
    fn debug_curly_underline_style_in_output() {
        let mut flags = FontDecorationFlags::empty();
        flags.set_underline_style(UnderlineStyle::Curly);
        let dbg = format!("{flags:?}");
        assert!(
            dbg.contains("Curly"),
            "debug should contain Curly, got: {dbg}"
        );
    }
}
